use std::sync::Arc;
use std::time::Duration;

use hmac::digest::KeyInit;
use hmac::{Hmac, Mac};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

/// Default tolerance for the `t=` timestamp in a signature header.
pub const DEFAULT_TOLERANCE_SECS: i64 = 300;

/// Build the `X-EBP-Signature` header value:
/// `t=<unix>, v1=<hex HMAC_SHA256(secret, "<t>.<body>")>`
pub fn sign_payload(secret: &str, timestamp: i64, body: &[u8]) -> String {
    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts keys of any length");
    mac.update(format!("{timestamp}.").as_bytes());
    mac.update(body);
    let signature = hex::encode(mac.finalize().into_bytes());
    format!("t={timestamp},v1={signature}")
}

/// Verify a signature header against a body.
///
/// Rejects malformed headers, signatures that do not match, and timestamps
/// outside `tolerance_secs` of `now` (replay protection).
pub fn verify_signature(
    secret: &str,
    header: &str,
    body: &[u8],
    now: i64,
    tolerance_secs: i64,
) -> bool {
    let mut timestamp: Option<i64> = None;
    let mut signature: Option<&str> = None;

    for part in header.split(',') {
        let part = part.trim();
        if let Some(value) = part.strip_prefix("t=") {
            timestamp = value.parse::<i64>().ok();
        } else if let Some(value) = part.strip_prefix("v1=") {
            signature = Some(value);
        }
    }

    let (Some(timestamp), Some(signature)) = (timestamp, signature) else {
        return false;
    };

    // Checked: a timestamp near i64::MIN or MAX is refused, never overflowed.
    match now.checked_sub(timestamp).and_then(i64::checked_abs) {
        Some(age) if age <= tolerance_secs => {}
        _ => return false,
    }

    let expected = sign_payload(secret, timestamp, body);
    let expected_signature = expected
        .split_once("v1=")
        .map(|(_, value)| value)
        .unwrap_or_default();

    crate::auth::ct_eq(expected_signature, signature)
}

/// Addresses a webhook must never be sent to: loopback, private, link-local,
/// unspecified, carrier-grade NAT, benchmarking/protocol ranges, cloud
/// metadata, and IPv6 forms that embed an IPv4 address (mapped `::ffff:`,
/// compatible, NAT64 `64:ff9b::/96`, 6to4 `2002::/16`), which are checked as the IPv4 they
/// carry, plus Teredo `2001::/32` and the old site-local `fec0::/10`.
fn ip_is_private(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || o[0] == 0 // 0.0.0.0/8
                || (o[0] == 100 && (o[1] & 0xc0) == 64) // 100.64.0.0/10 CGNAT (incl. 100.100.100.200)
                || (o[0] == 192 && o[1] == 0 && o[2] == 0) // 192.0.0.0/24
                || (o[0] == 198 && (o[1] & 0xfe) == 18) // 198.18.0.0/15
                || o[0] >= 224 // multicast and reserved
        }
        std::net::IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return ip_is_private(std::net::IpAddr::V4(v4));
            }
            let seg = v6.segments();
            if seg[..6] == [0, 0, 0, 0, 0, 0] && !v6.is_unspecified() && !v6.is_loopback() {
                // IPv4-compatible ::a.b.c.d
                let v4 = std::net::Ipv4Addr::new(
                    (seg[6] >> 8) as u8,
                    seg[6] as u8,
                    (seg[7] >> 8) as u8,
                    seg[7] as u8,
                );
                return ip_is_private(std::net::IpAddr::V4(v4));
            }
            if seg[0] == 0x64 && seg[1] == 0xff9b && seg[2..6] == [0, 0, 0, 0] {
                // NAT64 64:ff9b::/96 carries an IPv4 address.
                let v4 = std::net::Ipv4Addr::new(
                    (seg[6] >> 8) as u8,
                    seg[6] as u8,
                    (seg[7] >> 8) as u8,
                    seg[7] as u8,
                );
                return ip_is_private(std::net::IpAddr::V4(v4));
            }
            if seg[0] == 0x2002 {
                // 6to4 2002::/16 carries an IPv4 address in the next 32 bits.
                let v4 = std::net::Ipv4Addr::new(
                    (seg[1] >> 8) as u8,
                    seg[1] as u8,
                    (seg[2] >> 8) as u8,
                    seg[2] as u8,
                );
                return ip_is_private(std::net::IpAddr::V4(v4));
            }
            v6.is_loopback()
                || v6.is_unspecified()
                || (seg[0] == 0x2001 && seg[1] == 0) // Teredo 2001::/32 (tunnel; hides an IPv4 address)
                || (seg[0] & 0xffc0) == 0xfec0 // site-local fec0::/10 (old private range)
                || (seg[0] & 0xfe00) == 0xfc00 // unique local fc00::/7
                || (seg[0] & 0xffc0) == 0xfe80 // link-local fe80::/10
                || (seg[0] & 0xff00) == 0xff00 // multicast
        }
    }
}

