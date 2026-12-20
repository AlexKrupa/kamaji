use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::core::items::RowEvent;
use crate::core::role::Role;
use crate::forge::event::{Event, EventKind};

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

pub const DEFAULT_MAX_INTERVAL_SECONDS: u64 = 120;

pub fn default_max_interval_seconds() -> u64 {
    DEFAULT_MAX_INTERVAL_SECONDS
}

/// A key has one watch, of the session that watched the key last.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "StoredWatch")]
pub struct Watch {
    pub key: String,
    pub slug: String,
    pub repo: PathBuf,
    /// An assignment of the user can change it: see `assignment_role`.
    pub role: Role,
    /// The role at the start of the watch.
    pub first_role: Role,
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

/// A watch file. In an old file with no `first_role`, `role` takes its place.
#[derive(Deserialize)]
struct StoredWatch {
    key: String,
    slug: String,
    repo: PathBuf,
    role: Role,
    first_role: Option<Role>,
    prs: Vec<u64>,
    #[serde(default = "default_max_interval_seconds")]
    max_interval_seconds: u64,
    session: String,
    #[serde(default)]
    ended_prs: Vec<u64>,
    #[serde(default)]
    events: Vec<EventKind>,
    #[serde(default)]
    hub_mode: HubMode,
}

impl From<StoredWatch> for Watch {
    fn from(stored: StoredWatch) -> Watch {
        Watch {
            key: stored.key,
            slug: stored.slug,
            repo: stored.repo,
            role: stored.role,
            first_role: stored.first_role.unwrap_or(stored.role),
            prs: stored.prs,
            max_interval_seconds: stored.max_interval_seconds,
            session: stored.session,
            ended_prs: stored.ended_prs,
            events: stored.events,
            hub_mode: stored.hub_mode,
        }
    }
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
    /// The managed worktree of the folder of the last wait: the daemon starts the watches of the
    /// session from the state of its work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<PathBuf>,
    /// The watches that the daemon started since the last delivery: the next delivery tells them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub started: Vec<SessionKey>,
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

/// The role after the last assignment event of the user, if the role changes. A `bot` or `theirs`
/// watch is `mine` while the user is an assignee of the PR.
pub fn assignment_role(watch: &Watch, events: &[Event]) -> Option<Role> {
    let last = events
        .iter()
        .rfind(|event| matches!(event.kind, EventKind::Assigned | EventKind::Unassigned))?;
    let role = match last.kind == EventKind::Assigned {
        true => match watch.first_role {
            Role::Bot | Role::Theirs => Role::Mine,
            Role::Hub | Role::Mine => return None,
        },
        false if watch.role == Role::Mine => watch.first_role,
        false => return None,
    };
    (role != watch.role).then_some(role)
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
            role: Role::Mine,
            first_role: Role::Mine,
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

    fn event(kind: EventKind) -> Event {
        Event::new(kind, Some(5), Some("T"), "u", "a", "d", "b")
    }

    #[test]
    fn assignment_role_takes_the_last_assignment_event() {
        let bot = Watch {
            role: Role::Bot,
            first_role: Role::Bot,
            ..watch(vec![5])
        };
        let assigned = [event(EventKind::Assigned), event(EventKind::Pushed)];
        let reassigned = [event(EventKind::Unassigned), event(EventKind::Assigned)];
        let unassigned = [event(EventKind::Assigned), event(EventKind::Unassigned)];

        assert_eq!(assignment_role(&bot, &assigned), Some(Role::Mine));
        assert_eq!(assignment_role(&bot, &reassigned), Some(Role::Mine));
        assert_eq!(assignment_role(&bot, &unassigned), None);
        assert_eq!(assignment_role(&bot, &[event(EventKind::Pushed)]), None);
    }

    #[test]
    fn a_watch_with_no_first_role_starts_with_its_role() {
        let line = r#"{"key":"k","slug":"app","repo":"/r","role":"theirs","prs":[5],"session":"s"}"#;

        let watch: Watch = serde_json::from_str(line).unwrap();

        assert_eq!(watch.first_role, Role::Theirs);
    }

    #[test]
    fn watch_has_the_fields_of_the_bash_client() {
        let line = r#"{"key":"app-1-review-5","slug":"app","repo":"/r","role":"mine","first_role":"bot","prs":[5],"max_interval_seconds":600,"session":"s","ended_prs":[]}"#;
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
