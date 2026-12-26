//! The GitHub part of the commands of the agents.

use std::path::Path;
use std::sync::{Arc, LazyLock};

use regex::Regex;
use serde::{Deserialize, Serialize};

use super::ci::{CommitCi, JobFailure};
use super::jobs::{Job, failed_jobs, fetch_run, jobs_with_failures};
use super::summary::{fetch_commit, fetch_failures};
use super::{Login, Project, open_prs};
use crate::forge::ci::FailureClass;
use crate::forge::commands::{BranchPr, CommandMark, SavedLog, ShownPr, is_commit, only_pr, save_log, shown_log};
use crate::forge::failure::Failure;
use crate::forge::kind::ForgeKind;
use crate::forge::{ForgeError, uri_encode};
use crate::gh::Gh;
use crate::key::digits;
use crate::parallel::{Task, parallel};
use crate::platform::utc_milliseconds;

static LINK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("^https?://[^/]+/([^/]+/[^/]+)/(pull|actions/runs)/([0-9]+)").expect("a valid regex"));

#[derive(Deserialize)]
struct Pull {
    number: u64,
    title: String,
    state: String,
    merged: bool,
    #[serde(default)]
    draft: bool,
    html_url: String,
    user: Option<Login>,
    body: Option<String>,
    head: Side,
    base: Side,
    labels: Vec<Label>,
    assignees: Vec<Login>,
}

#[derive(Deserialize)]
struct Side {
    #[serde(rename = "ref")]
    branch: String,
    #[serde(default)]
    sha: String,
}

#[derive(Deserialize)]
struct Label {
    name: String,
}

async fn fetch_pull(gh: &Gh, repo: &Path, target: &str) -> Result<(Project, Pull), Failure> {
    let number_of = |digits: &str| -> Result<u64, Failure> {
        let too_large = |error| Failure::other(format!("{digits}: {error}"));
        digits.parse().map_err(too_large)
    };
    let (project, number) = if let Some(link) = LINK.captures(target) {
        let project = Project::parse(&link[1]).expect("the pattern has an owner and a name");
        let id = number_of(&link[3])?;
        let number = match &link[2] {
            "pull" => id,
            _ => number_of_run(gh, &project, id).await?,
        };
        (project, number)
    } else if target.contains("://") {
        let text = format!("could not parse the PR, run, or job URL: {target}");
        return Err(Failure::other(text));
    } else {
        let project = Project::of_repo(repo)?;
        let text = target.strip_prefix(['#', '!']).unwrap_or(target);
        let number = match digits(text) {
            true => number_of(text)?,
            false => {
                let owner = project.present_owner(gh).await?;
                number_of_branch(gh, &project, &owner, target).await?
            }
        };
        (project, number)
    };
    let path = project.rest(&format!("pulls/{number}"));
    let pull = gh.get_json(&path).await.map_err(ForgeError::from)?;
    Ok((project, pull))
}

pub(in crate::forge) async fn author(repo: &Path, branch: &str) -> Result<Option<String>, Failure> {
    let (_, pull) = fetch_pull(&Gh::default(), repo, branch).await?;
    Ok(pull.user.map(|user| user.login))
}

pub(in crate::forge) async fn show(repo: &Path, target: &str) -> Result<ShownPr, Failure> {
    let gh = Gh::default();
    let (project, pull) = fetch_pull(&gh, repo, target).await?;
    let ci = commit_ci(&gh, &project, &pull.head.sha).await?;
    Ok(ShownPr {
        number: pull.number,
        title: pull.title,
        project_path: format!("{}/{}", project.owner, project.name),
        source_branch: pull.head.branch,
        target_branch: pull.base.branch,
        web_url: pull.html_url,
        state: match (pull.merged, pull.state.as_str()) {
            (true, _) => "merged",
            (false, "open") => "opened",
            (false, _) => "closed",
        }
        .to_string(),
        draft: pull.draft,
        labels: pull.labels.into_iter().map(|label| label.name).collect(),
        author: pull.user.map(|user| user.login),
        assignees: pull.assignees.into_iter().map(|user| user.login).collect(),
        ci_status: ci.map_or("none", |ci| ci.status.as_str()).to_string(),
        description: pull.body.unwrap_or_default(),
    })
}

