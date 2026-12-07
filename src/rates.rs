//! The Bitcoin price: ONE source of truth for the whole server.
//!
//! A background task asks the configured public sources for the price every
//! ten minutes (all at once, a few seconds each; by default five, see
//! [`DEFAULT_SOURCE_KINDS`], or the ones chosen with `EBP_RATES_SOURCES`),
//! takes the median, and keeps the answer in memory and in the database. Everything else only READS that
//! stored price, so nothing a customer or the owner does can ever wait on, or
//! fail because of, an outside website.
//!
//! The same price serves both jobs: writing "1,000 sats ($0.40)" and turning
//! an order priced in dollars, euros and so on into sats. A price up to ten
//! minutes old can make an order a little cheaper or more expensive than the very
//! latest price; that is a small, accepted cost. What is not acceptable is
//! the server failing, so:
//!
//! - one, several or all sources failing is fine: the median of those that
//!   answered is used, and if none answered the last good price stays;
//! - a price is only set from nothing (first start, or after an hour without
//!   one) when at least two sources agree, so one wrong or hijacked source
//!   can never set the price on its own;
//! - a price is kept for up to 24 hours without a successful refresh, then
//!   dollar amounts disappear and orders priced in a currency are refused
//!   (orders priced in sats keep working);
//! - the last good price is saved, so a restart during an outage keeps it;
//! - there is no built-in fixed table of prices, in testing or anywhere else.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::db::Db;
use crate::error::AppError;
use crate::util::now_unix;

/// The currencies a shop may price in (fiat per 1 BTC). Every source is asked
/// for all of them in a single request.
pub const CURRENCIES: [&str; 7] = ["USD", "EUR", "GBP", "CHF", "CAD", "AUD", "JPY"];

/// How often the sources are asked. At this pace a source gets about 4,300
/// requests a month (Bull Bitcoin four times that: one request per currency),
/// far below any free-tier limit we know of.
pub const REFRESH_SECS: u64 = 600;

/// A price older than this is no longer used (dollars hidden, orders priced
/// in a currency refused).
pub const MAX_AGE_SECS: i64 = 86_400;

/// A price older than this is "out of date": Home says so, but it is still used.
pub const OLD_AFTER_SECS: i64 = 3_600;

/// A new price more than this far from a price under an hour old waits for
/// the next round (a broken source or a typo, not a real move).
const MAX_JUMP: f64 = 0.25;

/// When only ONE source answered, its price is taken only if it is within
/// this of a recent price. One source on its own can be wrong; two or more
/// are checked by the median. With no recent price to compare against, at
/// least two sources must agree within this of their median.
const SINGLE_SOURCE_MAX_MOVE: f64 = 0.05;

const SETTINGS_KEY: &str = "btc_price";
const MAX_BODY_BYTES: usize = 1_000_000;

/// A locked BTC quote for one currency.
#[derive(Debug, Clone)]
pub struct RateQuote {
    pub currency: String,
    /// Fiat units per 1 BTC.
    pub fiat_per_btc: f64,
    pub source: String,
    pub quoted_at: i64,
}

/// One currency's price and where it came from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Entry {
    rate: f64,
    at: i64,
    sources: Vec<String>,
}

/// The saved price for `currency` straight from the database (what the price
/// keeper last wrote), for bookkeeping at the moment a transfer is recorded.
/// `None` when there is none or it is older than [`MAX_AGE_SECS`]: a missing
/// price is left blank, never guessed.
pub fn saved_quote(conn: &rusqlite::Connection, currency: &str, now: i64) -> Option<RateQuote> {
    let json = crate::settings::get(conn, SETTINGS_KEY).ok()??;
    let saved: BTreeMap<String, Entry> = serde_json::from_str(&json).ok()?;
    let currency = currency.trim().to_uppercase();
    let entry = saved.get(&currency)?;
    if now - entry.at > MAX_AGE_SECS || !(entry.rate.is_finite() && entry.rate > 0.0) {
        return None;
    }
    Some(RateQuote {
        currency,
        fiat_per_btc: entry.rate,
        source: format!("median({})", entry.sources.join(",")),
        quoted_at: entry.at,
    })
}

/// The stored Bitcoin price. Create it with [`RateService::new`], then call
/// [`RateService::spawn`] once to keep it fresh.
#[derive(Default)]
pub struct RateService {
    prices: RwLock<BTreeMap<String, Entry>>,
    /// How many sources [`RateService::spawn`] was given; 0 until then.
    source_total: AtomicUsize,
}

#[derive(Debug, Default)]
struct MergeOutcome {
    updated: Vec<String>,
    rejected: Vec<String>,
}

/// What one refresh round did.
#[derive(Debug, Default)]
pub struct RefreshReport {
    pub answered: Vec<&'static str>,
    pub failed: Vec<String>,
    pub updated: Vec<String>,
    pub rejected: Vec<String>,
}

impl RateService {
    /// No price yet. Fill it with [`spawn`](Self::spawn).
    pub fn new() -> Self {
        Self::default()
    }

    /// For tests of other parts of the server: a price table that is already
    /// in place, as a successful refresh would have left it. The running
    /// server never calls this; it only ever holds prices it looked up.
    pub fn seeded_for_tests(rates: &[(&str, f64)]) -> Self {
        let service = Self::new();
        {
            let mut prices = service.write();
            for (currency, rate) in rates {
                prices.insert(
                    currency.to_uppercase(),
                    Entry {
                        rate: *rate,
                        at: now_unix(),
                        sources: vec!["test".to_string()],
                    },
                );
            }
        }
        service
    }

