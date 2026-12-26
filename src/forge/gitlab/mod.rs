//! The forge of GitLab repos: its answers, its caches, and the map to the neutral types.

pub mod hub;
pub mod lookup;
pub mod prs;
pub mod summary;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::de::DeserializeOwned;

use self::summary::Summary;
use super::ci::{CiStatus, FailureClass};
use super::event::{Event, FailedJob};
use super::{
    CheckArgs, CheckFuture, Forge, ForgeError, JobFuture, JobState, JobStatus, LookupFuture, PrCache, SummaryArgs,
    SummaryFuture, git, git_ok, on_path, project_of_url, remote_url, split_remote, uri_encode,
};
use crate::glab;
use crate::interval::is_network_error;
use crate::key::watch_key;
use crate::paths::StateDirs;

#[derive(Clone)]
struct CheckContext {
    pub args: CheckArgs,
    pub repo: PathBuf,
    pub state: PathBuf,
    pub project: String,
    pub project_ref: String,
    pub cache: Arc<PrCache>,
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

async fn repo_summary(args: SummaryArgs) -> Result<Summary, ForgeError> {
    let Some(remote) = tokio::task::block_in_place(|| remote_url(&args.repo)) else {
        return Err(ForgeError::Other(format!("no git remote in {}", args.repo.display())));
    };
    let project = project_of_url(&remote);
    summary::fetch_summary(&project, &uri_encode(&project), &args).await
}

pub(super) fn project_ref_of(repo: &Path) -> Result<String, ForgeError> {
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

pub(super) fn ci_status(status: &str) -> CiStatus {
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
            result.map_err(ForgeError::into_stderr_line)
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
        Box::pin(async move { repo_summary(args).await.map(super::Summary::Gitlab) })
    }
}

/// The order of the checks selects the error of a setup with more than one problem.
async fn preflight(args: CheckArgs, dirs: &StateDirs, cache: Arc<PrCache>) -> Result<CheckContext, ForgeError> {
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

pub(super) fn need_glab() -> Result<(), ForgeError> {
    match on_path("glab") {
        true => Ok(()),
        false => Err(ForgeError::Permanent("glab not installed".to_string())),
    }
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

pub struct Call {
    pub dir: PathBuf,
    pub args: Vec<String>,
}

impl CheckContext {
    fn summary(&self) -> Result<&Summary, ForgeError> {
        match self.cache.summary()? {
            super::Summary::Gitlab(summary) => Ok(summary),
            super::Summary::Empty => Err(ForgeError::Other("the round has no summary".to_string())),
        }
    }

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

pub(super) fn failed_jobs_path(project: &str, pipeline: &str) -> String {
    format!("projects/{project}/pipelines/{pipeline}/jobs?scope[]=failed&per_page=100")
}

/// Adds the failed jobs to the events of failed CI. Call this before the state is saved, so that a
/// failed call gives the events again.
async fn add_jobs(ctx: &CheckContext, project: &str, mut events: Vec<Event>) -> Result<Vec<Event>, ForgeError> {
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

async fn run_check(ctx: &CheckContext) -> Result<Vec<Event>, ForgeError> {
    match ctx.args.prs.is_empty() {
        true => hub::check_hub(ctx).await,
        false => prs::check_prs(ctx).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
