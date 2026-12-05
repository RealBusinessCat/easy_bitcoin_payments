//! Which money Home shows next to sats: "1,000 sats (€0.38)".
//!
//! Display only. Nothing here changes what a customer pays, how an order is
//! priced, or what the bookkeeping files say (those keep the currency each
//! payment was made in).
//!
//! The owner can choose one of the currencies the server already looks up
//! prices for (`crate::rates::CURRENCIES`). Until they do, Home uses the
//! currency their shop's orders are usually priced in, and USD when there
//! are none yet.

use rusqlite::Connection;
use serde_json::{json, Value};

use crate::error::AppError;
use crate::rates::{RateService, CURRENCIES};

pub const KEY: &str = "display_currency";

fn supported(code: &str) -> Option<&'static str> {
    let up = code.trim().to_ascii_uppercase();
    CURRENCIES.iter().copied().find(|c| *c == up)
}

/// The currency the owner chose, if any (and still supported).
pub fn chosen(conn: &Connection) -> Result<Option<&'static str>, AppError> {
    Ok(crate::settings::get(conn, KEY)?
        .as_deref()
        .and_then(supported))
}

/// The supported currency most of the shop's orders were priced in
/// (newest wins a tie); `None` when no order had a currency.
pub fn shop_usual(conn: &Connection) -> Result<Option<&'static str>, AppError> {
    let has_table: bool = conn.query_row(
        "SELECT COUNT(*) > 0 FROM sqlite_master WHERE type = 'table' AND name = 'invoices'",
        [],
        |r| r.get(0),
    )?;
    if !has_table {
        return Ok(None);
    }
    let mut stmt = conn.prepare(
        "SELECT UPPER(fiat_currency) FROM invoices \
         WHERE fiat_currency IS NOT NULL AND fiat_currency != '' \
         GROUP BY UPPER(fiat_currency) ORDER BY COUNT(*) DESC, MAX(created_at) DESC",
    )?;
    let codes = stmt.query_map([], |r| r.get::<_, String>(0))?;
    for code in codes {
        if let Some(c) = supported(&code?) {
            return Ok(Some(c));
        }
    }
    Ok(None)
}

/// The currency to show and why: "chosen", "shop" or "default".
pub fn resolve(conn: &Connection) -> Result<(&'static str, &'static str), AppError> {
    if let Some(c) = chosen(conn)? {
        return Ok((c, "chosen"));
    }
    if let Some(c) = shop_usual(conn)? {
        return Ok((c, "shop"));
    }
    Ok(("USD", "default"))
}

/// Choose a currency, or `None` to go back to the automatic choice.
pub fn set(conn: &Connection, code: Option<&str>) -> Result<(), AppError> {
    match code {
        None => {
            // Reading first makes sure the settings table exists.
            if crate::settings::get(conn, KEY)?.is_some() {
                conn.execute("DELETE FROM settings WHERE key = ?1", [KEY])?;
            }
            Ok(())
        }
        Some(c) => {
            let c = supported(c).ok_or_else(|| {
                AppError::BadRequest(format!(
                    "Choose one of these currencies: {}.",
                    CURRENCIES.join(", ")
                ))
            })?;
            crate::settings::set(conn, KEY, c)
        }
    }
}

/// What Home needs: the code, why it was picked, its price per bitcoin
/// (null when no recent price: then only sats are shown) and the choices.
pub fn view(conn: &Connection, rates: &RateService) -> Result<Value, AppError> {
    let (code, source) = resolve(conn)?;
    Ok(json!({
        "code": code,
        "source": source,
        "per_btc": rates.quote(code).ok().map(|q| q.fiat_per_btc),
        "choices": CURRENCIES,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(
            "CREATE TABLE invoices (id TEXT PRIMARY KEY, fiat_currency TEXT, created_at INTEGER NOT NULL);",
        )
        .unwrap();
        c
    }

    #[test]
    fn with_nothing_known_home_shows_dollars() {
        let c = db();
        assert_eq!(resolve(&c).unwrap(), ("USD", "default"));
        let bare = Connection::open_in_memory().unwrap();
        assert_eq!(resolve(&bare).unwrap(), ("USD", "default"));
    }

    #[test]
    fn the_shops_usual_currency_is_used_until_the_owner_chooses() {
        let c = db();
        c.execute_batch(
            "INSERT INTO invoices VALUES ('a','eur',1),('b','EUR',2),('c','USD',3),('d',NULL,4),('e','XYZ',5),('f','XYZ',6),('g','XYZ',7);",
        )
        .unwrap();
        // XYZ is the most common but not a currency the server prices, so EUR wins.
        assert_eq!(resolve(&c).unwrap(), ("EUR", "shop"));
        set(&c, Some("gbp")).unwrap();
        assert_eq!(resolve(&c).unwrap(), ("GBP", "chosen"));
        set(&c, None).unwrap();
        assert_eq!(resolve(&c).unwrap(), ("EUR", "shop"));
    }

    #[test]
    fn only_currencies_the_server_prices_can_be_chosen() {
        let c = db();
        assert!(set(&c, Some("BTC")).is_err());
        assert!(set(&c, Some("")).is_err());
        assert!(set(&c, Some("<b>")).is_err());
        crate::settings::set(&c, KEY, "XYZ").unwrap();
        assert_eq!(
            resolve(&c).unwrap(),
            ("USD", "default"),
            "a stored value no longer supported is ignored"
        );
    }

    #[test]
    fn the_price_is_for_the_shown_currency_or_null() {
        let c = db();
        set(&c, Some("EUR")).unwrap();
        let rates = RateService::seeded_for_tests(&[("USD", 65_000.0), ("EUR", 60_000.0)]);
        let v = view(&c, &rates).unwrap();
        assert_eq!(v["code"], "EUR");
        assert_eq!(v["per_btc"], 60_000.0);
        assert_eq!(v["choices"].as_array().unwrap().len(), CURRENCIES.len());
        set(&c, Some("JPY")).unwrap();
        assert!(view(&c, &rates).unwrap()["per_btc"].is_null());
    }
}
