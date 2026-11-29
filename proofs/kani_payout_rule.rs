//! Machine-checked proofs of the payout rules (`src/payout_rule.rs`).
//!
//! Run by the Kani model checker (`.github/workflows/kani.yml`), never by `cargo build`:
//!
//!     kani proofs/kani_payout_rule.rs
//!
//! Kani does not try examples. It checks each statement below for EVERY possible value of
//! the numbers (all 2^64 of each), so a rule that fails for one odd input is found. The file
//! it checks, `src/payout_rule.rs`, is the very file the server compiles.
//!
//! Where a statement needs real money, it assumes only what the server already guarantees:
//! sats the wallet holds and sats in locked coins are never negative.

#[path = "../src/payout_rule.rs"]
mod payout_rule;

use payout_rule::*;

/// Any check of the till: any numbers, any combination of the yes/no facts.
fn any_inputs() -> SweepInputs {
    SweepInputs {
        offchain: kani::any(),
        locked: kani::any(),
        unclear_send: kani::any(),
        update_paused: kani::any(),
        manual: kani::any(),
        min: kani::any(),
        ark: kani::any(),
    }
}

/// Any check of the till with real-money numbers (never negative).
fn real_inputs() -> SweepInputs {
    let i = any_inputs();
    kani::assume(i.offchain >= 0);
    kani::assume(i.locked >= 0);
    i
}

fn any_journal() -> Journal {
    let i: usize = kani::any();
    kani::assume(i < Journal::ALL.len());
    Journal::ALL[i]
}

// ---- how much is sent -------------------------------------------------------------------

#[kani::proof]
fn a_send_is_exactly_the_free_balance_and_never_touches_a_locked_coin() {
    let i = real_inputs();
    if let Sweep::Send(n) = decide(i) {
        // Exactly what the wallet holds less the locked coins: nothing stays behind and
        // nothing locked goes. (Worked out in wider numbers so it cannot wrap.)
        assert!(n as i128 == i.offchain as i128 - i.locked as i128);
        assert!(n > 0);
        assert!(n as i128 + i.locked as i128 <= i.offchain as i128);
    }
}

#[kani::proof]
fn a_send_is_never_zero_or_negative_even_for_odd_numbers() {
    // No assumption at all: even a nonsense balance never produces a send of nothing or a
    // negative amount.
    let i = any_inputs();
    if let Sweep::Send(n) = decide(i) {
        assert!(n > 0);
    }
}

// ---- when it is sent --------------------------------------------------------------------

#[kani::proof]
fn nothing_is_sent_while_an_earlier_transfer_is_unclear() {
    // The button or the automatic check, any balance, any minimum: no send.
    let mut i = any_inputs();
    i.unclear_send = true;
    assert!(!matches!(decide(i), Sweep::Send(_)));
}

#[kani::proof]
fn an_automatic_send_is_never_under_the_minimum_in_force() {
    let mut i = any_inputs();
    i.manual = false;
    if let Sweep::Send(n) = decide(i) {
        assert!(n >= i.min);
    }
}

#[kani::proof]
fn an_ark_send_is_never_under_the_smallest_ark_payment() {
    // The button or the automatic check alike.
    let mut i = any_inputs();
    i.ark = true;
    if let Sweep::Send(n) = decide(i) {
        assert!(n >= ARK_MIN_SEND_SATS);
    }
}

#[kani::proof]
fn an_ark_send_of_exactly_the_smallest_payment_goes_and_one_sat_less_is_held() {
    // The edge itself: 330 sats is the smallest Ark payment, 329 is held back.
    let mut i = real_inputs();
    i.manual = true;
    i.unclear_send = false;
    i.ark = true;
    i.locked = 0;
    i.offchain = ARK_MIN_SEND_SATS;
    assert!(decide(i) == Sweep::Send(ARK_MIN_SEND_SATS));
    i.offchain = ARK_MIN_SEND_SATS - 1;
    assert!(decide(i) == Sweep::TooSmall);
}

#[kani::proof]
fn locked_coins_hold_every_automatic_check_but_not_the_button() {
    let mut i = any_inputs();
    i.manual = false;
    kani::assume(i.locked > 0);
    assert!(decide(i) == Sweep::WaitLockedCoins);
}

#[kani::proof]
fn the_button_waits_for_nothing_but_the_unclear_transfer_and_the_smallest_payment() {
    // The button ignores the minimum and the paused wallet: whenever something is free it
    // sends, unless an earlier transfer is unclear or an Ark payment is too small.
    let mut i = real_inputs();
    i.manual = true;
    i.unclear_send = false;
    kani::assume(i.offchain > i.locked);
    let free = i.offchain - i.locked;
    match decide(i) {
        Sweep::Send(n) => assert!(n == free),
        Sweep::TooSmall => assert!(i.ark && free < ARK_MIN_SEND_SATS),
        _ => assert!(false),
    }
}

// ---- the owner's minimum ----------------------------------------------------------------

