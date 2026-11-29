//! Accounting exports: files a bookkeeping program or a spreadsheet can take in.
//!
//! - **QuickBooks** (bank-statement upload, three columns: Date, Description, Amount).
//! - **Xero** (bank-statement import: Date, Amount, Payee, Description, Reference).
//! - **Monthly statement**: one line per month with the payments, their value, and the
//!   transfers to the owner's own wallet.
//!
//! These are new files next to the existing CSV downloads, which are not changed.
//! Nothing new is stored: each payment's value comes from the price kept with its
//! invoice when it was made (an invoice priced in a currency keeps its amount and
//! the bitcoin price used). An invoice made in sats has no price kept, so it cannot
//! be given a value: it is left out of the QuickBooks and Xero files (so they import
//! cleanly) and counted, and the monthly statement still lists its sats.
//!
//! Money values are worked out in whole cents with integer arithmetic, never floats.

use std::collections::{BTreeMap, HashMap};

use crate::models::Invoice;
use crate::routes::invoices::csv_cell;

/// How dates are written in the bookkeeping files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateStyle {
    /// 2026-11-28
    Iso,
    /// 11/28/2026 (QuickBooks in the US)
    Us,
    /// 28/11/2026 (most other countries)
    Intl,
}

impl DateStyle {
    pub fn parse(s: Option<&str>) -> Self {
        match s {
            Some("us") => DateStyle::Us,
            Some("intl") => DateStyle::Intl,
            _ => DateStyle::Iso,
        }
    }
}

/// A unix time as a local calendar date, `tz_minutes` east of UTC (the owner's
/// browser says which). Returns (year, month, day).
pub fn local_date(ts: i64, tz_minutes: i64) -> (i32, u32, u32) {
    use chrono::Datelike;
    let tz = tz_minutes.clamp(-14 * 60, 14 * 60);
    let d = chrono::DateTime::from_timestamp(ts.saturating_add(tz * 60), 0)
        .unwrap_or_default()
        .date_naive();
    (d.year(), d.month(), d.day())
}

pub fn fmt_date(ts: i64, tz_minutes: i64, style: DateStyle) -> String {
    let (y, m, d) = local_date(ts, tz_minutes);
    match style {
        DateStyle::Iso => format!("{y:04}-{m:02}-{d:02}"),
        DateStyle::Us => format!("{m:02}/{d:02}/{y:04}"),
        DateStyle::Intl => format!("{d:02}/{m:02}/{y:04}"),
    }
}

/// "2026-11" for the monthly statement.
pub fn month_key(ts: i64, tz_minutes: i64) -> String {
    let (y, m, _) = local_date(ts, tz_minutes);
    format!("{y:04}-{m:02}")
}

/// A plain decimal ("1234", "1234.5", "1234.56") as whole cents, rounded half up
/// from the third decimal. `None` for anything else (signs, letters, empty).
pub fn cents(s: &str) -> Option<i128> {
    let s = s.trim();
    let (whole, frac) = s.split_once('.').unwrap_or((s, ""));
    if whole.is_empty() && frac.is_empty() {
        return None;
    }
    if !whole.bytes().all(|b| b.is_ascii_digit()) || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if whole.len() > 24 {
        return None;
    }
    let w: i128 = if whole.is_empty() {
        0
    } else {
        whole.parse().ok()?
    };
    let f = frac.as_bytes();
    let digit = |i: usize| f.get(i).map(|b| i128::from(b - b'0')).unwrap_or(0);
    let mut c = w * 100 + digit(0) * 10 + digit(1);
    if digit(2) >= 5 {
        c += 1;
    }
    Some(c)
}

/// Cents as "1234.56".
pub fn fmt_cents(c: i128) -> String {
    let sign = if c < 0 { "-" } else { "" };
    let a = c.abs();
    format!("{sign}{}.{:02}", a / 100, a % 100)
}

/// What the counted sats of an invoice were worth, in cents of its own currency:
/// exactly its price when paid in full, otherwise the counted sats at the price
/// kept with it. `None` when nothing was counted or no price was kept.
pub fn value_cents(inv: &Invoice) -> Option<i128> {
    if inv.paid_sats <= 0 {
        return None;
    }
    inv.fiat_currency.as_deref().filter(|c| !c.is_empty())?;
    if inv.paid_sats == inv.amount_sats {
        if let Some(c) = inv.fiat_amount.as_deref().and_then(cents) {
            return Some(c);
        }
    }
    let rate = inv.rate.as_deref().and_then(cents)?; // cents per bitcoin
    let num = i128::from(inv.paid_sats) * rate;
    Some((num + 50_000_000) / 100_000_000)
}

/// One payment as the bookkeeping files see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub at: i64,
    pub sats: i64,
    /// The invoice's own currency, when it was priced in one.
    pub currency: Option<String>,
    pub value_cents: Option<i128>,
    pub description: String,
    pub payee: String,
    pub reference: String,
}

