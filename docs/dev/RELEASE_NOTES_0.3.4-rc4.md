# 0.3.4-rc4: release notes and test sheet

Paste the "Release notes" section into the GitHub release. The test sheet is for the owner's own server before telling anyone else to update.

## Release notes

**Bitcoin checkout, v0.3.4-rc4: bookkeeping files with every payment, a button for a new phone-alert topic, and safer estimate math.**

This is a release candidate. Try it with play money first, and with small amounts if you use real money. It contains everything in 0.3.4-rc3.

**No breaking changes and no database change.** The Update button never goes back to an older version, on purpose. If you ever need to, restore the backup you took before updating (`docs/UPGRADING.md`, "The safety net"). **Update the WooCommerce plugin too:** the zip (`ebp-bitcoin-woocommerce.zip`) is attached to this release. Nothing in the plugin changed except its version number.

### What is new

- **The QuickBooks, Xero and monthly statement files now include every payment.** Settings, Payments, bookkeeping files. Before, a payment made in sats (an invoice from the Invoices tab, or a shop order priced in another currency) was left out unless you had priced it in the currency you chose. Now each one is in the files with a value worked out from the bitcoin price on record nearest to when it was made (within 3 days; an invoice's own kept price comes first), and its description ends with **"estimated value: please check"** and says which price it used. **These values are good-faith guesses, not exact. Check them against your own records before you use the files for your books or taxes.** A payment with no price on record within 3 days is still in the files: its amount is blank and the description says "value not found: please look up the price for this date". The page counts those so you can fill them in. The monthly statement keeps every column it had and adds five at the end; its `value` column still holds only exact values.
- **An invoice made in sats now keeps the day's USD price next to it,** so its value can be shown later without guessing. It changes nothing about what is owed or how a payment is counted. Invoices made before this update are estimated from the nearest price on record instead. One answer changed: the files' `x-ebp-other-currency` response header (read only by the admin page itself) is replaced by `x-ebp-estimated`.
- **The transfers file says "Sent later"** for a held-back transfer that went out afterwards (a new last column, `sent_later`; `status` and every other column are unchanged).
- **The doctor report (Settings, Get help) says "Sent later"** for a held-back transfer that went out afterwards, instead of "waiting" for ever. The report also checks your sign-in on its own now, instead of relying on the Home status it is made from; nothing changes for you.
- **You can make a new phone-alert topic name.** Alerts tab, Phone alerts, "Make a new topic name". For when the old name got out (a screenshot, a shared screen) or a lost phone is still subscribed. A red warning comes first, and nothing happens until you ask for your admin password, your authenticator code (or a passkey) and press the second button. **Your phone stops getting alerts until you subscribe it to the new name**, so do it on your phone right away and press "Send a test alert". The old topic gets one last message saying alerts moved. Problems that are still open are announced again on the new topic.
- **A stored bitcoin price with an impossible number of digits can no longer give a wrong value in the files.** It is skipped (the nearest usable price is used, or the payment says "value not found"). The price list for the files is also read in a fixed order, so a very large shop gets the same file every time.
- **The license names the copyright holder** (Adam Rey, 2026), and the base images (a Debian and a Rust image) and two CI tools (the one that installs build tools and the one that installs the signing tool) were updated.

### Updating

On your payment server: Home, **Update**. Read the version and digest the page shows, tick both boxes (backup taken, recovery words still saved), then follow the page. The update checks the release's signature for you before it changes anything, applies exactly the version and digest it showed, and refuses to go to an older version. To run the update by hand from the DigitalOcean Console instead, see "Update a DigitalOcean server from the Console" in `docs/UPGRADING.md`.

Then, on your WooCommerce site: Plugins, Add New Plugin, Upload Plugin, choose `ebp-bitcoin-woocommerce.zip`, **Install Now**, then **Replace current with uploaded**. Your settings are kept.

### Known limits (also in `docs/KNOWN_ISSUES.md`)

- Estimated values in the bookkeeping files are estimates. Please check them.
- A small difference between what was received and what reached your wallet (311 sats in the owner's test run) is explained in `docs/KNOWN_ISSUES.md`.
- Use your own address and Invoices are in testing.
- Emergency withdrawal is lightly tested on real money.
- 0.3.4-rc2 cannot be installed with the Update button from an older version. Use rc3 or this release.
- A plain "server error" answer to a send is treated as "not sent" (decided: kept).
- A payment that is one sat over shows as "overpaid" (decided: left as is).
- Release signatures prove this project's release workflow built the files. They do not show that a particular person vouches for them.

## Test sheet (about 25 minutes)

On a desktop. "Payment server" means your EBP admin page; "WooCommerce site" means your shop. Use small amounts. You are updating from 0.3.4-rc3. Do step 8 last, because it moves your phone alerts.

1. **Check first** (payment server, Home, Update card): it offers 0.3.4-rc4. Press **Start update**. The check passes: you see the version, the image digest and "signature OK", with the commit, and no red "refused" line. Write down the version and the first and last characters of the digest.
2. **Update** (same page): tick both boxes and confirm. Home says 0.3.4-rc4. Balance, history and payout address unchanged.
3. **Update details in the log** (Settings, Security activity): "admin update checked" and "admin update approved" name the version and digest you wrote down.
4. **Plugin** (payment server, Home): the plugin is still rc3, so place one small test order. Home shows the yellow "plugin is older" line. Update the plugin (WooCommerce site) with the steps on Home, place and pay a small test order: it goes to Processing and the line turns green ("up to date (0.3.4-rc4)").
5. **Bookkeeping files** (Settings, Payments, bookkeeping files): pick USD, press QuickBooks file, Xero file and Monthly statement. The number of rows equals the number of payments in the payments file for the same dates (nothing left out). Payments in another currency, or made in sats, show a value and end with "estimated value: please check". Any payment without a price says "value not found". The page text counts the estimated and the not-priced payments, and tells you to check them. Try EUR too.
6. **Kept price** (Invoices tab, if on): make an invoice in sats and pay it. Download the QuickBooks file again: the new invoice is there with an estimate that says "market price kept when the invoice was made".
7. **Transfers file** (Settings, Payments, transfers download): there is a last column `sent_later`. The 168-sat transfer from 25 November says "Sent later" there (as Home does), and every other row has it blank. The other columns look as before.
8. **New alert topic** (Alerts tab, Phone alerts, with alerts on):
   - Open "Make a new topic name": a red warning comes first, with no password box showing until you press the button.
   - Press "Make a new topic name" and type a **wrong** password: it says the password is not right and nothing changes (the topic name is the same).
   - Type the right password, then the code from your authenticator app (or press "Use a passkey instead"), then press the red-warning confirm button. The page shows the NEW topic name and a red note to subscribe your phone to it.
   - On your phone, subscribe to the new name in the ntfy app, then press **Send a test alert**: it arrives, and the red note goes away.
   - The old topic got one last message, "Alerts moved to a new topic".
9. **Get help** (Settings, last section): the doctor report shows version 0.3.4-rc4, all checks OK, and the wallet and invoice counts match what you expect. The 168-sat transfer from 25 November says "sent later" there (it used to say "waiting").

## After the tag (Claude)

- Verify the release (signature, checksums, image digest, build record) and rebuild the download in CI.
- **Check the signature format:** run the pinned cosign the way the OLD update script does and confirm the output lists `githubWorkflowSha` (older format), and again with `--certificate-github-workflow-sha` (new script). The release workflow now uses cosign-installer v3.10.1 (cosign 2.6.1, still the older format); if the older format is missing, tell the owner before they press Update. Servers still on rc1 need it.
- Move the CI `last release` baseline to `v0.3.4-rc4`; update HANDOFF and RC_CHECKLIST.
