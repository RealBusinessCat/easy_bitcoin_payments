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
//! the bitcoin price used). Every paid invoice is in the files. A payment that was
//! not priced in the chosen currency (made in sats, or priced in another currency)
//! gets a good-faith estimate instead: the market price kept when an invoice made in
//! sats was made, or else the nearest bitcoin price on record in that currency (no
//! more than three days away). Each estimate is labelled "estimated value: please
//! check" in the file, followed by the price used and how it was found. A
//! payment with no price on record anywhere near it is still in the files, with no
//! value (the amount is left blank) and a note that the owner has to look the price up.
//! No payment is ever left out.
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
    /// The market price kept when an invoice made in sats was made: currency,
    /// cents per bitcoin, and when. This is not a price the owner set.
    pub kept: Option<(String, i128, i64)>,
    pub description: String,
    pub payee: String,
    pub reference: String,
}

/// The market price kept in an invoice's `metadata_json` when it was made in sats
/// (`est_price`: currency, rate and time), if any.
fn kept_price(inv: &Invoice) -> Option<(String, i128, i64)> {
    let v: serde_json::Value = serde_json::from_str(&inv.metadata_json).ok()?;
    let e = v.get("est_price")?;
    let currency = e.get("currency")?.as_str()?.trim().to_ascii_uppercase();
    if currency.len() != 3 {
        return None;
    }
    let rate = cents(e.get("rate")?.as_str()?).filter(|r| *r > 0)?;
    let at = e
        .get("at")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(inv.created_at);
    Some((currency, rate, at))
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
                kept: kept_price(inv),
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

/// A bitcoin price on record: when, in which currency, and cents per bitcoin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RatePoint {
    pub at: i64,
    pub currency: String,
    pub cents_per_btc: i128,
}

impl RatePoint {
    /// From stored text such as "59083.19". `None` unless it is a plain positive
    /// decimal and the currency is a three-letter code.
    pub fn from_text(at: i64, currency: &str, rate: &str) -> Option<RatePoint> {
        let cents_per_btc = cents(rate).filter(|c| *c > 0)?;
        let currency = currency.trim().to_ascii_uppercase();
        if currency.len() != 3 {
            return None;
        }
        Some(RatePoint {
            at,
            currency,
            cents_per_btc,
        })
    }
}

/// The recorded prices plus the prices kept with invoices made in sats, in a fixed
/// order (so the nearest price is always the same one). Call it with ALL the
/// payments, before choosing dates, so a price just outside the dates still counts.
pub fn merged_points(lines: &[Line], points: &[RatePoint]) -> Vec<RatePoint> {
    let mut v: Vec<RatePoint> = points.to_vec();
    for l in lines {
        if let Some((c, rate, at)) = &l.kept {
            v.push(RatePoint {
                at: *at,
                currency: c.clone(),
                cents_per_btc: *rate,
            });
        }
    }
    v.sort_by(|a, b| {
        (a.at, &a.currency, a.cents_per_btc).cmp(&(b.at, &b.currency, b.cents_per_btc))
    });
    v
}

/// How a payment's value in the chosen currency was reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Basis {
    /// The price the payment was made at, in the chosen currency.
    Exact,
    /// The market price kept when an invoice made in sats was made.
    Kept,
    /// The nearest bitcoin price on record: `secs` after (positive) or before
    /// (negative) the payment.
    Nearest { secs: i64 },
}

/// A payment with its value in the chosen currency.
#[derive(Debug, Clone)]
pub struct Valued<'a> {
    pub line: &'a Line,
    pub cents: i128,
    pub basis: Basis,
    /// Cents per bitcoin used, for an estimate.
    pub rate_cents: Option<i128>,
}

/// The furthest a recorded price may be from a payment to be used as an estimate.
pub const MAX_GAP_SECS: i64 = 3 * 86_400;

/// What the label for an estimate says in the files.
pub const ESTIMATE_TAG: &str = "estimated value: please check";