    fn read(&self) -> RwLockReadGuard<'_, BTreeMap<String, Entry>> {
        self.prices.read().unwrap_or_else(|e| e.into_inner())
    }

    fn write(&self) -> RwLockWriteGuard<'_, BTreeMap<String, Entry>> {
        self.prices.write().unwrap_or_else(|e| e.into_inner())
    }

    /// The price of one bitcoin in `currency`, or an error that says why not.
    /// Never waits on the network.
    pub fn quote(&self, currency: &str) -> Result<RateQuote, AppError> {
        let currency = currency.trim().to_uppercase();
        if currency.len() != 3 || !currency.chars().all(|c| c.is_ascii_alphabetic()) {
            return Err(AppError::BadRequest(format!(
                "unsupported currency: {currency}"
            )));
        }
        if !CURRENCIES.contains(&currency.as_str()) {
            return Err(AppError::BadRequest(format!(
                "unsupported currency: {currency} (supported: {})",
                CURRENCIES.join(", ")
            )));
        }
        let now = now_unix();
        let prices = self.read();
        match prices.get(&currency) {
            Some(entry) if now - entry.at <= MAX_AGE_SECS => Ok(RateQuote {
                currency,
                fiat_per_btc: entry.rate,
                source: format!("median({})", entry.sources.join(",")),
                quoted_at: entry.at,
            }),
            _ => Err(AppError::Unavailable(format!(
                "The Bitcoin price for {currency} is not available right now, so a payment priced in {currency} cannot be created. Try again in a few minutes, or price it in sats."
            ))),
        }
    }

    /// The currencies that have a recent price right now, in the usual order
    /// (USD first). Only what the server already looks up; never asks for more.
    pub fn available_currencies(&self) -> Vec<String> {
        CURRENCIES
            .iter()
            .filter(|c| self.quote(c).is_ok())
            .map(|c| c.to_string())
            .collect()
    }

    /// Dollars per bitcoin for "(about $0.40)" labels, or `None` when unknown.
    pub fn usd_per_btc(&self) -> Option<f64> {
        self.quote("USD").ok().map(|q| q.fiat_per_btc)
    }

    /// Which sources the current dollar price came from (for the admin
    /// status: "4 of 5 answering" is fine, 1 is worth a look).
    pub fn usd_sources(&self) -> Vec<String> {
        self.read()
            .get("USD")
            .map(|e| e.sources.clone())
            .unwrap_or_default()
    }

    /// How many price sources are configured (for the admin status, next to
    /// [`usd_sources`](Self::usd_sources)). The default set until `spawn` runs.
    pub fn sources_total(&self) -> usize {
        match self.source_total.load(Ordering::Relaxed) {
            0 => DEFAULT_SOURCE_KINDS.len(),
            n => n,
        }
    }

    /// Seconds since the newest price was fetched; `None` = never.
    pub fn newest_age_secs(&self) -> Option<i64> {
        let now = now_unix();
        self.read()
            .values()
            .map(|e| e.at)
            .max()
            .map(|at| (now - at).max(0))
    }

    /// Fold one round of answers in: median per currency, and a price that
    /// jumps far from a recent one waits for the next round.
    fn merge(&self, samples: HashMap<String, Vec<(&'static str, f64)>>, now: i64) -> MergeOutcome {
        let mut outcome = MergeOutcome::default();
        let mut prices = self.write();
        for (currency, answers) in samples {
            let Some(rate) = median(answers.iter().map(|(_, r)| *r).collect()) else {
                continue;
            };
            let recent = prices
                .get(&currency)
                .filter(|previous| now - previous.at < OLD_AFTER_SECS)
                .map(|previous| previous.rate);
            if let Some(previous_rate) = recent {
                let moved = ((rate / previous_rate) - 1.0).abs();
                let limit = if answers.len() < 2 {
                    SINGLE_SOURCE_MAX_MOVE
                } else {
                    MAX_JUMP
                };
                if moved > limit {
                    outcome.rejected.push(currency);
                    continue;
                }
            } else {
                // Nothing recent to compare with (first start, or an hour
                // without a price): two sources must agree. Until they do, an
                // older price (under a day) stays in use.
                let agreeing = answers
                    .iter()
                    .filter(|(_, r)| ((r / rate) - 1.0).abs() <= SINGLE_SOURCE_MAX_MOVE)
                    .count();
                if agreeing < 2 {
                    outcome.rejected.push(currency);
                    continue;
                }
            }
            let mut names: Vec<String> = answers.iter().map(|(n, _)| (*n).to_string()).collect();
            names.sort();
            names.dedup();
            prices.insert(
                currency.clone(),
                Entry {
                    rate,
                    at: now,
                    sources: names,
                },
            );
            outcome.updated.push(currency);
        }
        outcome.updated.sort();
        outcome.rejected.sort();
        outcome
    }

    /// Ask every source at once and fold the answers in. Never fails: when
    /// nothing answers, the stored price simply stays.
    pub async fn refresh(&self, client: &reqwest::Client, sources: &[Source]) -> RefreshReport {
        let mut lookups = tokio::task::JoinSet::new();
        for source in sources {
            let client = client.clone();
            let source = source.clone();
            lookups.spawn(async move {
                let result = fetch_one(&client, &source).await;
                (source.kind.name(), result)
            });
        }

        let mut report = RefreshReport::default();
        let mut samples: HashMap<String, Vec<(&'static str, f64)>> = HashMap::new();
        while let Some(joined) = lookups.join_next().await {
            match joined {
                Ok((name, Ok(rates))) => {
                    report.answered.push(name);
                    for (currency, rate) in rates {
                        samples.entry(currency).or_default().push((name, rate));
                    }
                }
                Ok((name, Err(why))) => report.failed.push(format!("{name}: {why}")),
                Err(why) => report.failed.push(format!("a price lookup crashed: {why}")),
            }
        }
        report.answered.sort();

        let outcome = self.merge(samples, now_unix());
        report.updated = outcome.updated;
        report.rejected = outcome.rejected;
        report
    }

    fn snapshot_json(&self) -> String {
        serde_json::to_string(&*self.read()).unwrap_or_default()
    }

    /// Restore a saved price (after a restart). Anything odd is ignored.
    fn load_json(&self, json: &str) {
        let Ok(saved) = serde_json::from_str::<BTreeMap<String, Entry>>(json) else {
            return;
        };
        let now = now_unix();
        let mut prices = self.write();
        for (currency, entry) in saved {
            let sane = CURRENCIES.contains(&currency.as_str())
                && entry.rate.is_finite()
                && entry.rate > 0.0
                && entry.at <= now + 300
                && entry.sources.len() <= 10;
            let newer = prices.get(&currency).is_none_or(|have| have.at < entry.at);
            if sane && newer {
                prices.insert(currency, entry);
            }
        }
    }

    /// Keep the price fresh for as long as the server runs: restore the saved
    /// one, then refresh now and every [`REFRESH_SECS`]. A failing or even
    /// crashing round only loses that round.
    pub fn spawn(self: Arc<Self>, db: Db, timeout_secs: u64, kinds: &[SourceKind]) {
        let sources = sources_for(kinds);
        self.source_total.store(sources.len(), Ordering::Relaxed);
        tracing::info!(
            sources = %kinds.iter().map(|k| k.name()).collect::<Vec<_>>().join(","),
            "Bitcoin price sources"
        );
        tokio::spawn(async move {
            if let Ok(Some(json)) = db.call(|c| crate::settings::get(c, SETTINGS_KEY)).await {
                self.load_json(&json);
            }
            let client = reqwest::Client::builder()
                .timeout(Duration::from_secs(timeout_secs.max(1)))
                .user_agent(concat!("ebp/", env!("CARGO_PKG_VERSION")))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new());
            let mut tick = tokio::time::interval(Duration::from_secs(REFRESH_SECS));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                let this = self.clone();
                let (client, sources, db) = (client.clone(), sources.clone(), db.clone());
                let round = tokio::spawn(async move {
                    this.run_round(&client, &sources, &db).await;
                });
                if let Err(why) = round.await {
                    tracing::warn!(error = %why, "price refresh crashed; trying again next round");
                }
            }
        });
    }

    async fn run_round(&self, client: &reqwest::Client, sources: &[Source], db: &Db) {
        let report = self.refresh(client, sources).await;
        if report.answered.is_empty() {
            tracing::warn!(
                failed = %report.failed.join("; "),
                "no price source answered; keeping the last good price"
            );
        } else {
            tracing::debug!(answered = ?report.answered, failed = ?report.failed, "price refreshed");
        }
        if !report.rejected.is_empty() {
            tracing::warn!(
                currencies = ?report.rejected,
                "a new price was far from the last one; waiting for the next round to confirm"
            );
        }
        if !report.updated.is_empty() {
            let json = self.snapshot_json();
            let _ = db
                .call(move |c| crate::settings::set(c, SETTINGS_KEY, &json))
                .await;
        }
    }
}

/// The public sources. Four answer for all [`CURRENCIES`] in one request;
/// Bull Bitcoin is asked once per currency in [`BULL_CURRENCIES`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    MempoolSpace,
    BlockchainInfo,
    Kraken,
    Coinbase,
    BullBitcoin,
}

/// The currencies Bull Bitcoin's public `getRate` call quotes against BTC.
/// It answers "pair not supported" for the others (GBP, CHF and JPY), so
/// those are never asked of it.
pub const BULL_CURRENCIES: [&str; 4] = ["USD", "EUR", "CAD", "AUD"];

/// The five default sources asked every round when none are chosen.
pub const DEFAULT_SOURCE_KINDS: [SourceKind; 5] = [
    SourceKind::MempoolSpace,
    SourceKind::BlockchainInfo,
    SourceKind::Kraken,
    SourceKind::Coinbase,
    SourceKind::BullBitcoin,
];

/// At least this many sources must be configured (and must agree before a
/// price is set from nothing).
pub const MIN_SOURCES: usize = 2;

/// A source and the address to ask.
#[derive(Debug, Clone)]
pub struct Source {
    pub kind: SourceKind,
    pub url: String,
}

/// The sources asked every round when none are chosen.
pub fn default_sources() -> Vec<Source> {
    sources_for(&DEFAULT_SOURCE_KINDS)
}

/// The given sources, each with its usual address.
pub fn sources_for(kinds: &[SourceKind]) -> Vec<Source> {
    kinds
        .iter()
        .map(|&kind| Source {
            kind,
            url: kind.default_url(),
        })
        .collect()
}

/// Read a chosen list of sources, such as `bullbitcoin,mempool`. Names are
/// not case sensitive and spaces around them are ignored. `Err` is a plain
/// sentence saying what is wrong: an empty list or entry, fewer than
/// [`MIN_SOURCES`] sources, a name that is not a source, or a source named
/// twice (it would count twice in the median).
pub fn parse_source_list(raw: &str) -> Result<Vec<SourceKind>, String> {
    parse_source_names(raw.split(','))
}

