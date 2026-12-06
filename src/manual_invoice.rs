//! Invoices the owner makes by hand on the Invoices tab (docs/dev/INVOICES.md).
//!
//! A manual invoice is an ordinary row in `invoices` with `source = 'manual'`
//! (migration 0016), so the watcher, the paid / part-paid / overpaid rules,
//! the late-payment window and the payments export treat it exactly like a
//! shop order. What differs: the owner gives it a note, an invoice number and
//! a customer name (src/invoice_ident.rs), it can be paid for 24 hours instead
//! of minutes, no shop webhook is sent for it, and the Invoices tab can ask for
//! a fresh Lightning invoice once the old one has run out. A payment that
//! arrives after it stopped taking payments is written to the late-payment list
//! (Alerts) with the invoice's id, and is shown on the invoice too.
//!
//! The feature is in testing and off until the owner turns it on in Settings.
//! The note and customer name are never logged and never put in phone alerts.

use rusqlite::{params, Connection, OptionalExtension};

use crate::error::AppError;
use crate::models::{Invoice, InvoiceStatus};

/// Settings key: "1" when the Invoices tab is turned on.
pub const ENABLED_KEY: &str = "invoices_enabled";
/// Longest note ("what it is for") accepted, in characters.
pub const MAX_NOTE_CHARS: usize = 200;
/// How long an invoice can be paid, over Lightning or Ark (owner decision,
/// 24 November 2026): 24 hours. Each Lightning invoice is asked for the time
/// left; an Ark server may hand out a shorter one (its own `invoice_expiry`;
/// Bark's default is 48 hours, Second's play-money server gave 3 hours on
/// 15 November 2026, its real-money server gave the full 24 hours on
/// 24 November 2026). The time shown is always read from the invoice itself.
/// After 24 hours the invoice shows Expired; anything paid later still lands
/// in the wallet and is shown under Alerts.
pub const OPEN_SECS: i64 = 24 * 60 * 60;
/// A fresh Lightning invoice is only made this long after the old one ran
/// out, so a payment that was on its way at the last moment is never left
/// pointing at a replaced invoice.
pub const FRESH_LIGHTNING_GRACE_SECS: i64 = 10 * 60;

pub fn is_enabled(conn: &Connection) -> Result<bool, AppError> {
    Ok(crate::settings::get(conn, ENABLED_KEY)?.as_deref() == Some("1"))
}

pub fn set_enabled(conn: &Connection, on: bool) -> Result<(), AppError> {
    crate::settings::set(conn, ENABLED_KEY, if on { "1" } else { "0" })
}

/// Check the typed note. Empty means "no note".
pub fn clean_note(raw: &str) -> Result<Option<String>, AppError> {
    let s = raw.trim();
    if s.is_empty() {
        return Ok(None);
    }
    if s.chars().count() > MAX_NOTE_CHARS {
        return Err(AppError::BadRequest(format!(
            "The note can be at most {MAX_NOTE_CHARS} characters."
        )));
    }
    if s.chars().any(char::is_control) {
        return Err(AppError::BadRequest(
            "The note cannot contain line breaks or other hidden characters.".into(),
        ));
    }
    Ok(Some(s.to_string()))
}

/// Is this invoice number already used (upper and lower case count as the
/// same)? Checked before the wallet is asked for anything; the unique index
/// still has the last word.
pub fn number_taken(conn: &Connection, number: &str) -> Result<bool, AppError> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM invoices WHERE invoice_number = ?1 COLLATE NOCASE)",
        params![number],
        |row| row.get(0),
    )?)
}

/// Mark a just-made invoice as manual and store its labels. If the number was
/// taken in the meantime the invoice is removed again (it was never shown to
/// anyone) and the plain "already used" message is returned.
pub fn finish_new(
    conn: &Connection,
    store_id: &str,
    invoice_id: &str,
    note: Option<&str>,
    invoice_number: &str,
    customer_name: &str,
) -> Result<(), AppError> {
    conn.execute(
        "UPDATE invoices SET source = 'manual', note = ?2 WHERE id = ?1 AND store_id = ?3",
        params![invoice_id, note, store_id],
    )?;
    if let Err(err) = crate::invoice_ident::set_identifiers(
        conn,
        store_id,
        invoice_id,
        invoice_number,
        customer_name,
    ) {
        conn.execute(
            "DELETE FROM invoices WHERE id = ?1 AND store_id = ?2 AND paid_sats = 0",
            params![invoice_id, store_id],
        )?;
        return Err(err);
    }
    Ok(())
}

