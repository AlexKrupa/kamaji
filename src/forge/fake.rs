//! The forge of the tests. For the key of a check, the files `<key>.*` of its folder give:
//! - `.jsonl`: the event lines. The check takes them and empties the file.
//! - `.exit`: one exit code for each line. The check takes the first line and fails with the text
//!   of `.err`.
//! - `.state`: the saved state of the forge.
//! - `.sleep`: the seconds to wait after the events are read. The file then goes away.
//!
//! Each check adds its arguments as one line to `args`.
//!
//! A job retry reads the new job from `retry-<id>.json` and adds `retry <id>` to `args`. A job
//! status call takes the first line of `job-<id>.json`, and the last line stays.
//!
//! A summary fetch reads the `Summary` of `summary.json`. Else, `summary.err` gives an error: its
//! first line is `network` or `off`, and the other lines are the text. With neither file, the
//! summary is empty. The call adds `summary <prs>` to `args`, and ` self-test` with `self_test`.
//!
//! In a full round of GraphQL mode, a check adds ` --full` to its `args` line. A check records the
//! first line of `mismatch` as the mismatch of the round.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::event::Event;
use super::summary::{Summary, SummaryArgs, SummaryError};
use super::{CheckArgs, CheckFuture, Forge, ForgeError, JobFuture, JobStatus, LookupFuture, PrCache, SummaryFuture};
use crate::key::watch_key;

pub struct FakeForge {
    pub dir: PathBuf,
    pub forge_dir: PathBuf,
}

fn take_first_line(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let (first, rest) = text.split_once('\n').unwrap_or((&text, ""));
    let first = first.trim().to_string();
    let _ = std::fs::write(path, rest);
    Some(first).filter(|line| !line.is_empty())
}

fn arguments(args: &CheckArgs) -> Vec<String> {
    let mut flags = Vec::new();
    if let Some(repo) = &args.repo {
        flags.extend(["--repo".to_string(), repo.display().to_string()]);
    }
    if args.reset {
        flags.push("--reset".to_string());
    }
    if args.review {
        flags.push("--review".to_string());
    }
    for pr in &args.prs {
        flags.extend(["--pr".to_string(), pr.to_string()]);
    }
    for pr in &args.skip_prs {
        flags.extend(["--skip-pr".to_string(), pr.to_string()]);
    }
    for pr in &args.item_prs {
        flags.extend(["--item-pr".to_string(), pr.to_string()]);
    }
    for label in &args.route_labels {
        flags.extend(["--route-label".to_string(), label.clone()]);
    }
    flags
}

impl FakeForge {
    fn log(&self, line: &str) {
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join("args"));
        if let Ok(mut log) = log {
            let _ = std::io::Write::write_all(&mut log, format!("{line}\n").as_bytes());
        }
    }

    fn job_of(&self, file: &str) -> Result<JobStatus, ForgeError> {
        let path = self.dir.join(file);
        let text = std::fs::read_to_string(&path).map_err(|error| ForgeError::Other(format!("{file}: {error}")))?;
        let lines: Vec<&str> = text.lines().filter(|line| !line.trim().is_empty()).collect();
        let first = lines.first().copied().unwrap_or_default();
        if lines.len() > 1 {
            let _ = std::fs::write(&path, lines[1..].join("\n"));
        }
        serde_json::from_str(first).map_err(|error| ForgeError::Other(format!("{file}: {error}")))
    }

    async fn run(&self, args: CheckArgs, full: bool) -> Result<Vec<Event>, ForgeError> {
        let mut flags = arguments(&args);
        if full {
            flags.push("--full".to_string());
        }
        let line = flags.join(" ") + "\n";
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join("args"));
        if let Ok(mut log) = log {
            let _ = std::io::Write::write_all(&mut log, line.as_bytes());
        }
        let repo = args.repo.clone().unwrap_or_else(|| PathBuf::from("."));
        let key = match &args.key {
            Some(key) => key.clone(),
            None => watch_key(&repo, args.role(), args.prs.first().copied()).map_err(ForgeError::Other)?,
        };
        let file = |suffix: &str| self.dir.join(format!("{key}.{suffix}"));
        if file("state").exists() {
            let _ = std::fs::create_dir_all(&self.forge_dir);
            let _ = std::fs::copy(file("state"), self.forge_dir.join(format!("{key}.json")));
        }
        if let Some(code) = take_first_line(&file("exit")) {
            let text = std::fs::read_to_string(file("err")).unwrap_or_default();
            return Err(match code.as_str() {
                "4" => ForgeError::Network(text),
                "5" => ForgeError::Permanent(text),
                _ => ForgeError::Other(text),
            });
        }
        let text = std::fs::read_to_string(file("jsonl")).unwrap_or_default();
        let _ = std::fs::write(file("jsonl"), "");
        if let Ok(seconds) = std::fs::read_to_string(file("sleep")) {
            let _ = std::fs::remove_file(file("sleep"));
            tokio::time::sleep(std::time::Duration::from_secs(seconds.trim().parse().unwrap_or(0))).await;
        }
        text.lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| {
                serde_json::from_str(line)
                    .map_err(|error| ForgeError::Other(format!("bad forge line: {error}: {line}\n")))
            })
            .collect()
    }
}

