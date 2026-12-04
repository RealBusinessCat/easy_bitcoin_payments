# Invoice drill: what the automatic checks already cover

For [INVOICE_DRILL.md](INVOICE_DRILL.md), the real-money checks the v0.4 roadmap asks for. This page
says which rows CI already proves on every change, so the owner's real-money time goes only to what
a test cannot show: real wallets, real fees, real phones, the real Ark server.

An invoice from the Invoices tab is an ordinary row in `invoices` with `source = 'manual'`
(`src/manual_invoice.rs`). Every rule that counts money (counted once, part payments, the top-up
window, the 3-hour late window, cancelled invoices) is the same code as for shop orders, and is
machine-checked in `src/credit_rule.rs` (Kani, `proofs/`). So a shop-order test of one of those
rules covers Invoices-tab invoices too.

Kinds of test: **Rust** (`cargo test`, unit and watcher tests), **API** (`tests/api_flows.rs`, the
real server over HTTP), **Browser** (`tests/e2e/invoices_tab.py`, the real page with mocked answers),
**Full stack** (`tests/e2e/run_e2e.py`, the real server with a fake wallet).

| Row | Covered by | Still needs real money or a phone |
|---|---|---|
| 1.1 make an invoice | API `the_invoices_tab_is_owner_only_off_by_default_and_numbers_invoices`; Rust `an_invoice_is_open_for_a_day` | |
| 1.2 the message text | Browser "makes an invoice: text without the customer name, picture, warning, copy" | Your shop name and time zone on a real phone |
| 1.3 Lightning expiry | Rust `lightning_expiry_is_read_from_the_invoice`, `crafted_lightning_invoices_are_read_exactly` | **Yes:** a real wallet reading the real invoice |
| 1.4 copy, share, picture | Browser (copy, picture decoded: no customer name or note) | **Yes:** Share and Save picture on a phone |
| 1.5 two wallets scan the QR codes | QR maker checked with OpenCV and a browser render | **Yes:** two real wallets (never done yet) |
| 1.6 "Send this privately." | Browser | |
| 2.1 paid by Lightning, receipt, alert | Rust `a_lightning_payment_of_our_own_invoice_pays_the_order_in_full`, `a_paid_invoice_from_the_invoices_tab_notifies_the_phone_once`; Browser receipt case | **Yes:** a real Lightning payment and its fee; the alert on the phone |
| 2.2 paid by Ark, amount typed | Rust `tick_applies_matching_payment`; Full stack "ark payment" | **Yes:** a real Ark wallet |
| 2.3 balance on Home | | **Yes:** real balance |
| 3.1 part paid | Rust `an_underpaid_invoice_is_still_the_open_one_for_its_order`; Browser part-paid row | |
| 3.2 rest within 15 minutes | Rust `topup_completes_an_underpaid_invoice`, `a_top_up_five_minutes_after_the_first_payment_is_counted` | |
| 3.3 rest after 16 minutes | Rust `topup_window_closes_after_the_first_partial_payment`, `a_top_up_written_down_as_too_late_is_never_also_counted_after_expiry` | |
| 3.4 part paid, left | Rust as 3.1 | |
| 4.1 cancel | Rust `cancel_pending_invoice`, `cannot_cancel_twice`; API (cancel) | |
| 4.2 paid after cancelling | Rust `cancelled_invoice_is_never_revived`, **new** `a_payment_to_a_cancelled_invoice_is_written_down_against_it_and_not_counted`; Browser **new** "money after cancelling and a second payment show on the invoice with their own words" | |
| 4.3 mark handled | Browser "late money can be marked handled from the invoice"; Rust `late_and_counted_payments_show_on_the_invoice` | |
| 5.1 paid twice | Rust **new** `an_invoice_paid_twice_on_time_counts_the_first_and_writes_down_the_second`, `fuzz_payment_streams_are_counted_once_and_only_to_their_own_invoice`; Browser **new** (Paid again) | |
| 6.1 to 6.4 numbers | Rust `a_number_points_to_one_invoice_only`, `default_number_counts_up_and_skips_labels`; API (used number in any case refused) | |
| 6.5 lengths | Rust `labels_are_trimmed_and_checked`, `notes_are_trimmed_and_checked`; API `invoice_inputs_are_bounded_and_unmatched_list_paginates` | |
| 6.6 search, 6.7 name suggestions | API (list and search); Rust `labels_are_read_back_for_the_export_and_suggestions` | |
| 7.1 invoice in dollars | API `a_sats_invoice_keeps_the_days_usd_price_for_the_bookkeeping_files` (priced in euros); Browser "an invoice made in euros shows euros by the sats" | **Yes:** the sats against a price you look up, and paying it |
| 7.2 asks before a large amount | Browser "asks before an unusually large amount"; Rust `the_whole_money_supply_is_the_largest_invoice` | |
| 7.3 paused | API **new** `the_invoices_tab_makes_no_invoice_while_payments_are_paused` | |
| 7.4 tab turned off, payment still counts | Rust **new** `an_invoice_still_counts_its_payment_after_the_invoices_tab_is_turned_off`; API (turned off: no new invoices, list still reads) | |
| 8.1 to 8.3 the spreadsheets | API (column order of both files); Rust `cells_are_quoted_and_formulas_are_defused` | Opening it in your own spreadsheet app |
| 8.4 money matches to the sat | Rust fuzz and simulator (every sat on an invoice or the owner's list) | **Yes:** against your real wallets |
| 9.1 restart | Full stack "restart" (same rows for shop and Invoices-tab invoices) | |
| 10a full payment within 3 hours late | Rust `a_full_payment_within_the_late_window_completes_an_invoice_from_the_invoices_tab` | **Yes, once:** a real Ark payment after a real deadline |
| 10b after 3 hours | Rust `payment_to_an_expired_invoice_is_recorded_as_unmatched_once`, `a_late_payment_for_an_invoice_from_the_invoices_tab_notifies_once`; Browser "Expired and Paid late" | |
| 10c part paid then expired, bill the rest | Browser "bills the rest of a part payment by filling the form"; Rust `part_payment_after_expiry_is_still_parked` | |
| 10d Lightning wallet and an expired invoice | | **Yes:** what a real wallet does |
| 11 fresh Lightning invoice (play money) | Rust **new** `a_fresh_lightning_invoice_is_offered_only_ten_minutes_after_the_old_one_ran_out`; Browser "a run-out Lightning invoice leaves Ark only and offers a fresh one" | Paying the fresh one on signet |

## The short real-money list

What is left for the owner, all doable from a phone with small amounts:

1. Make one invoice; open its text and picture on the phone; scan both QR codes with two different wallets (1.2 to 1.5).
2. Pay one by Lightning and one by Ark (2.1, 2.2); see the green-check alert and the balance (2.3).
3. Make one in dollars and pay it (7.1).
4. One part payment, then the rest (3.1, 3.2). One payment to a cancelled invoice (4.2). One paid twice (5.1).
5. Download the invoices file and check it against your wallets, to the sat (8.4).
6. Day 2: one full Ark payment within 3 hours after a deadline (10a), and try an expired Lightning invoice in your wallet (10d).

Rows 4 to 7, 9, 10b, 10c and 11 are proved by CI on every change and need not be repeated by hand,
unless a release touches their code.
