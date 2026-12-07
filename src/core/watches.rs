use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::core::items::RowEvent;
use crate::core::role::Role;
use crate::forge::event::EventKind;

/// `Manual`: the daemon starts no agent and retries no job for the hub.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HubMode {
    #[default]
    Auto,
    Manual,
}

impl HubMode {
    fn is_auto(&self) -> bool {
        *self == HubMode::Auto
    }
}

pub const DEFAULT_MAX_INTERVAL_SECONDS: u64 = 600;

pub fn default_max_interval_seconds() -> u64 {
    DEFAULT_MAX_INTERVAL_SECONDS
}

/// A key has one watch, of the session that watched the key last.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Watch {
    pub key: String,
    pub slug: String,
    pub repo: PathBuf,
    pub role: Role,
    pub prs: Vec<u64>,
    /// The longest interval between two forge rounds of the repo. An older watch has a fixed
    /// `interval` instead, and gets the default cap.
    #[serde(default = "default_max_interval_seconds")]
    pub max_interval_seconds: u64,
    pub session: String,
    #[serde(default)]
    pub ended_prs: Vec<u64>,
    /// Empty means all kinds of the role.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<EventKind>,
    #[serde(default, skip_serializing_if = "HubMode::is_auto")]
    pub hub_mode: HubMode,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionKey {
    pub key: String,
    pub role: Role,
}

/// A harness session, with its harness process. `ended` has the keys whose watch ended while
/// the session had them: the next wait of the session takes their error or inbox. `delivered` has
/// the ended keys of the last delivery: their results stay for the report until the next wait.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub harness_pid: Option<u32>,
    pub harness_gone_at: Option<i64>,
    #[serde(default)]
    pub replaced: Vec<SessionKey>,
    #[serde(default)]
    pub ended: Vec<SessionKey>,
    #[serde(default)]
    pub delivered: Vec<String>,
    /// A format change deleted a watch of the session: the next wait gets the upgrade error.
    #[serde(default)]
    pub upgraded: bool,
}

/// Returns true if this made all PRs of the watch end. With no `--pr` list, the PRs of the
/// watch are the checked PRs.
pub fn add_ended(watch: &mut Watch, events: &[RowEvent], checked: &[u64]) -> bool {
    let ended: Vec<u64> = events
        .iter()
        .filter(|routed| matches!(routed.event.kind, EventKind::Merged | EventKind::Closed))
        .filter_map(|routed| routed.event.number)
        .collect();
    if ended.is_empty() {
        return false;
    }
    watch.ended_prs.extend(ended);
    watch.ended_prs.sort_unstable();
    watch.ended_prs.dedup();
    let prs = if watch.prs.is_empty() { checked } else { &watch.prs };
    prs.iter().all(|pr| watch.ended_prs.contains(pr))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::event::Event;

    fn watch(prs: Vec<u64>) -> Watch {
        Watch {
            key: "app-1-review-5".to_string(),
            slug: "app".to_string(),
            repo: "/r".into(),
            role: Role::Author,
            prs,
            max_interval_seconds: 600,
            session: "s".to_string(),
            ended_prs: Vec::new(),
            events: Vec::new(),
            hub_mode: HubMode::Auto,
        }
    }

    fn merged(number: u64) -> RowEvent {
        RowEvent {
            event: Event::new(EventKind::Merged, Some(number), Some("T"), "u", "a", "merged", "b"),
            row: 1,
        }
    }

    #[test]
    fn a_watch_with_no_hub_mode_loads_as_auto() {
        let json = r#"{"key":"k","slug":"app","repo":"/r","role":"hub","prs":[],"interval":120,"session":"s"}"#;

        let watch: Watch = serde_json::from_str(json).unwrap();

        assert_eq!(watch.hub_mode, HubMode::Auto);
    }

    #[test]
    fn add_ended_ignores_prs_outside_the_watch() {
        let mut watch = watch(vec![5, 6]);
        assert!(!add_ended(&mut watch, &[merged(7)], &[]));
        assert!(!add_ended(&mut watch, &[merged(5)], &[]));
        assert_eq!(watch.ended_prs, vec![5, 7]);
        assert!(add_ended(&mut watch, &[merged(6)], &[]));
    }

    #[test]
    fn add_ended_with_no_pr_list_uses_the_checked_prs() {
        let mut watch = watch(Vec::new());

        assert!(!add_ended(&mut watch, &[merged(5)], &[5, 6]));
        assert!(add_ended(&mut watch, &[merged(6)], &[6]));
    }

    #[test]
    fn watch_has_the_fields_of_the_bash_client() {
        let line = r#"{"key":"app-1-review-5","slug":"app","repo":"/r","role":"author","prs":[5],"max_interval_seconds":600,"session":"s","ended_prs":[]}"#;
        let watch: Watch = serde_json::from_str(line).unwrap();
        assert_eq!(serde_json::to_string(&watch).unwrap(), line);
    }

    #[test]
    fn an_old_watch_with_an_interval_gets_the_default_cap() {
        let line = r#"{"key":"k","slug":"app","repo":"/r","role":"hub","prs":[],"interval":120,"session":"s"}"#;

        let watch: Watch = serde_json::from_str(line).unwrap();

        assert_eq!(watch.max_interval_seconds, DEFAULT_MAX_INTERVAL_SECONDS);
    }
}
