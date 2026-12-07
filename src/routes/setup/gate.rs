//! First-run security boundary for the setup wizard and gated payment routes.
//!
//! - [`setup_gate`] / [`gate_response`]: closes invoice and checkout routes
//!   with `503 SetupIncomplete` until the first-run wizard completes.
//! - [`setup_token_guard`]: refuses non-GET wizard requests over plain HTTP on
//!   non-loopback hosts, and requires the constant-time-matched
//!   `X-EBP-Setup-Token` header whenever `config.setup_token` is set.

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;

use crate::routes::AppState;
use crate::settings;

/// The canonical setup gate: `503 SetupIncomplete` until the wizard
/// completes. Wire as middleware over the invoice and checkout routes:
///
/// ```ignore
/// use axum::middleware;
/// let gated = Router::new()
///     .route("/api/v1/invoices", post(invoices::create).get(invoices::list))
///     // ...
///     .layer(middleware::from_fn_with_state(state.clone(), setup::setup_gate));
/// ```
pub async fn setup_gate(
    State(state): State<AppState>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if let Some(response) = gate_response(&state).await {
        return response;
    }
    next.run(request).await
}

/// Setup-token guard for the wizard router (beta hardening).
///
/// Active only when `config.setup_token` is set. GET requests (the wizard
/// page, `/setup/status`) pass; every other method needs the matching
/// `X-EBP-Setup-Token` header, compared in constant time. Without this, the
/// wizard is open to anyone who can reach an unfinished instance.
pub async fn setup_token_guard(
    State(state): State<AppState>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    // Plain HTTP on a public address would expose the setup code, API keys
    // and recovery words to anyone on the path: refuse every setup write.
    if request.method() != axum::http::Method::GET && !state.config.setup_transport_ok() {
        let body = serde_json::json!({
            "error": "https_required",
            "message": "Setup needs a secure (https://) address. Deploy with a host that \
                        provides HTTPS and set your public address to it, or open the setup \
                        page on the server itself (http://localhost:8080).",
        });
        return (StatusCode::FORBIDDEN, Json(body)).into_response();
    }
    if let Some(expected) = state.config.setup_token.as_deref() {
        if request.method() != axum::http::Method::GET {
            let supplied = request
                .headers()
                .get("x-ebp-setup-token")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            let matches = if state.config.setup_token_generated {
                crate::auth::ct_eq(
                    &crate::auth::normalize_setup_code(expected),
                    &crate::auth::normalize_setup_code(supplied),
                )
            } else {
                crate::auth::ct_eq(expected, supplied)
            };
            if !matches {
                let body = serde_json::json!({
                    "error": "setup_token_required",
                    "message": "A setup code is needed. It is shown on the screen where you \
                                started the server (or is your EBP_SETUP_TOKEN). Send it in the \
                                X-EBP-Setup-Token header.",
                });
                return (StatusCode::UNAUTHORIZED, Json(body)).into_response();
            }
        }
    }
    next.run(request).await
}

/// The gate as a helper: `Some(503 response)` while setup is incomplete,
/// `None` when setup is complete. Also usable directly inside handlers:
/// `if let Some(response) = gate_response(&state).await { return Ok(response); }`.
pub async fn gate_response(state: &AppState) -> Option<Response> {
    let complete = state
        .db
        .call(|conn| settings::get_bool(conn, "setup_complete"))
        .await
        .unwrap_or(false);
    if complete {
        return None;
    }
    Some(setup_incomplete_response())
}

/// The 503 body every gated route returns while setup is incomplete.
pub fn setup_incomplete_response() -> Response {
    let body = serde_json::json!({
        "error": "SetupIncomplete",
        "message": "Setup is not finished. Complete the first-run wizard; invoice and checkout \
                    endpoints stay closed until then.",
        "setup_url": "/setup",
    });
    (StatusCode::SERVICE_UNAVAILABLE, Json(body)).into_response()
}
