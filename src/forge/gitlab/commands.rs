//! The GitLab part of the commands of the agents.

use std::path::Path;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::lookup::open_prs;
use super::{Call, api_json, api_pages, args, ci_status, failed_jobs_path, need_glab, project_ref_of};
use crate::forge::commands::{BranchPr, CommandMark, SavedLog, ShownPr, only_pr, save_log, shown_log};
use crate::forge::failure::Failure;
use crate::forge::kind::ForgeKind;
use crate::forge::{ForgeError, uri_encode};
use crate::glab;
use crate::key::digits;
use crate::parallel::{Task, parallel};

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

impl From<Mr> for ShownPr {
    fn from(mr: Mr) -> ShownPr {
        let link = LINK.captures(&mr.web_url);
        ShownPr {
            number: mr.iid,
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
            ci_status: mr
                .head_pipeline
                .map_or("none", |head| ci_status(&head.status).as_str())
                .to_string(),
            description: mr.description.unwrap_or_default(),
        }
    }
}

static LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new("^https?://[^/]+/(.+)/-/(merge_requests|pipelines|jobs)/([0-9]+)").expect("a valid regex")
});

/// A PR pipeline runs on a ref of the PR, not on its branch.
static PR_REF: LazyLock<Regex> = LazyLock::new(|| Regex::new("^refs/merge-requests/([0-9]+)/").expect("a valid regex"));

pub(in crate::forge) async fn show(repo: &Path, target: &str) -> Result<ShownPr, Failure> {
    need_glab()?;
    let (project, iid) = if let Some(link) = LINK.captures(target) {
        let project = uri_encode(&link[1]);
        let iid = match &link[2] {
            "merge_requests" => link[3].to_string(),
            kind => iid_of_run(repo, &project, kind, &link[3]).await?,
        };
        (project, iid)
    } else if target.contains("://") {
        return Err(Failure::other(format!(
            "could not parse the MR, pipeline, or job URL: {target}"
        )));
    } else {
        let project = project_ref_of(repo)?;
        let number = target.strip_prefix(['!', '#']).unwrap_or(target);
        let iid = match digits(number) {
            true => number.to_string(),
            false => iid_of_branch(repo, &project, target).await?,
        };
        (project, iid)
    };
    let mr: Mr = api_json(call(repo, &format!("projects/{project}/merge_requests/{iid}"))).await?;
    Ok(ShownPr::from(mr))
}

pub(in crate::forge) async fn user(repo: &Path) -> Result<String, Failure> {
    let user: User = api_json(call(repo, "user")).await?;
    Ok(user.username)
}

pub(in crate::forge) async fn merged(repo: &Path, branch: &str, commit: &str) -> Result<Option<u64>, Failure> {
    #[derive(Deserialize)]
    struct CommitMr {
        iid: u64,
        state: String,
        source_branch: String,
        /// The head.
        sha: String,
    }
    need_glab()?;
    let path = format!(
        "projects/{}/repository/commits/{commit}/merge_requests",
        project_ref_of(repo)?
    );
    let mrs: Vec<CommitMr> = api_json(call(repo, &path)).await?;
    let mut mrs = mrs.into_iter();
    let merged = mrs.find(|mr| mr.state == "merged" && mr.source_branch == branch && mr.sha == commit);
    Ok(merged.map(|mr| mr.iid))
}

/// `kind` is `pipelines` or `jobs`.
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
    let open = open_prs(repo, project, branch).await?.into_iter();
    let open: Vec<BranchPr> = open
        .map(|pr| BranchPr {
            number: pr.iid,
            title: pr.title,
            url: pr.web_url,
        })
        .collect();
    Ok(only_pr(ForgeKind::Gitlab, branch, &open)?.to_string())
}

#[derive(Serialize, Deserialize)]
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
    #[serde(flatten)]
    job: Job,
    verdict: &'static str,
    action: &'static str,
}

impl From<Job> for FailedJob {
    fn from(mut job: Job) -> FailedJob {
        let (verdict, action) = verdict_of(job.failure_reason.as_deref());
        job.duration.get_or_insert_default();
        FailedJob { job, verdict, action }
    }
}

impl FailedJob {
    fn needs_trace(&self) -> bool {
        matches!(self.verdict, "needs-analysis" | "unknown")
    }
}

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

pub(in crate::forge) async fn failed_logs(repo: &Path, pipeline: &str) -> Result<String, Failure> {
    need_glab()?;
    let project = project_ref_of(repo)?;
    let jobs = failed_jobs(repo, &project, pipeline).await?;
    let jobs: Vec<FailedJob> = jobs.into_iter().map(FailedJob::from).collect();
    let unclear: Vec<&FailedJob> = jobs.iter().filter(|job| job.needs_trace()).collect();
    let traces = unclear
        .iter()
        .map(|job| {
            let (repo, project, id) = (repo.to_path_buf(), project.clone(), job.job.id);
            Box::pin(async move { save_trace(&repo, &project, id).await }) as Task<SavedLog>
        })
        .collect();
    let mut text = serde_json::to_string_pretty(&jobs).expect("the jobs serialize");
    for (job, trace) in unclear.iter().zip(parallel(traces).await) {
        text += &shown_log(
            &format!("job {} {}", job.job.id, job.job.name),
            "trace",
            trace,
            &COMMAND,
        );
    }
    Ok(text)
}

/// Network errors of GitLab are often short.
async fn failed_jobs(repo: &Path, project: &str, pipeline: &str) -> Result<Vec<Job>, ForgeError> {
    let path = failed_jobs_path(project, pipeline);
    for _ in 0..2 {
        match api_pages(call(repo, &path)).await {
            Err(ForgeError::Network(_)) => tokio::time::sleep(Duration::from_secs(1)).await,
            result => return result,
        }
    }
    api_pages(call(repo, &path)).await
}

async fn save_trace(repo: &Path, project: &str, job: u64) -> SavedLog {
    let output = glab::api(repo, &args(&[&format!("projects/{project}/jobs/{job}/trace")]))
        .await
        .map_err(|error| error.to_string())?;
    let trace = String::from_utf8_lossy(&output).trim_end_matches('\n').to_string();
    let is_error = serde_json::from_str::<Value>(&trace).is_ok_and(|json| json.get("message").is_some());
    if is_error || (trace.len() == 3 && digits(&trace)) {
        return Err(trace);
    }
    save_log(&format!("gl-trace-{job}.log"), trace)
}

/// GitLab writes `$ ` before each command, often after a terminal color code.
static STEP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\x1b\[[0-9;]*[A-Za-z])*\s*\$ ").expect("a valid regex"));

const COMMAND: CommandMark = CommandMark {
    pattern: &STEP,
    shown: "$ cmd",
};
