//! The GitLab commands of the agents: `pr show`, `pr fetch`, and `pipeline failed-logs`. They only
//! read GitLab and need no daemon.
//! Exit codes: 0 ok, 1 other error, 2 no open PR, 3 more than one open PR, 4 no glab or no
//! permission, 5 network error.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    Call, ForgeError, api_json, api_pages, args, on_path, project_of_url, remote_name, remote_url, uri_encode,
};
use crate::glab;
use crate::key::digits;
use crate::local::{FETCH_TIMEOUT, FetchError, fetch_from, git, list_worktrees};

const OTHER: i32 = 1;
const NO_PR: i32 = 2;
const SEVERAL_PRS: i32 = 3;
const NO_ACCESS: i32 = 4;
const NETWORK: i32 = 5;

struct Failure {
    code: i32,
    message: String,
}

impl Failure {
    fn new(code: i32, message: impl Into<String>) -> Failure {
        Failure {
            code,
            message: message.into(),
        }
    }

    fn other(message: impl Into<String>) -> Failure {
        Failure::new(OTHER, message)
    }
}

impl From<ForgeError> for Failure {
    fn from(error: ForgeError) -> Failure {
        match error {
            ForgeError::Permanent(message) => Failure::new(NO_ACCESS, message),
            ForgeError::Network(message) => Failure::new(NETWORK, message),
            ForgeError::Other(message) => Failure::other(message),
        }
    }
}

fn finish(result: Result<String, Failure>) -> i32 {
    match result {
        Ok(text) => {
            println!("{text}");
            0
        }
        Err(failure) => {
            eprintln!("watchd: {}", failure.message);
            failure.code
        }
    }
}

/// `pr show URL|NUMBER|BRANCH` or `pr fetch BRANCH`.
pub async fn pr(args: Vec<String>) -> i32 {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    finish(match args[..] {
        ["show", target] if !target.is_empty() => show(Path::new("."), target).await,
        ["fetch", branch] if !branch.is_empty() => fetch(Path::new("."), branch).await,
        _ => Err(Failure::other(
            "usage: watchd pr show <URL | number | branch>, or watchd pr fetch <branch>",
        )),
    })
}

/// `pipeline failed-logs PIPELINE_ID`.
pub async fn pipeline(args: Vec<String>) -> i32 {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    finish(match args[..] {
        ["failed-logs", id] if digits(id) => failed_logs(Path::new("."), id).await,
        _ => Err(Failure::other("usage: watchd pipeline failed-logs <pipeline id>")),
    })
}

fn need_glab() -> Result<(), Failure> {
    match on_path("glab") {
        true => Ok(()),
        false => Err(Failure::new(NO_ACCESS, "glab not installed")),
    }
}

/// The project of the repo, as a part of an API path.
fn project_of(repo: &Path) -> Result<String, Failure> {
    let remote = remote_url(repo).ok_or_else(|| Failure::other("no git remote in the current folder"))?;
    Ok(uri_encode(&project_of_url(&remote)))
}

fn call(repo: &Path, path: &str) -> Call {
    Call {
        dir: repo.to_path_buf(),
        args: args(&[path]),
    }
}

#[derive(Deserialize)]
struct User {
    username: String,
}

#[derive(Deserialize)]
struct HeadPipeline {
    status: String,
}

#[derive(Deserialize)]
struct Mr {
    iid: u64,
    title: String,
    source_branch: String,
    target_branch: String,
    web_url: String,
    state: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    labels: Vec<String>,
    author: Option<User>,
    #[serde(default)]
    assignees: Vec<User>,
    head_pipeline: Option<HeadPipeline>,
    description: Option<String>,
}

#[derive(Serialize)]
struct ShownPr {
    iid: u64,
    title: String,
    project_path: String,
    source_branch: String,
    target_branch: String,
    web_url: String,
    state: String,
    draft: bool,
    labels: Vec<String>,
    author: Option<String>,
    assignees: Vec<String>,
    pipeline_status: String,
    description: String,
}

