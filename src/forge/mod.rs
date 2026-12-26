//! Usage: kamaji check [--repo PATH] [--reset] [--review] [--pr NUMBER]... [--skip-pr NUMBER]...
//!                     [--item-pr NUMBER]...
//!                     [--route-label LABEL]...
//!        kamaji check --lookup BRANCH [--repo PATH]
//! One check of the forge. It prints one JSON line for each new event: kind, number, title,
//! url, actor, detail, branch. With no state file, the check only saves the state. A value that the
//! saved state does not have gives no event at its first check. Exception: for the `mine` role, the
//! first check of an open PR reports failed CI and a conflict.
//! --reset: delete the state file before the check.
//! --skip-pr: hub role, a PR with a `theirs` watch.
//! --item-pr: hub role, a PR with a pending item of the hub. The state saves the end time of a
//! merged or closed PR.
//! --route-label: hub role, an MR label of a custom route. A route label that appears on an open
//! MR gives a labels event.
//! --lookup: print the open PR of BRANCH, with no check.
//! KAMAJI_PR_CACHE=DIR: a fetched PR goes to DIR/<project>-<number>.json, and a later fetch of the
//! PR reads it. Two clones with the same directory name share one DIR.
//! The check first fetches the GraphQL summary of its PRs, and of the open PRs for the hub role.
//!
//! The hub role (no --pr) watches the project of the repo, for the hub. Events:
//!   kind            when                                          except
//!   todo            a new pending to-do item on a PR              on a PR of the user
//!   opened          a new open PR, of the newest 100              a PR of the user
//!   comment         a new comment on a PR of a different          a comment of the user, a system
//!                   person that the user commented on (14 days)   note
//!   reaction        a new reaction on a comment of the user       a reaction of the user
//!   labels          a new --route-label on an open PR (detail:    none
//!                   +label). The first check saves the labels
//!   trunk-failed    a new failed CI run of the trunk, of the      a known CI run, for example
//!                   newest 20 finished, also one that finishes    during a job retry, and a CI
//!                   after a newer CI run                          run older than the known ones
//!   notice          a free-text detail from kamaji, not from the  none
//!                   forge. It has no PR and no item
//! A PR of --skip-pr gives only the review_requested to-do item, the opened event, and the labels
//! event. The agent of the `theirs` watch reports the other events.
//! GitHub has no list of to-do items, so kamaji makes them from the open PRs of other people:
//!   review_requested   a review request of the user or of a team of the user, until it is gone
//!   assigned           an assignment, until the user comments, reviews, or reacts later, or is not
//!                      an assignee any more
//!   mentioned          @user in the description, a comment, or a review of the last 14 days, until
//!                      the user comments, reviews, or reacts later. One for each PR
//! On GitHub, all CI of a trunk commit gives one event: the runs of its push, the checks of other apps,
//! and the commit statuses. It is of the newest 20 commits. Each scheduled or manual run gives its own
//! event, of the newest 50 of each kind.
//! opened: actor is the PR author. todo and opened: author is the PR author, absent if GitLab does
//! not give it. trunk-failed: number and title are null, ci is the CI id, previous is the
//! status of the earlier fetched CI run, else of an earlier saved CI run of the trunk, else null, and
//! jobs are the names of the failed jobs. failed has no entry for a failure with no job, for example
//! of a check of another app.
//! A review_requested to-do item gives draft, the draft state of the PR. Later, the first check
//! that sees the PR as not a draft gives a second todo event with waited: true.
//!
//! The `mine` role (--pr, one for each PR, a `!` or `#` prefix allowed) watches the PRs of a worktree.
//! The `theirs` role (--review and one --pr) watches one PR for its reviewer. The two roles give
//! the same events. The daemon keeps the events of each role: see `src/core/filter.rs`. Events:
//!   kind                     when                                       except
//!   ci                       the CI of the head failed or passed. A failed CI
//!                            has jobs: the names of the failed jobs. ci is the
//!                            CI id
//!   comment                  a new comment                              a comment of the user
//!   own-comment              a new comment of the user
//!   reaction                 a new reaction, on the PR or a comment     a reaction of the user
//!   approved, unapproved     an approval added or removed               the user
//!   draft, ready             the draft state changed                    a change of the user
//!   title                    the title changed (detail: new title)      a change of the user
//!   description              the description changed                    a change of the user
//!   labels                   the labels changed (detail: +new, -gone)   a change of the user
//!   conflict                 a merge conflict started
//!   mergeable                the PR became mergeable
//!   merged, closed           the PR was merged or closed                none (the user: own true)
//!   unaddressed              after the other events: each open thread   a thread that the user
//!                            whose last comment is not of the user and  answered last
//!                            has no reaction of the user. you_commented:
//!                            true if the thread has a comment of the user
//!   pushed                   the head changed (old_base, old_head, new_base, new_head). The
//!                            daemon adds local: true if the local branch or its
//!                            reflog has new_head
//!   resolved                 a different user resolved a thread that the user started
//!   no-ci                    the open PR has no usable CI for its head (new_head): no CI
//!                            run of the head, or a held, skipped, or canceled one while
//!                            the merge needs CI. Only if the head is the same as at the last
//!                            check. GitLab: once for each head. GitHub: again only after a
//!                            head had CI that finished. url is the CI run that waits for a
//!                            person, else the PR
//!   assigned, unassigned     the user joined or left the assignees      the first check of the PR
//!                                                                       (it only saves them)
//! Comments, reactions, and threads on a diff line also have path and line. The actor of a change
//! is the person of its newest system note (GitLab) or timeline event (GitHub), or empty.
//!
//! Pending items. An event that opens an item for the user has the item key in `item`. The
//! `present` list of the state file has the item keys whose cause the forge still shows. The daemon
//! removes the other items.
//!   item                     event                        present while
//!   todo:<to-do id>          todo                         the to-do item is pending
//!   todo:review-<PR number>  todo (review request with    the open PR waits for the review of
//!                            no to-do item, and each one  the user
//!                            on GitHub)
//!   comment:<comment id>     comment of the hub           the PR is open, the comment is not
//!                                                         resolved, the user has no reaction on
//!                                                         it, and the user has no later comment on
//!                                                         the PR (at the last comments fetch)
//!   trunk-failed:<branch>    trunk-failed                 the newest CI run of the trunk failed
//!   thread:<discussion id>   comment (only if the thread  the open PR has the thread in
//!                            is unaddressed), unaddressed unaddressed
//!   ci:<number>              failed ci                    the CI of the head of the open PR failed
//!   conflict:<number>        conflict                     the open PR has
//!                                                         a conflict or needs a rebase
//!   no-ci:<number>           no-ci                        the open PR has no usable CI for its
//!                                                         head
//!
//! A `mine` watch has its own state for each worktree, and a `theirs` watch for each PR.
//! Exit codes: 0 check done, 1 error, 4 network error or rate limit, 5 permanent error (no login, no
//! access, an unknown PR, no supported forge, no `gh`; GitLab: also a GraphQL error and unreadable
//! comments).