/// Validate a merchant-supplied webhook URL (SSRF guard, beta hardening).
///
/// Rejects non-http(s) schemes, embedded credentials, and hosts that are
/// loopback / private / link-local IP literals or `localhost`-style names,
/// unless `allow_private` is true (local development, and the test suite's
/// loopback mock). This is only the textual first line of defence (it gives
/// the owner a plain message when saving): a public name that points at a
/// private address, or changes its answer later (DNS rebinding), is stopped
/// when connecting, by [`PublicOnlyResolver`] in [`WebhookEmitter`].
pub fn validate_webhook_url(raw: &str, allow_private: bool) -> Result<(), String> {
    let url = reqwest::Url::parse(raw).map_err(|e| {
        format!(
            "that is not a web address we can use ({e}). It should look like https://myshop.com/…"
        )
    })?;
    match url.scheme() {
        "http" | "https" => {}
        other => {
            return Err(format!(
                "the address must start with https:// or http:// (it starts with {other}://). Use https:// where you can."
            ))
        }
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("the address must not contain a username or password".to_string());
    }
    // A trailing dot is the same host ("localhost." == "localhost").
    let host = url
        .host_str()
        .ok_or("the address has no website name in it")?
        .to_lowercase()
        .trim_end_matches('.')
        .to_string();
    if allow_private {
        return Ok(());
    }
    if host == "localhost" || host.ends_with(".localhost") || host.ends_with(".internal") {
        return Err("that address only works on your own computer or network, so this server cannot reach it. Use your shop's public https:// address.".to_string());
    }
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = bare.parse::<std::net::IpAddr>() {
        if ip_is_private(ip) {
            return Err("that address only works on your own computer or network, so this server cannot reach it. Use your shop's public https:// address.".to_string());
        }
    }
    Ok(())
}

/// Keep only the addresses a webhook may be sent to (see [`ip_is_private`]).
fn public_addresses_only(addrs: Vec<std::net::SocketAddr>) -> Vec<std::net::SocketAddr> {
    addrs
        .into_iter()
        .filter(|a| !ip_is_private(a.ip()))
        .collect()
}

/// Looks a website name up and hands the connection ONLY its public
/// addresses. The textual check in [`validate_webhook_url`] cannot know what a
/// name will point to later; a name that points at this server's own network
/// (the wallet, the cloud's metadata address) would pass it, and so would a
/// name that changes its answer after the check ("DNS rebinding"). Checking
/// here, at the moment of connecting, uses the very address that is then
/// connected to, so there is no gap to slip through. Addresses written as
/// numbers in the URL never reach this resolver; the textual check covers them.
pub(crate) struct PublicOnlyResolver;

/// What the owner is told when a website name points at a private or local address.
const PRIVATE_NAME_REFUSED: &str =
    "that website name points at a private or local address, so nothing was sent";

