//! Optional phone alerts through ntfy (https://ntfy.sh).
//!
//! The merchant installs the free ntfy app, subscribes to one long random
//! topic name, and EBP posts short, generic messages to it when something
//! needs a human. Messages NEVER contain amounts, addresses, keys or order
//! details; the topic name is the only "secret" and is shown only to the
//! signed-in admin.
//!
//! State lives in the `settings` table:
//! * `alerts_state`  — absent (undecided), `on` or `off`
//! * `alerts_topic`  — the random topic name
//! * `alerts_server` — optional own ntfy server (https), default ntfy.sh
//! * `alert.active.<key>` — unix time the problem was last announced
//!   (`0` = not active), used to alert once and repeat at most daily.
//! * `alerts_activity` — (added with the PHP2Shell hardening, so a redirected or
//!   skimmed shop shows up quickly) how to hear about payments: `daily` (the default; one
//!   short message a day, only on days with payments), `each` (one message per
//!   payment) or `off`. Messages carry counts only, never amounts or addresses.
//! * `alerts_activity_cursor` / `alerts_activity_digest_at` — where the last
//!   per-payment / daily message left off.
//! * `alerts_weekly` — `on` (the default) or `off`: a short summary every Monday afternoon (UTC)
//!   with counts only (payments, transfers to the owner's wallet, things that need a look).
//! * `alerts_weekly_sent_at` — when the last weekly summary went out.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use rusqlite::Connection;

use crate::db::Db;
use crate::error::AppError;
use crate::settings;
use crate::util::{now_unix, random_hex};
use crate::wallet::WalletAdapter;

pub const DEFAULT_SERVER: &str = "https://ntfy.sh";
/// Wallet must be unreachable this long before we bother anyone.
pub const WALLET_DOWN_GRACE_SECS: i64 = 5 * 60;
/// Where the settlement engine saves how long before expiry it renews a
/// coin (seconds). The coin-expiry alert is measured against it.
pub const RENEWAL_TRIGGER_KEY: &str = "renewal_trigger_secs";
/// The smallest warning window: a coin with less than this left is always
/// worth a warning (renewal rounds take minutes, not hours).
pub const COIN_EXPIRY_FLOOR_SECS: i64 = 3600;
/// Before the settlement engine has run once: warn under two hours.
const COIN_EXPIRY_DEFAULT_SECS: i64 = 2 * 3600;

/// How close to expiry a coin must be before the alert says renewal is
/// stuck: half the renewal window. A coin is renewed when it reaches the
/// renewal point, so one still around halfway past it means renewals have
/// been failing for a while. (A fixed "3 days" fired constantly: signet
/// coins only live a day, and mainnet coins are renewed in their last two
/// days on purpose, because that is when it is free.)
pub fn coin_expiry_warn_secs(renewal_trigger_secs: Option<i64>) -> i64 {
    match renewal_trigger_secs {
        Some(t) if t > 0 => (t / 2).max(COIN_EXPIRY_FLOOR_SECS),
        _ => COIN_EXPIRY_DEFAULT_SECS,
    }
}

/// One-off notices queued by other parts of the server and sent on the next
/// check (comma-separated names, see [`notice_text`]).
const NOTICES_KEY: &str = "alert_notices";

/// Wakes the alert loop the moment a notice is queued, so "An invoice was paid" reaches the phone in
/// seconds instead of waiting for the next once-a-minute check. The minute timer stays as the safety
/// net: a wake that is missed, or a send that fails, is picked up by the next check.
static WAKE: LazyLock<tokio::sync::Notify> = LazyLock::new(tokio::sync::Notify::new);
/// A moment for the work that queued the notice to finish before it is sent.
const NOTICE_WAKE_DELAY_SECS: u64 = 1;

/// Queue a one-off phone notice (sent within seconds if alerts are on).
pub fn queue_notice(conn: &Connection, name: &str) -> Result<(), AppError> {
    store_notice(conn, name)?;
    WAKE.notify_one();
    Ok(())
}

/// Write a notice into the queue without waking the sender. Used to put back a notice whose send
/// failed: waking for that would retry every second while ntfy is down, and the next check retries.
fn store_notice(conn: &Connection, name: &str) -> Result<(), AppError> {
    let mut list: Vec<String> = settings::get(conn, NOTICES_KEY)?
        .unwrap_or_default()
        .split(',')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    if !list.iter().any(|n| n == name) {
        list.push(name.to_string());
    }
    settings::set(conn, NOTICES_KEY, &list.join(","))
}

fn take_notices(conn: &Connection) -> Result<Vec<String>, AppError> {
    let list: Vec<String> = settings::get(conn, NOTICES_KEY)?
        .unwrap_or_default()
        .split(',')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    if !list.is_empty() {
        settings::set(conn, NOTICES_KEY, "")?;
    }
    Ok(list)
}

