//! The retry count is in the hub state, so that it stays after a daemon restart.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use super::{Routing, is_runner_failure};
use crate::core::worktrees::Target;
use crate::daemon::Daemon;
use crate::forge::event::{Event, EventKind, FailedJob};
use crate::forge::{JobState, remote_host};
use crate::job::{PollEnd, Wait, WaitContext, WaitEnd, start, wait};
use crate::platform::{now_seconds, online};
use crate::report::{Add, AddSection, ReportInput};

pub struct Retry {
    pub job: FailedJob,
    pub branch: String,
    /// The `ci` field of the event.
    pub ci: String,
    /// Of the CI run, not of the job.
    pub url: String,
}

/// A failure for another reason goes to the hub agent as a `trunk-failed` event with only that job.
pub async fn retry(daemon: Arc<Daemon>, target: Target, retry: Retry) {
    let Retry {
        mut job,
        branch,
        ci,
        url,
    } = retry;
    let name = job.name.clone();
    // Two CI runs of a commit can have a job with the same name.
    let run = job.run_id.map_or(ci.clone(), |id| id.to_string());
    let count_key = format!("{run}:{name}");
    let forge = match daemon.forges.of(&target.repo) {
        Ok(forge) => forge,
        Err(error) => {
            let text = format!("{branch}: job {name}: {error}");
            return add_row(&daemon, &target, text, &url).await;
        }
    };
    loop {
        let count = daemon.lock().await.store.retry_count(&target.slug, &count_key);
        if count >= 2 {
            let text = format!("{branch}: job {name} failed 3 times (runner failure), stopped");
            return add_row(&daemon, &target, text, &url).await;
        }
        let context = DaemonWait {
            daemon: &daemon,
            repo: &target.repo,
            host: remote_host(&target.repo),
        };
        let mut times = Wait {
            interval: daemon.retry_interval,
            timeout: daemon.retry_timeout,
        };
        let new = match start(&*forge, &target.repo, job.id, &mut times, &context).await {
            PollEnd::Done(new) => new,
            PollEnd::Timeout => {
                let text = format!("{branch}: the CI run of job {name} did not end in 1 hour");
                return add_row(&daemon, &target, text, &url).await;
            }
            PollEnd::Stopped => {
                let text = format!("{branch}: job {name}: kamaji stopped before the retry");
                return add_row(&daemon, &target, text, &url).await;
            }
            PollEnd::Failed(error) => {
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
        let status = match wait(&*forge, &target.repo, &new, times, &context).await {
            WaitEnd::Finished(status) => status,
            WaitEnd::Timeout(_) => {
                return add_row(
                    &daemon,
                    &target,
                    format!("{branch}: job {name} did not finish in 1 hour"),
                    &url,
                )
                .await;
            }
            WaitEnd::Failed(error) => {
                let text = error.message().trim_end();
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
            failure_class: status.failure_class,
            failure_reason: status.failure_reason,
            run_id: job.run_id,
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
            JobState::Failed => return ask_agent(&daemon, &target, failed, &branch, &ci, &url).await,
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

struct DaemonWait<'a> {
    daemon: &'a Daemon,
    repo: &'a Path,
    host: Option<String>,
}

impl WaitContext for DaemonWait<'_> {
    fn stopping(&self) -> bool {
        self.daemon.stopping()
    }

    async fn online(&self) -> bool {
        online(self.host.as_deref()).await
    }

    async fn wait_network(&self) -> bool {
        self.daemon.wait_network(self.repo, self.host.as_deref()).await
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

async fn ask_agent(daemon: &Daemon, target: &Target, job: FailedJob, branch: &str, ci: &str, url: &str) {
    let event = Event {
        ci: Some(ci.to_string()),
        item: Some(format!("trunk-failed:{branch}")),
        jobs: Some(vec![job.name.clone()]),
        failed: Some(vec![job]),
        ..Event::new(
            EventKind::TrunkFailed,
            None,
            None,
            url,
            "",
            &format!("CI {ci} failed"),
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
    use crate::forge::Forges;
    use crate::forge::ci::FailureClass;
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
                Forges::with_fake(
                    FakeForge {
                        dir: fake.clone(),
                        forge_dir: base.join("kamaji/forge"),
                    },
                    &dirs,
                ),
                Box::new(FakeWorkspaces { dir: fake }),
                crate::cable::Cables::new(dirs.clone()).0,
                crate::stream::Streams::new(dirs).0,
            );
            daemon.retry_interval = Duration::ZERO;
            daemon.retry_timeout = timeout;
            Setup {
                base,
                daemon: Arc::new(daemon),
            }
        }

        /// `lines` are `id status failure_class`, one for each status read.
        fn job(&self, file: &str, lines: &[&str]) {
            let text: Vec<String> = lines
                .iter()
                .map(|line| {
                    let fields: Vec<&str> = line.split(' ').collect();
                    let class = fields.get(2).copied().unwrap_or("unknown");
                    serde_json::json!({"id": fields[0].parse::<u64>().unwrap(), "name": "build",
                                       "status": fields[1], "failure_class": class, "url": "https://g/-/jobs/1"})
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
            self.run_job_of(None).await;
        }

        async fn run_job_of(&self, run_id: Option<u64>) {
            let job = FailedJob {
                id: 11,
                name: "build".to_string(),
                failure_class: FailureClass::Runner,
                failure_reason: None,
                run_id,
            };
            let start = Retry {
                job,
                branch: "main".to_string(),
                ci: "7".to_string(),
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
        setup.job("job-21.json", &["21 failed runner"]);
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
        setup.job("job-21.json", &["21 failed runner"]);
        setup.job("retry-21.json", &["22 pending"]);
        setup.job("job-22.json", &["22 failed runner"]);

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
        setup.job("job-21.json", &["21 failed script"]);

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
                failure_class: FailureClass::Script,
                failure_reason: None,
                run_id: None,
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

    #[tokio::test(flavor = "multi_thread")]
    async fn jobs_with_one_name_in_two_ci_runs_have_their_own_counts() {
        let setup = Setup::new("runs", Duration::from_secs(3600));
        setup.daemon.lock().await.store.set_retry_count("app", "71:build", 2);
        setup.job("retry-11.json", &["21 pending"]);
        setup.job("job-21.json", &["21 passed"]);

        setup.run_job_of(Some(71)).await;
        setup.run_job_of(Some(72)).await;

        assert_eq!(
            setup.rows(),
            [
                "main: job build failed 3 times (runner failure), stopped",
                "main: job build retried (runner failure), 1 of 2",
                "main: job build passed after retry"
            ]
        );
    }
}
