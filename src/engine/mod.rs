//! Usage: watchd engine [--repo PATH] [--fresh] [--review] [--mr IID]... [--skip-mr IID]...
//!                     [--item-mr IID]...
//!        watchd engine --lookup BRANCH [--repo PATH]
//! One check of the watch daemon. It prints one JSON line for each new event: kind, iid, title,
//! url, actor, detail, branch. With no state file, the check only saves the state. A value that the
//! saved state does not have gives no event at its first check. Exception: in author mode, the
//! first check of an open MR reports a failed pipeline and a conflict.
//! --fresh: delete the state file before the check.
//! --skip-mr: hub mode, an MR with a review watch.
//! --item-mr: hub mode, an MR with a pending item of the hub. The state saves the end time of a
//! merged or closed MR.
//! --lookup: print the open MR of BRANCH, with no check.
//! WATCH_MR_CACHE=DIR: a fetched MR goes to DIR/<project>-<iid>.json, and a later fetch of the MR
//! reads it. Two clones with the same directory name share one DIR.
//!
//! Hub mode (no --mr) watches the project of the repo, for the hub. Events:
//!   kind            when                                          except
//!   todo            a new pending to-do item on an MR             on an MR of the user
//!   opened          a new open MR, of the newest 100              an MR of the user
//!   note            a new comment on an MR of a different         a comment of the user, a system
//!                   person that the user commented on (14 days)   note
//!   reaction        a new reaction on a comment of the user       a reaction of the user
//!   default-failed  a new failed default-branch pipeline          a pipeline id below the saved id,
//!                                                                 for example during a job retry
//! An MR of --skip-mr gives only the review_requested to-do item and the opened event. The agent of
//! the review watch reports the other events.
//! opened: actor is the MR author. todo and opened: author is the MR author, absent if GitLab does
//! not give it. default-failed: iid and title are null, previous is the status of the saved
//! default-branch pipeline or null, and jobs are the names of the failed jobs.
//! A review_requested to-do item gives draft, the draft state of the MR. Later, the first check
//! that sees the MR as not a draft gives a second todo event with waited: true.
//!
//! Author mode (--mr, one for each MR, `!` prefix allowed) watches the MRs of a worktree.
//! Review mode (--review and one --mr) watches one MR for its reviewer. The two modes give the same
//! events. The daemon keeps the events of each mode: see `src/core/filter.rs`. Events:
//!   kind                     when                                       except
//!   pipeline                 the head pipeline failed or passed. A failed
//!                            pipeline has jobs: the names of the failed jobs
//!   comment                  a new comment                              a comment of the user
//!   own-comment              a new comment of the user
//!   reaction                 a new reaction, on the MR or a comment     a reaction of the user
//!   approved, unapproved     an approval added or removed               the user
//!   draft, ready             the draft state changed                    a change of the user
//!   title                    the title changed (detail: new title)      a change of the user
//!   description              the description changed                    a change of the user
//!   labels                   the labels changed (detail: +new, -gone)   a change of the user
//!   conflict                 a merge conflict started
//!   mergeable                the MR became mergeable
//!   merged, closed           the MR was merged or closed                none (the user: own true)
//!   unaddressed              after the other events: each open thread   a thread that the user
//!                            whose last comment is not of the user and  answered last
//!                            has no reaction of the user. you_commented:
//!                            true if the thread has a comment of the user
//!   pushed                   the head changed (old_base, old_head, new_base, new_head). The
//!                            daemon adds local: true if the local branch or its
//!                            reflog has new_head
//!   resolved                 a different user resolved a thread that the user started
//!   no-pipeline              the open MR has no usable pipeline for its head (new_head): no
//!                            pipeline of the head, or a manual, skipped, or canceled one while
//!                            the merge status is ci_must_pass. Only if the head is the same as at
//!                            the last check, and once for each head
//! Comments, reactions, and threads on a diff line also have path and line. The actor of a change
//! is the author of the newest system note of that change, or empty.
//!
//! Pending items. An event that opens an item for the user has the item key in `item`. The
//! `present` list of the state file has the item keys whose cause GitLab still shows. The daemon
//! removes the other items.
//!   item                     event                        present while
//!   todo:<to-do id>          todo                         the to-do item is pending
//!   note:<note id>           note                         the MR is open, the note is not
//!                                                         resolved, the user has no reaction on
//!                                                         it, and the user has no later note on
//!                                                         the MR (at the last notes fetch)
//!   main-failed:<branch>     default-failed               the newest default-branch pipeline
//!                                                         failed
//!   thread:<discussion id>   comment (only if the thread  the open MR has the thread in
//!                            is unaddressed), unaddressed unaddressed
//!   pipeline:<iid>           failed pipeline              the head pipeline of the open MR failed
//!   conflict:<iid>           conflict                     the merge status of the open MR is
//!                                                         conflict or need_rebase
//!   no-pipeline:<iid>        no-pipeline                  the open MR has no usable pipeline for
//!                                                         its head
//!
//! An author watch has its own state for each worktree. A review watch has its own state for each MR.
//! Exit codes: 0 check done, 1 error, 4 network error, 5 permanent error (HTTP 401 or 403, a
//! GraphQL error, an unknown MR, unreadable comments, no glab authentication).