/// Title and body of a queued notice. No amounts and no addresses, like
/// every other alert.
pub fn notice_text(name: &str) -> Option<(&'static str, &'static str)> {
    match name {
        "payout_requested" => Some((
            "Your payout address is being changed",
            "Someone asked to change where your money is sent. It takes effect after the safety delay. If this was not you, open Settings now, cancel the change, and change your admin password.",
        )),
        "payout_dropped" => Some((
            "A payout address change was not applied",
            "The new payout address no longer passes this server's checks (for example it is for a different network), so your current address stays. Open Settings to choose a new one.",
        )),
        "payout_changed" => Some((
            "Your payout address was changed",
            "The payout address change has taken effect. If you did not ask for it, pause payments in Settings and follow If something looks wrong.",
        )),
        "wallet_update_needed" => Some((
            "Your wallet software needs an update",
            "The Ark server will not take payments from this old wallet software, so transfers to your payout address are paused. Your money is safe and you can still receive payments. Open your dashboard, Home, and install the update.",
        )),
        "transfer_unknown" => Some((
            "A transfer may or may not have gone out",
            "A transfer to your payout address was interrupted before the server heard back. Your money is safe. No more transfers are made until this is cleared. Check your payout wallet, then open your dashboard, Home, and tell the server whether it arrived.",
        )),
        "payment_not_saved" => Some((
            "A payment could not be saved yet",
            "The wallet shows a payment, but your payment server could not write it down for the last few minutes. The money is safe in your wallet and the server keeps trying. Open your dashboard, Home. If this stays, restart the server or ask for help.",
        )),
        "invoice_paid" => Some((
            "An invoice was paid",
            "One of the invoices you made on the Invoices tab has been paid. Open your dashboard, Invoices, to see which one.",
        )),
        "own_address_problem" => Some((
            "Your own address is not working",
            "Your server could not reach itself at your own address with a valid padlock certificate. Your backup address still works. Open your dashboard, Settings, Your address: you can go back to the backup with one tap, then check your domain's DNS record.",
        )),
        "own_address_backup_soon" => Some((
            "Your backup address will be given up in 3 days",
            "Your own address has worked for weeks, so the free sslip.io backup address will be given up in 3 days. Nothing else changes. To keep it a little longer, open your dashboard, Settings, Your address.",
        )),
        "own_address_backup_retired" => Some((
            "Your backup address was given up",
            "Your own address has worked for 30 days, so the free sslip.io backup address was given up. Your shop and admin page use your own address.",
        )),
        "milestone" => Some((
            "Your shop reached a new milestone",
            "Open your dashboard, Home, to see it. (No amounts are sent in alerts.)",
        )),
        "invoice_paid_late" => Some((
            "An invoice was paid late",
            "Money arrived for one of the invoices you made on the Invoices tab after it stopped taking payments. It is in your wallet. Open your dashboard, Invoices or Alerts, to see which one.",
        )),
        "exit_started" => Some((
            "An emergency withdrawal was started",
            "Someone started taking the money on your payment server out without the Ark server. If this was not you, open Settings, Emergency, now, press Stop, and change your admin password.",
        )),
        "exit_claimed" => Some((
            "The emergency withdrawal was claimed",
            "The money was sent to the address chosen when the withdrawal was started.",
        )),
        "exit_claimed_new_address" => Some((
            "The emergency withdrawal was claimed to a newly typed address",
            "No address had been saved for this withdrawal, so the one typed at the claim was used. If this was not you, change your admin password and follow If something looks wrong.",
        )),
        "exit_leftover_sent" => Some((
            "Left-over on-chain money was sent from your payment server",
            "The server's own Bitcoin balance was sent out from Settings, Emergency. If this was not you, change your admin password and follow If something looks wrong.",
        )),
        _ => None,
    }
}

/// A notice that only brings good news. It goes out like "All good again": a green check mark at
/// normal priority, never the warning sign and loud buzz kept for things that need a look. Every
/// other notice (and any new one, until it is listed here) stays a warning.
pub fn notice_is_good_news(name: &str) -> bool {
    matches!(name, "invoice_paid" | "milestone")
}

/// A still-active problem is repeated at most this often.
pub const REPEAT_SECS: i64 = 24 * 3600;
const CHECK_INTERVAL_SECS: u64 = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Undecided,
    On,
    Off,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Undecided => "undecided",
            State::On => "on",
            State::Off => "off",
        }
    }
}

/// What the engine currently sees. Collected elsewhere; evaluated purely.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Observation {
    /// Seconds the wallet has been unreachable (`None` = reachable).
    pub wallet_down_for_secs: Option<i64>,
    /// Coins that are close to expiring and still not refreshed.
    /// `None` when the wallet could not be asked: nothing is said either way.
    pub coins_near_expiry: Option<usize>,
    /// The latest automatic withdrawal attempt failed.
    pub last_sweep_failed: bool,
    /// Payments that arrived but could not be matched to an order.
    pub unresolved_payments: i64,
    /// An emergency withdrawal is ready to claim (needs the owner).
    pub exit_claimable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    New,
    Repeat,
    Recovered,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub key: &'static str,
    pub kind: Kind,
    pub title: String,
    pub body: String,
    pub urgent: bool,
}

struct Rule {
    key: &'static str,
    /// False when this could not be checked just now: no alert and no
    /// "all good again" either.
    known: bool,
    active: bool,
    title: &'static str,
    body: &'static str,
    good: &'static str,
}

fn rules(o: &Observation) -> Vec<Rule> {
    vec![
        Rule {
            known: true,
            key: "wallet_down",
            active: o
                .wallet_down_for_secs
                .is_some_and(|s| s >= WALLET_DOWN_GRACE_SECS),
            title: "Your payment server can't reach its wallet",
            body: "New payments may not be recognised until this is fixed. Open your dashboard and check Is everything OK?",
            good: "The wallet connection is back.",
        },
        Rule {
            known: o.coins_near_expiry.is_some(),
            key: "coins_expiring",
            active: o.coins_near_expiry.is_some_and(|n| n > 0),
            title: "Some coins are close to expiring",
            body: "They should have been renewed automatically but were not. Open your dashboard to check.",
            good: "Coin renewal is working again.",
        },
        Rule {
            known: true,
            key: "sweep_failed",
            active: o.last_sweep_failed,
            title: "An automatic withdrawal failed",
            body: "Your money is safe, but it did not reach your payout address. Open your dashboard for details.",
            good: "Withdrawals to your payout address are working again.",
        },
        Rule {
            known: true,
            key: "exit_claimable",
            active: o.exit_claimable,
            title: "Your emergency withdrawal is ready to claim",
            body: "Open your dashboard, Settings, Emergency, and press Send to my address. Nothing moves until you do.",
            good: "The emergency withdrawal has been claimed.",
        },
        Rule {
            known: true,
            key: "unmatched",
            active: o.unresolved_payments > 0,
            title: "A payment needs your attention",
            body: "A payment arrived that could not be matched to an open order. Open your dashboard, Payments that need you.",
            good: "No payments are waiting for you any more.",
        },
    ]
}

/// Pure alert logic. `announced` maps rule key → time last announced
/// (missing or `<= 0` means not currently announced).
pub fn evaluate(o: &Observation, announced: &HashMap<String, i64>, now: i64) -> Vec<Decision> {
    let mut out = Vec::new();
    for r in rules(o).into_iter().filter(|r| r.known) {
        let last = announced.get(r.key).copied().unwrap_or(0);
        if r.active {
            let kind = if last <= 0 {
                Some(Kind::New)
            } else if now - last >= REPEAT_SECS {
                Some(Kind::Repeat)
            } else {
                None
            };
            if let Some(kind) = kind {
                out.push(Decision {
                    key: r.key,
                    kind,
                    title: r.title.to_string(),
                    body: r.body.to_string(),
                    urgent: true,
                });
            }
        } else if last > 0 {
            out.push(Decision {
                key: r.key,
                kind: Kind::Recovered,
                title: "All good again".to_string(),
                body: r.good.to_string(),
                urgent: false,
            });
        }
    }
    out
}