pub mod ci;
pub mod commands;
pub mod event;
pub mod failure;
#[cfg(feature = "test-support")]
pub mod fake;
pub mod github;
pub mod gitlab;
pub mod hub;
pub mod kind;
pub mod prs;
pub mod state;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use self::ci::FailureClass;
use self::event::Event;
use self::github::Github;
use self::gitlab::Gitlab;
use self::kind::{ForgeKind, kind_of_repo};
use crate::core::role::Role;
pub use crate::gh::Throttle;
use crate::key::{digits, watch_key};
use crate::paths::StateDirs;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CheckArgs {
    pub repo: Option<PathBuf>,
    pub reset: bool,
    pub review: bool,
    pub prs: Vec<u64>,
    pub skip_prs: Vec<u64>,
    pub item_prs: Vec<u64>,
    pub route_labels: Vec<String>,
    /// With no key, the repo and the role give the key of the forge state.
    pub key: Option<String>,
    pub lookup: Option<String>,
}

impl CheckArgs {
    /// Callers compare the error texts.
    pub fn parse(args: Vec<String>) -> Result<CheckArgs, String> {
        let mut parsed = CheckArgs::default();
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--repo" => {
                    parsed.repo = Some(args.next().ok_or("--repo needs a path")?.into());
                }
                "--pr" => parsed.prs.push(pr_number(args.next()).ok_or("--pr needs a PR number")?),
                "--skip-pr" => parsed
                    .skip_prs
                    .push(pr_number(args.next()).ok_or("--skip-pr needs a PR number")?),
                "--item-pr" => parsed
                    .item_prs
                    .push(pr_number(args.next()).ok_or("--item-pr needs a PR number")?),
                "--route-label" => parsed
                    .route_labels
                    .push(args.next().ok_or("--route-label needs a label")?),
                "--review" => parsed.review = true,
                "--lookup" => parsed.lookup = Some(args.next().ok_or("--lookup needs a branch")?),
                "--reset" => parsed.reset = true,
                _ => return Err(format!("unexpected argument: {arg}")),
            }
        }
        if parsed.review && parsed.prs.len() != 1 {
            return Err("--review needs exactly one --pr".to_string());
        }
        Ok(parsed)
    }

    fn review_pr(&self) -> Option<u64> {
        self.review.then(|| self.prs.first().copied()).flatten()
    }

    fn role(&self) -> Role {
        match (self.review, self.prs.is_empty()) {
            (true, _) => Role::Theirs,
            (false, false) => Role::Mine,
            (false, true) => Role::Hub,
        }
    }
}

