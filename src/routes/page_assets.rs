//! The scripts and stylesheets of the three pages (checkout, admin, setup).
//!
//! They used to sit inside the HTML, which forced the Content-Security-Policy
//! to allow inline code (`'unsafe-inline'`). Served as separate files from the
//! same server, the policy can be `script-src 'self'; style-src 'self'`: a
//! script that somehow got injected into a page would not run. The files are
//! compiled into the program and served from this fixed list only.
//!
//! `no-cache` paired with a content `ETag` makes the browser check for a newer
//! copy on every page load without re-downloading unchanged files: an upgrade
//! takes effect on the very first load, while repeat visits answer `304 Not
//! Modified` with an empty body.

use std::sync::LazyLock;

use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, ETAG, IF_NONE_MATCH};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use sha2::{Digest, Sha256};

const JS: &str = "application/javascript; charset=utf-8";
const CSS: &str = "text/css; charset=utf-8";
const NO_CACHE: &str = "no-cache";

/// A compiled-in static file served with a content-derived strong `ETag`
/// (computed once on first request) and `304 Not Modified` support.
pub(crate) struct StaticAsset {
    content_type: &'static str,
    cache_control: &'static str,
    body: &'static [u8],
    etag: LazyLock<HeaderValue>,
}

impl StaticAsset {
    pub(crate) const fn new(
        content_type: &'static str,
        cache_control: &'static str,
        body: &'static [u8],
        etag: fn() -> HeaderValue,
    ) -> Self {
        Self {
            content_type,
            cache_control,
            body,
            etag: LazyLock::new(etag),
        }
    }

    pub(crate) fn respond(&'static self, headers: &HeaderMap) -> Response {
        let etag: &HeaderValue = &self.etag;
        let etag_str = etag.to_str().expect("hex etag is ASCII");
        if if_none_match(headers, etag_str) {
            return (
                StatusCode::NOT_MODIFIED,
                [
                    (CACHE_CONTROL, HeaderValue::from_static(self.cache_control)),
                    (ETAG, etag.clone()),
                ],
                (),
            )
                .into_response();
        }
        (
            StatusCode::OK,
            [
                (CONTENT_TYPE, HeaderValue::from_static(self.content_type)),
                (CACHE_CONTROL, HeaderValue::from_static(self.cache_control)),
                (ETAG, etag.clone()),
            ],
            self.body,
        )
            .into_response()
    }
}

/// Strong quoted ETag from the first 12 bytes (96 bits) of SHA-256.
pub(crate) fn etag_header(bytes: &[u8]) -> HeaderValue {
    let hex = hex::encode(&Sha256::digest(bytes)[..12]);
    HeaderValue::from_str(&format!("\"{hex}\"")).expect("hex etag is a valid header value")
}

/// RFC 9110 §13.1.2 weak-comparison check for `If-None-Match` against `etag`.
pub(crate) fn if_none_match(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get_all(IF_NONE_MATCH)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .any(|tag| tag == "*" || tag.strip_prefix("W/").unwrap_or(tag) == etag)
}

macro_rules! static_asset {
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

static_asset!(
    CHECKOUT_JS,
    JS,
    NO_CACHE,
    include_bytes!("../../assets/checkout.js")
);
static_asset!(
    CHECKOUT_CSS,
    CSS,
    NO_CACHE,
    include_bytes!("../../assets/checkout.css")
);
static_asset!(
    DASHBOARD_JS,
    JS,
    NO_CACHE,
    include_bytes!("../../assets/dashboard.js")
);
static_asset!(
    DASHBOARD_CSS,
    CSS,
    NO_CACHE,
    include_bytes!("../../assets/dashboard.css")
);
static_asset!(
    SETUP_JS,
    JS,
    NO_CACHE,
    include_bytes!("../../assets/setup.js")
);
static_asset!(
    SETUP_CSS,
    CSS,
    NO_CACHE,
    include_bytes!("../../assets/setup.css")
);

pub async fn checkout_js(headers: HeaderMap) -> Response {
    CHECKOUT_JS.respond(&headers)
}

pub async fn checkout_css(headers: HeaderMap) -> Response {
    CHECKOUT_CSS.respond(&headers)
}

pub async fn dashboard_js(headers: HeaderMap) -> Response {
    DASHBOARD_JS.respond(&headers)
}

pub async fn dashboard_css(headers: HeaderMap) -> Response {
    DASHBOARD_CSS.respond(&headers)
}

pub async fn setup_js(headers: HeaderMap) -> Response {
    SETUP_JS.respond(&headers)
}

pub async fn setup_css(headers: HeaderMap) -> Response {
    SETUP_CSS.respond(&headers)
}

#[cfg(test)]
mod tests {
    use super::*;

    static SAMPLE: StaticAsset = {
        const BODY: &[u8] = b"console.log('ebp');";
        fn etag() -> HeaderValue {
            etag_header(BODY)
        }
        StaticAsset::new(JS, NO_CACHE, BODY, etag)
    };

    #[test]
    fn if_none_match_handles_exact_weak_list_wildcard_and_mismatch() {
        let tag = "\"aabbccddeeff001122334455\"";
        let headers_with = |values: &[&str]| {
            let mut h = HeaderMap::new();
            for v in values {
                h.append(IF_NONE_MATCH, HeaderValue::from_str(v).unwrap());
            }
            h
        };
        assert!(!if_none_match(&HeaderMap::new(), tag));
        assert!(if_none_match(&headers_with(&[tag]), tag));
        assert!(if_none_match(&headers_with(&[&format!("W/{tag}")]), tag));
        assert!(if_none_match(
            &headers_with(&[&format!("\"other\", {tag}")]),
            tag
        ));
        assert!(if_none_match(&headers_with(&["\"first\"", tag]), tag));
        assert!(if_none_match(&headers_with(&["*"]), tag));
        assert!(!if_none_match(&headers_with(&["\"stale\""]), tag));
    }

    #[test]
    fn static_asset_answers_200_with_etag_and_304_on_matching_if_none_match() {
        let fresh = SAMPLE.respond(&HeaderMap::new());
        assert_eq!(fresh.status(), StatusCode::OK);
        assert_eq!(fresh.headers()[CONTENT_TYPE], JS);
        assert_eq!(fresh.headers()[CACHE_CONTROL], NO_CACHE);
        let etag = fresh.headers()[ETAG].clone();
        assert!(etag.to_str().unwrap().starts_with('"'));
        assert!(etag.to_str().unwrap().ends_with('"'));

        let mut conditional = HeaderMap::new();
        conditional.insert(IF_NONE_MATCH, etag.clone());
        let cached = SAMPLE.respond(&conditional);
        assert_eq!(cached.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(cached.headers()[ETAG], etag);
        assert_eq!(cached.headers()[CACHE_CONTROL], NO_CACHE);

        let mut stale = HeaderMap::new();
        stale.insert(IF_NONE_MATCH, HeaderValue::from_static("\"old-release\""));
        let upgraded = SAMPLE.respond(&stale);
        assert_eq!(upgraded.status(), StatusCode::OK);
        assert_eq!(upgraded.headers()[ETAG], etag);
    }
}
