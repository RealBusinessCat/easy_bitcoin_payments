//! Operator status endpoint (beta hardening).
//!
//! `GET /api/v1/admin/status` — authenticated with `EBP_ADMIN_TOKEN`
//! (`Authorization: Bearer <admin token>`), NOT a store API key. When no admin
//! token is configured the endpoint does not exist (404). It answers the
//! questions an operator has that the public `/health` deliberately must not:
//! how much is in the till, is anything waiting for the merchant (late
//! payments, failed webhooks).
//!
//! Wallet figures come from barkd on a best-effort basis: any failure is
//! reported in `wallet.error` and the DB-derived counters are still returned.

use axum::extract::State;
use axum::http::header::AUTHORIZATION;
use axum::http::HeaderMap;
use axum::Json;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

use crate::error::AppError;
use crate::routes::AppState;
use crate::util::to_rfc3339;
use crate::wallet::barkd::BarkdClient;

pub(crate) async fn authorize(state: &AppState, headers: &HeaderMap) -> Result<(), AppError> {
    // A signed-in browser session may read the status (GET only).
    if let Some(token) = crate::admin_auth::token_from_headers(
        headers,
        crate::admin_auth::is_secure(&state.config.public_base_url),
    ) {
        let live = state
            .db
            .call(move |c| crate::admin_auth::lookup_session(c, &token))
            .await?;
        if live.is_some() {
            return Ok(());
        }
    }
    // Endpoint is invisible unless an admin token is configured.
    let Some(expected) = state
        .config
        .admin_token
        .as_deref()
        .filter(|t| !t.is_empty())
    else {
        return Err(AppError::NotFound);
    };
    let supplied = headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
        .unwrap_or("");
    if crate::auth::ct_eq(expected, supplied) {
        Ok(())
    } else {
        Err(AppError::Unauthorized)
    }
}

