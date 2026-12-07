//! Public checkout routes (unauthenticated). The checkout offers two ways to
//! pay: Lightning (the default) and Ark. EBP takes no regular (on-chain)
//! Bitcoin payments and shows no combined "one code" link.

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, HeaderValue},
    response::Response,
    Json,
};
use rusqlite::OptionalExtension;

use crate::{
    error::AppError,
    invoice,
    routes::{
        page_assets::{etag_header, StaticAsset},
        AppState,
    },
};

macro_rules! checkout_asset {
    ($name:ident, $ct:expr, $cc:expr, $bytes:expr) => {
        static $name: StaticAsset = {
            const BODY: &[u8] = $bytes;
            fn etag() -> HeaderValue {
                etag_header(BODY)
            }
            StaticAsset::new($ct, $cc, BODY, etag)
        };
    };
}

const PNG: &str = "image/png";
const MASCOT_CACHE: &str = "public, max-age=86400";

checkout_asset!(
    QR_JS,
    "application/javascript; charset=utf-8",
    "public, max-age=3600",
    include_bytes!("../../assets/qr.js")
);
checkout_asset!(
    CHECKOUT_HTML,
    "text/html; charset=utf-8",
    "no-cache",
    include_bytes!("../../assets/checkout.html")
);
checkout_asset!(
    MASCOT_SIR_BODY,
    PNG,
    MASCOT_CACHE,
    include_bytes!("../../assets/mascot/sir-body.png")
);
checkout_asset!(
    MASCOT_SIR_ARM,
    PNG,
    MASCOT_CACHE,
    include_bytes!("../../assets/mascot/sir-arm.png")
);
checkout_asset!(
    MASCOT_UFO_TOP,
    PNG,
    MASCOT_CACHE,
    include_bytes!("../../assets/mascot/ufo-top.png")
);
checkout_asset!(
    MASCOT_UFO_BEAM,
    PNG,
    MASCOT_CACHE,
    include_bytes!("../../assets/mascot/ufo-beam.png")
);
checkout_asset!(
    MASCOT_FANCY_BODY,
    PNG,
    MASCOT_CACHE,
    include_bytes!("../../assets/mascot/fancy-body.png")
);
checkout_asset!(
    MASCOT_FANCY_HAT,
    PNG,
    MASCOT_CACHE,
    include_bytes!("../../assets/mascot/fancy-hat.png")
);
checkout_asset!(
    MASCOT_ACRO,
    PNG,
    MASCOT_CACHE,
    include_bytes!("../../assets/mascot/acro.png")
);
checkout_asset!(
    MASCOT_SURFER,
    PNG,
    MASCOT_CACHE,
    include_bytes!("../../assets/mascot/surfer.png")
);
checkout_asset!(
    MASCOT_LIFTER,
    PNG,
    MASCOT_CACHE,
    include_bytes!("../../assets/mascot/lifter.png")
);
checkout_asset!(
    MASCOT_DJ,
    PNG,
    MASCOT_CACHE,
    include_bytes!("../../assets/mascot/dj.png")
);
checkout_asset!(
    MASCOT_COZY,
    PNG,
    MASCOT_CACHE,
    include_bytes!("../../assets/mascot/cozy.png")
);
checkout_asset!(
    MASCOT_DRUMS,
    PNG,
    MASCOT_CACHE,
    include_bytes!("../../assets/mascot/drums.png")
);
checkout_asset!(
    MASCOT_PLANET,
    PNG,
    MASCOT_CACHE,
    include_bytes!("../../assets/mascot/planet.png")
);

/// The vendored QR generator (`assets/qr.js`), served same-origin so the
/// page CSP (`script-src 'self'`) holds without a CDN. Public, cacheable.
pub async fn qr_js(headers: HeaderMap) -> Response {
    QR_JS.respond(&headers)
}

