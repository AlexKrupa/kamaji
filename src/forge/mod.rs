//! Usage: kamaji check [--repo PATH] [--reset] [--review] [--pr NUMBER]... [--skip-pr NUMBER]...
//!                     [--item-pr NUMBER]...
//!                     [--route-label LABEL]...
//!        kamaji check --lookup BRANCH [--repo PATH]
//! One check of the forge. It prints one JSON line for each new event: kind, number, title,
//! url, actor, detail, branch. With no state file, the check only saves the state. A value that the
//! saved state does not have gives no event at its first check. Exception: for the `mine` role, the
//! first check of an open PR reports a failed pipeline and a conflict.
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
//!   note            a new comment on a PR of a different          a comment of the user, a system
//!                   person that the user commented on (14 days)   note
//!   reaction        a new reaction on a comment of the user       a reaction of the user
//!   labels          a new --route-label on an open PR (detail:    none
//!                   +label). The first check saves the labels
//!   trunk-failed    a new failed trunk pipeline, of the newest    a known pipeline, for example
//!                   20 finished, also one that finishes after a   during a job retry, and a
//!                   pipeline with a higher id                     pipeline below the known ids
//!   notice          a free-text detail from kamaji, not from the  none
//!                   forge. It has no PR and no item
//! A PR of --skip-pr gives only the review_requested to-do item, the opened event, and the labels
//! event. The agent of the `theirs` watch reports the other events.
//! opened: actor is the PR author. todo and opened: author is the PR author, absent if GitLab does
//! not give it. trunk-failed: number and title are null, ci is the pipeline id, previous is the
//! status of the next lower fetched pipeline, else of the saved trunk pipeline, else null, and jobs
//! are the names of the failed jobs.
//! A review_requested to-do item gives draft, the draft state of the PR. Later, the first check
//! that sees the PR as not a draft gives a second todo event with waited: true.
//!
//! The `mine` role (--pr, one for each PR, `!` prefix allowed) watches the PRs of a worktree.
//! The `theirs` role (--review and one --pr) watches one PR for its reviewer. The two roles give
//! the same events. The daemon keeps the events of each role: see `src/core/filter.rs`. Events:
//!   kind                     when                                       except
//!   pipeline                 the head pipeline failed or passed. A failed
//!                            pipeline has jobs: the names of the failed jobs.
//!                            ci is the pipeline id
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
//!   no-pipeline              the open PR has no usable pipeline for its head (new_head): no
//!                            pipeline of the head, or a manual, skipped, or canceled one while
//!                            the merge status is ci_must_pass. Only if the head is the same as at
//!                            the last check, and once for each head
//!   assigned, unassigned     the user joined or left the assignees      the first check of the PR
//!                                                                       (it only saves them)
//! Comments, reactions, and threads on a diff line also have path and line. The actor of a change
//! is the author of the newest system note of that change, or empty.
//!
//! Pending items. An event that opens an item for the user has the item key in `item`. The
//! `present` list of the state file has the item keys whose cause GitLab still shows. The daemon
//! removes the other items.
//!   item                     event                        present while
//!   todo:<to-do id>          todo                         the to-do item is pending
//!   todo:<2^63 + PR number>  todo (review request with    the open PR waits for the review of
//!                            no to-do item)               the user
//!   note:<note id>           note                         the PR is open, the note is not
//!                                                         resolved, the user has no reaction on
//!                                                         it, and the user has no later note on
//!                                                         the PR (at the last notes fetch)
//!   trunk-failed:<branch>    trunk-failed                 the newest trunk pipeline failed
//!   thread:<discussion id>   comment (only if the thread  the open PR has the thread in
//!                            is unaddressed), unaddressed unaddressed
//!   pipeline:<number>        failed pipeline              the head pipeline of the open PR failed
//!   conflict:<number>        conflict                     the merge status of the open PR is
//!                                                         conflict or need_rebase
//!   no-pipeline:<number>     no-pipeline                  the open PR has no usable pipeline for
//!                                                         its head
//!
//! A `mine` watch has its own state for each worktree, and a `theirs` watch for each PR.
//! Exit codes: 0 check done, 1 error, 4 network error, 5 permanent error (HTTP 401 or 403, a
//! GraphQL error, an unknown PR, unreadable comments, no glab authentication).

