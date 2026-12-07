//! Settlement engine (Phase 1, Custody Level 0).
//!
//! Two jobs, in priority order:
//!
//! 1. **Renewal** — refresh spendable VTXOs inside the renewal window,
//!    before their per-VTXO expiry (learn_lifetime.md). Renewal never moves
//!    funds.
//! 2. **Sweep** — once the till holds the send minimum (`payout::sweep_min`), move
//!    all of it to the merchant's own wallet: an Ark send when the destination is on the
//!    same ASP (e.g. their Arké wallet), or a cooperative offboard of the
//!    whole till when it is an on-chain address (learn_offboard.md).
//!    Emergency exits are never automated: the owner starts one from
//!    Settings (`routes::exit`), and while it runs this engine pauses.
//!
//! An automatic ON-CHAIN sweep also waits until the network fee rate is at or
//! below `onchain_sweep_max_fee_sat_vb`; the merchant can always sweep by hand.

use std::sync::Arc;
use std::time::Duration;

use rusqlite::{params, Connection, OptionalExtension};

use crate::config::Config;
use crate::db::Db;
use crate::error::AppError;
use crate::util::{new_id, now_unix};
use crate::wallet::barkd::{vtxo_expiry_unix, BarkdClient};

/// What one settlement tick did, for logs and tests.
#[derive(Debug, Default)]
pub struct TickReport {
    pub refreshed_vtxos: usize,
    pub swept_sats: Option<i64>,
    pub sweep_refused: Option<String>,
    /// Money that is the shop's but could not be part of this send, and why.
    /// "Move my money now" shows it so the owner is never left wondering why
    /// not everything moved.
    pub held_back: Vec<HeldBack>,
}

/// One part of the till that cannot be sent yet. `kind` is one of
/// `renewing` (locked in a coin renewal round), `collecting` (a Lightning
/// payment still being collected) or `confirming` (waiting for confirmations).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldBack {
    pub kind: &'static str,
    pub sats: i64,
}

/// What cannot be sent right now, from the coins locked in a renewal round
/// (`locked_sats`, which the wallet may still count as spendable) and the
/// wallet's own "on its way" figures. Zero amounts are left out. A renewal
/// is counted once: the larger of the two figures, because the wallet may or
/// may not already count the locked coins in its round figure.
pub(crate) fn held_back_parts(
    locked_sats: i64,
    b: &crate::wallet::barkd::Balances,
) -> Vec<HeldBack> {
    let mut out = Vec::new();
    let renewing = locked_sats.max(b.pending_in_round_sats);
    for (kind, sats) in [
        ("renewing", renewing),
        ("collecting", b.claimable_lightning_sats),
        ("confirming", b.pending_board_sats),
    ] {
        if sats > 0 {
            out.push(HeldBack { kind, sats });
        }
    }
    out
}

/// How many sats (and coins) the wallet's own round list holds right now:
/// spendable coins named as inputs of an active round participation. The
/// wallet may still count these as spendable, and its "in a round" figure can
/// say 0 while a round holds them, so Home and "Move my money now" read the
/// round list itself. Whoever started the round (this server or the wallet)
/// makes no difference.
pub(crate) fn locked_in_rounds(
    spendable: &[crate::wallet::barkd::Vtxo],
    participations: &[crate::wallet::barkd::RoundParticipation],
) -> (i64, usize) {
    let held: std::collections::HashSet<&str> = participations
        .iter()
        .filter(|p| p.is_active())
        .flat_map(|p| p.inputs.iter().map(String::as_str))
        .collect();
    spendable
        .iter()
        .filter(|v| held.contains(v.id.as_str()))
        .fold((0, 0), |(sats, n), v| (sats + v.amount_sats, n + 1))
}

/// Active round participations whose coins no recorded renewal covers: a
/// renewal the wallet started by itself. Each comes back as its coin ids and
/// their total, so it can be written down like a renewal this server asked
/// for. A participation with no readable coins is left out (nothing to
/// track it by), and so is one that shares any coin with a renewal already
/// recorded, which keeps a round from being recorded twice.
pub(crate) fn wallet_started_rounds(
    recorded: &[RequestedRenewal],
    participations: &[crate::wallet::barkd::RoundParticipation],
    amounts: &std::collections::HashMap<String, i64>,
) -> Vec<(Vec<String>, i64)> {
    let mut known: std::collections::HashSet<&str> = recorded
        .iter()
        .flat_map(|r| r.inputs.iter().map(String::as_str))
        .collect();
    let mut out = Vec::new();
    for p in participations {
        if !p.is_active() || p.inputs.is_empty() {
            continue;
        }
        if p.inputs.iter().any(|i| known.contains(i.as_str())) {
            continue;
        }
        known.extend(p.inputs.iter().map(String::as_str));
        let sats: i64 = p
            .inputs
            .iter()
            .map(|i| amounts.get(i).copied().unwrap_or(0))
            .sum();
        out.push((p.inputs.clone(), sats));
    }
    out
}

/// Bitcoin's target block time, used to turn blocks into seconds.
const SECS_PER_BLOCK: i64 = 600;

// The sweep minimums and the smallest Ark payment live in `payout_rule`, the file the
// Kani proofs read; these names stay so every other path keeps working.
pub use crate::payout_rule::{
    ARK_MIN_SEND_SATS, MIN_ONCHAIN_SWEEP_EXCESS_SATS, MIN_SWEEP_EXCESS_SATS,
};

/// Most coins in one refresh request. Bark 0.9 takes the 1,000 soonest-expiring
/// coins and its server refuses larger refreshes from older wallets, so a
/// request never asks for more; the rest follow on the next cycle.
pub const MAX_REFRESH_COINS: usize = 1_000;

/// Bark 0.9's changelog: a payment that spends a coin under "about 1,300 sats"
/// can fail with an upgrade error when the wallet is Bark 0.8.1 or older and
/// the Ark server is 0.9 (see docs/dev/archive/BARK_0_9_REVIEW.md). Shown on Settings
/// as guidance next to the send minimum; nothing is forced. The figure is from
/// the changelog and is to be confirmed by Second.
pub const SMALL_COIN_SATS: i64 = 1_300;

/// What an on-chain withdrawal is assumed to weigh when the network fee is
/// estimated (virtual bytes). Deliberately on the high side.
pub const ONCHAIN_SEND_VBYTES_ESTIMATE: i64 = 400;

/// An on-chain withdrawal is held back unless at least this many sats would be
/// left for the owner after the estimated network fee: well above Bitcoin's
/// own dust limit (546) and Bark's isolation size (330), so what arrives is a
/// normal coin.
pub const ONCHAIN_MIN_ARRIVAL_SATS: i64 = 1_000;

/// The fee rate (sat/vB) assumed for the check above when the real one cannot
/// be read. Only a button press gets here (an automatic withdrawal that cannot
/// read fees waits, as before).
pub const UNREADABLE_FEE_GUESS_SAT_VB: i64 = 50;

/// `Some(plain words)` when an on-chain withdrawal of `total` sats would leave
/// too little after the estimated network fee at `fee_sat_vb`. Nothing is sent
/// then: the money stays in the till.
pub(crate) fn onchain_arrival_problem(total: i64, fee_sat_vb: i64) -> Option<String> {
    let fee = fee_sat_vb
        .max(0)
        .saturating_mul(ONCHAIN_SEND_VBYTES_ESTIMATE);
    let arrives = total.saturating_sub(fee);
    if arrives >= ONCHAIN_MIN_ARRIVAL_SATS {
        return None;
    }
    let what = if arrives <= 0 {
        format!(
            "The network fee for an on-chain withdrawal (about {fee} sats at today's fees) is more than the {total} sats that would be sent."
        )
    } else {
        format!(
            "Only about {arrives} sats would arrive after the network fee (about {fee} sats at today's fees)."
        )
    };
    Some(format!(
        "{what} That is too little to be worth sending, so nothing was sent and your money stays in the till. It goes out once there is more, or when fees are lower."
    ))
}

/// Setting: unix time of the last send the Ark server (or barkd) refused
/// because the wallet software is too old (`"0"` or missing = no such refusal).
pub const WALLET_UPDATE_NEEDED_KEY: &str = "wallet_update_needed_at";
/// After such a refusal the automatic transfer stops asking for this long
/// (then tries once more, so it resumes by itself after an update). "Move my
/// money now" always tries.
const UPDATE_NEEDED_PAUSE_SECS: i64 = 6 * 3600;
/// Home shows the "needs an update" line for this long after the last refusal
/// (a retry that is refused again renews it), and the phone alert is repeated
/// no sooner than this.
pub const UPDATE_NEEDED_SHOW_SECS: i64 = 24 * 3600;

/// Does this error from barkd say the wallet software is too old for the Ark
/// server? Bark 0.9's changelog says an older wallet "can fail with an upgrade
/// error" when it spends a small coin (docs/dev/archive/BARK_0_9_REVIEW.md). The exact
/// text is not yet confirmed by Second, so this looks for the words that any
/// such message must carry. A wrong guess only pauses the automatic transfer
/// for a few hours and shows a line on Home; no money is ever moved by it.
pub(crate) fn is_update_needed_error(msg: &str) -> bool {
    let m = msg.to_lowercase();
    [
        "upgrade",
        "outdated",
        "too old",
        "update your wallet",
        "unsupported client version",
        "unsupported wallet version",
    ]
    .iter()
    .any(|w| m.contains(w))
}

