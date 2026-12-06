pub mod admin;
pub mod admin_session;
pub mod alerts;
pub mod backup;
pub mod brand;
pub mod checkout;
pub mod checkout_rails;
pub mod dashboard;
pub mod deliveries;
pub mod display_currency;
pub mod doctor;
pub mod exit;
pub mod exports;
pub mod health;
pub mod invoices;
pub mod manual_invoices;
pub mod own_domain;
pub mod page_assets;
pub mod passkeys;
pub mod payout;
pub mod reconcile;
pub mod setup;
pub mod shopkey;
pub mod stores;
pub mod twofa;
pub mod unmatched;
pub mod update_helper;

use std::sync::Arc;

use axum::extract::DefaultBodyLimit;
use axum::routing::{get, post};
use axum::Router;
use tower_http::trace::TraceLayer;

use crate::config::Config;
use crate::db::Db;
use crate::rates::RateService;
use crate::wallet::WalletAdapter;
use crate::webhook::WebhookEmitter;

#[derive(Clone)]
pub struct AppState {
    pub db: Db,
    pub config: Arc<Config>,
    /// The stored Bitcoin price (refreshed in the background; reading it never waits).
    pub rates: Arc<RateService>,
    pub wallet: Arc<dyn WalletAdapter>,
    pub webhooks: Arc<WebhookEmitter>,
}

impl AppState {
    /// Dollars per bitcoin for "(about $0.40)" labels, or `None` when no price is known.
    pub fn usd_per_btc(&self) -> Option<f64> {
        self.rates.usd_per_btc()
    }
}

/// Is this request carrying a live admin session cookie?
async fn has_session(state: &AppState, headers: &axum::http::HeaderMap) -> bool {
    let Some(token) = crate::admin_auth::token_from_headers(
        headers,
        crate::admin_auth::is_secure(&state.config.public_base_url),
    ) else {
        return false;
    };
    state
        .db
        .call(move |c| crate::admin_auth::lookup_session(c, &token))
        .await
        .ok()
        .flatten()
        .is_some()
}

/// The overall cap on the sign-in style routes (it does not depend on
/// trusting any client address). A signed-in owner is never counted against
/// it: otherwise a few machines sending junk sign-ins could keep the owner
/// from changing the payout address or downloading a backup during an
/// attack. CPU is protected separately (two slow password checks at once).
async fn overall_brake(
    axum::extract::State((state, limiter)): axum::extract::State<(
        AppState,
        Arc<crate::ratelimit::RateLimiter>,
    )>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let headers = request.headers().clone();
    if has_session(&state, &headers).await || limiter.allow("global", crate::util::now_unix()) {
        next.run(request).await
    } else {
        (
            axum::http::StatusCode::TOO_MANY_REQUESTS,
            [(axum::http::header::RETRY_AFTER, "60")],
            "rate limit exceeded",
        )
            .into_response()
    }
}

/// Session and CSRF check BEFORE the request body is read. For routes that
/// accept a large upload: without this, anyone could make the server hold
/// hundreds of megabytes in memory just by sending them, signed in or not.
async fn signed_in_only(
    axum::extract::State(state): axum::extract::State<AppState>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let headers = request.headers().clone();
    match admin_session::require_session(&state, &headers).await {
        Ok(_) => next.run(request).await,
        Err(err) => err.into_response(),
    }
}