/// What `sats` are worth at `rate_cents` per bitcoin, in cents. `None` if the sum is
/// too big to hold, so an absurd stored price gives "no price" for that payment
/// instead of a wrong number.
fn sats_at(sats: i64, rate_cents: i128) -> Option<i128> {
    i128::from(sats)
        .checked_mul(rate_cents)?
        .checked_add(50_000_000)
        .map(|n| n / 100_000_000)
}

/// The value of one payment in `currency`: exact when it was priced in that
/// currency, otherwise an estimate from the price kept with it or the nearest price
/// on record (`points` as returned by [`merged_points`]). `None` when there is none.
pub fn value_in<'a>(l: &'a Line, points: &[RatePoint], currency: &str) -> Option<Valued<'a>> {
    if let (Some(c), Some(v)) = (&l.currency, l.value_cents) {
        if c.eq_ignore_ascii_case(currency) {
            return Some(Valued {
                line: l,
                cents: v,
                basis: Basis::Exact,
                rate_cents: None,
            });
        }
    }
    if l.sats <= 0 {
        return None;
    }
    if let Some((c, rate, _)) = &l.kept {
        if c.eq_ignore_ascii_case(currency) {
            // A kept price too big to use is skipped (the nearest usable price
            // on record is tried instead).
            if let Some(cents) = sats_at(l.sats, *rate) {
                return Some(Valued {
                    line: l,
                    cents,
                    basis: Basis::Kept,
                    rate_cents: Some(*rate),
                });
            }
        }
    }
    let mut best: Option<(i64, &RatePoint)> = None;
    for p in points
        .iter()
        .filter(|p| p.currency.eq_ignore_ascii_case(currency))
        // A price too big to use for this payment is not a candidate.
        .filter(|p| sats_at(l.sats, p.cents_per_btc).is_some())
    {
        let gap = (p.at - l.at).abs();
        if gap <= MAX_GAP_SECS && best.is_none_or(|(g, _)| gap < g) {
            best = Some((gap, p));
        }
    }
    let (_, p) = best?;
    Some(Valued {
        line: l,
        cents: sats_at(l.sats, p.cents_per_btc)?,
        basis: Basis::Nearest { secs: p.at - l.at },
        rate_cents: Some(p.cents_per_btc),
    })
}

/// In words, for the label on an estimate.
pub fn basis_words(b: Basis) -> String {
    match b {
        Basis::Exact => "the price it was made at".to_string(),
        Basis::Kept => "market price kept when the invoice was made".to_string(),
        Basis::Nearest { secs } => {
            let h = secs.abs() / 3600;
            if h == 0 {
                "nearest price on record, within the hour".to_string()
            } else {
                format!(
                    "nearest price on record, about {h} hour{} {} the payment",
                    if h == 1 { "" } else { "s" },
                    if secs < 0 { "before" } else { "after" }
                )
            }
        }
    }
}

/// How many payments have an estimated value in `currency`, and how many have no
/// value at all (no price on record near them).
pub fn estimate_counts(lines: &[Line], points: &[RatePoint], currency: &str) -> (usize, usize) {
    let (mut estimated, mut none) = (0, 0);
    for l in lines {
        match value_in(l, points, currency) {
            Some(v) if v.basis != Basis::Exact => estimated += 1,
            Some(_) => {}
            None => none += 1,
        }
    }
    (estimated, none)
}

/// What a bookkeeping file holds and what it had to leave out.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Made {
    pub csv: String,
    /// How many payments are in the file (every payment in the chosen dates).
    pub included: usize,
    /// Of those, how many have an estimated value (labelled in the file).
    pub estimated: usize,
    /// Of those, how many have no value at all because no price on record is near
    /// them: the amount is blank and the owner has to look the price up.
    pub without_price: usize,
}

/// What the file says about a payment that has no value.
pub const NO_PRICE_TAG: &str = "value not found: please look up the price for this date";

