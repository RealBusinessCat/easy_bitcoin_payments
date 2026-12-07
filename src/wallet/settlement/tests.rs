use super::*;
use crate::wallet::barkd::mock;

fn test_config(destination: Option<&str>) -> Arc<Config> {
    Arc::new(Config {
        settlement_destination: destination.map(str::to_string),
        renewal_lead_time_secs: 604_800,
        ..Config::default()
    })
}

/// An engine that sends to `destination` (none: sweeping stays off).
fn test_engine(
    client: crate::wallet::barkd::BarkdClient,
    db: Db,
    destination: Option<&str>,
) -> SettlementEngine {
    SettlementEngine::new(client, db, test_config(destination))
}

#[tokio::test]
async fn sweeps_to_the_payout_address_saved_in_settings() {
    let (base, recorded) = mock::spawn(|req| {
        match req.route() {
        "/api/v1/wallet/vtxos" => (
            200,
            r#"[{"id": "v1", "amount_sat": 150000, "expires_at": 9999999999, "state": {"type": "spendable"}}]"#.to_string(),
        ),
        "/api/v1/onchain/balance" => (200, r#"{"total_sat": 20000, "trusted_spendable_sat": 20000, "confirmed_sat": 20000}"#.to_string()),
        "/api/v1/wallet/balance" => (200, r#"{"spendable_sat": 150000}"#.to_string()),
        "/api/v1/wallet/send" => (200, r#"{"sent": true}"#.to_string()),
        _ => (404, "{}".to_string()),
    }
    });
    let client =
        crate::wallet::barkd::BarkdClient::new(crate::wallet::barkd::BarkdConfig::new(&base, "t"))
            .unwrap();
    let db = Db::open(":memory:").unwrap();
    // No address in the server configuration; one saved through the page.
    db.call(|c| {
        crate::payout::set_initial(
            c,
            "tark1pe2tczy3pqflsjdvj46amgam8k4j4dxwd4wxgd39jfawf8caj9g7z2wy9d6dlzqq209rjh",
            "test",
        )
    })
    .await
    .unwrap();
    let engine = test_engine(client, db.clone(), None);
    let report = engine.tick().await.unwrap();
    assert_eq!(report.swept_sats, Some(150_000));
    let destination = {
        let requests = recorded.lock().unwrap();
        let send = requests
            .iter()
            .find(|r| r.route() == "/api/v1/wallet/send")
            .expect("send recorded");
        let body: serde_json::Value = serde_json::from_str(&send.body).unwrap();
        body["destination"].clone()
    };
    assert_eq!(
        destination,
        "tark1pe2tczy3pqflsjdvj46amgam8k4j4dxwd4wxgd39jfawf8caj9g7z2wy9d6dlzqq209rjh"
    );
}

#[tokio::test]
async fn sweeps_the_whole_till_via_ark_send() {
    let (base, recorded) = mock::spawn(|req| {
        match req.route() {
        "/api/v1/wallet/vtxos" => (
            200,
            r#"[{"id": "v1", "amount_sat": 150000, "expires_at": 9999999999, "state": {"type": "spendable"}}]"#.to_string(),
        ),
        "/api/v1/onchain/balance" => (200, r#"{"total_sat": 20000, "trusted_spendable_sat": 20000, "confirmed_sat": 20000}"#.to_string()),
        "/api/v1/wallet/balance" => (
            200,
            r#"{"spendable_sat": 150000}"#.to_string(),
        ),
        "/api/v1/wallet/send" => (200, r#"{"sent": true}"#.to_string()),
        _ => (404, "{}".to_string()),
    }
    });
    let client =
        crate::wallet::barkd::BarkdClient::new(crate::wallet::barkd::BarkdConfig::new(&base, "t"))
            .unwrap();
    let db = Db::open(":memory:").unwrap();
    let engine = test_engine(
        client,
        db.clone(),
        Some("tark1pe2tczy3pqflsjdvj46amgam8k4j4dxwd4wxgd39jfawf8caj9g7z2wy9d6dlzqq209rjh"),
    );
    let report = engine.tick().await.unwrap();
    assert_eq!(report.swept_sats, Some(150_000));

    // Scope the guard so it is dropped before the awaited DB call below
    // (clippy::await_holding_lock; also just correct hygiene).
    let (send_is_post, destination, amount_sats) = {
        let requests = recorded.lock().unwrap();
        let send = requests
            .iter()
            .find(|r| r.route() == "/api/v1/wallet/send")
            .expect("send recorded");
        let body: serde_json::Value = serde_json::from_str(&send.body).unwrap();
        (
            send.method == "POST",
            body["destination"].clone(),
            body["amount_sat"].clone(),
        )
    };
    assert!(send_is_post);
    assert_eq!(
        destination,
        "tark1pe2tczy3pqflsjdvj46amgam8k4j4dxwd4wxgd39jfawf8caj9g7z2wy9d6dlzqq209rjh"
    );
    assert_eq!(amount_sats, 150_000);

    let rows: i64 = db
        .call(|conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM settlements WHERE kind = 'sweep_ark' AND status = 'broadcast' AND amount_sats = 150000",
                [],
                |r| r.get(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(rows, 1);
}

#[tokio::test]
async fn an_address_for_the_wrong_network_is_refused_and_nothing_is_sent() {
    let (base, recorded) = mock::spawn(|req| {
        match req.route() {
        "/api/v1/wallet/vtxos" => (
            200,
            r#"[{"id": "v1", "amount_sat": 150000, "expires_at": 9999999999, "state": {"type": "spendable"}}]"#.to_string(),
        ),
        "/api/v1/onchain/balance" => (200, r#"{"total_sat": 20000, "trusted_spendable_sat": 20000, "confirmed_sat": 20000}"#.to_string()),
        "/api/v1/wallet/balance" => (
            200,
            r#"{"spendable_sat": 150000}"#.to_string(),
        ),
        "/api/v1/wallet/send" => (200, r#"{"sent": true}"#.to_string()),
        "/api/v1/wallet/offboard/vtxos" => (200, r#"{"ok": true}"#.to_string()),
        _ => (404, "{}".to_string()),
    }
    });
    let client =
        crate::wallet::barkd::BarkdClient::new(crate::wallet::barkd::BarkdConfig::new(&base, "t"))
            .unwrap();
    let db = Db::open(":memory:").unwrap();
    // A real-money (mainnet) address on a test-mode server.
    let engine = test_engine(
        client,
        db.clone(),
        Some("bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4"),
    );
    let report = engine.tick().await.unwrap();
    assert_eq!(report.swept_sats, None);
    assert!(report
        .sweep_refused
        .as_deref()
        .unwrap_or("")
        .contains("test mode"));
    {
        let requests = recorded.lock().unwrap();
        assert!(
            !requests
                .iter()
                .any(|r| r.route().contains("send") || r.route().contains("offboard")),
            "nothing may be sent to a refused address"
        );
    }
    let rows: i64 = db
        .call(|conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM settlements WHERE kind = 'sweep_refused' AND status = 'failed'",
                [],
                |r| r.get(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(rows, 1);
    // A second tick does not pile up identical rows.
    engine.tick().await.unwrap();
    let rows: i64 = db
        .call(|conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM settlements WHERE kind = 'sweep_refused'",
                [],
                |r| r.get(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(rows, 1);
}

/// A refusal that stopped mattering (nothing left to send) and then comes
/// back is recorded again: Home and the alerts must not miss the second one.
#[tokio::test]
async fn a_refusal_that_comes_back_after_a_quiet_spell_is_recorded_again() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let high = Arc::new(AtomicBool::new(true));
    let high_in_mock = high.clone();
    let (base, _recorded) = mock::spawn(move |req| {
        match req.route() {
        "/api/v1/wallet/vtxos" => (
            200,
            r#"[{"id": "v1", "amount_sat": 150000, "expires_at": 9999999999, "state": {"type": "spendable"}}]"#.to_string(),
        ),
        "/api/v1/onchain/balance" => (200, r#"{"total_sat": 20000, "trusted_spendable_sat": 20000, "confirmed_sat": 20000}"#.to_string()),
        "/api/v1/wallet/balance" => {
            let sats = if high_in_mock.load(Ordering::SeqCst) { 150_000 } else { 1_000 };
            (200, format!(r#"{{"spendable_sat": {sats}}}"#))
        }
        _ => (404, "{}".to_string()),
    }
    });
    let client =
        crate::wallet::barkd::BarkdClient::new(crate::wallet::barkd::BarkdConfig::new(&base, "t"))
            .unwrap();
    let db = Db::open(":memory:").unwrap();
    // A real-money address on a test-mode server: always refused.
    let engine = test_engine(
        client,
        db.clone(),
        Some("bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4"),
    );
    let count = |db: Db| async move {
        db.call(|conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM settlements WHERE kind = 'sweep_refused'",
                [],
                |r| r.get::<_, i64>(0),
            )?)
        })
        .await
        .unwrap()
    };
    engine.tick().await.unwrap();
    engine.tick().await.unwrap();
    assert_eq!(count(db.clone()).await, 1, "the same refusal is one line");
    // The balance falls under the minimum: nothing to send for a while.
    high.store(false, Ordering::SeqCst);
    engine.tick().await.unwrap();
    // Money arrives again and the same address is refused again.
    high.store(true, Ordering::SeqCst);
    engine.tick().await.unwrap();
    assert_eq!(
        count(db.clone()).await,
        2,
        "the returning refusal is recorded"
    );
}

/// A send that keeps failing is one line that stays fresh, not a new line
/// every cycle; a new reason or a success in between starts a new line.
#[tokio::test]
async fn a_send_that_keeps_failing_is_one_line_that_stays_fresh() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    // 0 = error A, 1 = error B, 2 = the send works.
    let mode = Arc::new(AtomicUsize::new(0));
    let mode_in_mock = mode.clone();
    let (base, _recorded) = mock::spawn(move |req| {
        match req.route() {
        "/api/v1/wallet/vtxos" => (
            200,
            r#"[{"id": "v1", "amount_sat": 150000, "expires_at": 9999999999, "state": {"type": "spendable"}}]"#.to_string(),
        ),
        "/api/v1/onchain/balance" => (200, r#"{"total_sat": 20000, "trusted_spendable_sat": 20000, "confirmed_sat": 20000}"#.to_string()),
        "/api/v1/wallet/balance" => (200, r#"{"spendable_sat": 150000}"#.to_string()),
        "/api/v1/wallet/send" => match mode_in_mock.load(Ordering::SeqCst) {
            0 => (500, "problem A".to_string()),
            1 => (500, "problem B".to_string()),
            _ => (200, r#"{"sent": true}"#.to_string()),
        },
        _ => (404, "{}".to_string()),
    }
    });
    let client =
        crate::wallet::barkd::BarkdClient::new(crate::wallet::barkd::BarkdConfig::new(&base, "t"))
            .unwrap();
    let db = Db::open(":memory:").unwrap();
    let engine = test_engine(
        client,
        db.clone(),
        Some("tark1pe2tczy3pqflsjdvj46amgam8k4j4dxwd4wxgd39jfawf8caj9g7z2wy9d6dlzqq209rjh"),
    );
    let count = |status: &'static str| {
        let db = db.clone();
        async move {
            db.call(move |conn| {
                Ok(conn.query_row(
                    "SELECT COUNT(*) FROM settlements WHERE kind = 'sweep_ark' AND status = ?1",
                    params![status],
                    |r| r.get::<_, i64>(0),
                )?)
            })
            .await
            .unwrap()
        }
    };

    // The same failure three times in a row: one line.
    for _ in 0..3 {
        let report = engine.tick().await.unwrap();
        assert_eq!(report.swept_sats, None);
    }
    assert_eq!(count("failed").await, 1);

    // Make that line old, then fail again: still one line, and it is
    // fresh again (so Home still shows the failure as the latest event).
    db.call(|conn| {
        conn.execute("UPDATE settlements SET created_at = created_at - 1000", [])?;
        Ok(())
    })
    .await
    .unwrap();
    engine.tick().await.unwrap();
    assert_eq!(count("failed").await, 1);
    let newest: i64 = db
        .call(|conn| {
            Ok(conn.query_row("SELECT MAX(created_at) FROM settlements", [], |r| r.get(0))?)
        })
        .await
        .unwrap();
    assert!(
        newest >= now_unix() - 100,
        "the repeated failure was not refreshed"
    );

    // A different reason is a new line.
    mode.store(1, Ordering::SeqCst);
    engine.tick().await.unwrap();
    assert_eq!(count("failed").await, 2);

    // The send works: a sent line. Failing again with the first reason is
    // a new line, because something else happened in between.
    mode.store(2, Ordering::SeqCst);
    let report = engine.tick().await.unwrap();
    assert_eq!(report.swept_sats, Some(150_000));
    assert_eq!(count("broadcast").await, 1);
    mode.store(0, Ordering::SeqCst);
    engine.tick().await.unwrap();
    assert_eq!(count("failed").await, 3);
}

#[tokio::test]
async fn onchain_destinations_offboard_only_the_excess_vtxos() {
    let (base, recorded) = mock::spawn(|req| {
        match req.route() {
        "/api/v1/wallet/vtxos" => (
            200,
            r#"[{"id": "v1", "amount_sat": 150000, "expires_at": 9999999999, "state": {"type": "spendable"}}]"#.to_string(),
        ),
        "/api/v1/onchain/balance" => (200, r#"{"total_sat": 20000, "trusted_spendable_sat": 20000, "confirmed_sat": 20000}"#.to_string()),
        "/api/v1/wallet/balance" => (
            200,
            r#"{"spendable_sat": 150000}"#.to_string(),
        ),
        "/api/v1/fees/onchain" => (200, r#"{"fast_sat_per_vb": 20, "regular_sat_per_vb": 10, "slow_sat_per_vb": 5}"#.to_string()),
        "/api/v1/wallet/offboard/vtxos" => (200, "{}".to_string()),
        _ => (404, "{}".to_string()),
    }
    });
    let client =
        crate::wallet::barkd::BarkdClient::new(crate::wallet::barkd::BarkdConfig::new(&base, "t"))
            .unwrap();
    let db = Db::open(":memory:").unwrap();
    let engine = test_engine(
        client,
        db.clone(),
        Some("tb1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx"),
    );
    let report = engine.tick().await.unwrap();
    assert_eq!(report.swept_sats, Some(150_000));

    let requests = recorded.lock().unwrap();
    let offboard = requests
        .iter()
        .find(|r| r.route() == "/api/v1/wallet/offboard/vtxos")
        .expect("offboard recorded");
    assert_eq!(offboard.method, "POST");
    let body: serde_json::Value = serde_json::from_str(&offboard.body).unwrap();
    assert_eq!(
        body["address"],
        "tb1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx"
    );
    assert_eq!(body["vtxos"][0], "v1");
    assert!(
        !requests
            .iter()
            .any(|r| r.route() == "/api/v1/wallet/offboard/all"),
        "must not offboard the whole till"
    );
}

#[tokio::test]
async fn money_on_the_server_for_emergency_fees_is_never_moved_by_a_sweep() {
    // 20,000 sats of regular Bitcoin sit on the server (the money an
    // emergency withdrawal would pay its fees from). A sweep, manual or
    // automatic, may only offboard Ark coins: nothing may touch that balance.
    let (base, recorded) = mock::spawn(|req| {
        match req.route() {
        "/api/v1/wallet/vtxos" => (
            200,
            r#"[{"id": "v1", "amount_sat": 150000, "expires_at": 9999999999, "state": {"type": "spendable"}}]"#.to_string(),
        ),
        "/api/v1/onchain/balance" => (200, r#"{"total_sat": 20000, "trusted_spendable_sat": 20000, "confirmed_sat": 20000}"#.to_string()),
        "/api/v1/wallet/balance" => (200, r#"{"spendable_sat": 150000}"#.to_string()),
        "/api/v1/fees/onchain" => (200, r#"{"fast_sat_per_vb": 20, "regular_sat_per_vb": 10, "slow_sat_per_vb": 5}"#.to_string()),
        "/api/v1/wallet/offboard/vtxos" => (200, "{}".to_string()),
        _ => (404, "{}".to_string()),
    }
    });
    let client =
        crate::wallet::barkd::BarkdClient::new(crate::wallet::barkd::BarkdConfig::new(&base, "t"))
            .unwrap();
    let db = Db::open(":memory:").unwrap();
    let engine = test_engine(
        client,
        db.clone(),
        Some("tb1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx"),
    );
    engine.tick().await.unwrap();
    engine.sweep_now().await.unwrap();

    let requests = recorded.lock().unwrap();
    let moving: Vec<String> = requests
        .iter()
        .filter(|r| r.method != "GET")
        .map(|r| r.route().to_string())
        .filter(|r| r != "/api/v1/onchain/sync")
        .collect();
    assert!(
        moving.iter().all(|r| r == "/api/v1/wallet/offboard/vtxos"),
        "a sweep may only offboard Ark coins, saw {moving:?}"
    );
    for banned in [
        "/onchain/drain",
        "/onchain/send",
        "/wallet/offboard/all",
        "/exits/",
    ] {
        assert!(
            !requests
                .iter()
                .any(|r| r.method != "GET" && r.route().contains(banned)),
            "a sweep must never POST to {banned}"
        );
    }
}

// ---- the journal for sends whose outcome is unknown ----

const JOURNAL_ARK: &str =
    "tark1pe2tczy3pqflsjdvj46amgam8k4j4dxwd4wxgd39jfawf8caj9g7z2wy9d6dlzqq209rjh";

/// A wallet holding 50,000 sats in one Ark coin. `send_mode`: 0 = the send
/// answer cannot be read (outcome unknown), 1 = refused (a clear no), 2 = ok.
/// `in_history` puts a matching send in the wallet's history.
fn journal_mock(
    send_mode: Arc<std::sync::atomic::AtomicUsize>,
    in_history: Arc<std::sync::atomic::AtomicBool>,
) -> (
    String,
    Arc<std::sync::Mutex<Vec<crate::wallet::barkd::mock::Recorded>>>,
) {
    use std::sync::atomic::Ordering;
    mock::spawn(move |req| {
        match req.route() {
        "/api/v1/wallet/vtxos" => (
            200,
            r#"[{"id": "v1", "amount_sat": 50000, "expires_at": 9999999999, "state": {"type": "spendable"}}]"#.to_string(),
        ),
        "/api/v1/onchain/balance" => (
            200,
            r#"{"total_sat": 0, "trusted_spendable_sat": 0}"#.to_string(),
        ),
        "/api/v1/wallet/balance" => (200, r#"{"spendable_sat": 50000}"#.to_string()),
        "/api/v1/wallet/rounds" => (200, "[]".to_string()),
        "/api/v1/wallet/send" => match send_mode.load(Ordering::SeqCst) {
            0 => (200, "this is not json".to_string()),
            1 => (400, r#"{"message": "bad destination"}"#.to_string()),
            _ => (200, r#"{"message": "ok"}"#.to_string()),
        },
        r if r.contains("history") => {
            if in_history.load(Ordering::SeqCst) {
                let now = chrono::Utc::now().to_rfc3339();
                (
                    200,
                    format!(
                        r#"[{{"intended_balance_sat": -50000, "status": "successful", "subsystem": {{"kind": "send"}}, "sent_to": [{{"destination": {{"type": "ark", "value": "{JOURNAL_ARK}"}}, "amount_sat": 50000}}], "time": {{"completed_at": "{now}"}}}}]"#
                    ),
                )
            } else {
                (200, "[]".to_string())
            }
        }
        _ => (404, "{}".to_string()),
    }
    })
}

fn sends(rec: &Arc<std::sync::Mutex<Vec<crate::wallet::barkd::mock::Recorded>>>) -> usize {
    rec.lock()
        .unwrap()
        .iter()
        .filter(|r| r.route() == "/api/v1/wallet/send")
        .count()
}

async fn journal_status(db: &Db) -> Vec<String> {
    db.call(|c| {
        let mut st = c.prepare("SELECT status FROM settlements ORDER BY created_at, rowid")?;
        let rows = st
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn an_unreadable_send_answer_is_unknown_pauses_every_send_and_alerts_once() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let mode = Arc::new(AtomicUsize::new(0));
    let hist = Arc::new(AtomicBool::new(false));
    let (base, rec) = journal_mock(mode.clone(), hist);
    let db = Db::open(":memory:").unwrap();
    let engine = engine_for(&base, &db, JOURNAL_ARK);
    let report = engine.tick().await.unwrap();
    assert!(report.swept_sats.is_none());
    assert!(report
        .sweep_refused
        .as_deref()
        .unwrap()
        .contains("may or may not"));
    assert_eq!(journal_status(&db).await, vec!["unknown"]);
    assert_eq!(sends(&rec), 1);
    // The send would work now, but nothing is sent while the outcome is unclear:
    // not by the timer, not by the button.
    mode.store(2, Ordering::SeqCst);
    engine.tick().await.unwrap();
    let report = engine.sweep_now().await.unwrap();
    assert!(report
        .sweep_refused
        .as_deref()
        .unwrap()
        .contains("may or may not"));
    assert_eq!(sends(&rec), 1, "an unknown send is never retried");
    assert!(db.call(|c| Ok(transfer_unknown_showing(c))).await.unwrap());
    let notices = db
        .call(|c| Ok(crate::settings::get(c, "alert_notices")?.unwrap_or_default()))
        .await
        .unwrap();
    assert_eq!(notices, "transfer_unknown");
}

#[tokio::test]
async fn the_owner_saying_it_did_not_arrive_lets_sending_resume() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let mode = Arc::new(AtomicUsize::new(0));
    let (base, rec) = journal_mock(mode.clone(), Arc::new(AtomicBool::new(false)));
    let db = Db::open(":memory:").unwrap();
    let engine = engine_for(&base, &db, JOURNAL_ARK);
    engine.tick().await.unwrap();
    mode.store(2, Ordering::SeqCst);
    assert!(db.call(|c| resolve_unsettled(c, false)).await.unwrap());
    assert!(
        !db.call(|c| resolve_unsettled(c, false)).await.unwrap(),
        "nothing left to settle"
    );
    assert_eq!(engine.tick().await.unwrap().swept_sats, Some(50_000));
    assert_eq!(sends(&rec), 2);
    assert_eq!(journal_status(&db).await, vec!["failed", "broadcast"]);
}

#[tokio::test]
async fn the_owner_saying_it_arrived_settles_it_as_sent() {
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    let mode = Arc::new(AtomicUsize::new(0));
    let (base, _rec) = journal_mock(mode, Arc::new(AtomicBool::new(false)));
    let db = Db::open(":memory:").unwrap();
    let engine = engine_for(&base, &db, JOURNAL_ARK);
    engine.tick().await.unwrap();
    assert!(db.call(|c| resolve_unsettled(c, true)).await.unwrap());
    assert_eq!(journal_status(&db).await, vec!["broadcast"]);
    assert!(!db.call(|c| Ok(transfer_unknown_showing(c))).await.unwrap());
}

#[tokio::test]
async fn one_matching_movement_in_the_wallet_history_settles_it_without_the_owner() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let mode = Arc::new(AtomicUsize::new(0));
    let hist = Arc::new(AtomicBool::new(false));
    let (base, rec) = journal_mock(mode.clone(), hist.clone());
    let db = Db::open(":memory:").unwrap();
    let engine = engine_for(&base, &db, JOURNAL_ARK);
    engine.tick().await.unwrap();
    assert_eq!(journal_status(&db).await, vec!["unknown"]);
    assert_eq!(sends(&rec), 1);
    // The wallet's history now shows the send going out.
    hist.store(true, Ordering::SeqCst);
    mode.store(1, Ordering::SeqCst); // any new send would be refused: only the settling is under test
    engine.tick().await.unwrap();
    // Settling ends this check: the coin list and balance were read before the history,
    // so nothing is sent from them (the next check reads everything fresh).
    assert_eq!(sends(&rec), 1, "no send in the same check that settled");
    let first: (String, String) = db
        .call(|c| {
            Ok(c.query_row(
                "SELECT status, detail FROM settlements ORDER BY created_at, rowid LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(first.0, "broadcast");
    assert!(first.1.contains("wallet history"), "{}", first.1);
    assert!(!db.call(|c| Ok(transfer_unknown_showing(c))).await.unwrap());
}

#[tokio::test]
async fn a_clear_refusal_is_a_plain_failure_and_leaves_no_unclear_line() {
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    let mode = Arc::new(AtomicUsize::new(1));
    let (base, rec) = journal_mock(mode, Arc::new(AtomicBool::new(false)));
    let db = Db::open(":memory:").unwrap();
    let engine = engine_for(&base, &db, JOURNAL_ARK);
    engine.tick().await.unwrap();
    engine.tick().await.unwrap();
    assert_eq!(
        journal_status(&db).await,
        vec!["failed"],
        "one line, no leftovers"
    );
    assert_eq!(sends(&rec), 2, "a clear no is retried as before");
    assert!(!db.call(|c| Ok(transfer_unknown_showing(c))).await.unwrap());
}

#[tokio::test]
async fn a_sending_line_left_by_a_restart_pauses_sends_until_settled() {
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    let mode = Arc::new(AtomicUsize::new(2));
    let (base, rec) = journal_mock(mode, Arc::new(AtomicBool::new(false)));
    let db = Db::open(":memory:").unwrap();
    db.call(|c| record_id(c, "sweep_ark", 50_000, JOURNAL_ARK, "sending", Some("{}")).map(|_| ()))
        .await
        .unwrap();
    let engine = engine_for(&base, &db, JOURNAL_ARK);
    let report = engine.tick().await.unwrap();
    assert!(report
        .sweep_refused
        .as_deref()
        .unwrap()
        .contains("may or may not"));
    assert_eq!(sends(&rec), 0);
    assert_eq!(journal_status(&db).await, vec!["unknown"]);
}

#[tokio::test]
async fn a_timeout_note_keeps_the_coin_list_readable() {
    let db = Db::open(":memory:").unwrap();
    let (coins, detail, n) = db
        .call(|conn| {
            let id = record_id(
                conn,
                "sweep_onchain",
                50_000,
                "tb1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx",
                "sending",
                Some(r#"{"vtxos": ["v1", "v2"]}"#),
            )?;
            mark_unknown(conn, &id, "request timed out after 30s")?;
            let coins = unsettled_send(conn)?.map(|u| u.vtxos).unwrap_or_default();
            let detail: String = conn.query_row(
                "SELECT detail FROM settlements WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )?;
            // A line whose detail was never JSON (or was empty) still gets its note.
            let odd = record_id(conn, "sweep_ark", 1_000, "x", "sending", Some("plain words"))?;
            mark_unknown(conn, &odd, "no answer")?;
            let empty = record_id(conn, "sweep_ark", 1_000, "x", "sending", None)?;
            mark_unknown(conn, &empty, "no answer")?;
            let n: i64 = conn.query_row(
                "SELECT COUNT(*) FROM settlements WHERE status = 'unknown' AND detail LIKE '%no answer%'",
                [],
                |r| r.get(0),
            )?;
            Ok((coins, detail, n))
        })
        .await
        .unwrap();
    assert_eq!(coins, vec!["v1".to_string(), "v2".to_string()]);
    assert!(detail.contains("timed out"), "{detail}");
    assert_eq!(n, 2);
}

#[tokio::test]
async fn an_onchain_send_whose_coins_are_all_still_free_is_settled_as_not_sent() {
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    let mode = Arc::new(AtomicUsize::new(2));
    let (base, _rec) = journal_mock(mode, Arc::new(AtomicBool::new(false)));
    let db = Db::open(":memory:").unwrap();
    // An attempt over 2 hours ago that named coin v1, which is still free.
    db.call(|c| {
        let id = record_id(
            c,
            "sweep_onchain",
            50_000,
            "tb1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx",
            "unknown",
            Some(r#"{"vtxos": ["v1"]}"#),
        )?;
        c.execute(
            "UPDATE settlements SET created_at = ?1 WHERE id = ?2",
            params![now_unix() - 8_000, id],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    let engine = engine_for(&base, &db, "tb1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx");
    engine.tick().await.unwrap();
    let first: (String, String) = db
        .call(|c| {
            Ok(c.query_row(
                "SELECT status, detail FROM settlements ORDER BY created_at, rowid LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(first.0, "failed");
    assert!(first.1.contains("still in the wallet"), "{}", first.1);
}

/// An old on-chain attempt that named coin v1, which is still free, against a
/// wallet whose rounds list and history answer as given.
async fn old_onchain_attempt_settles_to(
    rounds: (u16, &'static str),
    history: &'static str,
) -> String {
    let (base, _rec) = mock::spawn(move |req| {
        match req.route() {
        "/api/v1/wallet/vtxos" => (
            200,
            r#"[{"id": "v1", "amount_sat": 50000, "expires_at": 9999999999, "state": {"type": "spendable"}}]"#.to_string(),
        ),
        "/api/v1/onchain/balance" => (200, r#"{"total_sat": 0, "trusted_spendable_sat": 0}"#.to_string()),
        "/api/v1/wallet/balance" => (200, r#"{"spendable_sat": 50000}"#.to_string()),
        "/api/v1/wallet/rounds" => (rounds.0, rounds.1.to_string()),
        r if r.contains("history") => (200, history.to_string()),
        _ => (404, "{}".to_string()),
    }
    });
    let db = Db::open(":memory:").unwrap();
    db.call(|c| {
        let id = record_id(
            c,
            "sweep_onchain",
            50_000,
            "tb1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx",
            "unknown",
            Some(r#"{"vtxos": ["v1"]}"#),
        )?;
        c.execute(
            "UPDATE settlements SET created_at = ?1 WHERE id = ?2",
            params![now_unix() - 8_000, id],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    let engine = engine_for(&base, &db, "tb1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx");
    engine.tick().await.unwrap();
    db.call(|c| {
        Ok(c.query_row(
            "SELECT status FROM settlements ORDER BY created_at, rowid LIMIT 1",
            [],
            |r| r.get(0),
        )?)
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn not_sent_is_never_concluded_without_proof_from_the_wallet() {
    let empty = "[]";
    // Proof: rounds readable and empty, no trace in the history.
    assert_eq!(
        old_onchain_attempt_settles_to((200, "[]"), empty).await,
        "failed"
    );
    // The rounds list cannot be read: stays unclear for the owner.
    assert_eq!(
        old_onchain_attempt_settles_to((500, "{}"), empty).await,
        "unknown"
    );
    // The coin is still waiting in a round: stays unclear.
    assert_eq!(
        old_onchain_attempt_settles_to(
            (
                200,
                r#"[{"state": "pending", "participation": {"inputs": ["v1"]}}]"#
            ),
            empty
        )
        .await,
        "unknown"
    );
    // An active participation whose coins cannot be read: stays unclear.
    assert_eq!(
        old_onchain_attempt_settles_to((200, r#"[{"state": "ongoing"}]"#), empty).await,
        "unknown"
    );
    // A pending movement to the address in the history: stays unclear.
    assert_eq!(
        old_onchain_attempt_settles_to(
            (200, "[]"),
            r#"[{"intended_balance_sat": -50000, "status": "pending", "sent_to": [{"destination": {"type": "bitcoin", "value": "tb1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx"}, "amount_sat": 50000}]}]"#
        )
        .await,
        "unknown"
    );
}

#[test]
fn a_destination_matches_only_as_a_whole_address() {
    let e = history_entry(serde_json::json!({
        "sent_to": [{"destination": {"type": "bitcoin", "value": "tb1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx"}, "amount_sat": 1}]
    }));
    assert!(e.sent_to_contains("tb1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx"));
    assert!(e.sent_to_contains("TB1QW508D6QEJXTDG4Y5R3ZARVARY0C5XW7KXPJZSX"));
    assert!(!e.sent_to_contains("tb1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzs"));
    assert!(!e.sent_to_contains("bitcoin"));
    assert!(!e.sent_to_contains(""));
}

fn history_entry(json: serde_json::Value) -> crate::wallet::barkd::HistoryEntry {
    serde_json::from_value(json).unwrap()
}

#[test]
fn a_history_entry_that_belongs_to_an_earlier_transfer_does_not_confirm_another() {
    let now = now_unix();
    let unclear = UnsettledSend {
        id: "stl_b".into(),
        kind: "sweep_ark".into(),
        amount_sats: 5_000,
        destination: "tark1dest".into(),
        created_at: now - 60,
        vtxos: vec![],
    };
    let entry = |amount: i64, at: i64| {
        history_entry(serde_json::json!({
            "intended_balance_sat": -amount,
            "status": "successful",
            "sent_to": [{"destination": {"type": "ark", "value": "tark1dest"}, "amount_sat": amount}],
            "time": {"completed_at": chrono::DateTime::from_timestamp(at, 0).unwrap().to_rfc3339()},
        }))
    };
    // Transfer A (12,000 sats) went out a minute before B and is marked sent.
    let a_entry = entry(12_000, now - 120);
    let earlier_a: [SentTransfer; 1] = [(12_000, now - 120)];
    assert_eq!(
        count_history_matches(&unclear, std::slice::from_ref(&a_entry), now),
        1
    );
    assert_eq!(
        count_unclaimed_history_matches(&unclear, std::slice::from_ref(&a_entry), now, &earlier_a),
        0,
        "A's own entry must not confirm B"
    );
    // B's own entry (5,000 cannot be A's 12,000) still confirms B.
    let b_entry = entry(5_000, now - 50);
    assert_eq!(
        count_unclaimed_history_matches(&unclear, &[a_entry, b_entry.clone()], now, &earlier_a),
        1
    );
    // With nothing else marked sent, behaviour is as before.
    assert_eq!(
        count_unclaimed_history_matches(&unclear, &[b_entry], now, &[]),
        1
    );
}

#[test]
fn history_matching_wants_a_successful_recent_send_to_the_same_address() {
    let now = now_unix();
    let u = UnsettledSend {
        id: "stl_1".into(),
        kind: "sweep_ark".into(),
        amount_sats: 50_000,
        destination: "tark1dest".into(),
        created_at: now - 60,
        vtxos: vec![],
    };
    let entry = |status: &str, amount: i64, dest: &str, at: i64| {
        history_entry(serde_json::json!({
            "intended_balance_sat": -amount,
            "status": status,
            "sent_to": [{"destination": {"type": "ark", "value": dest}, "amount_sat": amount}],
            "time": {"completed_at": chrono::DateTime::from_timestamp(at, 0).unwrap().to_rfc3339()},
        }))
    };
    let good = entry("successful", 50_000, "tark1dest", now - 30);
    assert_eq!(
        count_history_matches(&u, std::slice::from_ref(&good), now),
        1
    );
    // A failed or cancelled movement is not our send.
    assert_eq!(
        count_history_matches(&u, &[entry("failed", 50_000, "tark1dest", now - 30)], now),
        0
    );
    // Another address, another amount, or an older send does not match.
    assert_eq!(
        count_history_matches(
            &u,
            &[entry("successful", 50_000, "tark1other", now - 30)],
            now
        ),
        0
    );
    assert_eq!(
        count_history_matches(
            &u,
            &[entry("successful", 20_000, "tark1dest", now - 30)],
            now
        ),
        0
    );
    assert_eq!(
        count_history_matches(
            &u,
            &[entry("successful", 50_000, "tark1dest", now - 4_000)],
            now
        ),
        0
    );
    // Two matches cannot be told apart: not settled by itself.
    assert_eq!(count_history_matches(&u, &[good.clone(), good], now), 2);
}

#[tokio::test]
async fn an_unsettled_send_is_noticed_even_when_the_till_is_now_empty() {
    // The send took everything before the restart: the balance is 0, and the
    // line must still be shown as unclear and alerted, not forgotten.
    let (engine, db) = ark_engine_holding(0).await;
    db.call(|c| record_id(c, "sweep_ark", 50_000, JOURNAL_ARK, "sending", Some("{}")).map(|_| ()))
        .await
        .unwrap();
    let report = engine.tick().await.unwrap();
    assert!(report
        .sweep_refused
        .as_deref()
        .unwrap()
        .contains("may or may not"));
    assert_eq!(journal_status(&db).await, vec!["unknown"]);
    let notices = db
        .call(|c| Ok(crate::settings::get(c, "alert_notices")?.unwrap_or_default()))
        .await
        .unwrap();
    assert_eq!(notices, "transfer_unknown");
}

/// The journal query and the rule the Kani proofs check (`payout_rule::Journal`) say the
/// same thing: an unknown line always stops sending, a "sending" one once it is old
/// enough, and a sent or failed one never does. (A removed line is a deleted row.)
#[tokio::test]
async fn the_journal_query_agrees_with_the_proved_rule() {
    use crate::payout_rule::Journal;
    let lines = [
        ("sending", Journal::Sending),
        ("unknown", Journal::Unknown),
        ("broadcast", Journal::Sent),
        ("failed", Journal::Failed),
    ];
    // Ages stay clear of the exact boundary, so a clock tick cannot flip a result.
    for (status, state) in lines {
        for age in [0_i64, 30, 3_600] {
            for min_age in [0_i64, 120] {
                let db = Db::open(":memory:").unwrap();
                db.call(move |c| {
                    record_id(c, "sweep_ark", 5_000, JOURNAL_ARK, status, Some("{}"))?;
                    c.execute("UPDATE settlements SET created_at = created_at - ?1", [age])?;
                    Ok(())
                })
                .await
                .unwrap();
                let found = db
                    .call(move |c| Ok(unsettled_send_older_than(c, min_age)?.is_some()))
                    .await
                    .unwrap();
                assert_eq!(
                    found,
                    state.blocks_sending(age, min_age),
                    "status {status}, age {age}, asked age {min_age}"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_send_still_in_flight_is_not_shown_to_the_owner_as_unclear() {
    let db = Db::open(":memory:").unwrap();
    db.call(|c| record_id(c, "sweep_ark", 5_000, JOURNAL_ARK, "sending", Some("{}")).map(|_| ()))
        .await
        .unwrap();
    assert!(!db.call(|c| Ok(transfer_unknown_showing(c))).await.unwrap());
    assert!(!db.call(|c| resolve_unsettled(c, false)).await.unwrap());
    db.call(|c| {
        c.execute("UPDATE settlements SET created_at = created_at - 300", [])?;
        Ok(())
    })
    .await
    .unwrap();
    assert!(db.call(|c| Ok(transfer_unknown_showing(c))).await.unwrap());
}

#[tokio::test]
async fn did_not_arrive_is_checked_against_the_wallet_history() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let mode = Arc::new(AtomicUsize::new(0));
    let hist = Arc::new(AtomicBool::new(false));
    let (base, _rec) = journal_mock(mode, hist.clone());
    let client =
        crate::wallet::barkd::BarkdClient::new(crate::wallet::barkd::BarkdConfig::new(&base, "t"))
            .unwrap();
    let db = Db::open(":memory:").unwrap();
    // Nothing unclear: nothing to check.
    assert_eq!(
        unsettled_shows_in_history(&client, &db).await.unwrap(),
        None
    );
    // An unclear transfer, and the history does not show it.
    let engine = engine_for(&base, &db, JOURNAL_ARK);
    engine.tick().await.unwrap();
    assert_eq!(
        unsettled_shows_in_history(&client, &db).await.unwrap(),
        Some(false)
    );
    // The history shows it: "did not arrive" would be wrong.
    hist.store(true, Ordering::SeqCst);
    assert_eq!(
        unsettled_shows_in_history(&client, &db).await.unwrap(),
        Some(true)
    );
    // History that cannot be read is an error, never "not shown".
    let (broken, _r) = mock::spawn(|_| (500, "{}".to_string()));
    let broken_client = crate::wallet::barkd::BarkdClient::new(
        crate::wallet::barkd::BarkdConfig::new(&broken, "t"),
    )
    .unwrap();
    assert!(unsettled_shows_in_history(&broken_client, &db)
        .await
        .is_err());
}

#[test]
fn did_not_arrive_is_refused_for_a_pending_or_odd_amount_send() {
    let now = now_unix();
    let u = UnsettledSend {
        id: "stl_1".into(),
        kind: "sweep_onchain".into(),
        amount_sats: 50_000,
        destination: "tark1dest".into(),
        created_at: now - 60,
        vtxos: vec![],
    };
    let entry = |status: &str, amount: i64, dest: &str, at: i64| {
        history_entry(serde_json::json!({
            "intended_balance_sat": -amount,
            "status": status,
            "sent_to": [{"destination": {"type": "ark", "value": dest}, "amount_sat": amount}],
            "time": {"created_at": chrono::DateTime::from_timestamp(at, 0).unwrap().to_rfc3339()},
        }))
    };
    // Still on its way: shows.
    assert!(history_may_show_send(
        &u,
        &[entry("pending", 50_000, "tark1dest", now - 30)]
    ));
    // Sent, but for a different amount than expected (fees): shows.
    assert!(history_may_show_send(
        &u,
        &[entry("successful", 31_000, "tark1dest", now - 30)]
    ));
    assert!(history_may_show_send(
        &u,
        &[entry("successful", 50_000, "tark1dest", now - 30)]
    ));
    // A status we do not know yet: shows (never assume it did not go out).
    assert!(history_may_show_send(
        &u,
        &[entry("something_new", 50_000, "tark1dest", now - 30)]
    ));
    // Definitely ended without sending: does not show.
    assert!(!history_may_show_send(
        &u,
        &[entry("failed", 50_000, "tark1dest", now - 30)]
    ));
    assert!(!history_may_show_send(
        &u,
        &[entry("canceled", 50_000, "tark1dest", now - 30)]
    ));
    // Another address, or a send from well before this attempt: does not show.
    assert!(!history_may_show_send(
        &u,
        &[entry("pending", 50_000, "tark1other", now - 30)]
    ));
    assert!(!history_may_show_send(
        &u,
        &[entry("successful", 50_000, "tark1dest", now - 3_600)]
    ));
}

#[test]
fn only_a_possibly_delivered_request_counts_as_unknown() {
    use crate::wallet::WalletError;
    assert!(send_outcome_unknown(&WalletError::Unavailable(
        "barkd request timed out: x".into()
    )));
    assert!(send_outcome_unknown(&WalletError::Unavailable(
        "barkd request failed: reset".into()
    )));
    assert!(send_outcome_unknown(&WalletError::Rejected(
        "unparseable response from barkd: eof".into()
    )));
    assert!(!send_outcome_unknown(&WalletError::Unavailable(
        "barkd connection failed: refused".into()
    )));
    assert!(!send_outcome_unknown(&WalletError::Unavailable(
        "barkd returned HTTP 500".into()
    )));
    // A gateway that gave up says nothing about the send behind it.
    assert!(send_outcome_unknown(&WalletError::Unavailable(
        "barkd returned HTTP 502: bad gateway".into()
    )));
    assert!(send_outcome_unknown(&WalletError::Unavailable(
        "barkd returned HTTP 504".into()
    )));
    assert!(!send_outcome_unknown(&WalletError::Rejected(
        "barkd rejected the request (HTTP 400)".into()
    )));
}

/// A mock holding several coins; returns the base URL and the requests.
fn coins_mock(
    coins: &[(&str, i64)],
) -> (
    String,
    Arc<std::sync::Mutex<Vec<crate::wallet::barkd::mock::Recorded>>>,
) {
    let list = coins
        .iter()
        .map(|(id, amt)| {
            format!(
                r#"{{"id": "{id}", "amount_sat": {amt}, "expires_at": 9999999999, "state": {{"type": "spendable"}}}}"#
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let total: i64 = coins.iter().map(|(_, a)| a).sum();
    mock::spawn(move |req| match req.route() {
        "/api/v1/wallet/vtxos" => (200, format!("[{list}]")),
        "/api/v1/onchain/balance" => (
            200,
            r#"{"total_sat": 20000, "trusted_spendable_sat": 20000, "confirmed_sat": 20000}"#
                .to_string(),
        ),
        "/api/v1/wallet/balance" => (200, format!(r#"{{"spendable_sat": {total}}}"#)),
        "/api/v1/fees/onchain" => (
            200,
            r#"{"fast_sat_per_vb": 20, "regular_sat_per_vb": 10, "slow_sat_per_vb": 5}"#
                .to_string(),
        ),
        "/api/v1/wallet/offboard/vtxos" => (200, "{}".to_string()),
        _ => (404, "{}".to_string()),
    })
}

const KEEP_ONCHAIN: &str = "tb1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx";

#[tokio::test]
async fn an_onchain_payout_sends_the_whole_coin() {
    let (base, _recorded) = coins_mock(&[("big", 150_000)]);
    let db = Db::open(":memory:").unwrap();
    let engine = engine_for(&base, &db, KEEP_ONCHAIN);
    assert_eq!(engine.tick().await.unwrap().swept_sats, Some(150_000));
}

#[test]
fn vtxo_selection_covers_the_excess_largest_first() {
    use crate::wallet::barkd::Vtxo;
    let v = |id: &str, amt: i64| Vtxo {
        id: id.into(),
        amount_sats: amt,
        expiry_height: None,
        expires_at: None,
    };
    let set = vec![v("a", 10), v("b", 70), v("c", 30)];
    assert_eq!(select_vtxos_covering(&set, 60), (vec!["b".to_string()], 70));
    assert_eq!(
        select_vtxos_covering(&set, 90),
        (vec!["b".to_string(), "c".to_string()], 100)
    );
    // Less spendable than asked: take everything, caller sees the total.
    assert_eq!(select_vtxos_covering(&set, 500).1, 110);
    assert!(select_vtxos_covering(&[], 5).0.is_empty());
}

/// Mock for the fee tests: one 150,000-sat VTXO, NO on-chain reserve,
/// and a network fee rate of `regular` sat/vB.
fn fee_mock(
    regular: i64,
    till: i64,
) -> (
    String,
    Arc<std::sync::Mutex<Vec<crate::wallet::barkd::mock::Recorded>>>,
) {
    mock::spawn(move |req| match req.route() {
        "/api/v1/wallet/vtxos" => (
            200,
            format!(
                r#"[{{"id": "v1", "amount_sat": {till}, "expires_at": 9999999999, "state": {{"type": "spendable"}}}}]"#
            ),
        ),
        "/api/v1/wallet/balance" => (200, format!(r#"{{"spendable_sat": {till}}}"#)),
        "/api/v1/fees/onchain" => (
            200,
            format!(
                r#"{{"fast_sat_per_vb": {}, "regular_sat_per_vb": {regular}, "slow_sat_per_vb": 1}}"#,
                regular + 10
            ),
        ),
        "/api/v1/wallet/offboard/vtxos" => (200, "{}".to_string()),
        _ => (404, "{}".to_string()),
    })
}

fn engine_for(base: &str, db: &Db, destination: &str) -> SettlementEngine {
    let client =
        crate::wallet::barkd::BarkdClient::new(crate::wallet::barkd::BarkdConfig::new(base, "t"))
            .unwrap();
    test_engine(client, db.clone(), Some(destination))
}

#[tokio::test]
async fn an_automatic_sweep_waits_for_a_minimum_excess_but_the_button_does_not() {
    const ARK: &str = "tark1pe2tczy3pqflsjdvj46amgam8k4j4dxwd4wxgd39jfawf8caj9g7z2wy9d6dlzqq209rjh";
    // With 1,499 held the automatic sweep waits (under the 1,500 minimum).
    // With 1,500 held it sends. "Move my money now" always sends.
    let engine_holding = |held: i64| async move {
        let (base, _recorded) = mock::spawn(move |req| match req.route() {
            "/api/v1/wallet/vtxos" => (
                200,
                format!(
                    r#"[{{"id": "v1", "amount_sat": {held}, "expires_at": 9999999999, "state": {{"type": "spendable"}}}}]"#
                ),
            ),
            "/api/v1/onchain/balance" => (
                200,
                r#"{"total_sat": 0, "trusted_spendable_sat": 0}"#.to_string(),
            ),
            "/api/v1/wallet/balance" => (200, format!(r#"{{"spendable_sat": {held}}}"#)),
            "/api/v1/wallet/send" => (200, r#"{"message": "ok"}"#.to_string()),
            _ => (404, "{}".to_string()),
        });
        let db = Db::open(":memory:").unwrap();
        (engine_for(&base, &db, ARK), base)
    };

    let (engine, _base) = engine_holding(1_499).await;
    assert!(engine.tick().await.unwrap().swept_sats.is_none());
    assert_eq!(engine.sweep_now().await.unwrap().swept_sats, Some(1_499));

    let (engine, _base) = engine_holding(1_500).await;
    assert_eq!(engine.tick().await.unwrap().swept_sats, Some(1_500));
}

#[tokio::test]
async fn automatic_onchain_sweep_waits_for_low_fees() {
    // No on-chain reserve at all, fees 80 > the 50 limit: nothing is sent,
    // one calm "waiting" row is written (not one per tick).
    let (base, recorded) = fee_mock(80, 150_000);
    let db = Db::open(":memory:").unwrap();
    let engine = engine_for(&base, &db, "tb1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx");
    for _ in 0..3 {
        let report = engine.tick().await.unwrap();
        assert!(report.swept_sats.is_none());
        assert!(report.sweep_refused.unwrap().contains("fees"));
    }
    assert!(!recorded
        .lock()
        .unwrap()
        .iter()
        .any(|r| r.route() == "/api/v1/wallet/offboard/vtxos"));
    let rows: i64 = db
        .call(|conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM settlements WHERE status = 'waiting' AND kind = 'sweep_onchain'",
                [],
                |r| r.get(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(rows, 1);
}

#[tokio::test]
async fn an_automatic_onchain_sweep_waits_for_50_000_to_send() {
    const ONCHAIN: &str = "tb1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx";
    // Nothing kept, fees low. Held 49,999: nothing is sent (and nothing is
    // recorded as a refusal). Held 50,000: sent.
    let (base, recorded) = fee_mock(10, 49_999);
    let db = Db::open(":memory:").unwrap();
    let engine = engine_for(&base, &db, ONCHAIN);
    let report = engine.tick().await.unwrap();
    assert!(report.swept_sats.is_none());
    assert!(report.sweep_refused.is_none());
    assert!(!recorded
        .lock()
        .unwrap()
        .iter()
        .any(|r| r.route() == "/api/v1/wallet/offboard/vtxos"));
    // The button still moves whatever is there.
    assert_eq!(engine.sweep_now().await.unwrap().swept_sats, Some(49_999));

    let (base, _recorded) = fee_mock(10, 50_000);
    let db = Db::open(":memory:").unwrap();
    let engine = engine_for(&base, &db, ONCHAIN);
    assert_eq!(engine.tick().await.unwrap().swept_sats, Some(50_000));
}

#[tokio::test]
async fn the_owners_onchain_minimum_replaces_the_default() {
    const ONCHAIN: &str = "tb1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx";
    // A chosen minimum of 80,000: held 79,999 waits, held 80,000 goes.
    let (base, _recorded) = fee_mock(10, 79_999);
    let db = Db::open(":memory:").unwrap();
    db.call(|c| crate::payout::set_min(c, crate::payout::Rail::Onchain, 80_000))
        .await
        .unwrap();
    let engine = engine_for(&base, &db, ONCHAIN);
    assert!(engine.tick().await.unwrap().swept_sats.is_none());

    let (base, _recorded) = fee_mock(10, 80_000);
    let db = Db::open(":memory:").unwrap();
    db.call(|c| crate::payout::set_min(c, crate::payout::Rail::Onchain, 80_000))
        .await
        .unwrap();
    let engine = engine_for(&base, &db, ONCHAIN);
    assert_eq!(engine.tick().await.unwrap().swept_sats, Some(80_000));
}

/// An engine holding `held` sats in one Ark coin, paying out to an Ark
/// address.
async fn ark_engine_holding(held: i64) -> (SettlementEngine, Db) {
    const ARK: &str = "tark1pe2tczy3pqflsjdvj46amgam8k4j4dxwd4wxgd39jfawf8caj9g7z2wy9d6dlzqq209rjh";
    let (base, _recorded) = mock::spawn(move |req| match req.route() {
        "/api/v1/wallet/vtxos" => (
            200,
            format!(
                r#"[{{"id": "v1", "amount_sat": {held}, "expires_at": 9999999999, "state": {{"type": "spendable"}}}}]"#
            ),
        ),
        "/api/v1/onchain/balance" => (
            200,
            r#"{"total_sat": 0, "trusted_spendable_sat": 0}"#.to_string(),
        ),
        "/api/v1/wallet/balance" => (200, format!(r#"{{"spendable_sat": {held}}}"#)),
        "/api/v1/wallet/send" => (200, r#"{"message": "ok"}"#.to_string()),
        _ => (404, "{}".to_string()),
    });
    let db = Db::open(":memory:").unwrap();
    (engine_for(&base, &db, ARK), db)
}

#[tokio::test]
async fn an_ark_sweep_sends_the_whole_balance_once_the_minimum_is_reached() {
    // Keeps nothing: 1,499 waits, 1,500 sends all 1,500, 2,345 sends all 2,345.
    let (engine, _db) = ark_engine_holding(1_499).await;
    assert!(engine.tick().await.unwrap().swept_sats.is_none());
    let (engine, _db) = ark_engine_holding(1_500).await;
    assert_eq!(engine.tick().await.unwrap().swept_sats, Some(1_500));
    let (engine, _db) = ark_engine_holding(2_345).await;
    assert_eq!(engine.tick().await.unwrap().swept_sats, Some(2_345));
}

#[tokio::test]
async fn the_owners_ark_minimum_replaces_the_default() {
    let (engine, db) = ark_engine_holding(2_999).await;
    db.call(|c| crate::payout::set_min(c, crate::payout::Rail::Ark, 3_000))
        .await
        .unwrap();
    assert!(engine.tick().await.unwrap().swept_sats.is_none());
    let (engine, db) = ark_engine_holding(3_000).await;
    db.call(|c| crate::payout::set_min(c, crate::payout::Rail::Ark, 3_000))
        .await
        .unwrap();
    assert_eq!(engine.tick().await.unwrap().swept_sats, Some(3_000));
}

#[tokio::test]
async fn coins_locked_in_a_renewal_round_are_never_swept() {
    // Two coins: "held" is in a round the wallet is still working on (barkd
    // can still list it as spendable), "free" is not. Both far from expiry.
    const ARK: &str = "tark1pe2tczy3pqflsjdvj46amgam8k4j4dxwd4wxgd39jfawf8caj9g7z2wy9d6dlzqq209rjh";
    let later = now_unix() + 20 * 86_400;
    let vtxos = format!(
        r#"[{{"id": "held", "amount_sat": 5000, "expires_at": {later}, "state": {{"type": "spendable"}}}},
            {{"id": "free", "amount_sat": 3000, "expires_at": {later}, "state": {{"type": "spendable"}}}}]"#
    );
    let (base, recorded) = mock::spawn(move |req| {
        match req.route() {
        "/api/v1/wallet/vtxos" => (200, vtxos.clone()),
        "/api/v1/wallet/rounds" => (
            200,
            r#"[{"id": 9, "state": "ongoing", "participation": {"inputs": ["held"], "outputs": []}}]"#
                .to_string(),
        ),
        "/api/v1/wallet/balance" => (200, r#"{"spendable_sat": 8000}"#.to_string()),
        "/api/v1/wallet/send" => (200, r#"{"message": "ok"}"#.to_string()),
        _ => (404, "{}".to_string()),
    }
    });
    let client =
        crate::wallet::barkd::BarkdClient::new(crate::wallet::barkd::BarkdConfig::new(&base, "t"))
            .unwrap();
    let db = Db::open(":memory:").unwrap();
    let engine = test_engine(client, db.clone(), Some(ARK));
    // Automatic: waits for the round, quietly (nothing sent, nothing failed).
    let report = engine.tick().await.unwrap();
    assert!(report.swept_sats.is_none());
    assert!(report.sweep_refused.is_none());
    let failed: i64 = db
        .call(|c| {
            Ok(c.query_row(
                "SELECT COUNT(*) FROM settlements WHERE status = 'failed'",
                [],
                |r| r.get(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(failed, 0);
    // The owner's button sends only the free coins' worth.
    assert_eq!(engine.sweep_now().await.unwrap().swept_sats, Some(3_000));
    let sent: Vec<serde_json::Value> = recorded
        .lock()
        .unwrap()
        .iter()
        .filter(|r| r.route() == "/api/v1/wallet/send")
        .map(|r| serde_json::from_str(&r.body).unwrap())
        .collect();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["amount_sat"], 3_000);
}

#[tokio::test]
async fn a_renewal_asks_for_at_most_1000_coins_soonest_expiring_first() {
    let soon = crate::util::now_unix() + 86_400;
    // 1,200 coins, all due; coin vN expires N seconds after the first.
    let coins: Vec<String> = (0..1_200)
        .map(|i| {
            format!(
                r#"{{"id": "v{i}", "amount_sat": 1000, "expires_at": {}, "state": {{"type": "spendable"}}}}"#,
                soon + i
            )
        })
        .collect();
    let vtxos = format!("[{}]", coins.join(","));
    let (base, recorded) = mock::spawn(move |req| match req.route() {
        "/api/v1/wallet/vtxos" => (200, vtxos.clone()),
        "/api/v1/wallet/balance" => (500, "{}".to_string()),
        "/api/v1/wallet/refresh/vtxos" => (200, "{}".to_string()),
        _ => (404, "{}".to_string()),
    });
    let client =
        crate::wallet::barkd::BarkdClient::new(crate::wallet::barkd::BarkdConfig::new(&base, "t"))
            .unwrap();
    let engine = test_engine(client, Db::open(":memory:").unwrap(), None);
    assert_eq!(engine.tick().await.unwrap().refreshed_vtxos, 1_000);
    let requests = recorded.lock().unwrap();
    let refresh = requests
        .iter()
        .find(|r| r.route() == "/api/v1/wallet/refresh/vtxos")
        .expect("refresh recorded");
    let body: serde_json::Value = serde_json::from_str(&refresh.body).unwrap();
    let ids: Vec<&str> = body["vtxos"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(ids.len(), 1_000);
    assert!(ids.contains(&"v0") && ids.contains(&"v999"));
    assert!(!ids.contains(&"v1000") && !ids.contains(&"v1199"));
}

#[tokio::test]
async fn automatic_onchain_sweep_goes_when_fees_are_low_even_without_a_reserve() {
    let (base, recorded) = fee_mock(50, 150_000); // exactly at the limit
    let db = Db::open(":memory:").unwrap();
    let engine = engine_for(&base, &db, "tb1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx");
    let report = engine.tick().await.unwrap();
    assert_eq!(report.swept_sats, Some(150_000));
    assert!(recorded
        .lock()
        .unwrap()
        .iter()
        .any(|r| r.route() == "/api/v1/wallet/offboard/vtxos"));
}

#[tokio::test]
async fn manual_sweep_ignores_the_fee_limit() {
    // Fees 200 (over the 50 limit) and a till of 120,000: the automatic path
    // waits, the button moves everything (the fee, about 80,000, still leaves plenty).
    let (base, recorded) = fee_mock(200, 120_000);
    let db = Db::open(":memory:").unwrap();
    let engine = engine_for(&base, &db, "tb1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx");
    assert!(engine.tick().await.unwrap().swept_sats.is_none());
    let report = engine.sweep_now().await.unwrap();
    assert_eq!(report.swept_sats, Some(120_000));
    let body = {
        let requests = recorded.lock().unwrap();
        let offboard = requests
            .iter()
            .find(|r| r.route() == "/api/v1/wallet/offboard/vtxos")
            .expect("manual sweep must offboard");
        serde_json::from_str::<serde_json::Value>(&offboard.body).unwrap()
    };
    assert_eq!(
        body["address"],
        "tb1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx"
    );
}

#[test]
fn onchain_arrival_check_holds_back_sends_the_fee_would_eat() {
    // 10 sat/vB x 400 vB = 4,000 sats of estimated fee.
    assert!(onchain_arrival_problem(150_000, 10).is_none());
    assert!(
        onchain_arrival_problem(5_000, 10).is_none(),
        "exactly 1,000 arrives"
    );
    let low = onchain_arrival_problem(4_999, 10).expect("999 would arrive");
    assert!(low.contains("Only about 999 sats would arrive"), "{low}");
    assert!(low.contains("nothing was sent"), "{low}");
    let eaten = onchain_arrival_problem(5_000, 200).expect("fee is more than the amount");
    assert!(eaten.contains("is more than the 5000 sats"), "{eaten}");
    assert!(
        onchain_arrival_problem(0, 0).is_some(),
        "nothing is not worth sending"
    );
}

#[tokio::test]
async fn the_button_holds_back_an_onchain_send_the_fee_would_eat() {
    // 4,000 sats in the till, fees 10 sat/vB (about 4,000 sats estimated):
    // nothing would arrive, so nothing is sent and the reason is shown.
    let (base, recorded) = fee_mock(10, 4_000);
    let db = Db::open(":memory:").unwrap();
    let engine = engine_for(&base, &db, "tb1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx");
    for _ in 0..2 {
        let report = engine.sweep_now().await.unwrap();
        assert!(report.swept_sats.is_none());
        let why = report.sweep_refused.expect("a plain reason");
        assert!(why.contains("nothing was sent"), "{why}");
    }
    assert!(!recorded
        .lock()
        .unwrap()
        .iter()
        .any(|r| r.route() == "/api/v1/wallet/offboard/vtxos"));
    // Written once, not once per press.
    let rows: i64 = db
        .call(|conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM settlements WHERE status = 'waiting' AND kind = 'sweep_onchain'",
                [],
                |r| r.get(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(rows, 1);
}

#[tokio::test]
async fn the_button_holds_back_an_ark_send_under_330_sats() {
    const ARK: &str = "tark1pe2tczy3pqflsjdvj46amgam8k4j4dxwd4wxgd39jfawf8caj9g7z2wy9d6dlzqq209rjh";
    let (base, recorded) = mock::spawn(|req| {
        match req.route() {
        "/api/v1/wallet/vtxos" => (
            200,
            r#"[{"id": "v1", "amount_sat": 300, "expires_at": 9999999999, "state": {"type": "spendable"}}]"#.to_string(),
        ),
        "/api/v1/onchain/balance" => (
            200,
            r#"{"total_sat": 0, "trusted_spendable_sat": 0}"#.to_string(),
        ),
        "/api/v1/wallet/balance" => (200, r#"{"spendable_sat": 300}"#.to_string()),
        "/api/v1/wallet/send" => (200, r#"{"message": "ok"}"#.to_string()),
        _ => (404, "{}".to_string()),
    }
    });
    let db = Db::open(":memory:").unwrap();
    let engine = engine_for(&base, &db, ARK);
    let report = engine.sweep_now().await.unwrap();
    assert!(report.swept_sats.is_none());
    let why = report.sweep_refused.expect("a plain reason");
    assert!(why.contains("too small to send"), "{why}");
    assert!(!recorded
        .lock()
        .unwrap()
        .iter()
        .any(|r| r.route() == "/api/v1/wallet/send"));
}

#[test]
fn upgrade_errors_are_recognised_and_ordinary_ones_are_not() {
    assert!(is_update_needed_error(
        "barkd rejected the request (HTTP 400: Please upgrade your wallet to spend this coin)"
    ));
    assert!(is_update_needed_error("client version is too old"));
    assert!(!is_update_needed_error("insufficient funds"));
    assert!(!is_update_needed_error(
        "barkd returned HTTP 500: problem A"
    ));
}

#[tokio::test]
async fn a_refusal_for_old_wallet_software_pauses_the_automatic_transfer_with_one_alert() {
    const ARK: &str = "tark1pe2tczy3pqflsjdvj46amgam8k4j4dxwd4wxgd39jfawf8caj9g7z2wy9d6dlzqq209rjh";
    let (base, recorded) = mock::spawn(|req| {
        match req.route() {
        "/api/v1/wallet/vtxos" => (
            200,
            r#"[{"id": "v1", "amount_sat": 5000, "expires_at": 9999999999, "state": {"type": "spendable"}}]"#.to_string(),
        ),
        "/api/v1/onchain/balance" => (
            200,
            r#"{"total_sat": 0, "trusted_spendable_sat": 0}"#.to_string(),
        ),
        "/api/v1/wallet/balance" => (200, r#"{"spendable_sat": 5000}"#.to_string()),
        "/api/v1/wallet/send" => (
            400,
            r#"{"message": "Please upgrade your wallet to spend this coin"}"#.to_string(),
        ),
        _ => (404, "{}".to_string()),
    }
    });
    let db = Db::open(":memory:").unwrap();
    let engine = engine_for(&base, &db, ARK);
    let sends = || {
        recorded
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.route() == "/api/v1/wallet/send")
            .count()
    };
    // The first (automatic) try is refused as too old.
    engine.tick().await.unwrap();
    assert_eq!(sends(), 1);
    let (showing, paused, notices) = db
        .call(|c| {
            Ok((
                update_needed_showing(c, now_unix()),
                update_needed_paused(c, now_unix()),
                crate::settings::get(c, "alert_notices")?.unwrap_or_default(),
            ))
        })
        .await
        .unwrap();
    assert!(showing && paused);
    assert_eq!(notices, "wallet_update_needed");
    // The next automatic checks do not ask again.
    engine.tick().await.unwrap();
    engine.tick().await.unwrap();
    assert_eq!(sends(), 1, "the automatic transfer must stop asking");
    // The button still tries (and is refused again, with no second alert).
    engine.sweep_now().await.unwrap();
    assert_eq!(sends(), 2);
    let notices = db
        .call(|c| Ok(crate::settings::get(c, "alert_notices")?.unwrap_or_default()))
        .await
        .unwrap();
    assert_eq!(notices, "wallet_update_needed");
    // The failed line says what is wrong in plain words.
    let detail: String = db
        .call(|c| {
            Ok(c.query_row(
                "SELECT detail FROM settlements WHERE status = 'failed' LIMIT 1",
                [],
                |r| r.get(0),
            )?)
        })
        .await
        .unwrap();
    assert!(
        detail.starts_with("Your wallet software is too old"),
        "{detail}"
    );
}

#[tokio::test]
async fn unreadable_fee_rates_postpone_an_automatic_onchain_sweep() {
    let (base, _recorded) = mock::spawn(|req| {
        match req.route() {
        "/api/v1/wallet/vtxos" => (
            200,
            r#"[{"id": "v1", "amount_sat": 150000, "expires_at": 9999999999, "state": {"type": "spendable"}}]"#.to_string(),
        ),
        "/api/v1/wallet/balance" => (200, r#"{"spendable_sat": 150000}"#.to_string()),
        _ => (404, "{}".to_string()),
    }
    });
    let db = Db::open(":memory:").unwrap();
    let engine = engine_for(&base, &db, "tb1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx");
    let report = engine.tick().await.unwrap();
    assert!(report.swept_sats.is_none());
    assert!(report.sweep_refused.unwrap().contains("fee rates"));
}

#[tokio::test]
async fn ark_sweep_does_not_need_the_exit_reserve() {
    // Same shape as the refused on-chain case (two VTXOs, 0 on-chain
    // sats) but the payout is an Ark address: it must go through.
    let (base, recorded) = mock::spawn(|req| {
        match req.route() {
        "/api/v1/wallet/vtxos" => (
            200,
            r#"[{"id": "v1", "amount_sat": 200000, "expires_at": 9999999999, "state": {"type": "spendable"}}, {"id": "v2", "amount_sat": 1, "expires_at": 9999999999, "state": {"type": "spendable"}}]"#.to_string(),
        ),
        "/api/v1/onchain/balance" => (200, r#"{"total_sat": 0, "trusted_spendable_sat": 0}"#.to_string()),
        "/api/v1/wallet/balance" => (200, r#"{"spendable_sat": 200001}"#.to_string()),
        "/api/v1/wallet/send" => (200, r#"{"message": "ok"}"#.to_string()),
        _ => (404, "{}".to_string()),
    }
    });
    let client =
        crate::wallet::barkd::BarkdClient::new(crate::wallet::barkd::BarkdConfig::new(&base, "t"))
            .unwrap();
    let db = Db::open(":memory:").unwrap();
    let engine = test_engine(
        client,
        db.clone(),
        Some("tark1pe2tczy3pqflsjdvj46amgam8k4j4dxwd4wxgd39jfawf8caj9g7z2wy9d6dlzqq209rjh"),
    );
    let report = engine.tick().await.unwrap();
    assert_eq!(report.swept_sats, Some(200_001));
    assert!(report.sweep_refused.is_none());
    let sent = recorded
        .lock()
        .unwrap()
        .iter()
        .any(|r| r.route() == "/api/v1/wallet/send");
    assert!(sent, "the Ark send must be made");
}

#[tokio::test]
async fn refreshes_vtxos_inside_the_renewal_window() {
    let soon = crate::util::now_unix() + 86_400; // expires tomorrow
    let (base, recorded) = mock::spawn(move |req| match req.route() {
        "/api/v1/wallet/vtxos" => (
            200,
            format!(
                r#"[{{"id": "v1", "amount_sat": 1000, "expires_at": {soon}, "state": {{"type": "spendable"}}}}]"#
            ),
        ),
        "/api/v1/onchain/balance" => (
            200,
            r#"{"total_sat": 15000, "trusted_spendable_sat": 15000}"#.to_string(),
        ),
        "/api/v1/wallet/balance" => (200, r#"{"spendable_sat": 1000}"#.to_string()),
        "/api/v1/wallet/refresh/vtxos" => (200, "{}".to_string()),
        _ => (404, "{}".to_string()),
    });
    let client =
        crate::wallet::barkd::BarkdClient::new(crate::wallet::barkd::BarkdConfig::new(&base, "t"))
            .unwrap();
    let db = Db::open(":memory:").unwrap();
    let engine = test_engine(
        client,
        db.clone(),
        Some("tark1pe2tczy3pqflsjdvj46amgam8k4j4dxwd4wxgd39jfawf8caj9g7z2wy9d6dlzqq209rjh"),
    );
    let report = engine.tick().await.unwrap();
    assert_eq!(report.refreshed_vtxos, 1);
    assert!(report.swept_sats.is_none(), "below the minimum: no sweep");

    let requests = recorded.lock().unwrap();
    let refresh = requests
        .iter()
        .find(|r| r.route() == "/api/v1/wallet/refresh/vtxos")
        .expect("refresh recorded");
    assert_eq!(refresh.method, "POST");
    let body: serde_json::Value = serde_json::from_str(&refresh.body).unwrap();
    assert_eq!(body["vtxos"][0], "v1");
}

#[tokio::test]
async fn without_a_destination_renewal_still_runs_and_sweeping_stays_off() {
    // A missing sweep destination disables SWEEPING, never renewal.
    let (base, recorded) = mock::spawn(|req| {
        if req.route().contains("/wallet/vtxos") {
            (
                200,
                format!(
                    r#"[{{"id": "v1", "amount_sat": 50000, "state": {{"type": "spendable"}}, "expiry_timestamp": {}}}]"#,
                    crate::util::now_unix() + 3_600
                ),
            )
        } else if req.route().contains("/onchain/balance") {
            (200, r#"{"confirmed_sat": 30000}"#.to_string())
        } else if req.route().contains("/wallet/balance") {
            (
                200,
                r#"{"spendable_sat": 0, "pending_incoming_sat": 0, "claimable_lightning_receive_sat": 0}"#
                    .to_string(),
            )
        } else {
            (200, "{}".to_string()) // refresh
        }
    });
    let client =
        crate::wallet::barkd::BarkdClient::new(crate::wallet::barkd::BarkdConfig::new(&base, "t"))
            .unwrap();
    let db = Db::open(":memory:").unwrap();
    let engine = test_engine(client, db, None);
    let report = engine.tick().await.unwrap();
    assert_eq!(
        report.refreshed_vtxos, 1,
        "renewal must run without a destination"
    );
    assert!(report.swept_sats.is_none());
    assert!(report.sweep_refused.is_none());
    let all = recorded.lock().unwrap();
    assert!(
        all.iter()
            .all(|r| r.method == "GET" || r.route().contains("refresh")),
        "no sweep may be sent without a destination"
    );
}

/// Spawn a mock barkd whose single VTXO reports a block-HEIGHT expiry
/// (the real barkd 0.8.0 shape — no `expires_at`) against a tip of 800.
fn height_expiry_engine(
    expiry_height: u64,
) -> (
    SettlementEngine,
    Arc<std::sync::Mutex<Vec<crate::wallet::barkd::mock::Recorded>>>,
) {
    let (base, recorded) = mock::spawn(move |req| match req.route() {
        "/api/v1/wallet/vtxos" => (
            200,
            format!(
                r#"[{{"id": "v1", "amount_sat": 1000, "expiry_height": {expiry_height}, "state": {{"type": "spendable"}}}}]"#
            ),
        ),
        "/api/v1/bitcoin/tip" => (200, r#"{"tip_height": 800}"#.to_string()),
        "/api/v1/onchain/balance" => (
            200,
            r#"{"total_sat": 15000, "trusted_spendable_sat": 15000, "confirmed_sat": 15000}"#
                .to_string(),
        ),
        "/api/v1/wallet/balance" => (200, r#"{"spendable_sat": 1000}"#.to_string()),
        "/api/v1/wallet/refresh/vtxos" => (200, "{}".to_string()),
        _ => (404, "{}".to_string()),
    });
    let client =
        crate::wallet::barkd::BarkdClient::new(crate::wallet::barkd::BarkdConfig::new(&base, "t"))
            .unwrap();
    let engine = test_engine(client, Db::open(":memory:").unwrap(), None);
    (engine, recorded)
}

#[tokio::test]
async fn height_expiry_far_away_is_not_refreshed() {
    // 800 + 4_000 blocks ≈ 28 days out; lead is 7 days (~1_008 blocks).
    let (engine, _rec) = height_expiry_engine(4_800);
    let report = engine.tick().await.unwrap();
    assert_eq!(
        report.refreshed_vtxos, 0,
        "regression: heights were treated as always-due"
    );
}

#[tokio::test]
async fn height_expiry_inside_the_window_is_refreshed() {
    // 800 + 100 blocks ≈ 17 hours out: inside the 7-day lead.
    let (engine, _rec) = height_expiry_engine(900);
    let report = engine.tick().await.unwrap();
    assert_eq!(report.refreshed_vtxos, 1);
}

#[test]
fn refresh_trigger_follows_the_servers_terms() {
    use crate::wallet::barkd::ArkTerms;
    let terms = |life, free| {
        Some(ArkTerms {
            vtxo_lifetime_blocks: life,
            free_refresh_below_blocks: free,
            round_interval_secs: None,
        })
    };
    let week = 604_800; // the default lead time: 1_008 blocks
                        // Unknown terms: exactly the configured lead time (the old rule).
    assert_eq!(refresh_trigger_blocks(week, None), 1_008);
    assert_eq!(refresh_trigger_blocks(week, terms(None, None)), 1_008);
    // The real signet server: coins live 144 blocks, refresh is free
    // below 288. A third of the lifetime is the limit: 48 blocks.
    assert_eq!(
        refresh_trigger_blocks(week, terms(Some(144), Some(288))),
        48
    );
    // A mainnet-like server: long-lived coins, free in the last two
    // days (288 blocks): wait until inside the free window.
    assert_eq!(
        refresh_trigger_blocks(week, terms(Some(4_320), Some(288))),
        287
    );
    // No free window known: the lead time or a third of the life.
    assert_eq!(
        refresh_trigger_blocks(week, terms(Some(4_320), None)),
        1_008
    );
    // An operator who asks for a shorter lead time keeps it.
    assert_eq!(
        refresh_trigger_blocks(86_400, terms(Some(4_320), Some(288))),
        144
    );
    // Never so late that a failed refresh cannot be retried.
    assert_eq!(refresh_trigger_blocks(week, terms(Some(18), Some(288))), 12);
    assert_eq!(
        refresh_trigger_blocks(60, terms(Some(4_320), Some(288))),
        12
    );
}

#[test]
fn slow_rounds_move_the_renewal_point_earlier() {
    use crate::wallet::barkd::ArkTerms;
    let week = 604_800;
    let mainnet = |interval| {
        Some(ArkTerms {
            vtxo_lifetime_blocks: Some(4_032),
            free_refresh_below_blocks: Some(288),
            round_interval_secs: interval,
        })
    };
    // Mainnet terms: renew at 287 blocks (~48 h). Rounds every 5 min,
    // 1 h and 6 h all leave at least 4 rounds: no change.
    for interval in [Some(300), Some(3_600), Some(21_600), None] {
        assert_eq!(
            refresh_trigger_blocks(week, mainnet(interval)),
            287,
            "{interval:?}"
        );
    }
    // A round a day leaves under 2: renew 4 days (576 blocks) ahead.
    assert_eq!(refresh_trigger_blocks(week, mainnet(Some(86_400))), 576);
    // Never past half a coin's life (signet: 144-block coins).
    let signet = |interval| {
        Some(ArkTerms {
            vtxo_lifetime_blocks: Some(144),
            free_refresh_below_blocks: Some(288),
            round_interval_secs: interval,
        })
    };
    assert_eq!(refresh_trigger_blocks(week, signet(Some(300))), 48);
    assert_eq!(refresh_trigger_blocks(week, signet(Some(86_400))), 72);
}

/// Mock barkd shaped like the signet drill: tip at 800, one 1_000-sat
/// coin expiring at `expiry_height`, optionally the real ark-info terms
/// (144-block coins, refresh free below 288 blocks) and a wallet that
/// reports `needs_refresh` sats.
fn signet_engine(expiry_height: u64, with_terms: bool, needs_refresh: i64) -> SettlementEngine {
    let (base, _recorded) = mock::spawn(move |req| match req.route() {
        "/api/v1/wallet/vtxos" => (
            200,
            format!(
                r#"[{{"id": "v1", "amount_sat": 1000, "expiry_height": {expiry_height}, "state": {{"type": "spendable"}}}}]"#
            ),
        ),
        "/api/v1/wallet/ark-info" if with_terms => (
            200,
            r#"{"vtxo_lifetime":144,"fees":{"refresh":{"base_fee_sat":0,"ppm_expiry_table":[
                {"expiry_blocks_threshold":0,"ppm":0},
                {"expiry_blocks_threshold":288,"ppm":2000},
                {"expiry_blocks_threshold":1008,"ppm":4000}]}}}"#
                .to_string(),
        ),
        "/api/v1/bitcoin/tip" => (200, r#"{"tip_height": 800}"#.to_string()),
        "/api/v1/onchain/balance" => (
            200,
            r#"{"total_sat": 15000, "trusted_spendable_sat": 15000, "confirmed_sat": 15000}"#
                .to_string(),
        ),
        "/api/v1/wallet/balance" => (
            200,
            format!(r#"{{"spendable_sat": 1000, "needs_refresh_sat": {needs_refresh}}}"#),
        ),
        "/api/v1/wallet/refresh/vtxos" => (200, "{}".to_string()),
        _ => (404, "{}".to_string()),
    });
    let client =
        crate::wallet::barkd::BarkdClient::new(crate::wallet::barkd::BarkdConfig::new(&base, "t"))
            .unwrap();
    test_engine(client, Db::open(":memory:").unwrap(), None)
}

#[tokio::test]
async fn a_fresh_short_lived_coin_is_left_alone_so_money_is_not_stuck_in_refreshes() {
    // 143 blocks left of 144: brand new. The old 7-day rule refreshed
    // it every tick, forever (the droplet test, 8 Nov 2026).
    let engine = signet_engine(800 + 143, true, 0);
    assert_eq!(engine.tick().await.unwrap().refreshed_vtxos, 0);
}

#[tokio::test]
async fn a_short_lived_coin_is_refreshed_when_it_gets_near_the_end_of_its_life() {
    // 40 blocks left: inside the last third (48).
    let engine = signet_engine(800 + 40, true, 0);
    assert_eq!(engine.tick().await.unwrap().refreshed_vtxos, 1);
}

#[tokio::test]
async fn a_coin_that_arrives_nearly_expired_is_refreshed_straight_away() {
    // Coins paid over Ark keep the sender's expiry: 16 blocks left.
    let engine = signet_engine(800 + 16, true, 0);
    assert_eq!(engine.tick().await.unwrap().refreshed_vtxos, 1);
}

async fn renew_note(engine: &SettlementEngine) -> String {
    engine
        .db
        .call(|c| {
            Ok(c.query_row(
                "SELECT detail FROM settlements WHERE kind = 'renew' ORDER BY rowid DESC LIMIT 1",
                [],
                |r| r.get::<_, String>(0),
            )?)
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn the_upkeep_note_says_a_coin_was_renewed_because_it_arrived_near_expiry() {
    // 16 blocks left on signet (about 2.7 hours): the note says why.
    let engine = signet_engine(800 + 16, true, 0);
    assert_eq!(engine.tick().await.unwrap().refreshed_vtxos, 1);
    let note = renew_note(&engine).await;
    assert!(
        note.contains("Ark server's next round. Why: 1 coin is close to expiring"),
        "{note}"
    );
    assert!(
        note.contains("the soonest has about 2 hours left"),
        "{note}"
    );
}

#[tokio::test]
async fn the_upkeep_note_says_when_the_wallet_flagged_the_coins() {
    // 143 blocks left: not due by timing, but inside the free window and
    // the wallet flags it, so it is renewed because the wallet said so.
    let engine = signet_engine(800 + 143, true, 1_000);
    assert_eq!(engine.tick().await.unwrap().refreshed_vtxos, 1);
    let note = renew_note(&engine).await;
    assert!(
        note.contains("your wallet said 1 more coin must be refreshed before it can be sent"),
        "{note}"
    );
    assert!(!note.contains("close to expiring"), "{note}");
}

#[tokio::test]
async fn a_new_line_carries_the_saved_dollar_price_and_stays_blank_without_one() {
    let db = Db::open(":memory:").unwrap();
    db.call(|conn| {
        let fiat = |id: &str| -> Result<Vec<Option<String>>, AppError> {
            Ok(conn.query_row(
                "SELECT fiat_currency, fiat_amount, rate, rate_source FROM settlements WHERE id = ?1",
                [id],
                |r| Ok(vec![r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?]),
            )?)
        };
        // No saved price: blank, not guessed.
        let a = record_id(conn, "sweep_ark", 150_000, "d", "broadcast", None)?;
        assert_eq!(fiat(&a)?, vec![None, None, None, None]);
        // A recent saved price: 150,000 sats at 60,000 USD/BTC = 90.00.
        let json = format!(
            r#"{{"USD":{{"rate":60000.0,"at":{},"sources":["a","b"]}}}}"#,
            now_unix() - 30
        );
        crate::settings::set(conn, "btc_price", &json)?;
        let b = record_id(conn, "sweep_ark", 150_000, "d", "broadcast", None)?;
        assert_eq!(
            fiat(&b)?,
            vec![
                Some("USD".to_string()),
                Some("90.00".to_string()),
                Some("60000.00".to_string()),
                Some("median(a,b)".to_string())
            ]
        );
        // An old saved price is not used.
        let old = format!(
            r#"{{"USD":{{"rate":60000.0,"at":{},"sources":["a"]}}}}"#,
            now_unix() - crate::rates::MAX_AGE_SECS - 10
        );
        crate::settings::set(conn, "btc_price", &old)?;
        let c = record_id(conn, "renew", 1_000, "", "requested", None)?;
        assert_eq!(fiat(&c)?, vec![None, None, None, None]);
        Ok(())
    })
    .await
    .unwrap();
}

#[test]
fn renewal_reasons_are_plain_and_joined() {
    assert_eq!(
        renew_reason(2, Some(3 * 86_400 + 5), 0, 0),
        "2 coins are close to expiring (the soonest has about 3 days left)"
    );
    assert_eq!(
        renew_reason(1, Some(1_200), 3, 2),
        "1 coin is close to expiring (the soonest has less than an hour left); your wallet said 3 more coins must be refreshed before they can be sent; 2 small coins were added so the total reaches the 330-sat minimum"
    );
    assert_eq!(
        renew_reason(1, None, 0, 0),
        "1 coin is due and the expiry could not be read"
    );
    assert_eq!(renew_reason(0, None, 0, 0), "the wallet asked for them");
    assert_eq!(time_left_words(-5), "less than an hour");
    assert_eq!(time_left_words(3_600), "about 1 hour");
    assert_eq!(time_left_words(47 * 3_600), "about 47 hours");
    assert_eq!(time_left_words(2 * 86_400), "about 2 days");
}

#[tokio::test]
async fn without_the_servers_terms_the_old_lead_time_still_applies() {
    // ark-info unreadable: 143 blocks left is inside the 7-day lead, so
    // it is refreshed (cautious, never misses a renewal).
    let engine = signet_engine(800 + 143, false, 0);
    assert_eq!(engine.tick().await.unwrap().refreshed_vtxos, 1);
}

#[tokio::test]
async fn coins_the_wallet_says_need_refreshing_are_refreshed_even_if_our_timing_says_wait() {
    let engine = signet_engine(800 + 143, true, 1_000);
    assert_eq!(engine.tick().await.unwrap().refreshed_vtxos, 1);
}

#[tokio::test]
async fn flagged_coins_are_only_topped_up_inside_the_free_window() {
    // 500 blocks left: outside the free window (below 288). The wallet
    // flags sats, but refreshing this coin now would cost a fee.
    let engine = signet_engine(800 + 500, true, 1_000);
    assert_eq!(engine.tick().await.unwrap().refreshed_vtxos, 0);
}

/// A mock barkd with one coin due for renewal (expires in a day), a
/// balance well above the minimum, and a refresh answer chosen by the test.
fn due_and_rich_engine(
    refresh_status: u16,
) -> (
    SettlementEngine,
    Db,
    std::sync::Arc<std::sync::Mutex<Vec<crate::wallet::barkd::mock::Recorded>>>,
) {
    let soon = crate::util::now_unix() + 86_400;
    let (base, recorded) = mock::spawn(move |req| match req.route() {
        "/api/v1/wallet/vtxos" => (
            200,
            format!(
                r#"[{{"id": "v1", "amount_sat": 150000, "expires_at": {soon}, "state": {{"type": "spendable"}}}}]"#
            ),
        ),
        "/api/v1/wallet/balance" => (200, r#"{"spendable_sat": 150000}"#.to_string()),
        "/api/v1/wallet/refresh/vtxos" => {
            (refresh_status, r#"{"message": "round failed"}"#.to_string())
        }
        "/api/v1/wallet/send" => (200, r#"{"sent": true}"#.to_string()),
        _ => (404, "{}".to_string()),
    });
    let client =
        crate::wallet::barkd::BarkdClient::new(crate::wallet::barkd::BarkdConfig::new(&base, "t"))
            .unwrap();
    let db = Db::open(":memory:").unwrap();
    let engine = test_engine(
        client,
        db.clone(),
        Some("tark1pe2tczy3pqflsjdvj46amgam8k4j4dxwd4wxgd39jfawf8caj9g7z2wy9d6dlzqq209rjh"),
    );
    (engine, db, recorded)
}

#[tokio::test]
async fn a_failed_renewal_is_recorded_so_home_can_warn() {
    let (engine, db, recorded) = due_and_rich_engine(500);
    let report = engine.tick().await.unwrap();
    // A failing renewal must never hold withdrawals back: that is when
    // the owner most needs the money to keep moving out.
    assert_eq!(report.swept_sats, Some(150_000));
    assert!(recorded
        .lock()
        .unwrap()
        .iter()
        .any(|r| r.route() == "/api/v1/wallet/send"));
    // ... and "move my money now" works too (whole till).
    assert_eq!(engine.sweep_now().await.unwrap().swept_sats, Some(150_000));
    let failed: i64 = db
        .call(|c| {
            Ok(c.query_row(
                "SELECT COUNT(*) FROM settlements WHERE kind = 'renew' AND status = 'failed'",
                [],
                |r| r.get(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(
        failed, 2,
        "one per round that tried (the tick and the button)"
    );
}

#[tokio::test]
async fn no_sweep_in_a_cycle_that_started_a_renewal() {
    let (engine, db, recorded) = due_and_rich_engine(200);
    let report = engine.tick().await.unwrap();
    assert_eq!(report.refreshed_vtxos, 1);
    assert!(
        report.swept_sats.is_none(),
        "the balance read may count locked coins"
    );
    assert!(!recorded
        .lock()
        .unwrap()
        .iter()
        .any(|r| r.route() == "/api/v1/wallet/send"));
    // The renewal point is saved for the coin-expiry phone alert.
    let saved = db
        .call(|c| crate::settings::get(c, crate::alerts::RENEWAL_TRIGGER_KEY))
        .await
        .unwrap();
    assert_eq!(saved.as_deref(), Some("604800"));
    // The owner's button reads the wallet again after the renewal. The only
    // coin is now waiting in the round (the mock still lists it as
    // spendable, as barkd 0.8.0 does), so nothing is sent and it says why.
    let report = engine.sweep_now().await.unwrap();
    assert_eq!(report.swept_sats, None);
    assert!(report
        .sweep_refused
        .as_deref()
        .unwrap_or("")
        .contains("renewing your coins"));
    // ...and the amount that is locked is reported too, for the button's message.
    assert_eq!(
        report.held_back,
        vec![HeldBack {
            kind: "renewing",
            sats: report.held_back[0].sats
        }],
    );
    assert!(report.held_back[0].sats > 0);
    assert!(!recorded
        .lock()
        .unwrap()
        .iter()
        .any(|r| r.route() == "/api/v1/wallet/send"));
}

#[test]
fn held_back_parts_lists_each_reason_once_and_skips_zeros() {
    use crate::wallet::barkd::Balances;
    let none = Balances::default();
    assert!(held_back_parts(0, &none).is_empty());
    // Locked coins the wallet still counts as spendable.
    assert_eq!(
        held_back_parts(900, &none),
        vec![HeldBack {
            kind: "renewing",
            sats: 900
        }]
    );
    // A renewal is not counted twice when the wallet reports it as well.
    let b = Balances {
        pending_in_round_sats: 900,
        ..Default::default()
    };
    assert_eq!(
        held_back_parts(900, &b),
        vec![HeldBack {
            kind: "renewing",
            sats: 900
        }]
    );
    let all = Balances {
        pending_in_round_sats: 0,
        claimable_lightning_sats: 300,
        pending_board_sats: 50,
        ..Default::default()
    };
    assert_eq!(
        held_back_parts(0, &all),
        vec![
            HeldBack {
                kind: "collecting",
                sats: 300
            },
            HeldBack {
                kind: "confirming",
                sats: 50
            },
        ]
    );
}

#[tokio::test]
async fn renewal_runs_even_when_the_balance_cannot_be_read() {
    let soon = crate::util::now_unix() + 86_400;
    let (base, recorded) = mock::spawn(move |req| match req.route() {
        "/api/v1/wallet/vtxos" => (
            200,
            format!(
                r#"[{{"id": "v1", "amount_sat": 1000, "expires_at": {soon}, "state": {{"type": "spendable"}}}}]"#
            ),
        ),
        "/api/v1/wallet/balance" => (500, "{}".to_string()),
        "/api/v1/wallet/refresh/vtxos" => (200, "{}".to_string()),
        _ => (404, "{}".to_string()),
    });
    let client =
        crate::wallet::barkd::BarkdClient::new(crate::wallet::barkd::BarkdConfig::new(&base, "t"))
            .unwrap();
    let engine = test_engine(client, Db::open(":memory:").unwrap(), None);
    assert_eq!(engine.tick().await.unwrap().refreshed_vtxos, 1);
    assert!(recorded
        .lock()
        .unwrap()
        .iter()
        .any(|r| r.route() == "/api/v1/wallet/refresh/vtxos"));
}

// -- Renewal on mainnet (archived mainnet plan, PR D) ------------------------------

#[test]
fn a_requested_renewal_is_judged_from_the_coin_and_round_lists() {
    use std::collections::HashSet;
    let now = 10_000;
    let r = RequestedRenewal {
        row: "stl_1".into(),
        inputs: vec!["a".into(), "b".into()],
        at: now - 600,
        by_wallet: false,
    };
    let set = |ids: &[&'static str]| ids.iter().copied().collect::<HashSet<&str>>();
    let none = set(&[]);
    // Still in an active participation: waiting, whatever else is true.
    assert_eq!(
        judge_requested(&r, &set(&["a"]), &set(&["a"]), &none, true, now),
        RenewalOutcome::Waiting
    );
    // The round failed or was canceled.
    assert!(matches!(
        judge_requested(&r, &set(&["a"]), &none, &set(&["b"]), true, now),
        RenewalOutcome::Failed(_)
    ));
    // The old coins are gone: renewed.
    assert_eq!(
        judge_requested(&r, &set(&["z"]), &none, &none, true, now),
        RenewalOutcome::Renewed
    );
    // Coins still there and no round holds them: wait (a round list we
    // misread must never raise a false alarm), then give up after a while.
    assert_eq!(
        judge_requested(&r, &set(&["b"]), &none, &none, true, now),
        RenewalOutcome::Waiting
    );
    let late = RequestedRenewal {
        at: now - REQUESTED_GIVE_UP_SECS,
        ..r.clone()
    };
    assert!(matches!(
        judge_requested(&late, &set(&["b"]), &none, &none, true, now),
        RenewalOutcome::Failed(_)
    ));
    // Round list unreadable: wait, then give up after a while.
    assert_eq!(
        judge_requested(&r, &set(&["b"]), &none, &none, false, now),
        RenewalOutcome::Waiting
    );
    let old = RequestedRenewal {
        at: now - REQUESTED_GIVE_UP_SECS,
        ..r
    };
    assert!(matches!(
        judge_requested(&old, &set(&["b"]), &none, &none, false, now),
        RenewalOutcome::Failed(_)
    ));
}

#[test]
fn coins_already_in_a_round_are_not_a_failure() {
    for msg in [
        "barkd rejected the request (HTTP 400 Bad Request: {\"message\": \"inputs already held by a round attempt\"})",
        "delegated round participation would replace one a round attempt holds",
        "vtxo is locked",
    ] {
        assert!(is_already_in_round(msg), "{msg}");
    }
    for msg in [
        "barkd returned HTTP 500: {\"message\": \"round failed\"}",
        "wallet unavailable: connection refused",
        "the wallet is locked", // not about coins or rounds
        "",
    ] {
        assert!(!is_already_in_round(msg), "{msg}");
    }
}

/// A mock wallet for renewal tests whose coin list and round list can be
/// changed between cycles. No payout address, so nothing is swept.
fn renewal_engine(
    vtxos: Arc<std::sync::Mutex<String>>,
    rounds: Arc<std::sync::Mutex<(u16, String)>>,
    refresh: (u16, &'static str),
) -> (
    SettlementEngine,
    Db,
    Arc<std::sync::Mutex<Vec<crate::wallet::barkd::mock::Recorded>>>,
) {
    let (base, recorded) = mock::spawn(move |req| match req.route() {
        "/api/v1/wallet/vtxos" => (200, vtxos.lock().unwrap().clone()),
        "/api/v1/wallet/rounds" => rounds.lock().unwrap().clone(),
        "/api/v1/wallet/balance" => (200, r#"{"spendable_sat": 0}"#.to_string()),
        "/api/v1/wallet/refresh/vtxos" => (refresh.0, refresh.1.to_string()),
        _ => (404, "{}".to_string()),
    });
    let client =
        crate::wallet::barkd::BarkdClient::new(crate::wallet::barkd::BarkdConfig::new(&base, "t"))
            .unwrap();
    let db = Db::open(":memory:").unwrap();
    let engine = test_engine(client, db.clone(), None);
    (engine, db, recorded)
}

fn coins(list: &[(&str, i64, i64)]) -> String {
    let items: Vec<String> = list
        .iter()
        .map(|(id, sats, expires_at)| {
            format!(
                r#"{{"id": "{id}", "amount_sat": {sats}, "expires_at": {expires_at}, "state": {{"type": "spendable"}}}}"#
            )
        })
        .collect();
    format!("[{}]", items.join(","))
}

async fn renew_rows(db: &Db) -> Vec<(String, i64)> {
    db.call(|c| {
        let mut st = c.prepare(
            "SELECT status, amount_sats FROM settlements WHERE kind = 'renew' ORDER BY rowid",
        )?;
        let rows = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    })
    .await
    .unwrap()
}

fn refresh_calls(
    rec: &Arc<std::sync::Mutex<Vec<crate::wallet::barkd::mock::Recorded>>>,
) -> Vec<String> {
    rec.lock()
        .unwrap()
        .iter()
        .filter(|r| r.route() == "/api/v1/wallet/refresh/vtxos")
        .map(|r| r.body.clone())
        .collect()
}

#[tokio::test]
async fn coins_too_small_to_renew_are_skipped_quietly_and_shown_on_home() {
    let soon = now_unix() + 86_400;
    let vtxos = Arc::new(std::sync::Mutex::new(coins(&[("tiny", 136, soon)])));
    let rounds = Arc::new(std::sync::Mutex::new((200, "[]".to_string())));
    let (engine, db, rec) = renewal_engine(vtxos, rounds, (200, "{}"));
    for _ in 0..3 {
        assert_eq!(engine.tick().await.unwrap().refreshed_vtxos, 0);
    }
    assert!(
        refresh_calls(&rec).is_empty(),
        "never asks for under 330 sats"
    );
    assert!(
        renew_rows(&db).await.is_empty(),
        "nothing recorded, so no warning"
    );
    let (sats, lapse) = db
        .call(|c| {
            Ok((
                crate::settings::get(c, TOO_SMALL_SATS_KEY)?,
                crate::settings::get(c, TOO_SMALL_LAPSE_AT_KEY)?,
            ))
        })
        .await
        .unwrap();
    assert_eq!(sats.as_deref(), Some("136"));
    assert_eq!(lapse, Some(soon.to_string()));
}

#[tokio::test]
async fn a_small_due_coin_is_renewed_together_with_the_others() {
    let soon = now_unix() + 86_400;
    let later = now_unix() + 20 * 86_400;
    let vtxos = Arc::new(std::sync::Mutex::new(coins(&[
        ("tiny", 136, soon),
        ("big", 1_000, later),
    ])));
    let rounds = Arc::new(std::sync::Mutex::new((200, "[]".to_string())));
    let (engine, db, rec) = renewal_engine(vtxos, rounds, (200, "{}"));
    assert_eq!(engine.tick().await.unwrap().refreshed_vtxos, 2);
    let calls = refresh_calls(&rec);
    assert_eq!(calls.len(), 1);
    assert!(
        calls[0].contains("tiny") && calls[0].contains("big"),
        "{}",
        calls[0]
    );
    assert_eq!(
        renew_rows(&db).await,
        vec![("requested".to_string(), 1_136)]
    );
    let sats = db
        .call(|c| crate::settings::get(c, TOO_SMALL_SATS_KEY))
        .await
        .unwrap();
    assert_eq!(sats, None);
}

#[tokio::test]
async fn a_renewal_says_requested_until_the_old_coins_are_replaced() {
    let soon = now_unix() + 86_400;
    let vtxos = Arc::new(std::sync::Mutex::new(coins(&[("c1", 5_000, soon)])));
    let rounds = Arc::new(std::sync::Mutex::new((200, "[]".to_string())));
    let (engine, db, rec) = renewal_engine(vtxos.clone(), rounds.clone(), (200, "{}"));
    assert_eq!(engine.tick().await.unwrap().refreshed_vtxos, 1);
    assert_eq!(
        renew_rows(&db).await,
        vec![("requested".to_string(), 5_000)]
    );

    // Next cycle: barkd still lists the coin as spendable while it waits
    // for the round (0.8.0), and the round list holds it. Not asked again.
    *rounds.lock().unwrap() = (
        200,
        r#"[{"id": 3, "state": "pending", "status": {"status": "pending"},
             "participation": {"inputs": ["c1"], "outputs": []},
             "unlock_hash": null, "funding_txid": null}]"#
            .to_string(),
    );
    assert_eq!(engine.tick().await.unwrap().refreshed_vtxos, 0);
    assert_eq!(refresh_calls(&rec).len(), 1, "never asks twice for c1");
    assert_eq!(
        renew_rows(&db).await,
        vec![("requested".to_string(), 5_000)]
    );

    // The round is done: c1 is replaced by a fresh 28-day coin.
    let fresh = now_unix() + 28 * 86_400;
    *vtxos.lock().unwrap() = coins(&[("c2", 5_000, fresh)]);
    *rounds.lock().unwrap() = (200, "[]".to_string());
    assert_eq!(engine.tick().await.unwrap().refreshed_vtxos, 0);
    assert_eq!(renew_rows(&db).await, vec![("renewed".to_string(), 5_000)]);
}

#[tokio::test]
async fn coins_held_by_a_round_attempt_are_never_requested_again() {
    // Due (inside the 7-day lead) but not yet close to expiry.
    let soon = now_unix() + 4 * 86_400;
    let vtxos = Arc::new(std::sync::Mutex::new(coins(&[("c1", 5_000, soon)])));
    // Requested earlier (another process, or before a restart).
    let rounds = Arc::new(std::sync::Mutex::new((
        200,
        r#"[{"id": 9, "state": "ongoing", "participation": {"inputs": ["c1"], "outputs": []}}]"#
            .to_string(),
    )));
    let (engine, db, rec) = renewal_engine(vtxos, rounds, (200, "{}"));
    assert_eq!(engine.tick().await.unwrap().refreshed_vtxos, 0);
    assert!(refresh_calls(&rec).is_empty());
    // A round nobody here asked for is written down once, as waiting.
    assert_eq!(
        renew_rows(&db).await,
        vec![("requested".to_string(), 5_000)]
    );
    assert_eq!(engine.tick().await.unwrap().refreshed_vtxos, 0);
    assert_eq!(
        renew_rows(&db).await.len(),
        1,
        "recorded once, not per cycle"
    );
}

#[tokio::test]
async fn a_round_the_wallet_started_is_listed_and_then_marked_renewed() {
    // Not due, and nobody here asked: the wallet put its coins in a round.
    let later = now_unix() + 25 * 86_400;
    let vtxos = Arc::new(std::sync::Mutex::new(coins(&[
        ("w1", 3_000, later),
        ("w2", 2_000, later),
        ("free", 1_871, later),
    ])));
    let rounds = Arc::new(std::sync::Mutex::new((
        200,
        r#"[{"id": 15, "state": "pending", "participation": {"inputs": ["w1", "w2"], "outputs": []}}]"#
            .to_string(),
    )));
    let (engine, db, rec) = renewal_engine(vtxos.clone(), rounds.clone(), (200, "{}"));
    assert_eq!(engine.tick().await.unwrap().refreshed_vtxos, 0);
    assert!(refresh_calls(&rec).is_empty());
    assert_eq!(
        renew_rows(&db).await,
        vec![("requested".to_string(), 5_000)]
    );
    let waiting = db
        .call(|c| {
            Ok(c.query_row(
                "SELECT COUNT(*) FROM settlements WHERE kind = 'renew' AND status IN ('requested', 'waiting')",
                [],
                |r| r.get::<_, i64>(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(waiting, 1, "Home's waiting count sees it");
    // The round finishes: the two coins are replaced by one.
    *vtxos.lock().unwrap() = coins(&[("n1", 4_810, later), ("free", 1_871, later)]);
    *rounds.lock().unwrap() = (200, "[]".to_string());
    engine.tick().await.unwrap();
    assert_eq!(renew_rows(&db).await, vec![("renewed".to_string(), 5_000)]);
}

#[test]
fn locked_in_rounds_counts_only_coins_an_active_round_holds() {
    use crate::wallet::barkd::{RoundParticipation, Vtxo};
    let coin = |id: &str, sats: i64| Vtxo {
        id: id.to_string(),
        amount_sats: sats,
        expiry_height: None,
        expires_at: None,
    };
    let p = |state: &str, ids: &[&str]| RoundParticipation {
        state: state.to_string(),
        inputs: ids.iter().map(|s| s.to_string()).collect(),
    };
    let coins = [coin("a", 100), coin("b", 200), coin("c", 400)];
    assert_eq!(locked_in_rounds(&coins, &[]), (0, 0));
    assert_eq!(
        locked_in_rounds(&coins, &[p("pending", &["a", "b"])]),
        (300, 2)
    );
    // A failed or canceled round holds nothing; a coin in two rounds counts once.
    assert_eq!(
        locked_in_rounds(
            &coins,
            &[
                p("failed", &["c"]),
                p("ongoing", &["a"]),
                p("pending", &["a"])
            ]
        ),
        (100, 1)
    );
    // An unknown state counts as active.
    assert_eq!(locked_in_rounds(&coins, &[p("mystery", &["c"])]), (400, 1));
}

#[test]
fn wallet_started_rounds_skips_recorded_failed_and_unreadable_ones() {
    use crate::wallet::barkd::RoundParticipation;
    use std::collections::HashMap;
    let p = |state: &str, ids: &[&str]| RoundParticipation {
        state: state.to_string(),
        inputs: ids.iter().map(|s| s.to_string()).collect(),
    };
    let amounts: HashMap<String, i64> = [("a", 100), ("b", 200), ("c", 400), ("d", 800)]
        .iter()
        .map(|(k, v)| (k.to_string(), *v))
        .collect();
    let recorded = vec![RequestedRenewal {
        row: "stl_1".into(),
        inputs: vec!["a".into()],
        at: 1,
        by_wallet: false,
    }];
    let found = wallet_started_rounds(
        &recorded,
        &[
            p("pending", &["a", "b"]), // shares coin a with a recorded renewal
            p("pending", &["c"]),      // new: counts
            p("failed", &["d"]),       // failed: not tracked
            p("pending", &[]),         // no readable coins: nothing to track by
            p("ongoing", &["c"]),      // same coin again: only once
        ],
        &amounts,
    );
    assert_eq!(found, vec![(vec!["c".to_string()], 400)]);
}

#[tokio::test]
async fn a_coin_close_to_expiry_is_asked_for_again_even_if_a_round_holds_it() {
    // A round participation that never finishes must not let a coin
    // expire: inside the last quarter of the lead time it is asked for
    // again, at most hourly.
    let soon = now_unix() + 86_400; // lead is 7 days, so this is critical
    let vtxos = Arc::new(std::sync::Mutex::new(coins(&[("c1", 5_000, soon)])));
    let rounds = Arc::new(std::sync::Mutex::new((
        200,
        r#"[{"id": 9, "state": "pending", "participation": {"inputs": ["c1"], "outputs": []}}]"#
            .to_string(),
    )));
    let (engine, db, rec) = renewal_engine(vtxos, rounds, (200, "{}"));
    assert_eq!(engine.tick().await.unwrap().refreshed_vtxos, 1);
    // Asked within the last hour: not again on the next cycles.
    assert_eq!(engine.tick().await.unwrap().refreshed_vtxos, 0);
    assert_eq!(refresh_calls(&rec).len(), 1);
    // An hour later it is asked for once more.
    db.call(|c| {
        let mut list = load_requested(c)?;
        for r in &mut list {
            r.at -= LAST_RESORT_RETRY_SECS + 1;
        }
        save_requested(c, &list)
    })
    .await
    .unwrap();
    assert_eq!(engine.tick().await.unwrap().refreshed_vtxos, 1);
    assert_eq!(refresh_calls(&rec).len(), 2);
}

#[tokio::test]
async fn a_large_coin_is_not_renewed_at_a_fee_to_rescue_a_tiny_one() {
    // On-chain payout: the server may hold one large coin. Renewing it
    // outside the free window costs far more than the 136 sats rescued.
    let soon = now_unix() + 86_400;
    let later = now_unix() + 20 * 86_400;
    let vtxos = Arc::new(std::sync::Mutex::new(coins(&[
        ("tiny", 136, soon),
        ("big", 900_000, later),
    ])));
    let rounds = Arc::new(std::sync::Mutex::new((200, "[]".to_string())));
    let (engine, db, rec) = renewal_engine(vtxos, rounds, (200, "{}"));
    assert_eq!(engine.tick().await.unwrap().refreshed_vtxos, 0);
    assert!(refresh_calls(&rec).is_empty());
    assert!(renew_rows(&db).await.is_empty());
    let sats = db
        .call(|c| crate::settings::get(c, TOO_SMALL_SATS_KEY))
        .await
        .unwrap();
    assert_eq!(sats.as_deref(), Some("136"));
}

#[tokio::test]
async fn during_an_emergency_withdrawal_other_coins_are_still_renewed_but_nothing_is_sent() {
    // A payment that arrives while a withdrawal runs must not expire.
    let soon = now_unix() + 86_400;
    let (base, recorded) = mock::spawn(move |req| match req.route() {
        "/api/v1/exits/status/live" => (
            200,
            r#"[{"vtxo_id": "exiting", "state": {"type": "awaiting-delta"}}]"#.to_string(),
        ),
        "/api/v1/wallet/vtxos" => (
            200,
            coins(&[("exiting", 150_000, soon), ("fresh", 5_000, soon)]),
        ),
        "/api/v1/wallet/balance" => (200, r#"{"spendable_sat": 155000}"#.to_string()),
        "/api/v1/wallet/rounds" => (200, "[]".to_string()),
        "/api/v1/wallet/refresh/vtxos" => (200, "{}".to_string()),
        _ => (404, "{}".to_string()),
    });
    let client =
        crate::wallet::barkd::BarkdClient::new(crate::wallet::barkd::BarkdConfig::new(&base, "t"))
            .unwrap();
    let db = Db::open(":memory:").unwrap();
    let engine = test_engine(
        client,
        db.clone(),
        Some("tark1pe2tczy3pqflsjdvj46amgam8k4j4dxwd4wxgd39jfawf8caj9g7z2wy9d6dlzqq209rjh"),
    );
    let report = engine.sweep_now().await.unwrap();
    assert_eq!(report.refreshed_vtxos, 1);
    assert!(report.swept_sats.is_none());
    assert!(report
        .sweep_refused
        .unwrap()
        .contains("emergency withdrawal"));
    let calls = refresh_calls(&recorded);
    assert_eq!(calls.len(), 1);
    assert!(
        calls[0].contains("fresh") && !calls[0].contains("exiting"),
        "{}",
        calls[0]
    );
    assert!(!recorded
        .lock()
        .unwrap()
        .iter()
        .any(|r| r.route() == "/api/v1/wallet/send"));
}

#[tokio::test]
async fn an_already_in_a_round_refusal_is_recorded_once_and_is_not_a_failure() {
    let soon = now_unix() + 86_400;
    let vtxos = Arc::new(std::sync::Mutex::new(coins(&[("c1", 5_000, soon)])));
    // Round list unreadable, and the server says a round attempt holds
    // the inputs.
    let rounds = Arc::new(std::sync::Mutex::new((404, "{}".to_string())));
    let (engine, db, _rec) = renewal_engine(
        vtxos,
        rounds,
        (
            400,
            r#"{"message": "inputs are already held by a round attempt"}"#,
        ),
    );
    for _ in 0..3 {
        engine.tick().await.unwrap();
    }
    assert_eq!(renew_rows(&db).await, vec![("waiting".to_string(), 5_000)]);
}

#[tokio::test]
async fn a_failed_round_counts_as_a_failed_renewal_and_is_retried() {
    let soon = now_unix() + 86_400;
    let vtxos = Arc::new(std::sync::Mutex::new(coins(&[("c1", 5_000, soon)])));
    let rounds = Arc::new(std::sync::Mutex::new((200, "[]".to_string())));
    let (engine, db, rec) = renewal_engine(vtxos, rounds.clone(), (200, "{}"));
    engine.tick().await.unwrap();
    *rounds.lock().unwrap() = (
        200,
        r#"[{"id": 3, "state": "failed", "participation": {"inputs": ["c1"], "outputs": []}}]"#
            .to_string(),
    );
    // The failed round is noticed; the coin is free again and asked for
    // once more in the same cycle.
    assert_eq!(engine.tick().await.unwrap().refreshed_vtxos, 1);
    assert_eq!(refresh_calls(&rec).len(), 2);
    assert_eq!(
        renew_rows(&db).await,
        vec![
            ("failed".to_string(), 5_000),
            ("requested".to_string(), 5_000)
        ]
    );
}

#[tokio::test]
async fn an_emergency_withdrawal_pauses_renewals_and_sweeps() {
    let soon = now_unix() + 86_400;
    let (base, recorded) = mock::spawn(move |req| match req.route() {
        "/api/v1/exits/status/live" => (
            200,
            r#"[{"vtxo_id": "v1", "state": {"type": "processing"}}]"#.to_string(),
        ),
        "/api/v1/wallet/vtxos" => (
            200,
            format!(
                r#"[{{"id": "v1", "amount_sat": 150000, "expires_at": {soon}, "state": {{"type": "spendable"}}}}]"#
            ),
        ),
        "/api/v1/wallet/balance" => (200, r#"{"spendable_sat": 150000}"#.to_string()),
        _ => (200, "{}".to_string()),
    });
    let client =
        crate::wallet::barkd::BarkdClient::new(crate::wallet::barkd::BarkdConfig::new(&base, "t"))
            .unwrap();
    let db = Db::open(":memory:").unwrap();
    let engine = test_engine(
        client,
        db.clone(),
        Some("tark1pe2tczy3pqflsjdvj46amgam8k4j4dxwd4wxgd39jfawf8caj9g7z2wy9d6dlzqq209rjh"),
    );
    let report = engine.tick().await.unwrap();
    assert_eq!(report.refreshed_vtxos, 0);
    assert!(report.swept_sats.is_none());
    let report = engine.sweep_now().await.unwrap();
    assert!(report.swept_sats.is_none());
    assert!(report
        .sweep_refused
        .unwrap()
        .contains("emergency withdrawal"));
    assert!(!recorded.lock().unwrap().iter().any(|r| {
        r.route() == "/api/v1/wallet/refresh/vtxos" || r.route() == "/api/v1/wallet/send"
    }));
}

#[tokio::test]
async fn a_started_withdrawal_stays_paused_when_barkd_cannot_say_and_flags_claimable() {
    let state = Arc::new(std::sync::Mutex::new((404u16, "{}".to_string())));
    let s2 = state.clone();
    let (base, recorded) = mock::spawn(move |req| match req.route() {
        "/api/v1/exits/status/live" => s2.lock().unwrap().clone(),
        "/api/v1/wallet/vtxos" => (200, "[]".to_string()),
        "/api/v1/wallet/balance" => (200, r#"{"spendable_sat": 0}"#.to_string()),
        _ => (404, "{}".to_string()),
    });
    let client =
        crate::wallet::barkd::BarkdClient::new(crate::wallet::barkd::BarkdConfig::new(&base, "t"))
            .unwrap();
    let db = Db::open(":memory:").unwrap();
    let started = (now_unix() - 600).to_string();
    db.call(move |c| crate::settings::set(c, crate::emergency_exit::EXIT_STARTED_AT_KEY, &started))
        .await
        .unwrap();
    let engine = test_engine(client, db.clone(), None);
    engine.tick().await.unwrap();
    assert!(
        !recorded
            .lock()
            .unwrap()
            .iter()
            .any(|r| r.route() == "/api/v1/wallet/vtxos"),
        "paused before reading coins"
    );
    // Ready to claim: the flag Home and the phone alert read.
    *state.lock().unwrap() = (
        200,
        r#"[{"vtxo_id": "v1", "state": {"type": "claimable"}}]"#.to_string(),
    );
    engine.tick().await.unwrap();
    let flag = db
        .call(|c| crate::settings::get(c, crate::emergency_exit::EXIT_CLAIMABLE_KEY))
        .await
        .unwrap();
    assert_eq!(flag.as_deref(), Some("true"));
    // Claimed and gone: the pause ends by itself.
    *state.lock().unwrap() = (200, "[]".to_string());
    engine.tick().await.unwrap();
    let (started, flag) = db
        .call(|c| {
            Ok((
                crate::settings::get(c, crate::emergency_exit::EXIT_STARTED_AT_KEY)?,
                crate::settings::get(c, crate::emergency_exit::EXIT_CLAIMABLE_KEY)?,
            ))
        })
        .await
        .unwrap();
    assert_eq!((started, flag), (None, None));
    assert!(
        recorded
            .lock()
            .unwrap()
            .iter()
            .any(|r| r.route() == "/api/v1/wallet/vtxos"),
        "running normally again"
    );
}

#[test]
fn expiry_conversion_handles_heights_and_unknowns() {
    use crate::wallet::barkd::{Tip, Vtxo};
    let tip = Tip {
        height: 800,
        timestamp: 1_000_000,
    };
    let mk = |h: Option<u64>, t: Option<i64>| Vtxo {
        id: "v".into(),
        amount_sats: 1,
        expiry_height: h,
        expires_at: t,
    };
    assert_eq!(vtxo_expiry_unix(&mk(None, Some(5)), Some(&tip)), Some(5));
    assert_eq!(
        vtxo_expiry_unix(&mk(Some(900), None), Some(&tip)),
        Some(1_060_000)
    );
    assert_eq!(vtxo_expiry_unix(&mk(Some(700), None), Some(&tip)), Some(0));
    assert_eq!(vtxo_expiry_unix(&mk(Some(900), None), None), None);
    assert_eq!(vtxo_expiry_unix(&mk(None, None), Some(&tip)), None);
}