pub fn is_manual(conn: &Connection, invoice_id: &str) -> Result<bool, AppError> {
    let source: Option<String> = conn
        .query_row(
            "SELECT source FROM invoices WHERE id = ?1",
            params![invoice_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(source.as_deref() == Some("manual"))
}

/// One manual invoice with everything the Invoices tab shows.
#[derive(Debug, Clone)]
pub struct ManualInvoice {
    pub invoice: Invoice,
    pub note: Option<String>,
    pub invoice_number: Option<String>,
    pub customer_name: Option<String>,
    pub bolt11: Option<String>,
    /// Every payment that reached this invoice, oldest first (see
    /// [`InvoicePayment`]). Filled by [`get`], [`list`] and [`export_all`].
    pub payments: Vec<InvoicePayment>,
}

/// One payment that reached an invoice from the Invoices tab. Either it was
/// counted toward the invoice (`counted`), or it arrived when the invoice no
/// longer took payments (paid after its time ran out, a second payment, a
/// payment to a cancelled invoice, a top-up too late) and was written to the
/// late-payment list shown under Alerts, with that list's `reason`. Both kinds
/// are shown on the invoice, so the owner can always tell where money on the
/// server came from.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct InvoicePayment {
    pub rail: String,
    pub amount_sats: i64,
    /// When the wallet saw it (unix seconds).
    pub detected_at: i64,
    pub counted: bool,
    /// Why it was not counted (`paid_after_expiry`, `invoice_expired`,
    /// `invoice_closed`, `topup_window_closed`, ...); `None` when counted.
    pub reason: Option<String>,
    /// The owner pressed "Mark as handled" on it under Alerts.
    pub handled: bool,
    /// The late-payment list row (Alerts) for a payment that was not counted,
    /// so the invoice can mark it handled too; `None` when counted.
    pub unmatched_id: Option<String>,
}

/// Payments of every manual invoice of `store_id`, counted and late alike,
/// keyed by invoice id, each list oldest first.
fn payments_by_invoice(
    conn: &Connection,
    store_id: &str,
) -> Result<std::collections::HashMap<String, Vec<InvoicePayment>>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT p.invoice_id, p.rail, p.amount_sats, p.detected_at, 1 AS counted,
                NULL AS reason, 0 AS handled, NULL AS unmatched_id
           FROM payments p JOIN invoices i ON i.id = p.invoice_id
          WHERE i.store_id = ?1 AND i.source = 'manual'
         UNION ALL
         SELECT u.invoice_id, u.rail, u.amount_sats, u.detected_at, 0,
                u.reason, u.resolved_at IS NOT NULL, u.id
           FROM unmatched_payments u JOIN invoices i ON i.id = u.invoice_id
          WHERE i.store_id = ?1 AND i.source = 'manual'
         ORDER BY 4, 5 DESC",
    )?;
    let rows = stmt.query_map(params![store_id], |r| {
        Ok((
            r.get::<_, String>(0)?,
            InvoicePayment {
                rail: r.get(1)?,
                amount_sats: r.get(2)?,
                detected_at: r.get(3)?,
                counted: r.get::<_, i64>(4)? == 1,
                reason: r.get(5)?,
                handled: r.get::<_, i64>(6)? == 1,
                unmatched_id: r.get(7)?,
            },
        ))
    })?;
    let mut out: std::collections::HashMap<String, Vec<InvoicePayment>> = Default::default();
    for row in rows {
        let (id, p) = row?;
        out.entry(id).or_default().push(p);
    }
    Ok(out)
}

fn attach_payments(
    conn: &Connection,
    store_id: &str,
    invoices: &mut [ManualInvoice],
) -> Result<(), AppError> {
    if invoices.is_empty() {
        return Ok(());
    }
    let mut all = payments_by_invoice(conn, store_id)?;
    for m in invoices.iter_mut() {
        m.payments = all.remove(&m.invoice.id).unwrap_or_default();
    }
    Ok(())
}

impl ManualInvoice {
    /// Sats that reached this invoice but were not counted toward it (they
    /// are in the wallet and listed under Alerts).
    pub fn late_sats(&self) -> i64 {
        self.payments
            .iter()
            .filter(|p| !p.counted)
            .map(|p| p.amount_sats)
            .sum()
    }

    /// When the last payment that was not counted arrived.
    pub fn late_at(&self) -> Option<i64> {
        self.payments
            .iter()
            .filter(|p| !p.counted)
            .map(|p| p.detected_at)
            .max()
    }
}

/// The invoice row plus its current Lightning invoice, followed by `$rest`
/// (a fixed string; every value is a bound parameter).
macro_rules! manual_select {
    ($rest:literal) => {
        concat!(
            "SELECT invoices.*,
                (SELECT bolt11 FROM ln_invoices l WHERE l.invoice_id = invoices.id) AS bolt11
             FROM invoices ",
            $rest
        )
    };
}

