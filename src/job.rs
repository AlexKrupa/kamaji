//! `kamaji job retry`, which needs no daemon, and the wait for a retried job.
//! Exit codes: 0 the new job finished with any status, 1 other error, 4 no forge CLI or no
//! permission, 5 network error or rate limit of the retry call, 6 timeout.

use std::path::Path;
use std::time::Duration;

use crate::forge::failure::{Failure, NO_ACCESS, finish};
use crate::forge::{Forge, ForgeError, Forges, JobState, JobStatus, NoForge, Retry, remote_host};
use crate::interval::{INTERVAL_STEP, IntervalEnd, elapse};
use crate::key::digits;
use crate::paths::StateDirs;
use crate::platform::{full_wake, now_seconds, online};

const TIMEOUT: i32 = 6;
const USAGE: &str = "usage: kamaji job retry <job id> [--interval SECONDS] [--timeout SECONDS]";

#[derive(serde::Serialize)]
struct RetriedJob {
    job_id: u64,
    new_job_id: u64,
    name: String,
    status: JobState,
    failure_reason: Option<String>,
    url: String,
}

pub async fn main(args: Vec<String>) -> i32 {
    finish(match retry_args(&args) {
        Some((job_id, times)) => retry(job_id, times).await,
        None => Err(Failure::other(USAGE)),
    })
}

fn retry_args(args: &[String]) -> Option<(u64, Wait)> {
    let number = |text: &String| digits(text).then(|| text.parse::<u64>().ok()).flatten();
    let mut args = args.iter();
    if args.next()? != "retry" {
        return None;
    }
    let (mut job_id, mut interval, mut timeout) = (None, 30, 3600);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            // With 0, the wait never reaches the timeout.
            "--interval" => interval = args.next().and_then(number).filter(|seconds| *seconds > 0)?,
            "--timeout" => timeout = args.next().and_then(number)?,
            _ if job_id.is_none() => job_id = Some(number(arg)?),
            _ => return None,
        }
    }
    let times = Wait {
        interval: Duration::from_secs(interval),
        timeout: Duration::from_secs(timeout),
    };
    Some((job_id?, times))
}

async fn retry(job_id: u64, mut times: Wait) -> Result<String, Failure> {
    let repo = std::env::current_dir().map_err(|error| Failure::other(format!("the current folder: {error}")))?;
    let forge = Forges::new(&StateDirs::from_env())
        .of(&repo)
        .map_err(|error| match error {
            NoForge::Unsupported(reason) => {
                Failure::other(format!("no supported forge for {} ({reason})", repo.display()))
            }
            NoForge::NoCli(_) => Failure::new(NO_ACCESS, error.to_string()),
        })?;
    let timeout_seconds = times.timeout.as_secs();
    let context = CommandWait {
        host: remote_host(&repo),
    };
    let new = match start(&*forge, &repo, job_id, &mut times, &context).await {
        PollEnd::Done(new) => new,
        PollEnd::Timeout => {
            let text = format!("the CI run of job {job_id} did not end in {timeout_seconds} seconds");
            return Err(Failure::new(TIMEOUT, text));
        }
        PollEnd::Failed(error) => return Err(failure(&format!("retry of job {job_id}"), error)),
        PollEnd::Stopped => unreachable!("the command never stops the wait"),
    };
    match wait(&*forge, &repo, &new, times, &context).await {
        WaitEnd::Finished(job) => {
            let retried = RetriedJob {
                job_id,
                new_job_id: job.id,
                name: job.name,
                status: job.status,
                failure_reason: job.failure_reason.filter(|_| job.status != JobState::Passed),
                url: job.url,
            };
            Ok(serde_json::to_string(&retried).expect("a job serializes"))
        }
        WaitEnd::Timeout(last) => {
            let (id, last) = (new.id, last.as_str());
            let text = format!("job {id} did not finish in {timeout_seconds} seconds, last status: {last}");
            Err(Failure::new(TIMEOUT, text))
        }
        WaitEnd::Failed(error) => Err(failure(&format!("status of job {}", new.id), error)),
        WaitEnd::Stopped => unreachable!("the command never stops the wait"),
    }
}

fn failure(action: &str, error: ForgeError) -> Failure {
    let Failure { code, message } = error.into();
    Failure::new(code, format!("{action}: {message}"))
}

struct CommandWait {
    host: Option<String>,
}

impl WaitContext for CommandWait {
    fn stopping(&self) -> bool {
        false
    }

    async fn online(&self) -> bool {
        online(self.host.as_deref()).await
    }

    async fn wait_network(&self) -> bool {
        while !self.online().await {
            tokio::time::sleep(Duration::from_secs(10)).await;
        }
        true
    }
}

pub(crate) trait WaitContext {
    fn now(&self) -> i64 {
        now_seconds()
    }

    async fn sleep(&self, step: Duration) {
        tokio::time::sleep(step).await;
    }

    /// False for no full wake.
    async fn awake(&self) -> bool {
        full_wake().await
    }

    fn stopping(&self) -> bool;

    async fn online(&self) -> bool;

    /// False ends the wait.
    async fn wait_network(&self) -> bool;
}

pub(crate) struct Wait {
    pub interval: Duration,
    /// The time that is left. Sleep time and network outages do not count.
    pub timeout: Duration,
}

