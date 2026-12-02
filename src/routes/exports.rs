//! `GET /api/v1/admin/exports/…` — the accounting files (see `crate::accounting`).
//! Signed-in session (or the admin token), read only. The older CSV downloads
//! (`/api/v1/invoices.csv`, `/api/v1/admin/settlements.csv`) are unchanged.

use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;
use rusqlite::params;
use serde_json::{json, Value};

use crate::accounting::{self, DateStyle, Line, RatePoint};
use crate::error::AppError;
use crate::routes::AppState;

#[derive(Debug, Default, serde::Deserialize)]
pub struct ExportQuery {
    /// The currency the amounts are in (for example `USD`).
    pub currency: Option<String>,
    /// `iso` (default), `us` or `intl`.
    pub dates: Option<String>,
    /// Minutes east of UTC of the owner's own clock (the page sends it).
    pub tz: Option<i64>,
    /// First and last day to include, `YYYY-MM-DD`, in the owner's time.
    pub from: Option<String>,
    pub to: Option<String>,
}

/// What the files are made from: the payments, the transfers to the owner's own
/// wallet that went out, and every bitcoin price on record (to estimate a value for
/// a payment that was not priced in the chosen currency).
struct Loaded {
    lines: Vec<Line>,
    transfers: Vec<(i64, i64)>,
    points: Vec<RatePoint>,
}

async fn load(state: &AppState) -> Result<Loaded, AppError> {
    state
        .db
        .call(|conn| {
            let mut stmt = conn.prepare(
                "SELECT * FROM invoices WHERE paid_sats > 0 ORDER BY created_at ASC, id LIMIT ?1",
            )?;
            let invoices = stmt
                .query_map(
                    params![crate::invoice::EXPORT_MAX_ROWS],
                    crate::invoice::row_to_invoice,
                )?
                .collect::<Result<Vec<_>, _>>()?;
            let mut stmt = conn.prepare(
                "SELECT id, invoice_number, customer_name FROM invoices
                 WHERE invoice_number IS NOT NULL OR customer_name IS NOT NULL",
            )?;
            let labels = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        (
                            r.get::<_, Option<String>>(1)?,
                            r.get::<_, Option<String>>(2)?,
                        ),
                    ))
                })?
                .collect::<Result<std::collections::HashMap<_, _>, _>>()?;
            let mut stmt = conn.prepare(
                "SELECT created_at, amount_sats FROM settlements
                 WHERE kind LIKE 'sweep%' AND status IN ('broadcast', 'done', 'confirmed')
                 ORDER BY created_at ASC",
            )?;
            let transfers = stmt
                .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            // Every price on record, from any invoice (paid or not) and any
            // transfer: when it was quoted, the currency, and the price per bitcoin.
            let mut points = Vec::new();
            let mut stmt = conn.prepare(
                "SELECT COALESCE(rate_locked_at, created_at), fiat_currency, rate FROM invoices
                 WHERE rate IS NOT NULL AND fiat_currency IS NOT NULL
                 ORDER BY COALESCE(rate_locked_at, created_at) ASC, id LIMIT ?1",
            )?;
            let rows = stmt
                .query_map(params![crate::invoice::EXPORT_MAX_ROWS], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            for (at, currency, rate) in rows {
                points.extend(RatePoint::from_text(at, &currency, &rate));
            }
            let mut stmt = conn.prepare(
                "SELECT created_at, fiat_currency, rate FROM settlements
                 WHERE rate IS NOT NULL AND fiat_currency IS NOT NULL
                 ORDER BY created_at ASC, id LIMIT ?1",
            )?;
            let rows = stmt
                .query_map(params![crate::invoice::EXPORT_MAX_ROWS], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            for (at, currency, rate) in rows {
                points.extend(RatePoint::from_text(at, &currency, &rate));
            }
            let lines = accounting::lines(&invoices, &labels);
            let points = accounting::merged_points(&lines, &points);
            Ok(Loaded {
                lines,
                transfers,
                points,
            })
        })
        .await
}

fn valid_day(s: &Option<String>) -> Result<Option<&str>, AppError> {
    match s.as_deref().filter(|d| !d.is_empty()) {
        None => Ok(None),
        Some(d) if chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").is_ok() => Ok(Some(d)),
        Some(_) => Err(AppError::BadRequest(
            "dates must look like 2026-11-28".into(),
        )),
    }
}

