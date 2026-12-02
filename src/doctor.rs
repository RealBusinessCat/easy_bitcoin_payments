//! The "doctor" report: a plain-text picture of this server for whoever helps
//! the owner (a friend, a forum, an AI assistant).
//!
//! Safe to share by construction:
//! - It is built from a fixed list of facts (versions, checks, counts, settings
//!   that are not secret), never by dumping the database or the configuration.
//!   Passwords, keys, tokens, signing secrets and the recovery words are never read.
//! - Everything that comes from free text (a check's wording, a transfer's reason)
//!   goes through [`scrub`], which replaces anything that looks like a Bitcoin, Ark
//!   or Lightning address or invoice, a long hex or base64 value (keys, ids,
//!   signatures), an IP address, an e-mail address, or this server's own host names.
//! - Nothing is sent anywhere: the owner sees the text and copies it if they want.
//!
//! It does include amounts in sats and counts, which a helper needs.

use serde_json::Value;

/// Replace anything that could identify money, keys or the owner.
/// `hosts`: this server's own names (its address and aliases), replaced too.
pub fn scrub(text: &str, hosts: &[String]) -> String {
    let mut s = text.to_string();
    for h in hosts.iter().filter(|h| h.len() >= 4) {
        s = replace_ignore_case(&s, h, "<server address>");
    }
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_ascii_alphanumeric() {
            // A run of letters/digits, with the characters addresses and keys use.
            let start = i;
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric()
                    || matches!(chars[i], '_' | '-' | '+' | '/' | '=' | '.' | '@' | ':'))
            {
                i += 1;
            }
            let run: String = chars[start..i].iter().collect();
            out.push_str(&scrub_token(&run));
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

fn replace_ignore_case(hay: &str, needle: &str, with: &str) -> String {
    let (lh, ln) = (hay.to_ascii_lowercase(), needle.to_ascii_lowercase());
    let mut out = String::new();
    let mut last = 0;
    let mut from = 0;
    while let Some(p) = lh[from..].find(&ln) {
        let at = from + p;
        out.push_str(&hay[last..at]);
        out.push_str(with);
        last = at + ln.len();
        from = last;
    }
    out.push_str(&hay[last..]);
    out
}

/// One run of address-like characters: keep plain words and numbers, replace the rest.
fn scrub_token(run: &str) -> String {
    // Split off trailing sentence punctuation, which is not part of a value.
    let trimmed = run.trim_end_matches(['.', ':', ',', '-', '/']);
    let tail = &run[trimmed.len()..];
    let t = trimmed;
    let lower = t.to_ascii_lowercase();
    let replaced = if t.contains('@') && t.contains('.') {
        Some("<e-mail>")
    } else if is_ipv4(t)
        || (t.matches(':').count() >= 2 && t.chars().all(|c| c.is_ascii_hexdigit() || c == ':'))
    {
        Some("<IP address>")
    } else if lower.starts_with("http") && lower.contains("://") {
        Some("<web address>")
    } else if looks_like_bitcoin_thing(&lower) {
        Some("<address>")
    } else if t.len() >= 24 && t.chars().filter(|c| c.is_ascii_hexdigit()).count() == t.len() {
        Some("<hex>")
    } else if t.len() >= 24
        && !t.contains('.')
        && t.chars().any(|c| c.is_ascii_digit())
        && t.chars().any(|c| c.is_ascii_alphabetic())
    {
        Some("<long value>")
    } else if t.contains('.')
        && t.split('.').count() >= 2
        && t.split('.')
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        && t.split('.')
            .next_back()
            .is_some_and(|tld| tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic()))
        && !is_version(t)
    {
        // A host name like pay.myshop.com (but not a version like 0.3.4).
        Some("<host name>")
    } else {
        None
    };
    match replaced {
        Some(r) => format!("{r}{tail}"),
        None => run.to_string(),
    }
}