pub(crate) enum PollEnd<T> {
    Done(T),
    Timeout,
    Failed(ForgeError),
    Stopped,
}

#[derive(Debug, PartialEq)]
pub(crate) enum WaitEnd {
    Finished(JobStatus),
    /// The last status that the forge gave.
    Timeout(JobState),
    Failed(ForgeError),
    Stopped,
}

impl Wait {
    /// Makes the `call` after each interval, until `pick` gives a value of its answer.
    async fn poll<A, T, F: Future<Output = Result<A, ForgeError>>>(
        &mut self,
        context: &impl WaitContext,
        call: impl Fn() -> F,
        mut pick: impl FnMut(A) -> Option<T>,
    ) -> PollEnd<T> {
        loop {
            let end = elapse(
                self.interval,
                INTERVAL_STEP,
                || context.now(),
                |step| async move {
                    context.sleep(step).await;
                    context.stopping()
                },
                context.awake(),
            )
            .await;
            if context.stopping() {
                return PollEnd::Stopped;
            }
            let mut counted = self.interval;
            if end == IntervalEnd::Asleep {
                if !context.wait_network().await {
                    return PollEnd::Stopped;
                }
                counted = Duration::ZERO;
            }
            let polled = loop {
                match call().await {
                    // The text of an outage error can be unknown to the forge code.
                    Err(ForgeError::Network(_) | ForgeError::Other(_)) if !context.online().await => {
                        if !context.wait_network().await {
                            return PollEnd::Stopped;
                        }
                        counted = Duration::ZERO;
                    }
                    polled => break polled,
                }
            };
            match polled {
                Ok(answer) => {
                    if let Some(value) = pick(answer) {
                        return PollEnd::Done(value);
                    }
                }
                // The network is up, as for HTTP 502.
                Err(ForgeError::Network(_) | ForgeError::RateLimited { .. }) => {}
                Err(error @ (ForgeError::Permanent(_) | ForgeError::Other(_))) => return PollEnd::Failed(error),
            }
            self.timeout = self.timeout.saturating_sub(counted);
            if self.timeout.is_zero() {
                return PollEnd::Timeout;
            }
        }
    }
}

/// Starts the job again, after the end of its CI run if the forge needs that. The wait for the new
/// job has the time that is left.
pub(crate) async fn start(
    forge: &dyn Forge,
    repo: &Path,
    job_id: u64,
    times: &mut Wait,
    context: &impl WaitContext,
) -> PollEnd<JobStatus> {
    loop {
        // After an error, the forge can have started the job: a second call would start it again.
        match forge.retry_job(repo.to_path_buf(), job_id).await {
            Ok(Retry::Started(new)) => return PollEnd::Done(new),
            Ok(Retry::Busy) => {}
            Err(error) => return PollEnd::Failed(error),
        }
        let ended = || forge.run_ended(repo.to_path_buf(), job_id);
        match times.poll(context, ended, |ended| ended.then_some(())).await {
            PollEnd::Done(()) => {}
            PollEnd::Timeout => return PollEnd::Timeout,
            PollEnd::Failed(error) => return PollEnd::Failed(error),
            PollEnd::Stopped => return PollEnd::Stopped,
        }
    }
}

pub(crate) async fn wait(
    forge: &dyn Forge,
    repo: &Path,
    job: &JobStatus,
    mut times: Wait,
    context: &impl WaitContext,
) -> WaitEnd {
    let mut last = job.status;
    let ended = |job: JobStatus| match job.status {
        JobState::Passed | JobState::Failed | JobState::Canceled | JobState::Skipped => Some(job),
        JobState::Pending | JobState::Running => {
            last = job.status;
            None
        }
    };
    let status = || forge.job(repo.to_path_buf(), job.id);
    let end = times.poll(context, status, ended).await;
    match end {
        PollEnd::Done(job) => WaitEnd::Finished(job),
        PollEnd::Timeout => WaitEnd::Timeout(last),
        PollEnd::Failed(error) => WaitEnd::Failed(error),
        PollEnd::Stopped => WaitEnd::Stopped,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::forge::ci::FailureClass;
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
        /// The next waits that end in a maintenance wake.
        maintenance_wakes: Cell<u32>,
    }

    impl WaitContext for FakeContext {
        fn now(&self) -> i64 {
            self.clock.get()
        }

        async fn sleep(&self, step: Duration) {
            let asleep = self.first_sleep_seconds.take();
            self.clock.set(self.clock.get() + step.as_secs() as i64 + asleep);
            self.awake.set(self.awake.get() + step);
        }

        async fn awake(&self) -> bool {
            let left = self.maintenance_wakes.get();
            self.maintenance_wakes.set(left.saturating_sub(1));
            left == 0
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
            failure_class: FailureClass::Unknown,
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
    async fn waits_for_the_network_before_a_poll_in_a_maintenance_wake() {
        let context = FakeContext::default();
        context.maintenance_wakes.set(1);

        let end = run("maintenance-wake", &[RUNNING, PASSED], &context).await;

        assert!(matches!(end, WaitEnd::Finished(_)), "{end:?}");
        assert_eq!(context.network_waits.get(), 1);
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
