//! The summary fetch: one `glab api graphql` call for each forge round of a repo. It gives the PR
//! summaries of the watched PRs and, for the hub, the open-PR list. A response that GraphQL mode
//! cannot use gives `SummaryError::Off` with the reason.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::hub::RestMr;
use super::prs::{GqlMrBase, Nodes, Username, mr_base_fields};
use super::{Call, ForgeError, api_pages};
use crate::glab;
use crate::platform::{first_line, utc_seconds};

/// With an empty `iids` list, `mergeRequests` gives all MRs, thus `$watch` skips the field.
const SUMMARY_QUERY: &str = concat!(
    "query($path: ID!, $iids: [String!], $watch: Boolean!, $hub: Boolean!) {
  currentUser { username }
  project(fullPath: $path) {
    watched: mergeRequests(iids: $iids) @include(if: $watch) { nodes {
    ",
    mr_base_fields!(),
    "
    updatedAt userNotesCount
    } }
    opened: mergeRequests(state: opened, sort: CREATED_DESC, first: 100) @include(if: $hub) { nodes {
    iid title state updatedAt sourceBranch webUrl author { username } labels { nodes { title } }
    mergedAt closedAt
    } }
  }
}"
);

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PrSummary {
    pub base: GqlMrBase,
    pub updated_at: String,
    pub user_notes_count: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Summary {
    pub me: String,
    pub project_ref: String,
    pub prs: BTreeMap<u64, PrSummary>,
    /// The open-PR list, only with `hub`.
    pub opened: Option<Vec<RestMr>>,
    /// The self-test passed, and at least one open MR has a label.
    pub labels_seen: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SummaryError {
    Network(String),
    /// The reason to switch the repo to REST mode.
    Off(String),
}

#[derive(Clone, Debug)]
pub struct SummaryArgs {
    pub repo: PathBuf,
    pub prs: Vec<u64>,
    pub hub: bool,
    /// Compare the open-PR list with the REST list. Only with `hub`.
    pub self_test: bool,
}

#[derive(Deserialize)]
struct Response {
    data: Option<Data>,
    errors: Option<Vec<ResponseError>>,
}

#[derive(Deserialize)]
struct ResponseError {
    message: String,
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
    watched: Option<Nodes<Option<WatchedMr>>>,
    opened: Option<Nodes<Option<OpenedMr>>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WatchedMr {
    #[serde(flatten)]
    base: GqlMrBase,
    updated_at: String,
    user_notes_count: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenedMr {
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
}

#[derive(Deserialize)]
struct Label {
    title: String,
}

fn off(reason: impl Into<String>) -> SummaryError {
    SummaryError::Off(reason.into())
}

/// `project` is the project path, and `project_ref` its encoded form for REST paths.
pub async fn fetch_summary(project: &str, project_ref: &str, args: &SummaryArgs) -> Result<Summary, SummaryError> {
    let repo = args.repo.as_path();
    let iids = &args.prs;
    let iid_texts: Vec<String> = iids.iter().map(u64::to_string).collect();
    let query = format!("query={SUMMARY_QUERY}");
    let path = format!("path={project}");
    let iids_field = format!("iids={}", serde_json::to_string(&iid_texts).expect("strings serialize"));
    let watch = format!("watch={}", !iids.is_empty());
    let hub = format!("hub={}", args.hub);
    let graphql_args = [
        "api",
        "graphql",
        "-f",
        &query,
        "-f",
        &path,
        "-F",
        &iids_field,
        "-F",
        &watch,
        "-F",
        &hub,
    ];
    // The same open-PR list call as `check_hub` makes.
    let rest_call = Call {
        dir: repo.to_path_buf(),
        args: vec![format!(
            "projects/{project_ref}/merge_requests?state=opened&order_by=created_at&sort=desc&per_page=100"
        )],
    };
    let self_test = args.self_test;
    let (output, rest) = tokio::join!(glab::run(repo, &graphql_args), async move {
        match self_test {
            true => Some(api_pages::<RestMr>(rest_call).await),
            false => None,
        }
    });
    let data = response_data(output)?;
    let project = data.project.ok_or_else(|| off("no project data"))?;
    let prs = watched_prs(project.watched, iids)?;
    let opened = match args.hub {
        true => Some(opened_mrs(project.opened)?),
        false => None,
    };
    let mut labels_seen = false;
    if let (Some(rest), Some(opened)) = (rest, &opened) {
        let rest = rest.map_err(|error| match error {
            ForgeError::Network(message) => SummaryError::Network(message),
            error => off(format!("self-test failed: {}", first_line(error.message().trim()))),
        })?;
        let complete = compare(opened, &rest)?;
        labels_seen = complete && opened.iter().any(|mr| !mr.labels.is_empty());
    }
    Ok(Summary {
        me: data.current_user.map(|user| user.username).unwrap_or_default(),
        project_ref: project_ref.to_string(),
        prs,
        opened,
        labels_seen,
    })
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

/// On a GraphQL error, `glab` exits 1 with the body on stdout.
fn response_data(output: std::io::Result<std::process::Output>) -> Result<Data, SummaryError> {
    let output = output.map_err(|error| off(format!("query failed: {error}")))?;
    // An auth error or a rate limit can pass, so the round runs in REST mode and the next round
    // tries GraphQL again.
    if !output.status.success() {
        match glab::classify("graphql", &output.stderr) {
            glab::ApiError::Network(message) => return Err(SummaryError::Network(message)),
            error @ glab::ApiError::Auth { .. } => return Err(SummaryError::Network(error.to_string())),
            glab::ApiError::Other(message) if message.contains("HTTP 429") => {
                return Err(SummaryError::Network(message));
            }
            glab::ApiError::Other(_) => {}
        }
    }
    let response = serde_json::from_slice::<Response>(&output.stdout);
    if let Ok(Response {
        errors: Some(errors), ..
    }) = &response
        && let Some(error) = errors.first()
    {
        return Err(off(format!("query failed: {}", first_line(error.message.trim()))));
    }
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let text = match first_line(stderr.trim()) {
            "" => output.status.to_string(),
            line => line.to_string(),
        };
        return Err(off(format!("query failed: {text}")));
    }
    let response = response.map_err(|error| off(format!("query failed: unexpected JSON: {error}")))?;
    response.data.ok_or_else(|| off("no project data"))
}

fn watched_prs(
    watched: Option<Nodes<Option<WatchedMr>>>,
    iids: &[u64],
) -> Result<BTreeMap<u64, PrSummary>, SummaryError> {
    let nodes: BTreeMap<u64, WatchedMr> = watched
        .map(|watched| watched.nodes)
        .unwrap_or_default()
        .into_iter()
        .flatten()
        .filter_map(|mr| mr.base.iid.parse().ok().map(|iid| (iid, mr)))
        .filter(|(iid, _)| iids.contains(iid))
        .collect();
    if nodes.len() < iids.len() {
        return Err(off(format!(
            "{} of {} PRs missing",
            iids.len() - nodes.len(),
            iids.len()
        )));
    }
    nodes
        .into_iter()
        .map(|(iid, mr)| {
            let count = mr
                .user_notes_count
                .ok_or_else(|| off(format!("no notes count on !{iid}")))?;
            let summary = PrSummary {
                base: mr.base,
                updated_at: mr.updated_at,
                user_notes_count: count,
            };
            Ok((iid, summary))
        })
        .collect()
}

fn opened_mrs(opened: Option<Nodes<Option<OpenedMr>>>) -> Result<Vec<RestMr>, SummaryError> {
    let opened = opened.ok_or_else(|| off("no project data"))?;
    opened
        .nodes
        .into_iter()
        .flatten()
        .map(|mr| {
            let author = mr.author.ok_or_else(|| off(format!("no author on !{}", mr.iid)))?;
            Ok(RestMr {
                iid: mr.iid.parse().unwrap_or_default(),
                title: mr.title,
                state: mr.state,
                updated_at: Some(mr.updated_at),
                source_branch: mr.source_branch,
                web_url: mr.web_url,
                author,
                labels: mr.labels.nodes.into_iter().map(|label| label.title).collect(),
                merged_at: mr.merged_at,
                closed_at: mr.closed_at,
            })
        })
        .collect()
}

/// REST time stamps have milliseconds and GraphQL ones do not, and the two label orders can
/// differ. An MR can change between the two calls: a different iid set or `updatedAt` gives an
/// incomplete test (`false`), and the next round runs it again.
fn compare(graphql: &[RestMr], rest: &[RestMr]) -> Result<bool, SummaryError> {
    let graphql: BTreeMap<u64, &RestMr> = graphql.iter().map(|mr| (mr.iid, mr)).collect();
    let rest: BTreeMap<u64, &RestMr> = rest.iter().map(|mr| (mr.iid, mr)).collect();
    let differ = |field: &str, iid: u64| off(format!("{field} differ from REST on !{iid}"));
    let mut complete = graphql.keys().eq(rest.keys());
    let sorted = |labels: &[String]| {
        let mut labels = labels.to_vec();
        labels.sort();
        labels
    };
    let seconds = |mr: &RestMr| mr.updated_at.as_deref().and_then(utc_seconds);
    for (iid, mr) in &graphql {
        let Some(other) = rest.get(iid) else {
            continue;
        };
        if seconds(mr) != seconds(other) {
            complete = false;
            continue;
        }
        let fields = [
            ("labels", sorted(&mr.labels) == sorted(&other.labels)),
            ("author", mr.author.username == other.author.username),
        ];
        if let Some((field, _)) = fields.iter().find(|(_, same)| !same) {
            return Err(differ(field, *iid));
        }
    }
    Ok(complete)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::prs::tests::fake_glab;
    use serde_json::{Value, json};

    fn watched(iid: u64, notes: Value) -> Value {
        json!({"iid": iid.to_string(), "title": "T", "webUrl": "u", "sourceBranch": "b",
               "targetBranch": "main", "state": "opened", "draft": false, "mergeUser": null,
               "headPipeline": null, "approvedBy": {"nodes": []}, "detailedMergeStatus": "MERGEABLE",
               "conflicts": false, "mergeable": true, "mergeabilityChecks": [],
               "updatedAt": "2026-12-01T10:00:00Z", "userNotesCount": notes})
    }

    fn opened(iid: u64, labels: &[&str]) -> Value {
        let labels: Vec<Value> = labels.iter().map(|label| json!({"title": label})).collect();
        json!({"iid": iid.to_string(), "title": "T", "state": "opened",
               "updatedAt": "2026-12-01T10:00:00Z", "sourceBranch": "b", "webUrl": "u",
               "author": {"username": "anna"}, "labels": {"nodes": labels}, "mergedAt": null,
               "closedAt": null})
    }

    fn rest(iid: u64, labels: &[&str]) -> Value {
        json!({"iid": iid, "title": "T", "state": "opened", "updated_at": "2026-12-01T10:00:00.123Z",
               "source_branch": "b", "web_url": "u", "author": {"username": "anna"},
               "labels": labels, "merged_at": null, "closed_at": null})
    }

    fn response(watched: Vec<Value>, opened: Vec<Value>) -> Value {
        json!({"data": {"currentUser": {"username": "me"}, "project": {
            "watched": {"nodes": watched}, "opened": {"nodes": opened}}}})
    }

    /// `name` is `graphql` or `rest`, see `fake_glab`.
    fn respond(project: &str, name: &str, stdout: &Value, stderr: Option<&str>) {
        let dir = fake_glab().join(project);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{name}.out")), stdout.to_string()).unwrap();
        if let Some(stderr) = stderr {
            std::fs::write(dir.join(format!("{name}.err")), stderr).unwrap();
        }
    }

    async fn summary(project: &str, prs: Vec<u64>, self_test: bool) -> Result<Summary, SummaryError> {
        let repo = fake_glab().join(project);
        std::fs::create_dir_all(&repo).unwrap();
        let args = SummaryArgs {
            repo: repo.clone(),
            prs,
            hub: true,
            self_test,
        };
        fetch_summary(project, project, &args).await
    }

    fn off(reason: &str) -> Result<(), SummaryError> {
        Err(SummaryError::Off(reason.to_string()))
    }

    #[tokio::test]
    async fn summary_has_each_watched_pr_and_the_open_list() {
        let body = response(
            vec![watched(1, json!(4)), watched(2, json!(0))],
            vec![opened(3, &["flaky"])],
        );
        respond("summary-good", "graphql", &body, None);

        let summary = summary("summary-good", vec![1, 2], false).await.unwrap();

        assert_eq!(summary.me, "me");
        assert_eq!(summary.project_ref, "summary-good");
        assert_eq!(summary.prs.keys().copied().collect::<Vec<_>>(), vec![1, 2]);
        assert_eq!(summary.prs[&1].user_notes_count, 4);
        assert_eq!(summary.prs[&1].updated_at, "2026-12-01T10:00:00Z");
        assert_eq!(summary.prs[&2].base.detailed_merge_status.as_deref(), Some("MERGEABLE"));
        let opened = summary.opened.unwrap();
        assert_eq!(opened.len(), 1);
        assert_eq!((opened[0].iid, opened[0].author.username.as_str()), (3, "anna"));
        assert_eq!(opened[0].labels, vec!["flaky"]);
        assert!(!summary.labels_seen);
        let args = std::fs::read_to_string(fake_glab().join("summary-good/args")).unwrap();
        assert!(args.lines().any(|line| line == r#"iids=["1","2"]"#), "{args}");
        assert!(args.lines().any(|line| line == "watch=true"), "{args}");
        assert!(args.lines().any(|line| line == "hub=true"), "{args}");
    }

    #[tokio::test]
    async fn graphql_error_turns_graphql_off() {
        let body = json!({"data": null, "errors": [{"message": "Field 'userNotesCount' doesn't exist\non type"}]});
        respond("summary-error", "graphql", &body, Some("glab: graphql error\n"));

        let result = summary("summary-error", vec![1], false).await;

        assert_eq!(
            result.map(|_| ()),
            off("query failed: Field 'userNotesCount' doesn't exist")
        );
    }

    #[tokio::test]
    async fn null_project_turns_graphql_off() {
        let body = json!({"data": {"currentUser": {"username": "me"}, "project": null}});
        respond("summary-null", "graphql", &body, None);

        let result = summary("summary-null", vec![1], false).await;

        assert_eq!(result.map(|_| ()), off("no project data"));
    }

    #[tokio::test]
    async fn missing_pr_turns_graphql_off() {
        respond(
            "summary-missing",
            "graphql",
            &response(vec![watched(2, json!(0))], vec![]),
            None,
        );

        let result = summary("summary-missing", vec![1, 2], false).await;

        assert_eq!(result.map(|_| ()), off("1 of 2 PRs missing"));
    }

    #[tokio::test]
    async fn null_notes_count_turns_graphql_off() {
        let body = response(vec![watched(1, json!(2)), watched(2, Value::Null)], vec![]);
        respond("summary-notes", "graphql", &body, None);

        let result = summary("summary-notes", vec![1, 2], false).await;

        assert_eq!(result.map(|_| ()), off("no notes count on !2"));
    }

    #[tokio::test]
    async fn network_error_is_not_off() {
        let stderr = "dial tcp: lookup gitlab.example.com: no such host\n";
        respond(
            "summary-network",
            "graphql",
            &Value::String(String::new()),
            Some(stderr),
        );

        let result = summary("summary-network", vec![1], false).await;

        assert!(matches!(result, Err(SummaryError::Network(_))), "{result:?}");
    }

    #[tokio::test]
    async fn auth_error_and_rate_limit_are_not_off() {
        let cases = [
            ("summary-auth", "glab: HTTP 401 Unauthorized"),
            ("summary-limit", "glab: HTTP 429 Too Many Requests"),
        ];

        for (project, stderr) in cases {
            respond(project, "graphql", &Value::String(String::new()), Some(stderr));

            let result = summary(project, vec![1], false).await;

            assert!(matches!(result, Err(SummaryError::Network(_))), "{project}: {result:?}");
        }
    }

    #[tokio::test]
    async fn dropped_labels_turn_graphql_off() {
        respond(
            "summary-labels",
            "graphql",
            &response(vec![], vec![opened(3, &[])]),
            None,
        );
        respond("summary-labels", "rest", &json!([rest(3, &["flaky"])]), None);

        let result = summary("summary-labels", vec![], true).await;

        assert_eq!(result.map(|_| ()), off("labels differ from REST on !3"));
    }

    #[tokio::test]
    async fn open_mr_with_no_author_turns_graphql_off() {
        let mut mr = opened(3, &[]);
        mr["author"] = Value::Null;
        respond("summary-author-null", "graphql", &response(vec![], vec![mr]), None);

        let result = summary("summary-author-null", vec![], false).await;

        assert_eq!(result.map(|_| ()), off("no author on !3"));
    }

    #[tokio::test]
    async fn other_author_turns_graphql_off() {
        let mut author = rest(3, &[]);
        author["author"]["username"] = json!("bob");
        respond(
            "summary-author",
            "graphql",
            &response(vec![], vec![opened(3, &[])]),
            None,
        );
        respond("summary-author", "rest", &json!([author]), None);

        let result = summary("summary-author", vec![], true).await;

        assert_eq!(result.map(|_| ()), off("author differ from REST on !3"));
    }

    #[tokio::test]
    async fn mr_change_between_the_two_lists_leaves_the_self_test_open() {
        let mut updated = rest(3, &["a"]);
        updated["updated_at"] = json!("2026-12-01T10:05:00.000Z");
        let cases = [("summary-iids", rest(4, &["a"])), ("summary-updated", updated)];

        for (project, rest) in cases {
            respond(project, "graphql", &response(vec![], vec![opened(3, &["a"])]), None);
            respond(project, "rest", &json!([rest]), None);

            let summary = summary(project, vec![], true).await.unwrap();

            assert!(!summary.labels_seen, "{project}");
        }
    }

    #[tokio::test]
    async fn failed_rest_list_in_the_self_test_turns_graphql_off() {
        respond(
            "summary-rest-fail",
            "graphql",
            &response(vec![], vec![opened(3, &[])]),
            None,
        );
        respond(
            "summary-rest-fail",
            "rest",
            &Value::String(String::new()),
            Some("glab: 500 Internal Server Error"),
        );

        let result = summary("summary-rest-fail", vec![], true).await;

        assert!(
            matches!(&result, Err(SummaryError::Off(reason)) if reason.starts_with("self-test failed:")),
            "{result:?}"
        );
    }

    #[tokio::test]
    async fn self_test_with_no_labels_is_not_done() {
        respond(
            "summary-plain",
            "graphql",
            &response(vec![], vec![opened(3, &[])]),
            None,
        );
        respond("summary-plain", "rest", &json!([rest(3, &[])]), None);

        let summary = summary("summary-plain", vec![], true).await.unwrap();

        assert!(!summary.labels_seen);
    }

    #[tokio::test]
    async fn self_test_with_labels_is_done() {
        respond(
            "summary-labeled",
            "graphql",
            &response(vec![], vec![opened(3, &["b", "a"])]),
            None,
        );
        respond("summary-labeled", "rest", &json!([rest(3, &["a", "b"])]), None);

        let summary = summary("summary-labeled", vec![], true).await.unwrap();

        assert!(summary.labels_seen);
    }
}
