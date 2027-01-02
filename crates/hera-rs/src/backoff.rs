//! The wait before a new try to connect.

use std::time::Duration;

/// The longest wait, in seconds. TCP keepalive of the core frees the plugin id of a dead
/// connection after about one minute.
const MAX_SECONDS: u64 = 60;

/// The number of doublings after which the wait passes [`MAX_SECONDS`].
const MAX_DOUBLINGS: u32 = 6;

/// The wait before the next try to connect, after `failures` tries in a row that gave no
/// connection of one minute or more.
///
/// No failure gives no wait. One failure gives 1 second. Each failure more doubles the wait, up
/// to 60 seconds.
///
/// Kani proves four rules for every `failures`
/// (`proofs::the_wait_is_bounded_and_never_gets_shorter`). The function does not panic. The
/// wait is at most 60 seconds. After a failure it is at least 1 second. One failure more never
/// gives a shorter wait.
pub fn retry_delay(failures: u32) -> Duration {
    let Some(doublings) = failures.checked_sub(1) else {
        return Duration::ZERO;
    };
    // The limit on the doublings keeps the shift inside the 64 bits.
    let seconds = 1u64 << doublings.min(MAX_DOUBLINGS);
    Duration::from_secs(seconds.min(MAX_SECONDS))
}

#[cfg(kani)]
mod proofs {
    use super::*;

    #[kani::proof]
    fn the_wait_is_bounded_and_never_gets_shorter() {
        let failures: u32 = kani::any();
        let wait = retry_delay(failures);
        assert!(wait <= Duration::from_secs(MAX_SECONDS));
        if failures > 0 {
            assert!(wait >= Duration::from_secs(1));
        }
        assert!(wait <= retry_delay(failures.saturating_add(1)));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn no_failure_gives_no_wait() {
        assert_eq!(retry_delay(0), Duration::ZERO);
    }

    #[test]
    fn the_wait_doubles_from_one_second() {
        let seconds: Vec<u64> = (1..=6).map(|n| retry_delay(n).as_secs()).collect();
        assert_eq!(seconds, [1, 2, 4, 8, 16, 32]);
    }

    #[test]
    fn the_wait_stops_at_one_minute() {
        assert_eq!(retry_delay(7), Duration::from_secs(60));
        assert_eq!(retry_delay(64), Duration::from_secs(60));
        assert_eq!(retry_delay(u32::MAX), Duration::from_secs(60));
    }
}