pub fn router(state: AppState) -> Router {
    use axum::middleware;

    // Setup wizard: reachable while setup is incomplete (the wizard guards
    // itself; see setup::ensure_wizard_open). Status stays readable after.
    let setup = Router::new()
        .route("/setup", get(setup::page))
        .route("/setup/status", get(setup::status))
        .route("/setup/wallet", post(setup::create_wallet))
        // The backup file is read inside the handler, after its own checks.
        .route(
            "/setup/restore-backup",
            post(setup::restore_backup).layer(DefaultBodyLimit::max(backup::MAX_CHECK_BYTES)),
        )
        .route("/setup/wallet/confirm-backup", post(setup::confirm_backup))
        .route("/setup/wallet/mnemonic", post(setup::wallet_mnemonic))
        .route("/setup/wallet/verify-backup", post(setup::verify_backup))
        .route("/setup/verify-code", post(setup::verify_code))
        .route("/setup/token", post(setup::set_token))
        .route("/setup/store", post(setup::create_store))
        .route("/setup/check-payout", post(setup::check_payout))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            setup::setup_token_guard,
        ))
        // Brute-force brake on the setup code: per-client request cap on the
        // whole wizard (60/min is far above real use and far below guessing a
        // 59-bit code).
        .layer(middleware::from_fn_with_state(
            Arc::new(crate::ratelimit::RateLimiter::new(
                60,
                state.config.trust_proxy_headers,
            )),
            crate::ratelimit::limit,
        ))
        .with_state(state.clone());

    // Public checkout routes (unauthenticated) get a per-client rate limit
    // (beta hardening; see ratelimit.rs). Merged into `gated` below so they
    // still sit behind the setup gate.
    let limiter = Arc::new(crate::ratelimit::RateLimiter::new(
        state.config.public_rate_limit_per_min,
        state.config.trust_proxy_headers,
    ));
    let public_checkout = Router::new()
        .route("/i/{id}", get(checkout::page))
        // The checkout page's own first data fetch (assets/checkout.html
        // calls /i/{id}/json before polling /status) — this route existed
        // only inside a never-merged router() until the overnight review
        // caught the 404.
        .route("/i/{id}/json", get(checkout::invoice_json))
        .route("/i/{id}/status", get(checkout::status))
        .route("/i/{id}/rails", get(checkout_rails::rails))
        // The shop's logo on the checkout page, served from here (no outside site).
        .route("/brand/logo", get(brand::logo))
        .layer(middleware::from_fn_with_state(
            limiter,
            crate::ratelimit::limit,
        ));

    // Invoice API + the rate-limited checkout routes sit behind the setup gate.
    let gated = Router::new()
        .merge(public_checkout)
        .route(
            "/api/v1/invoices",
            post(invoices::create).get(invoices::list),
        )
        .route("/api/v1/invoices.csv", get(invoices::export_csv))
        .route("/api/v1/invoices/{id}", get(invoices::get_one))
        .route("/api/v1/invoices/{id}/cancel", post(invoices::cancel))
        // The Invoices tab (owner-only, in testing; docs/dev/INVOICES.md).
        .route(
            "/api/v1/admin/invoices",
            post(manual_invoices::create).get(manual_invoices::list),
        )
        .route(
            "/api/v1/admin/invoices.csv",
            get(manual_invoices::export_csv),
        )
        .route(
            "/api/v1/admin/invoices/settings",
            get(manual_invoices::settings),
        )
        .route(
            "/api/v1/admin/invoices/enabled",
            post(manual_invoices::set_enabled),
        )
        .route("/api/v1/admin/address", get(own_domain::get_address))
        .route(
            "/api/v1/admin/address/enabled",
            post(own_domain::set_enabled),
        )
        .route("/api/v1/admin/address/check", post(own_domain::check))
        .route("/api/v1/admin/address/serve", post(own_domain::serve))
        .route(
            "/api/v1/admin/address/make-main",
            post(own_domain::make_main),
        )
        .route("/api/v1/admin/address/go-back", post(own_domain::go_back))
        .route(
            "/api/v1/admin/address/keep-backup",
            post(own_domain::keep_backup),
        )
        .route("/api/v1/admin/address/cancel", post(own_domain::cancel))
        .route("/api/v1/admin/invoices/{id}", get(manual_invoices::get_one))
        .route(
            "/api/v1/admin/invoices/{id}/print",
            get(manual_invoices::print_view),
        )
        .route(
            "/api/v1/admin/invoices/{id}/lightning",
            post(manual_invoices::fresh_lightning),
        )
        .route(
            "/api/v1/admin/invoices/{id}/cancel",
            post(manual_invoices::cancel),
        )
        .route("/api/v1/admin/status", get(admin::status))
        .route("/api/v1/admin/settlements", get(admin::settlements))
        .route("/api/v1/admin/settlements.csv", get(admin::settlements_csv))
        .route("/api/v1/admin/doctor", get(doctor::report))
        .route("/api/v1/admin/exports/summary", get(exports::summary))
        .route("/api/v1/admin/exports/{kind}", get(exports::file))
        .route(
            "/api/v1/stores/webhook",
            axum::routing::put(stores::set_webhook),
        )
        .route("/api/v1/admin/version", get(stores::version))
        .route("/api/v1/payout", get(payout::get))
        .route("/api/v1/stores/webhook/test", post(stores::test_webhook))
        .route("/api/v1/stores/rotate-key", post(stores::rotate_key))
        .route("/api/v1/webhook-deliveries", get(deliveries::list))
        .route(
            "/api/v1/webhook-deliveries/{id}/resend",
            post(deliveries::resend),
        )
        .route("/api/v1/audit-log", get(deliveries::audit))
        .route("/api/v1/unmatched-payments", get(unmatched::list))
        .route(
            "/api/v1/unmatched-payments/{id}/resolve",
            post(unmatched::resolve),
        )
        .layer(middleware::from_fn_with_state(
            state.clone(),
            setup::setup_gate,
        ))
        .with_state(state.clone());

    Router::new()
        .route("/", get(dashboard::root))
        .route("/dashboard", get(dashboard::dashboard))
        .route("/admin", get(dashboard::dashboard))
        .route("/admin/session", get(admin_session::session))
        .route("/admin/logout", post(admin_session::logout))
        .route("/admin/payout/cancel", post(payout::cancel))
        .route("/admin/sweep", post(payout::sweep_now))
        .route("/admin/transfer-outcome", post(payout::transfer_outcome))
        .route("/admin/exit/status", post(exit::status))
        .route("/admin/exit/deposit-address", post(exit::deposit_address))
        .route("/admin/exit/prepare", post(exit::prepare))
        .route("/admin/alerts/status", post(alerts::get))
        .route("/admin/alerts/enable", post(alerts::enable))
        .route("/admin/alerts/disable", post(alerts::disable))
        .route("/admin/alerts/test", post(alerts::test))
        .route("/admin/alerts/activity", post(alerts::activity))
        .route("/admin/alerts/weekly", post(alerts::weekly))
        .route("/admin/brand/status", post(brand::get))
        .route("/admin/brand/accent", post(brand::set_accent))
        .route("/admin/display-currency", post(display_currency::set))
        .route("/admin/brand/logo/remove", post(brand::remove_logo))
        // The logo picture: a larger upload than the 64 KB default, read only once signed in.
        .route(
            "/admin/brand/logo",
            post(brand::set_logo)
                .layer(DefaultBodyLimit::max(crate::brand::MAX_LOGO_BYTES + 1024))
                .layer(middleware::from_fn_with_state(
                    state.clone(),
                    signed_in_only,
                )),
        )
        .route("/admin/reconcile/status", post(reconcile::status))
        .route("/admin/reconcile/done", post(reconcile::done))
        .route("/admin/2fa/status", post(twofa::status))
        .route("/admin/2fa/skip", post(twofa::skip))
        .route("/admin/passkeys/status", post(passkeys::status))
        // Approving one protected action with a passkey: needs a signed-in session and a
        // fresh passkey touch and checks no password, so it sits outside the brake.
        .route("/admin/passkeys/stepup/begin", post(passkeys::stepup_begin))
        .route(
            "/admin/passkeys/stepup/finish",
            post(passkeys::stepup_finish),
        )
        .route("/admin/pause", post(shopkey::pause))
        .route("/admin/keylock/status", post(shopkey::status))
        .route("/admin/keylock/save", post(shopkey::save))
        .merge(
            Router::new()
                // BRAKED-GROUP-START (tests/password_brake_guard.rs reads this marker:
                // every route that checks the admin password must be listed in here)
                .route("/admin/login", post(admin_session::login))
                // Finishes a sign-in with a passkey; the challenge only exists after the
                // password was right, and the route shares the brake all the same.
                .route("/admin/login/passkey", post(admin_session::login_passkey))
                // Checks the admin password again, so it shares the brake.
                .route("/admin/backup", post(backup::download))
                // Opens a downloaded backup to say what is inside; takes a
                // larger upload than the 64 KB default.
                .route(
                    "/admin/backup/check",
                    post(backup::check)
                        .layer(DefaultBodyLimit::max(backup::MAX_CHECK_BYTES))
                        // Outermost: runs before any of the upload is read.
                        .layer(middleware::from_fn_with_state(
                            state.clone(),
                            signed_in_only,
                        )),
                )
                // Also checks the admin password.
                .route("/admin/payout", post(payout::change))
                // Also checks the admin password (the smallest amount that is sent on).
                .route("/admin/payout/min", post(payout::change_min))
                // Emergency withdrawal: admin password and two-step code.
                .route("/admin/exit/optin", post(exit::set_opt_in))
                .route("/admin/exit/start", post(exit::start))
                .route("/admin/exit/cancel", post(exit::cancel))
                .route("/admin/exit/claim", post(exit::claim))
                .route("/admin/exit/leftover", post(exit::leftover))
                // These check the admin password or a code, so they share the brake.
                .route("/admin/2fa/start", post(twofa::start))
                .route("/admin/2fa/confirm", post(twofa::confirm))
                .route("/admin/2fa/disable", post(twofa::disable))
                // Passkeys: adding one checks the password and a code; removing one
                // does too; "finish" completes an adding that was started above.
                .route("/admin/passkeys/begin", post(passkeys::begin))
                .route("/admin/passkeys/finish", post(passkeys::finish))
                .route("/admin/passkeys/remove", post(passkeys::remove))
                .route("/admin/passkeys/disable", post(passkeys::disable))
                // Checks the current password, so it shares the brake too.
                .route("/admin/password", post(admin_session::change_password))
                // Update from the Home tab: "apply" checks the admin password and a
                // code, so it shares the brake; "check" makes the helper do network
                // work as root, so it shares it too.
                .route("/admin/update/check", post(update_helper::check))
                .route("/admin/update/apply", post(update_helper::apply))
                .route("/admin/update/verify", post(update_helper::verify))
                // A new phone-alert topic name checks the admin password and a code too.
                .route("/admin/alerts/new-topic", post(alerts::new_topic))
                // BRAKED-GROUP-END
                // An overall cap that does not depend on trusting any client
                // address (covers a misconfigured proxy setup). Added first so
                // it runs AFTER the per-client brake: one noisy client is
                // refused before it can use up everyone else's share.
                .layer(middleware::from_fn_with_state(
                    (
                        state.clone(),
                        Arc::new(crate::ratelimit::RateLimiter::new_global(
                            crate::ratelimit::PASSWORD_TRIES_ALL_CLIENTS_PER_MINUTE,
                        )),
                    ),
                    overall_brake,
                ))
                // A slow guesser (a few tries every few minutes) is held by the hour
                // limit; it runs after the minute brake below, so refused tries do
                // not use it up.
                .layer(middleware::from_fn_with_state(
                    Arc::new(crate::ratelimit::RateLimiter::with_window(
                        crate::ratelimit::PASSWORD_TRIES_PER_HOUR,
                        3_600,
                        state.config.trust_proxy_headers,
                    )),
                    crate::ratelimit::limit_failed_tries,
                ))
                // Password-guessing brake (runs first): a few wrong tries a minute per client. A try
                // that succeeds is given back (see limit_failed_tries).
                .layer(middleware::from_fn_with_state(
                    Arc::new(crate::ratelimit::RateLimiter::new(
                        crate::ratelimit::PASSWORD_TRIES_PER_MINUTE,
                        state.config.trust_proxy_headers,
                    )),
                    crate::ratelimit::limit_failed_tries,
                ))
                .with_state(state.clone()),
        )
        .route("/assets/qr.js", get(checkout::qr_js))
        .route("/assets/checkout.js", get(page_assets::checkout_js))
        .route("/assets/checkout.css", get(page_assets::checkout_css))
        .route("/assets/dashboard.js", get(page_assets::dashboard_js))
        .route("/assets/dashboard.css", get(page_assets::dashboard_css))
        .route("/assets/setup.js", get(page_assets::setup_js))
        .route("/assets/setup.css", get(page_assets::setup_css))
        .route("/assets/mascot/{name}", get(checkout::mascot))
        .route("/api/v1/health", get(health::health))
        .route(
            "/.well-known/ebp-check/{token}",
            get(own_domain::check_page),
        )
        .merge(setup)
        .merge(gated)
        .layer(DefaultBodyLimit::max(64 * 1024))
        .layer(TraceLayer::new_for_http())
        .layer(middleware::from_fn(security_headers))
        .with_state(state)
}