pub mod ci;
pub mod commands;
pub mod event;
pub mod failure;
#[cfg(feature = "test-support")]
pub mod fake;
pub mod hub;
pub mod lookup;
pub mod prs;
pub mod state;
pub mod summary;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::de::DeserializeOwned;

use self::ci::{CiStatus, FailureClass};
use self::event::{Event, FailedJob};
use self::summary::{Summary, SummaryArgs};
use crate::core::role::Role;
use crate::glab;
use crate::interval::is_network_error;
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
    let number = arg.strip_prefix('!').unwrap_or(&arg);
    match digits(number) {
        true => number.parse().ok(),
        false => None,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ForgeError {
    Permanent(String),
    Network(String),
    Other(String),
}

impl ForgeError {
    pub fn exit_code(&self) -> i32 {
        match self {
            ForgeError::Permanent(_) => 5,
            ForgeError::Network(_) => 4,
            ForgeError::Other(_) => 1,
        }
    }

    pub fn message(&self) -> &str {
        match self {
            ForgeError::Permanent(message) | ForgeError::Network(message) | ForgeError::Other(message) => message,
        }
    }
}

impl From<glab::ApiError> for ForgeError {
    fn from(error: glab::ApiError) -> ForgeError {
        match error {
            glab::ApiError::Auth { .. } => ForgeError::Permanent(error.to_string()),
            glab::ApiError::Network(message) => ForgeError::Network(message),
            glab::ApiError::Other(message) => ForgeError::Other(message),
        }
    }
}

#[derive(Clone)]
pub struct CheckContext {
    pub args: CheckArgs,
    pub repo: PathBuf,
    pub state: PathBuf,
    pub project: String,
    pub project_ref: String,
    pub cache: Arc<PrCache>,
}

pub type CheckFuture<'a> = std::pin::Pin<Box<dyn Future<Output = Result<Vec<Event>, ForgeError>> + Send + 'a>>;

pub type LookupFuture<'a> = std::pin::Pin<Box<dyn Future<Output = Result<Option<u64>, ForgeError>> + Send + 'a>>;

pub type SummaryFuture<'a> = std::pin::Pin<Box<dyn Future<Output = Result<Summary, ForgeError>> + Send + 'a>>;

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
    /// None if the forge can serve the repo, else the reason, for example the host of the remote.
    /// It runs git.
    fn unsupported(&self, repo: &Path) -> Option<String>;

    fn check(&self, args: CheckArgs, cache: Arc<PrCache>) -> CheckFuture<'_>;

    fn lookup(&self, repo: PathBuf, branch: String) -> LookupFuture<'_>;

    fn retry_job(&self, repo: PathBuf, job_id: u64) -> JobFuture<'_>;

    fn job(&self, repo: PathBuf, job_id: u64) -> JobFuture<'_>;

    fn summary(&self, args: SummaryArgs) -> SummaryFuture<'_>;
}

pub fn forge_of(dirs: &StateDirs) -> Box<dyn Forge> {
    #[cfg(feature = "test-support")]
    if let Some(dir) = std::env::var_os("KAMAJI_FAKE_FORGE").filter(|value| !value.is_empty()) {
        return Box::new(fake::FakeForge {
            dir: dir.into(),
            forge_dir: dirs.forge.clone(),
        });
    }
    Box::new(Gitlab { dirs: dirs.clone() })
}

async fn repo_summary(args: SummaryArgs) -> Result<Summary, ForgeError> {
    let Some(remote) = tokio::task::block_in_place(|| remote_url(&args.repo)) else {
        return Err(ForgeError::Other(format!("no git remote in {}", args.repo.display())));
    };
    let project = project_of_url(&remote);
    summary::fetch_summary(&project, &uri_encode(&project), &args).await
}

fn project_ref_of(repo: &Path) -> Result<String, ForgeError> {
    let remote = tokio::task::block_in_place(|| remote_url(repo))
        .ok_or_else(|| ForgeError::Other(format!("no git remote in {}", repo.display())))?;
    Ok(uri_encode(&project_of_url(&remote)))
}

pub struct Gitlab {
    pub dirs: StateDirs,
}

#[derive(serde::Deserialize)]
struct GitlabJob {
    id: u64,
    name: String,
    status: String,
    failure_reason: Option<String>,
    web_url: String,
}