pub fn pr_number(arg: Option<String>) -> Option<u64> {
    let arg = arg?;
    let number = arg.strip_prefix(['!', '#']).unwrap_or(&arg);
    match digits(number) {
        true => number.parse().ok(),
        false => None,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ForgeError {
    Permanent(String),
    Network(String),
    /// The forge refuses each call until this Unix time.
    RateLimited {
        until: i64,
        text: String,
    },
    Other(String),
}

impl ForgeError {
    fn into_stderr_line(self) -> ForgeError {
        let line = |text: String| format!("kamaji: {text}\n");
        match self {
            ForgeError::Permanent(text) => ForgeError::Permanent(line(text)),
            ForgeError::Network(text) => ForgeError::Network(line(text)),
            ForgeError::RateLimited { until, text } => ForgeError::RateLimited {
                until,
                text: line(text),
            },
            ForgeError::Other(text) => ForgeError::Other(line(text)),
        }
    }

    pub fn exit_code(&self) -> i32 {
        match self {
            ForgeError::Permanent(_) => 5,
            ForgeError::Network(_) | ForgeError::RateLimited { .. } => 4,
            ForgeError::Other(_) => 1,
        }
    }

    pub fn message(&self) -> &str {
        match self {
            ForgeError::Permanent(message)
            | ForgeError::Network(message)
            | ForgeError::RateLimited { text: message, .. }
            | ForgeError::Other(message) => message,
        }
    }
}

#[derive(Clone, Debug)]
pub struct SummaryArgs {
    pub repo: PathBuf,
    pub prs: Vec<u64>,
    pub hub: bool,
}

/// The data of the PRs of a forge round. Only its forge reads it.
#[derive(Clone, Debug, Default)]
pub enum Summary {
    /// Of a round with no checks.
    #[default]
    Empty,
    Gitlab(gitlab::summary::Summary),
    Github(github::Summary),
}

impl Summary {
    /// Removes the PR details of the project that are not of the PRs `keep`.
    pub fn prune_details(&self, dir: &Path, keep: &[u64]) {
        match self {
            Summary::Empty => {}
            Summary::Gitlab(summary) => prune_details(dir, &summary.project_ref, keep),
            Summary::Github(summary) => prune_details(dir, &summary.detail_prefix, &summary.with_hub_prs(keep)),
        }
    }
}

/// The files of the project have the names `<prefix>-<PR number>.json`.
fn prune_details(dir: &Path, prefix: &str, keep: &[u64]) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let number = name.to_str().and_then(|name| {
            let rest = name.strip_prefix(prefix)?.strip_prefix('-')?;
            rest.strip_suffix(".json")?.parse::<u64>().ok()
        });
        if let Some(number) = number
            && !keep.contains(&number)
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

pub type CheckFuture<'a> = std::pin::Pin<Box<dyn Future<Output = Result<Vec<Event>, ForgeError>> + Send + 'a>>;

pub type LookupFuture<'a> = std::pin::Pin<Box<dyn Future<Output = Result<Option<u64>, ForgeError>> + Send + 'a>>;

pub type SummaryFuture<'a> = std::pin::Pin<Box<dyn Future<Output = Result<Summary, ForgeError>> + Send + 'a>>;

#[derive(Clone, Debug, PartialEq)]
pub enum Retry {
    Started(JobStatus),
    /// The forge refuses a retry until the CI run of the job ends.
    Busy,
}

pub type RetryFuture<'a> = std::pin::Pin<Box<dyn Future<Output = Result<Retry, ForgeError>> + Send + 'a>>;

pub type EndedFuture<'a> = std::pin::Pin<Box<dyn Future<Output = Result<bool, ForgeError>> + Send + 'a>>;

pub type JobFuture<'a> = std::pin::Pin<Box<dyn Future<Output = Result<JobStatus, ForgeError>> + Send + 'a>>;

#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct JobStatus {
    pub id: u64,
    pub name: String,
    pub status: JobState,
    #[serde(default)]
    pub failure_class: FailureClass,
    /// The text of the forge.
    pub failure_reason: Option<String>,
    pub url: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JobState {
    /// Also a job that waits for a person or for a resource.
    Pending,
    Running,
    Passed,
    Failed,
    Canceled,
    Skipped,
}

impl JobState {
    pub fn as_str(self) -> &'static str {
        match self {
            JobState::Pending => "pending",
            JobState::Running => "running",
            JobState::Passed => "passed",
            JobState::Failed => "failed",
            JobState::Canceled => "canceled",
            JobState::Skipped => "skipped",
        }
    }
}

pub trait Forge: Send + Sync {
    fn kind(&self) -> ForgeKind;

    fn throttle(&self) -> Throttle {
        Throttle::None
    }

    /// The text of an error is a line for stderr.
    fn check(&self, args: CheckArgs, cache: Arc<PrCache>) -> CheckFuture<'_>;

    fn lookup(&self, repo: PathBuf, branch: String) -> LookupFuture<'_>;

    fn retry_job(&self, repo: PathBuf, job_id: u64) -> RetryFuture<'_>;

    /// The CI run of the job ended, so `retry_job` can start it. Only for a forge that gives `Busy`.
    fn run_ended(&self, _repo: PathBuf, _job_id: u64) -> EndedFuture<'_> {
        Box::pin(async { Ok(true) })
    }

    fn job(&self, repo: PathBuf, job_id: u64) -> JobFuture<'_>;

    fn summary(&self, args: SummaryArgs) -> SummaryFuture<'_>;
}