pub mod event;
#[cfg(feature = "test-support")]
pub mod fake;
pub mod hub;
pub mod lookup;
pub mod mrs;
pub mod router;
pub mod state;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::de::DeserializeOwned;

use self::event::{Event, EventKind, FailedJob};
use crate::glab;
use crate::key::{KeyMode, digits, watch_key};
use crate::paths::StateDirs;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct EngineArgs {
    pub repo: Option<PathBuf>,
    pub fresh: bool,
    pub review: bool,
    pub mrs: Vec<u64>,
    pub skip_mrs: Vec<u64>,
    pub item_mrs: Vec<u64>,
    /// With no key, the repo and the mode give the key of the engine state.
    pub key: Option<String>,
    pub lookup: Option<String>,
}

impl EngineArgs {
    /// Callers compare the error texts.
    pub fn parse(args: Vec<String>) -> Result<EngineArgs, String> {
        let mut parsed = EngineArgs::default();
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--repo" => {
                    parsed.repo = Some(args.next().ok_or("--repo needs a path")?.into());
                }
                "--mr" => parsed
                    .mrs
                    .push(mr_number(args.next()).ok_or("--mr needs an MR number")?),
                "--skip-mr" => parsed
                    .skip_mrs
                    .push(mr_number(args.next()).ok_or("--skip-mr needs an MR number")?),
                "--item-mr" => parsed
                    .item_mrs
                    .push(mr_number(args.next()).ok_or("--item-mr needs an MR number")?),
                "--review" => parsed.review = true,
                "--lookup" => parsed.lookup = Some(args.next().ok_or("--lookup needs a branch")?),
                "--fresh" => parsed.fresh = true,
                _ => return Err(format!("unexpected argument: {arg}")),
            }
        }
        if parsed.review && parsed.mrs.len() != 1 {
            return Err("--review needs exactly one --mr".to_string());
        }
        Ok(parsed)
    }

    fn key_mode(&self) -> KeyMode {
        match (self.review, self.mrs.first()) {
            (true, Some(iid)) => KeyMode::Review { iid: *iid },
            (_, Some(_)) => KeyMode::Author,
            (_, None) => KeyMode::Hub,
        }
    }
}

pub fn mr_number(arg: Option<String>) -> Option<u64> {
    let arg = arg?;
    let number = arg.strip_prefix('!').unwrap_or(&arg);
    match digits(number) {
        true => number.parse().ok(),
        false => None,
    }
}

#[derive(Debug)]
pub enum EngineError {
    Permanent(String),
    Network(String),
    Other(String),
}

impl EngineError {
    pub fn exit_code(&self) -> i32 {
        match self {
            EngineError::Permanent(_) => 5,
            EngineError::Network(_) => 4,
            EngineError::Other(_) => 1,
        }
    }

