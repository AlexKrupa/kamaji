//! The wait for a job that the forge started again.

use std::path::Path;
use std::time::Duration;

use crate::forge::{Forge, ForgeError, JobState, JobStatus};
use crate::interval::{INTERVAL_STEP, IntervalEnd, elapse};
use crate::platform::{full_wake, now_seconds};

pub(crate) trait WaitContext {
    fn now(&self) -> i64 {
        now_seconds()
    }

    /// False for no full wake after the step.
    async fn sleep(&self, step: Duration) -> bool {
        tokio::time::sleep(step).await;
        full_wake().await
    }

    fn stopping(&self) -> bool;

    async fn online(&self) -> bool;

    /// False ends the wait.
    async fn wait_network(&self) -> bool;
}

pub(crate) struct Wait {
    pub interval: Duration,
    /// Sleep time and network outages do not count.
    pub timeout: Duration,
}

#[derive(Debug, PartialEq)]
pub(crate) enum WaitEnd {
    Finished(JobStatus),
    /// The last status that the forge gave.
    Timeout(JobState),
    Failed(ForgeError),
    Stopped,
}

pub(crate) async fn wait(
    forge: &dyn Forge,
    repo: &Path,
    job: &JobStatus,
    times: Wait,
    context: &impl WaitContext,
) -> WaitEnd {
    let mut last = job.status;
    let mut waited = Duration::ZERO;
    loop {
        let end = elapse(
            times.interval,
            INTERVAL_STEP,
            || context.now(),
            |step| async move {
                let awake = context.sleep(step).await;
                (context.stopping(), awake)
            },
        )
        .await;
        if context.stopping() {
            return WaitEnd::Stopped;
        }
        let mut counted = times.interval;
        if end == IntervalEnd::Asleep {
            if !context.wait_network().await {
                return WaitEnd::Stopped;
            }
            counted = Duration::ZERO;
        }
        let polled = loop {
            match forge.job(repo.to_path_buf(), job.id).await {
                // The text of an outage error can be unknown to the forge code.
                Err(ForgeError::Network(_) | ForgeError::Other(_)) if !context.online().await => {
                    if !context.wait_network().await {
                        return WaitEnd::Stopped;
                    }
                    counted = Duration::ZERO;
                }
                polled => break polled,
            }
        };
        match polled {
            Ok(status) => match status.status {
                JobState::Passed | JobState::Failed | JobState::Canceled | JobState::Skipped => {
                    return WaitEnd::Finished(status);
                }
                JobState::Pending | JobState::Running => last = status.status,
            },
            // The network is up, as for HTTP 502.
            Err(ForgeError::Network(_)) => {}
            Err(error @ (ForgeError::Permanent(_) | ForgeError::Other(_))) => return WaitEnd::Failed(error),
        }
        waited += counted;
        if waited >= times.timeout {
            return WaitEnd::Timeout(last);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::forge::fake::FakeForge;
    use crate::scratch::Scratch;

    #[derive(Default)]
    struct FakeContext {
        clock: Cell<i64>,
        awake: Cell<Duration>,
        /// The Mac sleeps this long during the first step.
        first_sleep_seconds: Cell<i64>,
        /// The next network tests that fail.
        offline_tests: Cell<u32>,
        network_waits: Cell<u32>,
    }

    impl WaitContext for FakeContext {
        fn now(&self) -> i64 {
            self.clock.get()
        }

        async fn sleep(&self, step: Duration) -> bool {
            let asleep = self.first_sleep_seconds.take();
            self.clock.set(self.clock.get() + step.as_secs() as i64 + asleep);
            self.awake.set(self.awake.get() + step);
            true
        }

        fn stopping(&self) -> bool {
            false
        }

        async fn online(&self) -> bool {
            let left = self.offline_tests.get();
            self.offline_tests.set(left.saturating_sub(1));
            left == 0
        }

        async fn wait_network(&self) -> bool {
            self.network_waits.set(self.network_waits.get() + 1);
            true
        }
    }

    const RUNNING: &str = r#"{"id": 12, "name": "build", "status": "running", "url": "u"}"#;
    const PASSED: &str = r#"{"id": 12, "name": "build", "status": "passed", "url": "u"}"#;
    const NETWORK: &str = "network HTTP 502";
    /// Not JSON: the fake forge gives an error of an unknown type.
    const UNKNOWN: &str = "EOF";

    /// Waits for a pending job with an interval of 10 seconds and a timeout of 20 seconds.
    async fn run(name: &str, polls: &[&str], context: &FakeContext) -> WaitEnd {
        let base = Scratch::new("job", name);
        std::fs::write(base.join("job-12.json"), polls.join("\n")).unwrap();
        let forge = FakeForge {
            dir: base.to_path_buf(),
            forge_dir: base.join("forge"),
        };
        let job = JobStatus {
            id: 12,
            name: "build".to_string(),
            status: JobState::Pending,
            failure_reason: None,
            url: "u".to_string(),
        };
        let times = Wait {
            interval: Duration::from_secs(10),
            timeout: Duration::from_secs(20),
        };
        wait(&forge, &base, &job, times, context).await
    }

    #[tokio::test]
    async fn sleep_time_does_not_count_toward_the_timeout() {
        let context = FakeContext::default();
        context.first_sleep_seconds.set(7200);

        let end = run("sleep", &[RUNNING], &context).await;

        assert_eq!(end, WaitEnd::Timeout(JobState::Running));
        assert_eq!(context.network_waits.get(), 1);
        assert_eq!(context.awake.get(), INTERVAL_STEP + Duration::from_secs(20));
    }

    #[tokio::test]
    async fn network_outage_does_not_count_toward_the_timeout() {
        let context = FakeContext::default();
        context.offline_tests.set(3);

        let end = run("outage", &[NETWORK, NETWORK, NETWORK, RUNNING], &context).await;

        assert_eq!(end, WaitEnd::Timeout(JobState::Running));
        assert_eq!(context.network_waits.get(), 3);
        assert_eq!(context.awake.get(), Duration::from_secs(30));
    }

    #[tokio::test]
    async fn polls_at_once_after_a_sleep() {
        let context = FakeContext::default();
        context.first_sleep_seconds.set(7200);

        let end = run("sleep-poll", &[PASSED], &context).await;

        assert!(matches!(end, WaitEnd::Finished(_)), "{end:?}");
        assert_eq!(context.awake.get(), INTERVAL_STEP);
    }

    #[tokio::test]
    async fn unknown_error_waits_for_the_network_only_during_an_outage() {
        let offline = FakeContext::default();
        offline.offline_tests.set(1);
        let online = FakeContext::default();

        let outage = run("unknown-outage", &[UNKNOWN, PASSED], &offline).await;
        let failure = run("unknown-error", &[UNKNOWN, PASSED], &online).await;

        assert!(matches!(outage, WaitEnd::Finished(_)), "{outage:?}");
        assert_eq!(
            (offline.network_waits.get(), offline.awake.get()),
            (1, Duration::from_secs(10))
        );
        assert!(matches!(failure, WaitEnd::Failed(ForgeError::Other(_))), "{failure:?}");
    }

    #[tokio::test]
    async fn network_error_with_the_network_up_counts_toward_the_timeout() {
        let context = FakeContext::default();

        let end = run("server-error", &[NETWORK], &context).await;

        assert_eq!(end, WaitEnd::Timeout(JobState::Pending));
        assert_eq!(context.network_waits.get(), 0);
        assert_eq!(context.awake.get(), Duration::from_secs(20));
    }
}