pub struct Forges {
    gitlab: Arc<dyn Forge>,
    github: Arc<dyn Forge>,
    #[cfg(feature = "test-support")]
    fake: Option<Arc<fake::FakeForge>>,
}

impl Forges {
    pub fn new(dirs: &StateDirs) -> Forges {
        Forges {
            gitlab: Arc::new(Gitlab { dirs: dirs.clone() }),
            github: Arc::new(Github::new(dirs)),
            #[cfg(feature = "test-support")]
            fake: std::env::var_os("KAMAJI_FAKE_FORGE")
                .filter(|value| !value.is_empty())
                .map(|dir| fake::FakeForge {
                    dir: dir.into(),
                    forge_dir: dirs.forge.clone(),
                })
                .map(Arc::new),
        }
    }

    #[cfg(feature = "test-support")]
    pub fn with_fake(fake: fake::FakeForge, dirs: &StateDirs) -> Forges {
        Forges {
            fake: Some(Arc::new(fake)),
            ..Forges::new(dirs)
        }
    }

    /// All GitHub repos use the points of one account.
    pub fn github_throttle(&self) -> Throttle {
        self.github.throttle()
    }

    /// Also for a repo whose forge has no CLI on PATH.
    pub fn kind(&self, repo: &Path) -> Result<ForgeKind, NoForge> {
        #[cfg(feature = "test-support")]
        if let Some(fake) = &self.fake {
            return match fake.unsupported() {
                Some(reason) => Err(NoForge::Unsupported(reason)),
                None => Ok(fake.kind()),
            };
        }
        kind_of_repo(repo).map_err(NoForge::Unsupported)
    }

