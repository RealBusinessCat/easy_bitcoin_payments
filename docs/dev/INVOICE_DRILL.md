# Invoice drill: the real-money checks for 0.4

The Invoices tab is built and was paid once by Lightning and once by Ark on real money (24
November 2026). The 0.4 gate in the [roadmap](../ROADMAP.md) needs the rest: every way an invoice
can end, each seen on real money, and the numbers matching your own wallet. This sheet is that
list, in order. The design is in [INVOICES.md](INVOICES.md).

**Where:** the real-money server (`EBP_MODE=live`) for everything except step 11 (play money
only). **How long:** about 75 minutes on day 1, then about 15 minutes on day 2 (plus a wait of a
few hours for step 10b). **Cost:** about 25,000 sats at most (plus fees). You are paying yourself: it all ends
up at your payout address, less network and Ark fees. Use small amounts only.

**What you need**
- [ ] A server on the release being tested (Home shows the version), with Invoices turned on
      (Settings, **Invoices (in testing)**, **Turn invoices on**; the tab appears at the bottom).
- [ ] **An Ark wallet** (Noah on Android, Arké on iPhone) set to `ark.second.tech`, holding a few
      thousand sats, to pay with.
- [ ] **A Lightning wallet** with a few thousand sats, and a second phone or a computer to scan QR codes on.
- [ ] A spreadsheet app (Excel, Numbers, Sheets). A note app for the result table at the end.
- [ ] Phone alerts turned on, if you use them (steps 2, 3 and 4).
- [ ] Before you start, write down: the balance on Home, your Ark wallet and your Lightning wallet balances, and the number under Home's "Payments that need you".

**Rules for this drill**
- Every invoice below is **2,000 sats** unless it says otherwise. Give each a customer name like
  `Drill A` so you can find it.
- **Never paste** a Lightning invoice, an Ark or Bitcoin address, the setup code, API keys or the
  12 words into a report or on GitHub. They came from real testing, so treat them like personal
  details. Say "the invoice" and describe what you saw.
- For any FAIL: write down the invoice number, the status and pills shown, and the exact words on
  the screen. Do not try to "fix" money by hand; read
  [IF_SOMETHING_LOOKS_WRONG.md](../IF_SOMETHING_LOOKS_WRONG.md) first.
- **Copy before it closes.** A page only shows an invoice's text and address while the invoice is
  open. Before you cancel, pay twice or let a deadline pass, press **Copy text** and keep it in a
  private note. Delete the note when the drill is done.
- Invoices are named by customer (`Drill A`, `Drill B`...) because their numbers depend on what you
  made before.
- The page checks an open invoice every 15 seconds. "Paid" should appear by itself within a minute or
  two of the wallet's own confirmation; Lightning can take longer (it needs the wallet to notice).

## 1. Make an invoice and send it

| # | Do | Expect |
|---|----|--------|
| 1.1 | Invoices tab. Leave the number as the page filled it in (one more than your highest number so far, or `1`). Customer `Drill A`, note `drill 1`, **2,000** sats, **Make the invoice** | The invoice opens: pill **Open**, "Open until" about 24 hours from now, a Lightning invoice and an Ark address, and "Ark payers type this amount in themselves: 2,000 sats" |
| 1.2 | Read the message text | It names your shop, the invoice number and the note; says the Lightning invoice "works until" an exact date and time with your time zone (and UTC unless your phone is on UTC); says the Ark address works until the end time; names the Ark server `ark.second.tech`; has the line `AMOUNT: 2,000 sats`. **The customer name is not in it** |
| 1.3 | In your Lightning wallet, paste the Lightning invoice but **do not pay**. Look at its expiry | Within a few minutes of the time in the message (the wallet may show it in its own time zone) |
| 1.4 | Press **Copy text**, **Share** (phones), **Copy picture** and **Save picture**; paste or open the results | Each works. The picture holds the shop name, the amount, the invoice number and two QR codes, **and no customer name or note** |
| 1.5 | Scan the **Lightning** QR with a wallet, then the **Ark** QR with a different wallet or app | Both wallets read them (the QR maker is our own code and has not been tried in two wallets yet: write down which wallets) |
| 1.6 | Under the picture, find the warning | **Send this privately.** is shown every time |

## 2. Paid by Lightning, then by Ark