impl From<GitlabJob> for JobStatus {
    fn from(job: GitlabJob) -> JobStatus {
        JobStatus {
            id: job.id,
            name: job.name,
            status: match job.status.as_str() {
                "success" => JobState::Passed,
                "failed" => JobState::Failed,
                "canceled" => JobState::Canceled,
                "skipped" => JobState::Skipped,
                "running" | "canceling" => JobState::Running,
                _ => JobState::Pending,
            },
            failure_class: failure_class(job.failure_reason.as_deref()),
            failure_reason: job.failure_reason,
            url: job.web_url,
        }
    }
}

fn failure_class(failure_reason: Option<&str>) -> FailureClass {
    match failure_reason.unwrap_or_default() {
        "runner_system_failure" | "stuck_or_timeout_failure" | "scheduler_failure" | "api_failure" => {
            FailureClass::Runner
        }
        "job_execution_timeout" => FailureClass::Timeout,
        "script_failure" => FailureClass::Script,
        _ => FailureClass::Unknown,
    }
}

fn ci_status(status: &str) -> CiStatus {
    match status {
        "success" => CiStatus::Passed,
        "failed" => CiStatus::Failed,
        "manual" => CiStatus::Held,
        "canceled" => CiStatus::Canceled,
        "skipped" => CiStatus::Skipped,
        _ => CiStatus::Running,
    }
}

async fn gitlab_job(repo: PathBuf, job_id: u64, action: &str, flags: &[&str]) -> Result<JobStatus, ForgeError> {
    need_glab()?;
    let path = format!("projects/{}/jobs/{job_id}{action}", project_ref_of(&repo)?);
    let call = Call {
        dir: repo,
        args: args(&[&[path.as_str()], flags].concat()),
    };
    api_json::<GitlabJob>(call).await.map(JobStatus::from)
}

impl Forge for Gitlab {
    fn unsupported(&self, repo: &Path) -> Option<String> {
        // A repo that git cannot read counts as supported: the check gives its error.
        git(repo, &["remote"])?;
        unsupported_remote(remote_url(repo).as_deref())
    }

    fn check(&self, args: CheckArgs, cache: Arc<PrCache>) -> CheckFuture<'_> {
        Box::pin(async move {
            let result = match preflight(args, &self.dirs, cache).await {
                Ok(ctx) => run_check(&ctx).await,
                Err(error) => Err(error),
            };
            result.map_err(|error| {
                let text = format!("kamaji: {}\n", error.message());
                match error {
                    ForgeError::Permanent(_) => ForgeError::Permanent(text),
                    ForgeError::Network(_) => ForgeError::Network(text),
                    ForgeError::Other(_) => ForgeError::Other(text),
                }
            })
        })
    }

    fn lookup(&self, repo: PathBuf, branch: String) -> LookupFuture<'_> {
        Box::pin(async move { lookup::lookup_pr(&repo, &branch).await })
    }

    fn retry_job(&self, repo: PathBuf, job_id: u64) -> JobFuture<'_> {
        Box::pin(gitlab_job(repo, job_id, "/retry", &["--method", "POST"]))
    }

    fn job(&self, repo: PathBuf, job_id: u64) -> JobFuture<'_> {
        Box::pin(gitlab_job(repo, job_id, "", &[]))
    }

    fn summary(&self, args: SummaryArgs) -> SummaryFuture<'_> {
        Box::pin(repo_summary(args))
    }
}

/// The summary of a forge round, for its checks. The checks of one PR wait for each other, so that
/// the PR has one fetch in the round. The checks of the round also share one successful auth check.
pub struct PrCache {
    pub dir: PathBuf,
    locks: std::sync::Mutex<std::collections::HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    summary: Result<Summary, ForgeError>,
    /// A full round fetches the PR detail of each PR from REST.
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

    pub async fn lock(&self, name: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let lock = {
            let mut locks = self.locks.lock().expect("the lock map is never poisoned");
            locks.entry(name.to_string()).or_default().clone()
        };
        lock.lock_owned().await
    }
}

