use std::time::Duration;

const NETWORK_ERRORS: &[&str] = &[
    "no such host",
    "dial tcp",
    "i/o timeout",
    "TLS handshake timeout",
    "Could not resolve host",
    "Failed to connect",
    "Connection refused",
    "connection refused",
    "connection reset",
    "error connecting to",
    "timed out",
    "Network is unreachable",
    "network is unreachable",
    "network is down",
    "no route to host",
    "context deadline exceeded",
    "unexpected EOF",
    "broken pipe",
    "protocol wrong type for socket",
    "PROTOCOL_ERROR",
    "Internal server error",
    "HTTP 500",
    "HTTP 502",
    "HTTP 503",
    "HTTP 504",
];

pub fn is_network_error(stderr: &str) -> bool {
    NETWORK_ERRORS.iter().any(|pattern| stderr.contains(pattern))
}

/// Short, so that a caller can end a wait in seconds.
pub const INTERVAL_STEP: Duration = Duration::from_secs(2);

#[derive(Debug, PartialEq, Eq)]
pub enum IntervalEnd {
    Done,
    Interrupted,
    /// A system sleep, or no full wake: the caller waits for the network.
    Asleep,
}

/// `sleep` gives `(woken, awake)`: true for a wake-up, and false for no full wake after the step.
pub async fn elapse<Now, Sleep, SleepFuture>(
    interval: Duration,
    max_step: Duration,
    now: Now,
    mut sleep: Sleep,
) -> IntervalEnd
where
    Now: Fn() -> i64,
    Sleep: FnMut(Duration) -> SleepFuture,
    SleepFuture: std::future::Future<Output = (bool, bool)>,
{
    let mut left = interval;
    while !left.is_zero() {
        let step = left.min(max_step);
        let start = now();
        let (woken, awake) = sleep(step).await;
        if now() - start > step.as_secs() as i64 + 30 || !awake {
            return IntervalEnd::Asleep;
        }
        left -= step;
        if woken {
            return IntervalEnd::Interrupted;
        }
    }
    IntervalEnd::Done
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::cell::Cell;

    fn run(future: impl std::future::Future<Output = IntervalEnd>) -> IntervalEnd {
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        runtime.block_on(future)
    }

    #[test]
    fn clock_jump_longer_than_step_plus_30_seconds_is_a_sleep() {
        let clock = Cell::new(0_i64);
        let end = run(elapse(
            Duration::from_secs(60),
            Duration::from_secs(10),
            || clock.get(),
            |step| {
                clock.set(clock.get() + step.as_secs() as i64 + 31);
                async { (false, true) }
            },
        ));
        assert_eq!(end, IntervalEnd::Asleep);
        assert_eq!(clock.get(), 41);
    }

    #[test]
    fn elapse_waits_in_steps_and_ends_early_on_a_wake_up() {
        let clock = Cell::new(0_i64);
        let steps = Cell::new(0);
        let end = run(elapse(
            Duration::from_secs(25),
            Duration::from_secs(10),
            || clock.get(),
            |step| {
                clock.set(clock.get() + step.as_secs() as i64);
                steps.set(steps.get() + 1);
                async { (false, true) }
            },
        ));
        assert_eq!((end, clock.get(), steps.get()), (IntervalEnd::Done, 25, 3));
        let woken = run(elapse(
            Duration::from_secs(25),
            Duration::from_secs(10),
            || 0,
            |_| async { (true, true) },
        ));
        assert_eq!(woken, IntervalEnd::Interrupted);
        let dark = run(elapse(
            Duration::from_secs(25),
            Duration::from_secs(10),
            || 0,
            |_| async { (false, false) },
        ));
        assert_eq!(dark, IntervalEnd::Asleep);
    }

    #[test]
    fn network_error_matches_network_and_server_errors() {
        assert!(is_network_error("dial tcp: i/o timeout"));
        assert!(is_network_error("HTTP 503"));
        assert!(is_network_error(
            "stream error: stream ID 3; PROTOCOL_ERROR; received from peer"
        ));
        assert!(is_network_error(
            "write tcp 10.0.0.2:51234->1.2.3.4:443: write: protocol wrong type for socket"
        ));
        assert!(is_network_error("dial: connect: no route to host"));
        assert!(is_network_error("read: network is down"));
        assert!(is_network_error("Get \"https://g/api\": context deadline exceeded"));
        assert!(is_network_error("Post \"https://g/api/graphql\": unexpected EOF"));
        assert!(is_network_error("write: broken pipe"));
        assert!(!is_network_error("HTTP 404 Not Found"));
    }
}
