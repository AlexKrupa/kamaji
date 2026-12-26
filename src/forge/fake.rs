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
//! status call takes the first line of `job-<id>.json`, and the last line stays. A line
//! `network <text>` gives a network error.
//!
//! A summary fetch reads the GitLab `Summary` of `summary.json`, also the MR ids and the project id of
//! the realtime socket. Else, `summary.err` gives an error: its first line is `network` or `other`,
//! and the other lines are the text. With neither file, the summary is empty. The call adds
//! `summary <prs>` to `args`. A failed summary fails each check of the round, and the check adds
//! nothing to `args`.
//!
//! The file `notice` gives notice texts: a check takes its first line and records it in the round.
//!
//! The file `no-forge` has the reason why the forge serves no repo. With no such file, it serves each
//! repo.
//!
//! In a full round, a check adds a `full` line to `args` before its own line.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::event::Event;
use super::kind::ForgeKind;
use super::{
    CheckArgs, CheckFuture, Forge, ForgeError, JobFuture, JobStatus, LookupFuture, PrCache, Retry, RetryFuture,
    Summary, SummaryArgs, SummaryFuture,
};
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
    pub fn unsupported(&self) -> Option<String> {
        std::fs::read_to_string(self.dir.join("no-forge")).ok()
    }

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
        if let Some(text) = first.strip_prefix("network ") {
            return Err(ForgeError::Network(text.to_string()));
        }
        serde_json::from_str(first).map_err(|error| ForgeError::Other(format!("{file}: {error}")))
    }

    async fn run(&self, args: CheckArgs, full: bool) -> Result<Vec<Event>, ForgeError> {
        if full {
            self.log("full");
        }
        let line = arguments(&args).join(" ") + "\n";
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
            None => watch_key(&repo, args.role(), args.review_pr()).map_err(ForgeError::Other)?,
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
    fn kind(&self) -> ForgeKind {
        ForgeKind::Gitlab
    }

    fn check(&self, args: CheckArgs, cache: Arc<PrCache>) -> CheckFuture<'_> {
        Box::pin(async move {
            cache.summary()?;
            if let Some(text) = take_first_line(&self.dir.join("notice")) {
                cache.record_notice(text);
            }
            self.run(args, cache.full).await
        })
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

    fn retry_job(&self, _repo: PathBuf, job_id: u64) -> RetryFuture<'_> {
        Box::pin(async move {
            self.log(&format!("retry {job_id}"));
            self.job_of(&format!("retry-{job_id}.json")).map(Retry::Started)
        })
    }

    fn job(&self, _repo: PathBuf, job_id: u64) -> JobFuture<'_> {
        Box::pin(async move { self.job_of(&format!("job-{job_id}.json")) })
    }

    fn summary(&self, args: SummaryArgs) -> SummaryFuture<'_> {
        Box::pin(async move {
            let line = std::iter::once("summary".to_string())
                .chain(args.prs.iter().map(u64::to_string))
                .collect::<Vec<_>>()
                .join(" ");
            self.log(&line);
            if let Ok(text) = std::fs::read_to_string(self.dir.join("summary.json")) {
                return serde_json::from_str(&text)
                    .map(Summary::Gitlab)
                    .map_err(|error| ForgeError::Other(format!("summary.json: {error}")));
            }
            let Ok(text) = std::fs::read_to_string(self.dir.join("summary.err")) else {
                return Ok(Summary::default());
            };
            let (kind, text) = text.split_once('\n').unwrap_or((&text, ""));
            let text = text.trim_end().to_string();
            match kind.trim() {
                "network" => Err(ForgeError::Network(text)),
                _ => Err(ForgeError::Other(text)),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::gitlab;
    use crate::scratch::Scratch;
    use std::process::Command;

    fn scratch(name: &str) -> (Scratch, PathBuf) {
        let dir = Scratch::new("fake", name);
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
        let repo = repo.canonicalize().unwrap();
        (dir, repo)
    }

    fn hub(repo: &Path) -> CheckArgs {
        CheckArgs {
            repo: Some(repo.to_path_buf()),
            ..CheckArgs::default()
        }
    }

    fn cache(dir: &Path) -> Arc<PrCache> {
        Arc::new(PrCache::with_summary(
            dir.join("cache"),
            Ok(Summary::default()),
            false,
            dir.join("details"),
        ))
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
        std::fs::write(dir.join("events/app.err"), "kamaji: HTTP 403\n").unwrap();

        let first = forge.check(hub(&repo), cache(&dir)).await;
        let second = forge.check(hub(&repo), cache(&dir)).await;
        let third = forge.check(hub(&repo), cache(&dir)).await;

        assert!(matches!(first, Err(ForgeError::Permanent(text)) if text == "kamaji: HTTP 403\n"));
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
        let args = |prs: Vec<u64>| SummaryArgs {
            repo: repo.clone(),
            prs,
            hub: true,
        };

        let empty = forge.summary(args(vec![])).await.unwrap();
        std::fs::write(dir.join("events/summary.err"), "network\ndial tcp: no such host\n").unwrap();
        let network = forge.summary(args(vec![4])).await;
        std::fs::write(dir.join("events/summary.err"), "other\nno project data\n").unwrap();
        let other = forge.summary(args(vec![4])).await;
        let summary = gitlab::summary::Summary {
            me: "me".to_string(),
            project_ref: "group%2Fapp".to_string(),
            ..gitlab::summary::Summary::default()
        };
        std::fs::write(
            dir.join("events/summary.json"),
            serde_json::to_string(&summary).unwrap(),
        )
        .unwrap();
        let Summary::Gitlab(read) = forge.summary(args(vec![1, 2])).await.unwrap() else {
            panic!("the summary is empty");
        };

        assert!(matches!(empty, Summary::Empty));
        assert_eq!(
            network.map(|_| ()),
            Err(ForgeError::Network("dial tcp: no such host".to_string()))
        );
        assert_eq!(other.map(|_| ()), Err(ForgeError::Other("no project data".to_string())));
        assert_eq!((read.me.as_str(), read.project_ref.as_str()), ("me", "group%2Fapp"));
        assert_eq!(
            std::fs::read_to_string(dir.join("events/args")).unwrap(),
            "summary\nsummary 4\nsummary 4\nsummary 1 2\n"
        );
    }
}