/// Every payment with its value in `currency`, or `None` when no price is on record
/// near enough to value it. Counts what it finds in `made`.
fn pick<'a>(
    lines: &'a [Line],
    points: &[RatePoint],
    currency: &str,
    made: &mut Made,
) -> Vec<(&'a Line, Option<Valued<'a>>)> {
    let mut v = Vec::new();
    for l in lines {
        let x = value_in(l, points, currency);
        match &x {
            Some(x) if x.basis != Basis::Exact => made.estimated += 1,
            Some(_) => {}
            None => made.without_price += 1,
        }
        v.push((l, x));
    }
    made.included = v.len();
    v
}

/// The description with the label added where the value is a guess or is missing.
/// An estimate says which price it used and how it was found, so it can be checked.
fn labelled(l: &Line, x: Option<&Valued>, currency: &str) -> String {
    match x {
        Some(x) if x.basis == Basis::Exact => l.description.clone(),
        Some(x) => {
            let price = x
                .rate_cents
                .map(|r| {
                    format!(
                        ", {} {} per bitcoin",
                        fmt_cents(r),
                        currency.to_ascii_uppercase()
                    )
                })
                .unwrap_or_default();
            format!(
                "{} ({ESTIMATE_TAG}; {}{price})",
                l.description,
                basis_words(x.basis)
            )
        }
        None => format!("{} ({NO_PRICE_TAG})", l.description),
    }
}

/// The amount cell: blank when there is no value.
fn amount(x: Option<&Valued>) -> String {
    x.map(|x| fmt_cents(x.cents)).unwrap_or_default()
}

/// QuickBooks bank-statement file: Date, Description, Amount (money in is positive).
pub fn quickbooks(
    lines: &[Line],
    points: &[RatePoint],
    currency: &str,
    tz: i64,
    style: DateStyle,
) -> Made {
    let mut made = Made::default();
    let mut csv = String::from("Date,Description,Amount\r\n");
    for (l, x) in pick(lines, points, currency, &mut made) {
        csv.push_str(&format!(
            "{},{},{}\r\n",
            fmt_date(l.at, tz, style),
            csv_cell(&labelled(l, x.as_ref(), currency)),
            amount(x.as_ref())
        ));
    }
    made.csv = csv;
    made
}

/// Xero bank-statement file: Date, Amount, Payee, Description, Reference.
pub fn xero(
    lines: &[Line],
    points: &[RatePoint],
    currency: &str,
    tz: i64,
    style: DateStyle,
) -> Made {
    let mut made = Made::default();
    let mut csv = String::from("Date,Amount,Payee,Description,Reference\r\n");
    for (l, x) in pick(lines, points, currency, &mut made) {
        csv.push_str(&format!(
            "{},{},{},{},{}\r\n",
            fmt_date(l.at, tz, style),
            amount(x.as_ref()),
            csv_cell(&l.payee),
            csv_cell(&labelled(l, x.as_ref(), currency)),
            csv_cell(&l.reference)
        ));
    }
    made.csv = csv;
    made
}