/// The payments (invoices with counted sats), oldest first. `labels` are the
/// owner's invoice numbers and customer names.
pub fn lines(
    invoices: &[Invoice],
    labels: &HashMap<String, (Option<String>, Option<String>)>,
) -> Vec<Line> {
    let mut out: Vec<Line> = invoices
        .iter()
        .filter(|inv| inv.paid_sats > 0)
        .map(|inv| {
            let (number, name) = labels
                .get(&inv.id)
                .map(|(n, c)| (n.clone().unwrap_or_default(), c.clone().unwrap_or_default()))
                .unwrap_or_default();
            let what = if !number.is_empty() {
                format!("invoice {number}")
            } else if let Some(o) = inv.order_id.as_deref().filter(|o| !o.is_empty()) {
                format!("order {o}")
            } else {
                format!("payment {}", inv.id)
            };
            let reference = if !number.is_empty() {
                number.clone()
            } else {
                inv.order_id.clone().unwrap_or_else(|| inv.id.clone())
            };
            Line {
                at: inv.paid_at.unwrap_or(inv.created_at),
                sats: inv.paid_sats,
                currency: inv.fiat_currency.clone().filter(|c| !c.is_empty()),
                value_cents: value_cents(inv),
                description: format!(
                    "Bitcoin payment, {what} ({} sats)",
                    group_digits(inv.paid_sats)
                ),
                payee: name,
                reference,
            }
        })
        .collect();
    out.sort_by_key(|l| l.at);
    out
}

fn group_digits(n: i64) -> String {
    let s = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    if n < 0 {
        out.insert(0, '-');
    }
    out
}

/// Which lines fall in the chosen dates (local, inclusive; "YYYY-MM-DD" or none).
pub fn in_range(l: &Line, tz: i64, from: Option<&str>, to: Option<&str>) -> bool {
    let day = fmt_date(l.at, tz, DateStyle::Iso);
    from.is_none_or(|f| day.as_str() >= f) && to.is_none_or(|t| day.as_str() <= t)
}

/// What a bookkeeping file holds and what it had to leave out.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Made {
    pub csv: String,
    pub included: usize,
    /// Payments in another currency than the one chosen.
    pub other_currency: usize,
    /// Payments with no price kept (made in sats).
    pub without_price: usize,
}

fn pick<'a>(lines: &'a [Line], currency: &str, made: &mut Made) -> Vec<(&'a Line, i128)> {
    let mut v = Vec::new();
    for l in lines {
        match (&l.currency, l.value_cents) {
            (Some(c), Some(val)) if c.eq_ignore_ascii_case(currency) => v.push((l, val)),
            (Some(c), _) if !c.eq_ignore_ascii_case(currency) => made.other_currency += 1,
            _ => made.without_price += 1,
        }
    }
    made.included = v.len();
    v
}

/// QuickBooks bank-statement file: Date, Description, Amount (money in is positive).
pub fn quickbooks(lines: &[Line], currency: &str, tz: i64, style: DateStyle) -> Made {
    let mut made = Made::default();
    let mut csv = String::from("Date,Description,Amount\r\n");
    for (l, val) in pick(lines, currency, &mut made) {
        csv.push_str(&format!(
            "{},{},{}\r\n",
            fmt_date(l.at, tz, style),
            csv_cell(&l.description),
            fmt_cents(val)
        ));
    }
    made.csv = csv;
    made
}

/// Xero bank-statement file: Date, Amount, Payee, Description, Reference.
pub fn xero(lines: &[Line], currency: &str, tz: i64, style: DateStyle) -> Made {
    let mut made = Made::default();
    let mut csv = String::from("Date,Amount,Payee,Description,Reference\r\n");
    for (l, val) in pick(lines, currency, &mut made) {
        csv.push_str(&format!(
            "{},{},{},{},{}\r\n",
            fmt_date(l.at, tz, style),
            fmt_cents(val),
            csv_cell(&l.payee),
            csv_cell(&l.description),
            csv_cell(&l.reference)
        ));
    }
    made.csv = csv;
    made
}

