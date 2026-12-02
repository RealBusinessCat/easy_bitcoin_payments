# 0.3.4-rc3: release notes and test sheet

Paste the "Release notes" section into the GitHub release. The test sheet is for the owner's own server before telling anyone else to update.

## Release notes

**Bitcoin checkout, v0.3.4-rc3: the Update button works again, from every earlier version.**

This is a release candidate. Try it with play money first, and with small amounts if you use real money. It contains everything in 0.3.4-rc2.

**No breaking changes and no database change.** The Update button never goes back to an older version, on purpose. If you ever need to, restore the backup you took before updating (`docs/UPGRADING.md`, "The safety net"). **Update the WooCommerce plugin too:** the zip (`ebp-bitcoin-woocommerce.zip`) is attached to this release. Nothing in the plugin changed except its version number.

### Why this release exists

0.3.4-rc2 could not be installed with the **Update** button from an older version. The button stopped with "the signature did not say which commit built the image" and changed nothing (the safe outcome). rc2 was signed with a newer version of the signing tool, and the update script on servers running 0.3.4-rc1 or older could not read the commit from that newer kind of signature.

- **This release is signed the way rc1 and earlier were**, so the Update button works from every earlier version, including rc1. If you are on rc1, update to this release, not to rc2.
- **From this release on, the update script reads both kinds of signature.** It looks up the release's commit first and asks the signature checker to accept the image only if it was built from exactly that commit. Once everyone runs rc3 or later, releases can be signed the newer way too.
- If you installed rc2 another way (building from source), update to this release as usual.

### Everything from rc2 (summary)

- **Invoices turn Paid the moment the payment is counted**, and invoices paid by Lightning are labelled Lightning (older ones stay "Ark").
- **Home is shorter:** "Recent transfers to your own wallet" and "Routine upkeep" show the 5 newest rows each (Older and Newer still reach the rest).
- **On a real-money server, a changed payout address always waits at least 24 hours.** Nothing to do unless you had set a shorter wait.
- **Home's "plugin is older" line also works on hosts that change a shop's requests** (WordPress.com, for one).
- **Settings, Security activity shows the version and image digest of every update you checked or approved.**
- **Settings, Get help says plainly that the report is safe to share.**
- Machine-checked crediting and payout rules, and a whole-server simulator (checks only).

### Updating

On your payment server: Home, **Update**. Read the version and digest the page shows, tick both boxes (backup taken, recovery words still saved), then follow the page. The update checks the release's signature for you before it changes anything, applies exactly the version and digest it showed, and refuses to go to an older version. You do not need to install anything: if cosign (the signature checker) is not on your server, the update fetches its own known copy and checks that first. To run the update by hand from the DigitalOcean Console instead, see "Update a DigitalOcean server from the Console" in `docs/UPGRADING.md`.

Then, on your WooCommerce site: Plugins, Add New Plugin, Upload Plugin, choose `ebp-bitcoin-woocommerce.zip`, **Install Now**, then **Replace current with uploaded**. Your settings are kept.

### Known limits (also in `docs/KNOWN_ISSUES.md`)

- Use your own address and Invoices are in testing.
- Emergency withdrawal is lightly tested on real money.
- 0.3.4-rc2 cannot be installed with the Update button from an older version. Use this release.
- Invoices paid by Lightning before rc2 stay labelled "Ark".
- A plain "server error" answer to a send is treated as "not sent" (decided: kept).
- A payment that is one sat over shows as "overpaid" (decided: left as is).
- Release signatures prove this project's release workflow built the files. They do not show that a particular person vouches for them.

## Test sheet (about 20 minutes)

On a desktop. "Payment server" means your EBP admin page; "WooCommerce site" means your shop. Use small amounts. You are updating from 0.3.4-rc1.

1. **Check first** (payment server, Home, Update card): it offers 0.3.4-rc3. Press **Start update**. The check passes: you see the version, the image digest and "signature OK", with the commit, and no red "refused" line. Write down the version and the first and last characters of the digest. (This is the step rc2 failed.)
2. **Update** (same page): tick both boxes and confirm. Home says 0.3.4-rc3. Balance, history and payout address unchanged.
3. **Update details in the log** (payment server, Settings, Security activity): "admin update checked" and "admin update approved" name the version and digest you wrote down.
4. **Plugin line** (payment server, Home): the plugin is still 0.3.4-rc1, so place one small test order. Home shows the yellow line "Your WooCommerce plugin is older than your payment server".
5. **Update the plugin** (WooCommerce site) with the steps on Home. Place and pay a small test order: it goes to Processing, and the line on Home turns green ("up to date (0.3.4-rc3)").
6. **Checkout speed:** pay one small test order with Lightning and one with Ark. Each checkout page shows paid within about a second of your phone saying paid.
7. **Invoices tab** (payment server, Invoices, if on): make an invoice in sats and keep the tab open on it. Pay it with Lightning. It turns Paid within about a second and says "by Lightning". Do it again with Ark: "by Ark".
8. **Home is shorter** (payment server, Home): the transfers and upkeep lists show at most 5 rows; **Older** and **Newer** work.
9. **Get help** (payment server, Settings, last section): the sentence above the button says the report contains no secrets and is safe to share.
10. **Payout wait** (payment server, Home): no line about "Payout address changes always wait 24 hours" (it only shows if you set a shorter wait yourself).

## After the tag (Claude)

- Verify the release (signature, checksums, image digest, build record) and rebuild the download in CI.
- **Check the signature format:** run the pinned cosign the way the OLD update script does and confirm the output lists `githubWorkflowSha` (older format), and again with `--certificate-github-workflow-sha` (new script). If the older format is missing, tell the owner before they press Update.
- Move the CI `last release` baseline to `v0.3.4-rc3`; update HANDOFF and RC_CHECKLIST.
