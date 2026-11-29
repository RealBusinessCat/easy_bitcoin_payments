# Threat model

**Status: first version, written by the project (not by an independent reviewer), 28 November
2026.** It is the "current threat model" the [roadmap](../ROADMAP.md) promises for the 0.5
independent review. It says what we are protecting, who we think might attack it, what stops
them today, and what is left. If the code and this page disagree, the code wins, and please tell
us: that is a finding too. [REVIEWING.md](REVIEWING.md) lists what the code already guards;
[KNOWN_ISSUES.md](../KNOWN_ISSUES.md) lists the limits we have decided to live with; report
anything serious privately ([SECURITY.md](../../SECURITY.md)).

Read this page for the **why**. Every claim that is about code names where it lives.

## 1. What we are protecting

In order of how bad it is to lose:

1. **The owner's money.** Two places hold it. The **till**: a small hot wallet (barkd) on the
   payment server, holding payments until they are sent on. And the **owner's own wallet** (a
   phone app such as Noah or Arké) where the payout address points. The server is built so the
   second is out of its reach.
2. **The payout path.** The payout address, and the passwords, codes and 12 recovery words that
   protect it. Changing the address is the one change that turns "the server is hacked" into
   "money goes to a stranger".
3. **Truth about what was paid.** An order marked paid without a payment costs stock; a payment
   that is not marked costs a customer.
4. **Access to the admin page** (password, two-step sign-in, passkeys, the session cookie).
5. **What runs.** The released program and the scripts that install and update it.
6. **Privacy.** EBP needs no customer details. Invoices made by hand can hold an invoice number
   and a customer name; those stay in the server's database and its encrypted backups, and are
   kept out of logs and phone alerts.

## 2. The pieces and what each is trusted with

| Piece | Run by | Trusted to | Not trusted to |
|---|---|---|---|
| **EBP server** (the `ebp` program, with barkd inside the same container, behind Caddy) | The owner, on a server | Hold the till; match payments to orders; send the till to the payout address | Nothing outside its own rules: payout address checks run again at the moment of sending |
| **The owner** (browser, phone, recovery words) | The owner | Everything about the payout path | Being perfect: wrong address, lost words, phishing are the likeliest real losses |
| **The shop** (WordPress, WooCommerce, the EBP plugin) | The owner, often on shared hosting | Create and read payment requests for its own orders | Moving money, changing the payout address, signing in. See [SHOP_COMPROMISE.md](SHOP_COMPROMISE.md) |
| **The customer** | Anyone | Paying | Anything else |
| **The Ark server** (`ark.second.tech` on real money) | Second | Being online for fast payments and coin renewals; Bark's own security assumptions | Not assumed honest forever: the emergency withdrawal exists for when it is unavailable |
| **The host company** (DigitalOcean and similar) | A company | Running the machine | It can see the disk: the till, the database, the `.env` file ([OTHER_HOSTS.md](../OTHER_HOSTS.md)) |
| **GitHub, the release workflow, Sigstore** | GitHub, the project | Building and signing releases; telling the server a newer release exists | The update is only applied after a signature and commit check (section 6) |
| **Outside websites the server calls** | Third parties | Price quotes (five public sites); update check (GitHub API); phone alerts (ntfy.sh, or the owner's own ntfy server); the server's own IP (ipify.org, ifconfig.me, only when `start.sh` runs) | Any of their answers deciding money (a price needs two sources to agree; an alert carries no amounts) |

What the server sends out, and to whom, is deliberately short. There is no analytics, no error
reporting and no phone-home beyond the lines above.

## 3. Who might attack, and what they would want

| # | Attacker | Wants |
|---|---|---|
| A | **Anyone on the internet** (no account, no key) | Break in through the public surface: checkout pages, `/api/v1/health`, the sign-in page, `/setup` before setup is done |
| B | **A customer** | Free goods; make a payment count twice; confuse the server about which order was paid; pay late or short and still get the goods |
| C | **A hacked shop** (WordPress, PHP or a plugin taken over) | Money, free goods, the owner's customers sent to an attacker's address |
| D | **A thief of the owner's sign-in** (stolen session, guessed or reused password, phishing, malware on the owner's device) | Change the payout address, start an emergency withdrawal, read the 12 words |
| E | **Whoever controls the server** (a hacked server, a bad host, a stolen disk or backup file) | The till; the keys; redirect payouts; show customers its own address |
| F | **Supply chain** (a poisoned dependency, a stolen maintainer account or signing identity, a tampered release or script, a bad update) | Run code on the owner's server; sign something that is not this project's build |
| G | **The Ark server or its operator** | Stop payments, freeze or take back expired coins, mislead the wallet about its balance |
| H | **A network attacker** between any two pieces | Read or change payments, notices or the admin session |
| I | **The owner's own mistakes** | (Not an attacker; the largest realistic source of loss) wrong payout address, no backup, lost 12 words, a wallet app that never renews Ark coins |

## 4. What stops each one today