fn update_needed_at(conn: &Connection) -> i64 {
    crate::settings::get(conn, WALLET_UPDATE_NEEDED_KEY)
        .ok()
        .flatten()
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(0)
}

/// The automatic transfer should not ask again yet.
pub(crate) fn update_needed_paused(conn: &Connection, now: i64) -> bool {
    let at = update_needed_at(conn);
    at > 0 && now - at < UPDATE_NEEDED_PAUSE_SECS
}

/// Home should show the "needs an update" line.
pub fn update_needed_showing(conn: &Connection, now: i64) -> bool {
    let at = update_needed_at(conn);
    at > 0 && now - at < UPDATE_NEEDED_SHOW_SECS
}

/// Remember a refusal for old wallet software; queue ONE phone alert (not one
/// per retry).
fn mark_update_needed(conn: &Connection, now: i64) -> Result<(), AppError> {
    let before = update_needed_at(conn);
    crate::settings::set(conn, WALLET_UPDATE_NEEDED_KEY, &now.to_string())?;
    if before <= 0 || now - before >= UPDATE_NEEDED_SHOW_SECS {
        crate::alerts::queue_notice(conn, "wallet_update_needed")?;
    }
    Ok(())
}

const MIN_TRIGGER_BLOCKS: i64 = 12;

/// How many blocks before expiry a coin is refreshed.
///
/// Refreshing is cheaper the closer a coin is to expiry (on mainnet it is
/// free in the last two days and 0.2% before that), so we wait as long as is
/// safe: until the coin is inside the server's free window, and no earlier
/// than the configured lead time asks. A third of the coin lifetime is the
/// outer limit so a short-lived coin is never refreshed the moment it is
/// made (a new coin on a server whose coins live a day would otherwise be
/// "due" at once, forever). If the server's terms are unknown this is just
/// the configured lead time, the older and more cautious rule.
pub fn refresh_trigger_blocks(
    lead_secs: u64,
    terms: Option<crate::wallet::barkd::ArkTerms>,
) -> i64 {
    let mut blocks = ((lead_secs as i64) / SECS_PER_BLOCK).max(1);
    let Some(terms) = terms else {
        return blocks;
    };
    if let Some(free_below) = terms.free_refresh_below_blocks {
        blocks = blocks.min(free_below - 1);
    }
    if let Some(lifetime) = terms.vtxo_lifetime_blocks {
        blocks = blocks.min(lifetime / 3);
    }
    let mut blocks = blocks.max(MIN_TRIGGER_BLOCKS);
    // A refresh waits for the server's next round. If rounds are so slow
    // that fewer than MIN_ROUNDS_BEFORE_EXPIRY fit between the renewal point
    // and expiry, renew earlier, even if that costs a fee: not expiring
    // matters more. Never past half a coin's life, so a fresh coin is not
    // due again the moment it is made.
    if let Some(interval) = terms.round_interval_secs.filter(|s| *s > 0) {
        let mut needed =
            (MIN_ROUNDS_BEFORE_EXPIRY * interval + SECS_PER_BLOCK - 1) / SECS_PER_BLOCK;
        if let Some(lifetime) = terms.vtxo_lifetime_blocks {
            needed = needed.min(lifetime / 2);
        }
        blocks = blocks.max(needed);
    }
    blocks
}

/// Plain words for how long a coin has left.
fn time_left_words(secs: i64) -> String {
    if secs < 3_600 {
        "less than an hour".to_string()
    } else if secs < 2 * 86_400 {
        let h = secs / 3_600;
        format!("about {h} {}", if h == 1 { "hour" } else { "hours" })
    } else {
        format!("about {} days", secs / 86_400)
    }
}

/// Why a renewal was asked for, in plain words, for the note on the upkeep
/// line. Coins paid over Ark keep the payer's expiry, so a coin can arrive
/// already close to expiring; the wallet can also say coins must be
/// refreshed before they can be sent; and small coins can be added so the
/// request reaches the wallet's minimum.
pub(crate) fn renew_reason(
    timed: usize,
    soonest_secs: Option<i64>,
    flagged: usize,
    merged: usize,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    if timed > 0 {
        parts.push(match soonest_secs {
            Some(s) => format!(
                "{timed} {} close to expiring (the soonest has {} left)",
                if timed == 1 { "coin is" } else { "coins are" },
                time_left_words(s.max(0))
            ),
            None => format!(
                "{timed} {} due and the expiry could not be read",
                if timed == 1 { "coin is" } else { "coins are" }
            ),
        });
    }
    if flagged > 0 {
        parts.push(format!(
            "your wallet said {flagged} more {} be refreshed before {} can be sent",
            if flagged == 1 {
                "coin must"
            } else {
                "coins must"
            },
            if flagged == 1 { "it" } else { "they" }
        ));
    }
    if merged > 0 {
        parts.push(format!(
            "{merged} small {} added so the total reaches the {MIN_RENEW_SATS}-sat minimum",
            if merged == 1 {
                "coin was"
            } else {
                "coins were"
            }
        ));
    }
    if parts.is_empty() {
        "the wallet asked for them".to_string()
    } else {
        parts.join("; ")
    }
}

/// At least this many rounds must fit between the renewal point and expiry
/// (room for a failed round to be retried).
const MIN_ROUNDS_BEFORE_EXPIRY: i64 = 4;

/// The smallest amount the wallet can renew: coins being refreshed must add
/// up to at least Bitcoin's taproot dust limit (pinned OpenAPI, refresh and
/// offboard requests: "must be >= P2TR_DUST"). The owner's signet test saw a
/// 136-sat renewal refused.
pub const MIN_RENEW_SATS: i64 = 330;

/// Settings keys for coins too small to renew (Home shows one plain line).
pub const TOO_SMALL_SATS_KEY: &str = "renewal_too_small_sats";
pub const TOO_SMALL_LAPSE_AT_KEY: &str = "renewal_too_small_lapse_at";
/// Settings key: renewals requested but not yet seen finished (JSON).
const REQUESTED_RENEWALS_KEY: &str = "renewals_requested";
/// A requested renewal whose coins are still there, with no round holding
/// them, is counted as failed after this long (and its coins become eligible
/// again). Long enough for an hourly mainnet round plus its confirmations, so
/// a round list we misread can never turn a working renewal into a false
/// "renewing is not working" warning.
const REQUESTED_GIVE_UP_SECS: i64 = 2 * 3600;

/// A coin this close to expiry (a quarter of the renewal lead time) is asked
/// for again even if a round is supposed to hold it, at most this often. A
/// round participation that never finishes must not be the reason a coin
/// expires: asking again costs nothing, expiring costs the coin.
const LAST_RESORT_RETRY_SECS: i64 = 3600;
/// A coin outside the server's free renewal window is only pulled into a
/// renewal to rescue a too-small coin if it is at most this many times the
/// rescued amount (its renewal fee, at most about 0.5%, then stays below
/// what is rescued). Matters with an on-chain payout, where the server may
/// hold one large coin.
const MERGE_MAX_PAID_MULTIPLE: i64 = 100;

/// An emergency withdrawal is running (see `exit_pause`).
struct ExitPause {
    reason: String,
    /// Coins being withdrawn; `None` when barkd could not say.
    exiting: Option<std::collections::HashSet<String>>,
}

/// A renewal the wallet accepted, waiting for its round.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct RequestedRenewal {
    /// The `settlements` row that says "requested".
    pub row: String,
    /// The coins sent to the round.
    pub inputs: Vec<String>,
    /// When it was requested (unix seconds).
    pub at: i64,
    /// The wallet started this round itself; this server only wrote it down.
    /// Such a round never counts as "just asked for", so a coin close to
    /// expiry is still asked for again as before (see the last-resort rule).
    #[serde(default)]
    pub by_wallet: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RenewalOutcome {
    Waiting,
    Renewed,
    Failed(&'static str),
}

/// What happened to a requested renewal, from the coin list and the round
/// list. `present`: coin ids still in the wallet (spendable or locked).
/// `held` / `dead`: inputs of active / failed-or-canceled participations.
/// `rounds_known`: the round list could be read this cycle.
pub(crate) fn judge_requested(
    r: &RequestedRenewal,
    present: &std::collections::HashSet<&str>,
    held: &std::collections::HashSet<&str>,
    dead: &std::collections::HashSet<&str>,
    rounds_known: bool,
    now: i64,
) -> RenewalOutcome {
    let any =
        |set: &std::collections::HashSet<&str>| r.inputs.iter().any(|i| set.contains(i.as_str()));
    if any(held) {
        return RenewalOutcome::Waiting;
    }
    if any(dead) {
        return RenewalOutcome::Failed(
            "the Ark server's round did not complete; the coins will be renewed again",
        );
    }
    if !any(present) {
        // The old coins are gone: the round replaced them with fresh ones.
        return RenewalOutcome::Renewed;
    }
    if now - r.at >= REQUESTED_GIVE_UP_SECS {
        return RenewalOutcome::Failed(if rounds_known {
            "the coins were not taken into a round; they will be renewed again"
        } else {
            "no sign of the round finishing; the coins will be renewed again"
        });
    }
    RenewalOutcome::Waiting
}

/// barkd (or Second's server) refused because the coins are already in a
/// round: that is renewal in progress, not a failure. Matches the wording
/// loosely on purpose; anything else is still counted as a failure.
pub(crate) fn is_already_in_round(reason: &str) -> bool {
    let r = reason.to_lowercase();
    let about_coins = r.contains("round") || r.contains("participat") || r.contains("vtxo");
    about_coins
        && (r.contains("already")
            || r.contains("held")
            || r.contains("replace")
            || r.contains("locked"))
}

/// One settlement cycle at a time, whoever starts it (the timer or the
/// owner's "move my money now" button), so two cycles never renew or send
/// the same coins at once.
static CYCLE_LOCK: std::sync::LazyLock<tokio::sync::Mutex<()>> =
    std::sync::LazyLock::new(|| tokio::sync::Mutex::new(()));

/// Hold off every transfer (automatic or "move my money now") until the guard
/// is dropped. Used while the emergency withdrawal takes over the coins.
pub(crate) async fn lock_cycle() -> tokio::sync::MutexGuard<'static, ()> {
    CYCLE_LOCK.lock().await
}

