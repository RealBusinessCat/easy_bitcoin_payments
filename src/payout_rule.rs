//! The rules that decide whether, and how much, the server sends to the owner's payout
//! address, and what a send's journal line may become, written as plain arithmetic on plain
//! numbers.
//!
//! This file has NO dependencies on purpose. The Kani prover (`proofs/kani_payout_rule.rs`,
//! run by `.github/workflows/kani.yml`) reads this exact file and checks the rules for EVERY
//! possible input, not a sample. The server calls the step functions below
//! (`wallet::settlement::SettlementEngine::cycle`, `payout::min_override`, `payout::sweep_min`),
//! so what is proved is what runs. [`decide`] strings the steps together in the order `cycle`
//! uses, and [`Journal`] states what the send journal may hold; a test in `settlement.rs`
//! checks the journal's database query against [`Journal::blocks_sending`].
//!
//! What the proofs cover, and what they do not:
//! - Covered: the whole free balance is sent and nothing else (never more than the wallet
//!   holds, never a coin locked in a renewal), an automatic send never goes below the
//!   owner's minimum and that minimum never goes below its floor, "Move my money now" never
//!   goes below the smallest Ark payment, nothing at all is sent while an earlier transfer
//!   is unclear, which journal changes are possible (an unclear line only ends by being
//!   settled, never by being forgotten or by a new send), and that a changed payout address on
//!   a real-money server always waits at least 24 hours.
//! - Not covered here: that the journal line is really written BEFORE the wallet call, and
//!   that an unclear line really is found again after a restart. That is the order of the
//!   code in `settlement.rs` and the database, and is checked by the tests there and by the
//!   simulator (`watcher/simulation.rs`). Which coins an on-chain send picks
//!   (`select_vtxos_covering`) and the network-fee checks are tested, not proved.

/// An automatic sweep only goes ahead when at least this many sats are free.
/// Below it, the money stays and the next payment adds to it. 1,500 (it was 1,000) so the
/// coin that arrives at the payout wallet is not a small one.
pub const MIN_SWEEP_EXCESS_SATS: i64 = 1_500;

/// The floor, and the default, for the smallest automatic sweep to an on-chain address (the
/// owner can choose more in Settings, see `payout::sweep_min`): every on-chain withdrawal
/// pays a network fee that can be high and changes a lot, so fewer, bigger withdrawals cost
/// much less. (Ark sweeps are almost free and use [`MIN_SWEEP_EXCESS_SATS`].) "Move my money
/// now" ignores it.
pub const MIN_ONCHAIN_SWEEP_EXCESS_SATS: i64 = 50_000;

/// The smallest Ark payment EBP will make. Bark 0.9 sends any output under 330 sats to a
/// separate "dust isolation" transaction (see docs/dev/archive/BARK_0_9_REVIEW.md), so a
/// send this small is held back instead. Automatic sweeps are always far above it (their
/// floor is 1,500); only "Move my money now" can get here.
pub const ARK_MIN_SEND_SATS: i64 = 330;

/// The largest smallest-withdrawal the owner may set: the largest single coin the Ark server
/// accepts (10,000,000 sats). Holding more than that on the server defeats the point of
/// sweeping.
pub const MAX_MIN_SATS: i64 = 10_000_000;

/// How long a CHANGED payout address waits before it takes effect unless the server setting
/// (`EBP_PAYOUT_CHANGE_DELAY_SECS`) says otherwise: 24 hours.
pub const DEFAULT_DELAY_SECS: i64 = 86_400;

/// The wait the server really applies to a changed payout address. On a real-money (`live`)
/// server it is never under [`DEFAULT_DELAY_SECS`]: the setting can lengthen the wait, never
/// shorten it. A test server uses the setting as it is (`0` = at once, for the signet drills).
pub fn effective_delay(configured: i64, live: bool) -> i64 {
    if live {
        configured.max(DEFAULT_DELAY_SECS)
    } else {
        configured
    }
}

/// What is free to send: what the wallet holds off-chain, less the coins locked in a
/// renewal round. Can be zero or below (the wallet may still count a locked coin for a
/// while); nothing is sent then.
pub fn free_sats(offchain: i64, locked: i64) -> i64 {
    offchain.saturating_sub(locked)
}