impl Forge for FakeForge {
    fn check(&self, args: CheckArgs, cache: Arc<PrCache>) -> CheckFuture<'_> {
        if let Some(reason) = take_first_line(&self.dir.join("mismatch")) {
            cache.record_mismatch(reason);
        }
        let full = cache.round.as_ref().is_some_and(|round| round.full);
        Box::pin(self.run(args, full))
    }

    /// The file `lookup-<branch>` gives the PR number. The call adds `lookup <branch>` to `args`.
    fn lookup(&self, _repo: PathBuf, branch: String) -> LookupFuture<'_> {
        Box::pin(async move {
            let log = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(self.dir.join("args"));
            if let Ok(mut log) = log {
                let _ = std::io::Write::write_all(&mut log, format!("lookup {branch}\n").as_bytes());
            }
            let file = self.dir.join(format!("lookup-{}", branch.replace('/', "%2F")));
            let text = std::fs::read_to_string(file).unwrap_or_default();
            Ok(text.trim().parse().ok())
        })
    }

    fn retry_job(&self, _repo: PathBuf, job_id: u64) -> JobFuture<'_> {
        Box::pin(async move {
            self.log(&format!("retry {job_id}"));
            self.job_of(&format!("retry-{job_id}.json"))
        })
    }

    fn job(&self, _repo: PathBuf, job_id: u64) -> JobFuture<'_> {
        Box::pin(async move { self.job_of(&format!("job-{job_id}.json")) })
    }

    fn summary(&self, args: SummaryArgs) -> SummaryFuture<'_> {
        Box::pin(async move {
            let mut line = std::iter::once("summary".to_string())
                .chain(args.prs.iter().map(u64::to_string))
                .collect::<Vec<_>>()
                .join(" ");
            if args.self_test {
                line.push_str(" self-test");
            }
            self.log(&line);
            if let Ok(text) = std::fs::read_to_string(self.dir.join("summary.json")) {
                return serde_json::from_str(&text)
                    .map_err(|error| SummaryError::Off(format!("summary.json: {error}")));
            }
            let Ok(text) = std::fs::read_to_string(self.dir.join("summary.err")) else {
                return Ok(Summary::default());
            };
            let (kind, text) = text.split_once('\n').unwrap_or((&text, ""));
            let text = text.trim_end().to_string();
            match kind.trim() {
                "network" => Err(SummaryError::Network(text)),
                _ => Err(SummaryError::Off(text)),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn scratch(name: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("watchd-fake-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo = dir.join("app");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| {
            assert!(
                Command::new("git")
                    .arg("-C")
                    .arg(&repo)
                    .args(args)
                    .status()
                    .unwrap()
                    .success()
            );
        };
        git(&["init", "-q"]);
        git(&["remote", "add", "origin", "https://gitlab.example.com/group/app.git"]);
        std::fs::create_dir_all(dir.join("events")).unwrap();
        (dir.canonicalize().unwrap(), repo.canonicalize().unwrap())
    }

    fn hub(repo: &Path) -> CheckArgs {
        CheckArgs {
            repo: Some(repo.to_path_buf()),
            ..CheckArgs::default()
        }
    }

    fn cache(dir: &Path) -> Arc<PrCache> {
        Arc::new(PrCache::new(dir.join("cache")))
    }

    #[tokio::test]
    async fn fake_forge_gives_the_events_of_its_file_once() {
        let (dir, repo) = scratch("events");
        let forge = FakeForge {
            dir: dir.join("events"),
            forge_dir: dir.join("forge"),
        };
        let line = r#"{"kind":"todo","number":5,"title":"Add foo","url":"u","actor":"anna","detail":"d","branch":"b"}"#;
        std::fs::write(dir.join("events/app.jsonl"), format!("{line}\n")).unwrap();
        std::fs::write(dir.join("events/app.state"), "{\"todos\": []}\n").unwrap();

        let first = forge.check(hub(&repo), cache(&dir)).await.unwrap();
        let second = forge.check(hub(&repo), cache(&dir)).await.unwrap();

        assert_eq!(first.len(), 1);
        assert_eq!(serde_json::to_string(&first[0]).unwrap(), line);
        assert!(second.is_empty());
        assert_eq!(
            std::fs::read_to_string(dir.join("forge/app.json")).unwrap(),
            "{\"todos\": []}\n"
        );
        let logged = format!("--repo {}\n", repo.display());
        assert_eq!(
            std::fs::read_to_string(dir.join("events/args")).unwrap(),
            logged.repeat(2)
        );
    }

    #[tokio::test]
    async fn fake_forge_fails_once_for_each_exit_line() {
        let (dir, repo) = scratch("exit");
        let forge = FakeForge {
            dir: dir.join("events"),
            forge_dir: dir.join("forge"),
        };
        std::fs::write(dir.join("events/app.exit"), "5\n4\n").unwrap();
        std::fs::write(dir.join("events/app.err"), "watchd: HTTP 403\n").unwrap();

        let first = forge.check(hub(&repo), cache(&dir)).await;
        let second = forge.check(hub(&repo), cache(&dir)).await;
        let third = forge.check(hub(&repo), cache(&dir)).await;

        assert!(matches!(first, Err(ForgeError::Permanent(text)) if text == "watchd: HTTP 403\n"));
        assert!(matches!(second, Err(ForgeError::Network(_))));
        assert!(matches!(third, Ok(events) if events.is_empty()));
    }

    #[tokio::test]
    async fn fake_forge_gives_the_summary_of_its_files() {
        let (dir, repo) = scratch("summary");
        let forge = FakeForge {
            dir: dir.join("events"),
            forge_dir: dir.join("forge"),
        };
        let args = |prs: Vec<u64>, self_test: bool| SummaryArgs {
            repo: repo.clone(),
            prs,
            hub: true,
            self_test,
        };

        let empty = forge.summary(args(vec![], false)).await.unwrap();
        std::fs::write(dir.join("events/summary.err"), "network\ndial tcp: no such host\n").unwrap();
        let network = forge.summary(args(vec![4], false)).await;
        std::fs::write(dir.join("events/summary.err"), "off\nno project data\n").unwrap();
        let off = forge.summary(args(vec![4], false)).await;
        let summary = Summary {
            me: "me".to_string(),
            project_ref: "group%2Fapp".to_string(),
            labels_seen: true,
            ..Summary::default()
        };
        std::fs::write(
            dir.join("events/summary.json"),
            serde_json::to_string(&summary).unwrap(),
        )
        .unwrap();
        let read = forge.summary(args(vec![1, 2], true)).await.unwrap();

        assert!(empty.prs.is_empty() && empty.opened.is_none() && empty.project_ref.is_empty());
        assert_eq!(
            network.map(|_| ()),
            Err(SummaryError::Network("dial tcp: no such host".to_string()))
        );
        assert_eq!(off.map(|_| ()), Err(SummaryError::Off("no project data".to_string())));
        assert_eq!(
            (read.me.as_str(), read.project_ref.as_str(), read.labels_seen),
            ("me", "group%2Fapp", true)
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("events/args")).unwrap(),
            "summary\nsummary 4\nsummary 4\nsummary 1 2 self-test\n"
        );
    }
}