/// Like [`parse_source_list`], for a list that is already split up.
pub fn parse_source_names<I, S>(names: I) -> Result<Vec<SourceKind>, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut kinds: Vec<SourceKind> = Vec::new();
    for name in names {
        let name = name.as_ref().trim();
        if name.is_empty() {
            return Err(format!(
                "a source name is empty (choose at least {MIN_SOURCES} from: {})",
                SourceKind::choices()
            ));
        }
        let Some(kind) = SourceKind::from_config_name(name) else {
            return Err(format!(
                "\"{name}\" is not a price source (choose from: {})",
                SourceKind::choices()
            ));
        };
        if kinds.contains(&kind) {
            return Err(format!("\"{name}\" is listed twice"));
        }
        kinds.push(kind);
    }
    if kinds.is_empty() {
        return Err(format!(
            "the list is empty; name at least {MIN_SOURCES} sources (choose from: {})",
            SourceKind::choices()
        ));
    }
    if kinds.len() < MIN_SOURCES {
        return Err(format!(
            "name at least {MIN_SOURCES} price sources for resiliency (got {}; choose from: {})",
            kinds.len(),
            SourceKind::choices()
        ));
    }
    Ok(kinds)
}

impl SourceKind {
    /// Every source, in the order [`SourceKind::choices`] lists them.
    pub const ALL: [SourceKind; 5] = [
        Self::MempoolSpace,
        Self::BlockchainInfo,
        Self::Kraken,
        Self::Coinbase,
        Self::BullBitcoin,
    ];

    /// The name used to choose this source (`EBP_RATES_SOURCES`, `rates_sources`).
    pub fn config_name(self) -> &'static str {
        match self {
            Self::MempoolSpace => "mempool",
            Self::BlockchainInfo => "blockchain",
            Self::Kraken => "kraken",
            Self::Coinbase => "coinbase",
            Self::BullBitcoin => "bullbitcoin",
        }
    }

    /// The source called `name` (any letter case). The names in logs and the
    /// admin status (`mempool.space`, `blockchain.info`) are accepted too.
    pub fn from_config_name(name: &str) -> Option<Self> {
        let name = name.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|kind| name == kind.config_name() || name == kind.name())
    }

    /// The names that can be chosen, for messages.
    pub fn choices() -> String {
        Self::ALL
            .iter()
            .map(|kind| kind.config_name())
            .collect::<Vec<_>>()
            .join(", ")
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::MempoolSpace => "mempool.space",
            Self::BlockchainInfo => "blockchain.info",
            Self::Kraken => "kraken",
            Self::Coinbase => "coinbase",
            Self::BullBitcoin => "bullbitcoin",
        }
    }

    fn default_url(self) -> String {
        match self {
            Self::MempoolSpace => "https://mempool.space/api/v1/prices".to_string(),
            Self::BlockchainInfo => "https://blockchain.info/ticker".to_string(),
            Self::Kraken => format!(
                "https://api.kraken.com/0/public/Ticker?pair={}",
                CURRENCIES
                    .iter()
                    .map(|c| format!("XBT{c}"))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            Self::Coinbase => "https://api.coinbase.com/v2/exchange-rates?currency=BTC".to_string(),
            // A public JSON-RPC call (POST), one currency per request.
            Self::BullBitcoin => "https://www.bullbitcoin.com/api/price".to_string(),
        }
    }

    /// Pull every usable fiat-per-BTC price out of one source's JSON answer.
    fn parse(self, body: &Value) -> HashMap<String, f64> {
        if self == Self::BullBitcoin {
            return parse_bull_bitcoin(body);
        }
        let mut out = HashMap::new();
        for currency in CURRENCIES {
            let rate = match self {
                // {"time": 1700000000, "USD": 65432.1, "EUR": 60111.0, ...}
                Self::MempoolSpace => body.get(currency).and_then(Value::as_f64),
                // {"USD": {"15m": ..., "last": 65432.1, ...}, ...}
                Self::BlockchainInfo => body
                    .get(currency)
                    .and_then(|v| v.get("last"))
                    .and_then(Value::as_f64),
                // {"error": [], "result": {"XXBTZUSD": {"c": ["65432.1", "0.01"], ...}, ...}}
                Self::Kraken => body
                    .get("result")
                    .and_then(Value::as_object)
                    .and_then(|pairs| {
                        pairs
                            .iter()
                            .find(|(key, _)| key.contains("XBT") && key.ends_with(currency))
                            .map(|(_, value)| value)
                    })
                    .and_then(|v| v.get("c"))
                    .and_then(|c| c.get(0))
                    .and_then(Value::as_str)
                    .and_then(|s| s.parse::<f64>().ok()),
                // {"data": {"currency": "BTC", "rates": {"USD": "65432.1", ...}}}
                Self::Coinbase => body
                    .get("data")
                    .and_then(|d| d.get("rates"))
                    .and_then(|r| r.get(currency))
                    .and_then(Value::as_str)
                    .and_then(|s| s.parse::<f64>().ok()),
                // Answered before the loop (one quote per answer).
                Self::BullBitcoin => None,
            };
            if let Some(rate) = rate.filter(|r| r.is_finite() && *r > 0.0) {
                out.insert(currency.to_string(), rate);
            }
        }
        out
    }
}

/// One Bull Bitcoin `getRate` answer is one currency's quote:
/// `{"result": {"element": {"fromCurrency": "BTC", "toCurrency": "USD",
/// "precision": 2, "price": 4380587, "indexPrice": 4497114, ...}}}`.
/// The numbers are whole units of 10^-precision. `price` already has Bull's
/// own spread in it; `indexPrice` is the market rate and is the one used.
fn parse_bull_bitcoin(body: &Value) -> HashMap<String, f64> {
    let mut out = HashMap::new();
    if body.get("error").is_some_and(|e| !e.is_null()) {
        return out;
    }
    let Some(element) = body.get("result").and_then(|r| r.get("element")) else {
        return out;
    };
    if element.get("fromCurrency").and_then(Value::as_str) != Some("BTC") {
        return out;
    }
    let Some(currency) = element
        .get("toCurrency")
        .and_then(Value::as_str)
        .and_then(|c| BULL_CURRENCIES.iter().find(|known| **known == c))
    else {
        return out;
    };
    let Some(precision) = element
        .get("precision")
        .and_then(Value::as_u64)
        .filter(|p| *p <= 8)
    else {
        return out;
    };
    let rate = element
        .get("indexPrice")
        .and_then(Value::as_f64)
        .map(|raw| raw / 10f64.powi(precision as i32));
    if let Some(rate) = rate.filter(|r| r.is_finite() && *r > 0.0) {
        out.insert((*currency).to_string(), rate);
    }
    out
}

/// Median of the sample, `None` when it is empty. Even-sized samples average
/// their two middle values; sorting keeps one wild source from dragging the
/// price anywhere but the middle.
fn median(mut values: Vec<f64>) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(|a, b| a.total_cmp(b));
    let mid = values.len() / 2;
    if values.len() % 2 == 1 {
        Some(values[mid])
    } else {
        Some((values[mid - 1] + values[mid]) / 2.0)
    }
}

/// Send a request and read its JSON answer. `Err` is a plain-words reason.
async fn fetch_json(request: reqwest::RequestBuilder) -> Result<Value, String> {
    let response = request
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?;
    let bytes = response.bytes().await.map_err(|e| e.to_string())?;
    if bytes.len() > MAX_BODY_BYTES {
        return Err("the answer was unexpectedly large".to_string());
    }
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}

/// Ask one source. `Err` is a plain-words reason for the log.
async fn fetch_one(
    client: &reqwest::Client,
    source: &Source,
) -> Result<HashMap<String, f64>, String> {
    let rates = match source.kind {
        SourceKind::BullBitcoin => fetch_bull_bitcoin(client, &source.url).await?,
        _ => {
            let body = fetch_json(client.get(&source.url)).await?;
            source.kind.parse(&body)
        }
    };
    if rates.is_empty() {
        return Err("no usable prices in the answer".to_string());
    }
    Ok(rates)
}

