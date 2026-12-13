use serde::{Deserialize, Serialize};

/// What sort of work a worktree has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkKind {
    Change,
    Problem,
    Question,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_kind_uses_lowercase_names() {
        let kind: WorkKind = serde_json::from_str(r#""problem""#).unwrap();

        assert_eq!(kind, WorkKind::Problem);
        assert_eq!(serde_json::to_string(&WorkKind::Question).unwrap(), r#""question""#);
    }
}
