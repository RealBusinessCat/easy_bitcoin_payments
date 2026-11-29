//! A whole-watcher simulator: a pretend shop run through crashes, outages and database
//! failures, with the rules that must hold checked after every step.
//!
//! Where `fuzz_payment_streams_...` (in the parent module) feeds the watcher random streams
//! of payments, this adds the bad days a real server has:
//! - the wallet goes off for a while and comes back;
//! - the server restarts (a new watcher on the same database, its memory empty);
//! - the database refuses to save one payment, or refuses to save where the watcher has got
//!   to, or refuses to queue the shop's notification (as a full disk or a crash would);
//! - the same coin is reported again, twice in one read, in a new order each read, and later
//!   with a confirmation added;
//! - time passes: invoices expire, some are cancelled, the late window closes.
//!
//! After every step it checks, from the database alone:
//! - a coin is counted at most once, only to the invoice whose address it was sent to, and
//!   only with the amount the wallet reported;
//! - a coin is never both counted and written down as not counted;
//! - each invoice's received total is exactly the sum of its counted coins, and it is settled
//!   exactly when that sum reaches the amount due;
//! - nothing goes backwards: counted coins stay counted, totals never fall, a settled invoice
//!   stays settled.
//!
//! At the end, with every fault removed and a few clean checks run, it also checks:
//! - every coin the wallet ever received is counted to an order or written down for the owner,
//!   and the two add up to exactly what the wallet received (no sat unexplained);
//! - the shop was told once about each invoice that was paid, even where the first attempt
//!   to queue the notice failed.
//!
//! The cases come from fixed seeds, so a failure names its case number and repeats with the
//! same `EBP_FUZZ_CASES`. Every `cargo test` runs a quick number; the weekly fuzz job runs many.

use super::*;
use crate::invoice::NewInvoice;
use crate::models::Rail;
use crate::wallet::{AspStatus, ReceiveAddresses, WalletError, WalletHealth};
use std::collections::HashMap;

struct SimInner {
    /// Every coin the wallet was ever sent (the truth the books are checked against).
    history: Vec<WalletPayment>,
    /// While true, the wallet does not answer.
    down: bool,
    rng: crate::fuzz::Rng,
}

/// A pretend wallet: it reports its whole history on every read, in a new order each time and
/// sometimes with a coin listed twice (as the real one lists everything every time), and it
/// can be switched off.
struct SimWallet {
    inner: Mutex<SimInner>,
}