    pub fn of(&self, repo: &Path) -> Result<Arc<dyn Forge>, NoForge> {
        let kind = self.kind(repo)?;
        #[cfg(feature = "test-support")]
        if let Some(fake) = &self.fake {
            return Ok(fake.clone());
        }
        match kind {
            ForgeKind::Gitlab => Ok(self.gitlab.clone()),
            ForgeKind::Github if on_path("gh") => Ok(self.github.clone()),
            ForgeKind::Github => Err(NoForge::NoCli("gh")),
        }
    }
}

/// Why no forge serves a repo.
#[derive(Clone, Debug, PartialEq)]
pub enum NoForge {
    /// For example the host of the remote.
    Unsupported(String),
    NoCli(&'static str),
}

impl std::fmt::Display for NoForge {
    fn fmt(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            NoForge::Unsupported(reason) => write!(formatter, "no supported forge ({reason})"),
            NoForge::NoCli(program) => write!(formatter, "{program} is not installed"),
        }
    }
}

impl From<NoForge> for ForgeError {
    fn from(error: NoForge) -> ForgeError {
        ForgeError::Permanent(error.to_string())
    }
}

/// The summary of a forge round, for its checks. The checks of one PR wait for each other, so that
/// the PR has one fetch in the round. The checks of the round also share one successful auth check.
pub struct PrCache {
    pub dir: PathBuf,
    locks: std::sync::Mutex<std::collections::HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    summary: Result<Summary, ForgeError>,
    /// See `is_full`.
    full: bool,
    details: PathBuf,
    notice: std::sync::OnceLock<String>,
}

impl PrCache {
    pub fn with_summary(dir: PathBuf, summary: Result<Summary, ForgeError>, full: bool, details: PathBuf) -> PrCache {
        PrCache {
            dir,
            locks: std::sync::Mutex::default(),
            summary,
            full,
            details,
            notice: std::sync::OnceLock::new(),
        }
    }

    /// A failed summary fetch fails each check of the round.
    pub fn summary(&self) -> Result<&Summary, ForgeError> {
        self.summary.as_ref().map_err(ForgeError::clone)
    }

    pub fn notice(&self) -> Option<String> {
        self.notice.get().cloned()
    }

    pub fn record_notice(&self, text: String) {
        let _ = self.notice.set(text);
    }

    /// A full round fetches the detail of each PR, because some changes do not show in the summary.
    pub fn is_full(&self) -> bool {
        self.full
    }

