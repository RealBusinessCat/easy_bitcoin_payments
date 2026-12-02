//! `GET /api/v1/admin/doctor` — the doctor report (see `crate::doctor`) as plain
//! text. Signed-in session (or the admin token), read only. Nothing is sent
//! anywhere: the page shows the text and the owner copies it if they want.

use std::sync::atomic::Ordering;

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;

use crate::doctor::{self, Extra};
use crate::error::AppError;
use crate::routes::AppState;
use crate::util::{now_unix, to_rfc3339};

pub async fn report(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
    // Only the signed-in owner (or the admin token) may read this report. Checked
    // here on its own, so the rule does not depend on what `status` does.
    super::admin::authorize(&state, &headers).await?;
    // The same facts as Home.
    let Json(status) = super::admin::status(State(state.clone()), headers).await?;
    let cfg = &state.config;
    let now = now_unix();

    let (database, settings) = state
        .db
        .call(|conn| {
            let count = |sql: &str| -> Result<i64, AppError> {
                Ok(conn.query_row(sql, [], |r| r.get::<_, i64>(0))?)
            };
            let schema: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
            let database = vec![
                ("Database version".to_string(), schema.to_string()),
                ("Invoices".to_string(), count("SELECT COUNT(*) FROM invoices")?.to_string()),
                ("Invoices paid".to_string(), count("SELECT COUNT(*) FROM invoices WHERE paid_sats > 0")?.to_string()),
                ("Payments recorded".to_string(), count("SELECT COUNT(*) FROM payments")?.to_string()),
                ("Transfers and upkeep".to_string(), count("SELECT COUNT(*) FROM settlements")?.to_string()),
            ];
            let get = |k: &str| crate::settings::get(conn, k).ok().flatten();
            let yes = |b: bool| if b { "yes" } else { "no" }.to_string();
            let settings = vec![
                ("Payout address set".to_string(), yes(get(crate::payout::KEY_ACTIVE).is_some_and(|v| !v.is_empty()))),
                ("Payout change waiting".to_string(), yes(get(crate::payout::KEY_PENDING).is_some_and(|v| !v.is_empty()))),
                ("Invoices tab turned on".to_string(), yes(crate::manual_invoice::is_enabled(conn).unwrap_or(false))),
                ("Own address (in testing) turned on".to_string(), yes(crate::own_domain::is_enabled(conn).unwrap_or(false))),
                ("Shop plugin version".to_string(), get(crate::shop_plugin::KEY).unwrap_or_else(|| "not seen yet".into())),
                ("Shop notification address set".to_string(), yes(count("SELECT COUNT(*) FROM stores WHERE webhook_url IS NOT NULL AND webhook_url <> ''")? > 0)),
                ("Update helper installed".to_string(), yes(crate::updates::helper_installed().is_some())),
                ("Address helper installed".to_string(), yes(crate::own_domain::helper_installed())),
            ];
            Ok((database, settings))
        })
        .await?;

    let last_tick = crate::watcher::LAST_TICK_UNIX.load(Ordering::Relaxed);
    let last_answer = crate::wallet::notifications::LAST_ANSWER_UNIX.load(Ordering::Relaxed);
    let failures = crate::wallet::notifications::FAILURES_IN_A_ROW.load(Ordering::Relaxed);
    let notifications = match (last_answer, failures) {
        (0, 0) => "not started yet".to_string(),
        (_, 0) => format!("working (last answer {} seconds ago)", now - last_answer),
        (_, n) => format!(
            "not answering ({n} tries in a row failed; payments are still found every few seconds)"
        ),
    };
    let barkd_local = cfg.barkd_url.contains("://localhost")
        || cfg.barkd_url.contains("://127.0.0.1")
        || cfg.barkd_url.contains("://barkd");
    let extra = Extra {
        generated_at: to_rfc3339(now),
        barkd_url_is_local: barkd_local,
        https: cfg.public_base_url.starts_with("https://"),
        config: vec![
            (
                "Payment check every".into(),
                format!("{} seconds", cfg.watcher_interval_secs),
            ),
            (
                "Payout change waiting period".into(),
                if cfg.payout_delay_is_floored() {
                    format!(
                        "{} seconds (the server setting asks for {}; a real-money server never waits under 24 hours)",
                        cfg.payout_delay_secs(),
                        cfg.payout_change_delay_secs
                    )
                } else {
                    format!("{} seconds", cfg.payout_delay_secs())
                },
            ),
            (
                "Transfer check every".into(),
                format!("{} seconds", cfg.settlement_interval_secs),
            ),
            (
                "Renew coins this early".into(),
                format!("{} seconds", cfg.renewal_lead_time_secs),
            ),
            (
                "Lightning payments".into(),
                if cfg.lightning_receive_enabled {
                    "on"
                } else {
                    "off"
                }
                .into(),
            ),
            (
                "Payment requests last".into(),
                format!("{} minutes", cfg.default_expiry_minutes),
            ),
            (
                "Largest payment".into(),
                format!("{} sats", cfg.max_invoice_sats),
            ),
            (
                "On-chain transfer fee limit".into(),
                format!("{} sat/vB", cfg.onchain_sweep_max_fee_sat_vb),
            ),
            (
                "Behind a web server that forwards addresses".into(),
                if cfg.trust_proxy_headers { "yes" } else { "no" }.into(),
            ),
            (
                "Wallet program managed by EBP".into(),
                if cfg.managed_barkd { "yes" } else { "no" }.into(),
            ),
            (
                "Update check".into(),
                if cfg.update_check { "on" } else { "off" }.into(),
            ),
        ],
        settings,
        watcher_last_check_secs_ago: (last_tick > 0).then(|| now - last_tick),
        notifications,
        database,
    };
    let mut hosts: Vec<String> = cfg.public_aliases.clone();
    if let Some(h) = cfg.public_base_url.split("://").nth(1) {
        hosts.push(h.split('/').next().unwrap_or(h).to_string());
    }
    let text = doctor::render(&status, &extra, &hosts);
    Ok((
        [
            (CONTENT_TYPE, "text/plain; charset=utf-8"),
            (CACHE_CONTROL, "no-store"),
        ],
        text,
    )
        .into_response())
}
