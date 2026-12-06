//! The shop's own look on the checkout page (see `crate::brand`).
//!
//! * `GET  /brand/logo` — the logo, for the checkout page (public; 404 when there is none)
//! * `GET  /admin/brand` — what is set
//! * `POST /admin/brand/logo` — the picture's bytes as the body (PNG, JPEG or WebP, at most 500 KB)
//! * `POST /admin/brand/logo/remove` — back to no logo
//! * `POST /admin/brand/accent` — `{"accent": "#1a7f5a"}`, or `null` for the standard orange

use axum::body::Bytes;
use axum::extract::State;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::Value;

use crate::brand;
use crate::error::AppError;
use crate::routes::admin_session::require_session;
use crate::routes::AppState;

pub async fn logo(State(state): State<AppState>) -> Result<Response, AppError> {
    let (ty, bytes) = state
        .db
        .call(|c| brand::logo(c))
        .await?
        .ok_or(AppError::NotFound)?;
    // The address carries the picture's fingerprint, so it can be kept for a day.
    Ok((
        [(CONTENT_TYPE, ty), (CACHE_CONTROL, "public, max-age=86400")],
        bytes,
    )
        .into_response())
}

pub async fn get(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, AppError> {
    require_session(&state, &headers).await?;
    Ok(Json(state.db.call(|c| brand::admin_view(c)).await?))
}

pub async fn set_logo(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, AppError> {
    require_session(&state, &headers).await?;
    brand::check_logo(&body)?;
    Ok(Json(
        state
            .db
            .call(move |c| {
                brand::set_logo(c, &body)?;
                brand::admin_view(c)
            })
            .await?,
    ))
}

pub async fn remove_logo(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, AppError> {
    require_session(&state, &headers).await?;
    Ok(Json(
        state
            .db
            .call(|c| {
                brand::clear_logo(c)?;
                brand::admin_view(c)
            })
            .await?,
    ))
}

#[derive(Deserialize)]
pub struct AccentRequest {
    pub accent: Option<String>,
}

pub async fn set_accent(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<AccentRequest>,
) -> Result<Json<Value>, AppError> {
    require_session(&state, &headers).await?;
    Ok(Json(
        state
            .db
            .call(move |c| {
                brand::set_accent(c, req.accent.as_deref())?;
                brand::admin_view(c)
            })
            .await?,
    ))
}
