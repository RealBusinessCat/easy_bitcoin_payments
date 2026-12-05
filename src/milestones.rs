//! Milestones: how much this server has received, in round steps worth celebrating.
//!
//! The total is every payment counted to an order or invoice (the `payments` table), the same
//! figure Home shows as "Received so far". Money that could not be counted is not in it. This only
//! decides what is celebrated: nothing here moves or counts money.

use rusqlite::Connection;

use crate::error::AppError;
use crate::settings;

/// Settings key: the largest milestone the phone was already told about.
pub const ANNOUNCED_KEY: &str = "milestone_announced";

/// The marker for "your first payment" (any total above zero).
pub const FIRST_PAYMENT: i64 = 1;

/// The largest milestone reached by `total_sats`: 0 before the first payment, then the first
/// payment, 100,000, 500,000, 1,000,000 and every further million.
pub fn reached(total_sats: i64) -> i64 {
    match total_sats {
        t if t <= 0 => 0,
        t if t < 100_000 => FIRST_PAYMENT,
        t if t < 500_000 => 100_000,
        t if t < 1_000_000 => 500_000,
        t => (t / 1_000_000) * 1_000_000,
    }
}

/// Every payment counted to an order or invoice, added up.
pub fn received_total(conn: &Connection) -> Result<i64, AppError> {
    Ok(conn.query_row(
        "SELECT COALESCE(SUM(amount_sats), 0) FROM payments",
        [],
        |r| r.get::<_, i64>(0),
    )?)
}

/// What to do about the phone. `announced` is the stored value (None the first time ever).
/// Returns the value to store, if it changes, and whether to send the notice. The first time,
/// the milestone already reached is stored quietly, so a server that has been running for a while
/// does not celebrate the past. Pure.
pub fn to_announce(announced: Option<i64>, reached: i64) -> (Option<i64>, bool) {
    match announced {
        None => (Some(reached), false),
        Some(a) if reached > a => (Some(reached), true),
        Some(_) => (None, false),
    }
}

/// Decide and record in one step: true if a "milestone" notice should be queued now.
pub fn check_and_record(conn: &Connection) -> Result<bool, AppError> {
    let reached = reached(received_total(conn)?);
    let announced = settings::get(conn, ANNOUNCED_KEY)?.and_then(|v| v.parse::<i64>().ok());
    let (store, announce) = to_announce(announced, reached);
    if let Some(v) = store {
        settings::set(conn, ANNOUNCED_KEY, &v.to_string())?;
    }
    Ok(announce)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn milestones_are_the_first_payment_then_100k_500k_and_every_million() {
        assert_eq!(reached(-5), 0);
        assert_eq!(reached(0), 0);
        assert_eq!(reached(1), FIRST_PAYMENT);
        assert_eq!(reached(99_999), FIRST_PAYMENT);
        assert_eq!(reached(100_000), 100_000);
        assert_eq!(reached(499_999), 100_000);
        assert_eq!(reached(500_000), 500_000);
        assert_eq!(reached(999_999), 500_000);
        assert_eq!(reached(1_000_000), 1_000_000);
        assert_eq!(reached(1_999_999), 1_000_000);
        assert_eq!(reached(2_000_000), 2_000_000);
        assert_eq!(reached(7_345_678), 7_000_000);
    }

    #[test]
    fn the_phone_hears_of_a_new_milestone_once_and_never_of_the_past() {
        assert_eq!(
            to_announce(None, 100_000),
            (Some(100_000), false),
            "first look is quiet"
        );
        assert_eq!(to_announce(None, 0), (Some(0), false));
        assert_eq!(
            to_announce(Some(0), FIRST_PAYMENT),
            (Some(FIRST_PAYMENT), true)
        );
        assert_eq!(to_announce(Some(100_000), 500_000), (Some(500_000), true));
        assert_eq!(
            to_announce(Some(500_000), 500_000),
            (None, false),
            "only once"
        );
        assert_eq!(
            to_announce(Some(1_000_000), 500_000),
            (None, false),
            "never goes back"
        );
    }

    #[test]
    fn check_and_record_announces_each_milestone_once() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(
            "CREATE TABLE payments (id TEXT PRIMARY KEY, amount_sats INTEGER NOT NULL);",
        )
        .unwrap();
        let pay = |id: &str, sats: i64| {
            c.execute(
                "INSERT INTO payments (id, amount_sats) VALUES (?1, ?2)",
                rusqlite::params![id, sats],
            )
            .unwrap();
        };
        pay("a", 60_000);
        assert!(!check_and_record(&c).unwrap(), "the past is stored quietly");
        pay("b", 50_000);
        assert!(check_and_record(&c).unwrap(), "110,000 crosses 100,000");
        assert!(!check_and_record(&c).unwrap(), "and only once");
    }
}
