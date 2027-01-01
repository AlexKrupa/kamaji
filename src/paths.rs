use std::path::{Path, PathBuf};

use crate::local::git;
use crate::platform::shasum12;

#[derive(Clone)]
pub struct StateDirs {
    pub kamaji: PathBuf,
    pub forge: PathBuf,
    /// One file `<project_ref>-<iid>.json` for each PR.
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
            kamaji: base.join("kamaji"),
            forge: base.join("kamaji/forge"),
            details: base.join("kamaji/details"),
        }
    }

    /// A repo with the git configuration key `kamaji.stateHome` has its own daemon. A client
    /// there starts no daemon, because its binary can have a different forge.
    pub fn for_client(folder: &Path) -> ClientDirs {
        let value = git(folder, &["config", "--type=path", "--get", "kamaji.stateHome"]).unwrap_or_default();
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
        self.kamaji.join(format!("watches/{key}.json"))
    }

    pub fn inbox(&self, key: &str) -> PathBuf {
        self.kamaji.join(format!("inbox/{key}.jsonl"))
    }

    /// The error text of an ended watch, for the next client of its session.
    pub fn error(&self, key: &str) -> PathBuf {
        self.kamaji.join(format!("inbox/{key}.error"))
    }

    pub fn session(&self, id: &str) -> PathBuf {
        self.kamaji.join(format!("sessions/{id}.json"))
    }

    /// The events that the agent got since its last report.
    pub fn delivered(&self, key: &str) -> PathBuf {
        self.kamaji.join(format!("inbox/{key}.delivered.jsonl"))
    }

    /// The events of the last report, for one more report with no delivery in between.
    pub fn last(&self, key: &str) -> PathBuf {
        self.kamaji.join(format!("inbox/{key}.last.jsonl"))
    }

    /// The report fields of the handled rows in the inbox, for the next report of the agent.
    pub fn routing(&self, key: &str) -> PathBuf {
        self.kamaji.join(format!("inbox/{key}.routing"))
    }

    pub fn items(&self, key: &str) -> PathBuf {
        self.kamaji.join(format!("items/{key}.json"))
    }

    /// The retry count of each failed job, as `<ci field of the event>:<job name>`.
    pub fn retries(&self, key: &str) -> PathBuf {
        self.kamaji.join(format!("items/{key}.retries"))
    }

    pub fn asks(&self, key: &str) -> PathBuf {
        self.kamaji.join(format!("asks/{key}.json"))
    }

    /// For the hub, so that a PR starts a route one time.
    pub fn started_routes(&self, key: &str) -> PathBuf {
        self.kamaji.join(format!("routes/{key}.json"))
    }

    pub fn rows(&self, key: &str) -> PathBuf {
        self.kamaji.join(format!("items/{key}.rows"))
    }

    /// The requests of `submit-after-turn` that did not end, and the prompts of the failed ones.
    pub fn submits(&self) -> PathBuf {
        self.kamaji.join("submits")
    }

    pub fn repos(&self) -> PathBuf {
        self.kamaji.join("repos.json")
    }

    pub fn reviews(&self) -> PathBuf {
        self.kamaji.join("reviews.json")
    }

    pub fn worktree(&self, path: &Path) -> PathBuf {
        let hash = shasum12(&path.to_string_lossy());
        self.kamaji.join(format!("worktrees/{hash}.json"))
    }

    pub fn folder_work(&self, session: &str) -> PathBuf {
        self.kamaji.join(format!("folder-works/{session}.json"))
    }

    pub fn works(&self, repo: &Path) -> PathBuf {
        let hash = shasum12(&repo.to_string_lossy());
        self.kamaji.join(format!("works/{hash}.json"))
    }

    /// How far the schedule of each scheduled route is done. Two repos can have one slug.
    pub fn schedules(&self, repo: &Path) -> PathBuf {
        let hash = shasum12(&repo.to_string_lossy());
        self.kamaji.join(format!("schedules/{hash}.json"))
    }

    /// A stop or a restart does not wait for a round, so the next daemon start deletes the folder.
    pub fn rounds(&self) -> PathBuf {
        self.kamaji.join("rounds")
    }

    pub fn socket(&self) -> PathBuf {
        self.kamaji.join("daemon.sock")
    }

    pub fn lock(&self) -> PathBuf {
        self.kamaji.join("daemon.lock")
    }

    pub fn pid(&self) -> PathBuf {
        self.kamaji.join("daemon.pid")
    }

    pub fn log(&self) -> PathBuf {
        self.kamaji.join("kamaji.log")
    }

    pub fn events(&self) -> PathBuf {
        self.kamaji.join("events.jsonl")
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

/// A leading `~/` of a path in the config is the home folder.
pub fn absolute(path: &str) -> String {
    match path.strip_prefix("~/") {
        Some(rest) => format!("{}/{rest}", home().display()),
        None => path.to_string(),
    }
}

/// The kamaji folder, with `skills/` and `references/`: `KAMAJI_ROOT`, else the folder of the
/// build.
pub fn root() -> PathBuf {
    std::env::var_os("KAMAJI_ROOT")
        .filter(|value| !value.is_empty())
        .map_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")), PathBuf::from)
}