pub(in crate::forge) async fn user() -> Result<String, Failure> {
    let user: Login = Gh::default().get_json("user").await.map_err(ForgeError::from)?;
    Ok(user.login)
}

pub(in crate::forge) async fn merged(repo: &Path, branch: &str, commit: &str) -> Result<Option<u64>, Failure> {
    #[derive(Deserialize)]
    struct ClosedPr {
        number: u64,
        /// None for a PR that was closed with no merge.
        merged_at: Option<String>,
        head: Side,
    }
    let gh = Gh::default();
    let project = Project::of_repo(repo)?;
    let owner = project.present_owner(&gh).await?;
    let head = uri_encode(&format!("{owner}:{branch}"));
    let path = format!("pulls?state=closed&head={head}&sort=updated&direction=desc&per_page=100");
    let closed: Vec<ClosedPr> = gh.get_json(&project.rest(&path)).await.map_err(ForgeError::from)?;
    let mut closed = closed.into_iter();
    let merged = closed.find(|pr| pr.merged_at.is_some() && pr.head.sha == commit);
    Ok(merged.map(|pr| pr.number))
}

async fn number_of_run(gh: &Gh, project: &Project, run_id: u64) -> Result<u64, Failure> {
    let run = fetch_run(gh, project, run_id).await?;
    if let [pr] = &run.pull_requests[..] {
        return Ok(pr.number);
    }
    let branch = run.head_branch.unwrap_or_default();
    let owner = match run.head_repository {
        Some(repo) => repo.owner.login,
        None => project.present_owner(gh).await?,
    };
    number_of_branch(gh, project, &owner, &branch).await
}

/// `owner` has the branch: with a fork, it is not the owner of the project.
async fn number_of_branch(gh: &Gh, project: &Project, owner: &str, branch: &str) -> Result<u64, Failure> {
    let open = open_prs(gh, project, owner, branch).await?;
    let open: Vec<BranchPr> = open
        .into_iter()
        .map(|pr| BranchPr {
            number: pr.number,
            title: pr.title,
            url: pr.html_url,
        })
        .collect();
    only_pr(ForgeKind::Github, branch, &open)
}

async fn commit_ci(gh: &Gh, project: &Project, sha: &str) -> Result<Option<CommitCi>, ForgeError> {
    let commit = fetch_commit(gh, project, sha).await?;
    let failures = fetch_failures(gh, &commit.canceled_jobs()).await?;
    Ok(commit.ci(&failures))
}

/// `stage` is the workflow. The fields are the ones of a GitLab job.
#[derive(Serialize)]
struct ShownJob {
    id: u64,
    name: String,
    stage: Option<String>,
    failure_reason: Option<String>,
    web_url: Option<String>,
    started_at: Option<String>,
    finished_at: Option<String>,
    duration: f64,
    verdict: &'static str,
    action: &'static str,
}

fn verdict_of(class: FailureClass) -> (&'static str, &'static str) {
    match class {
        FailureClass::Script => ("needs-analysis", "analyze"),
        FailureClass::Runner => ("infra", "retry"),
        FailureClass::Timeout => ("hit-timeout", "retry-or-raise-limit"),
        FailureClass::Canceled | FailureClass::Unknown => ("unknown", "analyze"),
    }
}

fn needs_log(class: FailureClass) -> bool {
    match class {
        FailureClass::Script | FailureClass::Canceled | FailureClass::Unknown => true,
        FailureClass::Runner | FailureClass::Timeout => false,
    }
}

impl ShownJob {
    fn new(job: &Job, failure: &JobFailure) -> ShownJob {
        let (verdict, action) = verdict_of(failure.class);
        let time = |text: &Option<String>| utc_milliseconds(text.as_deref()?);
        let milliseconds = time(&job.completed_at).zip(time(&job.started_at));
        ShownJob {
            id: job.id,
            name: job.name.clone(),
            stage: job.workflow_name.clone(),
            failure_reason: failure.reason.clone(),
            web_url: job.html_url.clone(),
            started_at: job.started_at.clone(),
            finished_at: job.completed_at.clone(),
            duration: milliseconds.map_or(0.0, |(end, start)| (end - start) as f64 / 1000.0),
            verdict,
            action,
        }
    }
}