impl From<Mr> for ShownPr {
    fn from(mr: Mr) -> ShownPr {
        let link = LINK.captures(&mr.web_url);
        ShownPr {
            iid: mr.iid,
            title: mr.title,
            project_path: link.map(|link| link[1].to_string()).unwrap_or_default(),
            source_branch: mr.source_branch,
            target_branch: mr.target_branch,
            web_url: mr.web_url,
            state: mr.state,
            draft: mr.draft,
            labels: mr.labels,
            author: mr.author.map(|user| user.username),
            assignees: mr.assignees.into_iter().map(|user| user.username).collect(),
            pipeline_status: mr.head_pipeline.map_or_else(|| "n/a".to_string(), |head| head.status),
            description: mr.description.unwrap_or_default(),
        }
    }
}

static LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new("^https?://[^/]+/(.+)/-/(merge_requests|pipelines|jobs)/([0-9]+)").expect("a valid regex")
});

/// A PR pipeline runs on a ref of the PR, not on its branch.
static PR_REF: LazyLock<Regex> = LazyLock::new(|| Regex::new("^refs/merge-requests/([0-9]+)/").expect("a valid regex"));

async fn show(repo: &Path, target: &str) -> Result<String, Failure> {
    need_glab()?;
    let (project, iid) = if let Some(link) = LINK.captures(target) {
        let project = uri_encode(&link[1]);
        let iid = match &link[2] {
            "merge_requests" => link[3].to_string(),
            kind => iid_of_run(repo, &project, kind, &link[3]).await?,
        };
        (project, iid)
    } else if target.starts_with("http://") || target.starts_with("https://") {
        return Err(Failure::other(format!(
            "could not parse the MR, pipeline, or job URL: {target}"
        )));
    } else {
        let project = project_of(repo)?;
        let number = target.strip_prefix('!').unwrap_or(target);
        let iid = match digits(number) {
            true => number.to_string(),
            false => iid_of_branch(repo, &project, target).await?,
        };
        (project, iid)
    };
    let mr: Mr = api_json(call(repo, &format!("projects/{project}/merge_requests/{iid}"))).await?;
    Ok(serde_json::to_string_pretty(&ShownPr::from(mr)).expect("a PR serializes"))
}

/// The PR of a pipeline or a job. `kind` is `pipelines` or `jobs`.
async fn iid_of_run(repo: &Path, project: &str, kind: &str, id: &str) -> Result<String, Failure> {
    #[derive(Deserialize)]
    struct Run {
        #[serde(rename = "ref")]
        reference: String,
    }
    let run: Run = api_json(call(repo, &format!("projects/{project}/{kind}/{id}"))).await?;
    match PR_REF.captures(&run.reference) {
        Some(reference) => Ok(reference[1].to_string()),
        None => iid_of_branch(repo, project, &run.reference).await,
    }
}

async fn iid_of_branch(repo: &Path, project: &str, branch: &str) -> Result<String, Failure> {
    #[derive(Deserialize)]
    struct OpenPr {
        iid: u64,
        title: String,
        web_url: String,
    }
    let path = format!(
        "projects/{project}/merge_requests?source_branch={}&state=opened",
        uri_encode(branch)
    );
    let open: Vec<OpenPr> = api_pages(call(repo, &path)).await?;
    match &open[..] {
        [] => Err(Failure::new(NO_PR, format!("no open MR for branch '{branch}'"))),
        [pr] => Ok(pr.iid.to_string()),
        prs => {
            let lines: String = prs
                .iter()
                .map(|pr| format!("\n  !{}: {} ({})", pr.iid, pr.title, pr.web_url))
                .collect();
            let text = format!("more than one open MR for branch '{branch}':{lines}");
            Err(Failure::new(SEVERAL_PRS, text))
        }
    }
}

