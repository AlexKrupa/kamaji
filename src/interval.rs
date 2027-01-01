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
    "No route to host",
    "Host is down",
    "Network is down",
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

/// `sleep` gives true for a wake-up. `awake` gives false for no full wake. It can start a process, so it
/// runs only at the end of the wait: a clock jump shows a system sleep before that.
pub async fn elapse<Now, Sleep, SleepFuture, Awake>(
    interval: Duration,
    max_step: Duration,
    now: Now,
    mut sleep: Sleep,
    awake: Awake,
) -> IntervalEnd
where
    Now: Fn() -> i64,
    Sleep: FnMut(Duration) -> SleepFuture,
    SleepFuture: Future<Output = bool>,
    Awake: Future<Output = bool>,
{
    let mut left = interval;
    let mut woken = false;
    while !woken && !left.is_zero() {
        let step = left.min(max_step);
        let start = now();
        woken = sleep(step).await;
        if now() - start > step.as_secs() as i64 + 30 {
            return IntervalEnd::Asleep;
        }
        left -= step;
    }
    match (awake.await, woken) {
        (false, _) => IntervalEnd::Asleep,
        (true, true) => IntervalEnd::Interrupted,
        (true, false) => IntervalEnd::Done,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::cell::{Cell, RefCell};

    /// The Mac sleeps `asleep_seconds` during each step. Step `woken_step` has a wake-up. The
    /// steps count from 1.
    #[derive(Default)]
    struct Wait {
        asleep_seconds: i64,
        woken_step: Option<usize>,
        is_maintenance_wake: bool,
    }

    #[derive(Debug, PartialEq)]
    struct Elapsed {
        end: IntervalEnd,
        clock_seconds: i64,
        step_count: usize,
        /// The step count at each test for a full wake.
        awake_tests: Vec<usize>,
    }

    /// Waits 25 seconds in steps of 10 seconds.
    fn run(wait: Wait) -> Elapsed {
        let clock = Cell::new(0_i64);
        let steps = Cell::new(0);
        let awake_tests = RefCell::new(Vec::new());
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let end = runtime.block_on(elapse(
            Duration::from_secs(25),
            Duration::from_secs(10),
            || clock.get(),
            |step| {
                clock.set(clock.get() + step.as_secs() as i64 + wait.asleep_seconds);
                steps.set(steps.get() + 1);
                let woken = wait.woken_step == Some(steps.get());
                async move { woken }
            },
            async {
                awake_tests.borrow_mut().push(steps.get());
                !wait.is_maintenance_wake
            },
        ));
        Elapsed {
            end,
            clock_seconds: clock.get(),
            step_count: steps.get(),
            awake_tests: awake_tests.into_inner(),
        }
    }

    #[test]
    fn elapse_waits_in_steps_and_tests_for_a_full_wake_once_at_the_end() {
        let expected = Elapsed {
            end: IntervalEnd::Done,
            clock_seconds: 25,
            step_count: 3,
            awake_tests: vec![3],
        };

        assert_eq!(run(Wait::default()), expected);
    }

    #[test]
    fn wake_up_ends_the_wait_after_a_test_for_a_full_wake() {
        let elapsed = run(Wait {
            woken_step: Some(2),
            ..Wait::default()
        });

        assert_eq!(elapsed.end, IntervalEnd::Interrupted);
        assert_eq!((elapsed.step_count, elapsed.awake_tests), (2, vec![2]));
    }

    #[test]
    fn no_full_wake_at_the_end_is_a_sleep() {
        for woken_step in [None, Some(1)] {
            let elapsed = run(Wait {
                woken_step,
                is_maintenance_wake: true,
                ..Wait::default()
            });

            assert_eq!(elapsed.end, IntervalEnd::Asleep, "wake-up in step {woken_step:?}");
        }
    }

    #[test]
    fn clock_jump_longer_than_step_plus_30_seconds_is_a_sleep_with_no_test_for_a_full_wake() {
        let short = run(Wait {
            asleep_seconds: 30,
            ..Wait::default()
        });
        let long = run(Wait {
            asleep_seconds: 31,
            ..Wait::default()
        });

        assert_eq!(short.end, IntervalEnd::Done);
        assert_eq!(long.end, IntervalEnd::Asleep);
        assert_eq!((long.step_count, long.awake_tests), (1, vec![]));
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
        assert!(is_network_error("ssh: connect to host nas port 22: No route to host"));
        assert!(is_network_error("read: network is down"));
        assert!(is_network_error("Get \"https://g/api\": context deadline exceeded"));
        assert!(is_network_error("Post \"https://g/api/graphql\": unexpected EOF"));
        assert!(is_network_error("write: broken pipe"));
        assert!(!is_network_error("HTTP 404 Not Found"));
    }
}
