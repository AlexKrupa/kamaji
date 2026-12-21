use serde::{Deserialize, Serialize};

/// The folder of the role files: `references/` of the watchd folder.
const ROLE_FOLDER: &str = "~/.config/agents/watchd/references";

/// What an agent does. A worktree keeps its role also with no agent. The old names `author`,
/// `review`, and `debug` still read from old state files.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Hub,
    #[serde(alias = "author", alias = "debug")]
    Mine,
    #[serde(alias = "review")]
    Theirs,
    #[serde(alias = "bump")]
    Bot,
}

impl Role {
    /// The name in the files and the lines of the daemon.
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Hub => "hub",
            Role::Mine => "mine",
            Role::Theirs => "theirs",
            Role::Bot => "bot",
        }
    }

    /// The file of the rules of the agent of a watch with this role.
    pub fn role_file(self) -> String {
        let name = match self {
            Role::Hub => "hub.md",
            Role::Mine => "author.md",
            Role::Theirs => "review.md",
            Role::Bot => "bot.md",
        };
        format!("{ROLE_FOLDER}/{name}")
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

    #[test]
    fn reads_old_role_names() {
        let read = |name: &str| serde_json::from_str::<Role>(&format!("\"{name}\"")).unwrap();

        assert_eq!(read("author"), Role::Mine);
        assert_eq!(read("review"), Role::Theirs);
        assert_eq!(read("debug"), Role::Mine);
        assert_eq!(read("bump"), Role::Bot);
    }
}