/// The order of the checks selects the error of a setup with more than one problem.
pub async fn preflight(args: CheckArgs, dirs: &StateDirs, cache: Arc<PrCache>) -> Result<CheckContext, ForgeError> {
    let other = |message: String| ForgeError::Other(message);
    if !on_path("glab") {
        return Err(other("glab is not installed".to_string()));
    }
    let current = std::env::current_dir().map_err(|error| other(error.to_string()))?;
    let repo = match &args.repo {
        Some(repo) => current.join(repo),
        None => current,
    };
    let shown = args.repo.clone().unwrap_or_else(|| repo.clone());
    if !tokio::task::block_in_place(|| git_ok(&repo, &["rev-parse", "--git-dir"])) {
        return Err(other(format!("not a git repo: {}", shown.display())));
    }
    let key = match &args.key {
        Some(key) => key.clone(),
        None => tokio::task::block_in_place(|| watch_key(&repo, args.role(), args.review_pr())).map_err(other)?,
    };
    let state = dirs.forge_state(&key);
    std::fs::create_dir_all(&dirs.forge).map_err(|error| other(format!("{}: {error}", dirs.forge.display())))?;
    authenticate(&repo, &cache).await?;
    if args.reset {
        let _ = std::fs::remove_file(&state);
    }
    let remote = tokio::task::block_in_place(|| remote_url(&repo))
        .ok_or_else(|| other(format!("no git remote in {}", shown.display())))?;
    let project = project_of_url(&remote);
    let project_ref = uri_encode(&project);
    Ok(CheckContext {
        args,
        repo,
        state,
        project,
        project_ref,
        cache,
    })
}