/// Is a stored "smallest automatic withdrawal" allowed for an address kind whose floor is
/// `floor`? A value under the floor or above the top (a hand-edited database) is ignored.
pub fn override_in_range(v: i64, floor: i64) -> bool {
    v >= floor && v <= MAX_MIN_SATS
}

/// The smallest automatic withdrawal in force: the owner's number if it is allowed, else
/// the floor.
pub fn min_in_force(stored: Option<i64>, floor: i64) -> i64 {
    match stored {
        Some(v) if override_in_range(v, floor) => v,
        _ => floor,
    }
}

/// Coins are locked in a renewal round, so an automatic sweep leaves everything alone until
/// the round is done. The owner's button still sends what is free.
pub fn locked_coins_hold_automatic_sweep(locked: i64, manual: bool) -> bool {
    locked > 0 && !manual
}

/// An automatic sweep waits until the free amount reaches the minimum in force; the owner's
/// button never waits.
pub fn automatic_sweep_waits(manual: bool, free: i64, min: i64) -> bool {
    !manual && free < min
}

/// An Ark payment under [`ARK_MIN_SEND_SATS`] is held back, not sent.
pub fn ark_send_too_small(free: i64) -> bool {
    free < ARK_MIN_SEND_SATS
}

/// What one check of the till decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sweep {
    /// Nothing is free to send.
    Nothing,
    /// Coins are locked in a renewal round: an automatic check leaves everything alone.
    WaitLockedCoins,
    /// An earlier transfer may or may not have gone out. Nothing is sent, automatic or
    /// button, until it is settled.
    Unclear,
    /// The Ark server refused this wallet's software a little while ago; automatic checks
    /// wait.
    Paused,
    /// Not yet worth sending (automatic checks only).
    WaitMinimum,
    /// An Ark payment smaller than the smallest the server will make.
    TooSmall,
    /// Send the whole free balance, this many sats.
    Send(i64),
}

/// Everything the decision looks at.
#[derive(Debug, Clone, Copy)]
pub struct SweepInputs {
    /// Off-chain sats the wallet holds.
    pub offchain: i64,
    /// Sats in coins locked in a renewal round.
    pub locked: i64,
    /// A journal line is unclear (see [`Journal::blocks_sending`]).
    pub unclear_send: bool,
    /// The Ark server recently refused the wallet's software.
    pub update_paused: bool,
    /// The owner pressed "Move my money now" (false for the automatic check).
    pub manual: bool,
    /// The smallest automatic withdrawal in force ([`min_in_force`]).
    pub min: i64,
    /// The payout address is an Ark address (else on-chain).
    pub ark: bool,
}

/// The order of the checks in `SettlementEngine::cycle`, as one function. Every step is the
/// same function the server calls at that point.
pub fn decide(i: SweepInputs) -> Sweep {
    if locked_coins_hold_automatic_sweep(i.locked, i.manual) {
        return Sweep::WaitLockedCoins;
    }
    if i.unclear_send {
        return Sweep::Unclear;
    }
    let free = free_sats(i.offchain, i.locked);
    if free <= 0 {
        return Sweep::Nothing;
    }
    if !i.manual && i.update_paused {
        return Sweep::Paused;
    }
    if automatic_sweep_waits(i.manual, free, i.min) {
        return Sweep::WaitMinimum;
    }
    if i.ark && ark_send_too_small(free) {
        return Sweep::TooSmall;
    }
    Sweep::Send(free)
}

/// Where one line of the send journal (the `settlements` table, for transfers to the owner)
/// stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Journal {
    /// Written BEFORE the wallet call: the call is in flight (or the server stopped during
    /// it).
    Sending,
    /// The call may or may not have gone through. Nothing is sent again until it is settled.
    Unknown,
    /// The money went out.
    Sent,
    /// Nothing went out.
    Failed,
    /// The line is gone: a clear refusal means nothing left the till.
    Removed,
}

impl Journal {
    /// Every state, for tests and proofs that walk through all of them.
    pub const ALL: [Journal; 5] = [
        Journal::Sending,
        Journal::Unknown,
        Journal::Sent,
        Journal::Failed,
        Journal::Removed,
    ];

