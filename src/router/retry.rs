//! The retry count is in the hub state, so that it stays after a daemon restart.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use super::{Routing, is_runner_failure};
use crate::core::worktrees::Target;
use crate::daemon::{Daemon, INTERVAL_STEP};
use crate::forge::event::{Event, EventKind, FailedJob};
use crate::forge::{ForgeError, JobState, JobStatus, remote_url, split_remote};
use crate::interval::{IntervalEnd, elapse};
use crate::platform::{full_wake, now_seconds, online};
use crate::report::{Add, AddSection, ReportInput};

pub struct Retry {
    pub job: FailedJob,
    pub branch: String,
    pub pipeline: u64,
    /// Of the pipeline, not of the job.
    pub url: String,
}

/// A failure for another reason goes to the hub agent as a `trunk-failed` event with only that job.
pub async fn retry(daemon: Arc<Daemon>, target: Target, retry: Retry) {
    let Retry {
        mut job,
        branch,
        pipeline,
        url,
    } = retry;
    let name = job.name.clone();
    let count_key = format!("{pipeline}:{name}");
    loop {
        let count = daemon.lock().await.store.retry_count(&target.slug, &count_key);
        if count >= 2 {
            let text = format!("{branch}: job {name} failed 3 times (runner failure), stopped");
            return add_row(&daemon, &target, text, &url).await;
        }
        let new = match daemon.forge.retry_job(target.repo.clone(), job.id).await {
            Ok(new) => new,
            Err(error) => {
                return add_row(
                    &daemon,
                    &target,
                    format!("{branch}: job {name}: {}", error.message()),
                    &url,
                )
                .await;
            }
        };
        daemon
            .lock()
            .await
            .store
            .set_retry_count(&target.slug, &count_key, count + 1);
        let text = format!("{branch}: job {name} retried (runner failure), {} of 2", count + 1);
        add_row(&daemon, &target, text, &url).await;
        let status = match wait(&daemon, &target, new.id).await {
            WaitEnd::Finished(status) => status,
            WaitEnd::Timeout => {
                return add_row(
                    &daemon,
                    &target,
                    format!("{branch}: job {name} did not finish in 1 hour"),
                    &url,
                )
                .await;
            }
            WaitEnd::Failed(text) => {
                return add_row(&daemon, &target, format!("{branch}: job {name}: {text}"), &url).await;
            }
            WaitEnd::Stopped => {
                let text = format!("{branch}: job {name}: kamaji stopped before the job ended");
                return add_row(&daemon, &target, text, &url).await;
            }
        };
        let failed = FailedJob {
            id: status.id,
            name: status.name,
            failure_reason: status.failure_reason,
        };
        match status.status {
            JobState::Passed => {
                return add_row(
                    &daemon,
                    &target,
                    format!("{branch}: job {name} passed after retry"),
                    &url,
                )
                .await;
            }
            JobState::Failed if is_runner_failure(&failed) => job = failed,
            JobState::Failed => return ask_agent(&daemon, &target, failed, &branch, pipeline, &url).await,
            state @ (JobState::Canceled | JobState::Skipped | JobState::Pending | JobState::Running) => {
                return add_row(
                    &daemon,
                    &target,
                    format!("{branch}: job {name} {} after retry", state.as_str()),
                    &url,
                )
                .await;
            }
        }
    }
}

enum WaitEnd {
    Finished(JobStatus),
    Timeout,
    Failed(String),
    Stopped,
}

async fn wait(daemon: &Daemon, target: &Target, job_id: u64) -> WaitEnd {
    let remote = tokio::task::block_in_place(|| remote_url(&target.repo));
    let host = remote.as_deref().and_then(split_remote).map(|(host, _)| host);
    let mut waited = Duration::ZERO;
    loop {
        let end = elapse(daemon.retry_interval, INTERVAL_STEP, now_seconds, |step| async move {
            tokio::time::sleep(step).await;
            // A stop ends the interval: the stop of the daemon waits for this task.
            (daemon.stopping(), full_wake().await)
        })
        .await;
        if daemon.stopping() {
            return WaitEnd::Stopped;
        }
        // Sleep time does not count.
        if end == IntervalEnd::Asleep {
            if !daemon.wait_network(&target.repo, host).await {
                return WaitEnd::Stopped;
            }
            continue;
        }
        match daemon.forge.job(target.repo.clone(), job_id).await {
            Ok(status) => match status.status {
                JobState::Passed | JobState::Failed | JobState::Canceled | JobState::Skipped => {
                    return WaitEnd::Finished(status);
                }
                JobState::Pending | JobState::Running => {}
            },
            // A network outage does not count, but an error with the network up does, as for HTTP 502.
            Err(ForgeError::Network(_)) if !online(host).await => {
                if !daemon.wait_network(&target.repo, host).await {
                    return WaitEnd::Stopped;
                }
                continue;
            }
            Err(ForgeError::Network(_)) => {}
            Err(error) => return WaitEnd::Failed(error.message().trim_end().to_string()),
        }
        waited += daemon.retry_interval;
        if waited >= daemon.retry_timeout {
            return WaitEnd::Timeout;
        }
    }
}