    pub fn message(&self) -> &str {
        match self {
            EngineError::Permanent(message) | EngineError::Network(message) | EngineError::Other(message) => message,
        }
    }
}

impl From<glab::ApiError> for EngineError {
    fn from(error: glab::ApiError) -> EngineError {
        match error {
            glab::ApiError::Auth { .. } => EngineError::Permanent(error.to_string()),
            glab::ApiError::Network(message) => EngineError::Network(message),
            glab::ApiError::Other(message) => EngineError::Other(message),
        }
    }
}

#[derive(Clone)]
pub struct CheckContext {
    pub args: EngineArgs,
    pub repo: PathBuf,
    pub state: PathBuf,
    pub project: String,
    pub project_ref: String,
    pub cache: Option<Arc<MrCache>>,
}

pub type EngineFuture<'a> = std::pin::Pin<Box<dyn Future<Output = Result<Vec<Event>, EngineError>> + Send + 'a>>;

pub type LookupFuture<'a> = std::pin::Pin<Box<dyn Future<Output = Result<Option<u64>, EngineError>> + Send + 'a>>;

pub type JobFuture<'a> = std::pin::Pin<Box<dyn Future<Output = Result<JobStatus, EngineError>> + Send + 'a>>;

#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct JobStatus {
    pub id: u64,
    pub name: String,
    pub status: String,
    pub failure_reason: Option<String>,
}

pub trait Engine: Send + Sync {
    fn check(&self, args: EngineArgs, cache: Arc<MrCache>) -> EngineFuture<'_>;

    fn lookup(&self, repo: PathBuf, branch: String) -> LookupFuture<'_>;

    /// Retries a job of the project of the repo, and gives the new job.
    fn retry_job(&self, repo: PathBuf, job_id: u64) -> JobFuture<'_>;

    fn job(&self, repo: PathBuf, job_id: u64) -> JobFuture<'_>;
}

fn project_ref_of(repo: &Path) -> Result<String, EngineError> {
    let remote = tokio::task::block_in_place(|| remote_url(repo))
        .ok_or_else(|| EngineError::Other(format!("no git remote in {}", repo.display())))?;
    Ok(uri_encode(&project_of_url(&remote)))
}

pub struct GitlabEngine {
    pub dirs: StateDirs,
}

impl Engine for GitlabEngine {
    fn check(&self, args: EngineArgs, cache: Arc<MrCache>) -> EngineFuture<'_> {
        Box::pin(async move {
            let result = match preflight(args, &self.dirs, Some(cache)).await {
                Ok(ctx) => run_check(&ctx).await,
                Err(error) => Err(error),
            };
            result.map_err(|error| {
                let text = format!("watchd: {}\n", error.message());
                match error {
                    EngineError::Permanent(_) => EngineError::Permanent(text),
                    EngineError::Network(_) => EngineError::Network(text),
                    EngineError::Other(_) => EngineError::Other(text),
                }
            })
        })
    }

    fn lookup(&self, repo: PathBuf, branch: String) -> LookupFuture<'_> {
        Box::pin(async move { lookup::lookup_mr(&repo, &branch).await })
    }

    fn retry_job(&self, repo: PathBuf, job_id: u64) -> JobFuture<'_> {
        Box::pin(async move {
            let path = format!("projects/{}/jobs/{job_id}/retry", project_ref_of(&repo)?);
            let call = Call {
                dir: repo,
                args: args(&[&path, "--method", "POST"]),
            };
            api_json(call).await
        })
    }

    fn job(&self, repo: PathBuf, job_id: u64) -> JobFuture<'_> {
        Box::pin(async move {
            let path = format!("projects/{}/jobs/{job_id}", project_ref_of(&repo)?);
            api_json(Call {
                dir: repo,
                args: args(&[&path]),
            })
            .await
        })
    }
}