/// A plain reason for a failed connection. `reqwest` keeps the real cause (a refused name, a
/// closed port, a timeout) in the error's chain of causes and prints only "error sending
/// request" on top; this walks the chain so the delivery log says what actually happened.
pub(crate) fn transport_reason(e: &reqwest::Error) -> String {
    use std::error::Error as _;
    let mut causes = Vec::new();
    let mut cur = e.source();
    while let Some(c) = cur {
        causes.push(c.to_string());
        cur = c.source();
    }
    if causes.iter().any(|c| c.contains(PRIVATE_NAME_REFUSED)) {
        return PRIVATE_NAME_REFUSED.to_string();
    }
    if e.is_timeout() {
        return "the address took too long to answer".to_string();
    }
    if causes.is_empty() {
        return e.to_string();
    }
    format!("could not connect: {}", causes.join(": "))
}

impl reqwest::dns::Resolve for PublicOnlyResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let found: Vec<std::net::SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)?
                .collect();
            let public = public_addresses_only(found);
            if public.is_empty() {
                let refused: Box<dyn std::error::Error + Send + Sync> = Box::new(
                    std::io::Error::new(std::io::ErrorKind::PermissionDenied, PRIVATE_NAME_REFUSED),
                );
                return Err(refused);
            }
            let addrs: reqwest::dns::Addrs = Box::new(public.into_iter());
            Ok(addrs)
        })
    }
}

/// Whether private/loopback webhook targets are allowed
/// (`EBP_WEBHOOK_ALLOW_PRIVATE=1`; local development only).
pub fn allow_private_from_env() -> bool {
    allow_private_value(std::env::var("EBP_WEBHOOK_ALLOW_PRIVATE").ok().as_deref())
}

/// The reading rule for `EBP_WEBHOOK_ALLOW_PRIVATE`: only `1`, `true` or `yes`
/// (any case, spaces ignored) turn the guard off; anything else, or nothing, keeps it on.
fn allow_private_value(value: Option<&str>) -> bool {
    value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
}

#[derive(Debug, thiserror::Error)]
pub enum WebhookError {
    #[error("webhook request failed: {0}")]
    Transport(String),
    #[error("webhook endpoint returned HTTP {0}")]
    Status(u16),
    /// The address answered "OK", but with an ordinary web page, so nothing
    /// that understands payment notices is listening there. Without this check
    /// a wrong address (for example a shop's home page) would show as
    /// "delivered" while no notice was ever handled.
    #[error("that address answered with a web page, not a payment-notice receiver; check the address is exactly the one your shop shows")]
    WebPage,
}

/// Delivers signed webhook events to a store.
///
/// The emitter performs a single delivery attempt with a timeout. Retries
/// with backoff (1m / 5m / 30m / 2h / 12h), the delivery log, and one-tap
/// re-send are future work and require the `webhook_deliveries` table.
pub struct WebhookEmitter {
    client: reqwest::Client,
}

