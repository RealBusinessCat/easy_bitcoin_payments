//! The shop's own look on the checkout page: an optional logo and an accent colour.
//!
//! The owner sets them on the Settings tab. The logo is stored in `settings` (hex), at most
//! 500 KB, and must really be a PNG, JPEG or WebP picture: the server reads the file's first bytes
//! and ignores what the browser says it is. SVG is refused (it can carry scripts). The picture is
//! served from this server (`/brand/logo`), so the checkout page loads nothing from anywhere else.
//! Nothing here touches money.

use rusqlite::Connection;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::error::AppError;
use crate::settings;

const LOGO_KEY: &str = "brand_logo_hex";
const ACCENT_KEY: &str = "brand_accent";
/// The largest logo accepted, in bytes.
pub const MAX_LOGO_BYTES: usize = 500 * 1024;

/// What a picture really is, from its first bytes. Only PNG, JPEG and WebP.
pub fn logo_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// Check an uploaded logo; returns its type.
pub fn check_logo(bytes: &[u8]) -> Result<&'static str, AppError> {
    if bytes.is_empty() {
        return Err(AppError::BadRequest("Choose a picture first.".into()));
    }
    if bytes.len() > MAX_LOGO_BYTES {
        return Err(AppError::BadRequest(
            "That picture is too big. Use one under 500 KB (a PNG, JPEG or WebP picture of your logo)."
                .into(),
        ));
    }
    logo_type(bytes).ok_or_else(|| AppError::BadRequest("Use a PNG, JPEG or WebP picture.".into()))
}

pub fn set_logo(conn: &Connection, bytes: &[u8]) -> Result<(), AppError> {
    check_logo(bytes)?;
    settings::set(conn, LOGO_KEY, &hex::encode(bytes))
}

pub fn clear_logo(conn: &Connection) -> Result<(), AppError> {
    settings::set(conn, LOGO_KEY, "")
}

/// The stored logo and its type, if there is one (checked again on the way out).
pub fn logo(conn: &Connection) -> Result<Option<(&'static str, Vec<u8>)>, AppError> {
    let Some(h) = settings::get(conn, LOGO_KEY)?.filter(|h| !h.is_empty()) else {
        return Ok(None);
    };
    let Ok(bytes) = hex::decode(h) else {
        return Ok(None);
    };
    Ok(logo_type(&bytes).map(|t| (t, bytes)))
}

/// A short fingerprint of the picture, so a new logo gets a new address and no old copy is shown.
pub fn logo_version(bytes: &[u8]) -> String {
    hex::encode(&Sha256::digest(bytes)[..6])
}

/// A plain colour code like `#1a7f5a` (lower case), or nothing.
pub fn valid_accent(s: &str) -> Option<String> {
    let s = s.trim();
    let hex = s.strip_prefix('#')?;
    (hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit())).then(|| s.to_ascii_lowercase())
}

/// Set the accent colour, or go back to the standard orange with `None`.
pub fn set_accent(conn: &Connection, accent: Option<&str>) -> Result<(), AppError> {
    match accent.map(str::trim).filter(|a| !a.is_empty()) {
        None => settings::set(conn, ACCENT_KEY, ""),
        Some(a) => {
            let a = valid_accent(a)
                .ok_or_else(|| AppError::BadRequest("Use a colour code like #1a7f5a.".into()))?;
            settings::set(conn, ACCENT_KEY, &a)
        }
    }
}

pub fn accent(conn: &Connection) -> Result<Option<String>, AppError> {
    Ok(settings::get(conn, ACCENT_KEY)?.and_then(|a| valid_accent(&a)))
}

/// Relative luminance (0.0 = black, 1.0 = white) of a valid `#rrggbb` colour.
fn luminance(accent: &str) -> Option<f64> {
    let hex = accent.strip_prefix('#')?;
    if hex.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()? as f64;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()? as f64;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()? as f64;
    Some((0.2126 * r + 0.7152 * g + 0.0722 * b) / 255.0)
}

/// Readable button text colour for a `#rrggbb` accent colour.
pub fn on_accent(accent: &str) -> &'static str {
    match luminance(accent) {
        Some(l) if l < 0.55 => "#ffffff",
        _ => "#1d1530",
    }
}

/// True when a colour is so light it can look faint against white cards.
pub fn is_very_light(accent: &str) -> bool {
    luminance(accent).is_some_and(|l| l > 0.88)
}

/// What the checkout page is told.
pub fn view(conn: &Connection) -> Result<Value, AppError> {
    let logo = logo(conn)?.map(|(_, b)| format!("/brand/logo?v={}", logo_version(&b)));
    Ok(json!({ "accent": accent(conn)?, "logo": logo }))
}