// ---------------------------------------------------------------- settings

/// How the owner wants to hear about payments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    Off,
    Daily,
    Each,
}

impl Activity {
    pub fn as_str(self) -> &'static str {
        match self {
            Activity::Off => "off",
            Activity::Daily => "daily",
            Activity::Each => "each",
        }
    }
}

/// Default is a daily summary: per-payment messages are too frequent to be
/// the default (the owner can choose them).
pub fn activity(conn: &Connection) -> Result<Activity, AppError> {
    Ok(match settings::get(conn, "alerts_activity")?.as_deref() {
        Some("off") => Activity::Off,
        Some("each") => Activity::Each,
        _ => Activity::Daily,
    })
}

pub fn set_activity(conn: &Connection, mode: &str) -> Result<(), AppError> {
    let mode = match mode {
        "off" | "daily" | "each" => mode,
        _ => return Err(AppError::BadRequest("choose daily, each or off".into())),
    };
    settings::set(conn, "alerts_activity", mode)?;
    // Start counting from now so switching never replays old payments.
    let now = now_unix().to_string();
    settings::set(conn, "alerts_activity_cursor", &now)?;
    settings::set(conn, "alerts_activity_digest_at", &now)
}

/// Orders this server marked paid at or after `since`. Test-mode orders count
/// too: a test-mode server marks every invoice as a test, so leaving them out
/// would silence the alerts exactly when the owner is trying them. "At or
/// after" so a payment landing in the very second a summary was cut is never
/// lost; the worst case is one rare repeat count.
pub fn paid_since(conn: &Connection, since: i64) -> Result<i64, AppError> {
    conn.query_row(
        "SELECT COUNT(*) FROM invoices
         WHERE status IN ('paid','overpaid') AND paid_at IS NOT NULL AND paid_at >= ?1",
        [since],
        |r| r.get(0),
    )
    .map_err(Into::into)
}

/// A message about payments, or nothing. Pure.
///
/// * `each`: one message when something was paid since the last one.
/// * `daily`: at most one a day, and only if something was paid in that day
///   (a quiet day sends nothing).
pub fn activity_message(
    mode: Activity,
    now: i64,
    last_digest_at: i64,
    paid_since_cursor: i64,
    paid_since_digest: i64,
) -> Option<(String, String)> {
    let check = "Open your own wallet and check that the same payments arrived.";
    match mode {
        Activity::Off => None,
        Activity::Each if paid_since_cursor > 0 => Some((
            "A payment arrived".to_string(),
            format!("{check} (No amounts are sent in alerts.)"),
        )),
        Activity::Daily if now - last_digest_at >= 24 * 3600 && paid_since_digest > 0 => Some((
            format!(
                "{} payment{} in the last day",
                paid_since_digest,
                if paid_since_digest == 1 { "" } else { "s" }
            ),
            format!("{check} (No amounts are sent in alerts.)"),
        )),
        _ => None,
    }
}

/// Settings key for the weekly summary switch, and when it last went out.
pub const WEEKLY_KEY: &str = "alerts_weekly";
const WEEKLY_SENT_KEY: &str = "alerts_weekly_sent_at";
/// The weekly summary goes out on Mondays from this hour (UTC): morning in the Americas,
/// afternoon in Europe.
const WEEKLY_HOUR_UTC: i64 = 14;

/// The weekly summary is on unless the owner turned it off.
pub fn weekly_on(conn: &Connection) -> Result<bool, AppError> {
    Ok(settings::get(conn, WEEKLY_KEY)?.as_deref() != Some("off"))
}

pub fn set_weekly(conn: &Connection, on: bool) -> Result<(), AppError> {
    settings::set(conn, WEEKLY_KEY, if on { "on" } else { "off" })
}

/// Is a weekly summary due? On a Monday from the set hour (UTC), and not if one went out in the
/// last six days. Pure.
pub fn weekly_due(now: i64, last_sent: Option<i64>) -> bool {
    let day = now.div_euclid(86_400);
    let monday = (day + 3).rem_euclid(7) == 0; // 1 January 1970 was a Thursday
    let hour = now.rem_euclid(86_400) / 3600;
    monday && hour >= WEEKLY_HOUR_UTC && last_sent.is_none_or(|t| now - t >= 6 * 86_400)
}

/// The weekly summary: counts only, never amounts or addresses. Returns title, body and whether
/// it should look like a problem (only when something needs a look). Pure.
pub fn weekly_message(payments: i64, transfers: i64, needs_you: i64) -> (String, String, bool) {
    let s = |n: i64| if n == 1 { "" } else { "s" };
    let title = if payments == 0 {
        "A quiet week: no payments".to_string()
    } else {
        format!("Your week: {payments} payment{}", s(payments))
    };
    let sent = if transfers == 0 {
        "No transfers to your wallet this week.".to_string()
    } else {
        format!("{transfers} transfer{} went to your wallet.", s(transfers))
    };
    let look = if needs_you == 0 {
        "Nothing needs you.".to_string()
    } else {
        format!(
            "{needs_you} thing{} need{} a look: open your dashboard, Home.",
            s(needs_you),
            if needs_you == 1 { "s" } else { "" }
        )
    };
    (
        title,
        format!("{sent} {look} (No amounts are sent in alerts.)"),
        needs_you > 0,
    )
}

/// The counts for the weekly summary, over the last seven days.
fn weekly_counts(conn: &Connection, now: i64) -> Result<(i64, i64, i64), AppError> {
    let since = now - 7 * 86_400;
    let transfers: i64 = conn.query_row(
        "SELECT COUNT(*) FROM settlements
         WHERE kind LIKE 'sweep%' AND status IN ('broadcast', 'done', 'confirmed') AND created_at >= ?1",
        [since],
        |r| r.get(0),
    )?;
    let open_payments: i64 = conn.query_row(
        "SELECT COUNT(*) FROM unmatched_payments WHERE resolved_at IS NULL",
        [],
        |r| r.get(0),
    )?;
    let active = load_announced(conn)?.values().filter(|v| **v > 0).count() as i64;
    Ok((paid_since(conn, since)?, transfers, open_payments + active))
}