/// The success-screen mascot art (`assets/mascot/*.png`). The pictures are compiled into the
/// program and served from this fixed list only: there is deliberately no way to add, replace or
/// upload an image while the server runs, and any other name is a plain 404. GET only (the
/// router answers every other method with 405). Public, cacheable.
pub async fn mascot(Path(name): Path<String>, headers: HeaderMap) -> Result<Response, AppError> {
    let asset: &'static StaticAsset = match name.as_str() {
        "sir-body.png" => &MASCOT_SIR_BODY,
        "sir-arm.png" => &MASCOT_SIR_ARM,
        "ufo-top.png" => &MASCOT_UFO_TOP,
        "ufo-beam.png" => &MASCOT_UFO_BEAM,
        "fancy-body.png" => &MASCOT_FANCY_BODY,
        "fancy-hat.png" => &MASCOT_FANCY_HAT,
        "acro.png" => &MASCOT_ACRO,
        "surfer.png" => &MASCOT_SURFER,
        "lifter.png" => &MASCOT_LIFTER,
        "dj.png" => &MASCOT_DJ,
        "cozy.png" => &MASCOT_COZY,
        "drums.png" => &MASCOT_DRUMS,
        "planet.png" => &MASCOT_PLANET,
        _ => return Err(AppError::NotFound),
    };
    Ok(asset.respond(&headers))
}

pub async fn page(headers: HeaderMap) -> Response {
    CHECKOUT_HTML.respond(&headers)
}

/// One payload for everything the page renders once.
pub async fn invoice_json(
    Path(id): Path<String>,
    State(app): State<AppState>,
) -> Result<Json<serde_json::Value>, AppError> {
    let (inv, store_name) = app
        .db
        .call(move |c| invoice::get_public(c, &id))
        .await?
        .ok_or(AppError::NotFound)?;
    let inv_id = inv.id.clone();
    let bolt11 = app.db.call(move |c| ln_bolt11(c, &inv_id)).await?;
    let fee = serde_json::from_str::<serde_json::Value>(&inv.metadata_json)
        .ok()
        .and_then(|m| m.get("lightning_fee_estimate_sat").and_then(|v| v.as_i64()));
    let return_url = serde_json::from_str::<serde_json::Value>(&inv.metadata_json)
        .ok()
        .and_then(|m| {
            m.get("return_url")
                .and_then(|v| v.as_str().map(str::to_owned))
        })
        .filter(|u| crate::routes::invoices::valid_return_url(u));
    let usd_per_btc = app.usd_per_btc();
    let brand = app.db.call(|c| crate::brand::view(c)).await?;
    Ok(Json(serde_json::json!({
        "return_url": return_url,
        "store_name": store_name, "status": inv.status.as_str(), "amount_sats": inv.amount_sats,
        "fiat_currency": inv.fiat_currency, "fiat_amount": inv.fiat_amount,
        "ark_address": inv.ark_address, "expires_at_unix": inv.expires_at,
        "lightning": bolt11.map(|b| serde_json::json!({ "bolt11": b, "fee_estimate_sat": fee })),
        "test_mode": app.config.mode == "test",
        // For showing "(about $0.40)" next to sats; null when no price is known.
        "usd_per_btc": usd_per_btc,
        // The shop's own logo and accent colour, if the owner set them.
        "brand": brand,
    })))
}

/// What a checkout page may add to `/i/{id}/status` to be told the moment the
/// invoice changes instead of asking again every second.
#[derive(Debug, Default, serde::Deserialize)]
pub struct StatusWait {
    /// Hold the answer up to this many seconds (at most [`MAX_WAIT_SECS`]) while
    /// nothing has changed. Absent or 0: answer at once, as before.
    wait: Option<u64>,
    /// The status the page shows now (`pending`, `underpaid`, …).
    seen: Option<String>,
    /// The received sats the page shows now.
    got: Option<i64>,
}

/// The longest a status request is held open.
const MAX_WAIT_SECS: u64 = 25;
/// At most this many requests are held at once; beyond that they are answered
/// at once (the page then simply asks again a second later, as before).
const MAX_WAITERS: usize = 500;

pub(crate) static WAITERS: std::sync::LazyLock<std::sync::Arc<tokio::sync::Semaphore>> =
    std::sync::LazyLock::new(|| std::sync::Arc::new(tokio::sync::Semaphore::new(MAX_WAITERS)));

