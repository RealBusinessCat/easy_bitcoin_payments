# 0.3.4-rc1: release notes and test sheet

Paste the "Release notes" section into the GitHub release. The test sheet is for the owner's own server before telling anyone else to update.

## Release notes

**Bitcoin checkout, v0.3.4-rc1: payments show as paid in about a second; use your own address (in testing); files for your bookkeeping.**

This is a release candidate. Try it with play money first, and with small amounts if you use real money. It contains everything in 0.3.3-rc6.

**No breaking changes and no database change.** The Update button never goes back to an older version, on purpose. If you ever need to, restore the backup you took before updating (`docs/UPGRADING.md`, "The safety net"; if you moved to your own address, go back to the backup address in Settings first). **Update the WooCommerce plugin too:** the zip (`ebp-bitcoin-woocommerce.zip`) is attached to this release.

### For your customers

- **A payment shows as paid within about a second**, not 3 to 10 seconds. Your server now hears from its wallet the moment money arrives, the checkout page is told at once, and so is your shop. Nothing about how money is counted changed: the old regular check still runs as a safety net.
- **Invoices you send show your currency next to the sats**, in the text and in the picture: `25,000 sats (about $16.75)`, or the exact amount for an invoice you made in a currency (`25,000 sats (EUR 20.00)`).

### For you

- **Files for your bookkeeping** (Payments tab): a QuickBooks file, a Xero file and a monthly statement, with each payment's value in your currency at the price it was made at. Invoices made in sats have no price saved, so they are left out of the QuickBooks and Xero files (the page says how many, to add by hand) and listed in the monthly statement in sats. The existing payment downloads are unchanged.
- **Get help: a doctor report** (Settings, last section). One button makes a plain-text picture of your server to paste into an AI assistant or send to someone helping you. It leaves out passwords, keys, recovery words, addresses and your server's name. Nothing is sent anywhere: you copy it yourself. It does show amounts in sats and counts, so read it before you share it.
- **Home tells you when your WooCommerce plugin is older than your payment server**, with the quick steps to update it.
- **Home shows coin renewals the wallet starts by itself**, so "Move money now" being locked always has a visible reason, and a transfer that waited (too small to send on its own) now says **Sent later** once it went out with a later transfer, instead of "Waiting" forever.
- **Backups have readable names**, like `ebp-backup-2026-11-28-1905.ebpbackup`.
- **Invoices:** a payment that covers the whole amount and arrives within 3 hours after the 24 hours still counts as paid (this is what the server already did; the docs now say so).

### New, in testing and off until you turn it on: use your own address

Move from the free address made from your server's IP (like `https://203-0-113-7.sslip.io`) to your own domain, like `https://pay.myshop.com`. Get your shop running first: domains are a common place for things to go wrong.

- On your payment server: Settings, **Use your own address (in testing)**, **Turn this on**. The page suggests `pay.` in front of your shop's domain and shows the one DNS record to add, with Copy buttons. Cloudflare is the easy path (record type A, Proxy status **DNS only**); any DNS provider works. EBP never asks for your Cloudflare password or a key.
- Nothing changes on your server until **Check** confirms the name reaches it. Then it serves the new name next to the old one, gets its padlock certificate, and only then can you make it the main address.
- Links you already sent keep working. Passkeys made on the old address only work there: add one on the new address, or sign in with your authenticator code.
- For 14 days the new address is checked several times a day. After 30 days, if every check passed and your shop uses the new address, the free sslip.io address is given up (you are warned 3 days ahead and can keep it a little longer). **Go back to the backup address** is one tap until then.
- The admin page changes the address through a small helper on your server. If you installed the update helper before this version, add the new one once, after updating to 0.3.4-rc1, on your server (DigitalOcean website, your server, **Console**, log in as root). The update already brought the new files, so there is nothing to download:
  ```
  cd /opt/ebp
  sudo ./scripts/install-update-helper.sh
  ```
  The page tells you if the helper is missing. Full guide: `docs/OWN_DOMAIN.md`.

### Also changed