pub fn state(conn: &Connection) -> Result<State, AppError> {
    Ok(match settings::get(conn, "alerts_state")?.as_deref() {
        Some("on") => State::On,
        Some("off") => State::Off,
        _ => State::Undecided,
    })
}

pub fn topic(conn: &Connection) -> Result<Option<String>, AppError> {
    Ok(settings::get(conn, "alerts_topic")?.filter(|t| !t.is_empty()))
}

pub fn server(conn: &Connection) -> Result<String, AppError> {
    if let Some(s) = settings::get(conn, "alerts_server")?.filter(|s| !s.is_empty()) {
        return Ok(s);
    }
    if let Ok(s) = std::env::var("EBP_ALERTS_SERVER") {
        if !s.trim().is_empty() {
            return Ok(s.trim().to_string());
        }
    }
    Ok(DEFAULT_SERVER.to_string())
}

/// Accept only https (plain http only for local development, when
/// `EBP_WEBHOOK_ALLOW_PRIVATE=1`), and never loopback / private / link-local
/// addresses: an alerts server the admin types in must not become a way to
/// poke at services inside the host's network.
pub fn validate_server(s: &str) -> Result<String, AppError> {
    validate_server_with(s, crate::webhook::allow_private_from_env())
}

pub fn validate_server_with(s: &str, allow_private: bool) -> Result<String, AppError> {
    let s = s.trim().trim_end_matches('/');
    let scheme_ok = s.starts_with("https://") || (allow_private && s.starts_with("http://"));
    if !scheme_ok || s.len() < 9 || s.chars().any(|c| c.is_whitespace()) {
        return Err(AppError::BadRequest(
            "the alerts server address must start with https://".into(),
        ));
    }
    crate::webhook::validate_webhook_url(s, allow_private).map_err(|e| {
        AppError::BadRequest(format!("that alerts server address is not allowed: {e}"))
    })?;
    Ok(s.to_string())
}

fn new_topic() -> String {
    format!("ebp-{}", random_hex(16))
}

/// Turn alerts on (keeps an existing topic so the phone stays subscribed).
pub fn enable(conn: &Connection, own_server: Option<&str>) -> Result<(), AppError> {
    if topic(conn)?.is_none() {
        settings::set(conn, "alerts_topic", &new_topic())?;
    }
    match own_server.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => settings::set(conn, "alerts_server", &validate_server(s)?)?,
        None => settings::set(conn, "alerts_server", "")?,
    }
    // Turning alerts back on after a pause starts counting from now, so the
    // first summary never reports payments from the time they were off.
    if settings::get(conn, "alerts_state")?.as_deref() != Some("on") {
        let now = now_unix().to_string();
        settings::set(conn, "alerts_activity_cursor", &now)?;
        settings::set(conn, "alerts_activity_digest_at", &now)?;
    }
    settings::set(conn, "alerts_state", "on")
}

pub fn disable(conn: &Connection) -> Result<(), AppError> {
    settings::set(conn, "alerts_state", "off")
}

/// Replace the topic name with a new random one (the owner's answer to "my topic name got out" or
/// "a lost phone is still subscribed"). Only for alerts that are on. Returns the OLD topic, so the
/// caller can tell it that alerts have moved, and the new one.
///
/// Anything still wrong is announced again, once, on the new topic: the new phone has not heard
/// about problems that were announced before, and "alert once, repeat daily" would leave it
/// waiting up to a day. The payment-activity position is kept, so no old payment is announced again.
pub fn change_topic(conn: &Connection) -> Result<(String, String), AppError> {
    if state(conn)? != State::On {
        return Err(AppError::BadRequest("turn phone alerts on first".into()));
    }
    let old =
        topic(conn)?.ok_or_else(|| AppError::BadRequest("turn phone alerts on first".into()))?;
    let new = new_topic();
    settings::set(conn, "alerts_topic", &new)?;
    for r in rules(&Observation::default()) {
        settings::set(conn, &format!("alert.active.{}", r.key), "0")?;
    }
    Ok((old, new))
}

fn load_announced(conn: &Connection) -> Result<HashMap<String, i64>, AppError> {
    let mut m = HashMap::new();
    for r in rules(&Observation::default()) {
        let v = settings::get(conn, &format!("alert.active.{}", r.key))?
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0);
        m.insert(r.key.to_string(), v);
    }
    Ok(m)
}

// ------------------------------------------------------------------ sending

/// How a message looks on the phone: the ntfy priority and the tag that becomes its small icon.
/// A problem (urgent) is a high-priority warning sign; everything else is a normal-priority green
/// check mark.
fn ntfy_style(urgent: bool) -> (&'static str, &'static str) {
    if urgent {
        ("high", "warning")
    } else {
        ("default", "white_check_mark")
    }
}

/// Post one message to ntfy. Errors are returned, never panicked on.
pub async fn send(
    server: &str,
    topic: &str,
    title: &str,
    body: &str,
    urgent: bool,
) -> Result<(), String> {
    let mut builder = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        // Never follow a redirect: it could lead somewhere validate_server refused.
        .redirect(reqwest::redirect::Policy::none());
    // Look the name up again when connecting and use public addresses only, so
    // a name that was public when saved cannot later point at the server's own
    // network (the same guard as webhooks; EBP_WEBHOOK_ALLOW_PRIVATE=1 turns it off).
    if !crate::webhook::allow_private_from_env() {
        builder = builder
            .no_proxy()
            .dns_resolver(std::sync::Arc::new(crate::webhook::PublicOnlyResolver));
    }
    let client = builder.build().map_err(|e| e.to_string())?;
    let (priority, tag) = ntfy_style(urgent);
    let resp = client
        .post(format!("{}/{}", server.trim_end_matches('/'), topic))
        .header("Title", title)
        .header("Priority", priority)
        .header("Tags", tag)
        .body(body.to_string())
        .send()
        .await
        .map_err(|e| crate::webhook::transport_reason(&e))?;
    if resp.status().is_success() {
        Ok(())
    } else {
        Err(format!("the alerts server answered {}", resp.status()))
    }
}

/// `POST /admin/alerts/test` helper.
pub async fn send_test(db: &Db) -> Result<(), AppError> {
    let (server, topic) = db
        .call(|c| Ok((validate_server(&server(c)?)?, topic(c)?)))
        .await?;
    let topic = topic.ok_or_else(|| AppError::BadRequest("turn phone alerts on first".into()))?;
    send(
        &server,
        &topic,
        "Test alert from your payment server",
        "If you can read this, phone alerts are working.",
        false,
    )
    .await
    .map_err(|e| AppError::BadRequest(format!("could not send the test alert: {e}")))
}