/// Does the answer still say what the page already shows?
fn unchanged(body: &serde_json::Value, q: &StatusWait) -> bool {
    q.seen.is_some()
        && q.seen.as_deref() == body["status"].as_str()
        && q.got
            .is_none_or(|g| Some(g) == body["received_sats"].as_i64())
}

/// The invoice's status for the checkout page. Asked with `?wait=25&seen=pending&got=0`
/// it is held until the invoice changes (a payment is credited: see
/// [`crate::wake::invoice_changed`]) or the wait runs out, so the page hears about a
/// payment at once. Without `wait` it answers at once (older pages poll ~1/s).
pub async fn status(
    Path(id): Path<String>,
    Query(q): Query<StatusWait>,
    State(app): State<AppState>,
) -> Result<Json<serde_json::Value>, AppError> {
    // Listen before the first read, so a change in between is not missed.
    let mut changes = crate::wake::invoices();
    let mut stopping = crate::wake::shutdown();
    let mut body = status_body(&app, id.clone()).await?;
    let mut wait = q.wait.unwrap_or(0).min(MAX_WAIT_SECS);
    // Answer just after the invoice (or its top-up window) runs out, so the page
    // shows "expired" on time rather than at the end of the wait.
    let now = crate::util::now_unix();
    for key in ["expires_at_unix", "topup_closes_at_unix"] {
        if let Some(t) = body[key].as_i64().filter(|t| *t >= now) {
            wait = wait.min(u64::try_from(t - now + 1).unwrap_or(1));
        }
    }
    if wait == 0 || !unchanged(&body, &q) || *stopping.borrow() {
        return Ok(Json(body));
    }
    let Ok(_slot) = WAITERS.clone().try_acquire_owned() else {
        return Ok(Json(body));
    };
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(wait);
    loop {
        tokio::select! {
            changed = tokio::time::timeout_at(deadline, changes.changed()) => {
                body = status_body(&app, id.clone()).await?;
                // Timed out, or some invoice changed and it is this one: answer.
                if !matches!(changed, Ok(Ok(()))) || !unchanged(&body, &q) {
                    break;
                }
            }
            _ = stopping.changed() => break,
        }
    }
    Ok(Json(body))
}

async fn status_body(app: &AppState, id: String) -> Result<serde_json::Value, AppError> {
    let inv = app
        .db
        .call(move |c| invoice::expire_if_due(c, &id))
        .await?
        .ok_or(AppError::NotFound)?;
    // Part-paid invoices: how much has arrived, how much is still missing and
    // whether a top-up is still accepted, so the page can say so honestly.
    // Additive: older pages ignore these fields.
    let underpaid = inv.status == crate::models::InvoiceStatus::Underpaid;
    let topup_closes_at = if underpaid {
        let inv_for_window = inv.clone();
        app.db
            .call(move |c| invoice::topup_closes_at(c, &inv_for_window))
            .await?
    } else {
        None
    };
    let now = crate::util::now_unix();
    Ok(serde_json::json!({
        "status": inv.status.as_str(),
        "amount_sats": inv.amount_sats,
        "received_sats": inv.paid_sats,
        "remaining_sats": underpaid.then(|| (inv.amount_sats - inv.paid_sats).max(0)),
        "topup_window_open": underpaid.then(|| topup_closes_at.is_some_and(|t| now <= t)),
        "topup_closes_at_unix": topup_closes_at,
        "expires_at_unix": inv.expires_at,
    }))
}

/// The BOLT11 issued for this invoice, if any. (The Byte Store correlates
/// LN payments by payment_hash, and barkd's history metadata carries ours
/// too — a future option for LN-native attribution. No change now: EBP
/// attributes by till-issued addresses/VTXOs.)
fn ln_bolt11(conn: &rusqlite::Connection, invoice_id: &str) -> Result<Option<String>, AppError> {
    conn.query_row(
        "SELECT bolt11 FROM ln_invoices WHERE invoice_id = ?1",
        [invoice_id],
        |r| r.get(0),
    )
    .optional()
    .map_err(Into::into)
}