/// Moves the local branch to the remote tip, with no checkout in the current worktree. Local commits
/// that are not on the remote stay.
async fn fetch(repo: &Path, branch: &str) -> Result<String, Failure> {
    git(repo, &["rev-parse", "--git-dir"]).map_err(|_| Failure::other("not in a git repo"))?;
    let remote = remote_name(repo).ok_or_else(|| Failure::other("no git remote in the current folder"))?;
    fetch_from(repo, &remote, branch, FETCH_TIMEOUT)
        .await
        .map_err(|error| match error {
            FetchError::Network(text) => Failure::new(NETWORK, text),
            FetchError::Other(text) => Failure::other(text),
        })?;

    let tip = format!("{remote}/{branch}");
    let local_ref = format!("refs/heads/{branch}");
    let remote_ref = format!("refs/remotes/{tip}");
    let is_ancestor = |old: &str, new: &str| git(repo, &["merge-base", "--is-ancestor", old, new]).is_ok();
    if git(repo, &["show-ref", "--verify", "--quiet", &local_ref]).is_err() {
        git(repo, &["branch", "--quiet", "--track", branch, &tip]).map_err(Failure::other)?;
    } else if is_ancestor(&local_ref, &remote_ref) {
        match checkout_of(repo, branch)? {
            Some(checkout) => {
                git(&checkout, &["merge", "--ff-only", "--quiet", &tip]).map_err(|error| {
                    let checkout = checkout.display();
                    Failure::other(format!(
                        "could not fast-forward {branch} in {checkout} to {tip}: {error}"
                    ))
                })?;
            }
            None => {
                git(repo, &["branch", "--quiet", "--force", branch, &tip]).map_err(Failure::other)?;
            }
        }
    } else if !is_ancestor(&remote_ref, &local_ref) {
        return Err(Failure::other(format!(
            "local {branch} and {tip} diverged, reconcile them and re-run"
        )));
    }
    Ok(serde_json::json!({ "remote": remote, "source_branch": branch }).to_string())
}

fn checkout_of(repo: &Path, branch: &str) -> Result<Option<PathBuf>, Failure> {
    let worktrees = list_worktrees(repo).map_err(Failure::other)?;
    let checkout = worktrees
        .into_iter()
        .find(|worktree| worktree.branch.as_deref() == Some(branch));
    Ok(checkout.map(|worktree| worktree.path))
}

#[derive(Deserialize)]
struct Job {
    id: u64,
    name: String,
    stage: Option<String>,
    failure_reason: Option<String>,
    allow_failure: Option<bool>,
    web_url: Option<String>,
    started_at: Option<String>,
    finished_at: Option<String>,
    duration: Option<f64>,
}

#[derive(Serialize)]
struct FailedJob {
    id: u64,
    name: String,
    stage: Option<String>,
    failure_reason: Option<String>,
    allow_failure: Option<bool>,
    web_url: Option<String>,
    started_at: Option<String>,
    finished_at: Option<String>,
    duration: f64,
    verdict: &'static str,
    action: &'static str,
}

impl From<Job> for FailedJob {
    fn from(job: Job) -> FailedJob {
        let (verdict, action) = verdict_of(job.failure_reason.as_deref());
        FailedJob {
            id: job.id,
            name: job.name,
            stage: job.stage,
            failure_reason: job.failure_reason,
            allow_failure: job.allow_failure,
            web_url: job.web_url,
            started_at: job.started_at,
            finished_at: job.finished_at,
            duration: job.duration.unwrap_or_default(),
            verdict,
            action,
        }
    }
}

impl FailedJob {
    fn needs_trace(&self) -> bool {
        matches!(self.verdict, "needs-analysis" | "unknown")
    }
}

/// The verdict and the action.
fn verdict_of(failure_reason: Option<&str>) -> (&'static str, &'static str) {
    match failure_reason.unwrap_or_default() {
        "script_failure" => ("needs-analysis", "analyze"),
        "stuck_or_timeout_failure" => ("infra-stall", "retry"),
        "runner_system_failure" | "scheduler_failure" | "archived_failure" => ("infra", "retry"),
        "job_execution_timeout" => ("hit-timeout", "retry-or-raise-limit"),
        "api_failure" => ("api-hiccup", "retry"),
        "missing_dependency_failure" => ("upstream-failed", "fix-upstream"),
        _ => ("unknown", "analyze"),
    }
}

