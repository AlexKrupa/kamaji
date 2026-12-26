//! The jobs of a workflow run, and the retry of one job.

use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;

use super::ci::JobFailure;
use super::summary::fetch_failures;
use super::{Login, Project};
use crate::forge::{ForgeError, JobState, JobStatus, Retry};
use crate::gh::{ApiError, Gh};
use crate::parallel::{Task, parallel};

const JOBS_PER_PAGE: usize = 100;

#[derive(Clone, Debug, Deserialize)]
pub(super) struct Job {
    pub id: u64,
    /// The id of its check run in GraphQL.
    pub node_id: String,
    run_id: u64,
    pub name: String,
    pub workflow_name: Option<String>,
    status: String,
    conclusion: Option<String>,
    pub html_url: Option<String>,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
    #[serde(default)]
    steps: Vec<Step>,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct Step {
    pub name: String,
    pub number: u64,
    conclusion: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct Run {
    pub name: Option<String>,
    status: String,
    conclusion: Option<String>,
    pub html_url: Option<String>,
    pub head_branch: Option<String>,
    /// Empty for a run of a fork.
    pub pull_requests: Vec<RunPr>,
    pub head_repository: Option<HeadRepo>,
}

#[derive(Deserialize)]
pub(super) struct RunPr {
    pub number: u64,
}

#[derive(Deserialize)]
pub(super) struct HeadRepo {
    pub owner: Login,
}

impl Run {
    fn has_ended(&self) -> bool {
        self.status == "completed"
    }

    pub fn has_failed(&self) -> bool {
        matches!(
            self.conclusion.as_deref(),
            Some("failure" | "startup_failure" | "timed_out")
        )
    }
}

impl Job {
    fn state(&self) -> JobState {
        match (self.status.as_str(), self.conclusion.as_deref()) {
            ("completed", Some("success" | "neutral")) => JobState::Passed,
            ("completed", Some("skipped")) => JobState::Skipped,
            ("completed", Some("cancelled")) => JobState::Canceled,
            ("completed", _) => JobState::Failed,
            ("in_progress", _) => JobState::Running,
            _ => JobState::Pending,
        }
    }

    /// Only the annotations tell that a timeout or the runner canceled the job.
    fn state_with(&self, failure: &JobFailure) -> JobState {
        match self.state() {
            JobState::Canceled if failure.is_failure() => JobState::Failed,
            state => state,
        }
    }

    pub fn failed_steps(&self) -> impl Iterator<Item = &Step> {
        let is_failed = |step: &&Step| matches!(step.conclusion.as_deref(), Some("failure" | "timed_out"));
        self.steps.iter().filter(is_failed)
    }
}

pub(super) async fn fetch_run(gh: &Gh, project: &Project, run_id: u64) -> Result<Run, ForgeError> {
    Ok(gh.get_json(&project.rest(&format!("actions/runs/{run_id}"))).await?)
}

async fn fetch_job(gh: &Gh, project: &Project, job_id: u64) -> Result<Job, ForgeError> {
    Ok(gh.get_json(&project.rest(&format!("actions/jobs/{job_id}"))).await?)
}

/// The jobs of the newest attempt.
async fn fetch_jobs(gh: &Gh, project: &Project, run_id: u64) -> Result<Vec<Job>, ForgeError> {
    #[derive(Deserialize)]
    struct JobPage {
        jobs: Vec<Job>,
    }
    let mut jobs = Vec::new();
    for page in 1.. {
        let path = format!("actions/runs/{run_id}/jobs?filter=latest&per_page={JOBS_PER_PAGE}&page={page}");
        let JobPage { jobs: next } = gh.get_json(&project.rest(&path)).await?;
        let is_last = next.len() < JOBS_PER_PAGE;
        jobs.extend(next);
        if is_last {
            break;
        }
    }
    Ok(jobs)
}

async fn with_failures(gh: &Gh, jobs: Vec<Job>) -> Result<Vec<(Job, JobFailure)>, ForgeError> {
    let node_ids: Vec<String> = jobs.iter().map(|job| job.node_id.clone()).collect();
    let mut failures = fetch_failures(gh, &node_ids).await?;
    let with_failure = jobs.into_iter().map(|job| {
        let failure = failures.remove(&job.node_id).unwrap_or_default();
        (job, failure)
    });
    Ok(with_failure.collect())
}

pub(super) async fn jobs_with_failures(
    gh: &Arc<Gh>,
    project: &Project,
    job_ids: &[u64],
) -> Result<Vec<(Job, JobFailure)>, ForgeError> {
    let fetches = job_ids
        .iter()
        .map(|id| {
            let (gh, project, id) = (gh.clone(), project.clone(), *id);
            Box::pin(async move { fetch_job(&gh, &project, id).await }) as Task<_>
        })
        .collect();
    let jobs = parallel(fetches).await.into_iter().collect::<Result<_, _>>()?;
    with_failures(gh, jobs).await
}

pub(super) async fn failed_jobs(gh: &Gh, project: &Project, run_id: u64) -> Result<Vec<(Job, JobFailure)>, ForgeError> {
    let mut jobs = fetch_jobs(gh, project, run_id).await?;
    jobs.retain(|job| matches!(job.state(), JobState::Failed | JobState::Canceled));
    let mut jobs = with_failures(gh, jobs).await?;
    jobs.retain(|(job, failure)| job.state_with(failure) == JobState::Failed);
    Ok(jobs)
}

async fn status(gh: &Gh, job: Job) -> Result<JobStatus, ForgeError> {
    let failure = match job.state() {
        JobState::Failed | JobState::Canceled => {
            let ids = std::slice::from_ref(&job.node_id);
            fetch_failures(gh, ids).await?.remove(&job.node_id).unwrap_or_default()
        }
        JobState::Pending | JobState::Running | JobState::Passed | JobState::Skipped => JobFailure::default(),
    };
    Ok(JobStatus {
        id: job.id,
        status: job.state_with(&failure),
        name: job.name,
        failure_class: failure.class,
        failure_reason: failure.reason,
        url: job.html_url.unwrap_or_default(),
    })
}

pub(super) async fn job_status(gh: &Gh, project: &Project, job_id: u64) -> Result<JobStatus, ForgeError> {
    status(gh, fetch_job(gh, project, job_id).await?).await
}

/// The time until the jobs of the new attempt show.
const NEW_JOB_SECONDS: u32 = 30;

pub(super) async fn run_ended(gh: &Gh, project: &Project, job_id: u64) -> Result<bool, ForgeError> {
    let Job { run_id, .. } = fetch_job(gh, project, job_id).await?;
    Ok(fetch_run(gh, project, run_id).await?.has_ended())
}

/// Each attempt of a run gives all jobs new ids, and GitHub retries only a job of the newest one.
pub(super) async fn retry(gh: &Gh, project: &Project, job_id: u64) -> Result<Retry, ForgeError> {
    let Job { name, run_id, .. } = fetch_job(gh, project, job_id).await?;
    if !fetch_run(gh, project, run_id).await?.has_ended() {
        return Ok(Retry::Busy);
    }
    // Two jobs of a run can have the same name.
    let newest = async || -> Result<Option<Job>, ForgeError> {
        let mut jobs = fetch_jobs(gh, project, run_id).await?;
        jobs.retain(|job| job.name == name);
        let index = jobs.iter().position(|job| job.id == job_id).unwrap_or_default();
        Ok(jobs.into_iter().nth(index))
    };
    let missing = |text: &str| ForgeError::Other(format!("job {name} of run {run_id}: {text}"));
    let current = newest().await?.ok_or_else(|| missing("not in the newest attempt"))?;
    if current.id != job_id && current.state() == JobState::Passed {
        return Ok(Retry::Started(status(gh, current).await?));
    }
    let path = project.rest(&format!("actions/jobs/{}/rerun", current.id));
    match gh.post(&path).await {
        // Another retry started after the read of the run.
        Err(ApiError::Refused(text)) if text.contains("already running") => return Ok(Retry::Busy),
        result => result?,
    }
    for _ in 0..NEW_JOB_SECONDS {
        // After an error, the caller would not know that the job runs.
        if let Ok(Some(new)) = newest().await
            && new.id != current.id
            && let Ok(status) = status(gh, new).await
        {
            return Ok(Retry::Started(status));
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    Err(missing("the retry started, but its new job does not show"))
}
