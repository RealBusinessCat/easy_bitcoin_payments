//! Per-client rate limiting for the PUBLIC checkout routes (`/i/*`).
//!
//! Beta hardening: the checkout page and its `/json`, `/status`, `/rails`
//! endpoints are unauthenticated and some touch the wallet (`/rails`), so an
//! anonymous client could hammer barkd. This is a small in-memory fixed-window
//! limiter (no external crate): `public_rate_limit_per_min` requests per
//! client per 60 s window, 0 disables it.
//!
//! Client identity: the TCP peer address (needs
//! `into_make_service_with_connect_info`, wired in main.rs). Behind a reverse
//! proxy every request shares the proxy's address, so set
//! `trust_proxy_headers = true` ONLY when a proxy you control overwrites
//! `X-Forwarded-For`; otherwise clients could spoof it to dodge the limit.
//!
//! Limits: state is per-process and resets on restart; it is a speed bump
//! against casual abuse, not a DDoS defence.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::extract::{ConnectInfo, Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::util::now_unix;

const WINDOW_SECS: i64 = 60;
/// Prune stale windows when the table grows past this many clients.
const PRUNE_ABOVE: usize = 10_000;

/// The password brake: every screen that checks the admin password or a code (sign-in,
/// backup, payout address, emergency exit, two-step settings, password change, update)
/// shares these, counted per client. Only tries that fail count (a try that succeeds is
/// given back, see [`limit_failed_tries`]), so the owner doing several things in a row is
/// never held up; a guesser gets five wrong tries a minute and thirty an hour.
pub const PASSWORD_TRIES_PER_MINUTE: u32 = 5;
pub const PASSWORD_TRIES_PER_HOUR: u32 = 30;
/// The same screens, all clients together (covers a misconfigured proxy that hides
/// who is who). Requests from a signed-in owner are not counted.
pub const PASSWORD_TRIES_ALL_CLIENTS_PER_MINUTE: u32 = 20;

pub struct RateLimiter {
    /// Requests allowed per window (the name is from when every window was a minute).
    per_minute: u32,
    window_secs: i64,
    trust_proxy_headers: bool,
    /// One shared bucket for every client (a brake that does not depend on
    /// trusting any client address).
    global: bool,
    hits: Mutex<HashMap<String, (i64, u32)>>,
}

impl RateLimiter {
    pub fn new(per_minute: u32, trust_proxy_headers: bool) -> Self {
        Self {
            per_minute,
            window_secs: WINDOW_SECS,
            trust_proxy_headers,
            global: false,
            hits: Mutex::new(HashMap::new()),
        }
    }

    /// `allowed` requests per client in each window of `window_secs` seconds
    /// (an hour-long window for the slow guesser the minute brake lets through).
    pub fn with_window(allowed: u32, window_secs: i64, trust_proxy_headers: bool) -> Self {
        Self {
            window_secs,
            ..Self::new(allowed, trust_proxy_headers)
        }
    }

    /// A limiter with a single shared bucket: `per_minute` requests in total,
    /// whoever sends them.
    pub fn new_global(per_minute: u32) -> Self {
        Self {
            global: true,
            ..Self::new(per_minute, false)
        }
    }

    /// Record one request from `key` at `now`; false means "over the limit".
    pub fn allow(&self, key: &str, now: i64) -> bool {
        self.take(key, now).0
    }

    /// Like [`allow`](Self::allow), and also says which window the request was
    /// counted in, so that a request that turns out fine can be given back with
    /// [`refund`](Self::refund).
    fn take(&self, key: &str, now: i64) -> (bool, i64) {
        if self.per_minute == 0 {
            return (true, now);
        }
        let mut hits = self.hits.lock().unwrap_or_else(|e| e.into_inner());
        if hits.len() > PRUNE_ABOVE {
            hits.retain(|_, (start, _)| now - *start < self.window_secs);
        }
        // Still too many live keys (an attacker rotating fake client
        // addresses): share one overflow bucket instead of growing the map.
        let key = if hits.len() > PRUNE_ABOVE && !hits.contains_key(key) {
            "overflow"
        } else {
            key
        };
        let entry = hits.entry(key.to_string()).or_insert((now, 0));
        if now - entry.0 >= self.window_secs {
            *entry = (now, 0);
        }
        entry.1 += 1;
        (entry.1 <= self.per_minute, entry.0)
    }

    /// Give back one request counted in the window that began at `window_start`.
    /// Does nothing if that window is over (the new window is not touched).
    fn refund(&self, key: &str, window_start: i64) {
        if self.per_minute == 0 {
            return;
        }
        let mut hits = self.hits.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = hits.get_mut(key) {
            if entry.0 == window_start && entry.1 > 0 {
                entry.1 -= 1;
            }
        }
    }

    fn client_key(&self, req: &Request) -> String {
        if self.global {
            return "global".to_string();
        }
        client_ip(req.headers(), req.extensions(), self.trust_proxy_headers)
    }
}

