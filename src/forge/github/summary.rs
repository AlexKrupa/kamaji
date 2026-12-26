//! The queries of a forge round. `mergeStateStatus` and the CI are slow, and GitHub stops a query
//! after 10 seconds. Thus they have their own queries, with fewer PRs in each one.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::ci::{BaseRules, Commit, CommitCi, Failures, JobFailure, commit_fields};
use super::hub::{HubSummary, fetch_hub_summary};
use super::{Login, Nodes, Page, Project};
use crate::forge::ForgeError;
use crate::gh::{ApiError, Gh};
use crate::parallel::{Task, parallel};

pub(super) struct PrQuery {
    pub name: &'static str,
    pub fields: &'static str,
    pub prs_per_call: usize,
}

const BASE: PrQuery = PrQuery {
    name: "Base",
    fields: "number title url state isDraft body updatedAt totalCommentsCount
  assignees(first: 20) { nodes { login } } labels(first: 100) { nodes { name } }
  headRefName headRefOid baseRefName baseRefOid mergeable mergedBy { login }
  latestOpinionatedReviews(first: 100) { nodes { state author { login } } }
  reviews { totalCount } reviewThreads(first: 100) { nodes { id isResolved } }",
    prs_per_call: 50,
};

const MERGE: PrQuery = PrQuery {
    name: "Merge",
    fields: "mergeStateStatus",
    prs_per_call: 20,
};