**A, anyone on the internet.**
Checkout pages are rate-limited ([REVIEWING.md](REVIEWING.md)). The sign-in password has a brake:
5 wrong tries a minute and 30 an hour per device, 20 a minute for everyone not signed in
(`ratelimit::limit_failed_tries`); a test fails the build if a route that checks the password is
outside the braked group (`tests/password_brake_guard.rs`). The admin password must be 16
characters or more and not on a small block list (`admin_auth.rs`, `weak_password.rs`). Setup
needs a one-time setup code and refuses plain http away from localhost. The pages carry a
Content-Security-Policy with no inline code, and no route accepts an upload
([TECHNICAL.md](TECHNICAL.md), "Security notes"). The container is read-only, drops Linux
powers and cannot gain more (`docker-compose.yml`); EBP's own port is bound to the server's local
address, and Caddy is the only thing facing the internet.
*Left:* the code itself. This is what the independent review is for.

**B, a customer.**
Payments are matched by the request's own Ark address or Lightning invoice, never by amount, and
the server will not give two open requests the same address (`invoice::ark_address_in_use`).
Short payments become "underpaid"; a top-up is accepted only inside 15 minutes of the first part
(`TOPUP_WINDOW_SECS`); a payment after the deadline completes the order only if it covers the
whole amount on an instant rail within 3 hours (`late_full_payment_ok`); anything else lands
under **Alerts** with a reason instead of being dropped. Payments are final and there are no
refunds, so there is no refund path to abuse. A price is fixed in sats when the request is made.
The plugin trusts the server's answer, not the notice (see "Incoming payments" in
[REVIEWING.md](REVIEWING.md)). Property tests exercise these rules with random inputs
(`src/money_properties.rs`).
*Left:* the rules are intricate. Part payments, late payments and the 24-hour invoices from the
Invoices tab are the newest and least-used.

**C, a hacked shop.**
Written out in [SHOP_COMPROMISE.md](SHOP_COMPROMISE.md). In short: it cannot move money, change
the payout address, sign in or reach the EBP server (if EBP is on its own server, which the guides
require), and its key is limited in size and rate. It *can* show customers a fake payment page, and
that is the one case EBP cannot prevent; the owner's own-wallet check is what catches it.
*Left:* the fake-payment-page attack (planned: a customer-side address check); free goods.

**D, a thief of the owner's sign-in.**
A session cookie is not enough for the risky actions: changing the payout address, an emergency
withdrawal and turning risky settings on also need the admin password and the authenticator code
or a passkey (`check_second_step`); every change needs the CSRF header. A payout-address change
waits 24 hours (`EBP_PAYOUT_CHANGE_DELAY_SECS`, server setting, never taken from a request; on a real-money server never shorter than 24 hours, a shorter value is ignored), queues a
phone notice and can be cancelled. The 12 recovery words are shown for 60 seconds, never kept
by the page or the server, and the owner must prove they saved them (checked by the server).
Two-step sign-in secrets and passkeys are left out of backups, so the backup password alone cannot
undo the second step (`backup.rs`).
*Left:* malware on the owner's device can read words while they are shown; a stolen password and
authenticator together; a phone alert is opt-in.

**E, whoever controls the server.**
This is a case we limit rather than prevent. The server keeps almost nothing: once the till reaches
a minimum (1,500 sats to an Ark address, 50,000 to an on-chain one) all of it is sent on, so a
thief of the server gets what is in the till at that moment, plus fee money if the emergency
withdrawal is on. Every automatic send checks the payout address again (checksum, form, network
and Ark server: `payout::check`, `payout::ark_address_on_server`). The owner's money beyond the till
is in a wallet the server never touches. API keys are stored as SHA-256 hashes; webhook secrets are
encrypted with a key kept apart from the database when `EBP_KEY_ENCRYPTION_KEY` is set. Backups are
locked with the admin password (ChaCha20-Poly1305 with a PBKDF2-HMAC-SHA256 key,
600,000 rounds, `backup.rs`).
*Left, and said plainly:* someone with root can change the program, the payout address in the
database or the page customers see, and that looks like "money stopped arriving". Only the owner's
own-wallet check (weekly card, plugin warnings) catches it; these are tripwires, not proof.
Moving to the signed image and, later, independent rebuilds narrows what "the program" could be.

**F, supply chain.**
Releases are built by one workflow and signed with Sigstore (keyless). `update.sh` checks, with a
pinned `cosign`, that the image was signed by this repository's `release.yml` at the exact tag
asked for, that the files in the folder come from the commit the image was built from, that the
version never goes backwards, and then asks the owner to type yes (`scripts/update.sh`). The Home
tab update goes through a small root helper (`scripts/update-helper.sh`): EBP, which runs as an
ordinary user, can only drop a request file into one folder, and the helper accepts only a version
number, a digest and an id that match strict patterns, then runs the same `update.sh`. Nothing
updates by itself. The `ebp` binary and the download can be rebuilt byte for byte
([REPRODUCIBLE_BUILDS.md](REPRODUCIBLE_BUILDS.md)); dependencies are pinned by `Cargo.lock`, audited
for known vulnerabilities in CI (`cargo audit`), and `cargo deny` checks where crates come from and bans some (`deny.toml`).
*Left:* the single point of trust is the GitHub account and the release workflow; the signature
proves "this project's workflow built it", not that a named person vouches for it. Planned (0.5): an
outside rebuild and a maintainer-held signing key. The update check and the installer talk to
GitHub and Sigstore over https.