fn row_to_manual(row: &rusqlite::Row<'_>) -> rusqlite::Result<ManualInvoice> {
    Ok(ManualInvoice {
        invoice: crate::invoice::row_to_invoice(row)?,
        note: row.get("note")?,
        invoice_number: row.get("invoice_number")?,
        customer_name: row.get("customer_name")?,
        bolt11: row.get("bolt11")?,
        payments: Vec::new(),
    })
}

pub fn get(
    conn: &Connection,
    store_id: &str,
    invoice_id: &str,
) -> Result<Option<ManualInvoice>, AppError> {
    let sql = manual_select!("WHERE id = ?1 AND store_id = ?2 AND source = 'manual'");
    let found = conn
        .query_row(sql, params![invoice_id, store_id], row_to_manual)
        .optional()?;
    let mut found: Vec<ManualInvoice> = found.into_iter().collect();
    attach_payments(conn, store_id, &mut found)?;
    Ok(found.pop())
}

/// The largest amount (sats) of any invoice from the Invoices tab, or 0. The
/// page asks "is this right?" before an invoice far bigger than usual.
pub fn largest_sats(conn: &Connection, store_id: &str) -> Result<i64, AppError> {
    Ok(conn.query_row(
        "SELECT COALESCE(MAX(amount_sats), 0) FROM invoices WHERE store_id = ?1 AND source = 'manual'",
        params![store_id],
        |r| r.get(0),
    )?)
}

/// Escape `%`, `_` and `\` so typed text is matched literally by LIKE.
fn like_pattern(q: &str) -> String {
    let mut out = String::from("%");
    for c in q.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('%');
    out
}

/// Manual invoices, newest first, optionally only those whose number or
/// customer name contains `query` (upper and lower case alike).
pub fn list(
    conn: &Connection,
    store_id: &str,
    query: Option<&str>,
    limit: i64,
) -> Result<Vec<ManualInvoice>, AppError> {
    let q = query.map(str::trim).filter(|q| !q.is_empty());
    let sql = manual_select!(
        "WHERE store_id = ?1 AND source = 'manual'
           AND (?2 IS NULL OR invoice_number LIKE ?2 ESCAPE '\\'
                OR customer_name LIKE ?2 ESCAPE '\\')
         ORDER BY created_at DESC, rowid DESC LIMIT ?3"
    );
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map(
        params![store_id, q.map(like_pattern), limit.clamp(1, 500)],
        row_to_manual,
    )?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    attach_payments(conn, store_id, &mut out)?;
    Ok(out)
}

/// Every manual invoice of a store, oldest first, for the invoices CSV.
pub fn export_all(conn: &Connection, store_id: &str) -> Result<Vec<ManualInvoice>, AppError> {
    let sql = manual_select!(
        "WHERE store_id = ?1 AND source = 'manual'
         ORDER BY created_at ASC, rowid LIMIT ?2"
    );
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map(
        params![store_id, crate::invoice::EXPORT_MAX_ROWS],
        row_to_manual,
    )?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    attach_payments(conn, store_id, &mut out)?;
    Ok(out)
}

/// When a BOLT11 Lightning invoice stops working (unix seconds): its creation
/// time plus its expiry field (BOLT11 says 3600 seconds when the field is
/// missing). This is read from the invoice itself, after the Ark server set
/// it, so the payment request shows the real time and not the one EBP asked
/// for. `None` if it cannot be read; the signature is not checked (the
/// invoice came from this server's own wallet).
pub fn bolt11_expires_at(bolt11: &str) -> Option<i64> {
    let lower = bolt11.trim().to_ascii_lowercase();
    let s = lower.strip_prefix("lightning:").unwrap_or(&lower);
    let decoded = crate::payout::decode_bech32(s)?;
    if decoded.bech32m || !decoded.hrp.starts_with("ln") {
        return None;
    }
    const TIMESTAMP: usize = 7; // 35 bits
    const SIGNATURE: usize = 104; // 520 bits
    let data = &decoded.data;
    if data.len() < TIMESTAMP + SIGNATURE {
        return None;
    }
    let body = &data[..data.len() - SIGNATURE];
    let created = body[..TIMESTAMP]
        .iter()
        .fold(0i64, |acc, &v| (acc << 5) | i64::from(v));
    let mut expiry = 3600i64;
    let mut i = TIMESTAMP;
    while i + 3 <= body.len() {
        let tag = body[i];
        let len = (usize::from(body[i + 1]) << 5) | usize::from(body[i + 2]);
        i += 3;
        if i + len > body.len() {
            return None;
        }
        // 'x' (5-bit value 6) is the expiry in seconds.
        if tag == 6 {
            if len == 0 || len > 12 {
                return None;
            }
            expiry = body[i..i + len]
                .iter()
                .fold(0i64, |acc, &v| (acc << 5) | i64::from(v));
        }
        i += len;
    }
    created.checked_add(expiry)
}