    /// The PR detail of the file `name`. The detail of an earlier round stays while `is_current`. In
    /// one round, each PR has one `fetch`.
    pub async fn detail<T: serde::Serialize + serde::de::DeserializeOwned>(
        &self,
        name: &str,
        is_current: impl FnOnce(&T) -> bool,
        fetch: impl Future<Output = Result<T, ForgeError>>,
    ) -> Result<T, ForgeError> {
        let read = |folder: &Path| -> Option<T> {
            serde_json::from_str(&std::fs::read_to_string(folder.join(name)).ok()?).ok()
        };
        let _fetch = self.lock(name).await;
        if let Some(detail) = read(&self.dir) {
            return Ok(detail);
        }
        let saved = read(&self.details).filter(is_current);
        let detail = match saved {
            Some(detail) => detail,
            None => fetch.await?,
        };
        // The files only save calls: a failed write costs a fetch.
        for folder in [&self.dir, &self.details] {
            let _ = std::fs::create_dir_all(folder);
            let _ = crate::persist::write_json(&folder.join(name), &detail);
        }
        Ok(detail)
    }

    pub async fn lock(&self, name: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let lock = {
            let mut locks = self.locks.lock().expect("the lock map is never poisoned");
            locks.entry(name.to_string()).or_default().clone()
        };
        lock.lock_owned().await
    }
}

/// The repo of a check and the file of its saved state.
fn check_place(args: &CheckArgs, dirs: &StateDirs) -> Result<(PathBuf, PathBuf), ForgeError> {
    let current = std::env::current_dir().map_err(|error| ForgeError::Other(error.to_string()))?;
    let repo = match &args.repo {
        Some(repo) => current.join(repo),
        None => current,
    };
    if !tokio::task::block_in_place(|| git_ok(&repo, &["rev-parse", "--git-dir"])) {
        let shown = args.repo.as_ref().unwrap_or(&repo).display();
        return Err(ForgeError::Other(format!("not a git repo: {shown}")));
    }
    let key = match &args.key {
        Some(key) => key.clone(),
        None => tokio::task::block_in_place(|| watch_key(&repo, args.role(), args.review_pr()))
            .map_err(ForgeError::Other)?,
    };
    std::fs::create_dir_all(&dirs.forge)
        .map_err(|error| ForgeError::Other(format!("{}: {error}", dirs.forge.display())))?;
    Ok((repo, dirs.forge_state(&key)))
}

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|dir| {
            std::fs::metadata(dir.join(program)).is_ok_and(|meta| {
                meta.is_file() && std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o111 != 0
            })
        })
    })
}

fn git(repo: &Path, args: &[&str]) -> Option<String> {
    crate::local::git(repo, args)
        .ok()
        .map(|text| text.trim_end().to_string())
}

fn git_ok(repo: &Path, args: &[&str]) -> bool {
    git(repo, args).is_some()
}

fn remote_url(repo: &Path) -> Option<String> {
    git(repo, &["remote", "get-url", &remote_name(repo)?])
}

/// `origin`, else the first remote.
fn remote_name(repo: &Path) -> Option<String> {
    let remotes = git(repo, &["remote"])?;
    let origin = remotes.lines().find(|name| *name == "origin");
    origin.or_else(|| remotes.lines().next()).map(str::to_string)
}

/// None for a local remote.
pub fn remote_host(repo: &Path) -> Option<String> {
    let url = tokio::task::block_in_place(|| remote_url(repo))?;
    split_remote(&url).map(|(host, _)| host.to_string())
}

fn split_remote(url: &str) -> Option<(&str, &str)> {
    if let Some((scheme, rest)) = url.split_once("://")
        && !scheme.is_empty()
        && scheme.bytes().all(|byte| byte.is_ascii_lowercase() || byte == b'+')
    {
        let (authority, path) = rest.split_once('/')?;
        let host = authority.split_once('@').map_or(authority, |(_, host)| host);
        let host = host.split(':').next().unwrap_or_default();
        return (!host.is_empty()).then_some((host, path));
    }
    // As in git, a slash before the first colon makes it a local path, and `helper::address` has no
    // host.
    let (authority, path) = url
        .split_once(':')
        .filter(|(start, path)| !start.contains('/') && !path.starts_with(':'))?;
    let host = authority.split_once('@').map_or(authority, |(_, host)| host);
    (!host.is_empty()).then_some((host, path))
}