**G, the Ark server.**
The till is small and swept often, so little sits there. The emergency withdrawal can move money
without the Ark server's help (opt-in; tried once on real money). Ark coins expire and must be
renewed: the server renews its own; coins sent to the owner's wallet keep their expiry, so the
wallet app has to renew them. Payout addresses on a different Ark server than the wallet's are
refused.
*Left:* we depend on Bark and on Second's server being honest and online (see section 5). A fast
payment is only as safe as that server; we state it in [KNOWN_ISSUES.md](../KNOWN_ISSUES.md).

**H, a network attacker.**
Customers and the owner reach the server over https (Caddy's automatic certificates; setup refuses plain
http away from localhost; the session cookie uses the `__Host-` form on https). Payment notices
to the shop are signed (HMAC with a timestamp, refused if the two clocks differ by more than five
minutes) and only a nudge. The server refuses to send notices to a private address and checks
again when it connects, so a changed DNS answer cannot aim it at the server's own network
(`webhook.rs`). Outside price quotes and the update check are https.
*Left:* a shop connected over plain http (allowed, https recommended) can be read or changed on the way; the
notice is still only a nudge. Invoices sent by email or chat can be swapped by whoever controls
that account: EBP says so under every invoice.

**I, the owner's mistakes.**
The setup quiz, a 24-hour wait on payout changes, checks on the address's network and Ark
server, a 12-word restore drill ([RESTORE_DRILL.md](../RESTORE_DRILL.md)), a weekly check card, and
[IF_SOMETHING_LOOKS_WRONG.md](../IF_SOMETHING_LOOKS_WRONG.md). *Left:* nothing can check that the
owner controls the address they typed.

## 5. What we assume (not checked by us)

- **Bark and barkd are correct.** We pin barkd's API and compare it against its published spec
  (CI, "barkd API drift"), but we do not review Bark. A reviewer should look at how EBP calls it,
  not at Bark.
- **Second's Ark server is online most of the time and not malicious.** What happens if it is not
  is the emergency withdrawal and the 12 words, both only lightly tested on real money.
- **Standard cryptography is used correctly by the libraries we pick** (`ring`, ChaCha20-Poly1305,
  PBKDF2, HMAC-SHA256, WebAuthn ES256). We do not write our own, except the QR code maker, which
  is our own code.
- **The server's clock is right** (signed notices, Lightning expiry, the late-payment window).
- **The host's hypervisor is not hostile.** If it is, see attacker E.

## 6. Where to look first (our own ranking)

The reviewer chooses, but if time is short these are where a bug costs the most:

1. **Payout address handling:** `payout::check`, the payout change flow and settlement
   (`src/payout.rs`, `src/routes/payout.rs`, `src/wallet/settlement.rs`). Anything that lets an
   address reach a transfer without passing the checks.
2. **The crediting rules:** `watcher.rs` (which payment goes to which invoice, late and top-up
   rules), `invoice.rs`. Two ways a payment could count twice, or an unpaid order count as paid.
3. **Sign-in and risky actions:** `admin_auth.rs`, `routes/admin_session.rs`, `totp.rs`,
   `passkey.rs`, `routes/twofa.rs`. Anything that skips the password or second step.
4. **The root helper and the update scripts:** `scripts/update-helper.sh`, `scripts/update.sh`,
   `scripts/install-update-helper.sh`. The one place where a request written by the unprivileged
   server leads to a command run as root. (The 0.3.4 release candidate adds a second root helper
   that applies address changes; it is not in `main` yet.)
5. **The outgoing webhook guard:** `webhook.rs` (private addresses, DNS changes between check and use).
6. **Backups and secrets:** `backup.rs`, `secrets.rs`, `aead.rs`. What a backup file reveals and
   what a restore trusts.
7. **The WooCommerce plugin:** `integrations/` (signature check, trust of the server's answer,
   hourly catch-up).

## 7. Out of scope, or accepted

See [KNOWN_ISSUES.md](../KNOWN_ISSUES.md). The main ones: real money is experimental and has not been
run long, at volume or with large amounts; there is no continuous wallet backup; tamper detection of
a bad server is manual; Lightning claims depend on wallet notifications; the price comes from free
public sites. Shopify is not built yet.

## 8. Keeping this page true

Update it in the same change when a new way in or out appears: a new route that takes a request
from outside, a new root-run script, a new outside website the server calls, a new thing a backup
holds, or a new kind of key. The review at 0.5 should leave this page better than it found it.