/// Monthly statement: per month, the payments and their value in `currency`, what
/// could not be valued in it, and the transfers to the owner's own wallet
/// (`transfers`: (time, sats) of transfers that went out). The first columns are as
/// they always were (`value` counts only values from the price each payment was made
/// at); the columns after `transfer_sats` add the estimates.
pub fn monthly(
    lines: &[Line],
    points: &[RatePoint],
    transfers: &[(i64, i64)],
    currency: &str,
    tz: i64,
) -> String {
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
        estimated: u64,
        estimated_value: i128,
        not_valued: u64,
        not_valued_sats: i64,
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
        match value_in(l, points, currency) {
            Some(x) if x.basis != Basis::Exact => {
                m.estimated += 1;
                m.estimated_value += x.cents;
            }
            Some(_) => {}
            None => {
                m.not_valued += 1;
                m.not_valued_sats += l.sats;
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
        "\u{feff}month,payments,received_sats,value,currency,payments_in_other_currencies,payments_without_price,sats_without_price,transfers_to_your_wallet,transfer_sats,estimated_payments,estimated_value,value_with_estimates,payments_not_valued,sats_not_valued\r\n",
    );
    for (k, m) in months {
        csv.push_str(&format!(
            "{k},{},{},{},{cur},{},{},{},{},{},{},{},{},{},{}\r\n",
            m.payments,
            m.sats,
            fmt_cents(m.value),
            m.other,
            m.unpriced,
            m.unpriced_sats,
            m.transfers,
            m.transfer_sats,
            m.estimated,
            fmt_cents(m.estimated_value),
            fmt_cents(m.value + m.estimated_value),
            m.not_valued,
            m.not_valued_sats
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
    fn an_absurd_stored_price_gives_no_value_instead_of_a_wrong_one() {
        // 22 whole digits is accepted as text, but times a big payment it does not
        // fit in the sum. It must be "no price", not a wrapped-around number.
        let huge = "1000000000000000000000.00";
        let at = 1_795_300_000;
        let big = inv("b1", 2_100_000_000_000_000, 2_100_000_000_000_000, None, at);
        let l = lines(&[big], &HashMap::new());
        let pts = merged_points(&l, &[RatePoint::from_text(at, "USD", huge).unwrap()]);
        assert!(value_in(&l[0], &pts, "USD").is_none());
        // The same price on a small payment still works (it fits).
        let small = inv("s1", 1_000, 1_000, None, at);
        let ls = lines(&[small], &HashMap::new());
        assert!(value_in(&ls[0], &pts, "USD").is_some());
        // A kept price that is too big is skipped; a normal nearby price is used.
        let mut k = inv("k2", 2_100_000_000_000_000, 2_100_000_000_000_000, None, at);
        k.metadata_json = format!(
            r#"{{"est_price":{{"currency":"USD","rate":"{huge}","source":"x","at":{at}}}}}"#
        );
        let lk = lines(&[k], &HashMap::new());
        let pts = merged_points(
            &lk,
            &[RatePoint::from_text(at + 5, "USD", "60000.00").unwrap()],
        );
        let v = value_in(&lk[0], &pts, "USD").unwrap();
        assert_eq!(v.rate_cents, Some(6_000_000), "the usable nearby price");
        assert_eq!(v.basis, Basis::Nearest { secs: 5 });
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

    /// Prices on record next to the sample: 67,000 dollars when the two dollar
    /// invoices were made, 62,000 euros when the euro invoice was made.
    fn sample_points(l: &[Line]) -> Vec<RatePoint> {
        merged_points(
            l,
            &[
                RatePoint::from_text(1_794_999_940, "USD", "67000.00").unwrap(),
                RatePoint::from_text(1_795_099_940, "usd", "67000.00").unwrap(),
                RatePoint::from_text(1_795_199_940, "EUR", "62000.00").unwrap(),
            ],
        )
    }

    #[test]
    fn quickbooks_and_xero_files_have_their_columns_and_include_every_payment_with_estimates_labelled(
    ) {
        let l = sample();
        let pts = sample_points(&l);
        assert_eq!(l.len(), 4, "the unpaid invoice is not a payment");
        let q = quickbooks(&l, &pts, "USD", 0, DateStyle::Us);
        let rows: Vec<&str> = q.csv.lines().collect();
        assert_eq!(rows[0], "Date,Description,Amount");
        assert_eq!(rows.len(), 5, "every payment is in the file: {}", q.csv);
        assert!(
            rows[1].ends_with(",16.75") && rows[1].contains("order wc-w1"),
            "{}",
            rows[1]
        );
        assert!(
            !rows[1].contains("estimated"),
            "a payment priced in dollars is not an estimate: {}",
            rows[1]
        );
        assert!(
            rows[2].contains("invoice 7") && rows[2].ends_with(",6.70"),
            "{}",
            rows[2]
        );
        // The euro payment, valued in dollars at the nearest dollar price on
        // record (30,000 sats at 67,000 = 20.10), and labelled.
        assert!(
            rows[3].contains("order wc-e1")
                && rows[3].contains("(estimated value: please check; nearest price on record, about 27 hours before the payment, 67000.00 USD per bitcoin)")
                && rows[3].ends_with(",20.10"),
            "{}",
            rows[3]
        );
        // The payment made in sats (5,000 sats at 67,000 = 3.35), and labelled.
        assert!(
            rows[4].contains("(estimated value: please check; nearest price on record")
                && rows[4].ends_with(",3.35"),
            "{}",
            rows[4]
        );
        assert_eq!((q.included, q.estimated, q.without_price), (4, 2, 0));

        let x = xero(&l, &pts, "usd", 0, DateStyle::Intl);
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
        // In euros the euro payment is exact and the other three are estimates
        // (25,000 sats at 62,000 = 15.50; 10,000 = 6.20; 5,000 = 3.10).
        let e = xero(&l, &pts, "EUR", 0, DateStyle::Iso);
        assert_eq!((e.included, e.estimated, e.without_price), (4, 3, 0));
        assert!(
            e.csv.contains(",15.50,") && e.csv.contains(",18.60,"),
            "{}",
            e.csv
        );
        assert!(
            e.csv.contains(",6.20,") && e.csv.contains(",3.10,"),
            "{}",
            e.csv
        );
    }

    #[test]
    fn a_payment_with_no_price_on_record_near_it_is_still_in_the_file_with_no_value() {
        let l = sample();
        // No prices at all: the two dollar payments are exact, the other two have
        // no value, and all four are in the file.
        let q = quickbooks(&l, &merged_points(&l, &[]), "USD", 0, DateStyle::Iso);
        assert_eq!((q.included, q.estimated, q.without_price), (4, 0, 2));
        let rows: Vec<&str> = q.csv.lines().collect();
        assert_eq!(rows.len(), 5, "{}", q.csv);
        for r in [rows[3], rows[4]] {
            assert!(
                r.contains("(value not found: please look up the price for this date)\",")
                    && r.ends_with(','),
                "the amount is blank and the row says to look the price up: {r}"
            );
            assert!(!r.contains("estimated value"), "{r}");
        }
        assert!(rows[1].ends_with(",16.75"), "{}", rows[1]);
        // Xero: the amount (second column) is blank.
        let x = xero(&l, &merged_points(&l, &[]), "USD", 0, DateStyle::Iso);
        let rows: Vec<&str> = x.csv.lines().collect();
        assert_eq!(rows.len(), 5, "{}", x.csv);
        assert!(
            rows[3].contains(",,") && rows[3].contains("value not found"),
            "{}",
            rows[3]
        );
        assert!(rows[3].split(',').nth(1) == Some(""), "{}", rows[3]);
        // A price four days from every payment that needs one is too far.
        let far = merged_points(
            &l,
            &[RatePoint::from_text(1_795_300_000 + 4 * 86_400, "USD", "67000.00").unwrap()],
        );
        let q = quickbooks(&l, &far, "USD", 0, DateStyle::Iso);
        assert_eq!((q.included, q.estimated, q.without_price), (4, 0, 2));
        // Exactly three days from the euro payment (and nearer the other) is used.
        let near = merged_points(
            &l,
            &[RatePoint::from_text(1_795_200_000 + MAX_GAP_SECS, "USD", "67000.00").unwrap()],
        );
        let q = quickbooks(&l, &near, "USD", 0, DateStyle::Iso);
        assert_eq!((q.included, q.estimated, q.without_price), (4, 2, 0));
    }

    #[test]
    fn the_price_kept_when_an_invoice_was_made_in_sats_comes_before_the_nearest_price() {
        let mut k = inv("k1", 5_000, 5_000, None, 1_795_300_000);
        k.metadata_json = r#"{"est_price":{"currency":"USD","rate":"60000.00","source":"median(x)","at":1795299000}}"#.into();
        let l = lines(&[k], &HashMap::new());
        // A nearer price on record exists (67,000), but the kept one is used.
        let pts = merged_points(
            &l,
            &[RatePoint::from_text(1_795_300_000, "USD", "67000.00").unwrap()],
        );
        let v = value_in(&l[0], &pts, "USD").unwrap();
        assert_eq!(v.cents, 300, "5,000 sats at 60,000");
        assert_eq!(v.basis, Basis::Kept);
        assert_eq!(v.rate_cents, Some(6_000_000));
        // In another currency the kept dollar price does not apply.
        assert!(value_in(&l[0], &pts, "EUR").is_none());
        // The kept price is itself a price on record for other payments.
        let other = inv(
            "o1",
            10_000,
            10_000,
            Some(("EUR", "6.20", "62000.00")),
            1_795_300_500,
        );
        let l2 = lines(&[other], &HashMap::new());
        let mut both = l.clone();
        both.extend(l2);
        let pts = merged_points(&both, &[]);
        let v = value_in(&both[1], &pts, "USD").unwrap();
        assert_eq!(v.cents, 600, "10,000 sats at the kept 60,000");
        assert_eq!(
            v.basis,
            Basis::Nearest {
                secs: 1_795_299_000 - 1_795_300_500
            }
        );
        // A broken kept price is ignored.
        for bad in [
            r#"{"est_price":{"currency":"USD","rate":"abc"}}"#,
            r#"{"est_price":{"currency":"US","rate":"60000.00"}}"#,
            r#"{"est_price":{"currency":"USD","rate":"0"}}"#,
            r#"{"est_price":"x"}"#,
            "not json",
        ] {
            let mut k = inv("k2", 5_000, 5_000, None, 1_795_300_000);
            k.metadata_json = bad.into();
            assert!(lines(&[k], &HashMap::new())[0].kept.is_none(), "{bad}");
        }
    }

    #[test]
    fn an_estimate_says_how_it_was_priced() {
        assert_eq!(basis_words(Basis::Exact), "the price it was made at");
        assert_eq!(
            basis_words(Basis::Kept),
            "market price kept when the invoice was made"
        );
        assert_eq!(
            basis_words(Basis::Nearest { secs: -100_060 }),
            "nearest price on record, about 27 hours before the payment"
        );
        assert_eq!(
            basis_words(Basis::Nearest { secs: 3_600 }),
            "nearest price on record, about 1 hour after the payment"
        );
        assert_eq!(
            basis_words(Basis::Nearest { secs: 1_800 }),
            "nearest price on record, within the hour"
        );
    }

    #[test]
    fn estimates_are_counted_per_currency() {
        let l = sample();
        let pts = sample_points(&l);
        assert_eq!(estimate_counts(&l, &pts, "USD"), (2, 0));
        assert_eq!(estimate_counts(&l, &pts, "EUR"), (3, 0));
        // No pound price anywhere: nothing to estimate from, so all four have no value.
        assert_eq!(estimate_counts(&l, &pts, "GBP"), (0, 4));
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
        let x = xero(&l, &[], "USD", 0, DateStyle::Iso);
        assert!(x.csv.contains("'=HYPERLINK"), "{}", x.csv);
    }

    #[test]
    fn the_monthly_statement_adds_up_by_month() {
        let l = sample();
        let transfers = [(1_795_050_000, 20_000), (1_795_350_000, 9_000)];
        let csv = monthly(&l, &sample_points(&l), &transfers, "USD", 0);
        let rows: Vec<&str> = csv.lines().collect();
        assert!(rows[0].contains("month,payments,received_sats,value,currency"));
        assert!(rows[0].ends_with(
            "transfer_sats,estimated_payments,estimated_value,value_with_estimates,payments_not_valued,sats_not_valued"
        ));
        // All of the sample falls in November 2026. The first columns are as they
        // always were; the estimates (20.10 and 3.35) come after them.
        assert_eq!(rows.len(), 2, "{csv}");
        assert_eq!(
            rows[1],
            "2026-11,4,70000,23.45,USD,1,1,5000,2,29000,2,23.45,46.90,0,0"
        );
        // With no prices on record to estimate from, the two are counted instead.
        let csv = monthly(&l, &merged_points(&l, &[]), &transfers, "USD", 0);
        assert_eq!(
            csv.lines().nth(1).unwrap(),
            "2026-11,4,70000,23.45,USD,1,1,5000,2,29000,0,0.00,23.45,2,35000"
        );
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