pub fn project_of_url(url: &str) -> String {
    let url = url.strip_suffix(".git").unwrap_or(url);
    split_remote(url).map_or(url, |(_, path)| path).to_string()
}

pub fn uri_encode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (byte as char).to_string(),
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

/// The check runs on a copy of the state, so that a debug run takes no events from the daemon.
async fn debug_check(args: CheckArgs) -> Result<Vec<Event>, ForgeError> {
    // A process that ended before the cleanup can leave the folder of a reused PID.
    let base = std::env::temp_dir().join(format!("kamaji-forge-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let current = std::env::current_dir().unwrap_or_default();
    let repo = args.repo.as_ref().map_or(current.clone(), |repo| current.join(repo));
    let dirs = match saves_state() {
        true => StateDirs::from_env(),
        false => StateDirs::from_base(&base),
    };
    let forge = Forges::new(&dirs)
        .of(&repo)
        .map_err(|error| ForgeError::from(error).into_stderr_line())?;
    let prepared = async {
        let cache = debug_cache(&*forge, &args, &repo, &base).await?;
        if !saves_state() {
            copy_state(&args, &repo, &dirs)?;
        }
        Ok(cache)
    };
    let result = match prepared.await {
        Ok(cache) => forge.check(args, Arc::new(cache)).await,
        Err(error) => Err(ForgeError::into_stderr_line(error)),
    };
    let _ = std::fs::remove_dir_all(&base);
    result
}

/// `KAMAJI_FORGE_SAVE`: the forge tests run several checks on one saved state.
fn saves_state() -> bool {
    cfg!(feature = "test-support") && std::env::var_os("KAMAJI_FORGE_SAVE").is_some_and(|value| !value.is_empty())
}

/// A full round with the summary of the check. The PR files go to `KAMAJI_PR_CACHE`, else to
/// `base`.
async fn debug_cache(forge: &dyn Forge, args: &CheckArgs, repo: &Path, base: &Path) -> Result<PrCache, ForgeError> {
    let dir = match std::env::var_os("KAMAJI_PR_CACHE").filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => base.join("round"),
    };
    std::fs::create_dir_all(&dir).map_err(|error| ForgeError::Other(format!("{}: {error}", dir.display())))?;
    let summary = forge
        .summary(SummaryArgs {
            repo: repo.to_path_buf(),
            prs: args.prs.clone(),
            hub: args.prs.is_empty(),
        })
        .await;
    Ok(PrCache::with_summary(dir, summary, true, base.join("details")))
}

fn copy_state(args: &CheckArgs, repo: &Path, dirs: &StateDirs) -> Result<(), ForgeError> {
    if args.reset {
        return Ok(());
    }
    // With no key, the check gives the error.
    let Ok(key) = watch_key(repo, args.role(), args.review_pr()) else {
        return Ok(());
    };
    let (saved, copy) = (StateDirs::from_env().forge_state(&key), dirs.forge_state(&key));
    let copied = std::fs::create_dir_all(&dirs.forge).and_then(|()| std::fs::copy(&saved, &copy));
    match copied {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(ForgeError::Other(format!("{}: {error}", saved.display()))),
    }
}

async fn debug_lookup(repo: Option<PathBuf>, branch: String) -> Result<Option<u64>, ForgeError> {
    let current = std::env::current_dir().unwrap_or_default();
    let repo = repo.map_or(current.clone(), |repo| current.join(repo));
    let forge = Forges::new(&StateDirs::from_env()).of(&repo)?;
    forge.lookup(repo, branch).await
}

pub async fn main(args: Vec<String>) -> i32 {
    let lines: Result<Vec<String>, ForgeError> = match CheckArgs::parse(args) {
        Ok(CheckArgs {
            lookup: Some(branch),
            repo,
            ..
        }) => debug_lookup(repo, branch)
            .await
            .map(|number| number.iter().map(u64::to_string).collect())
            .map_err(ForgeError::into_stderr_line),
        Ok(args) => debug_check(args).await.map(|events| {
            events
                .iter()
                .map(|event| serde_json::to_string(event).expect("an event serializes"))
                .collect()
        }),
        Err(message) => Err(ForgeError::Other(message).into_stderr_line()),
    };
    match lines {
        Ok(lines) => {
            for line in lines {
                println!("{line}");
            }
            0
        }
        Err(error) => {
            eprint!("{}", error.message());
            error.exit_code()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<CheckArgs, String> {
        CheckArgs::parse(args.iter().map(|a| a.to_string()).collect())
    }

    #[test]
    fn forge_args_reject_review_without_exactly_one_pr() {
        assert_eq!(parse(&["--review"]).unwrap_err(), "--review needs exactly one --pr");
        assert_eq!(
            parse(&["--review", "--pr", "5", "--pr", "6"]).unwrap_err(),
            "--review needs exactly one --pr"
        );
    }

    #[test]
    fn split_remote_gives_the_host_and_the_path_of_https_ssh_and_scp_urls() {
        assert_eq!(
            split_remote("https://gitlab.example.com/g/a.git"),
            Some(("gitlab.example.com", "g/a.git"))
        );
        assert_eq!(
            split_remote("ssh://git@gitlab.example.com:22/g/a.git"),
            Some(("gitlab.example.com", "g/a.git"))
        );
        assert_eq!(
            split_remote("git@gitlab.example.com:g/a.git"),
            Some(("gitlab.example.com", "g/a.git"))
        );
        assert_eq!(split_remote("gitlab-work:g/a.git"), Some(("gitlab-work", "g/a.git")));
        for url in ["/tmp/repo", "../repo", "./a:b", "/tmp/me@x:y", "helper::region://a"] {
            assert_eq!(split_remote(url), None, "{url}");
        }
    }

    #[test]
    fn remote_url_falls_back_to_the_first_remote() {
        let repo = crate::scratch::Scratch::new("remote", "upstream");
        git(&repo, &["init", "-q"]).unwrap();
        git(&repo, &["remote", "add", "upstream", "git@gitlab.example.com:g/a.git"]).unwrap();

        assert_eq!(remote_url(&repo).as_deref(), Some("git@gitlab.example.com:g/a.git"));
    }

    #[test]
    fn project_of_url_handles_https_ssh_and_scp_urls() {
        assert_eq!(
            project_of_url("https://gitlab.example.com/group/sub/app.git"),
            "group/sub/app"
        );
        assert_eq!(project_of_url("ssh://git@gitlab.example.com:22/g/a.git"), "g/a");
        assert_eq!(
            project_of_url("git@gitlab.example.com:group/sub/app.git"),
            "group/sub/app"
        );
        assert_eq!(uri_encode("group/sub app"), "group%2Fsub%20app");
    }

    #[test]
    fn forge_args_collect_the_route_labels() {
        assert_eq!(
            parse(&["--route-label", "a", "--route-label", "b"])
                .unwrap()
                .route_labels,
            vec!["a", "b"]
        );
        assert_eq!(parse(&["--route-label"]).unwrap_err(), "--route-label needs a label");
    }

    #[test]
    fn forge_args_strip_the_prefix_of_each_forge_from_a_pr() {
        assert_eq!(parse(&["--pr", "!12", "--pr", "#13"]).unwrap().prs, vec![12, 13]);
        assert_eq!(parse(&["--pr", "x"]).unwrap_err(), "--pr needs a PR number");
    }
}