/// The checks of one MR wait for each other, so that the MR has one fetch in a round.
pub struct MrCache {
    pub dir: PathBuf,
    locks: std::sync::Mutex<std::collections::HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

impl MrCache {
    pub fn new(dir: PathBuf) -> MrCache {
        MrCache {
            dir,
            locks: std::sync::Mutex::default(),
        }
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
pub async fn preflight(
    args: EngineArgs,
    dirs: &StateDirs,
    cache: Option<Arc<MrCache>>,
) -> Result<CheckContext, EngineError> {
    let other = |message: String| EngineError::Other(message);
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
        None => tokio::task::block_in_place(|| watch_key(&repo, &args.key_mode())).map_err(other)?,
    };
    let state = dirs.engine_state(&key);
    std::fs::create_dir_all(&dirs.engine).map_err(|error| other(format!("{}: {error}", dirs.engine.display())))?;
    let authenticated = glab::run(&repo, &["auth", "status"])
        .await
        .is_ok_and(|out| out.status.success());
    if !authenticated {
        return Err(EngineError::Permanent(
            "glab is not authenticated, run: glab auth login".to_string(),
        ));
    }
    if args.fresh {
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

pub fn remote_url(repo: &Path) -> Option<String> {
    git(repo, &["remote", "get-url", "origin"]).or_else(|| {
        let remotes = git(repo, &["remote"])?;
        git(repo, &["remote", "get-url", remotes.lines().next()?])
    })
}

pub fn split_remote(url: &str) -> Option<(&str, &str)> {
    if let Some((scheme, rest)) = url.split_once("://")
        && !scheme.is_empty()
        && scheme.bytes().all(|byte| byte.is_ascii_lowercase() || byte == b'+')
    {
        let (authority, path) = rest.split_once('/')?;
        let host = authority.split_once('@').map_or(authority, |(_, host)| host);
        let host = host.split(':').next().unwrap_or_default();
        return (!host.is_empty()).then_some((host, path));
    }
    let (user, rest) = url.split_once('@')?;
    if user.is_empty() || user.contains(['/', ':']) {
        return None;
    }
    let (host, path) = rest.split_once(':')?;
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
}

pub async fn api_json<T: DeserializeOwned>(call: Call) -> Result<T, EngineError> {
    let output = glab::api(&call.dir, &call.args).await?;
    serde_json::from_slice(&output).map_err(|error| bad_json(&call.args, error))
}

/// With `--paginate`, `glab` prints one array for each page.
pub async fn api_pages<T: DeserializeOwned>(call: Call) -> Result<Vec<T>, EngineError> {
    let output = glab::api(&call.dir, &call.args).await?;
    let mut items = Vec::new();
    for page in serde_json::Deserializer::from_slice(&output).into_iter::<Vec<T>>() {
        items.extend(page.map_err(|error| bad_json(&call.args, error))?);
    }
    Ok(items)
}

fn bad_json(args: &[String], error: serde_json::Error) -> EngineError {
    let path = args.first().map(String::as_str).unwrap_or_default();
    EngineError::Other(format!("{path}: unexpected JSON: {error}"))
}

pub fn args(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| item.to_string()).collect()
}

pub fn all_ok<T>(results: Vec<Result<T, EngineError>>) -> Result<Vec<T>, EngineError> {
    results.into_iter().collect()
}

#[derive(serde::Deserialize)]
struct Job {
    id: u64,
    name: String,
    failure_reason: Option<String>,
}

/// Call this before the state is saved, so that a failed call gives the events again.
pub async fn add_jobs(ctx: &CheckContext, project: &str, mut events: Vec<Event>) -> Result<Vec<Event>, EngineError> {
    let mut calls = Vec::new();
    for (index, event) in events.iter().enumerate() {
        let failed = match event.kind {
            EventKind::Pipeline | EventKind::DefaultFailed => failed_pipeline(&event.detail),
            _ => None,
        };
        if let Some(id) = failed {
            let path = format!("projects/{project}/pipelines/{id}/jobs?scope[]=failed&per_page=100");
            calls.push((index, path));
        }
    }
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
                failure_reason: job.failure_reason,
            })
            .collect();
        events[index].failed = Some(failed);
    }
    Ok(events)
}

