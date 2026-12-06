# 0.3.5-rc1: release notes and test sheet

Paste the "Release notes" section into the GitHub release. The test sheet is for the owner's own server before telling anyone else to update.

## Release notes

**Bitcoin checkout, v0.3.5-rc1: check that your server runs the real release, Home in your own currency, money received and milestones, a weekly phone summary, your logo on the checkout, and a backup reminder.**

This is a release candidate. Try it with play money first, and with small amounts if you use real money. It contains everything in 0.3.4-rc5.

**No breaking changes and no database change.** The Update button never goes back to an older version, on purpose. If you ever need to, restore the backup you took before updating (`docs/UPGRADING.md`, "The safety net"). **Update the WooCommerce plugin too:** the zip (`ebp-bitcoin-woocommerce.zip`) is attached to this release. In the plugin only the version number and the stated minimum versions changed (see below).

### What is new

- **Check that your server runs the real release.** Home, under the Version row: "Check that this server runs the real release". The server's update helper compares the program that is running with the one the signed GitHub release names, and checks the release's signature again. You see "Runs exactly the signed 0.3.5-rc1 release" with the image fingerprint, or a red line with what to do if they differ. It checks GitHub and Sigstore (and fetches the cosign checker once if it is not already on the server), but never downloads a new server image or restarts your server. It shows that the running code is the published code, not that the code has no bugs, and someone with full control of the server could fake the answer. The button appears once this update has given your server the new update helper.
- **Home in your own currency.** Amounts next to sats show in your shop's currency: the one your orders are usually priced in, or US dollars until there are orders in a currency. Settings, **Your currency**, lets you pick USD, EUR, GBP, CHF, CAD, AUD or JPY, or go back to Automatic. It only changes what you see: what customers pay, how orders are priced and your bookkeeping files stay the same. With no recent price for your currency, Home shows sats only.
- **Home says how much your server has received:** "Received so far: 1,234,567 sats (…) in 64 payments, orders and invoices together", under the balance. The same numbers are in the Get help report.
- **Milestones.** When the money received passes your first payment, 100,000 sats, 500,000, 1,000,000 and every further million, Home celebrates once with confetti and your phone gets a green check, "Your shop reached a new milestone" (no amount, like every alert). A server that has run for a while does not celebrate the past.
- **Ka-ching.** A payment that arrives while Home is open shows within about 15 seconds, coins float up and the balance updates without a reload. An optional sound is off until you turn it on under the balance.
- **A weekly summary on your phone.** With phone alerts on, every Monday afternoon (UTC): how many payments came in, how many transfers went to your wallet, and whether anything needs you. Counts only, never amounts. Turn it off on the Alerts tab.
- **Your logo and colour on the checkout page.** Settings, **Your checkout's look**: a logo (PNG, JPEG or WebP, under 200 KB) and a colour for the buttons. The server checks the picture and serves it itself, so the payment page still loads nothing from other sites.
- **Home says how old your last backup is** on real-money servers, and shows a yellow line when there is none yet or the last one is more than 14 days old. Tap it to go to Settings, Download a backup.
- **The WooCommerce plugin states the versions it is tested on: WordPress 6.8, PHP 8.1 and WooCommerce 10.6 or newer** (it said WordPress 6.2, PHP 7.4 and WooCommerce 8.0, which no test covered). A weekly test runs the whole checkout on those versions. On an older shop, WordPress will not install the new plugin and says which version it needs; the plugin already installed keeps working.

### Also changed

- The "open in ntfy" link on the Alerts tab no longer holds your topic name in its address until you press it.
- `scripts/install.sh` finds the newest release from GitHub's public releases feed first, so installs on shared servers no longer stop with "could not work out the latest release".
- Tests, CI and docs: the invoice drill coverage map and new tests for its uncovered rows, the roadmap's v0.4 gate (30 days with no lost funds and 1,000,000 sats received) and 1,000,000 more sats for every 0.1 step after it, two dependency bumps.

### Updating

