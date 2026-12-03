# 0.3.4-rc5: release notes and test sheet

Paste the "Release notes" section into the GitHub release. The test sheet is for the owner's own server before telling anyone else to update.

## Release notes

**Bitcoin checkout, v0.3.4-rc5: a green check for paid invoices, phone alerts in seconds, a hidden topic name, and a two-step reminder.**

This is a release candidate. Try it with play money first, and with small amounts if you use real money. It contains everything in 0.3.4-rc4.

**No breaking changes and no database change.** The Update button never goes back to an older version, on purpose. If you ever need to, restore the backup you took before updating (`docs/UPGRADING.md`, "The safety net"). **Update the WooCommerce plugin too:** the zip (`ebp-bitcoin-woocommerce.zip`) is attached to this release. Nothing in the plugin changed except its version number.

### What is new

- **"An invoice was paid" arrives on your phone as a green check mark, not a warning sign.** Phone alerts. It used to be sent like a problem alert (the caution sign and a loud buzz) although it is good news. Now it is a green check mark at normal priority. The words are the same, and every other notice (a payout address change, an emergency withdrawal, a wallet problem, and the rest) keeps its warning sign.
- **Phone notices go out within a second or two, not up to a minute later.** Before, a notice such as "An invoice was paid" waited for a check that runs once a minute, so a test alert sent after paying could arrive first. Now the notice is sent as soon as it is queued. The server still has to notice the payment first, which takes up to about 10 seconds, so the message follows the payment by about that long.
- **The Alerts tab hides your phone-alert topic name until you press "Show topic name".** The topic name is the secret that lets anyone read your alerts, so it no longer sits on the page in plain sight. You see dots, with two buttons: **Show topic name** (it becomes **Hide topic name**) and **Copy**, which copies the real name without showing it. It is hidden again every time the section is redrawn: opening the tab, saving a server, or making a new topic. This protects against what someone can see on your screen (a screenshot, a shared screen, a look over your shoulder). Your phone stays subscribed and the name works as before.
- **The Alerts tab shows its phone alert parts as three folded rows, all closed until you open one:** **Connect your phone and test it**, **Use my own ntfy server (advanced)** and **Make a new topic name**. Pressing "Set up phone alerts" on Home, or making a new topic, still takes you to the steps with the first row open.
- **Real-money servers keep a reminder to turn on two-step sign-in.** Home. Before, "Skip, use password only" removed the offer for good. On a real-money server Home now keeps a calm card, "Only your password protects this server", with one button, "Turn on two-step sign-in". It has no Skip button and goes away as soon as two-step sign-in is on. Test servers are unchanged.
- **Two more browser safety headers on every page and answer** (`Cross-Origin-Opener-Policy` and `Cross-Origin-Resource-Policy`, both `same-origin`). They stop another website from keeping a link back to an EBP page it opened, or from embedding EBP's files. EBP opens no popups and is embedded nowhere, and the shop-to-checkout journey was tested in a real browser with the headers on.

### Also changed

- Tests, CI and notes only: a real-browser test of the new headers (now part of the checks), and wording fixes in earlier release notes (the Update button never goes back to an older version).

### Updating

On your payment server: Home, **Update**. Read the version and digest the page shows, tick both boxes (backup taken, recovery words still saved), then follow the page. The update checks the release's signature for you before it changes anything, applies exactly the version and digest it showed, and refuses to go to an older version. To run the update by hand from the DigitalOcean Console instead, see "Update a DigitalOcean server from the Console" in `docs/UPGRADING.md`.

Then, on your WooCommerce site: Plugins, Add New Plugin, Upload Plugin, choose `ebp-bitcoin-woocommerce.zip`, **Install Now**, then **Replace current with uploaded**. Your settings are kept.

### Known limits (also in `docs/KNOWN_ISSUES.md`)