#[kani::proof]
fn the_minimum_in_force_is_never_under_its_floor_or_over_the_top() {
    let floor: i64 = kani::any();
    kani::assume(floor >= 1 && floor <= MAX_MIN_SATS);
    let stored: Option<i64> = kani::any();
    let m = min_in_force(stored, floor);
    assert!(m >= floor && m <= MAX_MIN_SATS);
    match stored {
        // An allowed number is used as it is; anything else (a hand-edited database) is
        // ignored and the floor applies.
        Some(v) if v >= floor && v <= MAX_MIN_SATS => assert!(m == v),
        _ => assert!(m == floor),
    }
}

#[kani::proof]
fn an_automatic_ark_send_is_at_least_1500_and_an_on_chain_one_at_least_50000() {
    let stored: Option<i64> = kani::any();
    let mut i = real_inputs();
    i.manual = false;
    if kani::any() {
        i.ark = true;
        i.min = min_in_force(stored, MIN_SWEEP_EXCESS_SATS);
        if let Sweep::Send(n) = decide(i) {
            assert!(n >= 1_500);
        }
    } else {
        i.ark = false;
        i.min = min_in_force(stored, MIN_ONCHAIN_SWEEP_EXCESS_SATS);
        if let Sweep::Send(n) = decide(i) {
            assert!(n >= 50_000);
        }
    }
}

// ---- the payout address wait ------------------------------------------------------------

#[kani::proof]
fn a_real_money_server_never_waits_under_24_hours_to_change_the_payout_address() {
    let configured: i64 = kani::any();
    let wait = effective_delay(configured, true);
    assert!(wait >= DEFAULT_DELAY_SECS);
    // The setting can lengthen the wait but never shorten it.
    assert!(wait >= configured);
    if configured >= DEFAULT_DELAY_SECS {
        assert!(wait == configured);
    } else {
        assert!(wait == DEFAULT_DELAY_SECS);
    }
}

#[kani::proof]
fn a_test_server_uses_the_payout_wait_setting_as_it_is() {
    let configured: i64 = kani::any();
    assert!(effective_delay(configured, false) == configured);
}

// ---- the send journal -------------------------------------------------------------------

#[kani::proof]
fn an_unknown_line_stops_sending_whatever_its_age() {
    let age: i64 = kani::any();
    let asked: i64 = kani::any();
    assert!(Journal::Unknown.blocks_sending(age, asked));
}

#[kani::proof]
fn a_finished_line_never_stops_sending() {
    let age: i64 = kani::any();
    let asked: i64 = kani::any();
    assert!(!Journal::Sent.blocks_sending(age, asked));
    assert!(!Journal::Failed.blocks_sending(age, asked));
    assert!(!Journal::Removed.blocks_sending(age, asked));
}

#[kani::proof]
fn the_sweep_treats_every_sending_line_it_finds_as_unclear() {
    // The sweep asks for no minimum age; a line is never from the future.
    let age: i64 = kani::any();
    kani::assume(age >= 0);
    assert!(Journal::Sending.blocks_sending(age, 0));
}

#[kani::proof]
fn an_unclear_line_only_ends_by_being_settled() {
    let next = any_journal();
    // An unknown line becomes "sent" or "failed" and nothing else: it is never forgotten
    // (removed) and never starts over (sending).
    if Journal::Unknown.can_become(next) {
        assert!(next == Journal::Sent || next == Journal::Failed);
    }
}

#[kani::proof]
fn finished_lines_never_change_and_nothing_goes_back_to_sending() {
    let from = any_journal();
    let next = any_journal();
    if matches!(from, Journal::Sent | Journal::Failed | Journal::Removed) {
        assert!(!from.can_become(next));
    }
    assert!(!from.can_become(Journal::Sending));
    // Only a call that is in flight can turn unknown.
    if from.can_become(Journal::Unknown) {
        assert!(from == Journal::Sending);
    }
}

#[kani::proof]
fn a_send_that_may_have_gone_through_is_never_forgotten() {
    let too_old: bool = kani::any();
    let may_have_gone_through: bool = kani::any();
    let line = after_failed_send(too_old, may_have_gone_through);
    // Only two outcomes exist, and both are legal for a line that was "sending".
    assert!(line == Journal::Unknown || line == Journal::Removed);
    assert!(Journal::Sending.can_become(line));
    // The line is forgotten only on a clear no (or a refusal for old software).
    if line == Journal::Removed {
        assert!(too_old || !may_have_gone_through);
    }
    if may_have_gone_through && !too_old {
        assert!(line == Journal::Unknown);
    }
}

#[kani::proof]
fn the_owners_answer_settles_an_unclear_line_one_way_or_the_other() {
    let arrived: bool = kani::any();
    let line = owner_settles(arrived);
    assert!(Journal::Unknown.can_become(line));
    assert!(Journal::Sending.can_become(line));
    assert!(!line.blocks_sending(0, 0));
    assert!((line == Journal::Sent) == arrived);
}