/// `id` is a full commit SHA or the id of a workflow run.
pub(in crate::forge) async fn failed_logs(repo: &Path, id: &str) -> Result<String, Failure> {
    let gh = Arc::new(Gh::default());
    let project = Project::of_repo(repo)?;
    let mut other_checks = String::new();
    let jobs = match is_commit(id) {
        true => {
            let ci = commit_ci(&gh, &project, id).await?;
            let mut job_ids = Vec::new();
            for check in ci.into_iter().flat_map(|ci| ci.failed) {
                match check.job {
                    Some(job) => job_ids.push(job.id),
                    None => {
                        let url = check.url.as_deref().unwrap_or("no URL");
                        other_checks += &format!("\n{}: {url}", check.name);
                    }
                }
            }
            jobs_with_failures(&gh, &project, &job_ids).await?
        }
        false => {
            let run_id = id.parse().map_err(|error| Failure::other(format!("{id}: {error}")))?;
            let jobs = failed_jobs(&gh, &project, run_id).await?;
            if jobs.is_empty() {
                let run = fetch_run(&gh, &project, run_id).await?;
                // An error in the workflow file: the run has no job.
                if run.has_failed() {
                    let name = run.name.as_deref().unwrap_or("workflow run");
                    let url = run.html_url.as_deref().unwrap_or("no URL");
                    other_checks += &format!("\n{name}: {url}");
                }
            }
            jobs
        }
    };
    let shown: Vec<ShownJob> = jobs.iter().map(|(job, failure)| ShownJob::new(job, failure)).collect();
    let mut text = serde_json::to_string_pretty(&shown).expect("the jobs serialize");
    let logs: Vec<JobLog> = jobs
        .iter()
        .filter(|(_, failure)| needs_log(failure.class))
        .flat_map(|(job, _)| JobLog::of_job(job))
        .collect();
    let fetches = logs
        .iter()
        .map(|log| {
            let (gh, path, name) = (gh.clone(), project.rest(&log.path), log.file_name.clone());
            Box::pin(async move { fetch_log(&gh, &path, &name).await }) as Task<SavedLog>
        })
        .collect();
    for (log, saved) in logs.iter().zip(parallel(fetches).await) {
        text += &shown_log(&log.title, "log", saved, &COMMAND);
    }
    if !other_checks.is_empty() {
        text += &format!("\n\n== failed checks with no log =={other_checks}");
    }
    Ok(text)
}

struct JobLog {
    title: String,
    path: String,
    file_name: String,
}

impl JobLog {
    /// The logs of the failed steps. A job that lost its runner can have no failed step.
    fn of_job(job: &Job) -> Vec<JobLog> {
        let Job { id, name, .. } = job;
        let steps: Vec<JobLog> = job
            .failed_steps()
            .map(|step| JobLog {
                title: format!("job {id} {name}, step {} {}", step.number, step.name),
                path: format!("actions/jobs/{id}/steps/{}/logs", step.number),
                file_name: format!("gh-log-{id}-{}.log", step.number),
            })
            .collect();
        match steps.is_empty() {
            true => vec![JobLog {
                title: format!("job {id} {name}"),
                path: format!("actions/jobs/{id}/logs"),
                file_name: format!("gh-log-{id}.log"),
            }],
            false => steps,
        }
    }
}

/// GitHub writes the time before each line.
static TIME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9:.]+Z ?").expect("a valid regex"));

static GROUP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^##\[group\]Run ").expect("a valid regex"));

const COMMAND: CommandMark = CommandMark {
    pattern: &GROUP,
    shown: "##[group]Run",
};

async fn fetch_log(gh: &Gh, path: &str, file_name: &str) -> SavedLog {
    let log = gh
        .get_log(path)
        .await
        .map_err(|error| ForgeError::from(error).message().to_string())?;
    let log = String::from_utf8_lossy(&log).replace("\r\n", "\n");
    let log = log.trim_start_matches('\u{feff}').trim_end();
    save_log(file_name, TIME.replace_all(log, "").into_owned())
}