/// Monthly statement: per month, the payments and their value in `currency`, what
/// could not be valued in it, and the transfers to the owner's own wallet
/// (`transfers`: (time, sats) of transfers that went out).
pub fn monthly(lines: &[Line], transfers: &[(i64, i64)], currency: &str, tz: i64) -> String {
    #[derive(Default)]
    struct Month {
        payments: u64,
        sats: i64,
        value: i128,
        other: u64,
        unpriced: u64,
        unpriced_sats: i64,
        transfers: u64,
        transfer_sats: i64,
    }
    let mut months: BTreeMap<String, Month> = BTreeMap::new();
    for l in lines {
        let m = months.entry(month_key(l.at, tz)).or_default();
        m.payments += 1;
        m.sats += l.sats;
        match (&l.currency, l.value_cents) {
            (Some(c), Some(v)) if c.eq_ignore_ascii_case(currency) => m.value += v,
            (Some(c), _) if !c.eq_ignore_ascii_case(currency) => m.other += 1,
            _ => {
                m.unpriced += 1;
                m.unpriced_sats += l.sats;
            }
        }
    }
    for (at, sats) in transfers {
        let m = months.entry(month_key(*at, tz)).or_default();
        m.transfers += 1;
        m.transfer_sats += sats;
    }
    let cur = csv_cell(currency);
    let mut csv = String::from(
        "\u{feff}month,payments,received_sats,value,currency,payments_in_other_currencies,payments_without_price,sats_without_price,transfers_to_your_wallet,transfer_sats\r\n",
    );
    for (k, m) in months {
        csv.push_str(&format!(
            "{k},{},{},{},{cur},{},{},{},{},{}\r\n",
            m.payments,
            m.sats,
            fmt_cents(m.value),
            m.other,
            m.unpriced,
            m.unpriced_sats,
            m.transfers,
            m.transfer_sats
        ));
    }
    csv
}

