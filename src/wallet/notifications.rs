//! Listen to the wallet's notifications and wake the payment watcher at once.
//!
//! barkd answers `GET /notifications/wait` the moment something happens in the
//! wallet (a payment arrives, a coin is renewed). Each answer with news wakes
//! the watcher ([`crate::wake::watcher`]), which then reads the wallet history
//! exactly as it does on its timer. Nothing is credited from a notification, and
//! the watcher's timer keeps running, so if this listener stops or barkd never
//! answers, payments are still found, just as slowly as before.

use std::time::Duration;

use tokio::time::Instant;

use super::barkd::BarkdClient;
use super::WalletError;

/// When the wallet last answered a notifications request (unix seconds; 0 = never),
/// and how many requests in a row have failed since. Shown in the doctor report.
pub static LAST_ANSWER_UNIX: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
pub static FAILURES_IN_A_ROW: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// A round shorter than this is padded, so a wallet that answers at once every
/// time can never make the watcher read the history more than 4 times a second.
const MIN_ROUND: Duration = Duration::from_millis(250);
/// An immediate empty answer means barkd is not holding the request open; wait
/// this long before asking again.
const EMPTY_PAUSE: Duration = Duration::from_secs(1);
/// The longest pause after failures (barkd restarting, an older barkd without
/// this endpoint).
const MAX_BACKOFF: Duration = Duration::from_secs(60);
/// Notifications count as healthy while the last clean answer is within this
/// window (comfortably above `NOTIFICATIONS_WAIT_TIMEOUT` = 90s so an ordinary
/// idle long-poll never flips health back and forth).
pub const HEALTHY_MAX_AGE_SECS: i64 = 120;

/// True when barkd's notification stream has answered recently with no
/// failures since. Pure: unit tested.
pub fn is_healthy_at(last_answer: i64, failures: u32, now: i64) -> bool {
    failures == 0 && last_answer > 0 && now.saturating_sub(last_answer) <= HEALTHY_MAX_AGE_SECS
}

/// True when barkd's notification stream is currently healthy.
pub fn is_healthy(now: i64) -> bool {
    let last = LAST_ANSWER_UNIX.load(std::sync::atomic::Ordering::Relaxed);
    let failures = FAILURES_IN_A_ROW.load(std::sync::atomic::Ordering::Relaxed);
    is_healthy_at(last, failures, now)
}

/// What to do after one answer: wake the watcher or not, and how long to pause.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Next {
    pub wake: bool,
    pub pause: Duration,
}

/// Decide the next step from one long-poll answer. Pure: unit tested.
pub(crate) fn next_step(
    answer: &Result<(usize, Option<String>), WalletError>,
    took: Duration,
    failures: u32,
) -> Next {
    match answer {
        Ok((count, _)) if *count > 0 => Next {
            wake: true,
            pause: MIN_ROUND.saturating_sub(took),
        },
        Ok(_) => Next {
            wake: false,
            pause: EMPTY_PAUSE.saturating_sub(took),
        },
        Err(_) => Next {
            wake: false,
            pause: backoff(failures),
        },
    }
}

/// 1, 2, 4, … seconds after consecutive failures, at most [`MAX_BACKOFF`].
pub(crate) fn backoff(failures: u32) -> Duration {
    let secs = 1u64 << failures.saturating_sub(1).min(6);
    Duration::from_secs(secs).min(MAX_BACKOFF)
}

/// Run forever (spawned once at start-up).
pub async fn run(client: BarkdClient) {
    let mut since: Option<String> = None;
    let mut failures: u32 = 0;
    loop {
        let started = Instant::now();
        let answer = client.wait_notifications(since.as_deref()).await;
        let took = started.elapsed();
        match &answer {
            Ok((_, last)) => {
                if failures > 0 {
                    tracing::info!(
                        "wallet notifications are back; payments are seen at once again"
                    );
                }
                failures = 0;
                LAST_ANSWER_UNIX.store(
                    crate::util::now_unix(),
                    std::sync::atomic::Ordering::Relaxed,
                );
                FAILURES_IN_A_ROW.store(0, std::sync::atomic::Ordering::Relaxed);
                if last.is_some() {
                    since.clone_from(last);
                }
            }
            Err(err) => {
                failures = failures.saturating_add(1);
                FAILURES_IN_A_ROW.store(failures, std::sync::atomic::Ordering::Relaxed);
                // A refused request may be our `since` mark: start over without it.
                if matches!(err, WalletError::Rejected(_)) {
                    since = None;
                }
                if failures == 1 || failures % 60 == 0 {
                    tracing::warn!(
                        error = %err,
                        "wallet notifications unavailable; payments are still found by the regular check"
                    );
                }
            }
        }
        let next = next_step(&answer, took, failures);
        if next.wake {
            crate::wake::watcher().notify_one();
        }
        if !next.pause.is_zero() {
            tokio::time::sleep(next.pause).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(count: usize) -> Result<(usize, Option<String>), WalletError> {
        Ok((count, Some("2026-11-28T20:00:00Z".into())))
    }

    #[test]
    fn news_wakes_the_watcher_without_a_pause_after_a_real_wait() {
        assert_eq!(
            next_step(&ok(1), Duration::from_secs(5), 0),
            Next {
                wake: true,
                pause: Duration::ZERO
            }
        );
    }

    #[test]
    fn a_wallet_that_answers_at_once_every_time_cannot_spin() {
        let quick = Duration::from_millis(10);
        assert_eq!(next_step(&ok(3), quick, 0).pause, MIN_ROUND - quick);
        assert!(next_step(&ok(3), quick, 0).wake);
        assert_eq!(next_step(&ok(0), quick, 0).pause, EMPTY_PAUSE - quick);
        assert!(!next_step(&ok(0), quick, 0).wake);
        // A long-poll that timed out with nothing new asks again at once.
        assert_eq!(
            next_step(&ok(0), Duration::from_secs(30), 0).pause,
            Duration::ZERO
        );
    }

    #[test]
    fn failures_back_off_up_to_a_minute_and_never_wake() {
        let err: Result<(usize, Option<String>), WalletError> =
            Err(WalletError::Unavailable("down".into()));
        assert!(!next_step(&err, Duration::ZERO, 1).wake);
        assert_eq!(backoff(1), Duration::from_secs(1));
        assert_eq!(backoff(2), Duration::from_secs(2));
        assert_eq!(backoff(3), Duration::from_secs(4));
        assert_eq!(backoff(7), Duration::from_secs(60));
        assert_eq!(backoff(1_000), Duration::from_secs(60));
        assert_eq!(
            next_step(&err, Duration::ZERO, 2).pause,
            Duration::from_secs(2)
        );
    }

    #[test]
    fn notifications_health_requires_a_recent_answer_and_zero_failures() {
        let now = 1_800_000_000_i64;
        assert!(!is_healthy_at(0, 0, now), "never answered yet");
        assert!(!is_healthy_at(-1, 0, now), "non-positive timestamp");
        assert!(is_healthy_at(now, 0, now), "just answered");
        assert!(
            is_healthy_at(now - HEALTHY_MAX_AGE_SECS, 0, now),
            "at exact boundary"
        );
        assert!(
            !is_healthy_at(now - HEALTHY_MAX_AGE_SECS - 1, 0, now),
            "past stale cutoff"
        );
        assert!(
            !is_healthy_at(now, 1, now),
            "any consecutive failure immediately marks unhealthy"
        );
        // Minor clock skew where last_answer is slightly ahead of now stays healthy.
        assert!(is_healthy_at(now + 2, 0, now));
    }
}
