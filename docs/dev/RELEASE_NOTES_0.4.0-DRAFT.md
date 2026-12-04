# 0.4.0: release notes (DRAFT, not released)

Draft started 4 December 2026. It covers everything since 0.3.3 (the 0.3.4 release candidates and
what is on `main` after 0.3.4-rc5). Fill in the parts marked **TODO** at the cut, and check every
claim again against `git diff v0.3.4-rc5..main` (RC checklist step 3a). Do not cut 0.4.0 until its
gate in `docs/ROADMAP.md` passes:

- [ ] 30 days of real use on the owner's shop with no lost funds (owner: time already run counts).
- [ ] 1,000,000 sats received in total, shop payments and invoices together (Home, "Received so far").
- [ ] Every invoice and order path tried: the short real-money list in `docs/dev/INVOICE_DRILL_COVERAGE.md`.

## Release notes

**Bitcoin checkout, v0.4.0: steady shops and invoices.**

0.4 is the first release that ran a real shop with real money for a month without losing any of it,
and took **TODO** sats through it. EBP is still experimental: signet (play money) is the default,
and real money is for small amounts.

**No breaking changes and no database change for the payment server. One step for some shops:**
the WooCommerce plugin now needs **WordPress 6.8, PHP 8.1 and WooCommerce 10.6** or newer (see
"Before you update"). The Update button never goes back to an older version, on purpose. If you ever
need to, restore the backup you took before updating (`docs/UPGRADING.md`, "The safety net").

### Before you update (your WooCommerce site)

The plugin used to say it worked from WordPress 6.2, PHP 7.4 and WooCommerce 8.0, but no test ever
covered those. Now a weekly test runs the whole checkout on the oldest versions it states. On a shop
older than WordPress 6.8, PHP 8.1 or WooCommerce 10.6, WordPress will refuse to install the new
plugin and say which version it needs. The plugin you already have keeps working.

1. On your WooCommerce site: Dashboard, **Updates**. Update WordPress, then WooCommerce.
2. If your host shows a PHP version under 8.1, ask your host to move the site to PHP 8.1 or newer
   (most hosts have a button for it).
3. Then update the EBP plugin (steps under "Updating").

### What is new since 0.3.3

**Money and safety**
- Payout address changes on a real-money server always wait at least 24 hours, whatever the server
  setting says, and need your password plus your second step.
- Bookkeeping files (QuickBooks, Xero, monthly statement) hold every payment. Payments in sats or
  other currencies get a value from the nearest bitcoin price, clearly labelled "estimated value:
  please check", with the price used. A bad stored price can no longer give a wrong value.
- Home says how much your server has received: "Received so far", orders and invoices together.
- Real-money servers keep a reminder to turn on two-step sign-in until you do.

**Phone alerts**
- "An invoice was paid" arrives as a green check mark, within a second or two. Every other alert
  keeps its warning sign.
- The Alerts tab hides your topic name until you press "Show topic name", folds its parts into three
  rows, and has a button to make a new topic name if the old one got out.

**Invoices (in testing)**
- A faster Invoices tab, and Lightning payments labelled as Lightning.
- Tests now prove most invoice paths on every change (paid twice, paid after cancelling, paid late,
  part paid, paused, tab turned off), so only a short list needs real money.

**Your own address (in testing)**
- Use your own address (for example `pay.myshop.com`) instead of the free one, behind a Settings switch.

**Updates and checks**
- The Update button works from every earlier version and writes the version and digest it checked
  into Settings, Security activity.
- Get help makes a doctor report that is safe to share.
- Two more browser safety headers on every page.
- `scripts/install.sh` with no version finds the newest release even when GitHub limits its API.

**TODO at the cut:** anything merged after this draft.

### Tested

- **TODO:** the owner's 30 days (dates), sats received, the real-money invoice list (date each item was done).
- Automatic checks on every change: unit, property and fuzz tests; Kani proofs of the money rules;
  the whole-server simulator; browser tests of every page state; the full stack with a fake wallet;
  a real WordPress with WooCommerce on the newest versions and, weekly, on the oldest supported ones;
  update and restore from the last release and from the oldest build; byte-identical rebuilds.
- Which invoice-drill rows are proved by the automatic checks: `docs/dev/INVOICE_DRILL_COVERAGE.md`.

### Updating

On your payment server: Home, **Update**. Read the version and digest the page shows, tick both
boxes (backup taken, recovery words still saved), then follow the page. The update checks the
release's signature for you before it changes anything, applies exactly the version and digest it
showed, and refuses to go to an older version. To run the update by hand from the DigitalOcean
Console instead, see "Update a DigitalOcean server from the Console" in `docs/UPGRADING.md`.

Then, on your WooCommerce site (after "Before you update"): Plugins, Add New Plugin, Upload Plugin,
choose `ebp-bitcoin-woocommerce.zip`, **Install Now**, then **Replace current with uploaded**. Your
settings are kept.

### Known limits (also in `docs/KNOWN_ISSUES.md`)

- **TODO:** copy the current list from the last release notes and `docs/KNOWN_ISSUES.md` at the cut.
- Estimated values in the bookkeeping files are estimates. Please check them.
- Use your own address and Invoices are in testing.
- Emergency withdrawal is lightly tested on real money.

## Test sheet

**TODO at the cut:** the usual update test from the last release candidate, phone-friendly, plus:
Home shows "Received so far"; the new plugin installs on WordPress 6.8+ and is refused (with a clear
message) on an older test site if one is at hand.