fn is_version(t: &str) -> bool {
    t.split('-').next().is_some_and(|core| {
        core.split('.')
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
    })
}

fn is_ipv4(t: &str) -> bool {
    let parts: Vec<&str> = t.split('.').collect();
    parts.len() == 4
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.len() <= 3 && p.chars().all(|c| c.is_ascii_digit()))
}

fn looks_like_bitcoin_thing(lower: &str) -> bool {
    const PREFIXES: [&str; 8] = [
        "bc1", "tb1", "bcrt1", "ark1", "tark1", "lnbc", "lntb", "lnbcrt",
    ];
    let bare = lower
        .strip_prefix("lightning:")
        .or_else(|| lower.strip_prefix("bitcoin:"))
        .unwrap_or(lower);
    if bare.len() >= 14 && PREFIXES.iter().any(|p| bare.starts_with(p)) {
        return true;
    }
    // Old-style addresses (base58, starting 1, 3, m, n or 2).
    bare.len() >= 26
        && bare.len() <= 35
        && bare.starts_with(['1', '3', 'm', 'n', '2'])
        && bare.chars().all(|c| c.is_ascii_alphanumeric())
}

/// Facts the report shows that the Home status does not carry.
#[derive(Debug, Default, Clone)]
pub struct Extra {
    pub generated_at: String,
    pub barkd_url_is_local: bool,
    pub https: bool,
    pub config: Vec<(String, String)>,
    pub settings: Vec<(String, String)>,
    pub watcher_last_check_secs_ago: Option<i64>,
    pub notifications: String,
    pub database: Vec<(String, String)>,
}

