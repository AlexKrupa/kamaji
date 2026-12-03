use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::core::items::RoutedEvent;
use crate::engine::event::EventKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Hub,
    // Older clients name this mode `stack`.
    #[serde(alias = "stack")]
    Author,
    Review,
}

impl Mode {
    /// The name in the files and the lines of the daemon.
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Hub => "hub",
            Mode::Author => "author",
            Mode::Review => "review",
        }
    }
}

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

/// The session of the last watch owns the key.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Agent {
    pub key: String,
    pub slug: String,
    pub repo: PathBuf,
    pub mode: Mode,
    pub mrs: Vec<u64>,
    /// The longest wait between two rounds of the repo. An older record has a fixed `interval`
    /// instead, and gets the default cap.
    #[serde(default = "default_max_interval_seconds")]
    pub max_interval_seconds: u64,
    pub session: String,
    #[serde(default)]
    pub ended_mrs: Vec<u64>,
    /// Empty means all kinds of the mode.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<EventKind>,
    #[serde(default, skip_serializing_if = "HubMode::is_auto")]
    pub hub_mode: HubMode,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionKey {
    pub key: String,
    pub mode: Mode,
}

/// An agent conversation, with its owner process. `ended` has the keys whose record ended while
/// the session had them: the next wait of the session takes their error or inbox.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub owner_pid: Option<u32>,
    pub owner_gone_at: Option<i64>,
    #[serde(default)]
    pub replaced: Vec<SessionKey>,
    #[serde(default)]
    pub ended: Vec<SessionKey>,
    /// A format change deleted a record of the session: the next wait gets the upgrade error.
    #[serde(default)]
    pub upgraded: bool,
}

/// Returns true if this made all MRs of the agent end. With no `--mr` list, the MRs of the
/// agent are the polled MRs.
pub fn add_ended(sub: &mut Agent, events: &[RoutedEvent], polled: &[u64]) -> bool {
    let ended: Vec<u64> = events
        .iter()
        .filter(|routed| matches!(routed.event.kind, EventKind::Merged | EventKind::Closed))
        .filter_map(|routed| routed.event.iid)
        .collect();
    if ended.is_empty() {
        return false;
    }
    sub.ended_mrs.extend(ended);
    sub.ended_mrs.sort_unstable();
    sub.ended_mrs.dedup();
    let mrs = if sub.mrs.is_empty() { polled } else { &sub.mrs };
    mrs.iter().all(|mr| sub.ended_mrs.contains(mr))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::event::Event;

    fn agent(mrs: Vec<u64>) -> Agent {
        Agent {
            key: "app-1-review-5".to_string(),
            slug: "app".to_string(),
            repo: "/r".into(),
            mode: Mode::Author,
            mrs,
            max_interval_seconds: 600,
            session: "s".to_string(),
            ended_mrs: Vec::new(),
            events: Vec::new(),
            hub_mode: HubMode::Auto,
        }
    }

    fn merged(iid: u64) -> RoutedEvent {
        RoutedEvent {
            event: Event::new(EventKind::Merged, Some(iid), Some("T"), "u", "a", "merged", "b"),
            row: 1,
        }
    }

    #[test]
    fn a_record_with_no_hub_mode_loads_as_auto() {
        let json = r#"{"key":"k","slug":"app","repo":"/r","mode":"hub","mrs":[],"interval":120,"session":"s"}"#;

        let agent: Agent = serde_json::from_str(json).unwrap();

        assert_eq!(agent.hub_mode, HubMode::Auto);
    }

    #[test]
    fn add_ended_ignores_mrs_outside_the_agent() {
        let mut sub = agent(vec![5, 6]);
        assert!(!add_ended(&mut sub, &[merged(7)], &[]));
        assert!(!add_ended(&mut sub, &[merged(5)], &[]));
        assert_eq!(sub.ended_mrs, vec![5, 7]);
        assert!(add_ended(&mut sub, &[merged(6)], &[]));
    }

    #[test]
    fn add_ended_with_no_mr_list_uses_the_polled_mrs() {
        let mut sub = agent(Vec::new());

        assert!(!add_ended(&mut sub, &[merged(5)], &[5, 6]));
        assert!(add_ended(&mut sub, &[merged(6)], &[6]));
    }

    #[test]
    fn stack_mode_reads_as_author() {
        assert_eq!(serde_json::from_str::<Mode>(r#""stack""#).unwrap(), Mode::Author);
    }

    #[test]
    fn agent_record_has_the_fields_of_the_bash_client() {
        let line = r#"{"key":"app-1-review-5","slug":"app","repo":"/r","mode":"author","mrs":[5],"max_interval_seconds":600,"session":"s","ended_mrs":[]}"#;
        let sub: Agent = serde_json::from_str(line).unwrap();
        assert_eq!(serde_json::to_string(&sub).unwrap(), line);
    }

    #[test]
    fn an_old_record_with_an_interval_gets_the_default_cap() {
        let line = r#"{"key":"k","slug":"app","repo":"/r","mode":"hub","mrs":[],"interval":120,"session":"s"}"#;

        let sub: Agent = serde_json::from_str(line).unwrap();

        assert_eq!(sub.max_interval_seconds, DEFAULT_MAX_INTERVAL_SECONDS);
    }
}
