use std::collections::BTreeMap;
use std::path::Path;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::ForgeError;
use super::event::present;
use crate::persist::{self, Load};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WorktreeStatus {
    Todo,
    /// Old state files have `trunk-failed`.
    #[serde(alias = "trunk-failed")]
    PipelineFailed,
    Conflict,
    Unaddressed,
    UnaddressedToYou,
    ChangesRequested,
    NewCommits,
    Mergeable,
    Draft,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PipelineState {
    pub id: u64,
    pub status: String,
}

/// `opened` and `trunk_pipeline` keep absent and empty apart, because a field that the saved
/// state does not have gives no event at its first check.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct HubState {
    #[serde(default)]
    pub todos: Vec<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opened: Option<Vec<u64>>,
    #[serde(default)]
    pub prs: BTreeMap<String, HubPrState>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub trunk_pipeline: Option<Option<PipelineState>>,
    /// The ids of the known finished trunk pipelines. Absent in a state from before the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trunk_seen: Option<Vec<u64>>,
    #[serde(default)]
    pub status: Vec<WorktreeStatus>,
    #[serde(default)]
    pub present: Vec<String>,
    /// The open PRs of the user, for the checks of a PR with no worktree.
    #[serde(default)]
    pub own_prs: Vec<OwnPr>,
    /// The to-do ids of the review requests that wait for their release event.
    #[serde(default)]
    pub waiting: Vec<u64>,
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
    pub updated_at: Option<String>,
    #[serde(default)]
    pub last_note_id: u64,
    #[serde(default)]
    pub last_own_note_id: u64,
    #[serde(default)]
    pub open_notes: Vec<u64>,
    #[serde(default)]
    pub reactions: Option<Vec<String>>,
    /// The counts of the last check. A change of one of them fetches the notes again.
    #[serde(default)]
    pub user_notes_count: Option<u64>,
    #[serde(default)]
    pub resolved_discussions_count: Option<u64>,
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
    pub state: Option<String>,
    pub draft: Option<bool>,
    pub pipeline: Option<PipelineState>,
    pub approved_by: Option<Vec<String>>,
    #[serde(default)]
    pub assignees: Option<Vec<String>>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub labels: Option<Vec<String>>,
    pub conflicts: Option<bool>,
    pub mergeable: Option<bool>,
    pub merge_status: Option<String>,
    /// The head that the user last saw: at the first check, or at a new comment or approval of
    /// the user.
    pub seen_head: Option<String>,
    #[serde(default)]
    pub last_note_id: u64,
    pub reactions: Option<Vec<String>>,
    pub base: Option<String>,
    pub head: Option<String>,
    pub resolved: Option<Vec<String>>,
    #[serde(default)]
    pub url: Option<String>,
    /// The time of the first check, or of the last check with a new title or description, as Unix
    /// time. `None` only in a state from before this field.
    #[serde(default)]
    pub text_changed_at: Option<i64>,
    /// The head of the last `no-pipeline` event.
    #[serde(default)]
    pub no_pipeline_head: Option<String>,
}

pub fn load<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, ForgeError> {
    match persist::load(path).map_err(|error| ForgeError::Other(format!("{}: {error}", path.display())))? {
        None => Ok(None),
        Some(Load::Current(state)) => Ok(Some(state)),
        Some(Load::Dropped(reason)) => {
            let _ = std::fs::remove_file(path);
            eprintln!("watchd: {}: {reason}, record removed", path.display());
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
    fn trunk_failed_status_of_an_older_state_file_reads_as_pipeline_failed() {
        let status: WorktreeStatus = serde_json::from_str("\"trunk-failed\"").unwrap();

        assert_eq!(status, WorktreeStatus::PipelineFailed);
    }

    #[test]
    fn worktree_status_values_serialize_in_kebab_case() {
        let values = [
            (WorktreeStatus::Todo, "todo"),
            (WorktreeStatus::PipelineFailed, "pipeline-failed"),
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

    #[test]
    fn state_of_an_unknown_format_is_removed_for_a_first_check() {
        let dir = std::env::temp_dir().join(format!("watchd-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app.json");
        std::fs::write(&path, r#"{"version": 9, "todos": "other"}"#).unwrap();

        let loaded: Option<HubState> = load(&path).unwrap();

        assert!(loaded.is_none());
        assert!(!path.exists());
    }
}
