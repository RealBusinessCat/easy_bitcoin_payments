//! Which version of the WooCommerce plugin the shop is running.
//!
//! The plugin names its version in a header on every request it makes to this
//! server (`X-EBP-Plugin-Version`). The server keeps the last one it saw in a
//! single setting, written only when it changes, so Home can say when the
//! plugin is older than the server and list the steps to update it. Nothing is
//! sent anywhere: this only reads what the shop already tells us.
//!
//! Plugins from before this header existed send none. A request that carries a
//! valid shop key and a WordPress user agent but no version is recorded as
//! [`UNREPORTED`]: an older plugin, version unknown.

use axum::http::HeaderMap;
use rusqlite::Connection;

use crate::error::AppError;
use crate::settings;

/// The setting holding the last version seen (or [`UNREPORTED`]).
pub const KEY: &str = "shop_plugin_version";
/// Stored when a WordPress shop called with a valid key but sent no version.
pub const UNREPORTED: &str = "unreported";
/// The header the plugin sends.
pub const HEADER: &str = "x-ebp-plugin-version";

/// What a request says about the shop's plugin: its version, [`UNREPORTED`] for a
/// WordPress shop that sent none, or `None` for any other caller (a script, curl)
/// or a version that does not look like one.
pub fn from_headers(headers: &HeaderMap) -> Option<String> {
    if let Some(v) = headers.get(HEADER) {
        let v = v.to_str().ok()?.trim();
        return crate::updates::valid_version(v)
            .then(|| v.strip_prefix('v').unwrap_or(v).to_string());
    }
    let agent = headers
        .get(axum::http::header::USER_AGENT)
        .and_then(|v| v.to_str().ok())?;
    agent
        .starts_with("WordPress/")
        .then(|| UNREPORTED.to_string())
}

/// Remember what was seen. Writes only when it differs from what is saved.
pub fn note(conn: &Connection, seen: &str) -> Result<(), AppError> {
    if settings::get(conn, KEY)?.as_deref() != Some(seen) {
        settings::set(conn, KEY, seen)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.insert(*k, HeaderValue::from_str(v).unwrap());
        }
        h
    }

    #[test]
    fn the_version_comes_from_the_plugin_header() {
        let seen = |v: &str| from_headers(&headers(&[(HEADER, v)]));
        assert_eq!(seen("0.3.3-rc6").as_deref(), Some("0.3.3-rc6"));
        assert_eq!(seen(" 0.3.4 ").as_deref(), Some("0.3.4"));
        assert_eq!(
            seen("v0.3.4").as_deref(),
            Some("0.3.4"),
            "a leading v is dropped"
        );
        assert_eq!(seen("not a version"), None);
        assert_eq!(seen(""), None);
        assert_eq!(seen(&"1".repeat(80)), None, "too long to be a version");
    }

    #[test]
    fn a_wordpress_shop_without_the_header_is_an_older_plugin() {
        let wp = headers(&[("user-agent", "WordPress/6.8; https://myshop.example")]);
        assert_eq!(from_headers(&wp).as_deref(), Some(UNREPORTED));
        // The header wins over the user agent.
        let both = headers(&[
            ("user-agent", "WordPress/6.8; https://myshop.example"),
            (HEADER, "0.3.4-rc1"),
        ]);
        assert_eq!(from_headers(&both).as_deref(), Some("0.3.4-rc1"));
        // A bad header is ignored, not guessed at.
        let bad = headers(&[("user-agent", "WordPress/6.8"), (HEADER, "junk!")]);
        assert_eq!(from_headers(&bad), None);
    }

    #[test]
    fn other_callers_say_nothing_about_the_plugin() {
        assert_eq!(from_headers(&HeaderMap::new()), None);
        assert_eq!(
            from_headers(&headers(&[("user-agent", "curl/8.5.0")])),
            None
        );
        assert_eq!(
            from_headers(&headers(&[("user-agent", "Mozilla/5.0 WordPress/6.8")])),
            None,
            "it must start with WordPress/"
        );
    }

    #[tokio::test]
    async fn the_last_seen_version_is_kept_and_only_changes_are_written() {
        let db = crate::db::Db::open(":memory:").unwrap();
        let read =
            |db: crate::db::Db| async move { db.call(|c| settings::get(c, KEY)).await.unwrap() };
        assert_eq!(read(db.clone()).await, None);
        db.call(|c| note(c, UNREPORTED)).await.unwrap();
        assert_eq!(read(db.clone()).await.as_deref(), Some(UNREPORTED));
        db.call(|c| note(c, "0.3.4-rc1")).await.unwrap();
        db.call(|c| note(c, "0.3.4-rc1")).await.unwrap();
        assert_eq!(read(db.clone()).await.as_deref(), Some("0.3.4-rc1"));
    }
}
