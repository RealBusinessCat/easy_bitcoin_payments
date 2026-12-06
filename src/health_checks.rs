//! The merchant-facing "is everything OK?" checklist on the admin Home tab.
//!
//! Pure logic: [`build`] turns a few facts (collected by the status endpoint)
//! into plain-language lines with a level. No I/O here, so every rule is unit
//! tested. Wording is for a shop owner, not an operator: what is wrong, why
//! it matters, and the one thing to do. Never includes secrets.

use serde::Serialize;

/// Where the till empties to.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Payout {
    /// Could not find out (no check shown).
    #[default]
    Unknown,
    NotSet,
    Set,
    /// The saved address fails the address checks (typo, wrong network):
    /// sweeps are refused until it is fixed.
    Invalid,
    /// A change is waiting; takes effect at this unix time.
    ChangePending(i64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Ok,
    Warn,
    Bad,
}

#[derive(Debug, Clone, Serialize)]
pub struct Check {
    pub id: &'static str,
    pub level: Level,
    pub title: String,
    pub detail: String,
    /// Quick steps to follow, in order (empty for most lines).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<String>,
}

/// Facts the checklist is built from. `None` means "could not find out".
#[derive(Debug, Default, Clone)]
pub struct Facts {
    /// The owner's display currency and its price per bitcoin, to write
    /// "(€0.38)" next to sats; unknown or off = None.
    pub fiat: Option<(&'static str, f64)>,
    /// Seconds since the Bitcoin price was last refreshed; `None` = never yet.
    pub price_age_secs: Option<i64>,
    /// The public address starts with https://.
    pub https: bool,
    /// The public address is localhost (only reachable from this machine).
    pub local_only: bool,
    /// The wallet service answered at all.
    pub wallet_reachable: bool,
    /// The wallet is connected to its payment server (ASP).
    pub asp_connected: Option<bool>,
    /// Coins the wallet says need renewing (`needs_refresh_sat`).
    pub needs_refresh_sats: Option<i64>,
    /// Offline-spendable balance and the configured safety cap.
    pub offchain_sats: Option<i64>,
    /// Regular Bitcoin on the server: the money an emergency withdrawal
    /// pays its network fees from.
    pub onchain_sats: Option<i64>,
    /// An emergency withdrawal can be used on this server (not switched off).
    pub exit_available: bool,
    /// The owner turned the emergency withdrawal on (it is opt-in).
    pub exit_opted_in: bool,
    pub hot_wallet_cap_sats: i64,
    pub unmatched_open: i64,
    pub webhooks_failed: i64,
    pub webhook_configured: bool,
    pub last_settlement_failed: bool,
    /// How many of the most recent coin renewals in a row failed.
    pub renewals_failing: u32,
    pub payout: Payout,
    /// This server is in live (real money) mode.
    pub live: bool,
    /// The backup line is shown (the status endpoint looked up the last backup).
    pub backup_checked: bool,
    /// Seconds since a backup was last downloaded (Settings, Download a backup); `None` = never.
    pub backup_age_secs: Option<i64>,
    /// Sats on the server too small to renew (under the wallet's minimum),
    /// and how long until they lapse; `None` = nothing too small.
    pub too_small_to_renew_sats: Option<i64>,
    pub too_small_lapse_in_secs: Option<i64>,
    /// Seconds since the owner started an emergency withdrawal; `None` = none.
    pub exit_running_for_secs: Option<i64>,
    /// barkd reports emergency-withdrawal outputs ready to claim.
    pub exit_claimable: bool,
    /// The network the wallet's Ark server reports (`"bitcoin"` for
    /// mainnet); `None` = could not find out (no check shown).
    pub wallet_network: Option<String>,
    /// The Ark server recently refused a send because this wallet software
    /// is too old; transfers to the payout address are paused.
    pub wallet_update_needed: bool,
    /// The watcher has been unable to save a payment the wallet shows.
    pub payment_save_trouble: bool,
    /// A transfer to the payout address was interrupted and its outcome is unclear.
    pub transfer_unknown: bool,
    /// The server setting asks for a payout-address wait under 24 hours, and this real-money
    /// server ignores it (`Config::payout_delay_is_floored`).
    pub payout_delay_floored: bool,
    /// `EBP_WEBHOOK_ALLOW_PRIVATE` is on: shop and phone-alert addresses may point at this
    /// server's own network (for local testing only).
    pub private_targets_allowed: bool,
    /// The WooCommerce plugin version this server last saw (`crate::shop_plugin`): a version,
    /// `"unreported"` for an older plugin that names none, or `None` = never seen (no line shown).
    pub plugin_seen: Option<String>,
    /// This server's own version; empty = unknown (no plugin line shown).
    pub server_version: String,
    /// An automatic sweep is scheduled to send this balance out soon (for example,
    /// a payment just arrived within the sweep window, or coins are finishing a
    /// renewal round before sweeping).
    pub sweep_upcoming: bool,
}

/// The WooCommerce plugin against this server: a yellow line with the quick steps when the
/// plugin is older (or too old to say), a green line when it is not.
fn plugin_check(f: &Facts) -> Option<Check> {
    let seen = f.plugin_seen.as_deref()?;
    if f.server_version.is_empty() {
        return None;
    }
    let old_detail = if seen == crate::shop_plugin::UNREPORTED {
        format!(
            "Your shop is running a plugin from before the plugin started telling this server its version, so it is older than {}.",
            f.server_version
        )
    } else if crate::updates::is_newer(&f.server_version, seen) {
        format!(
            "Your shop has version {seen} of the plugin and this server is {}.",
            f.server_version
        )
    } else {
        return Some(Check {
            id: "plugin",
            level: Level::Ok,
            title: format!("Your WooCommerce plugin is up to date ({seen})"),
            detail: String::new(),
            steps: Vec::new(),
        });
    };
    Some(Check {
        id: "plugin",
        level: Level::Warn,
        title: "Your WooCommerce plugin is older than your payment server".to_string(),
        detail: format!(
            "{old_detail} Payments keep working, but this server's newer fixes and features need the matching plugin. Updating takes about two minutes and keeps your settings."
        ),
        steps: vec![
            format!(
                "On your payment server (this page): download ebp-bitcoin-woocommerce.zip from {}/releases and open the top release; the file is under Assets.",
                crate::updates::REPO_URL
            ),
            "On your WooCommerce site: Plugins, Add New Plugin, Upload Plugin, choose that file and press Install Now.".to_string(),
            "When WordPress says the plugin is already installed, choose Replace current with uploaded. Your settings are kept.".to_string(),
            "On your WooCommerce site: WooCommerce, Settings, Payments, Manage next to Bitcoin (Easy Bitcoin Payments), press Save changes and look for the green connected message.".to_string(),
            "This warning clears the next time your shop talks to this server (placing a small test order does it).".to_string(),
        ],
    })
}

/// The "large balance" warning fires above this many sats, whatever the
/// send minimum is set to.
const LARGE_BALANCE_FLOOR_SATS: i64 = 100_000;
pub fn build(f: &Facts) -> Vec<Check> {
    let mut out = Vec::new();
    let mut push = |id, level, title: &str, detail: &str| {
        out.push(Check {
            id,
            level,
            title: title.to_string(),
            detail: detail.to_string(),
            steps: Vec::new(),
        });
    };

    if !f.wallet_reachable {
        push(
            "wallet",
            Level::Bad,
            "Your wallet is not answering",
            "New payments cannot be received right now. Wait a minute and refresh. If it stays red, restart your server from your hosting dashboard, then check again.",
        );
    } else {
        match f.asp_connected {
            Some(true) => push(
                "wallet",
                Level::Ok,
                "Wallet is connected",
                "Your wallet is online and can receive payments.",
            ),
            Some(false) => push(
                "wallet",
                Level::Bad,
                "Wallet cannot reach the payment network",
                "Payments will not be seen until it reconnects. This is usually temporary; check again in a few minutes.",
            ),
            None => push(
                "wallet",
                Level::Warn,
                "Wallet connection is unclear",
                "The wallet answered but did not say whether it is connected. Check again shortly.",
            ),
        }
    }

    // A wallet belongs to one network for good. A server switched to the
    // other mode after setup (EBP_MODE changed in .env) would show prices
    // and addresses for one network while the wallet is on the other.
    if let Some(net) = f.wallet_network.as_deref() {
        let wallet_is_real = crate::wallet::barkd::is_mainnet_network(net);
        if f.live && !wallet_is_real {
            push(
                "network",
                Level::Bad,
                "This server is set to real money, but its wallet is play money",
                "The wallet was made for a test network, so real payments cannot work here. A wallet cannot be moved to real Bitcoin. Set EBP_MODE back to test in the .env file and restart, or make a new server for real money.",
            );
        } else if !f.live && wallet_is_real {
            push(
                "network",
                Level::Bad,
                "This server is set to play money, but its wallet holds REAL bitcoin",
                "The wallet was made for real Bitcoin (mainnet). Set EBP_MODE back to live in the .env file and restart. Do not take payments until this line is gone.",
            );
        }
    }

    if f.exit_claimable {
        push(
            "exit",
            Level::Bad,
            "Your emergency withdrawal is ready to claim",
            "Open Settings, Emergency, and press Send to my address. Nothing moves until you do.",
        );
    } else if let Some(secs) = f.exit_running_for_secs {
        let ago = if secs < 3600 {
            "less than an hour ago".to_string()
        } else if secs < 2 * 86_400 {
            format!("{} hours ago", secs / 3600)
        } else {
            format!("{} days ago", secs / 86_400)
        };
        push(
            "exit",
            Level::Bad,
            "Emergency withdrawal in progress",
            &format!("Started {ago}. Normal transfers and coin renewals are paused until it finishes. Leave the server on, and follow it in Settings, Emergency."),
        );
    }

    if f.private_targets_allowed {
        push(
            "private_hooks",
            Level::Warn,
            "Local-testing switch is on",
            "EBP_WEBHOOK_ALLOW_PRIVATE is set, so shop and phone-alert addresses may point at your own network. That is for testing on your own computer only. On a real shop, remove it from your server settings and restart, so nothing can ever aim this server at its own network.",
        );
    }

    if f.local_only {
        push(
            "https",
            Level::Warn,
            "Your address only works on this computer",
            "Customers cannot reach it. Before taking real payments, use a public https:// address.",
        );
    } else if f.https {
        push(
            "https",
            Level::Ok,
            "Your address is secure (HTTPS)",
            "Customers and you reach the shop over an encrypted connection.",
        );
    } else {
        push(
            "https",
            Level::Bad,
            "Your address is not secure (no HTTPS)",
            "Passwords and payment details could be read by others on the network. Put the shop behind an https:// address before real use.",
        );
    }

    match f.payout {
        Payout::Unknown => {}
        Payout::NotSet => push(
            "payout",
            Level::Warn,
            "No payout address yet",
            "Payments stay in the small till wallet and are not moved to your own wallet. Add your wallet's address in Settings.",
        ),
        Payout::Set => push(
            "payout",
            Level::Ok,
            "Payout address is set",
            "Money above the safety cap is sent to your own wallet.",
        ),
        Payout::Invalid => push(
            "payout",
            Level::Bad,
            "Your payout address is not valid",
            "Transfers to your own wallet are stopped until this is fixed (it may have a typo or belong to the wrong network). Open Settings and enter a valid address for this server.",
        ),
        Payout::ChangePending(_) => push(
            "payout",
            Level::Warn,
            "A payout address change is waiting",
            "Your payout address was changed in Settings and takes effect after a safety delay. If you did not do this, open Settings and cancel it, then change your admin password.",
        ),
    }

    if f.payout_delay_floored {
        push(
            "payout_delay",
            Level::Warn,
            "Payout address changes always wait 24 hours here",
            "This server's own settings ask for a shorter wait before a changed payout address takes effect. On a real-money server the wait is never shorter than 24 hours, so that setting is ignored and nothing is at risk. To clear this line, remove the setting (EBP_PAYOUT_CHANGE_DELAY_SECS) from your server's configuration.",
        );
    }

    match f.price_age_secs {
        None => push(
            "price",
            Level::Warn,
            "Bitcoin price not available yet",
            "The server looks up the Bitcoin price every few minutes. Until it has one, dollar amounts are hidden and payment requests priced in a currency (instead of sats) cannot be created. If this stays here for more than a few minutes, check that the server can reach the internet.",
        ),
        Some(age) if age > crate::rates::MAX_AGE_SECS => push(
            "price",
            Level::Bad,
            "Bitcoin price is more than a day old",
            "The server could not refresh the price for over a day, so it stopped using it: dollar amounts are hidden and payment requests priced in a currency (instead of sats) are refused. Check that the server can reach the internet.",
        ),
        Some(age) if age > crate::rates::OLD_AFTER_SECS => push(
            "price",
            Level::Warn,
            "Bitcoin price is out of date",
            "The server could not refresh the price for over an hour. It keeps using the last price it had and tries again every ten minutes. If this stays for a day, dollar amounts disappear and payment requests priced in a currency are refused.",
        ),
        Some(_) => {}
    }

    // Fee money for an emergency withdrawal. The withdrawal is opt-in, so this
    // is only said once the owner turned it on: the server then keeps at least
    // the floor of regular Bitcoin for the fees and never sends it out.
    // The balance being unknown (not readable just now) is not "too low".
    if let (true, true, Some(onchain)) = (f.exit_available, f.exit_opted_in, f.onchain_sats) {
        let floor = crate::emergency_exit::RESERVE_FLOOR_SATS;
        if onchain >= floor {
            push(
                "reserve",
                Level::Ok,
                "Emergency fee money is set aside",
                "Regular Bitcoin is on the server to pay the network fees of an emergency withdrawal, and the server keeps it there while the emergency withdrawal is turned on. Automatic withdrawals never touch it. If fees rise, 5,000 to 10,000 sats is the safer amount.",
            );
        } else {
            push(
                "reserve",
                Level::Warn,
                "Emergency fee money is below what this server keeps for it",
                &format!(
                    "You turned the emergency withdrawal on. It pays its network fees from regular Bitcoin held on the server, and the server wants at least {} sats there (5,000 to 10,000 is recommended, in case fees rise). Open Settings, Emergency to get the address, or turn the emergency withdrawal off there.",
                    crate::payout::commas(floor)
                ),
            );
        }
    }

    if f.unmatched_open > 0 {
        push(
            "late",
            Level::Warn,
            &format!("{} payment(s) need your attention", f.unmatched_open),
            "Money arrived that did not match an open order (for example it came after the order expired). Open Alerts to see and resolve each one.",
        );
    }

    match f.needs_refresh_sats {
        Some(n) if n > 0 => push(
            "expiry",
            Level::Warn,
            "Some coins are due for renewal",
            &format!(
                "{} are close to expiring. The server renews them automatically; if this stays here for more than an hour, check that the wallet is connected.",
                crate::rates::sats_with_fiat(n, f.fiat)
            ),
        ),
        Some(_) => push(
            "expiry",
            Level::Ok,
            "No coins are close to expiring",
            "Renewals are up to date.",
        ),
        None => {}
    }

    if f.renewals_failing >= 3 {
        // Coins due for renewal AND renewals failing is the dangerous
        // combination: coins that expire can only be recovered the slow way.
        let due = f.needs_refresh_sats.unwrap_or(0) > 0;
        push(
            "renewals",
            if due { Level::Bad } else { Level::Warn },
            "Renewing your coins is not working",
            &format!(
                "The last {} attempts failed. Your money is safe for now, but coins that are never renewed eventually expire. Check that the wallet is connected (see the top of this page); if this stays here, see the guide \"If something looks wrong\".",
                f.renewals_failing
            ),
        );
    }

    if let Some(sats) = f.too_small_to_renew_sats.filter(|s| *s > 0) {
        let when = match f.too_small_lapse_in_secs {
            Some(s) if s <= 0 => "now".to_string(),
            Some(s) if s < 2 * 3600 => "within the next couple of hours".to_string(),
            Some(s) if s < 2 * 86_400 => format!("in about {} hours", s / 3600),
            Some(s) => format!("in about {} days", s / 86_400),
            None => "when they expire".to_string(),
        };
        push(
            "renewal_small",
            Level::Warn,
            &format!("{sats} sats on the server are too small to renew"),
            &format!(
                "The Ark server cannot renew less than {} sats, so they will lapse {when} unless more payments arrive. Nothing to do: the amount is tiny, and new payments are not affected.",
                crate::wallet::settlement::MIN_RENEW_SATS
            ),
        );
    }

    if f.webhooks_failed > 0 {
        push(
            "webhooks",
            Level::Warn,
            &format!("{} shop notification(s) failed", f.webhooks_failed),
            "Your shop was not told about some payments. Check the shop address on the Connect tab and send a test.",
        );
    } else if !f.webhook_configured {
        push(
            "webhooks",
            Level::Warn,
            "Your shop is not connected yet",
            "Orders will not be marked paid automatically. Open the Connect tab to finish.",
        );
    } else {
        push(
            "webhooks",
            Level::Ok,
            "Your shop is receiving payment notices",
            "No failed notifications.",
        );
    }

    if f.transfer_unknown {
        push(
            "transfer_unknown",
            Level::Bad,
            "A transfer may or may not have gone out",
            crate::wallet::settlement::TRANSFER_UNKNOWN_NOTE,
        );
    }

    if f.payment_save_trouble {
        push(
            "payment_not_saved",
            Level::Bad,
            "A payment could not be saved yet",
            "The wallet shows a payment that your payment server has not been able to write down. The money is safe in your wallet and the server tries again every few seconds, so this usually clears by itself. The order is not marked paid until it is saved. If this stays for more than a few minutes, restart the server; if it still stays, ask for help.",
        );
    }

    if f.wallet_update_needed {
        push(
            "wallet_update",
            Level::Warn,
            "Your wallet software needs an update",
            "The Ark server will not take sends from this old wallet software, so automatic transfers to your payout address are paused. Your money is safe and you can still receive payments. Install the update from the Home tab (Update now). If none is offered yet, it is on its way: nothing needs doing and transfers resume by themselves after the update.",
        );
    }

    if f.last_settlement_failed {
        push(
            "withdrawals",
            Level::Warn,
            "The last automatic withdrawal did not complete",
            "Your funds are still in the wallet. It will try again; if it keeps failing, check your withdrawal address.",
        );
    }

    if let Some(offchain) = f.offchain_sats {
        // Any balance above the floor is worth a line: a big pile of coins is
        // costly to get out if the Ark server ever stops working (an emergency
        // withdrawal pays network fees per coin). The wording differs when the
        // balance is more than twice the send minimum (money is not moving on
        // as it should) and when the owner set a very large minimum.
        // Do not flash a scary warning when automatic sweep is set up, healthy,
        // and about to move this balance out soon (for example right after a
        // large payment lands or while coins finish an Ark renewal round).
        if f.hot_wallet_cap_sats > 0 && offchain > LARGE_BALANCE_FLOOR_SATS {
            let unusual = offchain > f.hot_wallet_cap_sats.saturating_mul(2);
            let waiting_for_sweep = unusual
                && f.sweep_upcoming
                && f.payout == Payout::Set
                && !f.last_settlement_failed
                && !f.transfer_unknown
                && !f.wallet_update_needed
                && f.wallet_reachable
                && f.asp_connected == Some(true);
            if !waiting_for_sweep {
                let first = if !unusual {
                    "You have set this server to keep a lot of money."
                } else if f.payout == Payout::Set {
                    "More is held here than usual. Money is normally sent on to your own wallet by itself; look under Recent transfers on Home, or press Move my money now."
                } else {
                    "Set a withdrawal address in Settings so money is sent on to your own wallet by itself."
                };
                push(
                    "balance",
                    Level::Warn,
                    "A large balance is sitting in the shop wallet",
                    &format!(
                        "{first} If the Ark server ever stopped working, getting a large balance out costs real network fees, and more coins cost more. We recommend sending money on to an Ark mobile wallet such as Noah or Arké (use its Ark address as your withdrawal address) and, if you turned on the emergency withdrawal, keeping less money here (Settings, Emergency) or sending money on at a lower amount (Settings, Where your money goes), so money moves on more often."
                    ),
                );
            }
        }
    }

    out.extend(plugin_check(f));
    out.extend(backup_check(f));

    // Worst problems first; stable within a level.
    out.sort_by_key(|c| match c.level {
        Level::Bad => 0,
        Level::Warn => 1,
        Level::Ok => 2,
    });
    out
}

/// After this long without a fresh backup, Home asks for one.
pub const BACKUP_STALE_DAYS: i64 = 14;

/// How old the last backup is, on a real-money server. A backup lets the owner move to a new server
/// if this one is lost (the copies the server keeps before updates sit on the same disk). Test servers
/// get no line: there is no real money to lose.
fn backup_check(f: &Facts) -> Option<Check> {
    if !f.backup_checked || !f.live {
        return None;
    }
    let steps = vec![
        "Tap this line, or open Settings, Download a backup.".to_string(),
        "Type your admin password and tap Download encrypted backup.".to_string(),
        "Keep the file somewhere that is not this server: your phone's files, your computer or cloud storage."
            .to_string(),
    ];
    let line = |level, title: String, detail: &str, steps: Vec<String>| Check {
        id: "backup",
        level,
        title,
        detail: detail.to_string(),
        steps,
    };
    Some(match f.backup_age_secs {
        None => line(
            Level::Warn,
            "You have not downloaded a backup yet".to_string(),
            "A backup lets you carry on with a new server if this one is ever lost. It takes a minute.",
            steps,
        ),
        Some(age) => {
            let days = age.max(0) / 86_400;
            let when = match days {
                0 => "today".to_string(),
                1 => "yesterday".to_string(),
                d => format!("{d} days ago"),
            };
            if days > BACKUP_STALE_DAYS {
                line(
                    Level::Warn,
                    format!("Your last backup is {days} days old"),
                    "Payments, invoices and settings since then are not in it. Download a fresh one.",
                    steps,
                )
            } else {
                line(
                    Level::Ok,
                    format!("Backup downloaded {when}"),
                    "Keep it somewhere that is not this server.",
                    Vec::new(),
                )
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn healthy() -> Facts {
        Facts {
            https: true,
            wallet_reachable: true,
            asp_connected: Some(true),
            needs_refresh_sats: Some(0),
            offchain_sats: Some(1_000),
            hot_wallet_cap_sats: 500_000,
            webhook_configured: true,
            price_age_secs: Some(60),
            ..Facts::default()
        }
    }

    #[test]
    fn a_real_money_server_asks_for_a_backup_when_there_is_none_or_it_is_old() {
        let mut f = healthy();
        f.backup_checked = true;
        assert!(
            build(&f).iter().all(|c| c.id != "backup"),
            "test servers: no line"
        );
        f.live = true;
        let never = build(&f);
        let line = find(&never, "backup");
        assert_eq!(line.level, Level::Warn);
        assert_eq!(line.title, "You have not downloaded a backup yet");
        assert_eq!(line.steps.len(), 3);
        f.backup_age_secs = Some(3_600);
        let c = build(&f);
        assert_eq!(find(&c, "backup").level, Level::Ok);
        assert_eq!(find(&c, "backup").title, "Backup downloaded today");
        f.backup_age_secs = Some(86_400 + 60);
        assert_eq!(
            find(&build(&f), "backup").title,
            "Backup downloaded yesterday"
        );
        f.backup_age_secs = Some(BACKUP_STALE_DAYS * 86_400 + 3_600);
        let c = build(&f);
        assert_eq!(find(&c, "backup").level, Level::Ok, "14 days is still fine");
        assert_eq!(find(&c, "backup").title, "Backup downloaded 14 days ago");
        f.backup_age_secs = Some(23 * 86_400);
        let c = build(&f);
        assert_eq!(find(&c, "backup").level, Level::Warn);
        assert_eq!(find(&c, "backup").title, "Your last backup is 23 days old");
        f.backup_checked = false;
        assert!(
            build(&f).iter().all(|c| c.id != "backup"),
            "not looked up: no line"
        );
    }

    #[test]
    fn a_shortened_payout_wait_is_said_plainly_and_only_when_it_applies() {
        let mut f = healthy();
        assert!(build(&f).iter().all(|c| c.id != "payout_delay"));
        f.payout_delay_floored = true;
        let c = build(&f);
        let line = find(&c, "payout_delay");
        assert_eq!(line.level, Level::Warn);
        assert!(line.title.contains("always wait 24 hours"));
        assert!(line.detail.contains("nothing is at risk"));
        assert!(line.detail.contains("EBP_PAYOUT_CHANGE_DELAY_SECS"));
    }

    #[test]
    fn an_older_woocommerce_plugin_gets_a_yellow_line_with_the_steps() {
        let mut f = healthy();
        f.server_version = "0.3.4".into();
        // Never seen, or the server does not know its own version: nothing to say.
        assert!(build(&f).iter().all(|c| c.id != "plugin"));
        f.plugin_seen = Some("0.3.3-rc6".into());
        f.server_version = String::new();
        assert!(build(&f).iter().all(|c| c.id != "plugin"));
        f.server_version = "0.3.4".into();
        let c = build(&f);
        let line = find(&c, "plugin");
        assert_eq!(line.level, Level::Warn);
        assert!(line.title.contains("older than your payment server"));
        assert!(line.detail.contains("0.3.3-rc6") && line.detail.contains("0.3.4"));
        assert_eq!(line.steps.len(), 5);
        assert!(line.steps[0].contains("ebp-bitcoin-woocommerce.zip"));
        assert!(line.steps[0].starts_with("On your payment server"));
        assert!(line.steps[1].starts_with("On your WooCommerce site"));
        assert!(line.steps[2].contains("Replace current with uploaded"));
        assert!(line.steps[3].contains("Save changes"));
    }

    #[test]
    fn a_release_candidate_plugin_is_older_than_the_final_release_but_not_than_itself() {
        let mut f = healthy();
        f.server_version = "0.3.4".into();
        f.plugin_seen = Some("0.3.4-rc1".into());
        assert_eq!(find(&build(&f), "plugin").level, Level::Warn);
        f.plugin_seen = Some("0.3.4".into());
        let c = build(&f);
        assert_eq!(find(&c, "plugin").level, Level::Ok);
        assert!(find(&c, "plugin").title.contains("up to date (0.3.4)"));
        assert!(find(&c, "plugin").steps.is_empty());
        f.plugin_seen = Some("0.3.5".into());
        assert_eq!(
            find(&build(&f), "plugin").level,
            Level::Ok,
            "a newer plugin is not a problem"
        );
    }

    #[test]
    fn a_plugin_that_names_no_version_is_treated_as_older() {
        let mut f = healthy();
        f.server_version = "0.3.4-rc1".into();
        f.plugin_seen = Some(crate::shop_plugin::UNREPORTED.into());
        let c = build(&f);
        assert_eq!(find(&c, "plugin").level, Level::Warn);
        assert!(find(&c, "plugin").detail.contains("older than 0.3.4-rc1"));
        assert_eq!(find(&c, "plugin").steps.len(), 5);
    }

    #[test]
    fn lines_without_steps_leave_the_steps_out_of_the_json() {
        let mut f = healthy();
        f.server_version = "0.3.4".into();
        f.plugin_seen = Some("0.3.3".into());
        let json = serde_json::to_value(build(&f)).unwrap();
        let lines = json.as_array().unwrap();
        assert!(lines.len() > 1);
        for l in lines {
            let has_steps = l.get("steps").is_some();
            assert_eq!(has_steps, l["id"] == "plugin", "{l}");
        }
    }

    #[test]
    fn an_emergency_withdrawal_is_a_red_line_until_it_is_claimed() {
        let mut f = healthy();
        assert!(build(&f).iter().all(|c| c.id != "exit"));
        f.exit_running_for_secs = Some(5 * 3600);
        let c = build(&f);
        assert_eq!(find(&c, "exit").level, Level::Bad);
        assert!(find(&c, "exit").detail.contains("5 hours ago"));
        f.exit_claimable = true;
        assert!(find(&build(&f), "exit").title.contains("ready to claim"));
    }

    #[test]
    fn coins_too_small_to_renew_get_one_plain_yellow_line() {
        let mut f = healthy();
        assert!(build(&f).iter().all(|c| c.id != "renewal_small"));
        f.too_small_to_renew_sats = Some(136);
        f.too_small_lapse_in_secs = Some(30 * 3600);
        let c = build(&f);
        let line = find(&c, "renewal_small");
        assert_eq!(line.level, Level::Warn);
        assert!(line.title.contains("136 sats"), "{}", line.title);
        assert!(line.detail.contains("in about 30 hours"), "{}", line.detail);
        f.too_small_lapse_in_secs = Some(3 * 86_400);
        assert!(find(&build(&f), "renewal_small")
            .detail
            .contains("about 3 days"));
    }

    #[test]
    fn a_wallet_on_the_other_network_from_the_mode_is_a_red_line() {
        let mut f = healthy();
        // Matching: nothing to say.
        for (live, net) in [(false, "signet"), (false, "regtest"), (true, "bitcoin")] {
            f.live = live;
            f.wallet_network = Some(net.into());
            assert!(build(&f).iter().all(|c| c.id != "network"), "{live} {net}");
        }
        // Unknown: nothing to say.
        f.wallet_network = None;
        assert!(build(&f).iter().all(|c| c.id != "network"));
        // Live server, play-money wallet.
        f.live = true;
        f.wallet_network = Some("signet".into());
        let c = build(&f);
        assert_eq!(find(&c, "network").level, Level::Bad);
        assert!(find(&c, "network").title.contains("real money"));
        // Test server, real-money wallet (either spelling).
        f.live = false;
        for net in ["bitcoin", "Mainnet"] {
            f.wallet_network = Some(net.into());
            let c = build(&f);
            assert_eq!(find(&c, "network").level, Level::Bad, "{net}");
            assert!(find(&c, "network").title.contains("REAL"));
        }
    }

    fn find<'a>(c: &'a [Check], id: &str) -> &'a Check {
        c.iter()
            .find(|x| x.id == id)
            .unwrap_or_else(|| panic!("no {id}"))
    }

    #[test]
    fn emergency_fee_money_is_mentioned_only_when_it_matters() {
        let mut f = healthy();
        f.offchain_sats = Some(500_000);
        // Not turned on (it is opt-in): nothing to say, whatever is held.
        f.exit_available = true;
        assert!(build(&f).iter().all(|c| c.id != "reserve"));
        // Turned on, but switched off on this server: nothing to say.
        f.exit_opted_in = true;
        f.exit_available = false;
        assert!(build(&f).iter().all(|c| c.id != "reserve"));
        f.exit_available = true;
        // Not known (the balance could not be read): no false warning.
        assert!(build(&f).iter().all(|c| c.id != "reserve"));
        f.onchain_sats = Some(0);
        let c = build(&f);
        assert_eq!(find(&c, "reserve").level, Level::Warn);
        assert!(find(&c, "reserve").detail.contains("Settings, Emergency"));
        // The floor is 5,000: 4,999 warns, 5,000 is fine.
        f.onchain_sats = Some(4_999);
        assert_eq!(find(&build(&f), "reserve").level, Level::Warn);
        assert!(find(&build(&f), "reserve")
            .detail
            .contains("5,000 to 10,000"));
        f.onchain_sats = Some(1_500);
        assert_eq!(find(&build(&f), "reserve").level, Level::Warn);
        f.onchain_sats = Some(5_000);
        assert_eq!(find(&build(&f), "reserve").level, Level::Ok);
        // Opted in, the reserve matters even before much money is held.
        f.offchain_sats = Some(1_000);
        f.onchain_sats = Some(0);
        assert_eq!(find(&build(&f), "reserve").level, Level::Warn);
        // 10,000 sent in is plenty.
        f.onchain_sats = Some(10_000);
        assert_eq!(find(&build(&f), "reserve").level, Level::Ok);
    }

    #[test]
    fn an_old_or_missing_bitcoin_price_is_flagged_in_plain_words() {
        let mut f = healthy();
        assert!(
            build(&f).iter().all(|c| c.id != "price"),
            "fresh: nothing to say"
        );

        f.price_age_secs = None;
        assert_eq!(find(&build(&f), "price").level, Level::Warn);

        f.price_age_secs = Some(crate::rates::OLD_AFTER_SECS + 1);
        let c = build(&f);
        assert_eq!(find(&c, "price").level, Level::Warn);
        assert!(find(&c, "price")
            .detail
            .contains("keeps using the last price"));

        f.price_age_secs = Some(crate::rates::MAX_AGE_SECS + 1);
        assert_eq!(find(&build(&f), "price").level, Level::Bad);
    }

    #[test]
    fn repeated_renewal_failures_warn_and_become_an_alarm_when_coins_are_due() {
        let mut f = healthy();
        f.renewals_failing = 2;
        assert!(
            build(&f).iter().all(|c| c.id != "renewals"),
            "two is a blip"
        );
        f.renewals_failing = 3;
        assert_eq!(find(&build(&f), "renewals").level, Level::Warn);
        f.needs_refresh_sats = Some(500);
        let c = build(&f);
        assert_eq!(find(&c, "renewals").level, Level::Bad);
        assert!(find(&c, "renewals").detail.contains("last 3"));
    }

    #[test]
    fn an_invalid_payout_address_is_an_alarm() {
        let mut f = healthy();
        f.payout = Payout::Invalid;
        let c = build(&f);
        assert_eq!(find(&c, "payout").level, Level::Bad);
        assert!(find(&c, "payout").title.contains("not valid"));
    }

    #[test]
    fn the_local_testing_switch_shows_a_yellow_line_only_while_on() {
        let mut f = healthy();
        assert!(build(&f).iter().all(|c| c.id != "private_hooks"));
        f.private_targets_allowed = true;
        let c = build(&f);
        assert_eq!(find(&c, "private_hooks").level, Level::Warn);
        assert!(find(&c, "private_hooks")
            .detail
            .contains("EBP_WEBHOOK_ALLOW_PRIVATE"));
    }

    #[test]
    fn a_localhost_address_is_a_warning_not_an_alarm() {
        let mut f = healthy();
        f.https = false;
        f.local_only = true;
        let c = build(&f);
        assert_eq!(find(&c, "https").level, Level::Warn);
        assert!(find(&c, "https")
            .title
            .contains("only works on this computer"));
    }

    #[test]
    fn a_healthy_shop_is_all_green() {
        let c = build(&healthy());
        assert!(c.iter().all(|x| x.level == Level::Ok), "{c:?}");
    }

    #[test]
    fn unreachable_wallet_is_bad_and_listed_first() {
        let mut f = healthy();
        f.wallet_reachable = false;
        f.https = false;
        let c = build(&f);
        assert_eq!(c[0].level, Level::Bad);
        assert_eq!(find(&c, "wallet").level, Level::Bad);
        assert_eq!(find(&c, "https").level, Level::Bad);
    }

    #[test]
    fn disconnected_from_the_payment_network_is_bad() {
        let mut f = healthy();
        f.asp_connected = Some(false);
        assert_eq!(find(&build(&f), "wallet").level, Level::Bad);
        f.asp_connected = None;
        assert_eq!(find(&build(&f), "wallet").level, Level::Warn);
    }

    #[test]
    fn expiry_and_late_payments_warn_with_numbers() {
        let mut f = healthy();
        f.needs_refresh_sats = Some(777);
        f.unmatched_open = 2;
        let c = build(&f);
        assert!(find(&c, "expiry").detail.contains("777 sats"));
        assert!(
            !find(&c, "expiry").detail.contains('$'),
            "no price known, no dollars"
        );
        f.fiat = Some(("USD", 40_000.0));
        let c = build(&f);
        assert!(find(&c, "expiry").detail.contains("777 sats ($0.31)"));
        f.fiat = Some(("EUR", 40_000.0));
        assert!(find(&build(&f), "expiry")
            .detail
            .contains("777 sats (\u{20ac}0.31)"));
        f.fiat = Some(("USD", 40_000.0));
        let c = build(&f);
        assert!(find(&c, "late").title.starts_with('2'));
        assert!(["expiry", "late"]
            .iter()
            .all(|id| find(&c, id).level == Level::Warn));
    }

    #[test]
    fn shop_connection_states() {
        let mut f = healthy();
        f.webhook_configured = false;
        assert_eq!(find(&build(&f), "webhooks").level, Level::Warn);
        f.webhook_configured = true;
        f.webhooks_failed = 3;
        let c = build(&f);
        assert_eq!(find(&c, "webhooks").level, Level::Warn);
        assert!(find(&c, "webhooks").title.starts_with('3'));
    }

    #[test]
    fn unknown_facts_do_not_invent_problems() {
        let mut f = healthy();
        f.needs_refresh_sats = None;
        f.offchain_sats = None;
        let c = build(&f);
        assert!(c.iter().all(|x| x.id != "expiry"));
        assert!(c.iter().all(|x| x.level == Level::Ok));
    }

    #[test]
    fn an_unclear_transfer_gets_one_plain_red_line() {
        let mut f = healthy();
        assert!(build(&f).iter().all(|x| x.id != "transfer_unknown"));
        f.transfer_unknown = true;
        let c = build(&f);
        assert_eq!(find(&c, "transfer_unknown").level, Level::Bad);
        assert!(find(&c, "transfer_unknown").detail.contains("safe"));
    }

    #[test]
    fn an_unsaved_payment_gets_one_plain_red_line() {
        let mut f = healthy();
        assert!(build(&f).iter().all(|x| x.id != "payment_not_saved"));
        f.payment_save_trouble = true;
        let c = build(&f);
        assert_eq!(find(&c, "payment_not_saved").level, Level::Bad);
        assert!(find(&c, "payment_not_saved")
            .detail
            .contains("money is safe"));
    }

    #[test]
    fn old_wallet_software_gets_one_plain_yellow_line() {
        let mut f = healthy();
        assert!(build(&f).iter().all(|x| x.id != "wallet_update"));
        f.wallet_update_needed = true;
        let c = build(&f);
        assert_eq!(find(&c, "wallet_update").level, Level::Warn);
        assert!(find(&c, "wallet_update").detail.contains("money is safe"));
    }

    #[test]
    fn a_big_balance_and_a_failed_withdrawal_warn() {
        let mut f = healthy();
        f.offchain_sats = Some(1_200_000);
        f.last_settlement_failed = true;
        let c = build(&f);
        assert_eq!(find(&c, "balance").level, Level::Warn);
        assert_eq!(find(&c, "withdrawals").level, Level::Warn);
    }

    #[test]
    fn a_small_kept_amount_does_not_make_a_small_balance_a_large_one() {
        let mut f = healthy();
        f.hot_wallet_cap_sats = 1_000;
        // Above twice the kept amount, but only a couple of thousand sats.
        f.offchain_sats = Some(2_195);
        assert!(build(&f).iter().all(|x| x.id != "balance"));
        f.offchain_sats = Some(100_000);
        assert!(build(&f).iter().all(|x| x.id != "balance"));
        f.offchain_sats = Some(100_001);
        assert_eq!(find(&build(&f), "balance").level, Level::Warn);
        // A large kept amount used to silence the warning; it is exactly the
        // case that should now say "keep less here".
        f.hot_wallet_cap_sats = 500_000;
        f.offchain_sats = Some(900_000);
        let c = build(&f);
        let line = find(&c, "balance");
        assert_eq!(line.level, Level::Warn);
        assert!(line.detail.contains("keep a lot"));
        assert!(line.detail.contains("Noah"));
        assert!(line.detail.contains("Emergency"));
        // Under the floor nothing is said, whatever the kept amount.
        f.offchain_sats = Some(100_000);
        assert!(build(&f).iter().all(|x| x.id != "balance"));
    }

    #[test]
    fn a_large_balance_waiting_for_an_upcoming_sweep_does_not_warn() {
        let mut f = healthy();
        f.payout = Payout::Set;
        f.hot_wallet_cap_sats = 1_500;
        f.offchain_sats = Some(100_963);
        f.sweep_upcoming = true;
        assert!(
            build(&f).iter().all(|x| x.id != "balance"),
            "healthy upcoming sweep should not flash a scary warning"
        );

        // Once the sweep window has passed without sweeping, the warning fires.
        f.sweep_upcoming = false;
        assert_eq!(find(&build(&f), "balance").level, Level::Warn);

        // If anything is wrong with sweeping or payout, still warn even if sweep_upcoming is true.
        f.sweep_upcoming = true;
        let cases: [fn(&mut Facts); 5] = [
            |x| x.last_settlement_failed = true,
            |x| x.transfer_unknown = true,
            |x| x.wallet_update_needed = true,
            |x| x.payout = Payout::NotSet,
            |x| x.asp_connected = Some(false),
        ];
        for mutate in cases {
            let mut bad = f.clone();
            mutate(&mut bad);
            assert_eq!(find(&build(&bad), "balance").level, Level::Warn);
        }

        // If the owner set a huge send minimum (>100k), automatic sweep won't trigger yet: still warn.
        let mut big_min = f.clone();
        big_min.hot_wallet_cap_sats = 500_000;
        big_min.offchain_sats = Some(900_000);
        assert_eq!(find(&build(&big_min), "balance").level, Level::Warn);
    }
}
