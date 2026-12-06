use serde::{Deserialize, Serialize};

/// What an agent does. A worktree keeps its role also with no agent. A watch has the role that
/// `watchd watch` gives it, and never `Debug`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Hub,
    Author,
    Review,
    Bump,
    Debug,
}

impl Role {
    pub fn parse(text: &str) -> Option<Role> {
        match text {
            "hub" => Some(Role::Hub),
            "author" => Some(Role::Author),
            "review" => Some(Role::Review),
            "bump" => Some(Role::Bump),
            "debug" => Some(Role::Debug),
            _ => None,
        }
    }

    /// A review or bump watch watches one PR, with the review key.
    pub fn uses_review_key(self) -> bool {
        match self {
            Role::Review | Role::Bump => true,
            Role::Hub | Role::Author | Role::Debug => false,
        }
    }

    /// The name in the files and the lines of the daemon.
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Hub => "hub",
            Role::Author => "author",
            Role::Review => "review",
            Role::Bump => "bump",
            Role::Debug => "debug",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_role_parses_from_its_name_and_serializes_to_it() {
        for role in [Role::Hub, Role::Author, Role::Review, Role::Bump, Role::Debug] {
            assert_eq!(Role::parse(role.as_str()), Some(role));
            assert_eq!(serde_json::to_value(role).unwrap(), role.as_str());
        }
    }
}