/// Minimum gap between refresh attempts for VTXOs whose expiry we cannot
/// determine (no timestamp and no resolvable height).
const UNKNOWN_EXPIRY_RETRY_SECS: i64 = 3600;

/// Pick VTXOs (largest first) until they cover `target` sats. Returns the
/// chosen ids and their total. Offboarding is per whole VTXO, so the total
/// can exceed `target` by up to one VTXO; it is never below it unless the
/// wallet holds less than `target` spendable.
pub(crate) fn select_vtxos_covering(
    vtxos: &[crate::wallet::barkd::Vtxo],
    target: i64,
) -> (Vec<String>, i64) {
    let mut sorted: Vec<&crate::wallet::barkd::Vtxo> =
        vtxos.iter().filter(|v| !v.id.is_empty()).collect();
    sorted.sort_by_key(|v| std::cmp::Reverse(v.amount_sats));
    let (mut ids, mut total) = (Vec::new(), 0i64);
    for v in sorted {
        if total >= target {
            break;
        }
        ids.push(v.id.clone());
        total += v.amount_sats;
    }
    (ids, total)
}

/// Settings key: the id of the unsettled transfer the phone alert was already
/// sent for, so a long wait sends one alert, not one per check.
/// A "sending" line is shown to the owner as unclear only after this long.
const SENDING_SHOWN_AFTER_SECS: i64 = 120;
const TRANSFER_UNKNOWN_ALERTED_KEY: &str = "transfer_unknown_alerted";
/// A send must be at least this much older than the history entry it is
/// matched with, in the other direction: history times can differ a little.
const HISTORY_MATCH_SLACK_SECS: i64 = 300;
/// How far above the amount a matching history entry may be (network fee).
const HISTORY_MATCH_FEE_ROOM_SATS: i64 = 10_000;
/// An on-chain send whose coins are all still in the wallet this long after
/// the attempt did not happen (a withdrawal waits for an Ark round, and the
/// wallet can list coins in a round as free for up to about an hour).
const OFFBOARD_NOT_SENT_AFTER_SECS: i64 = 7_200;

/// A send whose outcome nobody knows: the server wrote "sending" and then
/// restarted, or the request timed out before an answer came back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsettledSend {
    pub id: String,
    pub kind: String,
    pub amount_sats: i64,
    pub destination: String,
    pub created_at: i64,
    pub vtxos: Vec<String>,
}

/// The oldest transfer whose outcome is unknown, if any. Sends run one at a
/// time under [`CYCLE_LOCK`], so a "sending" line found when a cycle starts
/// was left behind by a restart.
pub fn unsettled_send(conn: &Connection) -> Result<Option<UnsettledSend>, AppError> {
    unsettled_send_older_than(conn, 0)
}

/// [`unsettled_send`], but a "sending" line counts only once it is at least
/// `sending_min_age_secs` old. Home and the owner's two buttons use this, so a
/// transfer that is merely in flight right now is never shown as unclear.
pub fn unsettled_send_older_than(
    conn: &Connection,
    sending_min_age_secs: i64,
) -> Result<Option<UnsettledSend>, AppError> {
    let row = conn
        .query_row(
            "SELECT id, kind, amount_sats, destination, created_at, detail FROM settlements
             WHERE (status = 'unknown' OR (status = 'sending' AND created_at <= ?1))
             ORDER BY created_at ASC, rowid ASC LIMIT 1",
            params![now_unix() - sending_min_age_secs],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, Option<String>>(5)?,
                ))
            },
        )
        .optional()?;
    Ok(
        row.map(|(id, kind, amount_sats, destination, created_at, detail)| {
            let vtxos = detail
                .as_deref()
                .and_then(|d| serde_json::from_str::<serde_json::Value>(d).ok())
                .and_then(|v| v.get("vtxos").cloned())
                .and_then(|v| serde_json::from_value::<Vec<String>>(v).ok())
                .unwrap_or_default();
            UnsettledSend {
                id,
                kind,
                amount_sats,
                destination,
                created_at,
                vtxos,
            }
        }),
    )
}

/// Home should show the "a transfer may or may not have gone out" line.
pub fn transfer_unknown_showing(conn: &Connection) -> bool {
    matches!(
        unsettled_send_older_than(conn, SENDING_SHOWN_AFTER_SECS),
        Ok(Some(_))
    )
}

/// The owner says how an unknown transfer ended. Returns false if there was
/// none to settle.
pub fn resolve_unsettled(conn: &Connection, arrived: bool) -> Result<bool, AppError> {
    let Some(u) = unsettled_send_older_than(conn, SENDING_SHOWN_AFTER_SECS)? else {
        return Ok(false);
    };
    let (status, detail) = if arrived {
        ("broadcast", "You confirmed it arrived.")
    } else {
        (
            "failed",
            "You confirmed it did not arrive; nothing was sent.",
        )
    };
    conn.execute(
        "UPDATE settlements SET status = ?1, detail = ?2 WHERE id = ?3",
        params![status, detail, u.id],
    )?;
    Ok(true)
}

/// Before the owner's "It did not arrive" is accepted: does the wallet's own
/// history show this transfer? `Ok(None)` = there is no unclear transfer,
/// `Ok(Some(true))` = the history shows it (so "did not arrive" would be wrong
/// and the money could be sent twice), `Ok(Some(false))` = it does not show.
/// An error means the history could not be read, which is NOT the same as
/// "not shown": the caller must refuse and ask to try again.
pub async fn unsettled_shows_in_history(
    client: &BarkdClient,
    db: &Db,
) -> Result<Option<bool>, AppError> {
    let Some(u) = db
        .call(|c| unsettled_send_older_than(c, SENDING_SHOWN_AFTER_SECS))
        .await?
    else {
        return Ok(None);
    };
    let page = client.history().await?;
    Ok(Some(history_may_show_send(&u, &page.entries)))
}

/// Could the wallet history show this send going out, or still going out?
/// The guard for the owner's "It did not arrive", so it is generous on
/// purpose: any movement to the same destination (or an outbound one whose
/// destinations cannot be read) that is not clearly older than the attempt,
/// whatever its amount, and whatever its status except a definite end
/// without sending (`failed`, `canceled`). A `pending` send is still on its
/// way: saying it did not arrive would let it be sent again.
pub(crate) fn history_may_show_send(
    u: &UnsettledSend,
    entries: &[crate::wallet::barkd::HistoryEntry],
) -> bool {
    entries.iter().any(|e| {
        let ended_unsent = e.status.as_deref().is_some_and(|s| {
            s.eq_ignore_ascii_case("failed") || s.eq_ignore_ascii_case("canceled")
        });
        let names_it = match e.sent_to_destinations() {
            Some(_) => e.sent_to_contains(&u.destination),
            None => e.outbound_sats().is_some(),
        };
        !ended_unsent
            && names_it
            && e.detected_at_unix()
                .is_none_or(|t| t >= u.created_at - HISTORY_MATCH_SLACK_SECS)
    })
}

/// Plain words for the sweep note and Home while a transfer is unclear.
pub const TRANSFER_UNKNOWN_NOTE: &str = "A transfer to your payout address may or may not have gone out: it was interrupted before the server heard back. Your money is safe either way. No more transfers are made until this is cleared, so it is not sent again by mistake. Check your payout wallet, then tell the server below whether it arrived.";

/// Did this failed send possibly go through anyway? A timeout, a dropped
/// connection after the request left, or an answer we could not read: yes.
/// A clear refusal, a connection that never opened or an error answer: no.
pub(crate) fn send_outcome_unknown(err: &crate::wallet::WalletError) -> bool {
    use crate::wallet::WalletError;
    match err {
        WalletError::Unavailable(m) => {
            m.contains("timed out")
                || m.contains("request failed")
                // A gateway that gave up waiting says nothing about whether
                // the send went through behind it.
                || m.contains("HTTP 502")
                || m.contains("HTTP 504")
        }
        WalletError::Rejected(m) => m.contains("unparseable response"),
    }
}

/// How many wallet-history entries look like this unclear send: outbound,
/// successful (or not yet reported either way), to the same destination, for
/// about the same amount, and not older than the attempt (minus a little
/// slack) nor in the future.
pub(crate) fn count_history_matches(
    u: &UnsettledSend,
    entries: &[crate::wallet::barkd::HistoryEntry],
    now: i64,
) -> usize {
    entries
        .iter()
        .filter(|e| {
            e.status
                .as_deref()
                .is_none_or(|s| s.eq_ignore_ascii_case("successful"))
                && e.outbound_sats().is_some_and(|n| {
                    n >= u.amount_sats && n <= u.amount_sats + HISTORY_MATCH_FEE_ROOM_SATS
                })
                && e.sent_to_contains(&u.destination)
                && e.detected_at_unix().is_some_and(|t| {
                    t >= u.created_at - HISTORY_MATCH_SLACK_SECS
                        && t <= now + HISTORY_MATCH_SLACK_SECS
                })
        })
        .count()
}