/// Format a satoshi amount with thousands separators (never the ₿ symbol).
pub fn format_sats(n: i64) -> String {
    let neg = n < 0;
    let digits = n.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 6);
    if neg {
        out.push('-');
    }
    let len = digits.len();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (len - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.push_str(" sats");
    out
}

/// Amount line for an invoice or receipt (sats, plus exact fiat if priced in a currency).
pub fn amount_label(m: &ManualInvoice) -> String {
    let sats = format_sats(m.invoice.amount_sats);
    match (
        m.invoice.fiat_currency.as_deref(),
        m.invoice.fiat_amount.as_deref(),
    ) {
        (Some(cur), Some(amt)) if !cur.is_empty() && !amt.is_empty() => {
            format!("{sats} ({cur} {amt})")
        }
        _ => sats,
    }
}

/// Plain-text receipt for a paid or overpaid invoice. Facts only; no customer name.
pub fn receipt_text(
    m: &ManualInvoice,
    store_name: &str,
    paid_at_label: Option<&str>,
    test_mode: bool,
) -> Option<String> {
    if !matches!(
        m.invoice.status,
        InvoiceStatus::Paid | InvoiceStatus::Overpaid
    ) {
        return None;
    }
    let mut lines: Vec<String> = Vec::new();
    if test_mode {
        lines.push("TEST RECEIPT: play money (signet), not real Bitcoin.".into());
        lines.push(String::new());
    }
    lines.push(format!("Receipt from {store_name}"));
    let num = m.invoice_number.as_deref().unwrap_or("");
    let title = match m.note.as_deref().filter(|s| !s.is_empty()) {
        Some(note) => format!("Invoice {num}: {note}"),
        None => format!("Invoice {num}"),
    };
    lines.push(title);
    let label = amount_label(m);
    if m.invoice.status == InvoiceStatus::Overpaid {
        lines.push(format!(
            "Paid: {} (the invoice was for {label})",
            format_sats(m.invoice.paid_sats)
        ));
    } else {
        lines.push(format!("Paid in full: {label}"));
    }
    if let Some(when) = paid_at_label.filter(|s| !s.is_empty()) {
        lines.push(format!("Paid on {when}"));
    }
    lines.push(String::new());
    lines.push("Thank you!".into());
    Some(lines.join("\n"))
}

