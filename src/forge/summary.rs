//! The summary fetch: one `glab api graphql` call for each 50 watched PRs, for each forge round
//! of a repo and for each debug check. It gives the PR summaries of the watched PRs and, for the hub, the open-PR list.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::hub::{RestMr, iid_texts};
use super::prs::{GqlMrBase, Nodes, Username, mr_base_fields};
use super::{ForgeError, all_ok};
use crate::glab::{self, Task};
use crate::interval::is_network_error;

/// With an empty `iids` list, `mergeRequests` gives all MRs, thus `$watch` skips the field.
/// Complexity score 199 of the limit 250, with `$hub` and 50 iids. GitLab counts each field of
/// `watched` once for each MR of `first`, and with no `first` for 100 MRs. To measure the score
/// again, add `queryComplexity { score limit }` and run the query with a token that is not
/// fine-grained: a fine-grained token gets `null`.
const SUMMARY_QUERY: &str = concat!(
    "query Summary($path: ID!, $iids: [String!], $count: Int!, $watch: Boolean!, $hub: Boolean!) {
  currentUser { username }
  project(fullPath: $path) {
    id
    watched: mergeRequests(iids: $iids, first: $count) @include(if: $watch) { nodes {
    ",
    mr_base_fields!(),
    "
    id updatedAt userNotesCount
    } }
    opened: mergeRequests(state: opened, sort: CREATED_DESC, first: 100) @include(if: $hub) { nodes {
    iid title state updatedAt sourceBranch webUrl author { username } labels { nodes { title } }
    mergedAt closedAt
    } }
  }
}"
);