    /// Does a line in this state stop every transfer? An unknown one always does. A
    /// "sending" one does once it is `age_secs` old and `min_age_secs` is the age asked for
    /// (the sweep asks for none: any line found when a check starts was left by a restart;
    /// Home and the owner's buttons ask for two minutes so an ordinary in-flight transfer is
    /// never shown as unclear). The server's query is
    /// `status = 'unknown' OR (status = 'sending' AND created_at <= now - min_age)`.
    pub fn blocks_sending(self, age_secs: i64, min_age_secs: i64) -> bool {
        match self {
            Journal::Unknown => true,
            Journal::Sending => age_secs >= min_age_secs,
            Journal::Sent | Journal::Failed | Journal::Removed => false,
        }
    }

    /// May a line in this state become `next`? The only table of allowed changes.
    ///
    /// - A "sending" line ends right after the call: the answer came back and the money
    ///   went out (sent), the answer was unreadable or never came (unknown), or the answer
    ///   was a clear refusal (removed: nothing left the till). One that a restart left
    ///   behind is unclear like an unknown line.
    /// - An unclear line (unknown, or a "sending" one left behind) is settled in only two
    ///   ways: sent, or failed, on the wallet's own history or the owner's word. An unknown
    ///   line is never removed and never goes back to sending.
    /// - Sent, failed and removed are final.
    pub fn can_become(self, next: Journal) -> bool {
        matches!(
            (self, next),
            (Journal::Sending, Journal::Sent)
                | (Journal::Sending, Journal::Unknown)
                | (Journal::Sending, Journal::Failed)
                | (Journal::Sending, Journal::Removed)
                | (Journal::Unknown, Journal::Sent)
                | (Journal::Unknown, Journal::Failed)
        )
    }
}

/// A wallet call to send money returned an error. If the request may have gone through
/// anyway (a timeout, a dropped connection, an answer nobody could read) the line becomes
/// unknown and nothing is sent again. A clear refusal, or a refusal because the wallet's
/// software is too old, leaves nothing out of the till: the line is removed.
pub fn after_failed_send(too_old: bool, may_have_gone_through: bool) -> Journal {
    if !too_old && may_have_gone_through {
        Journal::Unknown
    } else {
        Journal::Removed
    }
}

