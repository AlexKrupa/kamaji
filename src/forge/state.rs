use std::collections::BTreeMap;
use std::path::Path;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::ForgeError;
use super::ci::{CiId, CiResult, CiStatus};
use crate::persist::{self, Load};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WorktreeStatus {
    Todo,
    CiFailed,
    Conflict,
    Unaddressed,
    UnaddressedToYou,
    ChangesRequested,
    NewCommits,
    Mergeable,
    Draft,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PrStage {
    Opened,
    Merged,
    Closed,
}

impl PrStage {
    pub fn as_str(self) -> &'static str {
        match self {
            PrStage::Opened => "opened",
            PrStage::Merged => "merged",
            PrStage::Closed => "closed",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MergeStatus {
    Mergeable,
    Conflict,
    NeedsRebase,
    ChangesRequested,
    Draft,
    /// Of any other reason.
    Blocked,
    /// The PR below must merge first.
    Stacked,
}

/// The known things of a list that the forge gives only in part: the newest ones. Each has an
/// order, which grows with its time. The ids of one list can be of more than one id space, so only
/// the order tells which thing is older.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Seen(BTreeMap<String, i64>);

impl Seen {
    /// A thing that is older than all known things is not new: it only came back into the list.
    pub fn is_new(&self, id: &str, order: i64) -> bool {
        !self.0.contains_key(id) && self.0.values().min().is_none_or(|lowest| order >= *lowest)
    }

    /// The known things and `window`, without the ones that are older than the window. A thing that
    /// leaves the window for some time stays known.
    pub fn with(&self, window: impl IntoIterator<Item = (String, i64)>) -> Seen {
        let window: BTreeMap<String, i64> = window.into_iter().collect();
        let Some(lowest) = window.values().min().copied() else {
            return self.clone();
        };
        let known = self.0.iter().map(|(id, order)| (id.clone(), *order));
        Seen(known.filter(|(_, order)| *order >= lowest).chain(window).collect())
    }
}

/// The CI of a commit of the trunk, or a scheduled run on the trunk.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TrunkCi {
    pub id: CiId,
    pub status: CiStatus,
    /// The start, as Unix time in milliseconds, because two CI runs can start in one second.
    pub time_ms: i64,
}

/// `opened` keeps absent and empty apart, because a field that the saved state does not have gives
/// no event at its first check.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct HubState {
    #[serde(default)]
    pub todos: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opened: Option<Vec<u64>>,
    #[serde(default)]
    pub prs: BTreeMap<String, HubPrState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trunk_ci: Option<TrunkCi>,
    /// The known finished CI of the trunk. `None` before the first check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trunk_seen: Option<Seen>,
    /// The same for the runs that do not count for their commit, by their trigger.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub trunk_runs_seen: BTreeMap<String, Seen>,
    #[serde(default)]
    pub status: Vec<WorktreeStatus>,
    #[serde(default)]
    pub present: Vec<String>,
    /// The open PRs of the user, for the checks of a PR with no worktree.
    #[serde(default)]
    pub own_prs: Vec<OwnPr>,
    /// The to-do ids of the review requests that wait for their release event.
    #[serde(default)]
    pub waiting: Vec<String>,
    /// The end time of each merged or closed PR of the check, as Unix time.
    #[serde(default)]
    pub ended: BTreeMap<u64, i64>,
    /// The route labels on each open MR. Absent before the first check with the field, so that
    /// the first check gives no event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<BTreeMap<String, Vec<String>>>,
    /// The route labels of the config at the check. A label that joins them gives no event, so
    /// that a new route does not start an agent for each MR that has the label already.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_labels: Option<Vec<String>>,
}

/// The pending items of a merged or closed PR stay for this time after the end of the PR.
pub const ENDED_KEEP_SECONDS: i64 = 24 * 3600;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OwnPr {
    pub number: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct HubPrState {
    #[serde(default)]
    pub comments: Seen,
    /// The order of the last activity of the user in the comments.
    #[serde(default)]
    pub last_own_order: i64,
    /// The order of each comment that waits for the user, by its id.
    #[serde(default)]
    pub open_comments: BTreeMap<String, i64>,
    #[serde(default)]
    pub reactions: Option<Vec<String>>,
    /// Only the forge knows its content. A change fetches the comments again.
    #[serde(default)]
    pub comments_key: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PrsState {
    #[serde(default)]
    pub prs: BTreeMap<String, PrState>,
    #[serde(default)]
    pub status: Vec<WorktreeStatus>,
    #[serde(default)]
    pub present: Vec<String>,
}

/// A `null` value gives no event for its change.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PrState {
    pub state: Option<PrStage>,
    pub draft: Option<bool>,
    pub ci: Option<CiResult>,
    /// The passed or failed CI of the last `ci` event, or of the first check.
    #[serde(default)]
    pub reported_ci: Option<CiResult>,
    #[serde(default)]
    pub ci_url: Option<String>,
    /// A head of the PR had CI.
    #[serde(default)]
    pub had_ci: bool,
    pub approved_by: Option<Vec<String>>,
    pub assignees: Option<Vec<String>>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub labels: Option<Vec<String>>,
    pub conflicts: Option<bool>,
    pub mergeable: Option<bool>,
    pub merge_status: Option<MergeStatus>,
    /// The head that the user last saw: at the first check, or at a new comment or approval of
    /// the user.
    pub seen_head: Option<String>,
    #[serde(default)]
    pub comments: Seen,
    pub reactions: Option<Vec<String>>,
    pub base: Option<String>,
    pub head: Option<String>,
    pub resolved: Option<Vec<String>>,
    #[serde(default)]
    pub url: Option<String>,
    /// The time of the first check, or of the last check with a new title or description, as Unix
    /// time.
    pub text_changed_at: i64,
    /// The head of the last `no-ci` event.
    #[serde(default)]
    pub no_ci_head: Option<String>,
}

pub fn load<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, ForgeError> {
    match persist::load(path).map_err(|error| ForgeError::Other(format!("{}: {error}", path.display())))? {
        None => Ok(None),
        Some(Load::Current(state)) => Ok(Some(state)),
        Some(Load::Dropped(reason)) => {
            let _ = std::fs::remove_file(path);
            eprintln!("kamaji: {}: {reason}, record removed", path.display());
            Ok(None)
        }
    }
}

pub fn save<T: Serialize>(path: &Path, state: &T) -> Result<(), ForgeError> {
    persist::save(path, state).map_err(|error| ForgeError::Other(format!("{}: {error}", path.display())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worktree_status_values_serialize_in_kebab_case() {
        let values = [
            (WorktreeStatus::Todo, "todo"),
            (WorktreeStatus::CiFailed, "ci-failed"),
            (WorktreeStatus::Conflict, "conflict"),
            (WorktreeStatus::Unaddressed, "unaddressed"),
            (WorktreeStatus::UnaddressedToYou, "unaddressed-to-you"),
            (WorktreeStatus::ChangesRequested, "changes-requested"),
            (WorktreeStatus::NewCommits, "new-commits"),
            (WorktreeStatus::Mergeable, "mergeable"),
            (WorktreeStatus::Draft, "draft"),
        ];
        for (status, text) in values {
            assert_eq!(serde_json::to_string(&status).unwrap(), format!("\"{text}\""));
        }
    }

    fn window(things: &[(&str, i64)]) -> Vec<(String, i64)> {
        things.iter().map(|(id, order)| (id.to_string(), *order)).collect()
    }

    #[test]
    fn seen_gives_new_things_of_more_than_one_id_space() {
        let seen = Seen::default().with(window(&[("review-90", 10), ("comment-7", 20)]));

        assert!(seen.is_new("review-7", 15));
        assert!(seen.is_new("comment-3", 30));
        assert!(!seen.is_new("comment-7", 20));
    }

    #[test]
    fn seen_ignores_an_older_thing_that_comes_back_into_the_window() {
        let seen = Seen::default().with(window(&[("a", 10), ("b", 20)]));
        let moved = seen.with(window(&[("b", 20), ("c", 30)]));

        assert!(!moved.is_new("a", 10));
        assert!(!moved.with(window(&[])).is_new("c", 30));
    }

    #[test]
    fn state_of_an_unknown_format_is_removed_for_a_first_check() {
        let dir = crate::scratch::Scratch::new("state", "unknown-format");
        let path = dir.join("app.json");
        std::fs::write(&path, r#"{"version": 9, "todos": "other"}"#).unwrap();

        let loaded: Option<HubState> = load(&path).unwrap();

        assert!(loaded.is_none());
        assert!(!path.exists());
    }
}