| # | Do | Expect |
|---|----|--------|
| 2.1 | Pay `Drill A` from your Lightning wallet. The wallet asks slightly more than 2,000 (the Ark server's fee, named in the text) | Pill **Paid** (not "a little extra"), the paid time shows, a **Receipt** section appears. The receipt has no customer name and no addresses. A phone alert says an invoice was paid, with no amount, number or name |
| 2.2 | Make `Drill B` (2,000). Pay it from your Ark wallet, **typing 2,000 yourself** | **Paid** |
| 2.3 | Open Home | Balance rose by about 4,000 sats less fees (or the money was already sent on to your payout address: the Transfers list says so) |

## 3. Part payments

| # | Do | Expect |
|---|----|--------|
| 3.1 | Make `Drill C` (2,000). Pay **1,000** by Ark | Pill **Part paid**; "Part paid: 1,000 of 2,000 sats so far" |
| 3.2 | Within 15 minutes, pay the **other 1,000** by Ark | **Paid** |
| 3.3 | Make `Drill D` (2,000). Pay **1,000** by Ark. **Wait 16 minutes.** Pay another **1,000** by Ark | The second payment is not counted: pills **Part paid** and **Paid late**, a line "1,000 sats arrived by Ark too late to count. It is in your wallet." It is listed under **Alerts** and in Home's "Payments that need you", and a phone alert says a late payment arrived |
| 3.4 | Make `Drill E` (2,000). Pay **1,000** by Ark and **leave it** (looked at on day 2, step 10c) | **Part paid** |

## 4. Cancelled, then paid

| # | Do | Expect |
|---|----|--------|
| 4.1 | Make `Drill F` (2,000). Press **Copy text** and keep it. Then **Cancel this invoice**; confirm | Pill **Cancelled** |
| 4.2 | From your Ark wallet, pay the Ark address you copied 2,000 anyway | The money reaches the wallet. The invoice shows **Cancelled** and **Paid after cancelling**, with "2,000 sats arrived by Ark after it was cancelled. It is in your wallet." It is **not** counted as paid. It is under Alerts, and a phone alert says a late payment arrived |
| 4.3 | On the invoice press **Mark handled** | The line says you marked it handled; it stays in "What happened"; the Alerts item is handled and Home's count drops |

## 5. Paid twice

| # | Do | Expect |
|---|----|--------|
| 5.1 | Make `Drill G` (2,000) and press **Copy text**. Pay 2,000 by Ark. Then pay 2,000 to the same address again | **Paid** and **Paid again**; the second 2,000 is under Alerts and on the invoice; only the first counted. Mark it handled |

## 6. Numbers and names

| # | Do | Expect |
|---|----|--------|
| 6.1 | Make a new invoice with the number of an existing invoice typed in | Refused: "That invoice number is already used by another invoice. Choose a different one." Nothing is made |
| 6.2 | Make an invoice numbered `INV-0007`. Then try another numbered `inv-0007` | The first is made; the second is refused the same way (capitals do not make a number different) |
| 6.3 | Make an invoice with the number `500` | Made. The next invoice's number is filled in as `501` (before you make it) |
| 6.4 | Make one with the number `INV-0008` | Made. The next number the page offers is still `501` (a text number does not disturb the counting) |
| 6.5 | Try a number with 41 characters, and a customer name with 101 | Each is refused with a plain message |
| 6.6 | Type `drill` in the search box, then a number, then part of a customer name in other case | The list narrows each time |
| 6.7 | Start a new invoice and type `Drill` in Customer | Earlier customer names are suggested |

## 7. Amounts and safety checks

| # | Do | Expect |
|---|----|--------|
| 7.1 | Make an invoice in dollars (or your currency): **1.50** | The page says it turns the amount into sats at today's price when you press the button. The invoice shows both amounts. Check the sats against a price you look up yourself (a percent or two is fine). Pay it by Ark or Lightning: **Paid** |
| 7.2 | Type **250,000** sats (or more than 10 times your largest invoice, if you made bigger ones earlier) and press **Make the invoice**. Choose **Go back and check** | The page asks "Make an invoice for 250,000 sats?" (the amount you typed) and says why (a large amount, or more than 10 times your largest). **Nothing is made** |
| 7.3 | Settings, **Pause new payments**: press it. Then try to make an invoice | Refused: "New payments are paused…". Turn payments back on and make one: works |
| 7.4 | Make `Drill I` (2,000) and press **Copy text**. Settings, turn **invoices off**; pay it | The tab disappears. The payment still arrives and counts (Payments tab). Turn invoices on again |

## 8. The spreadsheet

| # | Do | Expect |
|---|----|--------|
| 8.1 | Make an invoice with the customer name `=1+1` and, on another, `José "Pepe", Sons`. Open the **Invoices** tab, **Download all invoices (CSV)**, and open the file in a spreadsheet | One row per invoice, oldest first. The columns are `invoice_number, customer_name, created_at, paid_at, status, amount_sats, paid_sats, fiat_currency, fiat_amount, note, late_sats, late_at`. `=1+1` shows as text (not 2). The accent and the comma and quotes in the other name are intact |
| 8.2 | Compare each row with the app | Status, amounts, `paid_sats`, `late_sats` and the late time match the pills. `Drill C` is paid 2,000; `Drill D` has `late_sats` 1,000; `Drill F` has `late_sats` 2,000 and `paid_sats` 0 |
| 8.3 | Payments tab, **Download all payments (CSV)** | Has `invoice_number` and `customer_name` columns, filled for these invoices |
| 8.4 | Add up what the invoices say arrived (counted plus late) and compare it with what your own wallets received, less fees | The same, to the sat, for Ark; for Lightning the difference is the fee. **No sats are unexplained** |

## 9. Restart

| # | Do | Expect |
|---|----|--------|
| 9.1 | Make `Drill H`. On the server run `cd /opt/ebp && docker compose restart ebp`, wait for the page, open the invoice. Pay it by Ark | Same number, address and Lightning invoice as before; **Paid** after the restart |

## 10. Day 2: time passes

Make these three on day 1, right after step 9. Press **Copy text** on each and keep the text in
your private note (the page stops showing it once the invoice has closed), and write down each one's
**made at** time. Invoices are open for 24 hours, so the deadline is **made at + 24 h**. Also copy
the text of `Drill E` (3.4) if you did not already.

| Invoice | Made at (day 1) | Pay it |
|---|---|---|
| L1 (`Drill L1`) | | Day 2, between deadline + 5 minutes and deadline + 2 hours |
| L2 (`Drill L2`) | | Day 2, after deadline + 3 hours 10 minutes |
| L3 (`Drill L3`) | | Day 2, from your Lightning wallet, just after the deadline |
| `Drill E` (from 3.4) | | Look at it after its deadline; do not pay |

| # | Do | Expect |
|---|----|--------|
| 10a | Pay **L1** the full 2,000 by Ark, in its window. **Decision needed first, see below** | The code today: **Paid**, even though the 24 hours have passed (a full payment on Ark or Lightning that arrives within 3 hours after the deadline completes the invoice, the same rule as shop orders) |
| 10b | Pay **L2** the full 2,000 by Ark after the 3 hours | **Expired** and **Paid late**; "2,000 sats arrived by Ark after its 24 hours ran out. It is in your wallet."; under Alerts; one phone alert; **not** counted as paid; the CSV has `late_sats` 2,000 |
| 10c | Open `Drill E` (part paid 1,000, never finished) after its deadline | **Expired**, 1,000 counted; "What happened" ends with "Time to pay ran out"; a button **Make a new invoice for the 1,000 sats still owed**. Press it: the form is filled in (1,000, same customer, note starting "Rest of invoice"), and **nothing is made until you press Make the invoice** |
| 10d | From your Lightning wallet, try to pay the Lightning invoice you copied for `Drill L3`, just after its deadline | Most likely the wallet refuses it as expired: nothing moves, **PASS**. If it goes through, it must follow 10a (within 3 hours: Paid) or 10b (later: under Alerts). Write down what the wallet did |

**Decision needed (owner).** [INVOICES.md](INVOICES.md) and [KNOWN_ISSUES.md](../KNOWN_ISSUES.md)
say money that arrives after the 24 hours "is not counted toward the invoice automatically". The
code applies the shop-order rule to invoices too: a payment that covers the **whole** amount on Ark
or Lightning within 3 hours after the deadline still completes it (`late_full_payment_ok` in
`src/invoice.rs`, used by `src/watcher.rs`); only part payments, later payments and payments to
cancelled invoices go to Alerts. Step 10a shows which you get. Either change the docs to say "3
extra hours for a full payment", or change the rule for invoices to "never"; then fix this sheet.

## 11. Play money only: a fresh Lightning invoice

The **Make a fresh Lightning invoice** button appears only when the invoice is still open and its
Lightning invoice ran out at least 10 minutes ago. On the real-money Ark server the Lightning invoice
lasts the full 24 hours, so on real money the button **never appears** (if it ever does there,
test it there). Second's play-money server gave 3 hours on 15 November 2026, so use a signet server.

| # | Do | Expect |
|---|----|--------|
| 11.1 | Signet server: make an invoice. After its Lightning invoice has run out plus 10 minutes (about 3 hours 10 minutes), open it | The page says the Lightning invoice has run out and the Ark address still works. **Make a fresh Lightning invoice** is shown |
| 11.2 | Press it | A new Lightning invoice with a new end time; the **same Ark address**; the text and picture use the new one |
| 11.3 | Pay the fresh invoice | **Paid** |

## Result table

| Step | PASS / FAIL | Notes |
|------|-------------|-------|
| 1 (make and send) | | |
| 2 (Lightning, Ark) | | |
| 3 (part payments) | | |
| 4 (cancelled, paid) | | |
| 5 (paid twice) | | |
| 6 (numbers, names) | | |
| 7 (amounts, safety) | | |
| 8 (spreadsheet, money matches) | | |
| 9 (restart) | | |
| 10a to 10d (late) | | |
| 11 (fresh Lightning, signet) | | |

## What counts as done

- Every row PASS on real money, except step 11 on play money.
- Step 8.4 matches to the sat.
- Every FAIL is fixed (and the step run again) or written into
  [KNOWN_ISSUES.md](../KNOWN_ISSUES.md) with the owner's agreement.
- The decision after step 10 is made and the docs match the code.
- Then INVOICES.md drops "in testing", and the 0.4 gate's 30 days of real use start.