/// A transfer already marked sent: (amount in sats, when it was made).
pub(crate) type SentTransfer = (i64, i64);

/// Like [`count_history_matches`], but an entry that could just as well be a
/// transfer already marked sent to the same address is not counted. Found by
/// review (26 November 2026): without this, a timed-out send that really did
/// not go could be "confirmed" by an earlier, larger transfer's history entry,
/// and the records would show money paid out that was still in the wallet.
/// Such a send stays unclear, and the owner is asked.
pub(crate) fn count_unclaimed_history_matches(
    u: &UnsettledSend,
    entries: &[crate::wallet::barkd::HistoryEntry],
    now: i64,
    already_sent: &[SentTransfer],
) -> usize {
    entries
        .iter()
        .filter(|e| count_history_matches(u, std::slice::from_ref(e), now) == 1)
        .filter(|e| {
            !already_sent.iter().any(|(amount, created_at)| {
                e.outbound_sats()
                    .is_some_and(|n| n >= *amount && n <= amount + HISTORY_MATCH_FEE_ROOM_SATS)
                    && e.detected_at_unix()
                        .is_some_and(|t| t >= created_at - HISTORY_MATCH_SLACK_SECS)
            })
        })
        .count()
}

/// Could any wallet-history entry be this send, whatever its status or
/// amount? Used before concluding a send did NOT happen, so it counts
/// generously: any movement naming the destination (or with a `sent_to` we
/// cannot read) that is not clearly older than the attempt.
pub(crate) fn any_history_trace(
    u: &UnsettledSend,
    entries: &[crate::wallet::barkd::HistoryEntry],
) -> bool {
    entries.iter().any(|e| {
        let names_it = match e.sent_to_destinations() {
            Some(_) => e.sent_to_contains(&u.destination),
            // An outbound movement whose destinations we cannot read could be it.
            None => e.outbound_sats().is_some(),
        };
        names_it
            && e.detected_at_unix()
                .is_none_or(|t| t >= u.created_at - HISTORY_MATCH_SLACK_SECS)
    })
}

/// Do the wallet's round participations prove none of these coins is still
/// waiting in a round? `None` (the list could not be read) proves nothing,
/// and neither does an active participation whose coins we cannot read.
pub(crate) fn rounds_clear_of(
    coins: &[String],
    participations: Option<&[crate::wallet::barkd::RoundParticipation]>,
) -> bool {
    participations.is_some_and(|ps| {
        !ps.iter().any(|p| {
            p.is_active() && (p.inputs.is_empty() || p.inputs.iter().any(|i| coins.contains(i)))
        })
    })
}

pub struct SettlementEngine {
    client: BarkdClient,
    db: Db,
    config: Arc<Config>,
    /// Last time we refreshed unknown-expiry VTXOs (in-memory throttle).
    last_unknown_refresh: std::sync::Mutex<Option<i64>>,
    /// Last refused-sweep reason recorded, so a persistent refusal writes
    /// ONE `settlements` row instead of one per tick (was unbounded growth).
    last_refusal: std::sync::Mutex<Option<String>>,
}

impl SettlementEngine {
    pub fn new(client: BarkdClient, db: Db, config: Arc<Config>) -> Self {
        Self {
            client,
            db,
            config,
            last_unknown_refresh: std::sync::Mutex::new(None),
            last_refusal: std::sync::Mutex::new(None),
        }
    }