const CI: PrQuery = PrQuery {
    name: "Ci",
    fields: concat!(
        "baseRef { refUpdateRule { requiredStatusCheckContexts } rules(first: 100) { nodes { parameters {
    ... on RequiredStatusChecksParameters { requiredStatusChecks { context } } } } } }
  commits(last: 1) { nodes { commit { ",
        commit_fields!("", ""),
        " } } }"
    ),
    prs_per_call: 20,
};

const COMMIT_QUERY: &str = concat!(
    "query Commit($owner: String!, $repo: String!, $oid: GitObjectID!, $suites: String, $contexts: String) {
  repository(owner: $owner, name: $repo) { object(oid: $oid) { ... on Commit { ",
    commit_fields!(", after: $suites", ", after: $contexts"),
    " } } }
}"
);

const ANNOTATIONS_QUERY: &str = "query Annotations($ids: [ID!]!) {
  nodes(ids: $ids) { ... on CheckRun { id
    annotations(first: 100) { nodes { annotationLevel message } } } }
}";

/// The limit of `nodes`.
const NODES_PER_CALL: usize = 100;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Base {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub state: String,
    pub is_draft: bool,
    pub body: String,
    pub assignees: Nodes<Login>,
    pub labels: Option<Nodes<Label>>,
    pub head_ref_name: String,
    pub head_ref_oid: String,
    pub base_ref_name: String,
    pub base_ref_oid: String,
    pub mergeable: String,
    pub merged_by: Option<Login>,
    pub latest_opinionated_reviews: Option<Nodes<Opinion>>,
    #[serde(flatten)]
    pub activity: Activity,
}

/// The values that change with the detail of a PR.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Activity {
    pub updated_at: String,
    pub total_comments_count: Option<u64>,
    pub reviews: Option<Count>,
    pub review_threads: Nodes<ThreadState>,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct Label {
    pub name: String,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct Opinion {
    pub state: String,
    pub author: Option<Login>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Count {
    pub total_count: u64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ThreadState {
    pub id: String,
    pub is_resolved: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Merge {
    merge_state_status: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HeadCi {
    /// None after a delete of the base branch.
    base_ref: Option<BaseRules>,
    commits: Nodes<PrCommit>,
}

#[derive(Deserialize)]
struct PrCommit {
    commit: Commit,
}

#[derive(Clone, Debug)]
pub(super) struct PrSummary {
    pub base: Base,
    /// The commit of `ci`.
    pub head: String,
    pub merge_state: String,
    pub ci: Option<CommitCi>,
    /// The required checks that did not start.
    pub missing_checks: Vec<String>,
    pub canceled_required_check: bool,
}

/// The data of the PRs of a round. A PR that GitHub does not give is missing.
#[derive(Clone, Debug, Default)]
pub struct Summary {
    pub(super) me: String,
    pub(super) prs: BTreeMap<u64, PrSummary>,
    /// None for a round with no hub.
    pub(super) hub: Option<HubSummary>,
    /// The start of the names of the detail files of the project.
    pub(crate) detail_prefix: String,
}

impl Summary {
    /// The numbers and URLs of the open PRs of the targets.
    pub(crate) fn open_prs(&self) -> impl Iterator<Item = (u64, &str)> {
        let open = self.prs.iter().filter(|(_, pr)| pr.base.state == "OPEN");
        open.map(|(number, pr)| (*number, pr.base.url.as_str()))
    }

    /// `prs` and the PRs whose detail the hub check reads.
    pub(crate) fn with_hub_prs(&self, prs: &[u64]) -> Vec<u64> {
        let of_hub = self.hub.iter().flat_map(HubSummary::with_detail);
        prs.iter().copied().chain(of_hub).collect()
    }
}

#[derive(Deserialize)]
#[serde(bound = "T: DeserializeOwned")]
struct Answer<T> {
    viewer: Login,
    repository: BTreeMap<String, Option<T>>,
}

pub(super) type PrAnswers<T> = (String, BTreeMap<u64, T>);

async fn fetch_batch<T: DeserializeOwned + Send + 'static>(
    gh: Arc<Gh>,
    project: Project,
    query: &'static PrQuery,
    prs: Vec<u64>,
) -> Result<PrAnswers<T>, ApiError> {
    let PrQuery { name, fields, .. } = query;
    let aliases: Vec<String> = prs
        .iter()
        .map(|number| format!("p{number}: pullRequest(number: {number}) {{ ...{name} }}"))
        .collect();
    let text = format!(
        "query {name}($owner: String!, $repo: String!) {{ viewer {{ login }}
repository(owner: $owner, name: $repo) {{ {} }} }}
fragment {name} on PullRequest {{ {fields} }}",
        aliases.join("\n")
    );
    let answer = gh.graphql::<Answer<T>>(&text, project.variables()).await;
    match answer {
        Ok(Answer { viewer, repository }) => {
            let prs = repository
                .into_iter()
                .filter_map(|(alias, pr)| Some((alias.strip_prefix('p')?.parse().ok()?, pr?)))
                .collect();
            Ok((viewer.login, prs))
        }
        Err(ApiError::TooLarge(_)) if prs.len() > 1 => {
            let (left, right) = prs.split_at(prs.len() / 2);
            let half = |prs: &[u64]| Box::pin(fetch_batch::<T>(gh.clone(), project.clone(), query, prs.to_vec()));
            let (left, right) = tokio::join!(half(left), half(right));
            let ((me, mut prs), (_, more)) = (left?, right?);
            prs.extend(more);
            Ok((me, prs))
        }
        Err(error) => Err(error),
    }
}

pub(super) async fn fetch_prs<T: DeserializeOwned + Send + 'static>(
    gh: &Arc<Gh>,
    project: &Project,
    query: &'static PrQuery,
    prs: &[u64],
) -> Result<PrAnswers<T>, ForgeError> {
    let tasks = prs
        .chunks(query.prs_per_call)
        .map(|batch| Box::pin(fetch_batch::<T>(gh.clone(), project.clone(), query, batch.to_vec())) as Task<_>)
        .collect();
    let mut all: PrAnswers<T> = Default::default();
    for answers in parallel(tasks).await {
        let (me, prs) = answers?;
        all.0 = me;
        all.1.extend(prs);
    }
    Ok(all)
}

pub(super) async fn fetch_summary(
    gh: &Arc<Gh>,
    project: &Project,
    prs: &[u64],
    with_hub: bool,
) -> Result<Summary, ForgeError> {
    let hub = async {
        match with_hub {
            true => Ok(Some(fetch_hub_summary(gh, project).await?)),
            false => Ok::<_, ForgeError>(None),
        }
    };
    let (hub, base, merge, ci) = tokio::join!(
        hub,
        fetch_prs::<Base>(gh, project, &BASE, prs),
        fetch_prs::<Merge>(gh, project, &MERGE, prs),
        fetch_prs::<HeadCi>(gh, project, &CI, prs),
    );
    let ((me, base), (_, mut merge), (_, mut heads)) = (base?, merge?, ci?);
    for head in heads.values_mut() {
        if let Some(PrCommit { commit }) = head.commits.nodes.first_mut() {
            fetch_other_pages(gh, project, commit).await?;
        }
    }
    let canceled: Vec<String> = heads
        .values()
        .flat_map(|head| &head.commits.nodes)
        .flat_map(|node| node.commit.canceled_jobs())
        .collect();
    let failures = fetch_failures(gh, &canceled).await?;
    let prs = base
        .into_iter()
        .filter_map(|(number, base)| {
            let head = heads.remove(&number)?;
            let commit = head.commits.nodes.first().map(|node| &node.commit);
            let rules = head.base_ref.unwrap_or_default();
            let missing = commit.map(|commit| commit.missing_checks(&rules)).unwrap_or_default();
            let pr = PrSummary {
                // After a push between the queries, the head of `base` can be a different one.
                head: commit.map_or(&base.head_ref_oid, |commit| &commit.oid).clone(),
                merge_state: merge.remove(&number)?.merge_state_status,
                ci: commit.and_then(|commit| commit.ci(&failures)),
                missing_checks: missing.into_iter().map(str::to_string).collect(),
                canceled_required_check: commit.is_some_and(|commit| commit.has_canceled_required_check(&rules)),
                base,
            };
            Some((number, pr))
        })
        .collect();
    Ok(Summary {
        me,
        prs,
        hub: hub?,
        detail_prefix: project.detail_prefix(),
    })
}

/// `cursors` are the ends of the known suites and contexts, null for the first page.
async fn commit_page(
    gh: &Gh,
    project: &Project,
    oid: &str,
    cursors: [&Option<String>; 2],
) -> Result<Commit, ForgeError> {
    #[derive(Deserialize)]
    struct Answer {
        repository: Repository,
    }
    #[derive(Deserialize)]
    struct Repository {
        object: Option<Commit>,
    }
    let mut variables = project.variables();
    variables["oid"] = json!(oid);
    variables["suites"] = json!(cursors[0]);
    variables["contexts"] = json!(cursors[1]);
    let answer: Answer = gh.graphql(COMMIT_QUERY, variables).await?;
    let missing = || ForgeError::Other(format!("commit {oid}: not found, or no access"));
    answer.repository.object.ok_or_else(missing)
}

pub(super) async fn fetch_other_pages(gh: &Gh, project: &Project, commit: &mut Commit) -> Result<(), ForgeError> {
    fn append<T>(all: &mut Page<T>, next: Option<Page<T>>) {
        if !all.page_info.has_next_page {
            return;
        }
        match next {
            Some(next) => {
                all.nodes.extend(next.nodes);
                // An empty page has no cursor.
                all.page_info.end_cursor = next.page_info.end_cursor.or(all.page_info.end_cursor.take());
                all.page_info.has_next_page = next.page_info.has_next_page;
            }
            None => all.page_info.has_next_page = false,
        }
    }
    let mut no_suites = Page::default();
    let mut no_contexts = Page::default();
    let suites = commit.check_suites.as_mut().unwrap_or(&mut no_suites);
    let contexts = match &mut commit.status_check_rollup {
        Some(rollup) => &mut rollup.contexts,
        None => &mut no_contexts,
    };
    while suites.page_info.has_next_page || contexts.page_info.has_next_page {
        let cursors = [&suites.page_info.end_cursor, &contexts.page_info.end_cursor];
        let next = commit_page(gh, project, &commit.oid, cursors).await?;
        append(suites, next.check_suites);
        append(contexts, next.status_check_rollup.map(|rollup| rollup.contexts));
    }
    Ok(())
}

pub(super) async fn fetch_commit(gh: &Gh, project: &Project, oid: &str) -> Result<Commit, ForgeError> {
    let mut commit = commit_page(gh, project, oid, [&None, &None]).await?;
    fetch_other_pages(gh, project, &mut commit).await?;
    Ok(commit)
}

/// `jobs` are node ids of check runs.
pub(super) async fn fetch_failures(gh: &Gh, jobs: &[String]) -> Result<Failures, ForgeError> {
    #[derive(Deserialize)]
    struct Answer {
        nodes: Vec<Option<Value>>,
    }
    #[derive(Deserialize)]
    struct Job {
        id: String,
        annotations: Option<Nodes<Annotation>>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Annotation {
        annotation_level: Option<String>,
        message: String,
    }
    let mut failures = Failures::new();
    for ids in jobs.chunks(NODES_PER_CALL) {
        let answer: Answer = gh.graphql(ANNOTATIONS_QUERY, json!({"ids": ids})).await?;
        let jobs = answer.nodes.into_iter().flatten();
        for job in jobs.filter_map(|job| serde_json::from_value::<Job>(job).ok()) {
            let annotations = job.annotations.map(|annotations| annotations.nodes).unwrap_or_default();
            let messages: Vec<String> = annotations
                .into_iter()
                .filter(|annotation| annotation.annotation_level.as_deref() == Some("FAILURE"))
                .map(|annotation| annotation.message)
                .collect();
            failures.insert(job.id, JobFailure::from_annotations(&messages));
        }
    }
    Ok(failures)
}