/// `POST /admin/alerts/new-topic` helper: say on the OLD topic that alerts have moved (so a phone
/// that is still subscribed, or a surprised owner, learns of it), then switch. The notice never
/// contains the new name, and a failed send never stops the change: the owner may be changing the
/// topic precisely because the old one no longer works.
pub async fn move_to_new_topic(db: &Db) -> Result<(), AppError> {
    let (server, old) = db
        .call(|c| {
            Ok((
                server(c).ok().and_then(|s| validate_server(&s).ok()),
                topic(c)?,
            ))
        })
        .await?;
    let old = old.ok_or_else(|| AppError::BadRequest("turn phone alerts on first".into()))?;
    if let Some(server) = server {
        if let Err(e) = send(
            &server,
            &old,
            "Alerts moved to a new topic",
            "Your payment server now sends alerts to a new topic name. This one will be silent from now on. If you did not ask for this, sign in and check your alert settings.",
            true,
        )
        .await
        {
            tracing::warn!(reason = %e, "could not tell the old alert topic that alerts moved");
        }
    }
    db.call(|c| change_topic(c).map(|_| ())).await
}

// ------------------------------------------------------------------- engine

fn observe_db(conn: &Connection, now: i64) -> Result<(bool, i64), AppError> {
    let failed: bool = conn
        .query_row(
            "SELECT status = 'failed' FROM settlements
             WHERE kind IN ('sweep_ark','sweep_onchain','sweep_refused')
             ORDER BY created_at DESC, rowid DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .or_else(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Ok(false),
            other => Err(other),
        })?;
    let _ = now;
    let unresolved: i64 = conn.query_row(
        "SELECT COUNT(*) FROM unmatched_payments WHERE resolved_at IS NULL",
        [],
        |r| r.get(0),
    )?;
    Ok((failed, unresolved))
}

/// Background loop; does nothing unless the merchant turned alerts on. The full check runs once a
/// minute; a queued notice (a paid invoice, a payout address change) wakes it sooner and is sent
/// within a second or two.
pub async fn run(db: Db, wallet: Arc<dyn WalletAdapter>) {
    let mut down_since: Option<i64> = None;
    let every = Duration::from_secs(CHECK_INTERVAL_SECS);
    // A fixed schedule, so a run of notices cannot push the full check back for ever.
    let mut next_check = tokio::time::Instant::now() + every;
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(next_check) => {
                if let Err(e) = tick(&db, &wallet, &mut down_since).await {
                    tracing::warn!(error = %e, "phone alerts check failed");
                }
                next_check = tokio::time::Instant::now() + every;
            }
            _ = WAKE.notified() => {
                tokio::time::sleep(Duration::from_secs(NOTICE_WAKE_DELAY_SECS)).await;
                if let Err(e) = send_notices_now(&db).await {
                    tracing::warn!(error = %e, "could not send a phone notice");
                }
            }
        }
    }
}

/// Send the queued one-off notices now: only that part of the check, with no wallet questions in
/// the way. Does nothing unless alerts are on (the full check drops notices while they are off).
async fn send_notices_now(db: &Db) -> Result<(), AppError> {
    if db.call(|c| state(c)).await? != State::On {
        return Ok(());
    }
    let (server, topic) = db
        .call(|c| Ok((validate_server(&server(c)?)?, topic(c)?)))
        .await?;
    let Some(topic) = topic else { return Ok(()) };
    flush_notices(db, &server, &topic).await
}

/// Take every queued notice and send it. A failed send is queued again for the next full check.
async fn flush_notices(db: &Db, server: &str, topic: &str) -> Result<(), AppError> {
    for name in db.call(|c| take_notices(c)).await? {
        let Some((title, body)) = notice_text(&name) else {
            continue;
        };
        if let Err(e) = send(server, topic, title, body, !notice_is_good_news(&name)).await {
            tracing::warn!(error = %e, "could not send a phone notice");
            db.call(move |c| store_notice(c, &name)).await?;
        }
    }
    Ok(())
}