/// Baseline browser-hardening headers on EVERY response (found missing in
/// the beta review). Matters most for `/setup` (shows the recovery words
/// and the API key) and the dashboard: `frame-ancestors 'none'` +
/// `X-Frame-Options: DENY` stop clickjacking, `nosniff` stops content
/// sniffing, `no-referrer` keeps invoice/setup URLs out of Referer headers.
/// The CSP allows scripts and styles only as files from this server (no
/// inline code, no third-party resources; see `page_assets`), so a script
/// injected into a page would not run. If a page ever loads an external asset,
/// widen this deliberately. Handlers that set their
/// own value for a header keep it (we only fill gaps).
async fn security_headers(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::http::HeaderValue;
    // Owner pages and the APIs can carry secrets (API keys, recovery codes,
    // the setup answers): no browser or proxy may keep a copy. A handler
    // that sets its own Cache-Control keeps it.
    let private = {
        let p = request.uri().path();
        p.starts_with("/admin") || p.starts_with("/api/") || p.starts_with("/setup")
    };
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    if private {
        headers
            .entry(axum::http::header::CACHE_CONTROL)
            .or_insert(HeaderValue::from_static("no-store"));
    }
    for (name, value) in [
        ("x-content-type-options", "nosniff"),
        ("x-frame-options", "DENY"),
        ("referrer-policy", "no-referrer"),
        // Nobody else's page may keep a handle on ours after opening it (a popup or a
        // link), and nobody else's page may embed our files or read them through
        // browser side channels. EBP opens no popups and is embedded nowhere: the shop
        // plugin sends the customer here by a plain redirect, and the server-to-server
        // calls are not browsers. Gap-filling like the others: a handler's own value wins.
        ("cross-origin-opener-policy", "same-origin"),
        ("cross-origin-resource-policy", "same-origin"),
        (
            "content-security-policy",
            "default-src 'none'; script-src 'self'; \
             style-src 'self'; img-src 'self' data:; \
             connect-src 'self'; base-uri 'none'; form-action 'self'; \
             frame-ancestors 'none'",
        ),
    ] {
        headers
            .entry(axum::http::HeaderName::from_static(name))
            .or_insert(HeaderValue::from_static(value));
    }
    response
}
