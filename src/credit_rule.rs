//! The rule that decides whether a payment is credited to an invoice, and what the
//! invoice becomes, written as plain arithmetic on plain numbers.
//!
//! This file has NO dependencies on purpose. The Kani prover (`proofs/kani_credit_rule.rs`,
//! run by `.github/workflows/kani.yml`) reads this exact file and checks the rules for
//! EVERY possible input, not a sample. The server uses these same functions
//! (`invoice::record_payment`, `models::InvoiceStatus`), so what is proved is what runs.
//!
//! What the proofs cover, and what they do not:
//! - Covered: the arithmetic (a payment adds exactly its amount, nothing wraps, the total
//!   never goes down), which statuses can take money, when a late payment may still
//!   complete an invoice, and which status changes are possible at all.
//! - Not covered here: that the SAME coin is not counted twice and that a coin lands on the
//!   invoice whose address it was sent to. Those rest on the database (a unique index on
//!   the coin's id) and on the address lookup, and are checked by the simulator
//!   (`watcher/simulation.rs`) and the property tests (`money_properties.rs`).

/// Where an invoice stands. `models::InvoiceStatus` converts to and from this one-to-one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Pending,
    Paid,
    Underpaid,
    Overpaid,
    Expired,
    Cancelled,
}

impl Status {
    /// Every status, for tests and proofs that walk through all of them.
    pub const ALL: [Status; 6] = [
        Status::Pending,
        Status::Paid,
        Status::Underpaid,
        Status::Overpaid,
        Status::Expired,
        Status::Cancelled,
    ];

    /// May an invoice in this status move to `next`? The only table of allowed changes.
    pub fn can_transition_to(self, next: Status) -> bool {
        use Status::*;
        matches!(
            (self, next),
            (Pending, Paid)
                | (Pending, Underpaid)
                | (Pending, Overpaid)
                | (Pending, Expired)
                | (Pending, Cancelled)
                | (Underpaid, Paid)
                | (Underpaid, Overpaid)
                | (Underpaid, Underpaid)
                | (Underpaid, Expired)
                // A full Ark/Lightning payment inside the late window.
                | (Expired, Paid)
                | (Expired, Overpaid)
        )
    }

    /// Does this status take payments in the ordinary way?
    pub fn is_open(self) -> bool {
        matches!(self, Status::Pending | Status::Underpaid)
    }
}

/// How long past its deadline an Ark or Lightning payment that covers the whole invoice
/// still completes it (3 hours). See `invoice::LATE_FULL_PAYMENT_SECS`.
pub const LATE_FULL_PAYMENT_SECS: i64 = 3 * 60 * 60;

/// Status implied by the total received so far.
pub fn status_after_payment(paid_total: i64, amount_due: i64) -> Status {
    if paid_total > amount_due {
        Status::Overpaid
    } else if paid_total == amount_due {
        Status::Paid
    } else {
        Status::Underpaid
    }
}

/// May a payment of `credited` sats seen at `detected_at` still complete an invoice after
/// its deadline? Only a payment that brings the total to the full amount, on an instant
/// rail (not on-chain), inside the late window.
pub fn late_full_payment_ok(
    expires_at: i64,
    paid_sats: i64,
    amount_sats: i64,
    onchain: bool,
    credited: i64,
    detected_at: i64,
) -> bool {
    !onchain
        && detected_at <= expires_at.saturating_add(LATE_FULL_PAYMENT_SECS)
        && paid_sats.saturating_add(credited) >= amount_sats
}

/// Can an invoice in this state take this payment at all?
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admit {
    /// No: the payment is not counted on this invoice.
    No,
    /// Yes, in the ordinary way (the invoice is open).
    Open,
    /// Yes, as a late full payment that revives an expired invoice.
    Late,
}

/// The first question for a payment: does this invoice take it? A settled or cancelled
/// invoice never does; an expired one only for a late full payment.
pub fn admit(
    status: Status,
    amount_due: i64,
    paid_sats: i64,
    expires_at: i64,
    onchain: bool,
    amount: i64,
    detected_at: i64,
) -> Admit {
    if status == Status::Expired
        && late_full_payment_ok(
            expires_at,
            paid_sats,
            amount_due,
            onchain,
            amount,
            detected_at,
        )
    {
        Admit::Late
    } else if status.is_open() {
        Admit::Open
    } else {
        Admit::No
    }
}

/// What counting an admitted payment does to the invoice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applied {
    /// The total would not fit in a number: nothing is counted.
    Overflow,
    /// The change of status is not allowed (carries the status it would have become).
    Illegal(Status),
    /// Counted: the new total and the new status.
    Done { paid_total: i64, next: Status },
}

/// The second question: add `amount` to what was received and work out the new status.
pub fn apply(status: Status, paid_sats: i64, amount_due: i64, amount: i64) -> Applied {
    let Some(paid_total) = paid_sats.checked_add(amount) else {
        return Applied::Overflow;
    };
    let next = status_after_payment(paid_total, amount_due);
    if !status.can_transition_to(next) {
        return Applied::Illegal(next);
    }
    Applied::Done { paid_total, next }
}