/// The address a request came from. With `trust_proxy_headers` the RIGHTMOST
/// `X-Forwarded-For` entry is used: it is the one our own proxy appended (the
/// address it actually saw). The leftmost is whatever the client claimed, so
/// trusting it would let an attacker pick a fresh identity per request and
/// dodge the limit.
pub fn client_ip(
    headers: &axum::http::HeaderMap,
    extensions: &axum::http::Extensions,
    trust_proxy_headers: bool,
) -> String {
    if trust_proxy_headers {
        // Last header LINE, then last entry in it: some proxies add their own
        // line instead of merging into the client's.
        if let Some(last) = headers
            .get_all("x-forwarded-for")
            .iter()
            .next_back()
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.rsplit(',').next())
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            return last.to_string();
        }
    }
    extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ci| ci.0.ip().to_string())
        .unwrap_or_else(|| "unknown".to_string())
}

/// A per-key fixed-window limit that needs no setup: `limit` uses per minute for
/// each `key` (0 = no limit). Shared by the whole process, so it can be called
/// from any handler. Used to cap how fast one shop key may create payment
/// requests (a stolen key cannot flood the server). Like the other limiters it
/// is per process and resets on restart.
pub fn allow_keyed(limit: u32, key: &str, now: i64) -> bool {
    use std::sync::OnceLock;
    static HITS: OnceLock<Mutex<HashMap<String, (i64, u32)>>> = OnceLock::new();
    if limit == 0 {
        return true;
    }
    let mut hits = HITS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if hits.len() > PRUNE_ABOVE {
        hits.retain(|_, (start, _)| now - *start < WINDOW_SECS);
    }
    let entry = hits.entry(key.to_string()).or_insert((now, 0));
    if now - entry.0 >= WINDOW_SECS {
        *entry = (now, 0);
    }
    entry.1 += 1;
    entry.1 <= limit
}

/// axum middleware: 429 + `Retry-After` when the client is over the limit.
pub async fn limit(State(limiter): State<Arc<RateLimiter>>, req: Request, next: Next) -> Response {
    let key = limiter.client_key(&req);
    if limiter.allow(&key, now_unix()) {
        next.run(req).await
    } else {
        (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, limiter.window_secs.to_string())],
            "rate limit exceeded",
        )
            .into_response()
    }
}

/// The password brake's middleware: it counts a try, and gives it back when the request
/// succeeded. A request only succeeds with the right password (and code or passkey), so a
/// guesser gets no free tries from it, while the owner doing several things in a row
/// (every action asks for the password again) is never held up by their own good tries.
/// Wrong tries, refused tries and anything else that fails stay counted.
pub async fn limit_failed_tries(
    State(limiter): State<Arc<RateLimiter>>,
    req: Request,
    next: Next,
) -> Response {
    let key = limiter.client_key(&req);
    let refundable = good_try_is_given_back(req.uri().path());
    let (allowed, window_start) = limiter.take(&key, now_unix());
    if !allowed {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, limiter.window_secs.to_string())],
            "rate limit exceeded",
        )
            .into_response();
    }
    let response = next.run(req).await;
    if refundable && response.status().is_success() {
        limiter.refund(&key, window_start);
    }
    response
}

/// The screens whose success PROVES the admin password (and the second step) was right.
/// Only these give a good try back. Every other screen behind the brake (sign-in,
/// the update check that makes the helper do network work as root, the backup check,
/// setting up the app code, finishing a passkey) keeps counting every request: a
/// success there proves nothing about a password, so it must stay limited as before.
const GOOD_TRY_GIVEN_BACK: &[&str] = &[
    "/admin/backup",
    "/admin/payout",
    "/admin/payout/min",
    "/admin/exit/optin",
    "/admin/exit/start",
    "/admin/exit/cancel",
    "/admin/exit/claim",
    "/admin/exit/leftover",
    "/admin/2fa/disable",
    "/admin/passkeys/begin",
    "/admin/passkeys/remove",
    "/admin/passkeys/disable",
    "/admin/password",
    "/admin/update/apply",
    "/admin/alerts/new-topic",
];