fn currency_of(q: &ExportQuery, lines: &[Line]) -> Result<String, AppError> {
    let c = q
        .currency
        .clone()
        .filter(|c| !c.trim().is_empty())
        .or_else(|| {
            accounting::currencies(lines)
                .first()
                .map(|(c, _)| c.clone())
        })
        .unwrap_or_else(|| "USD".to_string())
        .trim()
        .to_ascii_uppercase();
    if c.len() != 3 || !c.bytes().all(|b| b.is_ascii_uppercase()) {
        return Err(AppError::BadRequest(
            "the currency must be a three-letter code like USD".into(),
        ));
    }
    Ok(c)
}

/// `GET /api/v1/admin/exports/summary` — what the files will hold: the currencies
/// to choose from (the ones payments were priced in, most used first, and USD), how
/// many payments each would have to estimate or leave out, and how many have no
/// price kept.
pub async fn summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, AppError> {
    super::admin::authorize(&state, &headers).await?;
    let Loaded { lines, points, .. } = load(&state).await?;
    let without_price = lines.iter().filter(|l| l.value_cents.is_none()).count();
    let mut menu = accounting::currencies(&lines);
    if !menu.iter().any(|(c, _)| c == "USD") {
        menu.push(("USD".to_string(), 0));
    }
    let currencies: Vec<Value> = menu
        .into_iter()
        .map(|(c, n)| {
            let (estimated, not_valued) = accounting::estimate_counts(&lines, &points, &c);
            json!({
                "code": c,
                "payments": n,
                "estimated": estimated,
                "not_valued": not_valued,
            })
        })
        .collect();
    Ok(Json(json!({
        "payments": lines.len(),
        "currencies": currencies,
        "without_price": without_price,
    })))
}

/// `GET /api/v1/admin/exports/{kind}` with kind `quickbooks.csv`, `xero.csv` or `monthly.csv`.
pub async fn file(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(kind): Path<String>,
    Query(q): Query<ExportQuery>,
) -> Result<Response, AppError> {
    use axum::http::header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE};
    super::admin::authorize(&state, &headers).await?;
    let (from, to) = (valid_day(&q.from)?, valid_day(&q.to)?);
    let tz = q.tz.unwrap_or(0).clamp(-14 * 60, 14 * 60);
    let style = DateStyle::parse(q.dates.as_deref());
    let Loaded {
        lines: all,
        transfers,
        points,
    } = load(&state).await?;
    let currency = currency_of(&q, &all)?;
    let lines: Vec<Line> = all
        .into_iter()
        .filter(|l| accounting::in_range(l, tz, from, to))
        .collect();
    let (csv, name, made) = match kind.as_str() {
        "quickbooks.csv" => {
            let m = accounting::quickbooks(&lines, &points, &currency, tz, style);
            (m.csv.clone(), "ebp-quickbooks", Some(m))
        }
        "xero.csv" => {
            let m = accounting::xero(&lines, &points, &currency, tz, style);
            (m.csv.clone(), "ebp-xero", Some(m))
        }
        "monthly.csv" => {
            let transfers: Vec<(i64, i64)> = transfers
                .into_iter()
                .filter(|(at, _)| {
                    let day = accounting::fmt_date(*at, tz, DateStyle::Iso);
                    from.is_none_or(|f| day.as_str() >= f) && to.is_none_or(|t| day.as_str() <= t)
                })
                .collect();
            (
                accounting::monthly(&lines, &points, &transfers, &currency, tz),
                "ebp-monthly-statement",
                None,
            )
        }
        _ => return Err(AppError::NotFound),
    };
    let disposition = format!(
        "attachment; filename=\"{name}-{}.csv\"",
        currency.to_ascii_lowercase()
    );
    let mut resp = (
        [
            (CONTENT_TYPE, "text/csv; charset=utf-8".to_string()),
            (CONTENT_DISPOSITION, disposition),
            (CACHE_CONTROL, "no-store".to_string()),
        ],
        csv,
    )
        .into_response();
    if let Some(m) = made {
        // How many are estimates, and how many have no value, so the page can say so.
        let h = resp.headers_mut();
        for (k, v) in [
            ("x-ebp-included", m.included),
            ("x-ebp-estimated", m.estimated),
            ("x-ebp-without-price", m.without_price),
        ] {
            if let Ok(v) = axum::http::HeaderValue::from_str(&v.to_string()) {
                h.insert(k, v);
            }
        }
    }
    Ok(resp)
}
