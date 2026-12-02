# 0.3.4-rc2: release notes and test sheet

Paste the "Release notes" section into the GitHub release. The test sheet is for the owner's own server before telling anyone else to update.

## Release notes

**Bitcoin checkout, v0.3.4-rc2: Lightning payments are labelled Lightning, invoices turn Paid at once, a shorter Home page, and a 24-hour safety wait for payout address changes on real-money servers.**

This is a release candidate. Try it with play money first, and with small amounts if you use real money. It contains everything in 0.3.4-rc1.

**No breaking changes and no database change.** The Update button never goes back to an older version, on purpose. If you ever need to, restore the backup you took before updating (`docs/UPGRADING.md`, "The safety net"). **Update the WooCommerce plugin too:** the zip (`ebp-bitcoin-woocommerce.zip`) is attached to this release. Nothing in the plugin changed except its version number, so your shop keeps working if you update it a little later, but Home will say the plugin is older until you do.

### For you

- **Invoices turn Paid the moment the payment is counted.** An open invoice on the Invoices tab used to look for news every 15 seconds. It now waits for the server to say it changed, the same way the checkout page does, so it shows Paid within about a second. Nothing about how money is counted changed, and the regular check still runs as a safety net.
- **Invoices paid by Lightning now say "by Lightning", not "by Ark".** The wallet reports a Lightning payment in a way the server used to file under Ark. New payments are recorded correctly. Invoices paid before this update keep the label "Ark": the server did not save enough to tell them apart. No amount or total is affected.
- **Home is shorter.** "Recent transfers to your own wallet" and "Routine upkeep" show the 5 newest rows each. The **Older** and **Newer** buttons under each list still reach the rest, and the CSV download under them still has every row.
- **Home's "your WooCommerce plugin is older" line now also appears on WordPress hosts that change a shop's requests** (WordPress.com, for one). Before, those shops saw no line at all, even with an old plugin.
- **Settings, Security activity shows what an update was.** The lines "admin update checked" and "admin update approved" now show the version that was asked for and, for an approval, the exact image digest. After an update you can compare it with what the confirm screen showed.
- **Settings, Get help says plainly that the report is safe to share:** it contains no passwords, keys, recovery words, addresses or server name. It does show versions, checks, settings, counts and amounts in sats, so read it before you share it.

### On a real-money server: a changed payout address always waits at least 24 hours

The wait before a new payout address takes effect was a server setting (`EBP_PAYOUT_CHANGE_DELAY_SECS`) that could be set to `0`. A real-money server now ignores any value under 24 hours and keeps a longer one. **Nothing for you to do:** the setting was already 24 hours unless someone changed it. You are only affected if you set a shorter wait on a real-money server. Then the server logs one line when it starts, Home shows "Payout address changes always wait 24 hours here" until you remove the setting, and the doctor report says what was asked and what applies. Test (signet) servers are unchanged.

### Also changed

- **The rules that decide how a payment is credited to an invoice, and what is sent to your own wallet, are now checked by a model checker** for every possible input, not just a sample (new files `src/credit_rule.rs` and `src/payout_rule.rs`). The server calls the same rules as before, so nothing behaves differently.
- **A whole-server simulator** runs a pretend shop through the bad days a real server has (wallet off, restarts, the database refusing to save, the same coin reported twice) and checks the books after every step.
- **Checks only:** pull requests that change only documents skip the heavy checks, and a new `AGENTS.md` page lists the project's working rules for AI assistants.

### Updating

On your payment server: Home, **Update**. Read the version and digest the page shows, tick both boxes (backup taken, recovery words still saved), then follow the page. The update checks the release's signature for you before it changes anything, applies exactly the version and digest it showed, and refuses to go to an older version. You do not need to install anything: if cosign (the signature checker) is not on your server, the update fetches its own known copy and checks that first. To run the update by hand from the DigitalOcean Console instead, see "Update a DigitalOcean server from the Console" in `docs/UPGRADING.md`.

Then, on your WooCommerce site: Plugins, Add New Plugin, Upload Plugin, choose `ebp-bitcoin-woocommerce.zip`, **Install Now**, then **Replace current with uploaded**. Your settings are kept.

### Known limits (also in `docs/KNOWN_ISSUES.md`)

- Use your own address and Invoices are in testing.
- Emergency withdrawal is lightly tested on real money.
- Invoices paid by Lightning before this update stay labelled "Ark".
- A plain "server error" answer to a send is treated as "not sent" (decided: kept).
- A payment that is one sat over shows as "overpaid" (decided: left as is).
- Release signatures prove this project's release workflow built the files. They do not show that a particular person vouches for them.

## Test sheet (about 20 minutes)

On a desktop. "Payment server" means your EBP admin page; "WooCommerce site" means your shop. Use small amounts.

1. **Update** (payment server, Home): on the Update page, write down the version and the first and last characters of the digest it shows. Tick both boxes and update from 0.3.4-rc1. Home says 0.3.4-rc2. Balance, history and payout address unchanged.
2. **Update details in the log** (payment server, Settings, Security activity): the "admin update checked" and "admin update approved" lines name the version and digest you wrote down. This is the check that you updated to exactly what you were shown.
3. **Plugin line** (payment server, Home): the plugin is still 0.3.4-rc1, so place one small test order. Home shows the yellow line "Your WooCommerce plugin is older than your payment server" with numbered steps.
4. **Update the plugin** (WooCommerce site) with those steps. Place and pay a small test order: it goes to Processing, and the line on Home turns green ("up to date (0.3.4-rc2)").
5. **Checkout speed still fast:** pay one small test order with Lightning and one with Ark. Each checkout page shows paid within about a second of your phone saying paid.
6. **Invoices tab speed** (payment server, Invoices, if on): make an invoice in sats and keep the tab open on it. Pay it with Lightning from your phone. Time from your phone saying paid to the invoice saying Paid: aim for about 1 second. Do it again for a second invoice paid with Ark.
7. **Labels:** the Lightning invoice says "by Lightning" and the Ark one says "by Ark". Older invoices from before the update still say "Ark": that is expected.
8. **Home is shorter** (payment server, Home): "Recent transfers to your own wallet" and "Routine upkeep" show at most 5 rows each. **Older** shows the next 5 and **Newer** comes back. The CSV download still has every row.
9. **Get help** (payment server, Settings, last section): the sentence above the button says the report contains no secrets and is safe to share.
10. **Payout wait** (payment server, Home): nothing about "Payout address changes always wait 24 hours" shows (it only shows if you set a shorter wait yourself).

## After the tag (Claude)

- Verify the release (signature, checksums, image digest, build record) and rebuild the download in CI.
- Move the CI `last release` baseline to `v0.3.4-rc2`; update HANDOFF and RC_CHECKLIST.