- The web server passes one kind of plain-http request to EBP: the one-time check page (`/.well-known/ebp-check/…`) used before a new name is served. Every other plain-http request is sent to https, as before.
- `./scripts/start.sh --domain pay.myshop.com` keeps the sslip.io address working next to your domain as a backup and refuses anything that is not a plain domain name.
- The server remembers which of its addresses your shop calls, and which plugin version it runs (one setting each, written only when it changes). Nothing is sent anywhere.
- **Payout address:** a change that no longer fits this server's network when its waiting time ends is dropped instead of applied (your current address stays, and you get a notice). Ark addresses too short to be real are refused when saved.
- **WooCommerce plugin:** if the server refuses the hourly check (wrong API key, blocked, too many requests), the check stops for that hour and the log says to check the API key.
- Small fixes: the payment-notice signature check is safe against extreme timestamps; the webhook address message says http:// works (https:// recommended).
- **Build record:** the release includes `ebp-x86_64-unknown-linux-musl.build-info.txt` (what the download was built from and with), covered by the same signature.
- **Tests:** fuzz testing of the money code and of every part that reads outside input, plus new tests where the mutation run found gaps.

### Updating

On your payment server: Home, **Update**, tick both boxes (backup taken, recovery words still saved), then follow the page. The update checks the release's signature for you before it changes anything, and refuses to go to an older version. You do not need to install anything: if cosign (the signature checker) is not on your server, the update fetches its own known copy and checks that first. To run the update by hand from the DigitalOcean Console instead, see "Update a DigitalOcean server from the Console" in `docs/UPGRADING.md`.

Then, on your WooCommerce site: Plugins, Add New Plugin, Upload Plugin, choose `ebp-bitcoin-woocommerce.zip`, **Install Now**, then **Replace current with uploaded**. Your settings are kept.

### Known limits (also in `docs/KNOWN_ISSUES.md`)

- Use your own address and Invoices are in testing.
- Emergency withdrawal is lightly tested on real money.
- A plain "server error" answer to a send is treated as "not sent" (decided: kept).
- A payment that is one sat over shows as "overpaid" (decided: left as is).
- Release signatures prove this project's release workflow built the files. They do not show that a particular person vouches for them.

## Test sheet (about 30 minutes, plus an optional domain test)

On a desktop. "Payment server" means your EBP admin page; "WooCommerce site" means your shop.

1. **Update** (payment server, Home): update from 0.3.3-rc6 as usual (tick both boxes). Home says 0.3.4-rc1. Balance, history and payout address unchanged.
2. **Sign in** with your passkey and with your authenticator code: both still work.
3. **Plugin warning** (payment server, Home): before updating the plugin, place one small test order. Home shows a yellow line, "Your WooCommerce plugin is older than your payment server", with numbered steps.
4. **Update the plugin** (WooCommerce site) with those steps. Place and pay a small test order: it goes to Processing, and the yellow line on Home turns green ("up to date (0.3.4-rc1)").
5. **Speed, Lightning:** pay a small test order with Lightning from your phone. Time from your phone saying paid to the checkout page saying paid: aim for about 1 second. Do it 3 times and note the times.
6. **Speed, Ark:** the same with Ark (Arké). Note the times: Ark depends partly on how fast the wallet program hears about the payment.
7. **Invoices** (payment server, Invoices tab, if on): make an invoice in your currency and one in sats. The text and picture show `… sats (EUR 20.00)` and `… sats (about $…)`.
8. **Bookkeeping files** (payment server, Payments tab, "Files for your bookkeeping"): download the QuickBooks file, the Xero file and the monthly statement. Open them: the amounts match the payments, and the page says how many sats-only payments were left out.
9. **Doctor report** (payment server, Settings, "Get help"): make the report. Read it: no addresses, no server name, no passwords or keys. Copy and Download work.
10. **Home transfers:** an old "Waiting" transfer whose money went out later now says "Sent later". Coin renewals started by the wallet show under Routine upkeep.
11. **Backup** (payment server, Settings): download a backup; the file has a readable date in its name. Check it with "Check a backup".
12. **Settings:** the folded section **Use your own address (in testing)** says it is off. Leave it off unless you do the optional test below.

**Optional, real domain (a Cloudflare domain, about 20 minutes):**

13. Install the address helper (commands above). Turn the section on; type `pay.<your domain>`; add the A record in Cloudflare with **DNS only**.
14. **Check:** first with the orange cloud on (it says to turn it off), then off: Ready.
15. **Serve … next to my current address:** within a minute, `https://pay.<your domain>/admin` opens with a padlock; the old address still works.
16. **Make … my main address** (authenticator code). New payment links use the new address; add a passkey there.
17. Change the plugin's Server address to the new address; place a test order; the page no longer warns that the shop uses the old address.
18. **Go back to the backup address**, then make the new one main again.

## After the tag (Claude)

- Verify the release (signature, checksums, image digest, build record) and rebuild the download in CI.
- Move the CI `last release` baseline to `v0.3.4-rc1`; update HANDOFF and RC_CHECKLIST.