/// The report, from the Home status JSON and the extra facts. Everything taken
/// from free text goes through [`scrub`].
pub fn render(status: &Value, extra: &Extra, hosts: &[String]) -> String {
    let sc = |s: &str| scrub(s, hosts);
    let mut r = String::new();
    let line = |r: &mut String, k: &str, v: &str| r.push_str(&format!("{k}: {v}\n"));
    r.push_str("EASY BITCOIN PAYMENTS: DOCTOR REPORT\n");
    r.push_str("Passwords, keys, recovery words, addresses and host names are left out.\n");
    r.push_str("Read it before you share it. Nothing was sent anywhere.\n\n");
    line(&mut r, "Made at (UTC)", &extra.generated_at);
    line(&mut r, "Version", status["version"].as_str().unwrap_or("?"));
    line(&mut r, "Mode", status["mode"].as_str().unwrap_or("?"));
    line(
        &mut r,
        "Public address uses https",
        if extra.https { "yes" } else { "no" },
    );
    line(
        &mut r,
        "Wallet program on this machine",
        if extra.barkd_url_is_local {
            "yes"
        } else {
            "no"
        },
    );

    r.push_str("\n== Is everything OK? ==\n");
    for c in status["checks"].as_array().into_iter().flatten() {
        let level = c["level"].as_str().unwrap_or("?").to_ascii_uppercase();
        r.push_str(&format!(
            "[{level}] {}\n",
            sc(c["title"].as_str().unwrap_or(""))
        ));
        if let Some(d) = c["detail"].as_str().filter(|d| !d.is_empty()) {
            if level != "OK" {
                r.push_str(&format!("       {}\n", sc(d)));
            }
        }
    }

    r.push_str("\n== Wallet ==\n");
    if let Some(w) = status["wallet"].as_object() {
        let mut keys: Vec<&String> = w.keys().collect();
        keys.sort();
        for k in keys {
            let v = &w[k];
            let shown = match v {
                Value::Number(n) => n.to_string(),
                Value::Bool(b) => b.to_string(),
                Value::String(s) => sc(s),
                Value::Null => "unknown".into(),
                _ => continue,
            };
            line(&mut r, k, &shown);
        }
    }
    line(
        &mut r,
        "Last payment check",
        &extra
            .watcher_last_check_secs_ago
            .map_or("never yet".into(), |s| format!("{s} seconds ago")),
    );
    line(&mut r, "Wallet notifications", &extra.notifications);

    r.push_str("\n== Counts ==\n");
    if let Some(c) = status["counters"].as_object() {
        let mut keys: Vec<&String> = c.keys().collect();
        keys.sort();
        for k in keys {
            line(&mut r, k, &c[k].to_string());
        }
    }
    for (k, v) in &extra.database {
        line(&mut r, k, v);
    }
    line(
        &mut r,
        "Bitcoin price known",
        if status["usd_per_btc"].is_number() {
            "yes"
        } else {
            "no"
        },
    );
    line(
        &mut r,
        "Price last refreshed",
        &status["price_age_secs"]
            .as_i64()
            .map_or("never".into(), |s| format!("{s} seconds ago")),
    );

    r.push_str("\n== Settings (none of them secret) ==\n");
    for (k, v) in extra.config.iter().chain(extra.settings.iter()) {
        line(&mut r, k, &sc(v));
    }

    r.push_str("\n== Recent transfers and upkeep (newest first) ==\n");
    for s in status["recent_settlements"]
        .as_array()
        .into_iter()
        .flatten()
        .take(15)
    {
        // A held-back transfer whose sats went out with a later one reads as sent
        // later, as it does on Home, instead of "waiting" for ever.
        let status = if s["sent_later"].as_bool() == Some(true) {
            "sent later"
        } else {
            s["status"].as_str().unwrap_or("?")
        };
        let mut l = format!(
            "{} {} {} sats {}",
            s["created_at"].as_str().unwrap_or("?"),
            s["kind"].as_str().unwrap_or("?"),
            s["amount_sats"],
            status
        );
        if let Some(d) = s["detail"].as_str().filter(|d| !d.is_empty()) {
            // Long wallet answers are cut: the reason is at the start.
            let d: String = d.chars().take(240).collect();
            l.push_str(&format!(" ({})", sc(&d)));
        }
        r.push_str(&l);
        r.push('\n');
    }
    r.push_str("\nEnd of report.\n");
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ARK: &str = "tark1pe2tczy3pqflsjdvj46amgam8k4j4dxwd4wxgd39jfawf8caj9g7z2wy9d6dlzqq209rjh";

    #[test]
    fn addresses_keys_and_names_are_replaced_and_plain_words_are_kept() {
        let hosts = vec![
            "pay.myshop.com".to_string(),
            "203-0-113-7.sslip.io".to_string(),
        ];
        let cases = [
            (format!("sent to {ARK}."), "sent to <address>."),
            (
                "paid lnbc2500u1p3xyzqqqqqqqqqqqqqqqqqqqq invoice".to_string(),
                "paid <address> invoice",
            ),
            (
                "to bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq ok".to_string(),
                "to <address> ok",
            ),
            (
                "old 1BvBMSEYstWetqTFn5Au4m4GFg7xJaNVN2 one".to_string(),
                "old <address> one",
            ),
            (
                "txid a3f1c0de9b8e7d6c5b4a39281706f5e4d3c2b1a0ffeeddccbbaa998877665544".to_string(),
                "txid <hex>",
            ),
            (
                "key AbCdEf0123456789AbCdEf0123456789xyz".to_string(),
                "key <long value>",
            ),
            (
                "see https://pay.myshop.com/admin now".to_string(),
                "see https://<server address>/admin now",
            ),
            (
                "see https://shop.example.org/admin now".to_string(),
                "see <web address> now",
            ),
            (
                "host pay.myshop.com answered".to_string(),
                "host <server address> answered",
            ),
            (
                "other shop.example.org too".to_string(),
                "other <host name> too",
            ),
            (
                "from 203.0.113.7 and owner@example.com".to_string(),
                "from <IP address> and <e-mail>",
            ),
            (
                "version 0.3.4-rc1 of 21 coins".to_string(),
                "version 0.3.4-rc1 of 21 coins",
            ),
            (
                "Your wallet is not answering".to_string(),
                "Your wallet is not answering",
            ),
        ];
        for (input, want) in cases {
            assert_eq!(scrub(&input, &hosts), want, "{input}");
        }
    }

    #[test]
    fn the_report_shows_the_facts_and_none_of_the_secrets() {
        let status = json!({
            "version": "0.3.4-rc1",
            "mode": "live",
            "checks": [
                {"id": "wallet", "level": "ok", "title": "Wallet is connected", "detail": ""},
                {"id": "withdrawals", "level": "warn", "title": "A transfer failed", "detail": format!("barkd refused sending to {ARK}")}
            ],
            "wallet": {"offchain_sats": 1871, "in_round_sats": 0, "next_round_at": null},
            "counters": {"invoices_pending": 2, "webhooks_failed": 0},
            "recent_settlements": [
                {"kind": "sweep_ark", "amount_sats": 39622, "status": "broadcast", "detail": null, "destination": ARK, "created_at": "2026-11-28T03:55:42Z"}
            ],
            "usd_per_btc": 67000.0,
            "price_age_secs": 120,
        });
        let extra = Extra {
            generated_at: "2026-11-29T06:00:00Z".into(),
            https: true,
            barkd_url_is_local: true,
            config: vec![("Payout change delay".into(), "86400 seconds".into())],
            settings: vec![("Shop plugin version".into(), "0.3.3-rc6".into())],
            watcher_last_check_secs_ago: Some(4),
            notifications: "working (last answer 2 seconds ago)".into(),
            database: vec![("Payments recorded".into(), "17".into())],
        };
        let text = render(&status, &extra, &["pay.myshop.com".to_string()]);
        for want in [
            "Version: 0.3.4-rc1",
            "Mode: live",
            "[WARN] A transfer failed",
            "barkd refused sending to <address>",
            "offchain_sats: 1871",
            "invoices_pending: 2",
            "Payout change delay: 86400 seconds",
            "39622 sats broadcast",
            "Last payment check: 4 seconds ago",
            "Payments recorded: 17",
        ] {
            assert!(text.contains(want), "missing {want:?} in:\n{text}");
        }
        assert!(!text.contains("tark1"), "an address leaked:\n{text}");
        assert!(!text.contains("pay.myshop.com"), "the host leaked:\n{text}");
    }

    #[test]
    fn a_held_back_transfer_that_went_out_later_reads_as_sent_later() {
        let status = json!({
            "version": "0.3.4-rc3",
            "mode": "live",
            "checks": [],
            "recent_settlements": [
                {"kind": "sweep_ark", "amount_sats": 16339, "status": "broadcast", "sent_later": false, "detail": null, "created_at": "2026-11-25T04:36:20Z"},
                {"kind": "sweep_ark", "amount_sats": 168, "status": "waiting", "sent_later": true, "detail": "Only 168 sats are free", "created_at": "2026-11-25T03:55:47Z"},
                {"kind": "sweep_ark", "amount_sats": 400, "status": "waiting", "sent_later": false, "detail": null, "created_at": "2026-11-26T03:55:47Z"}
            ],
        });
        let extra = Extra {
            generated_at: "2026-12-01T00:00:00Z".into(),
            https: true,
            barkd_url_is_local: true,
            config: vec![],
            settings: vec![],
            watcher_last_check_secs_ago: Some(1),
            notifications: "working".into(),
            database: vec![],
        };
        let text = render(&status, &extra, &[]);
        assert!(text.contains("168 sats sent later"), "{text}");
        assert!(!text.contains("168 sats waiting"), "{text}");
        assert!(
            text.contains("400 sats waiting"),
            "one that has not gone out stays waiting: {text}"
        );
        assert!(text.contains("16339 sats broadcast"), "{text}");
    }
}