async fn tick(
    db: &Db,
    wallet: &Arc<dyn WalletAdapter>,
    down_since: &mut Option<i64>,
) -> Result<(), AppError> {
    let now = now_unix();
    let w = wallet.clone();
    let health = tokio::task::spawn_blocking(move || w.health())
        .await
        .map_err(|_| AppError::Internal("wallet check failed".into()))?;
    if health.reachable {
        *down_since = None;
    } else if down_since.is_none() {
        *down_since = Some(now);
    }

    if db.call(|c| state(c)).await? != State::On {
        // Alerts are off: drop queued notices so they are not sent later,
        // out of date, when alerts are turned on.
        db.call(|c| take_notices(c)).await?;
        return Ok(());
    }

    let warn_secs = coin_expiry_warn_secs(
        db.call(|c| settings::get(c, RENEWAL_TRIGGER_KEY))
            .await?
            .and_then(|v| v.parse::<i64>().ok()),
    );
    let near = if health.reachable {
        let w = wallet.clone();
        tokio::task::spawn_blocking(move || w.vtxos())
            .await
            .map_err(|_| AppError::Internal("wallet check failed".into()))?
            .map(|v| {
                v.iter()
                    .filter(|x| x.expires_at > 0 && x.expires_at - now < warn_secs)
                    .count()
            })
            .ok()
    } else {
        None
    };

    let ds = *down_since;
    let (decisions, server, topic) = db
        .call(move |c| {
            let (failed, unresolved) = observe_db(c, now)?;
            let obs = Observation {
                wallet_down_for_secs: ds.map(|t| now - t),
                coins_near_expiry: near,
                last_sweep_failed: failed,
                unresolved_payments: unresolved,
                exit_claimable: settings::get(c, crate::emergency_exit::EXIT_CLAIMABLE_KEY)?
                    .as_deref()
                    == Some("true"),
            };
            let d = evaluate(&obs, &load_announced(c)?, now);
            Ok((d, validate_server(&server(c)?), topic(c)?))
        })
        .await?;
    let Some(topic) = topic else { return Ok(()) };
    let server = server?;

    // A new milestone of money received (first payment, 100,000 sats, ...): queued as a notice,
    // so it goes out with the others below. The first check only remembers where things stand.
    db.call(|c| {
        if crate::milestones::check_and_record(c)? {
            store_notice(c, "milestone")?;
        }
        Ok(())
    })
    .await?;

    // One-off notices (a payout address change). A failed send is queued
    // again for the next check.
    flush_notices(db, &server, &topic).await?;

    for d in decisions {
        match send(&server, &topic, &d.title, &d.body, d.urgent).await {
            Ok(()) => {
                let value = if d.kind == Kind::Recovered { 0 } else { now };
                let key = format!("alert.active.{}", d.key);
                db.call(move |c| settings::set(c, &key, &value.to_string()))
                    .await?;
            }
            // Not recorded, so it is retried on the next check.
            Err(e) => tracing::warn!(error = %e, "could not send a phone alert"),
        }
    }

    // Payment activity (daily summary by default; the owner can pick each
    // payment, or none).
    let (now, mode, digest_at, new_since_cursor, new_since_digest) = db
        .call(move |c| {
            // Sampled in the same step as the counts, so the cursor we save
            // afterwards matches exactly what was counted.
            let now = now_unix();
            let mode = activity(c)?;
            let get = |k: &str, c: &Connection| -> Result<i64, AppError> {
                Ok(settings::get(c, k)?
                    .and_then(|s| s.parse::<i64>().ok())
                    .unwrap_or(0))
            };
            let mut cursor = get("alerts_activity_cursor", c)?;
            let mut digest_at = get("alerts_activity_digest_at", c)?;
            // First run: start from now, never from the beginning of history.
            if cursor <= 0 {
                cursor = now;
                settings::set(c, "alerts_activity_cursor", &now.to_string())?;
            }
            if digest_at <= 0 {
                digest_at = now;
                settings::set(c, "alerts_activity_digest_at", &now.to_string())?;
            }
            Ok((
                now,
                mode,
                digest_at,
                paid_since(c, cursor)?,
                paid_since(c, digest_at)?,
            ))
        })
        .await?;
    if let Some((title, body)) =
        activity_message(mode, now, digest_at, new_since_cursor, new_since_digest)
    {
        match send(&server, &topic, &title, &body, false).await {
            Ok(()) => {
                let key = if mode == Activity::Each {
                    "alerts_activity_cursor"
                } else {
                    "alerts_activity_digest_at"
                };
                db.call(move |c| settings::set(c, key, &now.to_string()))
                    .await?;
            }
            Err(e) => tracing::warn!(error = %e, "could not send a payment summary"),
        }
    }

    // The weekly summary (on by default): counts only.
    let weekly = db
        .call(|c| {
            let now = now_unix();
            let last = settings::get(c, WEEKLY_SENT_KEY)?.and_then(|v| v.parse::<i64>().ok());
            if !weekly_on(c)? || !weekly_due(now, last) {
                return Ok(None);
            }
            Ok(Some((now, weekly_counts(c, now)?)))
        })
        .await?;
    if let Some((now, (payments, transfers, needs_you))) = weekly {
        let (title, body, urgent) = weekly_message(payments, transfers, needs_you);
        match send(&server, &topic, &title, &body, urgent).await {
            Ok(()) => {
                db.call(move |c| settings::set(c, WEEKLY_SENT_KEY, &now.to_string()))
                    .await?
            }
            Err(e) => tracing::warn!(error = %e, "could not send the weekly summary"),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_weekly_summary_is_due_on_monday_afternoon_utc_once_a_week() {
        let monday_2pm = 1_796_047_200; // Monday 30 November 2026, 14:00 UTC
        assert!(weekly_due(monday_2pm, None));
        assert!(!weekly_due(monday_2pm - 1, None), "not before the hour");
        assert!(!weekly_due(monday_2pm + 86_400, None), "not on Tuesday");
        assert!(
            weekly_due(monday_2pm + 9 * 3600, None),
            "later on Monday is fine"
        );
        assert!(!weekly_due(monday_2pm + 600, Some(monday_2pm)), "once");
        assert!(
            weekly_due(monday_2pm + 7 * 86_400, Some(monday_2pm)),
            "next Monday again"
        );
    }

    #[test]
    fn the_weekly_summary_counts_and_never_says_an_amount() {
        let (t, b, urgent) = weekly_message(12, 3, 0);
        assert_eq!(t, "Your week: 12 payments");
        assert_eq!(
            b,
            "3 transfers went to your wallet. Nothing needs you. (No amounts are sent in alerts.)"
        );
        assert!(!urgent, "good news is a green check");
        let (t, b, urgent) = weekly_message(1, 1, 1);
        assert_eq!(t, "Your week: 1 payment");
        assert!(b.starts_with("1 transfer went to your wallet. 1 thing needs a look"));
        assert!(urgent);
        let (t, b, _) = weekly_message(0, 0, 2);
        assert_eq!(t, "A quiet week: no payments");
        assert!(b.contains("No transfers to your wallet this week. 2 things need a look"));
        assert!(!b.contains("sats"));
    }

    #[test]
    fn the_weekly_summary_is_on_until_turned_off() {
        let c = Connection::open_in_memory().unwrap();
        assert!(weekly_on(&c).unwrap());
        set_weekly(&c, false).unwrap();
        assert!(!weekly_on(&c).unwrap());
        set_weekly(&c, true).unwrap();
        assert!(weekly_on(&c).unwrap());
    }

    #[test]
    fn turning_alerts_back_on_starts_counting_from_now() {
        let c = Connection::open_in_memory().unwrap();
        settings::set(&c, "alerts_state", "off").unwrap();
        settings::set(&c, "alerts_activity_cursor", "5").unwrap();
        settings::set(&c, "alerts_activity_digest_at", "5").unwrap();
        enable(&c, None).unwrap();
        let read = |k: &str| -> i64 { settings::get(&c, k).unwrap().unwrap().parse().unwrap() };
        assert!(
            read("alerts_activity_cursor") > 1_000_000,
            "reset on re-enable"
        );
        assert!(read("alerts_activity_digest_at") > 1_000_000);
        // Already on: saving again (say, a new server address) must not reset it.
        settings::set(&c, "alerts_activity_cursor", "7").unwrap();
        enable(&c, None).unwrap();
        assert_eq!(read("alerts_activity_cursor"), 7);
    }

    fn none() -> HashMap<String, i64> {
        HashMap::new()
    }

    #[test]
    fn payment_summaries_are_daily_by_default_and_quiet_on_empty_days() {
        let day = 24 * 3600;
        // Daily: nothing until a day has passed, nothing on a day without payments.
        assert!(activity_message(Activity::Daily, day - 1, 0, 5, 5).is_none());
        assert!(activity_message(Activity::Daily, day, 0, 0, 0).is_none());
        let (title, body) = activity_message(Activity::Daily, day, 0, 0, 3).unwrap();
        assert_eq!(title, "3 payments in the last day");
        assert!(body.contains("check that the same payments arrived"));
        assert_eq!(
            activity_message(Activity::Daily, day, 0, 0, 1).unwrap().0,
            "1 payment in the last day"
        );
        // Each: any new payment, any time.
        assert!(activity_message(Activity::Each, 10, 0, 1, 1).is_some());
        assert!(activity_message(Activity::Each, 10, 0, 0, 5).is_none());
        // Off: never. No amounts in any message.
        assert!(activity_message(Activity::Off, day, 0, 9, 9).is_none());
        let (_, b) = activity_message(Activity::Each, 10, 0, 2, 2).unwrap();
        assert!(!b.chars().any(|c| c.is_ascii_digit()), "{b}");
    }

    #[test]
    fn quiet_when_everything_is_fine() {
        assert!(evaluate(&Observation::default(), &none(), 1000).is_empty());
    }

    #[test]
    fn wallet_down_waits_for_the_grace_period() {
        let mut o = Observation {
            wallet_down_for_secs: Some(WALLET_DOWN_GRACE_SECS - 1),
            ..Default::default()
        };
        assert!(evaluate(&o, &none(), 1000).is_empty());
        o.wallet_down_for_secs = Some(WALLET_DOWN_GRACE_SECS);
        let d = evaluate(&o, &none(), 1000);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].key, "wallet_down");
        assert_eq!(d[0].kind, Kind::New);
    }

    #[test]
    fn a_problem_is_announced_once_then_repeats_daily() {
        let o = Observation {
            coins_near_expiry: Some(2),
            ..Default::default()
        };
        let mut a = none();
        assert_eq!(evaluate(&o, &a, 10_000)[0].kind, Kind::New);
        a.insert("coins_expiring".into(), 10_000);
        assert!(evaluate(&o, &a, 10_000 + REPEAT_SECS - 1).is_empty());
        let d = evaluate(&o, &a, 10_000 + REPEAT_SECS);
        assert_eq!(d[0].kind, Kind::Repeat);
    }

    #[test]
    fn recovery_is_announced_once() {
        let mut a = none();
        a.insert("sweep_failed".into(), 5_000);
        let d = evaluate(&Observation::default(), &a, 6_000);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].kind, Kind::Recovered);
        assert!(!d[0].urgent);
        a.insert("sweep_failed".into(), 0);
        assert!(evaluate(&Observation::default(), &a, 7_000).is_empty());
    }

    #[test]
    fn coins_that_could_not_be_checked_are_neither_a_problem_nor_recovered() {
        let mut a = none();
        a.insert("coins_expiring".into(), 5_000);
        // The wallet could not be asked: no "renewal is working again".
        let unknown = Observation::default();
        assert!(unknown.coins_near_expiry.is_none());
        assert!(evaluate(&unknown, &a, 6_000).is_empty());
        // Checked and fine: now it is announced as recovered.
        let fine = Observation {
            coins_near_expiry: Some(0),
            ..Default::default()
        };
        assert_eq!(evaluate(&fine, &a, 6_000)[0].kind, Kind::Recovered);
    }

    #[test]
    fn the_coin_expiry_warning_follows_the_renewal_point() {
        // Signet: coins renewed 48 blocks (8 h) before expiry -> warn under 4 h.
        assert_eq!(coin_expiry_warn_secs(Some(48 * 600)), 4 * 3600);
        // Mainnet-like: renewed in the last ~2 days -> warn under ~1 day,
        // so the normal 2-to-3-day stretch is quiet.
        assert_eq!(coin_expiry_warn_secs(Some(287 * 600)), 287 * 300);
        // Never below an hour; a sensible default before the first renewal round.
        assert_eq!(coin_expiry_warn_secs(Some(600)), COIN_EXPIRY_FLOOR_SECS);
        assert_eq!(coin_expiry_warn_secs(None), 2 * 3600);
        assert_eq!(coin_expiry_warn_secs(Some(0)), 2 * 3600);
    }

    #[test]
    fn a_milestone_is_good_news_and_says_no_amount() {
        assert!(notice_is_good_news("milestone"));
        let (title, body) = notice_text("milestone").unwrap();
        assert!(
            !title
                .chars()
                .chain(body.chars())
                .any(|c| c.is_ascii_digit()),
            "alerts never carry amounts"
        );
    }

    #[test]
    fn a_paid_invoice_is_a_green_check_and_every_other_notice_stays_a_warning() {
        // Good news is a green check at normal priority, the same look as "All good again".
        assert!(notice_is_good_news("invoice_paid"));
        assert_eq!(ntfy_style(false), ("default", "white_check_mark"));
        // Anything that needs a look keeps the warning sign and the high priority.
        assert_eq!(ntfy_style(true), ("high", "warning"));
        // Every other notice that exists is still a warning, and an unknown or new name is too.
        for name in [
            "payout_requested",
            "payout_dropped",
            "payout_changed",
            "wallet_update_needed",
            "transfer_unknown",
            "payment_not_saved",
            "own_address_problem",
            "own_address_backup_soon",
            "own_address_backup_retired",
            "invoice_paid_late",
            "exit_started",
            "exit_claimed",
            "exit_claimed_new_address",
            "exit_leftover_sent",
            "a_notice_added_later",
        ] {
            assert!(!notice_is_good_news(name), "{name} must stay a warning");
        }
        // The good-news notice really exists, and says nothing that sounds like a problem.
        let (title, body) = notice_text("invoice_paid").unwrap();
        let t = format!("{title} {body}").to_lowercase();
        for scary in ["warning", "problem", "failed", "attention", "wrong"] {
            assert!(!t.contains(scary), "{scary} in a good-news notice: {t}");
        }
    }

    #[tokio::test]
    async fn a_queued_notice_wakes_the_alert_loop_at_once() {
        let db = Db::open(":memory:").unwrap();
        db.call(|c| queue_notice(c, "invoice_paid")).await.unwrap();
        // The wake is stored, so this returns at once. (Other tests queue notices too and only ever
        // add to it, so it cannot be missed.)
        tokio::time::timeout(Duration::from_secs(5), WAKE.notified())
            .await
            .expect("a queued notice must wake the sender, not wait for the minute timer");
        // Putting a notice back after a failed send must keep it, in the same order.
        db.call(|c| store_notice(c, "payout_changed"))
            .await
            .unwrap();
        let queued = db.call(|c| take_notices(c)).await.unwrap();
        assert_eq!(queued, vec!["invoice_paid", "payout_changed"]);
    }

    #[tokio::test]
    async fn payout_notices_are_queued_once_and_taken_once() {
        let db = Db::open(":memory:").unwrap();
        db.call(|c| {
            queue_notice(c, "payout_requested")?;
            queue_notice(c, "payout_requested")?;
            queue_notice(c, "payout_changed")
        })
        .await
        .unwrap();
        let first = db.call(|c| take_notices(c)).await.unwrap();
        assert_eq!(first, vec!["payout_requested", "payout_changed"]);
        assert!(db.call(|c| take_notices(c)).await.unwrap().is_empty());
        for name in first {
            let (title, body) = notice_text(&name).unwrap();
            let t = format!("{title} {body}").to_lowercase();
            assert!(!t.chars().any(|c| c.is_ascii_digit()), "no numbers: {t}");
            assert!(!t.contains("bc1") && !t.contains("ark1"));
        }
    }

    #[test]
    fn messages_never_carry_amounts_or_addresses() {
        let o = Observation {
            wallet_down_for_secs: Some(10_000),
            coins_near_expiry: Some(3),
            last_sweep_failed: true,
            unresolved_payments: 4,
            exit_claimable: true,
        };
        for d in evaluate(&o, &none(), 1) {
            let t = format!("{} {}", d.title, d.body).to_lowercase();
            assert!(!t.contains("sats") && !t.contains("bc1") && !t.contains("ark1"));
            assert!(!t.chars().any(|c| c.is_ascii_digit()), "no numbers: {t}");
        }
    }

    #[tokio::test]
    async fn a_refused_payout_address_raises_the_withdrawal_alert_until_a_sweep_works() {
        let db = crate::db::Db::open(":memory:").unwrap();
        db.call(|c| {
            let row = |id: &str, kind: &str, status: &str, at: i64| {
                c.execute(
                    "INSERT INTO settlements (id, kind, amount_sats, destination, status, detail, created_at)
                     VALUES (?1, ?2, 5000, 'dest', ?3, 'why', ?4)",
                    rusqlite::params![id, kind, status, at],
                )
                .unwrap();
            };
            assert!(!observe_db(c, 0)?.0);
            row("a", "sweep_refused", "failed", 100);
            assert!(observe_db(c, 0)?.0, "a refusal is a failure");
            row("b", "sweep_ark", "completed", 200);
            assert!(!observe_db(c, 0)?.0, "a later good sweep clears it");
            Ok(())
        })
        .await
        .unwrap();
    }

    #[test]
    fn server_must_be_https_and_public() {
        assert!(validate_server_with("https://ntfy.example.com/", false).is_ok());
        assert!(validate_server_with("http://example.com", false).is_err());
        assert!(validate_server_with("https://exa mple.com", false).is_err());
        for bad in [
            "https://127.0.0.1",
            "https://localhost",
            "https://169.254.169.254/latest",
            "https://10.0.0.5:8080",
            "https://[::1]",
            "https://user:pw@ntfy.example.com",
        ] {
            assert!(
                validate_server_with(bad, false).is_err(),
                "{bad} must be refused"
            );
        }
        // Local development only (EBP_WEBHOOK_ALLOW_PRIVATE=1).
        assert!(validate_server_with("http://127.0.0.1:9999", true).is_ok());
    }

    #[tokio::test]
    async fn enable_disable_and_topic_is_stable() {
        let db = crate::db::Db::open(":memory:").unwrap();
        db.call(|conn| {
            assert_eq!(state(conn)?, State::Undecided);
            enable(conn, None)?;
            let t1 = topic(conn)?.unwrap();
            assert!(t1.starts_with("ebp-") && t1.len() >= 30);
            disable(conn)?;
            assert_eq!(state(conn)?, State::Off);
            enable(conn, None)?;
            assert_eq!(topic(conn)?.unwrap(), t1);
            assert_eq!(server(conn)?, DEFAULT_SERVER);
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn a_new_topic_replaces_the_old_one_only_while_alerts_are_on_and_announces_open_problems_again(
    ) {
        let db = crate::db::Db::open(":memory:").unwrap();
        db.call(|conn| {
            // Never turned on: nothing to change.
            assert!(change_topic(conn).is_err());
            enable(conn, None)?;
            let t1 = topic(conn)?.unwrap();
            let key = rules(&Observation::default())[0].key;
            settings::set(conn, &format!("alert.active.{key}"), "1700000000")?;
            settings::set(conn, "alerts_activity_cursor", "1699999999")?;
            let (old, new) = change_topic(conn)?;
            assert_eq!(old, t1);
            assert_ne!(new, t1);
            assert!(new.starts_with("ebp-") && new.len() >= 30);
            assert_eq!(topic(conn)?.unwrap(), new);
            assert_eq!(state(conn)?, State::On);
            assert_eq!(
                settings::get(conn, &format!("alert.active.{key}"))?.as_deref(),
                Some("0"),
                "a problem still open is announced again on the new topic"
            );
            assert_eq!(
                settings::get(conn, "alerts_activity_cursor")?.as_deref(),
                Some("1699999999"),
                "old payments are not announced again"
            );
            // Turned off: nothing to change, and the stored name is left alone.
            disable(conn)?;
            assert!(change_topic(conn).is_err());
            assert_eq!(topic(conn)?.unwrap(), new);
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn send_posts_title_and_body_to_the_topic() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let h = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = s.read(&mut buf).unwrap();
            s.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n")
                .unwrap();
            String::from_utf8_lossy(&buf[..n]).to_string()
        });
        send(&format!("http://{addr}"), "ebp-abc", "Hello", "World", true)
            .await
            .unwrap();
        let req = h.join().unwrap().to_lowercase();
        assert!(req.starts_with("post /ebp-abc"));
        assert!(req.contains("title: hello"));
        assert!(req.contains("priority: high"));
        assert!(req.contains("world"));
    }
}