/// One success holds for the whole round: parallel `glab auth status` calls can fail for a moment
/// while glab is logged in. A failure is not permanent, and the next check runs `glab auth status`
/// again.
async fn authenticate(repo: &Path, cache: &PrCache) -> Result<(), ForgeError> {
    const MARKER: &str = "authenticated";
    let _check = cache.lock(MARKER).await;
    let marker = cache.dir.join(MARKER);
    if marker.exists() {
        return Ok(());
    }
    let output = glab::run(repo, &["auth", "status"])
        .await
        .map_err(|error| ForgeError::Other(format!("glab auth status: {error}")))?;
    if output.status.success() {
        let _ = std::fs::write(&marker, "");
        return Ok(());
    }
    let text = [&output.stdout, &output.stderr]
        .iter()
        .map(|bytes| String::from_utf8_lossy(bytes).trim().replace('\n', " "))
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let message = match text.is_empty() {
        true => format!("glab auth status: {}", output.status),
        false => format!("glab auth status: {text}"),
    };
    match is_network_error(&message) {
        true => Err(ForgeError::Network(message)),
        false => Err(ForgeError::Other(message)),
    }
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

fn need_glab() -> Result<(), ForgeError> {
    match on_path("glab") {
        true => Ok(()),
        false => Err(ForgeError::Permanent("glab not installed".to_string())),
    }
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

/// A self-managed GitLab can have any host. The `github` rule also covers GitHub Enterprise and the
/// SSH aliases of GitHub.
fn unsupported_remote(url: Option<&str>) -> Option<String> {
    let host = url
        .filter(|url| !url.starts_with("file://"))
        .and_then(split_remote)
        .map(|(host, _)| host);
    match host {
        Some(host) if host.to_ascii_lowercase().contains("github") => Some(host.to_string()),
        Some(_) => None,
        None => Some("no remote host".to_string()),
    }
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

pub struct Call {
    pub dir: PathBuf,
    pub args: Vec<String>,
}

impl CheckContext {
    pub fn call(&self, items: &[&str]) -> Call {
        Call {
            dir: self.repo.clone(),
            args: args(items),
        }
    }

    /// The first notice of the round goes to the hub.
    pub fn notice(&self, text: String) {
        self.cache.record_notice(text);
    }
}

pub async fn api_json<T: DeserializeOwned>(call: Call) -> Result<T, ForgeError> {
    let output = glab::api(&call.dir, &call.args).await?;
    serde_json::from_slice(&output).map_err(|error| bad_json(&call.args, error))
}

/// With `--paginate`, `glab` prints one array for each page.
pub async fn api_pages<T: DeserializeOwned>(call: Call) -> Result<Vec<T>, ForgeError> {
    let output = glab::api(&call.dir, &call.args).await?;
    let mut items = Vec::new();
    for page in serde_json::Deserializer::from_slice(&output).into_iter::<Vec<T>>() {
        items.extend(page.map_err(|error| bad_json(&call.args, error))?);
    }
    Ok(items)
}

fn bad_json(args: &[String], error: serde_json::Error) -> ForgeError {
    let path = args.first().map(String::as_str).unwrap_or_default();
    ForgeError::Other(format!("{path}: unexpected JSON: {error}"))
}

pub fn args(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| item.to_string()).collect()
}

pub fn all_ok<T>(results: Vec<Result<T, ForgeError>>) -> Result<Vec<T>, ForgeError> {
    results.into_iter().collect()
}

#[derive(serde::Deserialize)]
struct Job {
    id: u64,
    name: String,
    failure_reason: Option<String>,
}

fn failed_jobs_path(project: &str, pipeline: &str) -> String {
    format!("projects/{project}/pipelines/{pipeline}/jobs?scope[]=failed&per_page=100")
}

/// Adds the failed jobs to the events of failed CI. Call this before the state is saved, so that a
/// failed call gives the events again.
pub async fn add_jobs(ctx: &CheckContext, project: &str, mut events: Vec<Event>) -> Result<Vec<Event>, ForgeError> {
    let failed = |event: &Event| event.ci.clone().filter(|_| event.jobs.is_some());
    let calls: Vec<(usize, String)> = events
        .iter()
        .enumerate()
        .filter_map(|(index, event)| Some((index, failed_jobs_path(project, &failed(event)?))))
        .collect();
    let tasks = calls
        .iter()
        .map(|(_, path)| {
            let call = ctx.call(&[path]);
            Box::pin(async move { api_pages::<Job>(call).await }) as glab::Task<_>
        })
        .collect();
    let jobs: Vec<Vec<Job>> = all_ok(glab::parallel(tasks).await)?;
    for ((index, _), mut jobs) in calls.into_iter().zip(jobs) {
        jobs.sort_by(|left, right| (&left.name, left.id).cmp(&(&right.name, right.id)));
        let mut names: Vec<String> = jobs.iter().map(|job| job.name.clone()).collect();
        names.dedup();
        events[index].jobs = Some(names);
        let failed = jobs
            .into_iter()
            .map(|job| FailedJob {
                id: job.id,
                name: job.name,
                failure_class: failure_class(job.failure_reason.as_deref()),
                failure_reason: job.failure_reason,
            })
            .collect();
        events[index].failed = Some(failed);
    }
    Ok(events)
}

pub async fn run_check(ctx: &CheckContext) -> Result<Vec<Event>, ForgeError> {
    match ctx.args.prs.is_empty() {
        true => hub::check_hub(ctx).await,
        false => prs::check_prs(ctx).await,
    }
}

/// The check runs on a copy of the state, so that a debug run takes no events from the daemon.
async fn debug_check(args: CheckArgs) -> Result<Vec<Event>, ForgeError> {
    // A process that ended before the cleanup can leave the folder of a reused PID.
    let base = std::env::temp_dir().join(format!("kamaji-forge-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let result = async {
        let cache = Arc::new(debug_cache(&args, &base).await?);
        // `KAMAJI_FORGE_SAVE`: the forge tests run several checks on one saved state.
        #[cfg(feature = "test-support")]
        if std::env::var_os("KAMAJI_FORGE_SAVE").is_some_and(|value| !value.is_empty()) {
            let ctx = preflight(args, &StateDirs::from_env(), cache).await?;
            return run_check(&ctx).await;
        }
        let ctx = preflight(args, &StateDirs::from_base(&base), cache).await?;
        copy_state(&ctx)?;
        run_check(&ctx).await
    }
    .await;
    let _ = std::fs::remove_dir_all(&base);
    result
}

/// A full round with the summary of the check. The PR files go to `KAMAJI_PR_CACHE`, else to
/// `base`.
async fn debug_cache(args: &CheckArgs, base: &Path) -> Result<PrCache, ForgeError> {
    let dir = match std::env::var_os("KAMAJI_PR_CACHE").filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => base.join("round"),
    };
    std::fs::create_dir_all(&dir).map_err(|error| ForgeError::Other(format!("{}: {error}", dir.display())))?;
    let current = std::env::current_dir().unwrap_or_default();
    let summary = repo_summary(SummaryArgs {
        repo: args.repo.as_ref().map_or(current.clone(), |repo| current.join(repo)),
        prs: args.prs.clone(),
        hub: args.prs.is_empty(),
    })
    .await;
    Ok(PrCache::with_summary(dir, summary, true, base.join("details")))
}

fn copy_state(ctx: &CheckContext) -> Result<(), ForgeError> {
    if ctx.args.reset {
        return Ok(());
    }
    let name = ctx.state.file_name().expect("a state file name");
    let saved = StateDirs::from_env().forge.join(name);
    match std::fs::copy(&saved, &ctx.state) {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(ForgeError::Other(format!("{}: {error}", saved.display()))),
    }
}

pub async fn main(args: Vec<String>) -> i32 {
    let result = match CheckArgs::parse(args) {
        Ok(CheckArgs {
            lookup: Some(branch),
            repo,
            ..
        }) => {
            let current = std::env::current_dir().unwrap_or_default();
            let repo = repo.map_or(current.clone(), |repo| current.join(repo));
            return match lookup::lookup_pr(&repo, &branch).await {
                Ok(number) => {
                    if let Some(number) = number {
                        println!("{number}");
                    }
                    0
                }
                Err(error) => {
                    eprintln!("kamaji: {}", error.message());
                    error.exit_code()
                }
            };
        }
        Ok(args) => debug_check(args).await,
        Err(message) => Err(ForgeError::Other(message)),
    };
    match result {
        Ok(events) => {
            for event in events {
                println!("{}", serde_json::to_string(&event).expect("an event serializes"));
            }
            0
        }
        Err(error) => {
            eprintln!("kamaji: {}", error.message());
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
    fn a_remote_on_github_or_with_no_host_is_unsupported() {
        let no_host = Some("no remote host");
        for (url, reason) in [
            (Some("https://gitlab.com/g/a.git"), None),
            (Some("ssh://git@gitlab.com:22/g/a.git"), None),
            (Some("git@gitlab.com:g/a.git"), None),
            (Some("gitlab-work:g/a.git"), None),
            (Some("https://code.example.com/g/a.git"), None),
            (Some("git@code.example.com:github/a.git"), None),
            (Some("https://github.com/me/a.git"), Some("github.com")),
            (Some("ssh://git@github.com/me/a.git"), Some("github.com")),
            (Some("git@GitHub.com:me/a.git"), Some("GitHub.com")),
            (Some("https://github.example.com/me/a.git"), Some("github.example.com")),
            (Some("git@github.com-work:me/a.git"), Some("github.com-work")),
            (Some("/x/a.git"), no_host),
            (Some("../a.git"), no_host),
            (Some("file:///x/a.git"), no_host),
            (Some("file://localhost/x/a.git"), no_host),
            (None, no_host),
        ] {
            assert_eq!(unsupported_remote(url).as_deref(), reason, "{url:?}");
        }
    }

    #[test]
    fn gitlab_status_gives_the_ci_status() {
        for (status, expected) in [
            ("success", CiStatus::Passed),
            ("failed", CiStatus::Failed),
            ("manual", CiStatus::Held),
            ("canceled", CiStatus::Canceled),
            ("skipped", CiStatus::Skipped),
            ("created", CiStatus::Running),
            ("pending", CiStatus::Running),
            ("running", CiStatus::Running),
            ("canceling", CiStatus::Running),
            ("scheduled", CiStatus::Running),
        ] {
            assert_eq!(ci_status(status), expected, "{status}");
        }
    }

    #[test]
    fn gitlab_failure_reason_gives_the_failure_class() {
        for (reason, expected) in [
            (Some("runner_system_failure"), FailureClass::Runner),
            (Some("stuck_or_timeout_failure"), FailureClass::Runner),
            (Some("scheduler_failure"), FailureClass::Runner),
            (Some("api_failure"), FailureClass::Runner),
            (Some("job_execution_timeout"), FailureClass::Timeout),
            (Some("script_failure"), FailureClass::Script),
            (Some("missing_dependency_failure"), FailureClass::Unknown),
            (None, FailureClass::Unknown),
        ] {
            assert_eq!(failure_class(reason), expected, "{reason:?}");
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
    fn forge_args_strip_the_bang_prefix_of_pr() {
        assert_eq!(parse(&["--pr", "!12"]).unwrap().prs, vec![12]);
        assert_eq!(parse(&["--pr", "x"]).unwrap_err(), "--pr needs a PR number");
    }
}
