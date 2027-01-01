use serde::{Deserialize, Deserializer, Serialize};

use super::ci::{CiStatus, FailureClass};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EventKind {
    Todo,
    Opened,
    Reaction,
    TrunkFailed,
    Ci,
    Comment,
    OwnComment,
    Approved,
    Unapproved,
    Assigned,
    Unassigned,
    Draft,
    Ready,
    Title,
    Description,
    Labels,
    Conflict,
    Mergeable,
    Merged,
    Closed,
    Unaddressed,
    Pushed,
    NoCi,
    Resolved,
    PullBlocked,
    Notice,
    Scheduled,
}

/// The field order is the order that readers expect. An `Option<Option<_>>` field is absent for
/// `None` and `null` for `Some(None)`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub kind: EventKind,
    pub number: Option<u64>,
    pub title: Option<String>,
    pub url: String,
    pub actor: String,
    pub detail: String,
    pub branch: String,
    /// The argument of `failed-logs` for the CI of the event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ci: Option<String>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub previous: Option<Option<CiStatus>>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub old_base: Option<Option<String>>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub old_head: Option<Option<String>>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub new_base: Option<Option<String>>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub new_head: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub line: Option<Option<u64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub you_commented: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local: Option<bool>,
    /// Only for failed CI: the names of the failed jobs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jobs: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<Vec<FailedJob>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waited: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<Ask>,
    /// The full text of a comment. `detail` has its short form.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// The due route of a `scheduled` event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FailedJob {
    pub id: u64,
    pub name: String,
    #[serde(default)]
    pub failure_class: FailureClass,
    /// The text of the forge, for the agent.
    pub failure_reason: Option<String>,
    /// The CI run of the job, if the CI of the event has more than one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<u64>,
}

/// Why the user has a to-do. Its text is the `detail` of a `todo` event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TodoReason {
    ReviewRequested,
    Mentioned,
    Assigned,
    ApprovalRequired,
    /// Words with `_` between them.
    Other(String),
}

impl TodoReason {
    pub fn as_str(&self) -> &str {
        match self {
            TodoReason::ReviewRequested => "review_requested",
            TodoReason::Mentioned => "mentioned",
            TodoReason::Assigned => "assigned",
            TodoReason::ApprovalRequired => "approval_required",
            TodoReason::Other(text) => text,
        }
    }
}

impl From<&str> for TodoReason {
    fn from(text: &str) -> TodoReason {
        match text {
            "review_requested" => TodoReason::ReviewRequested,
            "mentioned" => TodoReason::Mentioned,
            "assigned" => TodoReason::Assigned,
            "approval_required" => TodoReason::ApprovalRequired,
            other => TodoReason::Other(other.to_string()),
        }
    }
}

/// The question of a route to the hub agent before the start of its agent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ask {
    pub route: String,
    pub text: String,
    pub workspaces: Vec<String>,
    /// The error of the workspace list, in place of the branches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The error text of an agent start that failed. The answer `start` tries again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<String>,
}

/// Gives `Some(None)` for a `null` field, so that `null` and absent stay different.
pub fn present<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

impl Event {
    pub fn new(
        kind: EventKind,
        number: Option<u64>,
        title: Option<&str>,
        url: &str,
        actor: &str,
        detail: &str,
        branch: &str,
    ) -> Event {
        Event {
            kind,
            number,
            title: title.map(str::to_string),
            url: url.to_string(),
            actor: actor.to_string(),
            detail: detail.to_string(),
            branch: branch.to_string(),
            ci: None,
            previous: None,
            old_base: None,
            old_head: None,
            new_base: None,
            new_head: None,
            path: None,
            line: None,
            item: None,
            own: None,
            you_commented: None,
            local: None,
            jobs: None,
            author: None,
            failed: None,
            draft: None,
            waited: None,
            ask: None,
            body: None,
            route: None,
        }
    }

    /// `time` is the local time, as `2027-01-04 09:00`.
    pub fn scheduled(route: &str, time: &str) -> Event {
        Event {
            route: Some(route.to_string()),
            ..Event::new(EventKind::Scheduled, None, Some("Scheduled route"), "", "", time, "")
        }
    }

    /// A comment that the hub check found, not a comment on a PR of a watch.
    pub fn is_hub_comment(&self) -> bool {
        self.kind == EventKind::Comment && self.item.as_ref().is_some_and(|item| item.starts_with("comment:"))
    }

    pub fn is_review_request(&self) -> bool {
        self.kind == EventKind::Todo && TodoReason::from(self.detail.as_str()) == TodoReason::ReviewRequested
    }
}

pub fn short(text: &str) -> String {
    let mut result = String::new();
    let mut count = 0;
    let mut in_space = false;
    for char in text.chars() {
        let next = match (char.is_whitespace(), in_space) {
            (true, true) => continue,
            (true, false) => ' ',
            (false, _) => char,
        };
        in_space = char.is_whitespace();
        if count == 100 {
            break;
        }
        result.push(next);
        count += 1;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_collapses_whitespace_and_cuts_at_100_chars() {
        assert_eq!(short(" a\n\n b "), " a b ");
        assert_eq!(short(&"ż".repeat(120)).chars().count(), 100);
    }

    #[test]
    fn trunk_failed_event_serializes_like_jq() {
        let event = Event {
            ci: Some("9".to_string()),
            previous: Some(Some(CiStatus::Passed)),
            item: Some("trunk-failed:main".to_string()),
            ..Event::new(EventKind::TrunkFailed, None, None, "u", "", "CI 9 failed", "main")
        };
        assert_eq!(
            serde_json::to_string(&event).unwrap(),
            r#"{"kind":"trunk-failed","number":null,"title":null,"url":"u","actor":"","detail":"CI 9 failed","branch":"main","ci":"9","previous":"passed","item":"trunk-failed:main"}"#
        );
    }

    #[test]
    fn event_with_null_fields_reads_back_the_same() {
        let line = r#"{"kind":"pushed","number":5,"title":"T","url":"u","actor":"","detail":"pushed h2","branch":"b","old_base":null,"old_head":"h1","new_base":"b1","new_head":"h2"}"#;
        let event: Event = serde_json::from_str(line).unwrap();
        assert_eq!(serde_json::to_string(&event).unwrap(), line);
    }
}