/// The owner says how an unclear transfer ended ("It arrived" / "It did not arrive").
pub fn owner_settles(arrived: bool) -> Journal {
    if arrived {
        Journal::Sent
    } else {
        Journal::Failed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs() -> SweepInputs {
        SweepInputs {
            offchain: 10_000,
            locked: 0,
            unclear_send: false,
            update_paused: false,
            manual: false,
            min: MIN_SWEEP_EXCESS_SATS,
            ark: true,
        }
    }

    #[test]
    fn the_whole_free_balance_goes_once_the_minimum_is_reached() {
        assert_eq!(decide(inputs()), Sweep::Send(10_000));
        let held = SweepInputs {
            offchain: 1_499,
            ..inputs()
        };
        assert_eq!(decide(held), Sweep::WaitMinimum);
        let exactly = SweepInputs {
            offchain: 1_500,
            ..inputs()
        };
        assert_eq!(decide(exactly), Sweep::Send(1_500));
    }

    #[test]
    fn locked_coins_are_never_part_of_the_amount() {
        let i = SweepInputs {
            locked: 4_000,
            manual: true,
            ..inputs()
        };
        assert_eq!(decide(i), Sweep::Send(6_000));
        let auto = SweepInputs {
            locked: 4_000,
            ..inputs()
        };
        assert_eq!(decide(auto), Sweep::WaitLockedCoins);
        let all_locked = SweepInputs {
            locked: 10_000,
            manual: true,
            ..inputs()
        };
        assert_eq!(decide(all_locked), Sweep::Nothing);
    }

    #[test]
    fn an_unclear_transfer_stops_everything_even_the_button() {
        for manual in [false, true] {
            let i = SweepInputs {
                unclear_send: true,
                manual,
                ..inputs()
            };
            assert_eq!(decide(i), Sweep::Unclear);
        }
        // Even with nothing left to send, the unclear line still comes first.
        let empty = SweepInputs {
            offchain: 0,
            unclear_send: true,
            ..inputs()
        };
        assert_eq!(decide(empty), Sweep::Unclear);
    }

    #[test]
    fn the_button_ignores_the_minimum_but_not_the_smallest_ark_payment() {
        let small = SweepInputs {
            offchain: 400,
            manual: true,
            ..inputs()
        };
        assert_eq!(decide(small), Sweep::Send(400));
        let tiny = SweepInputs {
            offchain: 329,
            manual: true,
            ..inputs()
        };
        assert_eq!(decide(tiny), Sweep::TooSmall);
        let onchain = SweepInputs {
            offchain: 329,
            manual: true,
            ark: false,
            ..inputs()
        };
        assert_eq!(decide(onchain), Sweep::Send(329));
    }

    #[test]
    fn the_payout_wait_is_never_under_24_hours_on_real_money() {
        assert_eq!(effective_delay(0, true), 86_400);
        assert_eq!(effective_delay(86_399, true), 86_400);
        assert_eq!(effective_delay(86_400, true), 86_400);
        assert_eq!(effective_delay(86_401, true), 86_401);
        assert_eq!(effective_delay(i64::MIN, true), 86_400);
        assert_eq!(effective_delay(0, false), 0);
        assert_eq!(effective_delay(5, false), 5);
    }

    #[test]
    fn the_smallest_ark_payment_is_330_sats_exactly() {
        for (free, want) in [
            (329, Sweep::TooSmall),
            (330, Sweep::Send(330)),
            (331, Sweep::Send(331)),
        ] {
            let i = SweepInputs {
                offchain: free,
                manual: true,
                ..inputs()
            };
            assert_eq!(decide(i), want, "free {free}");
        }
        assert!(ark_send_too_small(329));
        assert!(!ark_send_too_small(330));
    }

    #[test]
    fn a_refused_wallet_pauses_the_automatic_check_only() {
        let auto = SweepInputs {
            update_paused: true,
            ..inputs()
        };
        assert_eq!(decide(auto), Sweep::Paused);
        let button = SweepInputs {
            update_paused: true,
            manual: true,
            ..inputs()
        };
        assert_eq!(decide(button), Sweep::Send(10_000));
    }

    #[test]
    fn the_owners_minimum_counts_only_inside_its_range() {
        assert_eq!(min_in_force(None, 1_500), 1_500);
        assert_eq!(min_in_force(Some(1_499), 1_500), 1_500);
        assert_eq!(min_in_force(Some(1_500), 1_500), 1_500);
        assert_eq!(min_in_force(Some(20_000), 1_500), 20_000);
        assert_eq!(min_in_force(Some(MAX_MIN_SATS), 1_500), MAX_MIN_SATS);
        assert_eq!(min_in_force(Some(MAX_MIN_SATS + 1), 1_500), 1_500);
        assert_eq!(min_in_force(Some(i64::MIN), 50_000), 50_000);
        assert_eq!(min_in_force(Some(i64::MAX), 50_000), 50_000);
        assert!(override_in_range(50_000, 50_000));
        assert!(!override_in_range(49_999, 50_000));
    }

    #[test]
    fn the_journal_blocks_sending_the_way_the_query_does() {
        // unknown always; sending only once old enough; the rest never.
        assert!(Journal::Unknown.blocks_sending(0, 120));
        assert!(Journal::Sending.blocks_sending(0, 0));
        assert!(!Journal::Sending.blocks_sending(119, 120));
        assert!(Journal::Sending.blocks_sending(120, 120));
        for s in [Journal::Sent, Journal::Failed, Journal::Removed] {
            assert!(!s.blocks_sending(1_000_000, 0));
        }
    }

    #[test]
    fn journal_changes_follow_the_table() {
        let mut allowed = 0;
        for a in Journal::ALL {
            for b in Journal::ALL {
                if a.can_become(b) {
                    allowed += 1;
                }
            }
        }
        assert_eq!(allowed, 6);
        assert!(!Journal::Unknown.can_become(Journal::Removed));
        assert!(!Journal::Unknown.can_become(Journal::Sending));
        assert!(Journal::Sending.can_become(Journal::Failed));
        assert!(!Journal::Sent.can_become(Journal::Failed));
    }

    #[test]
    fn a_failed_call_is_unknown_only_when_it_may_have_gone_through() {
        assert_eq!(after_failed_send(false, true), Journal::Unknown);
        assert_eq!(after_failed_send(false, false), Journal::Removed);
        assert_eq!(after_failed_send(true, true), Journal::Removed);
        assert_eq!(after_failed_send(true, false), Journal::Removed);
        assert_eq!(owner_settles(true), Journal::Sent);
        assert_eq!(owner_settles(false), Journal::Failed);
    }
}