    fn forget_refusal(&self) {
        *self.last_refusal.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// Run forever on the configured interval.
    pub async fn run(self) {
        let mut ticker = tokio::time::interval(Duration::from_secs(
            self.config.settlement_interval_secs.max(1),
        ));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        // SUPERVISION (beta hardening): one spawned task per tick so a panic
        // is logged and the engine keeps running (renewal is what keeps
        // funds alive; it must not die silently).
        let this = Arc::new(self);
        loop {
            ticker.tick().await;
            let worker = Arc::clone(&this);
            match tokio::spawn(async move { worker.tick().await }).await {
                Ok(Ok(report))
                    if report.refreshed_vtxos > 0
                        || report.swept_sats.is_some()
                        || report.sweep_refused.is_some() =>
                {
                    tracing::info!(
                        refreshed = report.refreshed_vtxos,
                        swept_sats = ?report.swept_sats,
                        "settlement tick acted"
                    );
                }
                Ok(Ok(_)) => {}
                Ok(Err(err)) => tracing::warn!(error = %err, "settlement tick failed"),
                Err(join_err) => {
                    tracing::error!(error = %join_err, "settlement tick PANICKED; continuing")
                }
            }
        }
    }

    /// One settlement cycle.
    pub async fn tick(&self) -> Result<TickReport, AppError> {
        self.cycle(false).await
    }

    /// The merchant pressed "move my money now": one cycle that sweeps the
    /// WHOLE till to the payout address, ignoring the send minimum and the
    /// on-chain fee limit (they asked for it).
    pub async fn sweep_now(&self) -> Result<TickReport, AppError> {
        self.cycle(true).await
    }

    /// Bring "requested" renewals up to date (renewed, failed or still
    /// waiting) and return the coin ids that must not be asked for again
    /// this cycle: inputs of active round participations and of renewals
    /// still waiting.
    async fn settle_requested_renewals(
        &self,
        vtxos: &crate::wallet::barkd::VtxoSet,
        participations: Option<&[crate::wallet::barkd::RoundParticipation]>,
        now: i64,
    ) -> Result<
        (
            std::collections::HashSet<String>,
            std::collections::HashSet<String>,
        ),
        AppError,
    > {
        use std::collections::HashSet;
        let present: HashSet<String> = vtxos
            .spendable
            .iter()
            .chain(vtxos.pending.iter())
            .map(|v| v.id.clone())
            .collect();
        let mut held: HashSet<String> = HashSet::new();
        let mut dead: HashSet<String> = HashSet::new();
        for p in participations.unwrap_or(&[]) {
            let into = if p.is_active() { &mut held } else { &mut dead };
            into.extend(p.inputs.iter().cloned());
        }
        let rounds_known = participations.is_some();
        let (held_c, present_c, dead_c) = (held.clone(), present, dead);
        // A round the wallet started by itself is written down like one this
        // server asked for, so Home lists it, says when it starts, and the
        // sweep waits for it the same way.
        let parts_c: Vec<crate::wallet::barkd::RoundParticipation> =
            participations.unwrap_or(&[]).to_vec();
        let amounts_c: std::collections::HashMap<String, i64> = vtxos
            .spendable
            .iter()
            .chain(vtxos.pending.iter())
            .map(|v| (v.id.clone(), v.amount_sats))
            .collect();
        let (waiting, recent): (HashSet<String>, HashSet<String>) = self
            .db
            .call(move |conn| {
                let mut list = load_requested(conn)?;
                for (inputs, sats) in wallet_started_rounds(&list, &parts_c, &amounts_c) {
                    let row = record_id(
                        conn,
                        "renew",
                        sats,
                        "",
                        "requested",
                        Some(&format!(
                            "started by the wallet itself: {} coins in an Ark round",
                            inputs.len()
                        )),
                    )?;
                    list.push(RequestedRenewal {
                        row,
                        inputs,
                        at: now,
                        by_wallet: true,
                    });
                }
                if list.is_empty() {
                    return Ok((HashSet::new(), HashSet::new()));
                }
                let p: HashSet<&str> = present_c.iter().map(String::as_str).collect();
                let h: HashSet<&str> = held_c.iter().map(String::as_str).collect();
                let d: HashSet<&str> = dead_c.iter().map(String::as_str).collect();
                let mut keep = Vec::new();
                let mut waiting = HashSet::new();
                let mut recent = HashSet::new();
                for r in list {
                    match judge_requested(&r, &p, &h, &d, rounds_known, now) {
                        RenewalOutcome::Waiting => {
                            waiting.extend(r.inputs.iter().cloned());
                            if !r.by_wallet && now - r.at < LAST_RESORT_RETRY_SECS {
                                recent.extend(r.inputs.iter().cloned());
                            }
                            keep.push(r);
                        }
                        RenewalOutcome::Renewed => {
                            conn.execute(
                                "UPDATE settlements SET status = 'renewed', detail = ?2 WHERE id = ?1",
                                params![r.row, "renewed in an Ark round"],
                            )?;
                        }
                        RenewalOutcome::Failed(why) => {
                            conn.execute(
                                "UPDATE settlements SET status = 'failed', detail = ?2 WHERE id = ?1",
                                params![r.row, why],
                            )?;
                        }
                    }
                }
                save_requested(conn, &keep)?;
                Ok((waiting, recent))
            })
            .await?;
        held.extend(waiting);
        Ok((held, recent))
    }

    /// While an emergency withdrawal runs, renewals and sweeps would fight
    /// it over the same coins, so the whole cycle pauses. Also keeps the
    /// "ready to claim" flag (Home, phone alert) up to date, and notices when
    /// the withdrawal is over. `Some` = paused: `exiting` lists the coins
    /// being withdrawn when barkd could say (other coins are still renewed,
    /// so a payment that arrives meanwhile cannot expire); `None` there means
    /// barkd could not say, and nothing at all is touched.
    async fn exit_pause(&self) -> Result<Option<ExitPause>, AppError> {
        use crate::emergency_exit as ee;
        let started: Option<i64> = self
            .db
            .call(|c| crate::settings::get(c, ee::EXIT_STARTED_AT_KEY))
            .await?
            .and_then(|v| v.parse().ok());
        let live = match self.client.exits_live().await {
            Ok(v) => Some(ee::parse_live(&v)),
            Err(err) => {
                if started.is_some() {
                    tracing::warn!(error = %err, "settlement: exit status unavailable; staying paused");
                }
                None
            }
        };
        let now = now_unix();
        let claimable = live.as_deref().is_some_and(ee::any_claimable);
        // Over: started a while ago and barkd lists nothing still running.
        let over =
            started.is_some_and(|t| now - t > 120) && live.as_ref().is_some_and(Vec::is_empty);
        let known = live.is_some();
        let running = live.as_ref().is_some_and(|l| !l.is_empty());
        // barkd runs an exit nobody started from Settings (for example one
        // carried over in a restored wallet folder): adopt it, so Home shows
        // the red line while renewals and sweeps are paused.
        let adopt = running && started.is_none();
        self.db
            .call(move |c| {
                if known {
                    if claimable {
                        crate::settings::set(c, ee::EXIT_CLAIMABLE_KEY, "true")?;
                    } else {
                        delete_setting(c, ee::EXIT_CLAIMABLE_KEY)?;
                    }
                }
                if over {
                    delete_setting(c, ee::EXIT_STARTED_AT_KEY)?;
                    delete_setting(c, ee::EXIT_DESTINATION_KEY)?;
                }
                if adopt {
                    crate::settings::set(c, ee::EXIT_STARTED_AT_KEY, &now.to_string())?;
                }
                Ok(())
            })
            .await?;
        let paused = (started.is_some() && !over) || running;
        Ok(paused.then(|| ExitPause {
            reason: "An emergency withdrawal is in progress, so normal transfers are paused."
                .to_string(),
            exiting: live.map(|l| l.into_iter().map(|e| e.vtxo_id).collect()),
        }))
    }

    async fn cycle(&self, manual: bool) -> Result<TickReport, AppError> {
        let _one_at_a_time = CYCLE_LOCK.lock().await;
        let mut report = TickReport::default();
        let exit = self.exit_pause().await?;
        if let Some(ExitPause {
            reason,
            exiting: None,
        }) = &exit
        {
            // barkd cannot say which coins are being withdrawn: touch none.
            if manual {
                report.sweep_refused = Some(reason.clone());
            }
            return Ok(report);
        }
        let exiting: std::collections::HashSet<String> = exit
            .as_ref()
            .and_then(|e| e.exiting.clone())
            .unwrap_or_default();

        // NOTE: the sweep destination guard lives right before the sweep
        // section, NOT here. A missing destination disables SWEEPING, never
        // renewal — renewal is what keeps boarded/received funds alive, and
        // it must run regardless of where sweeps would go.

        let mut vtxos = self.client.vtxos().await.map_err(AppError::from)?;
        // Renewal only needs the coin list. A balance that cannot be read
        // right now must not stop it; the sweep further down needs it and
        // reports the error then.
        let mut balances = self.client.balances().await.map_err(AppError::from);
        if let Err(err) = &balances {
            tracing::warn!(error = %err, "settlement: balance unavailable; renewing anyway");
        }

        let now = now_unix();
        // How long before expiry a coin is refreshed. The Ark server's own
        // terms (coin lifetime, free refresh window) shape this; if they
        // cannot be read we keep the configured lead time unchanged.
        let terms = match self.client.ark_terms().await {
            Ok(t) => Some(t),
            Err(err) => {
                tracing::warn!(error = %err, "settlement: Ark server terms unavailable; using the configured renewal lead time");
                None
            }
        };
        // Extra renewals for coins the wallet flags (below) stay inside the
        // server's free window when one is known, so they never cost a fee.
        let topup_horizon_secs = terms
            .and_then(|t| t.free_refresh_below_blocks)
            .map(|b| (b - 1).max(0) * SECS_PER_BLOCK);
        let lead =
            refresh_trigger_blocks(self.config.renewal_lead_time_secs, terms) * SECS_PER_BLOCK;
        // The phone alert for coins near expiry is measured against this.
        // Best effort: nothing here may stop a renewal.
        let lead_text = lead.to_string();
        if let Err(err) = self
            .db
            .call(move |conn| {
                crate::settings::set(conn, crate::alerts::RENEWAL_TRIGGER_KEY, &lead_text)
            })
            .await
        {
            tracing::warn!(error = %err, "settlement: could not save the renewal point");
        }

        // 1. Renewal: refresh spendable VTXOs inside the renewal window,
        //    before their per-VTXO expiry. A VTXO barkd already refreshed
        //    drops out of the window by itself, so this stays quiet when
        //    renewal is already handled.
        //
        // BETA-HARDENING FIX (P0): barkd reports expiry as a block HEIGHT
        // (`expiry_height`), usually with no `expires_at`. The old filter
        // treated "no timestamp" as due, so (a) real VTXOs were refreshed on
        // EVERY tick regardless of expiry, and (b) never honoured the lead
        // time. We now convert heights with the chain tip. Genuinely unknown
        // expiry is still refreshed (fail safe) but at most once per
        // UNKNOWN_EXPIRY_RETRY_SECS, not every tick.
        let needs_tip = vtxos
            .spendable
            .iter()
            .any(|v| v.expires_at.is_none() && v.expiry_height.is_some());
        let tip = if needs_tip {
            match self.client.bitcoin_tip().await {
                Ok(tip) => Some(tip),
                Err(err) => {
                    tracing::warn!(error = %err, "settlement: chain tip unavailable; heights unresolved");
                    None
                }
            }
        } else {
            None
        };
        // Coins already waiting for a round are never asked for twice:
        // barkd 0.8.0 can still list them as spendable until the round
        // starts (up to an hour on mainnet), and Second's newer server
        // refuses a second request for them.
        let participations = match self.client.round_participations().await {
            Ok(p) => Some(p),
            Err(err) => {
                tracing::debug!(error = %err, "settlement: round list unavailable");
                None
            }
        };
        let (mut excluded, recently_requested) = self
            .settle_requested_renewals(&vtxos, participations.as_deref(), now)
            .await?;
        // Coins already in a round (or a renewal still waiting): the sweep below
        // must not try to send them, because the wallet would refuse.
        let mut in_round = excluded.clone();
        // Last resort: a coin close to expiry is asked for again (at most
        // hourly) even when a round is supposed to hold it. Coins in an
        // emergency withdrawal are never touched.
        let critical = lead / 4;
        excluded.retain(|id| {
            let near_expiry = vtxos
                .spendable
                .iter()
                .find(|v| &v.id == id)
                .and_then(|v| vtxo_expiry_unix(v, tip.as_ref()))
                .is_some_and(|t| t - now <= critical);
            !(near_expiry && !recently_requested.contains(id))
        });
        excluded.extend(exiting.iter().cloned());

        let mut unknown_expiry = false;
        let mut due: Vec<_> = Vec::new();
        for v in vtxos.spendable.iter().filter(|v| !excluded.contains(&v.id)) {
            match vtxo_expiry_unix(v, tip.as_ref()) {
                Some(t) if t - now <= lead => due.push(v),
                Some(_) => {}
                None => {
                    unknown_expiry = true;
                    due.push(v);
                }
            }
        }
        if unknown_expiry {
            // Throttle: only retry unknown-expiry refreshes hourly.
            let mut last = self
                .last_unknown_refresh
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let throttled = matches!(*last, Some(t) if now - t < UNKNOWN_EXPIRY_RETRY_SECS);
            if throttled {
                // Keep only VTXOs whose expiry IS known and due.
                due.retain(|v| vtxo_expiry_unix(v, tip.as_ref()).is_some());
            } else {
                *last = Some(now);
            }
        }
        // What made these coins due (kept for the note on the upkeep line).
        let timed_n = due.len();
        let timed_soonest_secs = due
            .iter()
            .filter_map(|v| vtxo_expiry_unix(v, tip.as_ref()))
            .min()
            .map(|t| t - now);
        // The wallet's own flag wins: coins it says "have to be refreshed
        // before they can be sent again" (needs_refresh_sat) are refreshed
        // now, soonest-to-expire first, even if our timing has not reached
        // them yet. Otherwise they could not be swept.
        let flagged = balances.as_ref().map(|b| b.needs_refresh_sats).unwrap_or(0);
        let mut covered: i64 = due.iter().map(|v| v.amount_sats).sum();
        if flagged > covered {
            let mut rest: Vec<(&crate::wallet::barkd::Vtxo, i64)> = vtxos
                .spendable
                .iter()
                .filter(|v| !due.iter().any(|d| d.id == v.id))
                .filter(|v| !excluded.contains(&v.id))
                .filter_map(|v| vtxo_expiry_unix(v, tip.as_ref()).map(|t| (v, t)))
                .filter(|(_, t)| topup_horizon_secs.is_none_or(|h| t - now <= h))
                .collect();
            rest.sort_by_key(|(_, t)| *t);
            for (v, _) in rest {
                if covered >= flagged {
                    break;
                }
                covered += v.amount_sats;
                due.push(v);
            }
        }
        let flagged_n = due.len().saturating_sub(timed_n);
        // Less than the wallet can renew: add the server's other coins (they
        // are merged into one fresh coin) if that reaches the minimum;
        // otherwise skip quietly. Nothing is recorded as failed and no alert
        // is raised for an amount that cannot be renewed at all; Home says
        // so in one plain line.
        let mut too_small: Option<(i64, Option<i64>)> = None;
        let due_total: i64 = due.iter().map(|v| v.amount_sats).sum();
        if due_total > 0 && due_total < MIN_RENEW_SATS {
            let mut extra: Vec<&crate::wallet::barkd::Vtxo> = vtxos
                .spendable
                .iter()
                .filter(|v| !v.id.is_empty())
                .filter(|v| !due.iter().any(|d| d.id == v.id))
                .filter(|v| !excluded.contains(&v.id))
                .collect();
            // Coins inside the server's free renewal window first (they cost
            // nothing), then the smallest. A coin that would pay a renewal
            // fee is only added while that fee stays below what is rescued.
            let free = |v: &crate::wallet::barkd::Vtxo| {
                topup_horizon_secs.is_some_and(|h| {
                    vtxo_expiry_unix(v, tip.as_ref()).is_some_and(|t| t - now <= h)
                })
            };
            extra.sort_by_key(|v| (!free(v), v.amount_sats));
            let mut total = due_total;
            for v in extra {
                if total >= MIN_RENEW_SATS {
                    break;
                }
                if !free(v) && v.amount_sats > MERGE_MAX_PAID_MULTIPLE * due_total {
                    continue;
                }
                total += v.amount_sats;
                due.push(v);
            }
            if total < MIN_RENEW_SATS {
                let lapse = due
                    .iter()
                    .filter_map(|v| vtxo_expiry_unix(v, tip.as_ref()))
                    .min();
                too_small = Some((total, lapse));
                due.clear();
            }
        }
        let merged_n = due.len().saturating_sub(timed_n + flagged_n);
        let renew_why = renew_reason(timed_n, timed_soonest_secs, flagged_n, merged_n);
        // Best effort: a note for Home must never stop a renewal.
        if let Err(err) = self
            .db
            .call(move |conn| {
                match too_small {
                    Some((sats, lapse)) => {
                        crate::settings::set(conn, TOO_SMALL_SATS_KEY, &sats.to_string())?;
                        match lapse {
                            Some(at) => {
                                crate::settings::set(conn, TOO_SMALL_LAPSE_AT_KEY, &at.to_string())?
                            }
                            None => delete_setting(conn, TOO_SMALL_LAPSE_AT_KEY)?,
                        }
                    }
                    None => {
                        delete_setting(conn, TOO_SMALL_SATS_KEY)?;
                        delete_setting(conn, TOO_SMALL_LAPSE_AT_KEY)?;
                    }
                }
                Ok(())
            })
            .await
        {
            tracing::warn!(error = %err, "settlement: could not save the too-small note");
        }

        // At most MAX_REFRESH_COINS per request, soonest-expiring first; the
        // rest are still due and go in on the next cycle.
        if due.len() > MAX_REFRESH_COINS {
            due.sort_by_key(|v| vtxo_expiry_unix(v, tip.as_ref()).unwrap_or(i64::MAX));
            due.truncate(MAX_REFRESH_COINS);
        }
        let due_ids: Vec<String> = due
            .iter()
            .map(|v| v.id.clone())
            .filter(|id| !id.is_empty())
            .collect();
        let mut renewal_accepted = false;
        if !due_ids.is_empty() {
            match self.client.refresh_vtxos(&due_ids).await {
                Ok(_) => {
                    in_round.extend(due_ids.iter().cloned());
                    // Accepted means registered for the next round, not done
                    // yet: "requested" until the old coins are replaced
                    // (checked on the following cycles).
                    let amount: i64 = due.iter().map(|v| v.amount_sats).sum();
                    let count = due_ids.len();
                    let inputs = due_ids.clone();
                    self.db
                        .call(move |conn| {
                            let row = record_id(
                                conn,
                                "renew",
                                amount,
                                "", // renewal does not send anywhere; no destination to record
                                "requested",
                                Some(&format!(
                                    "asked to renew {count} coins in the Ark server's next round. Why: {renew_why}"
                                )),
                            )?;
                            let mut list = load_requested(conn)?;
                            list.push(RequestedRenewal {
                                row,
                                inputs,
                                at: now_unix(),
                                by_wallet: false,
                            });
                            save_requested(conn, &list)
                        })
                        .await?;
                    report.refreshed_vtxos = count;
                    renewal_accepted = true;
                }
                Err(err) if is_already_in_round(&err.to_string()) => {
                    // Already being renewed: not a failure, no alert. One
                    // row while it lasts, not one per cycle.
                    let reason = err.to_string();
                    tracing::info!(error = %reason, "vtxo refresh: coins already in a round");
                    let amount: i64 = due.iter().map(|v| v.amount_sats).sum();
                    self.db
                        .call(move |conn| {
                            let newest: Option<String> = conn
                                .query_row(
                                    "SELECT status FROM settlements WHERE kind = 'renew'
                                     ORDER BY created_at DESC, rowid DESC LIMIT 1",
                                    [],
                                    |r| r.get(0),
                                )
                                .ok();
                            if newest.as_deref() != Some("waiting") {
                                record(
                                    conn,
                                    "renew",
                                    amount,
                                    "",
                                    "waiting",
                                    Some("already being renewed in an Ark round"),
                                )?;
                            }
                            Ok(())
                        })
                        .await?;
                }
                Err(err) => {
                    // Recorded (not only logged): Home warns after a few
                    // failures in a row, and that count is read from here.
                    let reason = err.to_string();
                    tracing::warn!(error = %reason, "vtxo refresh failed");
                    let amount: i64 = due.iter().map(|v| v.amount_sats).sum();
                    self.db
                        .call(move |conn| {
                            record(conn, "renew", amount, "", "failed", Some(&reason))
                        })
                        .await?;
                }
            }
        }
        if let Some(e) = exit {
            // An emergency withdrawal is running: coins outside it were
            // renewed above; nothing is sent anywhere until it is over.
            if manual {
                report.sweep_refused = Some(e.reason);
            }
            return Ok(report);
        }
        if renewal_accepted {
            // The wallet accepted a renewal: the balance read above may still
            // count the coins it locked. The timed round sweeps on the next
            // cycle instead of sending from a stale balance (which would
            // fail and alarm). The owner's button reads everything again and
            // goes ahead with what is spendable now. A renewal that FAILED
            // never holds a sweep back: that is exactly when the owner needs
            // "move my money now" to work.
            if !manual {
                return Ok(report);
            }
            vtxos = self.client.vtxos().await.map_err(AppError::from)?;
            balances = self.client.balances().await.map_err(AppError::from);
        }
        let balances = balances?;

        // 2. Sweep: move the free balance to the
        //    merchant's own wallet. Requires a configured destination; an
        //    unset/blank one means sweeping stays off (renewal above is
        //    unaffected).
        let cfg_destination = self.config.settlement_destination.clone();
        let mode = self.config.mode.clone();
        let Some(destination) = self
            .db
            .call(move |conn| crate::payout::effective(conn, cfg_destination.as_deref(), &mode))
            .await?
            .filter(|d| !d.trim().is_empty())
        else {
            return Ok(report);
        };

        // Coins locked in a renewal round are not sendable yet. The wallet may
        // still count them as spendable for a while (up to about an hour), and
        // a send that picks one fails. An automatic sweep waits until the round
        // is done (at most a couple of hours); the owner's button sends what is
        // free now.
        let locked_sats: i64 = vtxos
            .spendable
            .iter()
            .filter(|v| in_round.contains(&v.id))
            .map(|v| v.amount_sats)
            .sum();
        report.held_back = held_back_parts(locked_sats, &balances);
        if crate::payout_rule::locked_coins_hold_automatic_sweep(locked_sats, manual) {
            self.forget_refusal();
            return Ok(report);
        }
        let free_coins: Vec<crate::wallet::barkd::Vtxo> = vtxos
            .spendable
            .iter()
            .filter(|v| !in_round.contains(&v.id))
            .cloned()
            .collect();
        // A transfer whose outcome is unknown (interrupted or timed out). This is
        // checked BEFORE anything about the amount, so it is settled or alerted
        // even when the till is now empty (the send may have taken everything).
        // Try to
        // settle it from the wallet's history; if that is not clear, send nothing,
        // automatic or button, until the owner says how it ended.
        if let Some(unsettled) = self.db.call(|c| unsettled_send(c)).await? {
            let free_ids: Vec<String> = free_coins.iter().map(|v| v.id.clone()).collect();
            if !self.settle_from_history(&unsettled, &free_ids).await? {
                self.db
                    .call(|c| {
                        // Make sure a restart-left "sending" line is shown as unknown.
                        c.execute(
                            "UPDATE settlements SET status = 'unknown' WHERE status = 'sending'",
                            [],
                        )?;
                        Ok(())
                    })
                    .await?;
                self.alert_transfer_unknown().await?;
                report.sweep_refused = Some(TRANSFER_UNKNOWN_NOTE.to_string());
                return Ok(report);
            }
            // The unclear transfer is now settled. The coin list and balance above were read
            // BEFORE the wallet history, so they may still count coins that very transfer
            // spent. Sending from them could try to send money that is already gone, or
            // send the wrong amount. Stop here: the next check reads everything fresh.
            if manual {
                report.sweep_refused = Some(
                    "An earlier unclear transfer was just settled from the wallet history. Nothing else was sent in this step, so the numbers on screen are fresh: press the button again to send what is free.".to_string(),
                );
            }
            return Ok(report);
        }
        let offchain = crate::payout_rule::free_sats(balances.offchain_sats, locked_sats);
        // Nothing stays behind: everything that is free is sent.
        let excess = offchain;
        // Nothing to send (or not yet worth sending) ends any refusal being
        // remembered, so the same refusal later is recorded again instead of
        // being taken for the old one.
        if excess <= 0 {
            self.forget_refusal();
            if manual && locked_sats > 0 {
                report.sweep_refused = Some(
                    "The Ark server is renewing your coins right now, so they cannot be sent for a little while (usually under an hour). Nothing is lost: try again later, or the automatic transfer sends them once the renewal is done.".to_string(),
                );
            }
            return Ok(report);
        }
        // The Ark server refused this wallet's software as too old a little while
        // ago: do not keep asking every few minutes (the button still tries).
        if !manual
            && self
                .db
                .call(|c| Ok(update_needed_paused(c, now_unix())))
                .await?
        {
            tracing::info!("automatic transfer paused: the wallet software needs an update");
            return Ok(report);
        }
        // An automatic sweep waits until the excess is worth sending, so the
        // payout wallet receives a few bigger coins instead of many tiny ones.
        // "Move my money now" always sends whatever is there.
        // The owner's number from Settings for this kind of address (never
        // under its floor), else the floor. When it is reached, the whole free
        // balance goes in one send.
        let rail = crate::payout::Rail::of(&destination);
        let min_excess = self
            .db
            .call(move |c| crate::payout::sweep_min(c, rail))
            .await?;
        if crate::payout_rule::automatic_sweep_waits(manual, excess, min_excess) {
            self.forget_refusal();
            return Ok(report);
        }

        // Last line of defence: re-check the address at the moment of use (the
        // same checks as when it was saved: checksum, form, network). Anything
        // that fails is refused and shown on the dashboard, never sent.
        let mut refused = crate::payout::check(&destination, &self.config.mode)
            .err()
            .map(|why| format!("payout address refused: {why}"));
        // An Ark address for a different Ark server is never sent to: only a
        // definite mismatch refuses; if the server key or the address cannot
        // be read, barkd's own checks decide.
        if refused.is_none() && crate::config::is_ark_destination(&destination) {
            if let Ok(Some(key)) = self.client.ark_server_pubkey().await {
                if crate::payout::ark_address_on_server(&destination, &key) == Some(false) {
                    refused = Some(
                        format!(
                            "payout address refused: it is an Ark address on a different Ark server than this wallet uses, so nothing was sent. {} Then save the new address under Settings.",
                            crate::payout::ark_server_advice(&self.config.mode)
                        ),
                    );
                }
            }
        }
        if let Some(reason) = refused {
            tracing::error!(%reason, "sweep refused");
            report.sweep_refused = Some(reason.clone());
            let already = {
                let mut last = self.last_refusal.lock().unwrap_or_else(|e| e.into_inner());
                let same = last.as_deref() == Some(reason.as_str());
                if !same {
                    *last = Some(reason.clone());
                }
                same
            };
            if !already {
                let dest = destination.clone();
                self.db
                    .call(move |conn| {
                        record(
                            conn,
                            "sweep_refused",
                            excess,
                            &dest,
                            "failed",
                            Some(&reason),
                        )
                    })
                    .await?;
            }
            return Ok(report);
        }

        // Route Ark addresses to the Ark-send path; anything else is treated
        // as an on-chain destination.
        let ark = crate::config::is_ark_destination(&destination);
        let kind = if ark { "sweep_ark" } else { "sweep_onchain" };

        // 3. On-chain fee limit. An automatic on-chain withdrawal waits for
        //    cheap fees; Ark sweeps (almost free) and manual sweeps do not.
        //    If the fee rate cannot be read we postpone: never overpay blind.
        if !ark && !manual {
            let max = self.config.onchain_sweep_max_fee_sat_vb;
            let waiting = match self.client.onchain_fee_rates().await {
                Ok(r) if r.regular_sat_per_vb <= max => None,
                Ok(_) => Some(format!(
                    "waiting for on-chain fees to drop to {max} sat/vB or less"
                )),
                Err(err) => {
                    tracing::warn!(error = %err, "could not read on-chain fee rates");
                    Some("could not read on-chain fee rates; withdrawal postponed".to_string())
                }
            };
            if let Some(reason) = waiting {
                tracing::info!(%reason, "on-chain sweep postponed");
                report.sweep_refused = Some(reason.clone());
                let already = {
                    let mut last = self.last_refusal.lock().unwrap_or_else(|e| e.into_inner());
                    let same = last.as_deref() == Some(reason.as_str());
                    if !same {
                        *last = Some(reason.clone());
                    }
                    same
                };
                if !already {
                    let dest = destination.clone();
                    self.db
                        .call(move |conn| {
                            record(conn, kind, excess, &dest, "waiting", Some(&reason))
                        })
                        .await?;
                }
                return Ok(report);
            }
        }
        // (A refusal remembered from an earlier check is forgotten only once a
        // send really goes ahead, below, so a held-back send is written once.)
        let (amount, send_id, result) = if ark {
            if crate::payout_rule::ark_send_too_small(excess) {
                let reason = format!(
                    "Only {excess} sats are free, which is too small to send (the smallest payment is {ARK_MIN_SEND_SATS} sats). Nothing was sent: it stays in your till and goes out with the next payments."
                );
                return self
                    .hold_send(report, kind, excess, &destination, reason)
                    .await;
            }
            self.forget_refusal();
            let send_id = self.begin_send(kind, excess, &destination, &[]).await?;
            (
                excess,
                send_id,
                self.client.ark_send(&destination, excess).await,
            )
        } else {
            // R8: offboard only enough whole VTXOs to cover the excess
            // (largest first) via /wallet/offboard/vtxos, leaving the rest
            // as the till. Overshoot is at most one VTXO.
            let (ids, total) = select_vtxos_covering(&free_coins, excess);
            if ids.is_empty() {
                return Ok(report);
            }
            // Net-amount check: never send an amount the network fee would eat
            // (or leave as a dust coin). Held back, nothing leaves the till.
            let fee_rate = match self.client.onchain_fee_rates().await {
                Ok(r) => r.regular_sat_per_vb,
                Err(_) => UNREADABLE_FEE_GUESS_SAT_VB,
            };
            if let Some(reason) = onchain_arrival_problem(total, fee_rate) {
                return self
                    .hold_send(report, kind, total, &destination, reason)
                    .await;
            }
            self.forget_refusal();
            let send_id = self.begin_send(kind, total, &destination, &ids).await?;
            (
                total,
                send_id,
                self.client.offboard_vtxos(&destination, &ids).await,
            )
        };

        match result {
            Ok(receipt) => {
                let detail = serde_json::to_string(&receipt).unwrap_or_else(|_| "{}".to_string());
                self.db
                    .call(move |conn| {
                        conn.execute(
                            "UPDATE settlements SET status = 'broadcast', detail = ?1 WHERE id = ?2",
                            params![detail, send_id],
                        )?;
                        // A send went through: the software is not too old.
                        crate::settings::set(conn, WALLET_UPDATE_NEEDED_KEY, "0")
                    })
                    .await?;
                report.swept_sats = Some(amount);
                tracing::info!(kind, amount_sats = amount, "settlement sweep sent");
            }
            Err(err) => {
                let mut reason = err.to_string();
                tracing::warn!(error = %reason, "settlement sweep failed");
                let too_old = is_update_needed_error(&reason);
                if crate::payout_rule::after_failed_send(too_old, send_outcome_unknown(&err))
                    == crate::payout_rule::Journal::Unknown
                {
                    // The request may have gone through. Do not call it failed
                    // and do not try again: write it down as unknown and stop
                    // sending until it is settled (from the wallet's history,
                    // or by the owner).
                    let note = reason.clone();
                    self.db
                        .call(move |conn| mark_unknown(conn, &send_id, &note))
                        .await?;
                    report.sweep_refused = Some(TRANSFER_UNKNOWN_NOTE.to_string());
                    self.alert_transfer_unknown().await?;
                    return Ok(report);
                }
                // A clear "no": nothing left the till, so the journal line goes.
                self.db
                    .call(move |conn| {
                        conn.execute("DELETE FROM settlements WHERE id = ?1", params![send_id])?;
                        Ok(())
                    })
                    .await?;
                if too_old {
                    reason = format!(
                        "Your wallet software is too old for the Ark server and needs an update. Your money is safe. ({reason})"
                    );
                }
                let dest = destination.clone();
                self.db
                    .call(move |conn| {
                        record_failure(conn, kind, amount, &dest, &reason)?;
                        if too_old {
                            mark_update_needed(conn, now_unix())?;
                        }
                        Ok(())
                    })
                    .await?;
            }
        }

        Ok(report)
    }
}

/// Mark a journal line "unknown" and keep why. The line's detail is JSON that
/// names the coins the send used (`{"vtxos": [...]}`), and the check that settles
/// an unclear on-chain send reads those coins back. So the reason goes in as one
/// more JSON field; putting it in front as plain text would make the detail
/// unreadable and the coins would be lost to that check.
fn mark_unknown(conn: &Connection, send_id: &str, note: &str) -> Result<(), AppError> {
    conn.execute(
        "UPDATE settlements SET status = 'unknown', detail = CASE
             WHEN json_valid(detail) THEN json_set(detail, '$.note', ?1)
             ELSE json_object('note', ?1, 'earlier', detail) END
         WHERE id = ?2",
        params![note, send_id],
    )?;
    Ok(())
}

impl SettlementEngine {
    /// Write the "sending" line BEFORE the irreversible call, so a crash or a
    /// timeout leaves a trace instead of nothing.
    async fn begin_send(
        &self,
        kind: &'static str,
        amount: i64,
        destination: &str,
        vtxo_ids: &[String],
    ) -> Result<String, AppError> {
        let detail = serde_json::json!({ "vtxos": vtxo_ids }).to_string();
        let dest = destination.to_string();
        self.db
            .call(move |conn| record_id(conn, kind, amount, &dest, "sending", Some(&detail)))
            .await
    }