/// What the Settings tab is told (adds contrast info and the shop's name for the live preview).
pub fn admin_view(conn: &Connection) -> Result<Value, AppError> {
    let acc = accent(conn)?;
    let logo = logo(conn)?.map(|(_, b)| format!("/brand/logo?v={}", logo_version(&b)));
    let eff = acc.as_deref().unwrap_or("#ff8a00");
    let store_name: Option<String> = conn
        .query_row(
            "SELECT name FROM stores ORDER BY created_at LIMIT 1",
            [],
            |r| r.get(0),
        )
        .ok();
    Ok(json!({
        "accent": acc,
        "logo": logo,
        "on_accent": on_accent(eff),
        "very_light": is_very_light(eff),
        "store_name": store_name,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];

    #[test]
    fn only_real_png_jpeg_and_webp_pictures_are_taken() {
        assert_eq!(logo_type(PNG), Some("image/png"));
        assert_eq!(logo_type(&[0xFF, 0xD8, 0xFF, 0xE0, 0]), Some("image/jpeg"));
        assert_eq!(logo_type(b"RIFF\x10\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(
            logo_type(b"<svg xmlns='http://www.w3.org/2000/svg'><script/></svg>"),
            None
        );
        assert_eq!(logo_type(b"GIF89a"), None);
        assert_eq!(logo_type(b"RIFF\x10\0\0\0WAVE"), None);
        assert_eq!(logo_type(b""), None);
        assert!(check_logo(b"").is_err());
        assert!(check_logo(b"<html>").is_err());
        let mut big = PNG.to_vec();
        big.resize(MAX_LOGO_BYTES + 1, 0);
        assert!(check_logo(&big).is_err(), "too big");
        big.truncate(MAX_LOGO_BYTES);
        assert_eq!(check_logo(&big).unwrap(), "image/png");
    }

    #[test]
    fn any_bytes_are_checked_without_a_panic() {
        // A fixed-seed run over random inputs, like the other fuzz tests.
        let mut x: u64 = 0x5eed_b4a1;
        for len in 0..600 {
            let bytes: Vec<u8> = (0..len)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    (x & 0xff) as u8
                })
                .collect();
            let _ = check_logo(&bytes);
        }
    }

    #[test]
    fn accent_colours_are_plain_six_digit_codes() {
        assert_eq!(valid_accent("#1A7F5A").as_deref(), Some("#1a7f5a"));
        assert_eq!(valid_accent(" #ff8a00 ").as_deref(), Some("#ff8a00"));
        for bad in [
            "1a7f5a",
            "#fff",
            "#12345g",
            "#1234567",
            "red",
            "#ff8a00;background:url(x)",
            "",
        ] {
            assert_eq!(valid_accent(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_logo_and_colour_are_stored_shown_and_removed() {
        let c = Connection::open_in_memory().unwrap();
        assert_eq!(view(&c).unwrap(), json!({"accent": null, "logo": null}));
        set_logo(&c, PNG).unwrap();
        set_accent(&c, Some("#1A7F5A")).unwrap();
        let v = view(&c).unwrap();
        assert_eq!(v["accent"], "#1a7f5a");
        assert_eq!(v["logo"], format!("/brand/logo?v={}", logo_version(PNG)));
        assert_eq!(logo(&c).unwrap(), Some(("image/png", PNG.to_vec())));
        assert!(
            set_logo(&c, b"<svg/>").is_err(),
            "a refused upload keeps the old logo"
        );
        assert_eq!(logo(&c).unwrap().unwrap().1, PNG.to_vec());
        assert!(set_accent(&c, Some("blue")).is_err());
        clear_logo(&c).unwrap();
        set_accent(&c, None).unwrap();
        assert_eq!(view(&c).unwrap(), json!({"accent": null, "logo": null}));
    }

    #[test]
    fn contrast_and_admin_view_help_the_live_preview() {
        assert_eq!(on_accent("#1a3f8f"), "#ffffff");
        assert_eq!(on_accent("#ff8a00"), "#1d1530");
        assert_eq!(on_accent("invalid"), "#1d1530");
        assert!(is_very_light("#f8f9fa"));
        assert!(!is_very_light("#ff8a00"));
        let c = Connection::open_in_memory().unwrap();
        set_accent(&c, Some("#1a3f8f")).unwrap();
        let v = admin_view(&c).unwrap();
        assert_eq!(v["accent"], "#1a3f8f");
        assert_eq!(v["on_accent"], "#ffffff");
        assert_eq!(v["very_light"], false);
    }
}