/// The failed jobs as JSON, then the parts of the trace of each job whose failure reason does not
/// show the cause.
async fn failed_logs(repo: &Path, pipeline: &str) -> Result<String, Failure> {
    need_glab()?;
    let project = project_of(repo)?;
    let jobs = failed_jobs(repo, &project, pipeline).await?;
    let jobs: Vec<FailedJob> = jobs.into_iter().map(FailedJob::from).collect();
    let unclear: Vec<&FailedJob> = jobs.iter().filter(|job| job.needs_trace()).collect();
    let traces = unclear
        .iter()
        .map(|job| {
            let (repo, project, id) = (repo.to_path_buf(), project.clone(), job.id);
            Box::pin(async move { save_trace(&repo, &project, id).await }) as glab::Task<Trace>
        })
        .collect();
    let mut text = serde_json::to_string_pretty(&jobs).expect("the jobs serialize");
    for (job, trace) in unclear.iter().zip(glab::parallel(traces).await) {
        text += &format!("\n\n== job {} {} ==\n", job.id, job.name);
        // A missing trace must not hide the other jobs.
        text += &match trace {
            Ok((path, trace)) => format!("== trace: {} ==\n\n{}", path.display(), signals(&trace)),
            Err(message) => format!("(no trace: {message})"),
        };
    }
    Ok(text)
}

/// Network errors of GitLab are often short.
async fn failed_jobs(repo: &Path, project: &str, pipeline: &str) -> Result<Vec<Job>, ForgeError> {
    let path = format!("projects/{project}/pipelines/{pipeline}/jobs?scope[]=failed&per_page=100");
    for _ in 0..2 {
        match api_pages(call(repo, &path)).await {
            Err(ForgeError::Network(_)) => tokio::time::sleep(Duration::from_secs(1)).await,
            result => return result,
        }
    }
    api_pages(call(repo, &path)).await
}

/// The file and the text of a trace, or the error text.
type Trace = Result<(PathBuf, String), String>;

/// Saves the trace to a file, so that an agent can read more than the signals.
async fn save_trace(repo: &Path, project: &str, job: u64) -> Trace {
    let output = glab::api(repo, &args(&[&format!("projects/{project}/jobs/{job}/trace")]))
        .await
        .map_err(|error| error.to_string())?;
    let trace = String::from_utf8_lossy(&output).trim_end_matches('\n').to_string();
    if trace.is_empty() {
        return Err("it is empty".to_string());
    }
    let is_error = serde_json::from_str::<Value>(&trace).is_ok_and(|json| json.get("message").is_some());
    if is_error || (trace.len() == 3 && digits(&trace)) {
        return Err(trace);
    }
    let path = std::env::temp_dir().join(format!("gl-trace-{job}.log"));
    std::fs::write(&path, &trace).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok((path, trace))
}

static HOT_LINE: LazyLock<Regex> = LazyLock::new(|| {
    let words = "error|fail(ed|ure)?|exception|fatal|panic|traceback|killed|exited with code [^0]";
    Regex::new(&format!(r"(?i)(^|\s)({words})")).expect("a valid regex")
});

/// GitLab writes `$ ` before each command, often after a terminal color code.
static STEP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\x1b\[[0-9;]*[A-Za-z])*\s*\$ ").expect("a valid regex"));

static COLOR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[[0-9;]*[A-Za-z]").expect("a valid regex"));

const TAIL_LINES: usize = 200;
const HOT_LINES: usize = 60;

/// The parts of a trace that an agent reads in place of the full log. The line numbers are for a look
/// at the saved file.
fn signals(trace: &str) -> String {
    let lines: Vec<&str> = trace.split('\n').collect();
    let matches = |pattern: &Regex| -> Vec<String> {
        let numbered = lines.iter().enumerate();
        numbered
            .filter(|(_, line)| pattern.is_match(line))
            .map(|(index, line)| format!("{}:{line}", index + 1))
            .collect()
    };
    let section = |lines: &[String]| match lines.is_empty() {
        true => "(none)".to_string(),
        false => lines.join("\n"),
    };
    let hot = matches(&HOT_LINE);
    let steps: Vec<String> = matches(&STEP)
        .iter()
        .map(|line| COLOR.replace_all(line, "").into_owned())
        .collect();
    format!(
        "== tail (last {TAIL_LINES}) ==\n{}\n\n== hot lines (line:match, last {HOT_LINES}) ==\n{}\n\n\
         == step boundaries ($ cmd) ==\n{}",
        lines[lines.len().saturating_sub(TAIL_LINES)..].join("\n"),
        section(&hot[hot.len().saturating_sub(HOT_LINES)..]),
        section(&steps),
    )
}
