use std::path::{Path, PathBuf};

use crate::local::git;
use crate::platform::shasum12;

#[derive(Clone)]
pub struct StateDirs {
    pub watchd: PathBuf,
    pub forge: PathBuf,
    /// The detail cache: one file `<project_ref>-<iid>.json` for each PR.
    pub details: PathBuf,
}

pub struct ClientDirs {
    pub dirs: StateDirs,
    pub start: bool,
}

impl StateDirs {
    pub fn from_env() -> StateDirs {
        let base = match std::env::var_os("XDG_STATE_HOME") {
            Some(dir) if !dir.is_empty() => PathBuf::from(dir),
            _ => home().join(".local/state"),
        };
        StateDirs::from_base(&base)
    }

    pub fn from_base(base: &Path) -> StateDirs {
        StateDirs {
            watchd: base.join("watchd"),
            forge: base.join("watchd/forge"),
            details: base.join("watchd/details"),
        }
    }

    /// A repo with the git configuration key `watchd.stateHome` has its own daemon. A client
    /// there starts no daemon, because its binary can have a different forge.
    pub fn for_client(folder: &Path) -> ClientDirs {
        let value = git(folder, &["config", "--type=path", "--get", "watchd.stateHome"]).unwrap_or_default();
        match value.trim_end() {
            "" => ClientDirs {
                dirs: StateDirs::from_env(),
                start: true,
            },
            base => ClientDirs {
                dirs: StateDirs::from_base(Path::new(base)),
                start: false,
            },
        }
    }

    pub fn forge_state(&self, key: &str) -> PathBuf {
        self.forge.join(format!("{key}.json"))
    }

    pub fn watch(&self, key: &str) -> PathBuf {
        self.watchd.join(format!("watches/{key}.json"))
    }

    pub fn inbox(&self, key: &str) -> PathBuf {
        self.watchd.join(format!("inbox/{key}.jsonl"))
    }

    /// The error text of an ended watch, for the next client of its session.
    pub fn error(&self, key: &str) -> PathBuf {
        self.watchd.join(format!("inbox/{key}.error"))
    }

    pub fn session(&self, id: &str) -> PathBuf {
        self.watchd.join(format!("sessions/{id}.json"))
    }

    pub fn last(&self, key: &str) -> PathBuf {
        self.watchd.join(format!("inbox/{key}.last.jsonl"))
    }

    /// The report fields of the handled rows in the inbox, for the next report of the agent.
    pub fn routing(&self, key: &str) -> PathBuf {
        self.watchd.join(format!("inbox/{key}.routing"))
    }

    pub fn items(&self, key: &str) -> PathBuf {
        self.watchd.join(format!("items/{key}.json"))
    }

    /// The retry count of each failed job, as `<pipeline id>:<job name>`.
    pub fn retries(&self, key: &str) -> PathBuf {
        self.watchd.join(format!("items/{key}.retries"))
    }

    /// The route start of each row with an ask to the agent and no answer.
    pub fn asks(&self, key: &str) -> PathBuf {
        self.watchd.join(format!("asks/{key}.json"))
    }

    /// The route and PR of each route start or ask of the hub, so that a PR starts a route one time.
    pub fn started_routes(&self, key: &str) -> PathBuf {
        self.watchd.join(format!("routes/{key}.json"))
    }

    /// The rows of the newest report of the key as JSON, for the view.
    pub fn rows(&self, key: &str) -> PathBuf {
        self.watchd.join(format!("items/{key}.rows"))
    }

    /// The requests of `submit-after-turn` that did not end, and the prompts of the failed ones.
    pub fn submits(&self) -> PathBuf {
        self.watchd.join("submits")
    }

    pub fn repos(&self) -> PathBuf {
        self.watchd.join("repos.json")
    }

    pub fn reviews(&self) -> PathBuf {
        self.watchd.join("reviews.json")
    }

    pub fn worktree(&self, path: &Path) -> PathBuf {
        let hash = shasum12(&path.to_string_lossy());
        self.watchd.join(format!("worktrees/{hash}.json"))
    }

    /// The scratch folders of the forge rounds. A stop or a restart does not wait for a round, so
    /// the next daemon start deletes the folder.
    pub fn rounds(&self) -> PathBuf {
        self.watchd.join("rounds")
    }

    pub fn socket(&self) -> PathBuf {
        self.watchd.join("daemon.sock")
    }

    pub fn lock(&self) -> PathBuf {
        self.watchd.join("daemon.lock")
    }

    pub fn pid(&self) -> PathBuf {
        self.watchd.join("daemon.pid")
    }

    pub fn log(&self) -> PathBuf {
        self.watchd.join("watchd.log")
    }

    pub fn events(&self) -> PathBuf {
        self.watchd.join("events.jsonl")
    }
}

/// The ID is also a file name of the daemon.
pub fn session_id(value: Option<String>) -> Result<String, String> {
    let valid = |id: &String| {
        !id.is_empty()
            && !id.starts_with('.')
            && id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
    };
    value.filter(valid).ok_or_else(|| "--session needs an ID".to_string())
}

pub fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

/// The watchd folder, with `skills/` and `references/`: `WATCHD_ROOT`, else the folder of the
/// build.
pub fn root() -> PathBuf {
    std::env::var_os("WATCHD_ROOT")
        .filter(|value| !value.is_empty())
        .map_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")), PathBuf::from)
}
