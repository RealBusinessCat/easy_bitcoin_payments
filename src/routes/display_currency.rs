//! `POST /admin/display-currency` — `{"currency": "EUR"}` to choose the money Home shows
//! next to sats, or `{"currency": null}` to go back to the automatic choice (the shop's usual
//! currency, else USD). Display only: prices, orders and bookkeeping files are unchanged.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::Json;
use serde::Deserialize;
use serde_json::Value;

use crate::error::AppError;
use crate::routes::admin_session::require_session;
use crate::routes::AppState;

#[derive(Deserialize)]
pub struct DisplayCurrencyRequest {
    pub currency: Option<String>,
}

pub async fn set(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<DisplayCurrencyRequest>,
) -> Result<Json<Value>, AppError> {
    require_session(&state, &headers).await?;
    let rates = state.rates.clone();
    Ok(Json(
        state
            .db
            .call(move |c| {
                crate::display_currency::set(c, req.currency.as_deref())?;
                crate::display_currency::view(c, &rates)
            })
            .await?,
    ))
}