/// Escape text for safe HTML output.
pub fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// Self-contained printable HTML (for Print / Save as PDF in the browser).
/// Uses zero external resources and zero inline scripts so EBP's strict CSP holds.
#[allow(clippy::too_many_arguments)]
pub fn render_printable_html(
    m: &ManualInvoice,
    store_name: &str,
    created_label: &str,
    expires_label: &str,
    paid_label: Option<&str>,
    test_mode: bool,
    logo_url: Option<&str>,
    accent: Option<&str>,
) -> String {
    let is_paid = matches!(
        m.invoice.status,
        InvoiceStatus::Paid | InvoiceStatus::Overpaid
    );
    let doc_kind = if is_paid { "Receipt" } else { "Invoice" };
    let num = m.invoice_number.as_deref().unwrap_or("");
    let safe_store = escape_html(store_name);
    let safe_num = escape_html(num);
    let safe_amt = escape_html(&amount_label(m));
    let safe_accent = accent
        .and_then(crate::brand::valid_accent)
        .unwrap_or_else(|| "#ff8a00".to_string());
    let on_accent = crate::brand::on_accent(&safe_accent);
    let logo_html = match logo_url.filter(|u| u.starts_with("/brand/logo")) {
        Some(u) => format!("<img class=\"logo\" src=\"{}\" alt=\"\">", escape_html(u)),
        None => "<span class=\"dot\" aria-hidden=\"true\"></span>".to_string(),
    };
    let test_html = if test_mode {
        "<div class=\"banner\">TEST MODE: play money (signet). Nothing here is real.</div>"
    } else {
        ""
    };
    let status_text = match m.invoice.status {
        InvoiceStatus::Paid => "Paid in full",
        InvoiceStatus::Overpaid => "Paid (overpaid)",
        InvoiceStatus::Underpaid => "Part paid",
        InvoiceStatus::Pending => "Open",
        InvoiceStatus::Expired => "Expired",
        InvoiceStatus::Cancelled => "Cancelled",
    };
    let status_cls = if is_paid { "pill ok" } else { "pill" };
    let note_html = match m.note.as_deref().filter(|s| !s.is_empty()) {
        Some(n) => format!(
            "<div class=\"row\"><span>For</span><strong>{}</strong></div>",
            escape_html(n)
        ),
        None => String::new(),
    };
    let customer_html = match m.customer_name.as_deref().filter(|s| !s.is_empty()) {
        Some(c) => format!(
            "<div class=\"row\"><span>Customer</span><strong>{}</strong></div>",
            escape_html(c)
        ),
        None => String::new(),
    };
    let paid_row = match paid_label.filter(|s| !s.is_empty()) {
        Some(p) => format!(
            "<div class=\"row\"><span>Paid on</span><strong>{}</strong></div>",
            escape_html(p)
        ),
        None => format!(
            "<div class=\"row\"><span>Open until</span><strong>{}</strong></div>",
            escape_html(expires_label)
        ),
    };
    let paid_extra = if m.invoice.status == InvoiceStatus::Overpaid {
        format!(
            "<div class=\"row\"><span>Amount received</span><strong>{}</strong></div>",
            escape_html(&format_sats(m.invoice.paid_sats))
        )
    } else {
        String::new()
    };
    let pay_details = if matches!(
        m.invoice.status,
        InvoiceStatus::Pending | InvoiceStatus::Underpaid
    ) {
        let ln_block = match m.bolt11.as_deref().filter(|s| !s.is_empty()) {
            Some(ln) => format!(
                "<div class=\"code-block\"><div class=\"lbl\">Lightning invoice</div><code>{}</code></div>",
                escape_html(ln)
            ),
            None => String::new(),
        };
        let ark_block = format!(
            "<div class=\"code-block\"><div class=\"lbl\">Ark address (type exact amount: {})</div><code>{}</code></div>",
            escape_html(&format_sats(m.invoice.amount_sats)),
            escape_html(&m.invoice.ark_address)
        );
        format!("<section class=\"box\"><h2>How to pay</h2>{ln_block}{ark_block}</section>")
    } else if is_paid {
        "<section class=\"box okbox\"><strong>Payment complete.</strong> Thank you for your business!</section>".to_string()
    } else {
        String::new()
    };

    format!(
        "<!doctype html>\n\
<html lang=\"en\">\n\
<head>\n\
<meta charset=\"utf-8\">\n\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
<meta name=\"robots\" content=\"noindex, nofollow\">\n\
<title>{doc_kind} {safe_num} — {safe_store}</title>\n\
<style>\n\
:root{{--accent:{safe_accent};--on-accent:{on_accent};--fg:#1d1530;--muted:#5c5470;--line:#1d1530;--soft:#ece6da;--ok:#0b6556;--ok-bg:#d8f5ec}}\n\
*{{box-sizing:border-box}}\n\
body{{margin:0;padding:24px;font:15px/1.5 -apple-system,BlinkMacSystemFont,\"Segoe UI\",Roboto,Helvetica,Arial,sans-serif;color:var(--fg);background:#fff}}\n\
main{{max-width:680px;margin:0 auto}}\n\
.noprint{{background:#fff8ec;border:2px solid var(--line);border-radius:12px;padding:12px 16px;margin-bottom:20px;font-size:14px}}\n\
.banner{{background:#fff1b8;border:2px solid var(--line);border-radius:10px;padding:10px 14px;font-weight:700;margin-bottom:16px}}\n\
header{{display:flex;align-items:center;justify-content:space-between;gap:12px;border-bottom:2px solid var(--line);padding-bottom:14px;margin-bottom:18px}}\n\
.brand{{display:flex;align-items:center;gap:12px}}\n\
.logo{{height:52px;max-width:200px;object-fit:contain;border-radius:10px}}\n\
.dot{{width:20px;height:20px;border-radius:50%;background:var(--accent);border:2px solid var(--line);display:inline-block}}\n\
h1{{margin:0;font-size:22px}}h2{{margin:0 0 8px;font-size:16px}}\n\
.pill{{display:inline-block;padding:4px 12px;border-radius:999px;border:2px solid var(--line);font-weight:700;font-size:13px;background:var(--accent);color:var(--on-accent)}}\n\
.pill.ok{{background:var(--ok-bg);color:var(--ok)}}\n\
.amt{{font-size:28px;font-weight:800;margin:8px 0 16px}}\n\
.row{{display:flex;justify-content:space-between;gap:12px;padding:8px 0;border-bottom:1px solid var(--soft)}}\n\
.row span{{color:var(--muted)}}\n\
.box{{margin-top:20px;padding:14px 16px;border:2px solid var(--line);border-radius:12px}}\n\
.okbox{{background:var(--ok-bg);color:var(--ok)}}\n\
.code-block{{margin-top:10px}}.lbl{{font-size:13px;font-weight:700;color:var(--muted);margin-bottom:4px}}\n\
code{{display:block;font:12px/1.4 ui-monospace,Menlo,Consolas,monospace;word-break:break-all;background:#f7f5f0;padding:8px;border-radius:8px}}\n\
footer{{margin-top:24px;font-size:12px;color:var(--muted)}}\n\
@media print{{.noprint{{display:none}}body{{padding:0}}}}\n\
</style>\n\
</head>\n\
<body>\n\
<main>\n\
<div class=\"noprint\">Use your browser's <strong>Print</strong> menu (Ctrl+P / Cmd+P, or Share → Print on a phone) and choose <strong>Save as PDF</strong>.</div>\n\
{test_html}\n\
<header><div class=\"brand\">{logo_html}<div><h1>{safe_store}</h1><div style=\"color:var(--muted);font-size:14px\">{doc_kind} {safe_num}</div></div></div><span class=\"{status_cls}\">{status_text}</span></header>\n\
<div class=\"amt\">{safe_amt}</div>\n\
<div class=\"row\"><span>Invoice number</span><strong>{safe_num}</strong></div>\n\
{customer_html}\n\
{note_html}\n\
<div class=\"row\"><span>Created</span><strong>{}</strong></div>\n\
{paid_row}\n\
{paid_extra}\n\
{pay_details}\n\
<footer>Bitcoin payments cannot be reversed. Generated by Easy Bitcoin Payments.</footer>\n\
</main>\n\
</body>\n\
</html>",
        escape_html(created_label)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;
    use crate::invoice::{insert, NewInvoice};
    use crate::store;
    use crate::util::now_unix;

    // Made for this test (bech32 with a good checksum, zero signature):
    // created 1764000000, expiry field 10800 seconds.
    const WITH_EXPIRY: &str = "lntbs10u1p5jfqgqdqydxyzxqr23sqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqpmn3vw";
    // The same without an expiry field: BOLT11's default of 3600 seconds.
    const NO_EXPIRY: &str = "lnbc11p5jfqgqdqydxyzqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqq7lwwyz";

    #[test]
    fn lightning_expiry_is_read_from_the_invoice() {
        assert_eq!(bolt11_expires_at(WITH_EXPIRY), Some(1_764_000_000 + 10_800));
        assert_eq!(
            bolt11_expires_at(&WITH_EXPIRY.to_uppercase()),
            Some(1_764_010_800)
        );
        assert_eq!(
            bolt11_expires_at(&format!("lightning:{WITH_EXPIRY}")),
            Some(1_764_010_800)
        );
        assert_eq!(bolt11_expires_at(NO_EXPIRY), Some(1_764_000_000 + 3_600));
        // A broken checksum, an Ark address and rubbish are not guessed at.
        let mut broken = WITH_EXPIRY.to_string();
        broken.pop();
        broken.push('q');
        assert_eq!(bolt11_expires_at(&broken), None);
        assert_eq!(bolt11_expires_at("tark1qqqqqq"), None);
        assert_eq!(bolt11_expires_at(""), None);
    }

    #[test]
    fn crafted_lightning_invoices_are_read_exactly() {
        // Found by mutation testing (26 November 2026). Made-up invoices with
        // valid checksums (created 1,764,000,000; the signature is zeros, since
        // it is not checked) that reach the edges of the reader.
        const T: i64 = 1_764_000_000;
        let only_time = "lntbs1p5jfqgqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqcdayrt";
        assert_eq!(
            bolt11_expires_at(only_time),
            Some(T + 3_600),
            "no fields: BOLT11's default hour"
        );
        let bech32m = "lntbs1p5jfqgqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqd3dgxf";
        assert_eq!(
            bolt11_expires_at(bech32m),
            None,
            "Lightning invoices are never bech32m"
        );
        let x12 = "lntbs1p5jfqgqxqvqqqqqqqqqqqpqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqhzpm92";
        assert_eq!(
            bolt11_expires_at(x12),
            Some(T + 1),
            "a 12-value expiry field is read"
        );
        let x13 = "lntbs1p5jfqgqxqdqqqqqqqqqqqqpqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqq3hesz3";
        assert_eq!(
            bolt11_expires_at(x13),
            None,
            "a 13-value expiry is too long to trust"
        );
        let x0 = "lntbs1p5jfqgqxqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqfdqgqr";
        assert_eq!(
            bolt11_expires_at(x0),
            None,
            "an empty expiry field is broken"
        );
        let tail = "lntbs1p5jfqgqxqzpqrpqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqm2qxex";
        assert_eq!(
            bolt11_expires_at(tail),
            Some(T + 32),
            "leftover values after the fields are ignored"
        );
    }

    #[test]
    fn a_field_longer_than_31_values_is_skipped_whole() {
        // Second mutation run (26 November 2026): a field's length is two
        // values (high and low); a 33-value description must be skipped whole
        // to reach the expiry after it. Made up, valid checksum, zero signature.
        let long_description = "lntbs1p5jfqgqdppqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqxqzpqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqql4ycdq";
        assert_eq!(
            bolt11_expires_at(long_description),
            Some(1_764_000_000 + 32)
        );
    }

    #[test]
    fn an_invoice_is_open_for_a_day() {
        assert_eq!(OPEN_SECS, 86_400);
        assert_eq!(FRESH_LIGHTNING_GRACE_SECS, 600);
    }

    #[test]
    fn notes_are_trimmed_and_checked() {
        assert_eq!(
            clean_note("  Bathroom tap repair ").unwrap(),
            Some("Bathroom tap repair".into())
        );
        assert_eq!(clean_note(" ").unwrap(), None);
        assert!(clean_note(&"x".repeat(200)).is_ok());
        assert!(clean_note(&"x".repeat(201)).is_err());
        assert!(clean_note("two\nlines").is_err());
    }

    fn new_invoice(store_id: &str, id: &str) -> NewInvoice {
        NewInvoice {
            id: id.to_string(),
            store_id: store_id.to_string(),
            order_id: None,
            amount_sats: 25_000,
            fiat_currency: None,
            fiat_amount: None,
            rate: None,
            rate_source: None,
            rate_locked_at: None,
            ark_address: format!("ark1q{id}"),
            expires_at: now_unix() + 7 * 86_400,
            confs_required: 1,
            metadata_json: "{}".to_string(),
        }
    }

    #[tokio::test]
    async fn manual_invoices_are_kept_apart_from_shop_orders() {
        let db = Db::open(":memory:").unwrap();
        db.call(|conn| {
            let (s, _, _) = store::create(conn, "Sam's Plumbing", None)?;
            for id in ["shop1", "m1", "m2", "m3"] {
                insert(conn, &new_invoice(&s.id, id))?;
            }
            assert!(!is_enabled(conn)?, "off until the owner turns it on");
            set_enabled(conn, true)?;
            assert!(is_enabled(conn)?);

            finish_new(conn, &s.id, "m1", Some("Tap repair"), "1", "Sam Rivera")?;
            finish_new(conn, &s.id, "m2", None, "INV_7%", "Alex's Café")?;
            assert!(number_taken(conn, "inv_7%")?);
            assert!(!number_taken(conn, "2")?);

            // A number taken in the meantime: refused, and the invoice is gone.
            let err = finish_new(conn, &s.id, "m3", None, "1", "").unwrap_err();
            assert!(matches!(err, AppError::Conflict(_)), "{err:?}");
            assert!(crate::invoice::get(conn, &s.id, "m3")?.is_none());

            assert!(is_manual(conn, "m1")? && !is_manual(conn, "shop1")?);
            let all = list(conn, &s.id, None, 50)?;
            assert_eq!(all.len(), 2, "shop orders are not on the Invoices tab");
            let m1 = get(conn, &s.id, "m1")?.unwrap();
            assert_eq!(m1.note.as_deref(), Some("Tap repair"));
            assert_eq!(m1.customer_name.as_deref(), Some("Sam Rivera"));
            assert!(get(conn, &s.id, "shop1")?.is_none());

            // Search by number or name; % and _ are plain characters.
            assert_eq!(list(conn, &s.id, Some("rivera"), 50)?.len(), 1);
            assert_eq!(list(conn, &s.id, Some("_7%"), 50)?.len(), 1);
            assert_eq!(list(conn, &s.id, Some("%"), 50)?.len(), 1);
            assert_eq!(list(conn, &s.id, Some("nobody"), 50)?.len(), 0);
            assert_eq!(export_all(conn, &s.id)?.len(), 2);
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn late_and_counted_payments_show_on_the_invoice() {
        let db = Db::open(":memory:").unwrap();
        db.call(|conn| {
            let (s, _, _) = store::create(conn, "Sam's Plumbing", None)?;
            for id in ["m1", "m2", "shop1"] {
                insert(conn, &new_invoice(&s.id, id))?;
            }
            finish_new(conn, &s.id, "m1", None, "1", "Sam Rivera")?;
            finish_new(conn, &s.id, "m2", None, "2", "")?;
            // m1: one counted Lightning payment, then an Ark payment after it closed.
            conn.execute(
                "INSERT INTO payments (id, invoice_id, rail, amount_sats, detected_at)
                 VALUES ('p1', 'm1', 'lightning', 10000, 100)",
                [],
            )?;
            for (id, inv, sats, at) in [("u1", "m1", 15000, 200), ("u2", "shop1", 999, 50)] {
                conn.execute(
                    "INSERT INTO unmatched_payments
                       (id, address, invoice_id, rail, amount_sats, reason, detected_at, created_at)
                     VALUES (?1, 'addr', ?2, 'ark', ?3, 'paid_after_expiry', ?4, ?4)",
                    params![id, inv, sats, at],
                )?;
            }
            let m1 = get(conn, &s.id, "m1")?.unwrap();
            assert_eq!(m1.payments.len(), 2);
            assert!(m1.payments[0].counted && m1.payments[0].rail == "lightning");
            let late = &m1.payments[1];
            assert!(!late.counted && !late.handled);
            assert_eq!(late.reason.as_deref(), Some("paid_after_expiry"));
            // The late one points at its Alerts row, so the invoice can mark it handled.
            assert_eq!(m1.payments[0].unmatched_id, None);
            assert_eq!(late.unmatched_id.as_deref(), Some("u1"));
            assert_eq!((m1.late_sats(), m1.late_at()), (15000, Some(200)));
            // Marked handled under Alerts: still shown, as handled.
            conn.execute(
                "UPDATE unmatched_payments SET resolved_at = 300 WHERE id = 'u1'",
                [],
            )?;
            let listed = list(conn, &s.id, None, 50)?;
            let m1 = listed.iter().find(|m| m.invoice.id == "m1").unwrap();
            assert!(m1.payments[1].handled);
            let m2 = listed.iter().find(|m| m.invoice.id == "m2").unwrap();
            assert!(m2.payments.is_empty() && m2.late_sats() == 0 && m2.late_at().is_none());
            // The largest invoice so far counts invoices from the tab only.
            conn.execute(
                "UPDATE invoices SET amount_sats = 90000 WHERE id = 'shop1'",
                [],
            )?;
            conn.execute(
                "UPDATE invoices SET amount_sats = 30000 WHERE id = 'm2'",
                [],
            )?;
            let expected = conn.query_row(
                "SELECT MAX(amount_sats) FROM invoices WHERE id IN ('m1', 'm2')",
                [],
                |r| r.get::<_, i64>(0),
            )?;
            assert_eq!(largest_sats(conn, &s.id)?, expected);
            assert!(largest_sats(conn, &s.id)? < 90000);
            // A shop order's late payment never shows on the Invoices tab.
            assert!(export_all(conn, &s.id)?
                .iter()
                .all(|m| m.late_sats() != 999));
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn receipt_text_and_printable_html_are_built_safely_in_rust() {
        assert_eq!(format_sats(0), "0 sats");
        assert_eq!(format_sats(25_000), "25,000 sats");
        assert_eq!(format_sats(1_234_567), "1,234,567 sats");

        let db = Db::open(":memory:").unwrap();
        db.call(|conn| {
            let (s, _, _) = store::create(conn, "Sam's Plumbing", None)?;
            insert(conn, &new_invoice(&s.id, "inv_rcpt"))?;
            finish_new(
                conn,
                &s.id,
                "inv_rcpt",
                Some("Tap & pipe"),
                "6",
                "Alice <script>alert(1)</script>",
            )?;

            let pending = get(conn, &s.id, "inv_rcpt")?.unwrap();
            assert!(
                receipt_text(&pending, "Sam's Shop", None, true).is_none(),
                "pending invoice has no receipt"
            );
            let open_html = render_printable_html(
                &pending,
                "Sam's <Shop>",
                "2026-12-05T10:00:00Z",
                "2026-12-06T10:00:00Z",
                None,
                true,
                Some("/brand/logo?v=abc"),
                Some("#1a3f8f"),
            );
            assert!(open_html.contains("TEST MODE: play money (signet)"));
            assert!(open_html.contains("Sam&#39;s &lt;Shop&gt;"));
            assert!(open_html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
            assert!(!open_html.contains("<script>"));
            assert!(open_html.contains("/brand/logo?v=abc"));
            assert!(open_html.contains("How to pay"));

            conn.execute(
                "UPDATE invoices SET status = 'paid', paid_sats = 25000, paid_at = 1765000000 WHERE id = 'inv_rcpt'",
                [],
            )?;
            let paid = get(conn, &s.id, "inv_rcpt")?.unwrap();
            let text = receipt_text(&paid, "Sam's Plumbing", Some("2026-12-05T12:00:00Z"), true)
                .expect("paid invoice has receipt text");
            assert!(text.contains("TEST RECEIPT"));
            assert!(text.contains("Receipt from Sam's Plumbing"));
            assert!(text.contains("Invoice 6: Tap & pipe"));
            assert!(text.contains("Paid in full: 25,000 sats"));
            assert!(text.contains("Paid on 2026-12-05T12:00:00Z"));
            assert!(text.contains("Thank you!"));
            assert!(
                !text.contains("Alice"),
                "receipt text never includes customer name"
            );

            let paid_html = render_printable_html(
                &paid,
                "Sam's Plumbing",
                "2026-12-05T10:00:00Z",
                "2026-12-06T10:00:00Z",
                Some("2026-12-05T12:00:00Z"),
                false,
                Some("https://evil.example/logo.png"),
                Some("javascript:alert(1)"),
            );
            assert!(paid_html.contains("Receipt 6"));
            assert!(paid_html.contains("Paid in full"));
            assert!(
                !paid_html.contains("evil.example"),
                "external logo URL is ignored"
            );
            assert!(
                !paid_html.contains("javascript:"),
                "invalid accent colour is ignored"
            );
            Ok(())
        })
        .await
        .unwrap();
    }
}