impl SimWallet {
    fn new(case: u64) -> Arc<SimWallet> {
        Arc::new(SimWallet {
            inner: Mutex::new(SimInner {
                history: Vec::new(),
                down: false,
                rng: crate::fuzz::Rng::for_case(0x514D_5741_4C4C_4554, case),
            }),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, SimInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn receive(&self, payment: WalletPayment) {
        self.lock().history.push(payment);
    }

    fn set_down(&self, down: bool) {
        self.lock().down = down;
    }

    fn is_down(&self) -> bool {
        self.lock().down
    }

    fn history(&self) -> Vec<WalletPayment> {
        self.lock().history.clone()
    }

    /// A coin listed earlier now shows as confirmed (nothing else about it changes).
    fn confirm(&self, index: usize, at: i64) {
        if let Some(coin) = self.lock().history.get_mut(index) {
            coin.confirmed_at = Some(at);
        }
    }
}

impl WalletAdapter for SimWallet {
    fn receive_addresses(&self, invoice_id: &str) -> Result<ReceiveAddresses, WalletError> {
        Ok(ReceiveAddresses {
            ark_address: format!("ark1q{invoice_id}"),
        })
    }

    fn balance_sats(&self) -> Result<i64, WalletError> {
        Ok(0)
    }

    fn poll_payments(&self, _since: i64) -> Result<Vec<WalletPayment>, WalletError> {
        let mut guard = self.lock();
        if guard.down {
            return Err(WalletError::Unavailable(
                "simulated: the wallet is off".into(),
            ));
        }
        let mut out = guard.history.clone();
        for k in (1..out.len()).rev() {
            let j = guard.rng.below(k as u64 + 1) as usize;
            out.swap(k, j);
        }
        if !out.is_empty() && guard.rng.below(4) == 0 {
            let again = out[guard.rng.below(out.len() as u64) as usize].clone();
            out.push(again);
        }
        Ok(out)
    }

    fn health(&self) -> WalletHealth {
        WalletHealth {
            reachable: !self.is_down(),
            balance_sats: Some(0),
            asp: AspStatus::Ok,
            detail: "simulated".into(),
        }
    }
}

fn new_watcher(db: &Db, wallet: &Arc<SimWallet>) -> PollingWatcher {
    let wallet: Arc<dyn WalletAdapter> = wallet.clone();
    PollingWatcher::new(
        wallet,
        db.clone(),
        Arc::new(WebhookEmitter::new(1)),
        Duration::from_secs(1),
        604_800,
    )
}

/// What names a coin: its VTXO id, or for an on-chain coin its transaction id.
fn coin_key(p: &WalletPayment) -> String {
    p.vtxo_id
        .clone()
        .or_else(|| p.txid.clone())
        .unwrap_or_default()
}

async fn run_sql(db: &Db, sql: String) {
    db.call(move |c| {
        c.execute_batch(&sql)?;
        Ok(())
    })
    .await
    .unwrap();
}

/// Take away every fault the simulator can put in the database.
async fn heal(db: &Db) {
    run_sql(
        db,
        "DROP TRIGGER IF EXISTS sim_no_save;
         DROP TRIGGER IF EXISTS sim_no_park;
         DROP TRIGGER IF EXISTS sim_no_cursor_new;
         DROP TRIGGER IF EXISTS sim_no_cursor_change;
         DROP TRIGGER IF EXISTS sim_no_notice;"
            .to_string(),
    )
    .await;
}

/// One invoice of the pretend shop: its id, the address it was given, its amount due.
struct Inv {
    id: String,
    address: String,
    amount: i64,
}

/// What the checks have seen so far, so that "nothing goes backwards" can be checked.
#[derive(Default)]
struct Seen {
    counted: HashSet<String>,
    parked: HashSet<String>,
    paid: HashMap<String, i64>,
    settled: HashSet<String>,
}

async fn counted_rows(db: &Db) -> Vec<(String, String, i64)> {
    db.call(|c| {
        let mut st = c.prepare(
            "SELECT p.vtxo_id, i.ark_address, p.amount_sats
             FROM payments p JOIN invoices i ON i.id = p.invoice_id",
        )?;
        let v = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    })
    .await
    .unwrap()
}

async fn parked_rows(db: &Db) -> Vec<(String, i64)> {
    db.call(|c| {
        let mut st = c.prepare(
            "SELECT COALESCE(vtxo_id, txid), amount_sats FROM unmatched_payments
             WHERE vtxo_id IS NOT NULL OR txid IS NOT NULL",
        )?;
        let v = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    })
    .await
    .unwrap()
}

async fn invoice_rows(db: &Db) -> Vec<(String, String, i64)> {
    db.call(|c| {
        let mut st = c.prepare("SELECT id, status, paid_sats FROM invoices")?;
        let v = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    })
    .await
    .unwrap()
}

async fn notices(db: &Db, invoice_id: String, event: &'static str) -> i64 {
    db.call(move |c| {
        Ok(c.query_row(
            "SELECT COUNT(*) FROM webhook_deliveries WHERE invoice_id = ?1 AND event = ?2",
            rusqlite::params![invoice_id, event],
            |r| r.get(0),
        )?)
    })
    .await
    .unwrap()
}

/// The rules that must hold at every moment (and, with `last`, once everything has settled).
async fn check(db: &Db, wallet: &SimWallet, invs: &[Inv], seen: &mut Seen, last: bool, ctx: &str) {
    let history = wallet.history();
    let counted = counted_rows(db).await;
    let parked = parked_rows(db).await;
    let rows = invoice_rows(db).await;

    let mut counted_now = HashSet::new();
    for (vtxo, addr, sats) in &counted {
        assert!(
            counted_now.insert(vtxo.clone()),
            "coin {vtxo} counted twice: {ctx}"
        );
        let Some(coin) = history
            .iter()
            .find(|h| h.vtxo_id.as_deref() == Some(vtxo.as_str()))
        else {
            panic!("coin {vtxo} counted but the wallet never received it: {ctx}");
        };
        assert_eq!(
            &coin.address, addr,
            "coin {vtxo} counted to another invoice's address: {ctx}"
        );
        assert_eq!(
            coin.amount_sats, *sats,
            "coin {vtxo} counted with an amount the wallet did not report: {ctx}"
        );
        assert!(
            !matches!(coin.rail, Rail::Onchain),
            "an on-chain coin {vtxo} was counted to an order: {ctx}"
        );
    }

    let mut parked_now = HashSet::new();
    for (vtxo, sats) in &parked {
        assert!(
            parked_now.insert(vtxo.clone()),
            "coin {vtxo} written down twice: {ctx}"
        );
        assert!(
            !counted_now.contains(vtxo),
            "coin {vtxo} both counted and written down as not counted: {ctx}"
        );
        let coin = history.iter().find(|h| coin_key(h) == *vtxo);
        assert!(
            coin.is_some_and(|c| c.amount_sats == *sats),
            "coin {vtxo} written down with an amount the wallet did not report: {ctx}"
        );
    }

    for inv in invs {
        let (status, paid) = rows
            .iter()
            .find(|r| r.0 == inv.id)
            .map(|r| (r.1.clone(), r.2))
            .expect("the invoice row exists");
        let sum: i64 = counted
            .iter()
            .filter(|r| r.1 == inv.address)
            .map(|r| r.2)
            .sum();
        assert_eq!(
            paid, sum,
            "{}: received total vs counted coins: {ctx}",
            inv.id
        );
        let settled = status == "paid" || status == "overpaid";
        assert_eq!(
            settled,
            sum >= inv.amount,
            "{}: status {status} with {sum} of {} received: {ctx}",
            inv.id,
            inv.amount
        );
        if status == "paid" {
            assert_eq!(sum, inv.amount, "{}: paid but not exactly: {ctx}", inv.id);
        }
        if status == "underpaid" {
            assert!(sum > 0 && sum < inv.amount, "{}: underpaid: {ctx}", inv.id);
        }
        let before = seen.paid.get(&inv.id).copied().unwrap_or(0);
        assert!(
            paid >= before,
            "{}: received total fell from {before} to {paid}: {ctx}",
            inv.id
        );
        assert!(
            settled || !seen.settled.contains(&inv.id),
            "{}: a settled invoice became {status}: {ctx}",
            inv.id
        );
        seen.paid.insert(inv.id.clone(), paid);
        if settled {
            seen.settled.insert(inv.id.clone());
        }
    }

    for v in &seen.counted {
        assert!(
            counted_now.contains(v),
            "coin {v} was counted and then no longer is: {ctx}"
        );
    }
    for v in &seen.parked {
        assert!(
            parked_now.contains(v),
            "coin {v} was written down and then no longer is: {ctx}"
        );
    }
    seen.counted = counted_now;
    seen.parked = parked_now;

    if !last {
        return;
    }

    // Everything has settled: no coin may be missing, and the books must add up.
    let mut received = 0i64;
    for coin in &history {
        let v = coin_key(coin);
        received += coin.amount_sats;
        assert!(
            seen.counted.contains(&v) || seen.parked.contains(&v),
            "coin {v} was neither counted nor written down: {ctx}"
        );
    }
    let on_orders: i64 = counted.iter().map(|r| r.2).sum();
    let written_down: i64 = parked.iter().map(|r| r.1).sum();
    assert_eq!(
        received,
        on_orders + written_down,
        "the wallet received {received} sats, orders hold {on_orders}, the owner's list holds {written_down}: {ctx}"
    );
    for inv in invs {
        let status = rows
            .iter()
            .find(|r| r.0 == inv.id)
            .map(|r| r.1.clone())
            .expect("the invoice row exists");
        let event = match status.as_str() {
            "paid" => "invoice.paid",
            "overpaid" => "invoice.overpaid",
            _ => continue,
        };
        assert_eq!(
            notices(db, inv.id.clone(), event).await,
            1,
            "{}: the shop must be told once that it is {status}: {ctx}",
            inv.id
        );
    }
}

/// A fault is only a fault until it is removed: at the start of each step it may be.
const HEAL_ONE_IN: u64 = 3;

#[tokio::test]
async fn fuzz_simulated_shop_survives_crashes_outages_and_database_faults() {
    for case in 0..crate::fuzz::cases(40).min(20_000) {
        let mut rng = crate::fuzz::Rng::for_case(0x51D_0001, case);
        let db = Db::open(":memory:").unwrap();
        let (store, _, _) = db
            .call(|conn| store::create(conn, "Shop", None))
            .await
            .unwrap();
        let store_id = store.id.clone();
        db.call(move |c| {
            store::set_webhook(c, &store_id, Some("https://shop.example.com/hook"), true)
                .map(|_| ())
        })
        .await
        .unwrap();

        let n_inv = 2 + rng.below(4) as usize;
        let mut invs = Vec::new();
        for i in 0..n_inv {
            let amount = 1_000 + rng.below(49_000) as i64;
            let (id, address) = (format!("inv_{i}"), format!("ark1qinv_{i}"));
            invs.push(Inv {
                id: id.clone(),
                address: address.clone(),
                amount,
            });
            let store_id = store.id.clone();
            db.call(move |conn| {
                invoice::insert(
                    conn,
                    &NewInvoice {
                        id,
                        store_id,
                        order_id: Some(format!("wc-{i}")),
                        amount_sats: amount,
                        fiat_currency: None,
                        fiat_amount: None,
                        rate: None,
                        rate_source: None,
                        rate_locked_at: None,
                        ark_address: address,
                        expires_at: now_unix() + 1200,
                        confs_required: 1,
                        metadata_json: "{}".to_string(),
                    },
                )
            })
            .await
            .unwrap();
        }

        let wallet = SimWallet::new(case);
        let mut watcher = new_watcher(&db, &wallet);
        let mut seen = Seen::default();
        let mut story: Vec<String> = Vec::new();
        let steps = 4 + rng.below(30);

        for step in 0..steps {
            if rng.below(HEAL_ONE_IN) == 0 {
                heal(&db).await;
            }
            if wallet.is_down() && rng.below(2) == 0 {
                wallet.set_down(false);
            }
            let now = now_unix();
            let target = rng.below(n_inv as u64) as usize;
            let what = match rng.below(13) {
                0..=4 => {
                    // A payment to one of the invoices: part, exact or over.
                    let amount = invs[target].amount;
                    let sats = match rng.below(3) {
                        0 => 1 + rng.below(amount as u64) as i64,
                        1 => amount,
                        _ => amount + 1 + rng.below(5_000) as i64,
                    };
                    wallet.receive(WalletPayment {
                        address: invs[target].address.clone(),
                        rail: Rail::Ark,
                        amount_sats: sats,
                        vtxo_id: Some(format!("v{case}_{step}")),
                        txid: None,
                        detected_at: now - rng.below(120) as i64,
                        confirmed_at: None,
                    });
                    format!("{sats} sats to {}", invs[target].id)
                }
                5 => {
                    wallet.receive(WalletPayment {
                        address: format!("ark1qstranger{}", rng.below(3)),
                        rail: Rail::Ark,
                        amount_sats: 1 + rng.below(10_000) as i64,
                        vtxo_id: Some(format!("v{case}_{step}")),
                        txid: None,
                        detected_at: now,
                        confirmed_at: None,
                    });
                    "money from a stranger".to_string()
                }
                6 => {
                    wallet.receive(WalletPayment {
                        address: invs[target].address.clone(),
                        rail: Rail::Onchain,
                        amount_sats: 1 + rng.below(10_000) as i64,
                        vtxo_id: None,
                        txid: Some(format!("t{case}_{step}")),
                        detected_at: now,
                        confirmed_at: None,
                    });
                    format!("an on-chain coin to {}", invs[target].id)
                }
                7 => {
                    let n = wallet.history().len();
                    if n > 0 {
                        wallet.confirm(rng.below(n as u64) as usize, now);
                    }
                    "a coin shows as confirmed".to_string()
                }
                8 => {
                    wallet.set_down(true);
                    "the wallet goes off".to_string()
                }
                9 => {
                    // The database will not save the newest coin (or park it).
                    let id = wallet
                        .history()
                        .last()
                        .and_then(|c| c.vtxo_id.clone())
                        .unwrap_or_default();
                    run_sql(
                        &db,
                        format!(
                            "DROP TRIGGER IF EXISTS sim_no_save;
                             DROP TRIGGER IF EXISTS sim_no_park;
                             CREATE TRIGGER sim_no_save BEFORE INSERT ON payments
                               WHEN NEW.vtxo_id = '{id}'
                               BEGIN SELECT RAISE(ABORT, 'simulated: disk full'); END;
                             CREATE TRIGGER sim_no_park BEFORE INSERT ON unmatched_payments
                               WHEN NEW.vtxo_id = '{id}'
                               BEGIN SELECT RAISE(ABORT, 'simulated: disk full'); END;"
                        ),
                    )
                    .await;
                    format!("the database refuses coin {id}")
                }
                10 => {
                    // The server dies after counting payments but before it notes how far it got.
                    run_sql(
                        &db,
                        "DROP TRIGGER IF EXISTS sim_no_cursor_new;
                         DROP TRIGGER IF EXISTS sim_no_cursor_change;
                         CREATE TRIGGER sim_no_cursor_new BEFORE INSERT ON settings
                           WHEN NEW.key = 'watcher.history_cursor'
                           BEGIN SELECT RAISE(ABORT, 'simulated: crash'); END;
                         CREATE TRIGGER sim_no_cursor_change BEFORE UPDATE ON settings
                           WHEN NEW.key = 'watcher.history_cursor'
                           BEGIN SELECT RAISE(ABORT, 'simulated: crash'); END;"
                            .to_string(),
                    )
                    .await;
                    "a crash before the cursor is saved".to_string()
                }
                11 => {
                    // The shop's notification cannot be queued for now.
                    run_sql(
                        &db,
                        "DROP TRIGGER IF EXISTS sim_no_notice;
                         CREATE TRIGGER sim_no_notice BEFORE INSERT ON webhook_deliveries
                           BEGIN SELECT RAISE(ABORT, 'simulated: disk full'); END;"
                            .to_string(),
                    )
                    .await;
                    "the notice to the shop cannot be queued".to_string()
                }
                _ => {
                    if rng.below(2) == 0 {
                        // Time passes: every deadline moves closer, up to past the late window.
                        let by = [30i64, 1_300, 4_000, 11_000][rng.below(4) as usize];
                        db.call(move |c| {
                            c.execute("UPDATE invoices SET expires_at = expires_at - ?1", [by])?;
                            Ok(())
                        })
                        .await
                        .unwrap();
                        format!("{by} seconds pass")
                    } else {
                        let (store_id, id) = (store.id.clone(), invs[target].id.clone());
                        let said = format!("{} is cancelled", invs[target].id);
                        let _ = db
                            .call(move |c| invoice::cancel(c, &store_id, &id).map(|_| ()))
                            .await;
                        said
                    }
                }
            };
            story.push(format!("{step}: {what}"));

            if rng.below(5) != 0 {
                let _ = watcher.tick().await;
            }
            if rng.below(6) == 0 {
                // A restart: a new watcher on the same database, its memory empty.
                watcher = new_watcher(&db, &wallet);
                story.push(format!("{step}: restart"));
            }
            let ctx = format!(
                "case {case} (EBP_FUZZ_CASES to repeat), story {story:?}, wallet {:?}",
                wallet.history()
            );
            check(&db, &wallet, &invs, &mut seen, false, &ctx).await;
        }

        // Every fault gone, the wallet back, the server restarted: a few clean checks.
        heal(&db).await;
        wallet.set_down(false);
        watcher = new_watcher(&db, &wallet);
        for round in 0..3 {
            watcher.tick().await.unwrap_or_else(|e| {
                panic!("case {case}: clean check {round} failed: {e}; story {story:?}")
            });
        }
        let ctx = format!(
            "case {case} (EBP_FUZZ_CASES to repeat), story {story:?}, wallet {:?}",
            wallet.history()
        );
        check(&db, &wallet, &invs, &mut seen, true, &ctx).await;
    }
}