async fn add_row(daemon: &Daemon, target: &Target, text: String, url: &str) {
    let input = ReportInput {
        add: vec![Add {
            section: AddSection::Agent,
            number: None,
            what: Some(text),
            result: None,
            url: Some(url.to_string()),
        }],
        ..ReportInput::default()
    };
    let memory = daemon.lock().await;
    memory.store.add_rows(&target.slug, &target.key, &input);
    drop(memory);
    daemon.changed.notify_waiters();
}

async fn ask_agent(daemon: &Daemon, target: &Target, job: FailedJob, branch: &str, pipeline: u64, url: &str) {
    let event = Event {
        item: Some(format!("trunk-failed:{branch}")),
        jobs: Some(vec![job.name.clone()]),
        failed: Some(vec![job]),
        ..Event::new(
            EventKind::TrunkFailed,
            None,
            None,
            url,
            "",
            &format!("pipeline {pipeline} failed"),
            branch,
        )
    };
    let memory = daemon.lock().await;
    let now = now_seconds();
    let routed = memory.store.assign(target, vec![event], now);
    memory.store.log_events(target, &routed, &BTreeMap::new(), now);
    memory.store.deliver(target, &routed, &Routing::default());
    drop(memory);
    daemon.changed.notify_waiters();
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::core::role::Role;
    use crate::core::watches::{HubMode, Watch};
    use crate::daemon::store::Store;
    use crate::forge::fake::FakeForge;
    use crate::paths::StateDirs;
    use crate::scratch::Scratch;
    use crate::workspaces::FakeWorkspaces;

    struct Setup {
        base: Scratch,
        daemon: Arc<Daemon>,
    }

    impl Setup {
        fn new(name: &str, timeout: Duration) -> Setup {
            let base = Scratch::new("retry", name);
            let dirs = StateDirs::from_base(&base);
            let store = Store::new(dirs.clone());
            store.ensure_dirs().unwrap();
            let fake = base.join("fake");
            std::fs::create_dir_all(&fake).unwrap();
            let mut daemon = Daemon::new(
                store,
                Box::new(FakeForge {
                    dir: fake.clone(),
                    forge_dir: base.join("kamaji/forge"),
                }),
                Box::new(FakeWorkspaces { dir: fake }),
                crate::cable::Cables::new(dirs).0,
            );
            daemon.retry_interval = Duration::ZERO;
            daemon.retry_timeout = timeout;
            Setup {
                base,
                daemon: Arc::new(daemon),
            }
        }

        /// `lines` are `id status failure_reason`, one for each status read.
        fn job(&self, file: &str, lines: &[&str]) {
            let text: Vec<String> = lines
                .iter()
                .map(|line| {
                    let fields: Vec<&str> = line.split(' ').collect();
                    let reason = fields.get(2).map_or(serde_json::Value::Null, |reason| (*reason).into());
                    serde_json::json!({"id": fields[0].parse::<u64>().unwrap(), "name": "build",
                                       "status": fields[1], "failure_reason": reason, "url": "https://g/-/jobs/1"})
                    .to_string()
                })
                .collect();
            std::fs::write(self.base.join("fake").join(file), text.join("\n")).unwrap();
        }

        fn target(&self) -> Target {
            Target {
                key: "app".to_string(),
                slug: "app".to_string(),
                role: Role::Hub,
                repo: self.base.to_path_buf(),
                prs: Vec::new(),
            }
        }

        async fn run(&self) {
            let job = FailedJob {
                id: 11,
                name: "build".to_string(),
                failure_reason: Some("runner_system_failure".to_string()),
            };
            let start = Retry {
                job,
                branch: "main".to_string(),
                pipeline: 7,
                url: "https://g/-/pipelines/7".to_string(),
            };
            retry(self.daemon.clone(), self.target(), start).await;
        }

        fn rows(&self) -> Vec<String> {
            let log = std::fs::read_to_string(self.daemon.dirs.log()).unwrap_or_default();
            log.lines()
                .filter_map(|line| line.split_once(" row: ").map(|(_, row)| row.to_string()))
                .collect()
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn retried_job_that_passes() {
        let setup = Setup::new("passes", Duration::from_secs(3600));
        setup.job("retry-11.json", &["21 pending"]);
        setup.job("job-21.json", &["21 running", "21 passed"]);

        setup.run().await;

        assert_eq!(
            setup.rows(),
            [
                "main: job build retried (runner failure), 1 of 2",
                "main: job build passed after retry"
            ]
        );
        assert_eq!(setup.daemon.lock().await.store.retry_count("app", "7:build"), 1);
        let file = std::fs::read_to_string(setup.daemon.lock().await.store.dirs.rows("app")).unwrap();
        let rows: Vec<crate::report::Row> = serde_json::from_str(&file).unwrap();
        let urls: Vec<Option<&str>> = rows.iter().map(|row| row.url.as_deref()).collect();
        assert_eq!(urls, [Some("https://g/-/pipelines/7")]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn second_runner_failure_retries_again() {
        let setup = Setup::new("again", Duration::from_secs(3600));
        setup.job("retry-11.json", &["21 pending"]);
        setup.job("job-21.json", &["21 failed runner_system_failure"]);
        setup.job("retry-21.json", &["22 pending"]);
        setup.job("job-22.json", &["22 passed"]);

        setup.run().await;

        assert_eq!(
            setup.rows(),
            [
                "main: job build retried (runner failure), 1 of 2",
                "main: job build retried (runner failure), 2 of 2",
                "main: job build passed after retry"
            ]
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn third_runner_failure_stops() {
        let setup = Setup::new("stops", Duration::from_secs(3600));
        setup.job("retry-11.json", &["21 pending"]);
        setup.job("job-21.json", &["21 failed scheduler_failure"]);
        setup.job("retry-21.json", &["22 pending"]);
        setup.job("job-22.json", &["22 failed api_failure"]);

        setup.run().await;

        assert_eq!(
            setup.rows().last().map(String::as_str),
            Some("main: job build failed 3 times (runner failure), stopped")
        );
        assert_eq!(
            std::fs::read_to_string(setup.base.join("fake/args")).unwrap(),
            "retry 11\nretry 21\n"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn other_failure_goes_to_the_agent_with_only_that_job() {
        let setup = Setup::new("other", Duration::from_secs(3600));
        setup.daemon.lock().await.store.write_watch(&Watch {
            key: "app".to_string(),
            slug: "app".to_string(),
            repo: setup.base.to_path_buf(),
            role: Role::Hub,
            first_role: Role::Hub,
            prs: Vec::new(),
            max_interval_seconds: 600,
            session: "s".to_string(),
            ended_prs: Vec::new(),
            events: Vec::new(),
            hub_mode: HubMode::Auto,
        });
        setup.job("retry-11.json", &["21 pending"]);
        setup.job("job-21.json", &["21 failed script_failure"]);

        setup.run().await;

        let inbox = setup.daemon.lock().await.store.take_inbox("app");
        assert_eq!(inbox.len(), 1);
        let event = &inbox[0].event;
        assert_eq!(
            (event.kind, event.jobs.clone(), event.url.as_str()),
            (
                crate::forge::event::EventKind::TrunkFailed,
                Some(vec!["build".to_string()]),
                "https://g/-/pipelines/7"
            )
        );
        assert_eq!(
            event.failed,
            Some(vec![FailedJob {
                id: 21,
                name: "build".to_string(),
                failure_reason: Some("script_failure".to_string())
            }])
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn canceled_job_after_retry() {
        let setup = Setup::new("canceled", Duration::from_secs(3600));
        setup.job("retry-11.json", &["21 pending"]);
        setup.job("job-21.json", &["21 canceled"]);

        setup.run().await;

        assert_eq!(
            setup.rows().last().map(String::as_str),
            Some("main: job build canceled after retry")
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn job_that_does_not_finish_times_out() {
        let setup = Setup::new("timeout", Duration::ZERO);
        setup.job("retry-11.json", &["21 pending"]);
        setup.job("job-21.json", &["21 running"]);

        setup.run().await;

        assert_eq!(
            setup.rows().last().map(String::as_str),
            Some("main: job build did not finish in 1 hour")
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn retry_count_survives_a_restart() {
        let setup = Setup::new("restart", Duration::from_secs(3600));
        setup.daemon.lock().await.store.set_retry_count("app", "7:build", 1);
        setup.job("retry-11.json", &["21 pending"]);
        setup.job("job-21.json", &["21 passed"]);

        setup.run().await;

        assert_eq!(
            setup.rows().first().map(String::as_str),
            Some("main: job build retried (runner failure), 2 of 2")
        );
    }
}