On your payment server: Home, **Update**. Read the version and digest the page shows, tick both boxes (backup taken, recovery words still saved), then follow the page. The update checks the release's signature for you before it changes anything, applies exactly the version and digest it showed, and refuses to go to an older version. To run the update by hand from the DigitalOcean Console instead, see "Update a DigitalOcean server from the Console" in `docs/UPGRADING.md`.

Then, on your WooCommerce site: Plugins, Add New Plugin, Upload Plugin, choose `ebp-bitcoin-woocommerce.zip`, **Install Now**, then **Replace current with uploaded**. Your settings are kept. If WordPress refuses because your WordPress, PHP or WooCommerce is older than the versions above, keep the plugin you have (it keeps working) and update those first.

### Known limits (also in `docs/KNOWN_ISSUES.md`)

- The running-release check can be faked by someone with full control of the server, and it does not show that the code has no bugs.
- The currency on Home is for display. Bookkeeping files keep the currency each payment was made in.
- Estimated values in the bookkeeping files are estimates. Please check them.
- A small difference between what was received and what reached your wallet (a few hundred sats over weeks of use) is explained in `docs/KNOWN_ISSUES.md`.
- Use your own address and Invoices are in testing.
- Emergency withdrawal is lightly tested on real money.
- 0.3.4-rc2 cannot be installed with the Update button from an older version. Use rc3 or later.
- A plain "server error" answer to a send is treated as "not sent" (decided: kept).
- A payment that is one sat over shows as "overpaid" (decided: left as is).
- Release signatures prove this project's release workflow built the files. They do not show that a particular person vouches for them.

## Test sheet (about 30 minutes)

On a desktop, with your phone next to you. "Payment server" means your EBP admin page; "WooCommerce site" means your shop. Use small amounts. You are updating from 0.3.4-rc5.

1. **Check first** (payment server, Home, Update card): it offers 0.3.5-rc1. Press **Start update**. You see the version, the image digest and "signature OK", with the commit, and no red "refused" line. Write down the first and last characters of the digest.
2. **Update** (same page): tick both boxes and confirm. Home says 0.3.5-rc1. Balance, history and payout address are unchanged. Settings, Security activity names the version and digest you wrote down.
3. **Running-release check** (payment server, Home, Version row): press **Check that this server runs the real release**. Within a minute it says "Runs exactly the signed 0.3.5-rc1 release" and the fingerprint starts with the characters you wrote down. If the button is missing, reload once after a minute and write down whether it appeared.
4. **Received so far** (Home, under the balance): the sats and the number of payments look right for your shop. Get help (Settings, last section) shows the same two numbers.
5. **Your currency** (Settings, Your currency): the row says which currency is shown, and Automatic explains why. Pick EUR: it says Saved, and Home's balance shows €. Pick Automatic again. The bookkeeping files (Settings, Files for your bookkeeping) are unchanged.
6. **Plugin** (WooCommerce site): update the plugin with the zip. Place and pay a small test order: it goes to Processing, Home shows the plugin line green ("up to date (0.3.5-rc1)"). Keep Home open on another tab while paying: the payment shows within about 15 seconds with floating coins, without a reload.
7. **Checkout look** (payment server, Settings, Your checkout's look): choose a small logo and a colour, save, then open a new test order's payment page: your logo and colour show, and the QR code and buttons work. Remove both again if you like.
8. **Backup line** (Home): it says how long ago your last backup was. Download a backup (Settings): Home says "today".
9. **Phone** (Alerts tab): the weekly summary switch is on. Send a test alert: it arrives. (The first weekly summary arrives on Monday afternoon UTC; write down whether it came.)
10. **Get help** (Settings, last section): the doctor report shows version 0.3.5-rc1 and all checks OK.

## After the tag (Claude)

- Verify the release (signature, checksums, image digest, build record) and rebuild the download in CI.
- Check the signature format the old and new update scripts read (`githubWorkflowSha` and `--certificate-github-workflow-sha`).
- Move the CI `last release` baseline to `v0.3.5-rc1`; update HANDOFF and RC_CHECKLIST.