/// The currencies the payments were priced in, most used first (for the menu).
pub fn currencies(lines: &[Line]) -> Vec<(String, usize)> {
    let mut count: HashMap<String, usize> = HashMap::new();
    for l in lines {
        if let Some(c) = &l.currency {
            *count.entry(c.to_ascii_uppercase()).or_default() += 1;
        }
    }
    let mut v: Vec<_> = count.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::InvoiceStatus;

    fn inv(id: &str, amount: i64, paid: i64, fiat: Option<(&str, &str, &str)>, at: i64) -> Invoice {
        Invoice {
            id: id.into(),
            store_id: "s".into(),
            order_id: Some(format!("wc-{id}")),
            status: InvoiceStatus::Paid,
            amount_sats: amount,
            fiat_currency: fiat.map(|f| f.0.to_string()),
            fiat_amount: fiat.map(|f| f.1.to_string()),
            rate: fiat.map(|f| f.2.to_string()),
            rate_source: None,
            rate_locked_at: None,
            ark_address: "ark1qx".into(),
            expires_at: 0,
            paid_at: Some(at),
            paid_sats: paid,
            confs_required: 1,
            metadata_json: "{}".into(),
            created_at: at - 60,
        }
    }

    #[test]
    fn decimals_become_exact_cents() {
        assert_eq!(cents("25"), Some(2500));
        assert_eq!(cents("25.5"), Some(2550));
        assert_eq!(cents("25.50"), Some(2550));
        assert_eq!(cents("0.004"), Some(0));
        assert_eq!(cents("0.005"), Some(1));
        assert_eq!(cents("67000.00"), Some(6_700_000));
        assert_eq!(cents(".5"), Some(50));
        for bad in ["", ".", "-1", "1e3", "abc", "1,000", "1.2.3"] {
            assert_eq!(cents(bad), None, "{bad:?}");
        }
        assert_eq!(fmt_cents(123_456), "1234.56");
        assert_eq!(fmt_cents(5), "0.05");
        assert_eq!(fmt_cents(-250), "-2.50");
    }

    #[test]
    fn a_payment_is_worth_its_price_or_its_sats_at_the_kept_price() {
        // Paid in full: exactly the price asked.
        assert_eq!(
            value_cents(&inv(
                "a",
                25_000,
                25_000,
                Some(("USD", "16.75", "67000.00")),
                0
            )),
            Some(1675)
        );
        // Part paid: the counted sats at the kept price (10,000 sats at 67,000 = 6.70).
        assert_eq!(
            value_cents(&inv(
                "b",
                25_000,
                10_000,
                Some(("USD", "16.75", "67000.00")),
                0
            )),
            Some(670)
        );
        // Paid a little over: the counted sats at the kept price (rounded to the cent).
        assert_eq!(
            value_cents(&inv(
                "c",
                25_000,
                25_001,
                Some(("USD", "16.75", "67000.00")),
                0
            )),
            Some(1675)
        );
        // Made in sats: no price kept, no value.
        assert_eq!(value_cents(&inv("d", 25_000, 25_000, None, 0)), None);
        // Nothing counted: no value.
        assert_eq!(
            value_cents(&inv("e", 25_000, 0, Some(("USD", "16.75", "67000.00")), 0)),
            None
        );
    }

    #[test]
    fn dates_follow_the_owners_day_and_chosen_style() {
        let t = 1_795_921_755; // 2026-11-29 03:09:15 UTC
        assert_eq!(fmt_date(t, 0, DateStyle::Iso), "2026-11-29");
        assert_eq!(
            fmt_date(t, -8 * 60, DateStyle::Iso),
            "2026-11-28",
            "Pacific: still the 28th"
        );
        assert_eq!(fmt_date(t, -8 * 60, DateStyle::Us), "11/28/2026");
        assert_eq!(fmt_date(t, -8 * 60, DateStyle::Intl), "28/11/2026");
        assert_eq!(month_key(t, 0), "2026-11");
        assert_eq!(DateStyle::parse(Some("us")), DateStyle::Us);
        assert_eq!(DateStyle::parse(Some("nonsense")), DateStyle::Iso);
    }

    fn sample() -> Vec<Line> {
        let mut labels = HashMap::new();
        labels.insert(
            "m1".to_string(),
            (Some("7".to_string()), Some("Sam, \"Plumbing\"".to_string())),
        );
        let invs = vec![
            inv(
                "w1",
                25_000,
                25_000,
                Some(("USD", "16.75", "67000.00")),
                1_795_000_000,
            ),
            inv(
                "m1",
                10_000,
                10_000,
                Some(("USD", "6.70", "67000.00")),
                1_795_100_000,
            ),
            inv(
                "e1",
                30_000,
                30_000,
                Some(("EUR", "18.60", "62000.00")),
                1_795_200_000,
            ),
            inv("s1", 5_000, 5_000, None, 1_795_300_000),
            inv(
                "z1",
                5_000,
                0,
                Some(("USD", "3.35", "67000.00")),
                1_795_400_000,
            ),
        ];
        lines(&invs, &labels)
    }

    #[test]
    fn quickbooks_and_xero_files_have_their_columns_and_leave_out_what_they_cannot_value() {
        let l = sample();
        assert_eq!(l.len(), 4, "the unpaid invoice is not a payment");
        let q = quickbooks(&l, "USD", 0, DateStyle::Us);
        let rows: Vec<&str> = q.csv.lines().collect();
        assert_eq!(rows[0], "Date,Description,Amount");
        assert_eq!(rows.len(), 3);
        assert!(
            rows[1].ends_with(",16.75") && rows[1].contains("order wc-w1"),
            "{}",
            rows[1]
        );
        assert!(
            rows[2].contains("invoice 7") && rows[2].ends_with(",6.70"),
            "{}",
            rows[2]
        );
        assert_eq!((q.included, q.other_currency, q.without_price), (2, 1, 1));

        let x = xero(&l, "usd", 0, DateStyle::Intl);
        let rows: Vec<&str> = x.csv.lines().collect();
        assert_eq!(rows[0], "Date,Amount,Payee,Description,Reference");
        assert!(
            rows[2].contains("\"Sam, \"\"Plumbing\"\"\""),
            "names are quoted: {}",
            rows[2]
        );
        assert!(
            rows[2].ends_with(",7"),
            "the invoice number is the reference: {}",
            rows[2]
        );
        let e = xero(&l, "EUR", 0, DateStyle::Iso);
        assert_eq!((e.included, e.other_currency, e.without_price), (1, 2, 1));
    }

    #[test]
    fn a_name_that_looks_like_a_formula_cannot_run_in_a_spreadsheet() {
        let mut labels = HashMap::new();
        labels.insert(
            "m1".to_string(),
            (None, Some("=HYPERLINK(\"http://x\")".to_string())),
        );
        let l = lines(
            &[inv(
                "m1",
                1_000,
                1_000,
                Some(("USD", "1.00", "100000.00")),
                1_795_000_000,
            )],
            &labels,
        );
        let x = xero(&l, "USD", 0, DateStyle::Iso);
        assert!(x.csv.contains("'=HYPERLINK"), "{}", x.csv);
    }

    #[test]
    fn the_monthly_statement_adds_up_by_month() {
        let l = sample();
        let csv = monthly(
            &l,
            &[(1_795_050_000, 20_000), (1_795_350_000, 9_000)],
            "USD",
            0,
        );
        let rows: Vec<&str> = csv.lines().collect();
        assert!(rows[0].contains("month,payments,received_sats,value,currency"));
        // All of the sample falls in November 2026.
        assert_eq!(rows.len(), 2, "{csv}");
        assert_eq!(rows[1], "2026-11,4,70000,23.45,USD,1,1,5000,2,29000");
    }

    #[test]
    fn dates_can_be_limited_and_currencies_are_listed_most_used_first() {
        let l = sample();
        let tz = 0;
        let first = fmt_date(l[0].at, tz, DateStyle::Iso);
        let kept: Vec<_> = l
            .iter()
            .filter(|x| in_range(x, tz, Some(&first), Some(&first)))
            .collect();
        assert_eq!(kept.len(), 1);
        assert_eq!(
            currencies(&l),
            vec![("USD".to_string(), 2), ("EUR".to_string(), 1)]
        );
    }
}