fn good_try_is_given_back(path: &str) -> bool {
    GOOD_TRY_GIVEN_BACK.contains(&path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_screens_that_prove_the_password_give_a_try_back() {
        assert!(good_try_is_given_back("/admin/payout/min"));
        assert!(good_try_is_given_back("/admin/update/apply"));
        assert!(good_try_is_given_back("/admin/alerts/new-topic"));
        // Nothing here proves a password: these keep counting every request.
        for path in [
            "/admin/login",
            "/admin/login/passkey",
            "/admin/update/check",
            "/admin/backup/check",
            "/admin/2fa/start",
            "/admin/2fa/confirm",
            "/admin/passkeys/finish",
            "/admin/payout/min/",
            "",
        ] {
            assert!(!good_try_is_given_back(path), "{path} must not refund");
        }
    }

    #[test]
    fn a_refunded_try_does_not_count_but_a_wrong_one_does() {
        let l = RateLimiter::new(2, false);
        // Good tries are given back: any number of them in a row is fine.
        for i in 0..10 {
            let (ok, start) = l.take("a", 1000 + i);
            assert!(ok, "good try {i} must not be held up");
            l.refund("a", start);
        }
        // Wrong tries stay counted: the third in the window is refused.
        assert!(l.take("a", 1020).0);
        assert!(l.take("a", 1021).0);
        assert!(!l.take("a", 1022).0, "third wrong try is refused");
        // A refused try is never given back by the caller, and a refund cannot
        // reach into a newer window.
        let (_, old_start) = l.take("a", 1023);
        assert!(l.allow("a", 1000 + WINDOW_SECS + 30), "new window");
        l.refund("a", old_start);
        assert!(l.allow("a", 1000 + WINDOW_SECS + 31));
        assert!(
            !l.allow("a", 1000 + WINDOW_SECS + 32),
            "the old window's refund did not loosen the new one"
        );
    }

    #[test]
    fn an_hour_window_holds_a_slow_guesser_that_a_minute_window_lets_through() {
        let hour = RateLimiter::with_window(3, 3_600, false);
        // One try every five minutes never trips a per-minute limit, but the hour does.
        let allowed = (0..6).filter(|i| hour.allow("a", 1_000 + i * 300)).count();
        assert_eq!(allowed, 3);
        // A new hour starts clean.
        assert!(hour.allow("a", 1_000 + 3_600));
        // Another client has its own count.
        assert!(hour.allow("b", 1_000));
    }

    #[test]
    fn the_password_limits_stay_tight() {
        // Checked when the program is built: loosening a limit stops the build.
        const {
            assert!(PASSWORD_TRIES_PER_MINUTE <= 5);
            assert!(PASSWORD_TRIES_PER_HOUR <= 30);
            assert!(PASSWORD_TRIES_ALL_CLIENTS_PER_MINUTE <= 20);
            assert!(PASSWORD_TRIES_PER_HOUR > PASSWORD_TRIES_PER_MINUTE);
        }
    }

    #[test]
    fn allows_up_to_the_limit_then_blocks_until_the_window_rolls() {
        let l = RateLimiter::new(3, false);
        assert!(l.allow("a", 1000));
        assert!(l.allow("a", 1001));
        assert!(l.allow("a", 1002));
        assert!(!l.allow("a", 1003), "4th request in the window is refused");
        assert!(l.allow("b", 1003), "other clients are unaffected");
        assert!(l.allow("a", 1060), "a new window starts after 60 s");
    }

    #[test]
    fn proxy_mode_keys_on_the_rightmost_forwarded_address() {
        let l = RateLimiter::new(3, true);
        let req = axum::http::Request::builder()
            .header("x-forwarded-for", "6.6.6.6, 203.0.113.9")
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(
            l.client_key(&req),
            "203.0.113.9",
            "client-supplied entries are ignored"
        );
        let spoofed = axum::http::Request::builder()
            .header("x-forwarded-for", "1.2.3.4, 203.0.113.9")
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(
            l.client_key(&spoofed),
            l.client_key(&req),
            "same real client, same bucket"
        );
    }

    #[test]
    fn proxy_mode_uses_the_last_forwarded_header_line() {
        // A proxy that adds its own line instead of merging into the client's.
        let l = RateLimiter::new(3, true);
        let req = axum::http::Request::builder()
            .header("x-forwarded-for", "6.6.6.6")
            .header("x-forwarded-for", "203.0.113.9")
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(l.client_key(&req), "203.0.113.9");
    }

    #[test]
    fn global_limiter_is_one_shared_bucket() {
        let l = RateLimiter::new_global(2);
        let req = axum::http::Request::builder()
            .body(axum::body::Body::empty())
            .unwrap();
        let k = l.client_key(&req);
        assert!(l.allow(&k, 1000));
        assert!(l.allow(&k, 1001));
        assert!(!l.allow(&k, 1002));
    }

    #[test]
    fn keyed_limit_counts_each_key_separately_and_rolls_over() {
        let (a, b) = ("test-key-a", "test-key-b");
        assert!(allow_keyed(2, a, 5000));
        assert!(allow_keyed(2, a, 5001));
        assert!(!allow_keyed(2, a, 5002), "third in the minute is refused");
        assert!(allow_keyed(2, b, 5002), "another key is unaffected");
        assert!(allow_keyed(2, a, 5060), "a new minute starts fresh");
        assert!(allow_keyed(0, a, 5061), "0 means no limit");
    }

    #[test]
    fn zero_disables_the_limiter() {
        let l = RateLimiter::new(0, false);
        for i in 0..1000 {
            assert!(l.allow("a", i));
        }
    }
}