/// Bull Bitcoin answers one currency per call, so ask for each of
/// [`BULL_CURRENCIES`] at once. A currency that fails is skipped; it is an
/// error only when none of them gave a price.
async fn fetch_bull_bitcoin(
    client: &reqwest::Client,
    url: &str,
) -> Result<HashMap<String, f64>, String> {
    let mut lookups = tokio::task::JoinSet::new();
    for currency in BULL_CURRENCIES {
        let request = client.post(url).json(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": format!("ebp-{currency}"),
            "method": "getRate",
            "params": {"element": {"fromCurrency": "BTC", "toCurrency": currency}},
        }));
        lookups.spawn(async move {
            let rates = fetch_json(request)
                .await
                .map(|body| parse_bull_bitcoin(&body));
            (currency, rates)
        });
    }
    let mut out = HashMap::new();
    let mut problems = Vec::new();
    while let Some(joined) = lookups.join_next().await {
        match joined {
            // Keep only the currency that was asked for.
            Ok((currency, Ok(mut rates))) => match rates.remove(currency) {
                Some(rate) => {
                    out.insert(currency.to_string(), rate);
                }
                None => problems.push(format!("{currency}: no usable price")),
            },
            Ok((currency, Err(why))) => problems.push(format!("{currency}: {why}")),
            Err(why) => problems.push(format!("a price lookup crashed: {why}")),
        }
    }
    if out.is_empty() {
        problems.sort();
        return Err(problems.join("; "));
    }
    Ok(out)
}

/// Convert a fiat amount to sats at a locked rate, rounding to the nearest sat.
pub fn fiat_to_sats(fiat_amount: f64, fiat_per_btc: f64) -> Result<i64, AppError> {
    if !fiat_amount.is_finite() || fiat_amount <= 0.0 {
        return Err(AppError::BadRequest(
            "fiat amount must be a positive number".into(),
        ));
    }
    if !fiat_per_btc.is_finite() || fiat_per_btc <= 0.0 {
        return Err(AppError::Internal("invalid BTC rate".into()));
    }

    let sats = (fiat_amount / fiat_per_btc) * 100_000_000.0;

    // Upper bound = the entire bitcoin money supply in sats
    // (`invoice::MAX_INVOICE_SATS`, also enforced at insert). Rejecting here
    // gives the fiat path the same early 400 the `sats` path has instead of
    // letting an absurd conversion travel as far as the insert.
    if !sats.is_finite() || sats < 1.0 || sats > crate::invoice::MAX_INVOICE_SATS as f64 {
        return Err(AppError::BadRequest(
            "amount is out of the supported range".into(),
        ));
    }

    Ok(sats.round() as i64)
}

/// "1,000 sats (€0.38)" in the given currency when its price is known, else
/// "1,000 sats". Same rounding as the dollar version; yen has no decimals.
pub fn sats_with_fiat(sats: i64, fiat: Option<(&str, f64)>) -> String {
    let Some((code, rate)) = fiat.filter(|(_, r)| r.is_finite() && *r > 0.0) else {
        return sats_with_usd(sats, None);
    };
    if code == "USD" {
        return sats_with_usd(sats, Some(rate));
    }
    let plain = sats_with_usd(sats, None);
    let (symbol, decimals) = match code {
        "EUR" => ("\u{20ac}", 2),
        "GBP" => ("\u{a3}", 2),
        "JPY" => ("\u{a5}", 0),
        "CAD" => ("CA$", 2),
        "AUD" => ("A$", 2),
        "CHF" => ("CHF\u{a0}", 2),
        _ => return plain,
    };
    let value = sats.abs() as f64 / 1e8 * rate;
    let unit = 10f64.powi(decimals);
    let amount = if value > 0.0 && value < 1.0 / unit {
        format!("<{symbol}{}", if decimals == 0 { "1" } else { "0.01" })
    } else {
        let minor = (value * unit).round() as i64;
        let mut whole = (minor / unit as i64).to_string();
        let mut j = whole.len();
        while j > 3 {
            j -= 3;
            whole.insert(j, ',');
        }
        if decimals == 0 {
            format!("{symbol}{whole}")
        } else {
            format!("{symbol}{whole}.{:02}", minor % unit as i64)
        }
    };
    format!("{plain} ({amount})")
}