- The hidden topic name is hidden from the screen only: the page still holds the name so the buttons can work, and the "open in ntfy" link on the Alerts tab contains it in its address.
- Estimated values in the bookkeeping files are estimates. Please check them.
- A small difference between what was received and what reached your wallet (a few hundred sats over weeks of use) is explained in `docs/KNOWN_ISSUES.md`.
- Use your own address and Invoices are in testing.
- Emergency withdrawal is lightly tested on real money.
- 0.3.4-rc2 cannot be installed with the Update button from an older version. Use rc3 or later.
- A plain "server error" answer to a send is treated as "not sent" (decided: kept).
- A payment that is one sat over shows as "overpaid" (decided: left as is).
- Release signatures prove this project's release workflow built the files. They do not show that a particular person vouches for them.

## Test sheet (about 25 minutes)

On a desktop, with your phone next to you. "Payment server" means your EBP admin page; "WooCommerce site" means your shop. Use small amounts. You are updating from 0.3.4-rc4. Do step 8 last, because it moves your phone alerts.

1. **Check first** (payment server, Home, Update card): it offers 0.3.4-rc5. Press **Start update**. The check passes: you see the version, the image digest and "signature OK", with the commit, and no red "refused" line. Write down the version and the first and last characters of the digest.
2. **Update** (same page): tick both boxes and confirm. Home says 0.3.4-rc5. Balance, history and payout address are unchanged.
3. **Update details in the log** (Settings, Security activity): "admin update checked" and "admin update approved" name the version and digest you wrote down.
4. **Plugin** (payment server, Home): the plugin is still rc4, so place one small test order. Home shows the yellow "plugin is older" line. Update the plugin (WooCommerce site) with the steps on Home, place and pay a small test order: it goes to Processing and the line turns green ("up to date (0.3.4-rc5)"). On the order's checkout page the QR code, the fonts and the buttons all show as before (the new safety headers must not break the page).
5. **Two-step reminder** (payment server, Home): with two-step sign-in on, there is no "Only your password protects this server" card. (Do not turn two-step sign-in off just to see it.)
6. **A paid invoice on your phone** (Invoices tab, with phone alerts on): make a small invoice and pay it. Note the time Home or the Invoices tab says Paid. On your phone the "An invoice was paid" message arrives as a **green check mark** (not a caution sign) with an ordinary buzz, within a few seconds of Paid. Then press **Send a test alert**: it arrives as before. Write down how many seconds the invoice message took.
7. **Alerts tab, hidden name** (payment server, Alerts tab): all three rows (Connect your phone and test it, Use my own ntfy server, Make a new topic name) are closed when you open the tab.
   - Open the first row: the topic name shows as dots, not text. Press **Show topic name**: the name appears and the button says **Hide topic name**. Press it: dots again.
   - Press **Copy** while it is hidden, paste into a note: it is the real name.
   - Leave the tab and come back: the rows are closed and the name is hidden again.
   - Open "Use my own ntfy server (advanced)": it has its own boxes. Do not save anything.
8. **New alert topic** (Alerts tab, Make a new topic name, with alerts on):
   - Open the row: a red warning comes first, with no password box until you press the button.
   - Press "Make a new topic name" and type a **wrong** password: it says the password is not right and nothing changes.
   - Type the right password, then the code from your authenticator app (or press "Use a passkey instead"), then the red confirm button. The page shows dots for the NEW topic name and a red note to press Show and subscribe your phone to it.
   - Press **Show topic name**, subscribe on your phone in the ntfy app, then press **Send a test alert**: it arrives, and the red note goes away.
   - The old topic got one last message, "Alerts moved to a new topic".
9. **Get help** (Settings, last section): the doctor report shows version 0.3.4-rc5, all checks OK, and the wallet and invoice counts match what you expect.

## After the tag (Claude)

- Verify the release (signature, checksums, image digest, build record) and rebuild the download in CI.
- **Check the signature format:** run the pinned cosign the way the OLD update script does and confirm the output lists `githubWorkflowSha` (older format), and again with `--certificate-github-workflow-sha` (new script). If the older format is missing, tell the owner before they press Update. Servers still on rc1 need it.
- Move the CI `last release` baseline to `v0.3.4-rc5`; update HANDOFF and RC_CHECKLIST.
