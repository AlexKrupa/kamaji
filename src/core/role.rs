use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::paths::root;

/// A worktree keeps its role also with no agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Hub,
    Mine,
    Theirs,
    Bot,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Hub => "hub",
            Role::Mine => "mine",
            Role::Theirs => "theirs",
            Role::Bot => "bot",
        }
    }

    pub fn role_file(self) -> PathBuf {
        let name = match self {
            Role::Hub => "hub.md",
            Role::Mine => "author.md",
            Role::Theirs => "review.md",
            Role::Bot => "bot.md",
        };
        root().join("references").join(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_role_serializes_to_its_name() {
        for role in [Role::Hub, Role::Mine, Role::Theirs, Role::Bot] {
            assert_eq!(serde_json::to_value(role).unwrap(), role.as_str());
        }
    }
}