/// "1,000 sats ($0.40)" when a dollar price is known, else "1,000 sats".
pub fn sats_with_usd(sats: i64, usd_per_btc: Option<f64>) -> String {
    let mut digits = sats.abs().to_string();
    let mut i = digits.len();
    while i > 3 {
        i -= 3;
        digits.insert(i, ',');
    }
    let sign = if sats < 0 { "-" } else { "" };
    match usd_per_btc.filter(|r| r.is_finite() && *r > 0.0) {
        None => format!("{sign}{digits} sats"),
        Some(rate) => {
            let usd = sats.abs() as f64 / 1e8 * rate;
            let amount = if usd > 0.0 && usd < 0.01 {
                "<$0.01".to_string()
            } else {
                let cents = (usd * 100.0).round() as i64;
                let mut whole = (cents / 100).to_string();
                let mut j = whole.len();
                while j > 3 {
                    j -= 3;
                    whole.insert(j, ',');
                }
                format!("${whole}.{:02}", cents % 100)
            };
            format!("{sign}{digits} sats ({amount})")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        routing::{get, post},
        Json, Router,
    };
    use serde_json::json;

    #[test]
    fn only_currencies_with_a_price_are_offered_in_the_usual_order() {
        assert!(RateService::new().available_currencies().is_empty());
        let r =
            RateService::seeded_for_tests(&[("EUR", 60_000.0), ("USD", 65_000.0), ("XYZ", 1.0)]);
        assert_eq!(r.available_currencies(), vec!["USD", "EUR"]);
    }

    #[test]
    fn fiat_amounts_beyond_the_money_supply_are_rejected() {
        // 95,000 per BTC: 1e12 fiat ≈ 1.05e7 BTC ≈ 1.05e15 sats is still
        // possible, but 1e13 fiat exceeds 21M BTC.
        assert!(fiat_to_sats(1e13, 95_000.0).is_err());
        assert!(fiat_to_sats(42.0, 95_000.0).is_ok());
    }

    #[test]
    fn fiat_conversion_rounds_to_nearest_sat() {
        // 42.00 EUR at 95,000 EUR/BTC = 0.000442105263 BTC = 44,210.53 sats -> 44,211
        assert_eq!(fiat_to_sats(42.0, 95_000.0).unwrap(), 44_211);
        // 1 EUR at 100,000 EUR/BTC = 1,000 sats exactly
        assert_eq!(fiat_to_sats(1.0, 100_000.0).unwrap(), 1_000);
    }

    #[test]
    fn tiny_amounts_are_rejected_rather_than_rounded_to_zero() {
        assert!(fiat_to_sats(0.0000001, 95_000.0).is_err());
    }

    #[test]
    fn non_positive_amounts_are_rejected() {
        assert!(fiat_to_sats(0.0, 95_000.0).is_err());
        assert!(fiat_to_sats(-5.0, 95_000.0).is_err());
        assert!(fiat_to_sats(f64::NAN, 95_000.0).is_err());
        assert!(fiat_to_sats(10.0, 0.0).is_err());
    }

    #[test]
    fn median_of_odd_samples_is_the_middle_value() {
        assert_eq!(median(vec![3.0, 1.0, 2.0]), Some(2.0));
        assert_eq!(median(vec![1000.0, 101.0, 100.0]), Some(101.0));
    }

    #[test]
    fn median_of_even_samples_averages_the_middle_two() {
        assert_eq!(median(vec![4.0, 1.0, 3.0, 2.0]), Some(2.5));
    }

    #[test]
    fn median_of_empty_and_single_samples() {
        assert_eq!(median(Vec::new()), None);
        assert_eq!(median(vec![1.0]), Some(1.0));
    }

    #[test]
    fn every_source_answer_shape_parses() {
        let mempool = json!({"time": 1_700_000_000, "USD": 65_432.1, "EUR": 60_111.0});
        let p = SourceKind::MempoolSpace.parse(&mempool);
        assert_eq!(p.get("USD"), Some(&65_432.1));
        assert_eq!(p.get("EUR"), Some(&60_111.0));
        assert_eq!(
            p.get("GBP"),
            None,
            "time is not a currency, missing ones are skipped"
        );

        let blockchain = json!({
            "USD": {"15m": 65_000.0, "last": 65_432.1, "symbol": "$"},
            "CHF": {"last": 58_000.0}
        });
        let p = SourceKind::BlockchainInfo.parse(&blockchain);
        assert_eq!(p.get("USD"), Some(&65_432.1));
        assert_eq!(p.get("CHF"), Some(&58_000.0));

        let kraken = json!({"error": [], "result": {
            "XXBTZUSD": {"c": ["65432.10", "0.5"]},
            "XXBTZEUR": {"c": ["60111.00", "0.5"]},
            "XBTCHF": {"c": ["58000.00", "0.5"]}
        }});
        let p = SourceKind::Kraken.parse(&kraken);
        assert_eq!(p.get("USD"), Some(&65_432.1));
        assert_eq!(p.get("EUR"), Some(&60_111.0));
        assert_eq!(p.get("CHF"), Some(&58_000.0));
        assert_eq!(p.get("JPY"), None);

        let coinbase = json!({"data": {"currency": "BTC", "rates": {"USD": "65432.1", "EUR": "60111.0", "XYZ": "1"}}});
        let p = SourceKind::Coinbase.parse(&coinbase);
        assert_eq!(p.get("USD"), Some(&65_432.1));
        assert_eq!(p.get("EUR"), Some(&60_111.0));
        assert_eq!(p.len(), 2);
    }

    fn bull_answer(currency: &str, price: i64, index_price: i64) -> Value {
        json!({"jsonrpc": "2.0", "id": "x", "result": {"element": {
            "fromCurrency": "BTC",
            "toCurrency": currency,
            "price": price,
            "priceCurrency": currency,
            "precision": 2,
            "indexPrice": index_price,
            "createdAt": "2026-12-06T11:22:51.297Z"
        }}})
    }

    #[test]
    fn bull_bitcoin_answers_parse_to_the_index_price() {
        // The spread price (4,380,587) is ignored; the index price is used,
        // scaled down by the precision.
        let p = SourceKind::BullBitcoin.parse(&bull_answer("USD", 4_380_587, 4_497_114));
        assert_eq!(p.len(), 1);
        assert_eq!(p.get("USD"), Some(&44_971.14));
        let p = SourceKind::BullBitcoin.parse(&bull_answer("AUD", 6_608_818, 6_867_600));
        assert_eq!(p.get("AUD"), Some(&68_676.0));

        // Exact precision bounds (0 and 8) and explicit JSON-RPC `"error": null` are accepted.
        let mut max_prec = bull_answer("CAD", 1, 8_912_345_678_900);
        max_prec["error"] = json!(null);
        max_prec["result"]["element"]["precision"] = json!(8);
        assert_eq!(
            SourceKind::BullBitcoin.parse(&max_prec).get("CAD"),
            Some(&89_123.456789)
        );
        let mut zero_prec = bull_answer("USD", 1, 95_000);
        zero_prec["result"]["element"]["precision"] = json!(0);
        assert_eq!(
            SourceKind::BullBitcoin.parse(&zero_prec).get("USD"),
            Some(&95_000.0)
        );
    }

    #[test]
    fn bull_bitcoin_answers_that_are_not_a_usable_quote_are_skipped() {
        let usable = bull_answer("EUR", 4_027_636, 4_151_585);
        assert_eq!(SourceKind::BullBitcoin.parse(&usable).len(), 1);

        // An error answer (a pair Bull does not quote).
        let error = json!({"jsonrpc": "2.0", "id": "x", "error": {
            "code": -32602, "message": "Invalid Params",
            "data": {"apiError": {"code": "ERR_PRC_PAIR404"}}
        }});
        assert!(SourceKind::BullBitcoin.parse(&error).is_empty());

        // A currency it is not asked for, the wrong direction, a missing or
        // silly precision, and a zero, negative or non-number price.
        assert!(SourceKind::BullBitcoin
            .parse(&bull_answer("JPY", 1, 9_000_000))
            .is_empty());
        let mut backwards = usable.clone();
        backwards["result"]["element"]["fromCurrency"] = json!("USD");
        assert!(SourceKind::BullBitcoin.parse(&backwards).is_empty());
        let mut no_precision = usable.clone();
        no_precision["result"]["element"]
            .as_object_mut()
            .unwrap()
            .remove("precision");
        assert!(SourceKind::BullBitcoin.parse(&no_precision).is_empty());
        let mut huge_precision = usable.clone();
        huge_precision["result"]["element"]["precision"] = json!(9);
        assert!(SourceKind::BullBitcoin.parse(&huge_precision).is_empty());
        for bad in [json!(0), json!(-5), json!("4151585"), json!(null)] {
            let mut answer = usable.clone();
            answer["result"]["element"]["indexPrice"] = bad;
            assert!(SourceKind::BullBitcoin.parse(&answer).is_empty());
        }
    }

    #[test]
    fn junk_answers_give_no_prices() {
        for kind in SourceKind::ALL {
            assert!(kind.parse(&json!({})).is_empty());
            assert!(kind.parse(&json!([1, 2, 3])).is_empty());
            assert!(kind.parse(&json!("html error page")).is_empty());
        }
        // zero, negative and non-numbers never become a price
        assert!(SourceKind::MempoolSpace
            .parse(&json!({"USD": 0, "EUR": -5.0, "GBP": "x"}))
            .is_empty());
    }

    #[test]
    fn quotes_follow_the_stored_price() {
        let service = RateService::seeded_for_tests(&[("EUR", 95_000.0), ("usd", 88_000.0)]);
        let quote = service.quote("eur").unwrap();
        assert_eq!(quote.currency, "EUR");
        assert_eq!(quote.fiat_per_btc, 95_000.0);
        assert!(quote.source.contains("median("));
        assert_eq!(service.usd_per_btc(), Some(88_000.0));
    }

    #[test]
    fn no_price_means_unavailable_not_a_guess() {
        let service = RateService::new();
        assert!(matches!(
            service.quote("USD").unwrap_err(),
            AppError::Unavailable(_)
        ));
        assert_eq!(service.usd_per_btc(), None);
        assert_eq!(service.newest_age_secs(), None);
    }

    #[test]
    fn unknown_or_malformed_currencies_are_bad_requests() {
        let service = RateService::seeded_for_tests(&[("USD", 1.0)]);
        for bad in ["XYZ", "us", "euro", "EU1", ""] {
            assert!(
                matches!(service.quote(bad).unwrap_err(), AppError::BadRequest(_)),
                "{bad}"
            );
        }
    }

    #[test]
    fn a_price_older_than_a_day_is_no_longer_used() {
        let service = RateService::seeded_for_tests(&[("USD", 50_000.0)]);
        service.write().get_mut("USD").unwrap().at -= MAX_AGE_SECS + 5;
        assert!(matches!(
            service.quote("USD").unwrap_err(),
            AppError::Unavailable(_)
        ));
        assert_eq!(service.usd_per_btc(), None);
        assert!(service.newest_age_secs().unwrap() > MAX_AGE_SECS);
    }

    fn samples(pairs: &[(&'static str, f64)]) -> HashMap<String, Vec<(&'static str, f64)>> {
        let mut m = HashMap::new();
        m.insert(
            "USD".to_string(),
            pairs.iter().map(|(n, r)| (*n, *r)).collect(),
        );
        m
    }

    #[test]
    fn sats_are_written_with_dollars_when_a_price_is_known() {
        assert_eq!(sats_with_usd(1_000, Some(40_000.0)), "1,000 sats ($0.40)");
        assert_eq!(sats_with_usd(1_000, None), "1,000 sats");
        assert_eq!(sats_with_usd(0, Some(40_000.0)), "0 sats ($0.00)");
        assert_eq!(sats_with_usd(5, Some(40_000.0)), "5 sats (<$0.01)");
        assert_eq!(
            sats_with_usd(250_000_000, Some(88_000.0)),
            "250,000,000 sats ($220,000.00)"
        );
        assert_eq!(sats_with_usd(1_000, Some(f64::NAN)), "1,000 sats");
        assert_eq!(sats_with_fiat(1_000, Some(("EUR", f64::NAN))), "1,000 sats");
        assert_eq!(sats_with_fiat(1_000, None), "1,000 sats");
    }

    #[test]
    fn the_median_of_whoever_answered_is_used() {
        let service = RateService::new();
        let now = now_unix();
        let out = service.merge(samples(&[("a", 100.0), ("b", 101.0), ("c", 900.0)]), now);
        assert_eq!(out.updated, vec!["USD".to_string()]);
        assert_eq!(
            service.usd_per_btc(),
            Some(101.0),
            "one wild source is ignored"
        );

        // From nothing, one answer is not enough: one source can be wrong.
        let single = RateService::new();
        let out = single.merge(samples(&[("only", 77.0)]), now);
        assert_eq!(out.rejected, vec!["USD".to_string()]);
        assert_eq!(single.usd_per_btc(), None, "one answer alone sets no price");

        // Two answers that disagree set nothing either; two that agree do.
        let out = single.merge(samples(&[("a", 77.0), ("b", 99.0)]), now);
        assert_eq!(out.rejected, vec!["USD".to_string()]);
        assert_eq!(single.usd_per_btc(), None);
        let out = single.merge(samples(&[("a", 77.0), ("b", 78.0), ("c", 400.0)]), now);
        assert_eq!(out.updated, vec!["USD".to_string()]);
        assert_eq!(single.usd_per_btc(), Some(78.0));
    }

    #[test]
    fn nothing_answering_keeps_the_last_good_price() {
        let service = RateService::seeded_for_tests(&[("USD", 50_000.0)]);
        let out = service.merge(HashMap::new(), now_unix());
        assert!(out.updated.is_empty());
        assert_eq!(service.usd_per_btc(), Some(50_000.0));
    }

    #[test]
    fn a_sudden_jump_waits_unless_the_old_price_is_already_old() {
        let service = RateService::seeded_for_tests(&[("USD", 50_000.0)]);
        let now = now_unix();
        let out = service.merge(samples(&[("a", 90_000.0), ("b", 91_000.0)]), now);
        assert_eq!(out.rejected, vec!["USD".to_string()]);
        assert_eq!(service.usd_per_btc(), Some(50_000.0));

        // a normal move is taken at once
        let out = service.merge(samples(&[("a", 52_000.0)]), now);
        assert_eq!(out.updated, vec!["USD".to_string()]);
        assert_eq!(service.usd_per_btc(), Some(52_000.0));

        // after an hour without a refresh, a big move is believed, but only
        // when two sources agree on it; one alone leaves the older price
        service.write().get_mut("USD").unwrap().at -= OLD_AFTER_SECS + 5;
        let out = service.merge(samples(&[("a", 90_000.0)]), now);
        assert_eq!(out.rejected, vec!["USD".to_string()]);
        assert_eq!(service.usd_per_btc(), Some(52_000.0));
        let out = service.merge(samples(&[("a", 90_000.0), ("b", 90_500.0)]), now);
        assert_eq!(out.updated, vec!["USD".to_string()]);
        assert_eq!(service.usd_per_btc(), Some(90_250.0));
    }

    #[test]
    fn a_lone_source_cannot_move_a_recent_price_far() {
        let service = RateService::seeded_for_tests(&[("USD", 50_000.0)]);
        let now = now_unix();
        // One source, 10% away: waits.
        let out = service.merge(samples(&[("a", 55_000.0)]), now);
        assert_eq!(out.rejected, vec!["USD".to_string()]);
        assert_eq!(service.usd_per_btc(), Some(50_000.0));
        // Two sources agreeing on the same move: taken.
        let out = service.merge(samples(&[("a", 55_000.0), ("b", 55_100.0)]), now);
        assert_eq!(out.updated, vec!["USD".to_string()]);
        assert_eq!(service.usd_per_btc(), Some(55_050.0));
    }

    #[test]
    fn the_saved_price_survives_a_restart_and_junk_is_ignored() {
        let service = RateService::seeded_for_tests(&[("USD", 61_000.0), ("EUR", 56_000.0)]);
        let saved = service.snapshot_json();

        let restarted = RateService::new();
        restarted.load_json(&saved);
        assert_eq!(restarted.usd_per_btc(), Some(61_000.0));

        let junk = RateService::new();
        junk.load_json("not json");
        junk.load_json(
            r#"{"USD":{"rate":-1.0,"at":1,"sources":[]},"XYZ":{"rate":5.0,"at":1,"sources":[]}}"#,
        );
        assert_eq!(junk.usd_per_btc(), None);
        assert_eq!(junk.newest_age_secs(), None);
    }

    /// A stand-in for Bull Bitcoin's `getRate`: USD, EUR, CAD and AUD answer,
    /// anything else is "pair not supported".
    async fn bull_rpc(Json(request): Json<Value>) -> Json<Value> {
        assert_eq!(request["method"], "getRate");
        assert_eq!(request["params"]["element"]["fromCurrency"], "BTC");
        let currency = request["params"]["element"]["toCurrency"]
            .as_str()
            .unwrap_or_default();
        Json(match currency {
            "USD" => bull_answer("USD", 9_900_000, 10_000_000),
            "EUR" => bull_answer("EUR", 8_900_000, 9_000_000),
            _ => json!({"jsonrpc": "2.0", "id": "x", "error": {"code": -32602}}),
        })
    }

    /// Only one currency answers; the others are server errors.
    async fn bull_rpc_one_currency(
        Json(request): Json<Value>,
    ) -> Result<Json<Value>, axum::http::StatusCode> {
        if request["params"]["element"]["toCurrency"] == "CAD" {
            Ok(Json(bull_answer("CAD", 13_000_000, 13_100_000)))
        } else {
            Err(axum::http::StatusCode::INTERNAL_SERVER_ERROR)
        }
    }

    async fn mock_server() -> String {
        let app = Router::new()
            .route(
                "/mempool",
                get(|| async { Json(json!({"USD": 100_000.0, "EUR": 90_000.0})) }),
            )
            .route(
                "/coinbase",
                get(|| async {
                    Json(json!({"data": {"rates": {"USD": "100200.0", "EUR": "90200.0"}}}))
                }),
            )
            .route(
                "/broken",
                get(|| async { (axum::http::StatusCode::INTERNAL_SERVER_ERROR, "oops") }),
            )
            .route(
                "/junk",
                get(|| async { "<html>not json</html>" })
                    .post(|| async { "<html>not json</html>" }),
            )
            .route("/bull", post(bull_rpc))
            .route("/bull-down", post(bull_rpc_one_currency));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        base
    }

    #[tokio::test]
    async fn a_refresh_uses_the_sources_that_answer_and_survives_the_rest() {
        let base = mock_server().await;
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        let sources = vec![
            Source {
                kind: SourceKind::MempoolSpace,
                url: format!("{base}/mempool"),
            },
            Source {
                kind: SourceKind::Coinbase,
                url: format!("{base}/coinbase"),
            },
            Source {
                kind: SourceKind::Kraken,
                url: format!("{base}/broken"),
            },
            Source {
                kind: SourceKind::BullBitcoin,
                url: format!("{base}/junk"),
            },
            Source {
                kind: SourceKind::BlockchainInfo,
                // nothing listens here: connection refused
                url: "http://127.0.0.1:1/ticker".to_string(),
            },
        ];

        let service = RateService::new();
        let report = service.refresh(&client, &sources).await;
        assert_eq!(report.answered, vec!["coinbase", "mempool.space"]);
        assert_eq!(report.failed.len(), 3, "{:?}", report.failed);
        assert_eq!(report.updated, vec!["EUR".to_string(), "USD".to_string()]);
        assert_eq!(service.usd_per_btc(), Some(100_100.0));
        assert_eq!(service.quote("EUR").unwrap().fiat_per_btc, 90_100.0);

        // everything down: the price stays, nothing is reported as updated
        let dead = vec![Source {
            kind: SourceKind::Kraken,
            url: format!("{base}/broken"),
        }];
        let report = service.refresh(&client, &dead).await;
        assert!(report.answered.is_empty());
        assert!(report.updated.is_empty());
        assert_eq!(service.usd_per_btc(), Some(100_100.0));
    }

    // Found by mutation testing (26 November 2026).
    #[test]
    fn fiat_to_sats_says_why_and_takes_its_exact_limits() {
        let e = fiat_to_sats(f64::NAN, 60_000.0).unwrap_err();
        assert!(
            matches!(&e, AppError::BadRequest(m) if m.contains("positive")),
            "{e:?}"
        );
        let e = fiat_to_sats(-3.0, 60_000.0).unwrap_err();
        assert!(
            matches!(&e, AppError::BadRequest(m) if m.contains("positive")),
            "{e:?}"
        );
        // A bad price is our fault, not the customer's.
        assert!(matches!(
            fiat_to_sats(10.0, -5.0),
            Err(AppError::Internal(_))
        ));
        assert!(matches!(
            fiat_to_sats(10.0, f64::NAN),
            Err(AppError::Internal(_))
        ));
        // Exactly 1 sat and exactly the whole money supply are allowed.
        assert_eq!(fiat_to_sats(1.0, 100_000_000.0).unwrap(), 1);
        assert_eq!(
            fiat_to_sats(21_000_000.0, 1.0).unwrap(),
            crate::invoice::MAX_INVOICE_SATS
        );
    }

    #[test]
    fn zero_sats_show_zero_dollars() {
        assert_eq!(sats_with_usd(0, Some(60_000.0)), "0 sats ($0.00)");
        assert_eq!(sats_with_usd(1, Some(60_000.0)), "1 sats (<$0.01)");
        // Home in the owner's own currency: the same wording, their symbol, yen without decimals.
        assert_eq!(
            sats_with_fiat(100_000, Some(("USD", 60_000.0))),
            "100,000 sats ($60.00)"
        );
        assert_eq!(
            sats_with_fiat(100_000, Some(("EUR", 55_000.0))),
            "100,000 sats (\u{20ac}55.00)"
        );
        assert_eq!(
            sats_with_fiat(250_000_000, Some(("GBP", 50_000.0))),
            "250,000,000 sats (\u{a3}125,000.00)"
        );
        assert_eq!(
            sats_with_fiat(100_000, Some(("JPY", 9_000_000.0))),
            "100,000 sats (\u{a5}9,000)"
        );
        assert_eq!(
            sats_with_fiat(1, Some(("JPY", 9_000_000.0))),
            "1 sats (<\u{a5}1)"
        );
        assert_eq!(
            sats_with_fiat(1, Some(("CHF", 60_000.0))),
            "1 sats (<CHF\u{a0}0.01)"
        );
        assert_eq!(
            sats_with_fiat(-100_000, Some(("CAD", 80_000.0))),
            "-100,000 sats (CA$80.00)"
        );
        assert_eq!(sats_with_fiat(100_000, Some(("XYZ", 1.0))), "100,000 sats");
    }

    #[test]
    fn every_source_has_a_web_address() {
        for s in default_sources() {
            assert!(s.url.starts_with("https://"), "{}", s.url);
        }
    }

    #[test]
    fn a_saved_price_from_the_future_or_older_than_the_one_held_is_ignored() {
        let now = now_unix();
        let future = RateService::new();
        future.load_json(&format!(
            r#"{{"USD":{{"rate":60000.0,"at":{},"sources":[]}}}}"#,
            now + 3_600
        ));
        assert_eq!(
            future.usd_per_btc(),
            None,
            "an hour in the future is ignored"
        );
        let near = RateService::new();
        near.load_json(&format!(
            r#"{{"USD":{{"rate":60000.0,"at":{},"sources":[]}}}}"#,
            now + 60
        ));
        assert_eq!(
            near.usd_per_btc(),
            Some(60_000.0),
            "a minute of clock skew is fine"
        );
        let zero = RateService::new();
        zero.load_json(&format!(
            r#"{{"USD":{{"rate":0.0,"at":{now},"sources":[]}}}}"#
        ));
        assert_eq!(zero.usd_per_btc(), None, "a price of zero is ignored");
        let held = RateService::seeded_for_tests(&[("USD", 61_000.0)]);
        held.load_json(&format!(
            r#"{{"USD":{{"rate":1.0,"at":{},"sources":[]}}}}"#,
            now - 600
        ));
        assert_eq!(
            held.usd_per_btc(),
            Some(61_000.0),
            "an older saved price never replaces a newer one"
        );
    }

    #[tokio::test]
    async fn the_saved_price_read_for_bookkeeping_is_checked() {
        let db = crate::db::Db::open(":memory:").unwrap();
        let now = now_unix();
        let at = |rate: f64, age: i64| {
            format!(
                r#"{{"USD":{{"rate":{rate},"at":{},"sources":[]}}}}"#,
                now - age
            )
        };
        for (json, want) in [
            (at(60_000.0, 0), Some(60_000.0)),
            (at(60_000.0, MAX_AGE_SECS), Some(60_000.0)),
            (at(60_000.0, MAX_AGE_SECS + 1), None),
            (at(-5.0, 0), None),
            (at(0.0, 0), None),
        ] {
            let got = db
                .call(move |c| {
                    crate::settings::set(c, SETTINGS_KEY, &json)?;
                    Ok(saved_quote(c, "usd", now).map(|q| q.fiat_per_btc))
                })
                .await
                .unwrap();
            assert_eq!(got, want);
        }
    }

    #[tokio::test]
    async fn a_refresh_round_saves_new_prices_and_only_new_prices() {
        let base = mock_server().await;
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        let db = crate::db::Db::open(":memory:").unwrap();
        let saved = || {
            let db = db.clone();
            async move {
                db.call(|c| crate::settings::get(c, SETTINGS_KEY))
                    .await
                    .unwrap()
            }
        };
        let service = RateService::new();
        let dead = vec![Source {
            kind: SourceKind::Kraken,
            url: format!("{base}/broken"),
        }];
        service.run_round(&client, &dead, &db).await;
        assert_eq!(saved().await, None, "nothing new, nothing saved");
        let good = vec![
            Source {
                kind: SourceKind::MempoolSpace,
                url: format!("{base}/mempool"),
            },
            Source {
                kind: SourceKind::Coinbase,
                url: format!("{base}/coinbase"),
            },
        ];
        service.run_round(&client, &good, &db).await;
        let json = saved()
            .await
            .expect("new prices are saved for the next start");
        let restarted = RateService::new();
        restarted.load_json(&json);
        assert_eq!(restarted.usd_per_btc(), Some(100_100.0));
    }

    #[test]
    fn a_bad_price_shows_sats_only() {
        // Second mutation run (26 November 2026).
        assert_eq!(sats_with_usd(1_000, Some(-5.0)), "1,000 sats");
        assert_eq!(sats_with_usd(1_000, Some(0.0)), "1,000 sats");
        assert_eq!(sats_with_usd(1_000, Some(f64::NAN)), "1,000 sats");
    }

    #[test]
    fn a_newer_saved_price_replaces_an_older_one() {
        let held = RateService::seeded_for_tests(&[("USD", 61_000.0)]);
        held.write().get_mut("USD").unwrap().at -= 600;
        held.load_json(&format!(
            r#"{{"USD":{{"rate":62000.0,"at":{},"sources":[]}}}}"#,
            now_unix()
        ));
        assert_eq!(held.usd_per_btc(), Some(62_000.0));
    }

    #[tokio::test]
    async fn bull_bitcoin_is_asked_one_currency_at_a_time() {
        let base = mock_server().await;
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        let bull = Source {
            kind: SourceKind::BullBitcoin,
            url: format!("{base}/bull"),
        };
        let rates = fetch_one(&client, &bull).await.unwrap();
        // Four are asked; two answered. The failed ones are just left out.
        assert_eq!(rates.len(), 2, "{rates:?}");
        assert_eq!(rates.get("USD"), Some(&100_000.0));
        assert_eq!(rates.get("EUR"), Some(&90_000.0));

        // Some currencies failing is fine; every one failing is an error.
        let partial = Source {
            kind: SourceKind::BullBitcoin,
            url: format!("{base}/bull-down"),
        };
        let rates = fetch_one(&client, &partial).await.unwrap();
        assert_eq!(rates.len(), 1);
        assert_eq!(rates.get("CAD"), Some(&131_000.0));
        let dead = Source {
            kind: SourceKind::BullBitcoin,
            url: "http://127.0.0.1:1/price".to_string(),
        };
        assert!(fetch_one(&client, &dead).await.is_err());

        // Together with mempool.space, the two agree and set the price.
        let sources = vec![
            Source {
                kind: SourceKind::MempoolSpace,
                url: format!("{base}/mempool"),
            },
            bull,
        ];
        let service = RateService::new();
        let report = service.refresh(&client, &sources).await;
        assert_eq!(report.answered, vec!["bullbitcoin", "mempool.space"]);
        assert_eq!(report.updated, vec!["EUR".to_string(), "USD".to_string()]);
        assert_eq!(service.usd_per_btc(), Some(100_000.0));
        assert_eq!(service.usd_sources(), vec!["bullbitcoin", "mempool.space"]);
    }

    #[test]
    fn the_default_sources_are_the_five_including_bull_bitcoin() {
        let names: Vec<_> = default_sources().iter().map(|s| s.kind.name()).collect();
        assert_eq!(
            names,
            vec![
                "mempool.space",
                "blockchain.info",
                "kraken",
                "coinbase",
                "bullbitcoin"
            ]
        );
        assert_eq!(DEFAULT_SOURCE_KINDS.len(), 5);
        assert!(DEFAULT_SOURCE_KINDS.contains(&SourceKind::BullBitcoin));
        // Nothing has been spawned: the admin status counts the default set;
        // once configured, it reports the configured count.
        let service = RateService::new();
        assert_eq!(service.sources_total(), 5);
        service.source_total.store(2, Ordering::Relaxed);
        assert_eq!(service.sources_total(), 2);
    }

    #[test]
    fn every_source_can_be_chosen_by_name_and_round_trips() {
        assert_eq!(SourceKind::ALL.len(), 5);
        for kind in SourceKind::ALL {
            assert_eq!(SourceKind::from_config_name(kind.config_name()), Some(kind));
            assert_eq!(SourceKind::from_config_name(kind.name()), Some(kind));
        }
        for kind in DEFAULT_SOURCE_KINDS {
            assert!(SourceKind::ALL.contains(&kind));
        }
        assert_eq!(
            SourceKind::choices(),
            "mempool, blockchain, kraken, coinbase, bullbitcoin"
        );
        assert_eq!(SourceKind::from_config_name("coingecko"), None);
        assert_eq!(SourceKind::from_config_name("nope"), None);
    }

    #[test]
    fn a_chosen_list_is_read_in_order_ignoring_case_and_spaces() {
        assert_eq!(
            parse_source_list("bullbitcoin,mempool").unwrap(),
            vec![SourceKind::BullBitcoin, SourceKind::MempoolSpace]
        );
        assert_eq!(
            parse_source_list(" Mempool.space , KRAKEN ,coinbase").unwrap(),
            vec![
                SourceKind::MempoolSpace,
                SourceKind::Kraken,
                SourceKind::Coinbase
            ]
        );
        assert_eq!(
            parse_source_names(["blockchain", "bullbitcoin"]).unwrap(),
            vec![SourceKind::BlockchainInfo, SourceKind::BullBitcoin]
        );
        let all = SourceKind::choices().replace(", ", ",");
        assert_eq!(parse_source_list(&all).unwrap(), SourceKind::ALL.to_vec());
    }

    #[test]
    fn an_empty_short_unknown_or_repeated_choice_is_refused_in_plain_words() {
        for empty in ["", "   ", ",", "mempool,", ",mempool", "mempool,,kraken"] {
            let why = parse_source_list(empty).unwrap_err();
            assert!(why.contains("empty"), "{empty:?}: {why}");
        }
        assert!(parse_source_names(Vec::<&str>::new())
            .unwrap_err()
            .contains("list is empty"));
        for one in ["mempool", "bullbitcoin"] {
            let why = parse_source_list(one).unwrap_err();
            assert!(why.contains("at least 2"), "{one:?}: {why}");
            assert!(why.contains("bullbitcoin"), "the choices are listed: {why}");
        }
        let why = parse_source_names(["kraken"]).unwrap_err();
        assert!(why.contains("at least 2"), "{why}");
        let why = parse_source_list("mempool,coingecko").unwrap_err();
        assert!(why.contains("\"coingecko\" is not a price source"), "{why}");
        let why = parse_source_list("mempool,binance").unwrap_err();
        assert!(why.contains("\"binance\" is not a price source"), "{why}");
        assert!(why.contains("bullbitcoin"), "the choices are listed: {why}");
        let why = parse_source_list("kraken,mempool,Kraken").unwrap_err();
        assert!(why.contains("listed twice"), "{why}");
        let why = parse_source_list("mempool,mempool.space").unwrap_err();
        assert!(why.contains("listed twice"), "{why}");
    }

    #[test]
    fn chosen_sources_get_their_usual_addresses() {
        let chosen = sources_for(&[SourceKind::BullBitcoin, SourceKind::MempoolSpace]);
        assert_eq!(chosen.len(), 2);
        assert_eq!(chosen[0].url, "https://www.bullbitcoin.com/api/price");
        assert_eq!(chosen[1].url, "https://mempool.space/api/v1/prices");
    }

    #[tokio::test]
    async fn a_single_chosen_source_cannot_set_a_price_from_nothing() {
        let base = mock_server().await;
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        let only_bull = vec![Source {
            kind: SourceKind::BullBitcoin,
            url: format!("{base}/bull"),
        }];
        let service = RateService::new();
        let report = service.refresh(&client, &only_bull).await;
        assert_eq!(report.answered, vec!["bullbitcoin"]);
        assert!(report.updated.is_empty());
        assert_eq!(service.usd_per_btc(), None);
    }

    // --- fuzz: broken external answers and config lists never crash ---

    fn random_bull_json(rng: &mut crate::fuzz::Rng, depth: u32) -> Value {
        const KEYS: [&str; 12] = [
            "jsonrpc",
            "id",
            "error",
            "result",
            "element",
            "fromCurrency",
            "toCurrency",
            "price",
            "indexPrice",
            "precision",
            "code",
            "message",
        ];
        let leaf = |rng: &mut crate::fuzz::Rng| -> Value {
            match rng.below(9) {
                0 => Value::Null,
                1 => Value::Bool(rng.below(2) == 0),
                2 => Value::from(rng.below(15)),
                3 => Value::from(-(rng.below(1_000_000) as i64)),
                4 => Value::from(rng.below(10_000_000_000) as i64),
                5 => Value::from(rng.next() as i64),
                6 => Value::from(
                    ["BTC", "USD", "EUR", "CAD", "AUD", "GBP", "CHF", "JPY", ""]
                        [rng.below(9) as usize],
                ),
                7 => Value::from("4497114"),
                _ => Value::from(String::from_utf8_lossy(&rng.bytes(12)).to_string()),
            }
        };
        if depth == 0 {
            return leaf(rng);
        }
        match rng.below(4) {
            0 => {
                let n = rng.below(4);
                Value::Array((0..n).map(|_| random_bull_json(rng, depth - 1)).collect())
            }
            1 | 2 => {
                let mut m = serde_json::Map::new();
                for _ in 0..rng.below(7) {
                    let k = KEYS[rng.below(KEYS.len() as u64) as usize];
                    m.insert(k.to_string(), random_bull_json(rng, depth - 1));
                }
                Value::Object(m)
            }
            _ => leaf(rng),
        }
    }

    #[test]
    fn fuzz_broken_bull_bitcoin_answers_never_crash_and_only_yield_positive_known_currencies() {
        let base = serde_json::to_vec(&bull_answer("USD", 4_380_587, 4_497_114)).unwrap();
        for case in 0..crate::fuzz::cases(5_000) {
            let mut rng = crate::fuzz::Rng::for_case(0xB011_0B7C, case);
            let value = if case % 4 == 0 {
                let mutated = rng.mutate(&base);
                serde_json::from_slice(&mutated).unwrap_or(Value::Null)
            } else {
                random_bull_json(&mut rng, 4)
            };
            let parsed = parse_bull_bitcoin(&value);
            assert!(
                parsed.len() <= 1,
                "case {case}: expected at most one quote from {value}"
            );
            for (currency, rate) in parsed {
                assert!(
                    BULL_CURRENCIES.contains(&currency.as_str()),
                    "case {case}: unexpected currency {currency:?} from {value}"
                );
                assert!(
                    rate.is_finite() && rate > 0.0,
                    "case {case}: non-positive or non-finite rate {rate} from {value}"
                );
            }
        }
    }

    #[test]
    fn fuzz_source_list_parsing_always_requires_at_least_two_unique_sources() {
        const TOKENS: [&str; 10] = [
            "mempool",
            "mempool.space",
            "blockchain",
            "blockchain.info",
            "kraken",
            "coinbase",
            "bullbitcoin",
            "coingecko",
            "",
            " ",
        ];
        for case in 0..crate::fuzz::cases(5_000) {
            let mut rng = crate::fuzz::Rng::for_case(0x50C5_1157, case);
            let raw = if case % 2 == 0 {
                let mutated = rng.mutate(b"mempool,bullbitcoin,kraken");
                String::from_utf8_lossy(&mutated).into_owned()
            } else {
                let n = rng.below(7) as usize;
                (0..n)
                    .map(|_| {
                        if rng.below(5) == 0 {
                            String::from_utf8_lossy(&rng.bytes(8)).into_owned()
                        } else {
                            TOKENS[rng.below(TOKENS.len() as u64) as usize].to_string()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(",")
            };
            if let Ok(kinds) = parse_source_list(&raw) {
                assert!(
                    kinds.len() >= MIN_SOURCES,
                    "case {case}: accepted fewer than {MIN_SOURCES} sources from {raw:?}: {kinds:?}"
                );
                for (i, kind) in kinds.iter().enumerate() {
                    assert!(
                        !kinds[i + 1..].contains(kind),
                        "case {case}: accepted duplicate {kind:?} from {raw:?}"
                    );
                }
            }
        }
    }
}