#[cfg(test)]
mod tests {
    //! The same statements the prover checks for every input, run here over the edges and
    //! a spread of values, so a normal `cargo test` also catches a broken rule.
    use super::*;

    const NUMS: [i64; 9] = [
        0,
        1,
        2,
        999,
        1_000,
        2_100_000_000_000_000,
        i64::MAX - 1,
        i64::MAX,
        7,
    ];
    const TIMES: [i64; 6] = [0, 1, 1_000, LATE_FULL_PAYMENT_SECS, i64::MAX - 5, i64::MAX];

    #[test]
    fn the_status_follows_the_arithmetic() {
        for &total in &NUMS {
            for &due in &NUMS {
                let s = status_after_payment(total, due);
                assert_eq!(s == Status::Paid, total == due);
                assert_eq!(s == Status::Overpaid, total > due);
                assert_eq!(s == Status::Underpaid, total < due);
            }
        }
    }

    #[test]
    fn settled_and_cancelled_invoices_take_nothing_and_never_go_back() {
        for &from in &[Status::Paid, Status::Overpaid, Status::Cancelled] {
            for &to in &Status::ALL {
                assert!(!from.can_transition_to(to), "{from:?} -> {to:?}");
            }
        }
        for &from in &Status::ALL {
            assert!(
                !from.can_transition_to(Status::Pending),
                "{from:?} -> Pending"
            );
        }
        // Only an open invoice can expire.
        for &from in &Status::ALL {
            assert_eq!(
                from.can_transition_to(Status::Expired),
                from.is_open(),
                "{from:?} -> Expired"
            );
        }
        // An expired invoice can only be completed.
        for &to in &Status::ALL {
            assert_eq!(
                Status::Expired.can_transition_to(to),
                matches!(to, Status::Paid | Status::Overpaid),
                "Expired -> {to:?}"
            );
        }
    }

    #[test]
    fn who_is_admitted_and_when() {
        for &status in &Status::ALL {
            for &due in &NUMS {
                for &paid in &NUMS {
                    for &exp in &TIMES {
                        for &onchain in &[false, true] {
                            for &amount in &NUMS {
                                for &seen in &TIMES {
                                    let a = admit(status, due, paid, exp, onchain, amount, seen);
                                    let ctx = format!(
                                        "{status:?} due {due} paid {paid} exp {exp} onchain {onchain} amount {amount} seen {seen}"
                                    );
                                    if matches!(
                                        status,
                                        Status::Paid | Status::Overpaid | Status::Cancelled
                                    ) {
                                        assert_eq!(a, Admit::No, "{ctx}");
                                    }
                                    if status.is_open() {
                                        assert_eq!(a, Admit::Open, "{ctx}");
                                    }
                                    if status == Status::Expired {
                                        assert_ne!(a, Admit::Open, "{ctx}");
                                        let ok = !onchain
                                            && seen <= exp.saturating_add(LATE_FULL_PAYMENT_SECS)
                                            && paid.saturating_add(amount) >= due;
                                        assert_eq!(a == Admit::Late, ok, "{ctx}");
                                    }
                                    if a == Admit::Late {
                                        assert!(!onchain, "{ctx}");
                                        assert!(paid.saturating_add(amount) >= due, "{ctx}");
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn counting_a_payment_adds_exactly_its_amount_and_never_wraps() {
        for &status in &Status::ALL {
            for &paid in &NUMS {
                for &due in &NUMS {
                    for &amount in &NUMS {
                        match apply(status, paid, due, amount) {
                            Applied::Overflow => {
                                assert!(paid.checked_add(amount).is_none());
                            }
                            Applied::Illegal(next) => {
                                assert!(paid.checked_add(amount).is_some());
                                assert!(!status.can_transition_to(next));
                            }
                            Applied::Done { paid_total, next } => {
                                assert_eq!(Some(paid_total), paid.checked_add(amount));
                                assert!(paid_total >= paid);
                                if amount > 0 {
                                    assert!(paid_total > paid);
                                }
                                assert_eq!(next, status_after_payment(paid_total, due));
                                assert!(status.can_transition_to(next));
                                if paid_total < due {
                                    assert_eq!(next, Status::Underpaid);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn an_admitted_payment_on_a_real_invoice_always_counts() {
        // A real invoice: positive amount due, nothing negative. If the invoice admits the
        // payment, counting it either works or fails only because the number is too big.
        for &status in &Status::ALL {
            for &due in NUMS.iter().filter(|n| **n > 0) {
                for &paid in &NUMS {
                    for &amount in NUMS.iter().filter(|n| **n > 0) {
                        for &seen in &TIMES {
                            let a = admit(status, due, paid, 1_000, false, amount, seen);
                            if a != Admit::No {
                                assert!(
                                    !matches!(
                                        apply(status, paid, due, amount),
                                        Applied::Illegal(_)
                                    ),
                                    "{status:?} due {due} paid {paid} amount {amount}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}