fn failed_pipeline(detail: &str) -> Option<&str> {
    let id = detail.strip_prefix("pipeline ")?.strip_suffix(" failed")?;
    match digits(id) {
        true => Some(id),
        false => None,
    }
}

pub async fn run_check(ctx: &CheckContext) -> Result<Vec<Event>, EngineError> {
    match ctx.args.mrs.is_empty() {
        true => hub::check_hub(ctx).await,
        false => mrs::check_mrs(ctx).await,
    }
}

/// The check runs on a copy of the state, so that a debug run takes no events from the daemon.
async fn debug_check(args: EngineArgs, cache: Option<Arc<MrCache>>) -> Result<Vec<Event>, EngineError> {
    // `WATCHD_ENGINE_SAVE`: the engine tests run several checks on one saved state.
    #[cfg(feature = "test-support")]
    if std::env::var_os("WATCHD_ENGINE_SAVE").is_some_and(|value| !value.is_empty()) {
        let ctx = preflight(args, &StateDirs::from_env(), cache).await?;
        return run_check(&ctx).await;
    }
    // A process that ended before the cleanup can leave the folder of a reused PID.
    let base = std::env::temp_dir().join(format!("watchd-engine-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let result = async {
        let ctx = preflight(args, &StateDirs::from_base(&base), cache).await?;
        copy_state(&ctx)?;
        run_check(&ctx).await
    }
    .await;
    let _ = std::fs::remove_dir_all(&base);
    result
}

fn copy_state(ctx: &CheckContext) -> Result<(), EngineError> {
    if ctx.args.fresh {
        return Ok(());
    }
    let name = ctx.state.file_name().expect("a state file name");
    let saved = StateDirs::from_env().engine.join(name);
    match std::fs::copy(&saved, &ctx.state) {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(EngineError::Other(format!("{}: {error}", saved.display()))),
    }
}

pub async fn main(args: Vec<String>) -> i32 {
    let result = match EngineArgs::parse(args) {
        Ok(EngineArgs {
            lookup: Some(branch),
            repo,
            ..
        }) => {
            let current = std::env::current_dir().unwrap_or_default();
            let repo = repo.map_or(current.clone(), |repo| current.join(repo));
            return match lookup::lookup_mr(&repo, &branch).await {
                Ok(iid) => {
                    if let Some(iid) = iid {
                        println!("{iid}");
                    }
                    0
                }
                Err(error) => {
                    eprintln!("watchd: {}", error.message());
                    error.exit_code()
                }
            };
        }
        Ok(args) => {
            let cache = std::env::var_os("WATCH_MR_CACHE").filter(|dir| !dir.is_empty());
            let cache = cache.map(|dir| Arc::new(MrCache::new(PathBuf::from(dir))));
            debug_check(args, cache).await
        }
        Err(message) => Err(EngineError::Other(message)),
    };
    match result {
        Ok(events) => {
            for event in events {
                println!("{}", serde_json::to_string(&event).expect("an event serializes"));
            }
            0
        }
        Err(error) => {
            eprintln!("watchd: {}", error.message());
            error.exit_code()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<EngineArgs, String> {
        EngineArgs::parse(args.iter().map(|a| a.to_string()).collect())
    }

    #[test]
    fn engine_args_reject_review_without_exactly_one_mr() {
        assert_eq!(parse(&["--review"]).unwrap_err(), "--review needs exactly one --mr");
        assert_eq!(
            parse(&["--review", "--mr", "5", "--mr", "6"]).unwrap_err(),
            "--review needs exactly one --mr"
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
        assert_eq!(split_remote("/tmp/repo"), None);
    }

    #[test]
    fn remote_url_falls_back_to_the_first_remote() {
        let repo = std::env::temp_dir().join(format!("watchd-remote-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&repo);
        std::fs::create_dir_all(&repo).unwrap();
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
    fn engine_args_strip_the_bang_prefix_of_mr() {
        assert_eq!(parse(&["--mr", "!12"]).unwrap().mrs, vec![12]);
        assert_eq!(parse(&["--mr", "x"]).unwrap_err(), "--mr needs an MR number");
    }
}