const PRS_PER_SUMMARY: usize = 50;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PrSummary {
    pub base: GqlMrBase,
    pub updated_at: String,
    pub user_notes_count: u64,
    /// The database id, not the `iid`.
    #[serde(default)]
    pub id: Option<u64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Summary {
    pub me: String,
    pub project_ref: String,
    pub prs: BTreeMap<u64, PrSummary>,
    /// The open-PR list, only with `hub`.
    pub opened: Option<Vec<RestMr>>,
    /// The database id of the project.
    #[serde(default)]
    pub project_id: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct SummaryArgs {
    pub repo: PathBuf,
    pub prs: Vec<u64>,
    pub hub: bool,
}

#[derive(Deserialize)]
struct Response<T> {
    data: Option<T>,
    errors: Option<serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Data {
    current_user: Option<Username>,
    project: Option<Project>,
}

/// A denied MR is `null` or missing from its list.
#[derive(Deserialize)]
struct Project {
    id: Option<String>,
    watched: Option<Nodes<Option<WatchedMr>>>,
    opened: Option<Nodes<Option<OpenedMr>>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WatchedMr {
    #[serde(flatten)]
    base: GqlMrBase,
    id: Option<String>,
    updated_at: String,
    user_notes_count: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct OpenedMr {
    iid: String,
    title: String,
    state: String,
    updated_at: String,
    source_branch: String,
    web_url: String,
    author: Option<Username>,
    labels: Nodes<Label>,
    merged_at: Option<String>,
    closed_at: Option<String>,
    #[serde(default)]
    user_notes_count: Option<u64>,
    #[serde(default)]
    resolved_discussions_count: Option<u64>,
}

impl OpenedMr {
    /// An MR with no author gives `None`.
    pub(super) fn into_rest(self) -> Option<RestMr> {
        Some(RestMr {
            iid: self.iid.parse().unwrap_or_default(),
            title: self.title,
            state: self.state,
            updated_at: Some(self.updated_at),
            source_branch: self.source_branch,
            web_url: self.web_url,
            author: self.author?,
            labels: self.labels.nodes.into_iter().map(|label| label.title).collect(),
            merged_at: self.merged_at,
            closed_at: self.closed_at,
            user_notes_count: self.user_notes_count,
            resolved_discussions_count: self.resolved_discussions_count,
        })
    }
}

#[derive(Deserialize)]
struct Label {
    title: String,
}

/// A response that GraphQL gives again on a new try.
fn permanent(text: impl std::fmt::Display) -> ForgeError {
    ForgeError::Permanent(format!("graphql: {text}"))
}

/// `project` is the project path, and `project_ref` its encoded form for REST paths. Only the first
/// call asks for the open-PR list.
pub async fn fetch_summary(project: &str, project_ref: &str, args: &SummaryArgs) -> Result<Summary, ForgeError> {
    let pages: Vec<&[u64]> = match args.prs.is_empty() {
        true => vec![&[]],
        false => args.prs.chunks(PRS_PER_SUMMARY).collect(),
    };
    let tasks: Vec<Task<Result<Data, ForgeError>>> = pages
        .iter()
        .enumerate()
        .map(|(index, page)| {
            let repo = args.repo.clone();
            let variables = [
                "-f".to_string(),
                format!("path={project}"),
                "-F".to_string(),
                format!("iids={}", iid_texts(page)),
                "-F".to_string(),
                format!("count={}", page.len()),
                "-F".to_string(),
                format!("watch={}", !page.is_empty()),
                "-F".to_string(),
                format!("hub={}", args.hub && index == 0),
            ];
            Box::pin(async move {
                let variables: Vec<&str> = variables.iter().map(String::as_str).collect();
                graphql::<Data>(&repo, SUMMARY_QUERY, &variables).await
            }) as Task<_>
        })
        .collect();
    let mut summary = Summary {
        project_ref: project_ref.to_string(),
        ..Summary::default()
    };
    for (index, data) in all_ok(glab::parallel(tasks).await)?.into_iter().enumerate() {
        let project = data.project.ok_or_else(|| permanent("no project data"))?;
        summary.prs.extend(watched_prs(project.watched, pages[index]));
        if index == 0 {
            summary.project_id = project.id.as_deref().and_then(database_id);
            summary.me = data.current_user.map(|user| user.username).unwrap_or_default();
            summary.opened = match args.hub {
                true => Some(opened_mrs(project.opened)?),
                false => None,
            };
        }
    }
    Ok(summary)
}

/// One GraphQL call of the hub check. `variables` are `glab` fields, for example `["-f", "path=a/b"]`.
pub async fn graphql<T: DeserializeOwned>(repo: &Path, query: &str, variables: &[&str]) -> Result<T, ForgeError> {
    let query = format!("query={query}");
    let args: Vec<&str> = ["api", "graphql", "-f", &query]
        .into_iter()
        .chain(variables.iter().copied())
        .collect();
    response_data(glab::run(repo, &args).await)
}

/// Deletes the detail cache files `<project_ref>-<iid>.json` of the PRs that are not in `keep`.
pub fn prune_details(dir: &Path, project_ref: &str, keep: &[u64]) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let iid = name.to_str().and_then(|name| {
            let rest = name.strip_prefix(project_ref)?.strip_prefix('-')?;
            rest.strip_suffix(".json")?.parse::<u64>().ok()
        });
        if let Some(iid) = iid
            && !keep.contains(&iid)
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// On a GraphQL error, `glab` exits 1 with the body on stdout. A new try gives the same error, but
/// not for a server fault.
fn response_data<T: DeserializeOwned>(output: std::io::Result<std::process::Output>) -> Result<T, ForgeError> {
    let output = output.map_err(|error| ForgeError::Other(format!("graphql: {error}")))?;
    let response = serde_json::from_slice::<Response<T>>(&output.stdout);
    let truthy = |value: &serde_json::Value| !matches!(value, serde_json::Value::Null | serde_json::Value::Bool(false));
    if let Ok(Response {
        errors: Some(errors), ..
    }) = &response
        && truthy(errors)
    {
        let messages: Vec<&str> = errors
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|error| error["message"].as_str())
            .collect();
        let message = format!("graphql: {}", messages.join("; "));
        return Err(match is_network_error(&String::from_utf8_lossy(&output.stderr)) {
            true => ForgeError::Network(message),
            false => ForgeError::Permanent(message),
        });
    }
    if !output.status.success() {
        return Err(glab::classify("graphql", &output.stderr).into());
    }
    let response = response.map_err(|error| ForgeError::Other(format!("graphql: unexpected JSON: {error}")))?;
    response.data.ok_or_else(|| permanent("no data"))
}

/// A PR that is missing, or has no notes count, is not in the summary: only its own check fails.
fn watched_prs(watched: Option<Nodes<Option<WatchedMr>>>, iids: &[u64]) -> BTreeMap<u64, PrSummary> {
    watched
        .map(|watched| watched.nodes)
        .unwrap_or_default()
        .into_iter()
        .flatten()
        .filter_map(|mr| {
            let iid = mr.base.iid.parse().ok().filter(|iid| iids.contains(iid))?;
            let summary = PrSummary {
                user_notes_count: mr.user_notes_count?,
                base: mr.base,
                updated_at: mr.updated_at,
                id: mr.id.as_deref().and_then(database_id),
            };
            Some((iid, summary))
        })
        .collect()
}

/// The number at the end of a global id, as `gid://gitlab/MergeRequest/592537954`.
fn database_id(global_id: &str) -> Option<u64> {
    global_id.rsplit_once('/')?.1.parse().ok()
}

/// An open MR with no author is not in the list.
fn opened_mrs(opened: Option<Nodes<Option<OpenedMr>>>) -> Result<Vec<RestMr>, ForgeError> {
    let opened = opened.ok_or_else(|| permanent("no project data"))?;
    let mrs = opened
        .nodes
        .into_iter()
        .flatten()
        .filter_map(OpenedMr::into_rest)
        .collect();
    Ok(mrs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::prs::tests::fake_glab;
    use serde_json::{Value, json};

    fn watched(iid: u64, notes: Value) -> Value {
        json!({"iid": iid.to_string(), "title": "T", "webUrl": "u", "sourceBranch": "b",
               "targetBranch": "main", "state": "opened", "draft": false, "mergeUser": null,
               "headPipeline": null, "approvedBy": {"nodes": []}, "assignees": {"nodes": []},
               "detailedMergeStatus": "MERGEABLE",
               "conflicts": false, "mergeable": true, "mergeabilityChecks": [],
               "id": format!("gid://gitlab/MergeRequest/{}", 1000 + iid),
               "updatedAt": "2026-12-01T10:00:00Z", "userNotesCount": notes})
    }

    fn opened(iid: u64, labels: &[&str]) -> Value {
        let labels: Vec<Value> = labels.iter().map(|label| json!({"title": label})).collect();
        json!({"iid": iid.to_string(), "title": "T", "state": "opened",
               "updatedAt": "2026-12-01T10:00:00Z", "sourceBranch": "b", "webUrl": "u",
               "author": {"username": "anna"}, "labels": {"nodes": labels}, "mergedAt": null,
               "closedAt": null})
    }

    fn response(watched: Vec<Value>, opened: Vec<Value>) -> Value {
        json!({"data": {"currentUser": {"username": "me"}, "project": {"id": "gid://gitlab/Project/7",
            "watched": {"nodes": watched}, "opened": {"nodes": opened}}}})
    }

    /// See `fake_glab`.
    fn respond(project: &str, stdout: &Value, stderr: Option<&str>) {
        let dir = fake_glab().join(project);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("graphql.out"), stdout.to_string()).unwrap();
        if let Some(stderr) = stderr {
            std::fs::write(dir.join("graphql.err"), stderr).unwrap();
        }
    }

    async fn summary(project: &str, prs: Vec<u64>) -> Result<Summary, ForgeError> {
        let repo = fake_glab().join(project);
        std::fs::create_dir_all(&repo).unwrap();
        let args = SummaryArgs {
            repo: repo.clone(),
            prs,
            hub: true,
        };
        fetch_summary(project, project, &args).await
    }

    #[tokio::test]
    async fn summary_has_each_watched_pr_and_the_open_list() {
        let body = response(
            vec![watched(1, json!(4)), watched(2, json!(0))],
            vec![opened(3, &["flaky"])],
        );
        respond("summary-good", &body, None);

        let summary = summary("summary-good", vec![1, 2]).await.unwrap();

        assert_eq!(summary.me, "me");
        assert_eq!(summary.project_ref, "summary-good");
        assert_eq!(summary.prs.keys().copied().collect::<Vec<_>>(), vec![1, 2]);
        assert_eq!(summary.prs[&1].user_notes_count, 4);
        assert_eq!((summary.prs[&1].id, summary.project_id), (Some(1001), Some(7)));
        assert_eq!(summary.prs[&1].updated_at, "2026-12-01T10:00:00Z");
        assert_eq!(summary.prs[&2].base.detailed_merge_status.as_deref(), Some("MERGEABLE"));
        let opened = summary.opened.unwrap();
        assert_eq!(opened.len(), 1);
        assert_eq!((opened[0].iid, opened[0].author.username.as_str()), (3, "anna"));
        assert_eq!(opened[0].labels, vec!["flaky"]);
        let args = std::fs::read_to_string(fake_glab().join("summary-good/args")).unwrap();
        assert!(args.contains("query=query Summary("), "{args}");
        assert!(args.lines().any(|line| line == r#"iids=["1","2"]"#), "{args}");
        assert!(args.lines().any(|line| line == "count=2"), "{args}");
        assert!(args.lines().any(|line| line == "watch=true"), "{args}");
        assert!(args.lines().any(|line| line == "hub=true"), "{args}");
    }

    #[tokio::test]
    async fn more_than_50_prs_take_one_call_for_each_50() {
        let body = response(vec![watched(1, json!(0)), watched(51, json!(0))], vec![opened(3, &[])]);
        respond("summary-pages", &body, None);

        let summary = summary("summary-pages", (1..=51).collect()).await.unwrap();

        assert_eq!(summary.prs.keys().copied().collect::<Vec<_>>(), vec![1, 51]);
        assert_eq!(summary.opened.unwrap().len(), 1);
        let args = std::fs::read_to_string(fake_glab().join("summary-pages/args")).unwrap();
        let count = |text: &str| args.lines().filter(|line| *line == text).count();
        assert_eq!((count("count=50"), count("count=1")), (1, 1), "{args}");
        assert_eq!((count("hub=true"), count("hub=false")), (1, 1), "{args}");
    }

    #[tokio::test]
    async fn missing_pr_is_not_in_the_summary() {
        respond("summary-missing", &response(vec![watched(2, json!(0))], vec![]), None);

        let summary = summary("summary-missing", vec![1, 2]).await.unwrap();

        assert_eq!(summary.prs.keys().copied().collect::<Vec<_>>(), vec![2]);
    }

    #[tokio::test]
    async fn pr_with_a_null_notes_count_is_not_in_the_summary() {
        let body = response(vec![watched(1, json!(2)), watched(2, Value::Null)], vec![]);
        respond("summary-notes", &body, None);

        let summary = summary("summary-notes", vec![1, 2]).await.unwrap();

        assert_eq!(summary.prs.keys().copied().collect::<Vec<_>>(), vec![1]);
    }

    #[tokio::test]
    async fn open_mr_with_no_author_is_not_in_the_list() {
        let mut mr = opened(3, &[]);
        mr["author"] = Value::Null;
        respond("summary-author-null", &response(vec![], vec![mr, opened(4, &[])]), None);

        let summary = summary("summary-author-null", vec![]).await.unwrap();

        let iids: Vec<u64> = summary.opened.unwrap().iter().map(|mr| mr.iid).collect();
        assert_eq!(iids, vec![4]);
    }

    #[tokio::test]
    async fn network_error_is_a_network_error() {
        let stderr = "dial tcp: lookup gitlab.example.com: no such host\n";
        respond("summary-network", &Value::String(String::new()), Some(stderr));

        let result = summary("summary-network", vec![1]).await;

        assert!(matches!(result, Err(ForgeError::Network(_))), "{result:?}");
    }
}