    /// One phone alert per unknown transfer, not one per check.
    async fn alert_transfer_unknown(&self) -> Result<(), AppError> {
        self.db
            .call(|conn| {
                let Some(u) = unsettled_send(conn)? else {
                    return Ok(());
                };
                if crate::settings::get(conn, TRANSFER_UNKNOWN_ALERTED_KEY)?.as_deref()
                    != Some(u.id.as_str())
                {
                    crate::alerts::queue_notice(conn, "transfer_unknown")?;
                    crate::settings::set(conn, TRANSFER_UNKNOWN_ALERTED_KEY, &u.id)?;
                }
                Ok(())
            })
            .await
    }

    /// Try to settle an unknown transfer without bothering the owner: if the
    /// wallet's history shows exactly one matching outbound movement (same
    /// destination, about the amount, recent enough) it went out; if it was an
    /// on-chain send and every coin it named is still free in the wallet well
    /// after the attempt, it did not. Anything less clear stays unknown.
    async fn settle_from_history(
        &self,
        u: &UnsettledSend,
        free_coin_ids: &[String],
    ) -> Result<bool, AppError> {
        let Ok(page) = self.client.history().await else {
            return Ok(false);
        };
        let (id, dest, since) = (
            u.id.clone(),
            u.destination.clone(),
            u.created_at - HISTORY_MATCH_SLACK_SECS - 86_400,
        );
        let already_sent: Vec<SentTransfer> = self
            .db
            .call(move |conn| {
                let mut st = conn.prepare(
                    "SELECT amount_sats, created_at FROM settlements
                     WHERE destination = ?1 AND id <> ?2 AND status = 'broadcast'
                       AND kind IN ('sweep_ark', 'sweep_onchain') AND created_at >= ?3",
                )?;
                let rows = st
                    .query_map(params![dest, id, since], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(rows)
            })
            .await?;
        let matches = count_unclaimed_history_matches(u, &page.entries, now_unix(), &already_sent);
        let id = u.id.clone();
        if matches == 1 {
            self.db
                .call(move |conn| {
                    conn.execute(
                        "UPDATE settlements SET status = 'broadcast', detail = 'Confirmed from the wallet history after an interruption.' WHERE id = ?1",
                        params![id],
                    )?;
                    Ok(())
                })
                .await?;
            return Ok(true);
        }
        // "Not sent" is concluded only on positive evidence from the wallet,
        // never from time alone: every coin is still free, the wallet lists
        // none of them in a round, and its history shows no movement at all
        // that could be this send.
        if matches == 0
            && u.kind == "sweep_onchain"
            && !u.vtxos.is_empty()
            && now_unix() - u.created_at >= OFFBOARD_NOT_SENT_AFTER_SECS
            && u.vtxos.iter().all(|v| free_coin_ids.contains(v))
            && !any_history_trace(u, &page.entries)
            && rounds_clear_of(
                &u.vtxos,
                self.client.round_participations().await.ok().as_deref(),
            )
        {
            self.db
                .call(move |conn| {
                    conn.execute(
                        "UPDATE settlements SET status = 'failed', detail = 'The coins are still in the wallet, so nothing was sent.' WHERE id = ?1",
                        params![id],
                    )?;
                    Ok(())
                })
                .await?;
            return Ok(true);
        }
        Ok(false)
    }

    /// A send that is held back on purpose (too small to be worth it): shown as
    /// the sweep's plain-words note, and written once as a "waiting" line, not
    /// once per check. Nothing leaves the till.
    async fn hold_send(
        &self,
        mut report: TickReport,
        kind: &'static str,
        amount: i64,
        destination: &str,
        reason: String,
    ) -> Result<TickReport, AppError> {
        tracing::info!(%reason, kind, "sweep held back");
        report.sweep_refused = Some(reason.clone());
        let already = {
            let mut last = self.last_refusal.lock().unwrap_or_else(|e| e.into_inner());
            let same = last.as_deref() == Some(reason.as_str());
            if !same {
                *last = Some(reason.clone());
            }
            same
        };
        if !already {
            let dest = destination.to_string();
            self.db
                .call(move |conn| record(conn, kind, amount, &dest, "waiting", Some(&reason)))
                .await?;
        }
        Ok(report)
    }
}

fn record(
    conn: &Connection,
    kind: &str,
    amount_sats: i64,
    destination: &str,
    status: &str,
    detail: Option<&str>,
) -> Result<(), AppError> {
    record_id(conn, kind, amount_sats, destination, status, detail).map(|_| ())
}

/// Record a failed sweep send.
///
/// The same failure repeating every cycle (same kind, same destination, same
/// reason, and nothing recorded for that kind since) does not add a line each
/// time. It refreshes the existing line instead: new time and current amount.
/// So the activity list does not fill up, while Home and the phone alerts, which
/// read the newest line, keep seeing the failure for as long as it lasts. A
/// different reason, or any other outcome in between (a sent sweep, a wait for
/// fees), starts a new line as before.
fn record_failure(
    conn: &Connection,
    kind: &str,
    amount_sats: i64,
    destination: &str,
    reason: &str,
) -> Result<(), AppError> {
    let latest: Option<(String, String, Option<String>, String)> = conn
        .query_row(
            "SELECT id, status, detail, destination FROM settlements
             WHERE kind = ?1 ORDER BY created_at DESC, rowid DESC LIMIT 1",
            params![kind],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    if let Some((id, status, detail, dest)) = latest {
        if status == "failed" && detail.as_deref() == Some(reason) && dest == destination {
            conn.execute(
                "UPDATE settlements SET created_at = ?1, amount_sats = ?2 WHERE id = ?3",
                params![now_unix(), amount_sats, id],
            )?;
            return Ok(());
        }
    }
    record(conn, kind, amount_sats, destination, "failed", Some(reason))
}

/// [`record`], returning the new row's id.
fn record_id(
    conn: &Connection,
    kind: &str,
    amount_sats: i64,
    destination: &str,
    status: &str,
    detail: Option<&str>,
) -> Result<String, AppError> {
    let id = new_id("stl");
    let now = now_unix();
    // The dollar price at this moment, for the owner's bookkeeping. Blank when
    // no recent price is saved: never guessed.
    let (fiat_currency, fiat_amount, rate, rate_source) =
        match crate::rates::saved_quote(conn, "USD", now) {
            Some(q) => (
                Some(q.currency),
                Some(format!(
                    "{:.2}",
                    amount_sats as f64 / 100_000_000.0 * q.fiat_per_btc
                )),
                Some(format!("{:.2}", q.fiat_per_btc)),
                Some(q.source),
            ),
            None => (None, None, None, None),
        };
    conn.execute(
        "INSERT INTO settlements (id, kind, amount_sats, destination, status, detail, created_at,
                                  fiat_currency, fiat_amount, rate, rate_source)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            id,
            kind,
            amount_sats,
            destination,
            status,
            detail,
            now,
            fiat_currency,
            fiat_amount,
            rate,
            rate_source
        ],
    )?;
    Ok(id)
}

fn delete_setting(conn: &Connection, key: &str) -> Result<(), AppError> {
    conn.execute("DELETE FROM settings WHERE key = ?1", params![key])?;
    Ok(())
}

fn load_requested(conn: &Connection) -> Result<Vec<RequestedRenewal>, AppError> {
    let Some(text) = crate::settings::get(conn, REQUESTED_RENEWALS_KEY)? else {
        return Ok(Vec::new());
    };
    // Unreadable: start over with an empty list (the wallet's own round list
    // and locked balance still keep coins in a round from being swept), but
    // say so in the log instead of silently.
    Ok(serde_json::from_str(&text).unwrap_or_else(|err| {
        tracing::error!(error = %err, "saved renewal requests could not be read; starting a fresh list");
        Vec::new()
    }))
}

fn save_requested(conn: &Connection, list: &[RequestedRenewal]) -> Result<(), AppError> {
    if list.is_empty() {
        return delete_setting(conn, REQUESTED_RENEWALS_KEY);
    }
    let text = serde_json::to_string(list)
        .map_err(|e| AppError::Internal(format!("could not save requested renewals: {e}")))?;
    crate::settings::set(conn, REQUESTED_RENEWALS_KEY, &text)
}

#[cfg(test)]
mod tests;
