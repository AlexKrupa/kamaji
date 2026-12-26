//! The waits of a realtime connection before it connects again.

use std::time::Duration;

const FIRST_WAIT: Duration = Duration::from_secs(1);
const LONGEST_WAIT: Duration = Duration::from_secs(300);
/// A connection that dropped sooner gets the longer wait of a failed connect.
const STABLE: Duration = Duration::from_secs(60);
/// The wait after the server refused the login.
pub const AUTH_WAIT: Duration = Duration::from_secs(300);

pub struct Reconnect {
    wait: Duration,
}

impl Reconnect {
    pub fn new() -> Reconnect {
        Reconnect { wait: FIRST_WAIT }
    }

    /// `lived` is zero for a failed connect.
    pub fn wait_after(&mut self, lived: Duration) -> Duration {
        if lived >= STABLE {
            self.wait = FIRST_WAIT;
        }
        let wait = self.wait;
        self.wait = wait.saturating_mul(2).min(LONGEST_WAIT);
        wait
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_double_up_to_five_minutes_until_a_stable_connection() {
        let mut reconnect = Reconnect::new();
        let mut waits = |lived: u64, count: usize| -> Vec<u64> {
            let wait = |_| reconnect.wait_after(Duration::from_secs(lived)).as_secs();
            (0..count).map(wait).collect()
        };

        assert_eq!(waits(0, 10), [1, 2, 4, 8, 16, 32, 64, 128, 256, 300]);
        assert_eq!(waits(59, 1), [300]);
        assert_eq!(waits(60, 2), [1, 1]);
        assert_eq!(waits(0, 1), [2]);
    }
}