impl WebhookEmitter {
    pub fn new(timeout_secs: u64) -> Self {
        let mut builder =
            reqwest::Client::builder().timeout(Duration::from_secs(timeout_secs.max(1)));
        // A name must resolve to public addresses only, at connection time
        // (unless the owner turned on EBP_WEBHOOK_ALLOW_PRIVATE for a shop on
        // their own network).
        if !allow_private_from_env() {
            // An environment proxy would look the name up itself and skip this
            // check, so it is not used while the check is on.
            builder = builder
                .no_proxy()
                .dns_resolver(Arc::new(PublicOnlyResolver));
        }
        let client = builder
            // SECURITY (beta hardening): never follow redirects. A merchant
            // URL that 302s to an internal address (cloud metadata,
            // barkd on 127.0.0.1) would otherwise bypass URL validation.
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!("ebp/", env!("CARGO_PKG_VERSION")))
            .build()
            // Builder::build only fails on TLS-backend init (system-wide
            // breakage). A fallback WITHOUT a timeout would let one hung
            // merchant endpoint stall emit() forever — panic loudly at
            // startup instead.
            .expect("reqwest client TLS backend unavailable");
        Self { client }
    }

    pub async fn emit(
        &self,
        url: &str,
        secret: &str,
        event: &str,
        idempotency_key: &str,
        payload: &serde_json::Value,
    ) -> Result<(), WebhookError> {
        let body = serde_json::to_vec(payload)
            .map_err(|e| WebhookError::Transport(format!("could not serialize payload: {e}")))?;
        let timestamp = crate::util::now_unix();
        let signature = sign_payload(secret, timestamp, &body);

        let response = self
            .client
            .post(url)
            .header("content-type", "application/json")
            .header("x-ebp-event", event)
            .header("x-ebp-idempotency-key", idempotency_key)
            .header("x-ebp-signature", signature)
            .body(body)
            .send()
            .await
            .map_err(|e| WebhookError::Transport(transport_reason(&e)))?;

        if response.status().is_success() {
            let is_web_page = response
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .map(|v| v.to_ascii_lowercase().starts_with("text/html"))
                .unwrap_or(false);
            if is_web_page {
                return Err(WebhookError::WebPage);
            }
            Ok(())
        } else {
            Err(WebhookError::Status(response.status().as_u16()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "whsec_test_secret";

    #[test]
    fn ssrf_guard_blocks_embedded_and_unusual_private_addresses() {
        for bad in [
            "http://127.0.0.1/",
            "http://localhost./",
            "http://LOCALHOST/",
            "http://[::ffff:127.0.0.1]/",
            "http://[::ffff:169.254.169.254]/",
            "http://[::127.0.0.1]/",
            "http://[64:ff9b::7f00:1]/",
            "http://0.0.0.0/",
            "http://0.1.2.3/",
            "http://100.100.100.200/",
            "http://100.64.0.1/",
            "http://192.0.0.1/",
            "http://198.18.0.1/",
            "http://169.254.169.254/latest/meta-data/",
            "http://10.0.0.5/",
            "http://[fd00::1]/",
            "http://[ff02::1]/",
            "http://224.0.0.1/",
            "http://[2002:7f00:1::1]/",
            "http://[2001:0:4136:e378:8000:63bf:3fff:fdd2]/",
            "http://[fec0::1]/",
        ] {
            assert!(
                validate_webhook_url(bad, false).is_err(),
                "should block {bad}"
            );
        }
        for good in [
            "https://shop.example.com/hook",
            "https://203.0.113.9/hook",
            "https://[2001:db8::1]/hook",
            "http://100.63.0.1/",
            "http://198.20.0.1/",
            "https://[2002:cb00:7109::1]/hook",
        ] {
            assert!(
                validate_webhook_url(good, false).is_ok(),
                "should allow {good}"
            );
        }
    }

    #[test]
    fn every_private_range_is_blocked_on_its_own_and_its_neighbours_are_not() {
        let private = |s: &str| ip_is_private(s.parse().unwrap());
        for blocked in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.0.1",
            "169.254.1.1",
            "0.0.0.0",
            "0.9.9.9",
            "100.64.0.1",
            "100.127.255.255",
            "192.0.0.9",
            "198.18.0.1",
            "198.19.255.255",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "::",
            "fe80::1",
            "febf::1",
            "fec0::1",
            "fc00::1",
            "fdff::1",
            "ff02::1",
            "::ffff:10.0.0.1",
            "::a00:1",
            "64:ff9b::a00:1",
            "2002:a00:1::1",
            "2001:0:1::1",
        ] {
            assert!(private(blocked), "{blocked} must count as private");
        }
        for open in [
            "8.8.8.8",
            "8.0.0.8",
            "100.63.255.255",
            "100.128.0.1",
            "172.15.255.255",
            "172.32.0.1",
            "192.0.1.0",
            "192.1.0.1",
            "192.167.0.1",
            "198.17.255.255",
            "198.20.0.1",
            "223.255.255.254",
            "2001:db8::1",
            "2001:1::1",
            "fe7f::1",
            "fbff::1",
            "::ffff:8.8.8.8",
            "::808:808",
            "::c000:101",
            "64:ff9b::808:808",
            "64:ff9b::c000:101",
            "64:1::2",
            "2002:808:808::1",
            "2002:c000:100::1",
        ] {
            assert!(!private(open), "{open} is a public address");
        }
    }

    #[test]
    fn web_addresses_with_a_username_or_a_password_are_refused() {
        for bad in [
            "https://user:secret@shop.example.com/hook",
            "https://user@shop.example.com/hook",
            "https://:secret@shop.example.com/hook",
        ] {
            let err = validate_webhook_url(bad, false).unwrap_err();
            assert!(err.contains("username or password"), "{bad}: {err}");
        }
    }

    #[test]
    fn local_style_names_are_refused_even_when_they_are_not_just_localhost() {
        for bad in [
            "http://metadata.google.internal/",
            "http://anything.internal/hook",
            "http://shop.localhost/hook",
            "http://printer.internal./",
        ] {
            let err = validate_webhook_url(bad, false).unwrap_err();
            assert!(
                err.contains("only works on your own computer"),
                "{bad}: {err}"
            );
        }
        assert!(validate_webhook_url("https://internal.example.com/", false).is_ok());
        assert!(validate_webhook_url("https://localhost.example.com/", false).is_ok());
    }

    #[test]
    fn the_allow_private_switch_reads_only_yes_like_values() {
        for on in ["1", "true", "TRUE", " yes ", "Yes"] {
            assert!(allow_private_value(Some(on)), "{on:?} turns the guard off");
        }
        for off in ["", "0", "false", "no", "2", "on"] {
            assert!(
                !allow_private_value(Some(off)),
                "{off:?} keeps the guard on"
            );
        }
        assert!(!allow_private_value(None), "not set keeps the guard on");
    }

    #[test]
    fn only_public_addresses_are_kept_when_a_name_is_resolved() {
        let addr = |s: &str| s.parse::<std::net::SocketAddr>().unwrap();
        let kept = public_addresses_only(vec![
            addr("127.0.0.1:0"),
            addr("10.1.2.3:0"),
            addr("[::1]:0"),
            addr("169.254.169.254:0"),
            addr("203.0.113.9:0"),
            addr("[2001:db8::1]:0"),
        ]);
        assert_eq!(kept, vec![addr("203.0.113.9:0"), addr("[2001:db8::1]:0")]);
        assert!(public_addresses_only(vec![addr("192.168.0.9:0")]).is_empty());
    }

    #[tokio::test]
    async fn a_name_that_points_at_this_machine_is_never_connected_to() {
        // "localhost" passes no public check: nothing may connect, even though
        // a listener is right there.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let emitter = WebhookEmitter::new(2);
        let result = emitter
            .emit(
                &format!("http://localhost:{port}/hook"),
                SECRET,
                "invoice.paid",
                "key-1",
                &serde_json::json!({"event": "invoice.paid"}),
            )
            .await;
        assert!(
            matches!(result, Err(WebhookError::Transport(_))),
            "{result:?}"
        );
        // The delivery log must say why, in plain words, not just "request failed".
        let shown = result.unwrap_err().to_string();
        assert!(
            shown.contains("points at a private or local address"),
            "the refusal reason must reach the log: {shown}"
        );
        assert!(
            matches!(
                listener.accept(),
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock
            ),
            "no connection may reach the local listener"
        );
    }

    #[test]
    fn fuzz_only_the_true_signature_over_the_exact_body_is_accepted() {
        let now = 1_700_000_000;
        let body = b"{\"event\":\"invoice.paid\",\"invoice_id\":\"inv_1\"}".to_vec();
        let header = sign_payload(SECRET, now, &body);
        let (_, sig) = header.split_once("v1=").unwrap();
        for case in 0..crate::fuzz::cases(5_000) {
            let mut rng = crate::fuzz::Rng::for_case(0x51C, case);
            // A changed header: if it is accepted, it must still carry the true
            // signature and a timestamp within the tolerance.
            let bad = String::from_utf8_lossy(&rng.mutate(header.as_bytes())).to_string();
            if verify_signature(SECRET, &bad, &body, now, 300) {
                let mut t = None;
                let mut v = None;
                for part in bad.split(',') {
                    let part = part.trim();
                    if let Some(x) = part.strip_prefix("t=") {
                        t = x.parse::<i64>().ok();
                    } else if let Some(x) = part.strip_prefix("v1=") {
                        v = Some(x.to_string());
                    }
                }
                assert_eq!(v.as_deref(), Some(sig), "case {case}: accepted {bad:?}");
                assert!(
                    t.is_some_and(|t| (now - t).abs() <= 300),
                    "case {case}: {bad:?}"
                );
            }
            // Any change to the body is refused.
            let changed = rng.mutate(&body);
            if changed != body {
                assert!(
                    !verify_signature(SECRET, &header, &changed, now, 300),
                    "case {case}: a changed body was accepted"
                );
            }
            // Random headers never crash and never pass.
            let junk = String::from_utf8_lossy(&rng.bytes(120)).to_string();
            assert!(!verify_signature(SECRET, &junk, &body, now, 300) || junk.contains(sig));
        }
    }

    #[test]
    fn signature_has_expected_shape() {
        let header = sign_payload(SECRET, 1_700_000_000, b"{\"a\":1}");
        assert!(header.starts_with("t=1700000000,v1="));
        let (_, sig) = header.split_once("v1=").unwrap();
        assert_eq!(sig.len(), 64);
    }

    #[test]
    fn signature_is_deterministic() {
        let a = sign_payload(SECRET, 1_700_000_000, b"body");
        let b = sign_payload(SECRET, 1_700_000_000, b"body");
        assert_eq!(a, b);
    }

    #[test]
    fn verify_accepts_fresh_valid_signature() {
        let now = 1_700_000_000;
        let body = b"{\"event\":\"invoice.paid\"}";
        let header = sign_payload(SECRET, now, body);
        assert!(verify_signature(SECRET, &header, body, now, 300));
        assert!(verify_signature(SECRET, &header, body, now + 299, 300));
    }

    #[test]
    fn verify_rejects_tampered_body() {
        let now = 1_700_000_000;
        let header = sign_payload(SECRET, now, b"original");
        assert!(!verify_signature(SECRET, &header, b"tampered", now, 300));
    }

    #[test]
    fn verify_rejects_wrong_secret() {
        let now = 1_700_000_000;
        let body = b"payload";
        let header = sign_payload(SECRET, now, body);
        assert!(!verify_signature("whsec_other", &header, body, now, 300));
    }

    #[test]
    fn verify_rejects_stale_timestamp() {
        let now = 1_700_000_000;
        let body = b"payload";
        let header = sign_payload(SECRET, now, body);
        assert!(!verify_signature(SECRET, &header, body, now + 301, 300));
        assert!(!verify_signature(SECRET, &header, body, now - 301, 300));
    }

    #[test]
    fn url_validation_blocks_internal_targets() {
        assert!(validate_webhook_url("https://shop.example.com/hook", false).is_ok());
        for bad in [
            "http://127.0.0.1:3000/x",
            "http://localhost/x",
            "http://10.0.0.5/x",
            "http://192.168.1.1/x",
            "http://169.254.169.254/latest/meta-data",
            "http://[::1]/x",
            "ftp://example.com/x",
            "https://user:pw@example.com/x",
            "not a url",
        ] {
            assert!(
                validate_webhook_url(bad, false).is_err(),
                "{bad} must be rejected"
            );
        }
        assert!(validate_webhook_url("http://127.0.0.1:9/x", true).is_ok());
        // The message a shop owner sees is plain, not jargon.
        for bad in ["http://localhost/x", "http://192.168.1.1/x"] {
            let msg = validate_webhook_url(bad, false).unwrap_err();
            assert!(msg.contains("your own computer or network"), "{msg}");
            assert!(msg.contains("public https:// address"), "{msg}");
        }
    }

    #[test]
    fn verify_rejects_malformed_headers() {
        let now = 1_700_000_000;
        assert!(!verify_signature(SECRET, "", b"x", now, 300));
        assert!(!verify_signature(SECRET, "v1=abc", b"x", now, 300));
        assert!(!verify_signature(
            SECRET,
            "t=notanumber,v1=abc",
            b"x",
            now,
            300
        ));
        assert!(!verify_signature(SECRET, "t=1700000000", b"x", now, 300));
        // Extreme timestamps are refused without overflowing.
        for t in [i64::MIN, i64::MIN + 1, i64::MAX] {
            let header = sign_payload(SECRET, t, b"x");
            assert!(!verify_signature(SECRET, &header, b"x", now, 300));
        }
    }
}
