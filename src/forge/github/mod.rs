//! The forge of GitHub repos: its answers and the map to the neutral types.

mod ci;
pub(super) mod commands;
mod jobs;
mod prs;
mod summary;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub use self::summary::Summary;
use super::event::Event;
use super::kind::{ForgeKind, project_of_repo};
use super::{
    CheckArgs, CheckFuture, EndedFuture, Forge, ForgeError, JobFuture, LookupFuture, PrCache, RetryFuture, SummaryArgs,
    SummaryFuture, check_place, uri_encode,
};
use crate::core::role::Role;
use crate::gh::{ApiError, Gh, Throttle};
use crate::paths::StateDirs;
use crate::platform::now_seconds;

impl From<ApiError> for ForgeError {
    fn from(error: ApiError) -> ForgeError {
        match error {
            ApiError::Access(text) => ForgeError::Permanent(text),
            ApiError::RateLimited { until, text } => ForgeError::RateLimited { until, text },
            ApiError::TooLarge(text) | ApiError::Network(text) => ForgeError::Network(text),
            ApiError::NotFound(text) | ApiError::Refused(text) | ApiError::Other(text) => ForgeError::Other(text),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Nodes<T> {
    nodes: Vec<T>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page<T> {
    page_info: PageInfo,
    nodes: Vec<T>,
}

impl<T> Default for Page<T> {
    fn default() -> Page<T> {
        Page {
            page_info: PageInfo::default(),
            nodes: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
    has_previous_page: bool,
    start_cursor: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Login {
    login: String,
}

/// GitHub has no user for a deleted account, and shows it as `ghost`.
fn login(user: &Option<Login>) -> String {
    user.as_ref().map_or("ghost", |user| &user.login).to_string()
}

#[derive(Clone, Debug, PartialEq)]
struct Project {
    owner: String,
    name: String,
}

impl Project {
    fn of_repo(repo: &Path) -> Result<Project, ForgeError> {
        let path = tokio::task::block_in_place(|| project_of_repo(repo))
            .ok_or_else(|| ForgeError::Other(format!("no git remote in {}", repo.display())))?;
        Project::parse(&path).ok_or_else(|| ForgeError::Other(format!("not a GitHub project: {path}")))
    }

    fn parse(path: &str) -> Option<Project> {
        let (owner, name) = path.trim_matches('/').split_once('/')?;
        (!owner.is_empty() && !name.is_empty() && !name.contains('/')).then(|| Project {
            owner: owner.to_string(),
            name: name.to_string(),
        })
    }

    fn variables(&self) -> Value {
        json!({"owner": self.owner, "repo": self.name})
    }

    fn rest(&self, path: &str) -> String {
        format!("repos/{}/{}/{path}", self.owner, self.name)
    }

    /// The remote has the old owner after a transfer of the repo. GitHub redirects the path of a call,
    /// but it finds no PR with the old owner in `head`.
    async fn present_owner(&self, gh: &Gh) -> Result<String, ForgeError> {
        #[derive(Deserialize)]
        struct Repository {
            owner: Login,
        }
        let path = format!("repos/{}/{}", self.owner, self.name);
        let repository: Repository = gh.get_json(&path).await?;
        Ok(repository.owner.login)
    }

    /// A GitLab project can have the same path.
    fn detail_prefix(&self) -> String {
        format!("github-{}", uri_encode(&format!("{}/{}", self.owner, self.name)))
    }
}

pub struct Github {
    dirs: StateDirs,
    gh: Arc<Gh>,
}

struct CheckContext {
    args: CheckArgs,
    state: PathBuf,
    project: Project,
    gh: Arc<Gh>,
    cache: Arc<PrCache>,
}

impl CheckContext {
    fn summary(&self) -> Result<&Summary, ForgeError> {
        match self.cache.summary()? {
            super::Summary::Github(summary) => Ok(summary),
            super::Summary::Gitlab(_) | super::Summary::Empty => {
                Err(ForgeError::Other("the round has no summary".to_string()))
            }
        }
    }
}

const NO_HUB: &str = "kamaji does not read the to-dos, PRs, and trunk CI of a GitHub repo for the hub. \
                      The hub gets only the git events of the trunk.";

impl Github {
    pub fn new(dirs: &StateDirs) -> Github {
        Github {
            dirs: dirs.clone(),
            gh: Arc::default(),
        }
    }

    async fn run_check(&self, args: CheckArgs, cache: Arc<PrCache>) -> Result<Vec<Event>, ForgeError> {
        let (repo, state) = check_place(&args, &self.dirs)?;
        if args.role() == Role::Hub {
            cache.record_notice(NO_HUB.to_string());
            return Ok(Vec::new());
        }
        let context = CheckContext {
            project: Project::of_repo(&repo)?,
            args,
            state,
            gh: self.gh.clone(),
            cache,
        };
        prs::check_prs(&Arc::new(context)).await
    }
}

#[derive(Deserialize)]
struct OpenPr {
    number: u64,
    title: String,
    html_url: String,
}

/// The PRs of a fork can have the same branch name, so the call has the owner of the branch.
async fn open_prs(gh: &Gh, project: &Project, owner: &str, branch: &str) -> Result<Vec<OpenPr>, ForgeError> {
    let head = uri_encode(&format!("{owner}:{branch}"));
    let path = project.rest(&format!("pulls?state=open&head={head}&per_page=100"));
    Ok(gh.get_json(&path).await?)
}

async fn lookup_pr(gh: &Gh, repo: &Path, branch: &str) -> Result<Option<u64>, ForgeError> {
    let project = Project::of_repo(repo)?;
    let owner = project.present_owner(gh).await?;
    let prs = open_prs(gh, &project, &owner, branch).await?;
    Ok(prs.first().map(|pr| pr.number))
}

impl Forge for Github {
    fn kind(&self) -> ForgeKind {
        ForgeKind::Github
    }

    fn throttle(&self) -> Throttle {
        self.gh.throttle(now_seconds())
    }

    fn check(&self, args: CheckArgs, cache: Arc<PrCache>) -> CheckFuture<'_> {
        Box::pin(async move { self.run_check(args, cache).await.map_err(ForgeError::into_stderr_line) })
    }

    fn lookup(&self, repo: PathBuf, branch: String) -> LookupFuture<'_> {
        Box::pin(async move { lookup_pr(&self.gh, &repo, &branch).await })
    }

    fn retry_job(&self, repo: PathBuf, job_id: u64) -> RetryFuture<'_> {
        Box::pin(async move { jobs::retry(&self.gh, &Project::of_repo(&repo)?, job_id).await })
    }

    fn run_ended(&self, repo: PathBuf, job_id: u64) -> EndedFuture<'_> {
        Box::pin(async move { jobs::run_ended(&self.gh, &Project::of_repo(&repo)?, job_id).await })
    }

    fn job(&self, repo: PathBuf, job_id: u64) -> JobFuture<'_> {
        Box::pin(async move { jobs::job_status(&self.gh, &Project::of_repo(&repo)?, job_id).await })
    }

    fn summary(&self, args: SummaryArgs) -> SummaryFuture<'_> {
        Box::pin(async move {
            // The hub has no check: with no PR, there is no call.
            if args.prs.is_empty() {
                return Ok(super::Summary::Empty);
            }
            let project = Project::of_repo(&args.repo)?;
            let summary = summary::fetch_summary(&self.gh, &project, &args.prs).await?;
            Ok(super::Summary::Github(summary))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_has_an_owner_and_a_name() {
        let project = |path: &str| Project::parse(path).map(|project| (project.owner, project.name));

        assert_eq!(project("me/app"), Some(("me".to_string(), "app".to_string())));
        for path in ["app", "me/", "a/b/c"] {
            assert_eq!(project(path), None, "{path}");
        }
    }
}