#[derive(Debug, serde::Deserialize)]
pub struct SettlementsQuery {
    /// `transfers` (money sent to the owner) or `upkeep` (renewals and tidy-ups).
    pub group: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

/// `GET /api/v1/admin/settlements?group=&limit=&offset=` — one page of the
/// wallet's transfers or upkeep, newest first.
pub async fn settlements(
    State(state): State<AppState>,
    headers: HeaderMap,
    axum::extract::Query(q): axum::extract::Query<SettlementsQuery>,
) -> Result<Json<Vec<Value>>, AppError> {
    authorize(&state, &headers).await?;
    let upkeep = match q.group.as_deref() {
        Some("upkeep") => true,
        Some("transfers") | None => false,
        Some(other) => return Err(AppError::BadRequest(format!("unknown group: {other}"))),
    };
    let limit = q.limit.unwrap_or(10).clamp(1, 200);
    let offset = q.offset.unwrap_or(0).max(0);
    let rows = state
        .db
        .call(move |conn| {
            // `sent_later`: a transfer that was held back ("waiting", for example too
            // small to send) whose money went out with a later transfer. Each transfer
            // sends everything that is free, so once a later one went out, the held
            // amount went with it; the line is shown as sent instead of waiting forever.
            let sql = if upkeep {
                "SELECT kind, amount_sats, destination, status, detail, created_at, 0
                 FROM settlements WHERE kind IN ('renew', 'consolidate')
                 ORDER BY created_at DESC, id LIMIT ?1 OFFSET ?2"
            } else {
                "SELECT s.kind, s.amount_sats, s.destination, s.status, s.detail, s.created_at,
                        (s.status = 'waiting' AND s.kind LIKE 'sweep%' AND EXISTS (
                            SELECT 1 FROM settlements later
                            WHERE later.kind LIKE 'sweep%'
                              AND later.status IN ('broadcast', 'done', 'confirmed')
                              AND later.created_at > s.created_at))
                 FROM settlements s WHERE s.kind NOT IN ('renew', 'consolidate')
                 ORDER BY s.created_at DESC, s.id LIMIT ?1 OFFSET ?2"
            };
            let mut stmt = conn.prepare(sql)?;
            let rows = stmt
                .query_map(params![limit, offset], |row| {
                    let detail = row.get::<_, Option<String>>(4)?;
                    Ok(json!({
                        "kind": row.get::<_, String>(0)?,
                        "amount_sats": row.get::<_, i64>(1)?,
                        "destination": row.get::<_, Option<String>>(2)?,
                        "status": row.get::<_, String>(3)?,
                        "txid": offboard_txid(detail.as_deref()),
                        "detail": detail,
                        "created_at": to_rfc3339(row.get::<_, i64>(5)?),
                        "sent_later": row.get::<_, i64>(6)? != 0,
                    }))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .await?;
    Ok(Json(rows))
}

/// The Bitcoin transaction id of an on-chain transfer, when the wallet's answer
/// (kept in `detail`) names one. Only a plain 64-character hex id is passed on,
/// because the page turns it into a link.
pub(crate) fn offboard_txid(detail: Option<&str>) -> Option<String> {
    let v: Value = serde_json::from_str(detail?).ok()?;
    let id = v.get("offboard_txid")?.as_str()?;
    (id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit())).then(|| id.to_ascii_lowercase())
}

/// Plain words for a `settlements.kind`, the same ones Home shows.
fn kind_label(kind: &str) -> &str {
    match kind {
        "sweep" => "Transfer to your wallet",
        "sweep_ark" => "Transfer to your wallet (Ark)",
        "sweep_onchain" => "Transfer to your wallet (on-chain)",
        "sweep_refused" => "Transfer blocked: payout address problem",
        "renew" => "Routine wallet upkeep",
        "consolidate" => "Tidy-up",
        "offboard" => "Withdrawal",
        other => other,
    }
}

/// The most rows one transfers file holds.
const TRANSFERS_CSV_MAX_ROWS: i64 = 100_000;

/// `GET /api/v1/admin/settlements.csv` — every transfer to the owner's own
/// wallet and every piece of routine upkeep, oldest first, as a file the owner
/// can open in a spreadsheet. Signed-in session (or the admin token), read only.
pub async fn settlements_csv(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<axum::response::Response, AppError> {
    use axum::http::header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE};
    use axum::response::IntoResponse;

    authorize(&state, &headers).await?;
    let rows = state
        .db
        .call(|conn| {
            let mut stmt = conn.prepare(
                "SELECT s.created_at, s.kind, s.amount_sats, s.status, s.destination, s.detail,
                        s.fiat_currency, s.fiat_amount, s.rate, s.rate_source,
                        (s.status = 'waiting' AND s.kind LIKE 'sweep%' AND EXISTS (
                            SELECT 1 FROM settlements later
                            WHERE later.kind LIKE 'sweep%'
                              AND later.status IN ('broadcast', 'done', 'confirmed')
                              AND later.created_at > s.created_at))
                 FROM settlements s ORDER BY s.created_at ASC, s.id LIMIT ?1",
            )?;
            let rows = stmt
                .query_map(params![TRANSFERS_CSV_MAX_ROWS], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, Option<String>>(5)?,
                        r.get::<_, Option<String>>(6)?,
                        r.get::<_, Option<String>>(7)?,
                        r.get::<_, Option<String>>(8)?,
                        r.get::<_, Option<String>>(9)?,
                        r.get::<_, i64>(10)? != 0,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .await?;
    let cut = rows.len() as i64 >= TRANSFERS_CSV_MAX_ROWS;
    let cell = crate::routes::invoices::csv_cell;
    // A byte-order mark so Excel reads the file as UTF-8.
    let mut out = String::from("\u{feff}date,type,group,amount_sats,status,destination,txid,fiat_currency,fiat_amount,rate,rate_source,note,sent_later\r\n");
    for (at, kind, sats, status, dest, detail, fcur, famt, rate, rsrc, later) in &rows {
        let group = if kind.as_str() == "renew" || kind.as_str() == "consolidate" {
            "routine upkeep"
        } else {
            "transfer to your wallet"
        };
        let cells = [
            cell(&to_rfc3339(*at)),
            cell(kind_label(kind)),
            cell(group),
            sats.to_string(),
            cell(status),
            cell(dest.as_deref().unwrap_or("")),
            cell(&offboard_txid(detail.as_deref()).unwrap_or_default()),
            cell(fcur.as_deref().unwrap_or("")),
            cell(famt.as_deref().unwrap_or("")),
            cell(rate.as_deref().unwrap_or("")),
            cell(rsrc.as_deref().unwrap_or("")),
            cell(detail.as_deref().unwrap_or("")),
            // A transfer held back ("waiting", for example too small to send) whose
            // money went out with a later transfer: the same "Sent later" Home shows.
            cell(if *later { "Sent later" } else { "" }),
        ];
        out.push_str(&cells.join(","));
        out.push_str("\r\n");
    }
    if cut {
        out.push_str(&format!(
            "# Only the oldest {TRANSFERS_CSV_MAX_ROWS} rows are included.\r\n"
        ));
    }
    Ok((
        [
            (CONTENT_TYPE, "text/csv; charset=utf-8"),
            (
                CONTENT_DISPOSITION,
                "attachment; filename=\"ebp-transfers.csv\"",
            ),
            (CACHE_CONTROL, "no-store"),
        ],
        out,
    )
        .into_response())
}

/// Did the newest *withdrawal* (a send to the owner's wallet) fail? Routine
/// upkeep (renewals, tidy-ups) is not a withdrawal: it has its own warning
/// after repeated failures, and one failed round is ordinary and heals itself.
/// Counting it here showed "the last automatic withdrawal did not complete"
/// for a failed 995-sat renewal.
fn last_withdrawal_failed(rows: &[Value]) -> bool {
    rows.iter()
        .find(|s| s["kind"] != "renew" && s["kind"] != "consolidate")
        .map(|s| s["status"] == "failed")
        .unwrap_or(false)
}

/// Every database-backed figure `GET /api/v1/admin/status` needs, read in one
/// SQLite round-trip (one `spawn_blocking` hop, one connection lock, one
/// consistent point-in-time snapshot) before any network calls to barkd.
struct StatusSnapshot {
    counters: Value,
    recent_settlements: Vec<Value>,
    webhook_configured: bool,
    newest_withdrawal: Vec<Value>,
    display: Value,
    brand: Value,
    backup_downloaded_at: Option<i64>,
    transfer_unknown: bool,
    payment_save_trouble: bool,
    wallet_update_needed: bool,
    exit_started_at: Option<i64>,
    exit_claimable: bool,
    too_small_to_renew_sats: Option<i64>,
    too_small_lapse_at: Option<i64>,
    payout: Option<crate::payout::Status>,
    plugin_seen: Option<String>,
    newest_payment_at: Option<i64>,
}

fn read_status_snapshot(
    conn: &rusqlite::Connection,
    rates: &crate::rates::RateService,
    settlement_destination: Option<&str>,
    mode: &str,
    now: i64,
) -> Result<StatusSnapshot, AppError> {
    let count = |sql: &str| -> Result<i64, AppError> {
        Ok(conn.query_row(sql, [], |r| r.get::<_, i64>(0))?)
    };
    // Everything counted to an order or invoice since this server started (money that
    // could not be counted is in unmatched_payments and not here), read in one scan
    // together with the newest payment time used for the upcoming-sweep check.
    let (received_sats_total, payments_counted, newest_payment_at): (i64, i64, Option<i64>) = conn
        .query_row(
            "SELECT COALESCE(SUM(amount_sats), 0), COUNT(*), MAX(detected_at) FROM payments",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
    let counters = json!({
        "invoices_pending": count("SELECT COUNT(*) FROM invoices WHERE status = 'pending'")?,
        "unmatched_payments_open":
            count("SELECT COUNT(*) FROM unmatched_payments WHERE resolved_at IS NULL")?,
        "webhooks_pending":
            count("SELECT COUNT(*) FROM webhook_deliveries WHERE status = 'pending'")?,
        "webhooks_failed":
            count("SELECT COUNT(*) FROM webhook_deliveries WHERE status = 'failed'")?,
        // Renewals still waiting for an Ark round: Home then says when it starts.
        "renewals_waiting":
            count("SELECT COUNT(*) FROM settlements WHERE kind = 'renew' AND status IN ('requested', 'waiting')")?,
        "received_sats_total": received_sats_total,
        "payments_counted": payments_counted,
        // The largest milestone reached (0, 1 for the first payment, 100,000, 500,000,
        // then every million). Home celebrates each one once.
        "milestone_sats": crate::milestones::reached(received_sats_total),
    });
    // `sent_later`: the same rule as the transfers list (see `settlements`).
    let mut stmt = conn.prepare(
        "SELECT s.kind, s.amount_sats, s.destination, s.status, s.detail, s.created_at,
                (s.status = 'waiting' AND s.kind LIKE 'sweep%' AND EXISTS (
                    SELECT 1 FROM settlements later
                    WHERE later.kind LIKE 'sweep%'
                      AND later.status IN ('broadcast', 'done', 'confirmed')
                      AND later.created_at > s.created_at))
         FROM settlements s ORDER BY s.created_at DESC LIMIT 40",
    )?;
    let recent_settlements = stmt
        .query_map(params![], |row| {
            Ok(json!({
                "kind": row.get::<_, String>(0)?,
                "amount_sats": row.get::<_, i64>(1)?,
                "destination": row.get::<_, Option<String>>(2)?,
                "status": row.get::<_, String>(3)?,
                "detail": row.get::<_, Option<String>>(4)?,
                "created_at": to_rfc3339(row.get::<_, i64>(5)?),
                "sent_later": row.get::<_, i64>(6)? != 0,
            }))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let webhook_configured =
        count("SELECT COUNT(*) FROM stores WHERE webhook_url IS NOT NULL AND webhook_url <> ''")?
            > 0;
    // The newest withdrawal, looked up on its own: many renewals since
    // must not push a failed withdrawal out of sight.
    let newest_withdrawal: Vec<Value> = conn
        .query_row(
            "SELECT kind, status FROM settlements
             WHERE kind NOT IN ('renew', 'consolidate')
             ORDER BY created_at DESC, rowid DESC LIMIT 1",
            [],
            |r| {
                Ok(json!({
                    "kind": r.get::<_, String>(0)?,
                    "status": r.get::<_, String>(1)?,
                }))
            },
        )
        .optional()?
        .into_iter()
        .collect();
    // The money Home shows next to sats (display only; see display_currency).
    let display = crate::display_currency::view(conn, rates).unwrap_or_else(|_| {
        json!({
            "code": "USD",
            "source": "default",
            "per_btc": rates.usd_per_btc(),
            "choices": crate::rates::CURRENCIES,
        })
    });
    let brand = crate::brand::view(conn).unwrap_or_else(|_| json!({"accent": null, "logo": null}));
    // How old the last downloaded backup is (Settings, Download a backup writes it to the log).
    let backup_downloaded_at = conn.query_row(
        "SELECT MAX(created_at) FROM audit_log WHERE action = 'admin.backup_downloaded'",
        [],
        |r| r.get::<_, Option<i64>>(0),
    )?;
    let transfer_unknown = crate::wallet::settlement::transfer_unknown_showing(conn);
    let payment_save_trouble = crate::watcher::save_trouble_showing(conn, now);
    let wallet_update_needed = crate::wallet::settlement::update_needed_showing(conn, now);
    let (exit_started_at, exit_claimable) = match (
        crate::settings::get(conn, crate::emergency_exit::EXIT_STARTED_AT_KEY),
        crate::settings::get(conn, crate::emergency_exit::EXIT_CLAIMABLE_KEY),
    ) {
        (Ok(started), Ok(claimable)) => (
            started.and_then(|v| v.parse::<i64>().ok()),
            claimable.as_deref() == Some("true"),
        ),
        _ => (None, false),
    };
    let (too_small_to_renew_sats, too_small_lapse_at) = match (
        crate::settings::get(conn, crate::wallet::settlement::TOO_SMALL_SATS_KEY),
        crate::settings::get(conn, crate::wallet::settlement::TOO_SMALL_LAPSE_AT_KEY),
    ) {
        (Ok(small), Ok(lapse_at)) => (
            small.and_then(|v| v.parse().ok()),
            lapse_at.and_then(|v| v.parse::<i64>().ok()),
        ),
        _ => (None, None),
    };
    let payout = crate::payout::status(conn, settlement_destination, mode).ok();
    let plugin_seen = crate::settings::get(conn, crate::shop_plugin::KEY)
        .ok()
        .flatten();
    Ok(StatusSnapshot {
        counters,
        recent_settlements,
        webhook_configured,
        newest_withdrawal,
        display,
        brand,
        backup_downloaded_at,
        transfer_unknown,
        payment_save_trouble,
        wallet_update_needed,
        exit_started_at,
        exit_claimable,
        too_small_to_renew_sats,
        too_small_lapse_at,
        payout,
        plugin_seen,
        newest_payment_at,
    })
}

pub async fn status(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, AppError> {
    authorize(&state, &headers).await?;

    let now = crate::util::now_unix();
    let rates = state.rates.clone();
    let cfg_dest = state.config.settlement_destination.clone();
    let cfg_mode = state.config.mode.clone();
    let snap = state
        .db
        .call(move |conn| read_status_snapshot(conn, &rates, cfg_dest.as_deref(), &cfg_mode, now))
        .await?;

    let renewals_waiting = snap.counters["renewals_waiting"].as_i64().unwrap_or(0) > 0;

    // Wallet figures straight from barkd (best effort).
    let wallet = match BarkdClient::from_app_config(&state.config) {
        Err(err) => json!({ "error": err.to_string() }),
        Ok(client) => {
            let mut out = serde_json::Map::new();
            let mut errors: Vec<String> = Vec::new();
            match client.balances().await {
                Ok(b) => {
                    out.insert("offchain_sats".into(), json!(b.offchain_sats));
                    out.insert("needs_refresh_sats".into(), json!(b.needs_refresh_sats));
                    out.insert("in_transit_sats".into(), json!(b.in_transit_sats()));
                }
                Err(e) => errors.push(format!("balances: {e}")),
            }
            // The on-chain side lives on its own endpoint (the balances call
            // reports 0 for it). Only confirmed coins can pay exit fees, so
            // that is the figure. If it cannot be read it is left out, and
            // nothing is said about fee money rather than a false warning.
            if let Ok(v) = client.onchain_balance_raw().await {
                if let Some(n) = crate::emergency_exit::confirmed_onchain_sats(&v) {
                    out.insert("onchain_sats".into(), json!(n));
                }
            }
            // Coins the wallet's own round list holds, whoever started the round
            // (this server or the wallet itself). The wallet's balance figure can
            // say 0 "in a round" while a round holds them, so the round list is
            // read directly. Best effort: left out when either list cannot be read.
            let mut in_round_sats = 0i64;
            if let (Ok(coins), Ok(rounds)) =
                (client.vtxos().await, client.round_participations().await)
            {
                let (sats, count) =
                    crate::wallet::settlement::locked_in_rounds(&coins.spendable, &rounds);
                in_round_sats = sats;
                out.insert("in_round_sats".into(), json!(sats));
                out.insert("in_round_coins".into(), json!(count));
            }
            // Only asked while a renewal is waiting for a round; best effort.
            if renewals_waiting || in_round_sats > 0 {
                if let Ok(Some(at)) = client.next_round_unix().await {
                    out.insert("next_round_at".into(), json!(to_rfc3339(at)));
                }
            }
            if let Ok(c) = client.connected().await {
                if let Some(v) = c.connected {
                    out.insert("asp_connected".into(), json!(v));
                }
            }
            if let Ok(Some(net)) = client.ark_network().await {
                out.insert("network".into(), json!(net));
            }
            if !errors.is_empty() {
                out.insert("error".into(), json!(errors.join("; ")));
            }
            Value::Object(out)
        }
    };

    // Plain-language checklist for the Home tab (pure rules in health_checks).
    let usd_per_btc = state.usd_per_btc();
    let display_fiat = snap.display["code"]
        .as_str()
        .and_then(|c| crate::rates::CURRENCIES.iter().copied().find(|x| *x == c))
        .zip(snap.display["per_btc"].as_f64());
    let mut facts = crate::health_checks::Facts {
        fiat: display_fiat,
        price_age_secs: state.rates.newest_age_secs(),
        https: state.config.public_base_url.starts_with("https://"),
        local_only: {
            let u = state.config.public_base_url.to_lowercase();
            let authority = u
                .split("://")
                .nth(1)
                .unwrap_or("")
                .split(['/', '?', '#'])
                .next()
                .unwrap_or("");
            let host = match authority.strip_prefix('[') {
                Some(v6) => v6.split(']').next().unwrap_or(""),
                None => authority.split(':').next().unwrap_or(""),
            };
            crate::config::is_loopback_host(host)
        },
        private_targets_allowed: crate::webhook::allow_private_from_env(),
        // Filled in below from the payout settings (the most the server normally holds).
        hot_wallet_cap_sats: 0,
        unmatched_open: snap.counters["unmatched_payments_open"]
            .as_i64()
            .unwrap_or(0),
        webhooks_failed: snap.counters["webhooks_failed"].as_i64().unwrap_or(0),
        webhook_configured: snap.webhook_configured,
        last_settlement_failed: last_withdrawal_failed(&snap.newest_withdrawal),
        // Consecutive failed renewals, newest first (other kinds are skipped).
        renewals_failing: snap
            .recent_settlements
            .iter()
            .filter(|s| s["kind"] == "renew")
            .take_while(|s| s["status"] == "failed")
            .count() as u32,
        ..Default::default()
    };
    facts.wallet_reachable = wallet.get("offchain_sats").is_some();
    facts.offchain_sats = wallet.get("offchain_sats").and_then(Value::as_i64);
    facts.needs_refresh_sats = wallet.get("needs_refresh_sats").and_then(Value::as_i64);
    facts.asp_connected = wallet.get("asp_connected").and_then(Value::as_bool);
    facts.onchain_sats = wallet.get("onchain_sats").and_then(Value::as_i64);
    facts.exit_available = crate::emergency_exit::not_enabled_reason(
        &state.config.mode,
        wallet.get("network").and_then(Value::as_str),
    )
    .is_none();
    facts.live = state.config.mode == "live";
    facts.backup_checked = true;
    facts.backup_age_secs = snap.backup_downloaded_at.map(|t| now - t);
    facts.payout_delay_floored = state.config.payout_delay_is_floored();
    facts.transfer_unknown = snap.transfer_unknown;
    facts.payment_save_trouble = snap.payment_save_trouble;
    facts.wallet_update_needed = snap.wallet_update_needed;
    facts.exit_running_for_secs = snap.exit_started_at.map(|t| now - t);
    facts.exit_claimable = snap.exit_claimable;
    facts.too_small_to_renew_sats = snap.too_small_to_renew_sats;
    facts.too_small_lapse_in_secs = snap.too_small_lapse_at.map(|at| at - now);
    facts.wallet_network = wallet
        .get("network")
        .and_then(Value::as_str)
        .map(str::to_string);
    let mut payout_set = false;
    if let Some(s) = snap.payout {
        use crate::health_checks::Payout;
        facts.exit_opted_in = s.exit_opted_in;
        payout_set = s.active.is_some();
        if let Some(active) = s.active.as_deref() {
            // The most the server normally holds: the amount at which it
            // sends everything on.
            use crate::payout::Rail;
            let rail = Rail::of(active);
            let min = match rail {
                Rail::Ark => s.ark_min_override,
                Rail::Onchain => s.onchain_min_override,
            }
            .unwrap_or(rail.floor());
            facts.hot_wallet_cap_sats = min;
        }
        let invalid = s
            .active
            .as_deref()
            .is_some_and(|a| crate::payout::check(a, &state.config.mode).is_err());
        facts.payout = match (s.active.is_some(), s.effective_at) {
            (_, Some(at)) if s.pending.is_some() => Payout::ChangePending(at),
            (true, _) if invalid => Payout::Invalid,
            (true, _) => Payout::Set,
            (false, _) => Payout::NotSet,
        };
    }
    facts.server_version = crate::VERSION.to_string();
    facts.plugin_seen = snap.plugin_seen;
    // An automatic sweep is upcoming if a payment arrived recently (within two sweep
    // intervals plus a minute, so the sweep timer has not had time to run yet) or if
    // coins are currently renewing in an Ark round before sweeping.
    let sweep_grace_secs = (state.config.settlement_interval_secs as i64)
        .saturating_mul(2)
        .saturating_add(60);
    let payment_recent = snap
        .newest_payment_at
        .is_some_and(|at| now.saturating_sub(at) <= sweep_grace_secs);
    let renewing = wallet
        .get("in_round_sats")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        > 0
        || snap.counters["renewals_waiting"].as_i64().unwrap_or(0) > 0;
    facts.sweep_upcoming = payment_recent || renewing;
    let checks = crate::health_checks::build(&facts);

    Ok(Json(json!({
        "checks": checks,
        "mode": state.config.mode,
        "version": crate::VERSION,
        "counters": snap.counters,
        "recent_settlements": snap.recent_settlements,
        "wallet": wallet,
        // Dollars per bitcoin, for showing "(about $0.40)" next to sats; null when no price is known.
        "usd_per_btc": usd_per_btc,
        // The money Home shows next to sats: {code, source ("chosen", "shop" or "default"),
        // per_btc (null when no recent price: then only sats), choices}. Display only.
        "display_currency": snap.display,
        // The shop's optional logo and button colour, shown on checkout and admin screens.
        "brand": snap.brand,
        // Whether an automatic transfer has somewhere to go (Home explains a wait only then).
        "payout_set": payout_set,
        // Seconds since the price was last refreshed; null = never yet.
        "price_age_secs": state.rates.newest_age_secs(),
        // Which of the five price sources answered last time.
        "price_sources": state.rates.usd_sources(),
        "price_sources_total": crate::rates::default_sources().len(),
    })))
}

#[cfg(test)]
mod txid_link_tests {
    #[test]
    fn only_a_plain_transaction_id_is_passed_on_for_the_link() {
        let id = "ab".repeat(32);
        let ok = format!(r#"{{"offboard_txid":"{id}","movement_id":7}}"#);
        assert_eq!(super::offboard_txid(Some(&ok)), Some(id.clone()));
        let upper = format!(r#"{{"offboard_txid":"{}"}}"#, id.to_uppercase());
        assert_eq!(super::offboard_txid(Some(&upper)), Some(id));
        for bad in [
            r#"{"offboard_txid":"short"}"#,
            r#"{"offboard_txid":"javascript:alert(1)"}"#,
            r#"{"vtxos":["a"]}"#,
            "not json",
        ] {
            assert_eq!(super::offboard_txid(Some(bad)), None, "{bad}");
        }
        assert_eq!(super::offboard_txid(None), None);
    }
}

#[cfg(test)]
mod withdrawal_banner_tests {
    use super::*;

    fn row(kind: &str, status: &str) -> Value {
        json!({ "kind": kind, "status": status })
    }

    #[test]
    fn a_failed_renewal_is_not_a_failed_withdrawal() {
        // Newest first, as the status query returns them.
        let rows = vec![row("renew", "failed"), row("sweep_ark", "broadcast")];
        assert!(!last_withdrawal_failed(&rows));
        assert!(!last_withdrawal_failed(&[row("renew", "failed")]));
        assert!(!last_withdrawal_failed(&[row("consolidate", "failed")]));
    }

    #[test]
    fn a_failed_withdrawal_still_warns_until_a_later_one_works() {
        assert!(last_withdrawal_failed(&[
            row("renew", "renewed"),
            row("sweep_ark", "failed"),
            row("sweep_ark", "broadcast"),
        ]));
        assert!(last_withdrawal_failed(&[row("sweep_refused", "failed")]));
        assert!(!last_withdrawal_failed(&[
            row("sweep_ark", "broadcast"),
            row("sweep_ark", "failed"),
        ]));
        assert!(!last_withdrawal_failed(&[]));
    }
}

#[cfg(test)]
mod status_snapshot_tests {
    use super::*;

    #[tokio::test]
    async fn single_db_snapshot_collects_counters_payments_and_settings() {
        let db = crate::db::Db::open(":memory:").unwrap();
        let rates = crate::rates::RateService::new();
        let now = 1_800_000_000_i64;

        db.call(move |conn| {
            let (store, _, _) =
                crate::store::create(conn, "Snapshot Shop", Some("https://shop.example/hook"))?;
            conn.execute(
                "INSERT INTO invoices (id, store_id, status, amount_sats, ark_address, onchain_address, expires_at, created_at)
                 VALUES ('inv_1', ?1, 'paid', 120000, 'tark1a', 'tb1a', ?2, ?2),
                        ('inv_2', ?1, 'pending', 5000, 'tark1b', 'tb1b', ?2, ?2)",
                params![store.id, now - 60],
            )?;
            conn.execute(
                "INSERT INTO payments (id, invoice_id, rail, amount_sats, detected_at)
                 VALUES ('p1', 'inv_1', 'ark', 70000, ?1),
                        ('p2', 'inv_1', 'ark', 50000, ?2)",
                params![now - 120, now - 30],
            )?;
            conn.execute(
                "INSERT INTO audit_log (id, store_id, action, created_at)
                 VALUES ('a1', ?1, 'admin.backup_downloaded', ?2)",
                params![store.id, now - 3600],
            )?;
            crate::settings::set(conn, crate::shop_plugin::KEY, "0.3.5-rc1")?;
            Ok(())
        })
        .await
        .unwrap();

        let snap = db
            .call(move |conn| read_status_snapshot(conn, &rates, None, "test", now))
            .await
            .unwrap();

        assert_eq!(snap.counters["invoices_pending"], 1);
        assert_eq!(snap.counters["received_sats_total"], 120_000);
        assert_eq!(snap.counters["payments_counted"], 2);
        assert_eq!(snap.counters["milestone_sats"], 100_000);
        assert_eq!(snap.newest_payment_at, Some(now - 30));
        assert_eq!(snap.backup_downloaded_at, Some(now - 3600));
        assert!(snap.webhook_configured);
        assert_eq!(snap.plugin_seen.as_deref(), Some("0.3.5-rc1"));
        assert_eq!(snap.display["code"], "USD");
    }
}
