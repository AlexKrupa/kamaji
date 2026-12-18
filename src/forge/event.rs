use serde::{Deserialize, Deserializer, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EventKind {
    Todo,
    Opened,
    Note,
    Reaction,
    TrunkFailed,
    Pipeline,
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
    NoPipeline,
    Resolved,
    PullBlocked,
    Notice,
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
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub previous: Option<Option<String>>,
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
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FailedJob {
    pub id: u64,
    pub name: String,
    pub failure_reason: Option<String>,
}

/// The question of a route to the hub agent before the start of its agent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ask {
    pub route: String,
    pub text: String,
    /// The branches of the open workspaces of the route.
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
        }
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
            previous: Some(Some("success".to_string())),
            item: Some("trunk-failed:main".to_string()),
            ..Event::new(EventKind::TrunkFailed, None, None, "u", "", "pipeline 9 failed", "main")
        };
        assert_eq!(
            serde_json::to_string(&event).unwrap(),
            r#"{"kind":"trunk-failed","number":null,"title":null,"url":"u","actor":"","detail":"pipeline 9 failed","branch":"main","previous":"success","item":"trunk-failed:main"}"#
        );
    }

    #[test]
    fn event_with_null_fields_reads_back_the_same() {
        let line = r#"{"kind":"pushed","number":5,"title":"T","url":"u","actor":"","detail":"pushed h2","branch":"b","old_base":null,"old_head":"h1","new_base":"b1","new_head":"h2"}"#;
        let event: Event = serde_json::from_str(line).unwrap();
        assert_eq!(serde_json::to_string(&event).unwrap(), line);
    }
}
