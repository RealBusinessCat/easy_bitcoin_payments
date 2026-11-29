//! Machine-checked proofs of the crediting rule (`src/credit_rule.rs`).
//!
//! Run by the Kani model checker (`.github/workflows/kani.yml`), never by `cargo build`:
//!
//!     kani proofs/kani_credit_rule.rs
//!
//! Kani does not try examples. It checks each statement below for EVERY possible value of
//! the numbers (all 2^64 of each), so a rule that fails for one odd input is found. The file
//! it checks, `src/credit_rule.rs`, is the very file the server compiles.
//!
//! Where a statement needs a real invoice, it assumes only what the server already
//! guarantees: the amount due is above zero and sats received are never negative.

#[path = "../src/credit_rule.rs"]
mod credit_rule;

use credit_rule::*;

/// Any one of the six statuses.
fn any_status() -> Status {
    let i: usize = kani::any();
    kani::assume(i < Status::ALL.len());
    Status::ALL[i]
}

#[kani::proof]
fn the_status_follows_the_arithmetic() {
    let total: i64 = kani::any();
    let due: i64 = kani::any();
    let s = status_after_payment(total, due);
    assert!((s == Status::Paid) == (total == due));
    assert!((s == Status::Overpaid) == (total > due));
    assert!((s == Status::Underpaid) == (total < due));
}

#[kani::proof]
fn a_settled_or_cancelled_invoice_never_changes_status() {
    let from = any_status();
    let to = any_status();
    if matches!(from, Status::Paid | Status::Overpaid | Status::Cancelled) {
        assert!(!from.can_transition_to(to));
    }
}

#[kani::proof]
fn nothing_ever_goes_back_to_pending_and_only_open_invoices_expire() {
    let from = any_status();
    assert!(!from.can_transition_to(Status::Pending));
    assert!(from.can_transition_to(Status::Expired) == from.is_open());
}

#[kani::proof]
fn an_expired_invoice_can_only_be_completed() {
    let to = any_status();
    assert!(Status::Expired.can_transition_to(to) == matches!(to, Status::Paid | Status::Overpaid));
}

#[kani::proof]
fn a_settled_or_cancelled_invoice_takes_no_payment() {
    let status = any_status();
    let (due, paid, expires, amount, seen): (i64, i64, i64, i64, i64) = (
        kani::any(),
        kani::any(),
        kani::any(),
        kani::any(),
        kani::any(),
    );
    let onchain: bool = kani::any();
    if matches!(status, Status::Paid | Status::Overpaid | Status::Cancelled) {
        assert!(admit(status, due, paid, expires, onchain, amount, seen) == Admit::No);
    }
}

#[kani::proof]
fn only_a_full_instant_payment_inside_the_window_revives_an_expired_invoice() {
    let (due, paid, expires, amount, seen): (i64, i64, i64, i64, i64) = (
        kani::any(),
        kani::any(),
        kani::any(),
        kani::any(),
        kani::any(),
    );
    let onchain: bool = kani::any();
    let a = admit(Status::Expired, due, paid, expires, onchain, amount, seen);
    // An expired invoice is never treated as open.
    assert!(a != Admit::Open);
    if a == Admit::Late {
        assert!(!onchain);
        assert!(seen <= expires.saturating_add(LATE_FULL_PAYMENT_SECS));
        assert!(paid.saturating_add(amount) >= due);
    }
    // And the other way round: a payment that meets all three conditions does revive it.
    if !onchain
        && seen <= expires.saturating_add(LATE_FULL_PAYMENT_SECS)
        && paid.saturating_add(amount) >= due
    {
        assert!(a == Admit::Late);
    }
}

#[kani::proof]
fn counting_a_payment_adds_exactly_its_amount() {
    let status = any_status();
    let paid: i64 = kani::any();
    let due: i64 = kani::any();
    let amount: i64 = kani::any();
    kani::assume(paid >= 0 && due > 0 && amount > 0);
    match apply(status, paid, due, amount) {
        // The only way to fail on a real payment is a total too big for the number.
        Applied::Overflow => assert!(paid.checked_add(amount).is_none()),
        Applied::Illegal(next) => assert!(!status.can_transition_to(next)),
        Applied::Done { paid_total, next } => {
            // Exactly what was added, no wrap-around, and the total went up.
            assert!(paid_total == paid + amount);
            assert!(paid_total > paid);
            // The status is the one the total implies, and the change is allowed.
            assert!(next == status_after_payment(paid_total, due));
            assert!(status.can_transition_to(next));
            // A part payment never completes the invoice.
            if paid_total < due {
                assert!(next == Status::Underpaid);
            }
            // Only the full amount, or more, settles it.
            assert!(next.can_transition_to(Status::Pending) == false);
            assert!(matches!(next, Status::Paid | Status::Overpaid) == (paid_total >= due));
        }
    }
}

#[kani::proof]
fn an_invoice_that_takes_a_payment_can_count_it() {
    let status = any_status();
    let (paid, due, expires, amount, seen): (i64, i64, i64, i64, i64) = (
        kani::any(),
        kani::any(),
        kani::any(),
        kani::any(),
        kani::any(),
    );
    let onchain: bool = kani::any();
    kani::assume(paid >= 0 && due > 0 && amount > 0);
    if admit(status, due, paid, expires, onchain, amount, seen) != Admit::No {
        // Admitted means counting never hits a status change the table forbids.
        assert!(!matches!(
            apply(status, paid, due, amount),
            Applied::Illegal(_)
        ));
    }
}
