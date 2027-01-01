//! The Rust code outside `ScriptWorkspaces` runs no skill script.

use std::path::{Path, PathBuf};

use crate::config::Launch;
use crate::core::role::Role;
use crate::paths::root;

pub trait Workspaces: Send + Sync {
    fn start_agent(&self, repo: &Path, start: &AgentStart) -> Result<(), StartError>;

    /// Gives the new branch.
    fn start_new(&self, repo: &Path, start: &NewStart) -> Result<String, StartError>;

    /// Only the linked worktrees of the repo.
    fn agent_branches(&self, repo: &Path) -> Result<Vec<String>, String>;
}

pub struct AgentStart {
    pub title: String,
    pub branch: String,
    pub role: Role,
    pub launch: Launch,
    /// Moves a local branch that diverged from origin to the origin tip first.
    pub reset_local: bool,
}

pub struct NewStart {
    /// None if the branch format has no ticket id.
    pub placeholder: Option<String>,
    pub title: String,
    pub role: Role,
    pub launch: Launch,
}

#[derive(Debug, PartialEq)]
pub enum StartError {
    /// An agent works on the branch already.
    Busy,
    Failed(String),
}

/// The `work-start.sh` exit code of a branch that is open in a workspace already.
const BUSY_EXIT_CODE: i32 = 5;

pub struct ScriptWorkspaces {
    pub scripts: PathBuf,
}

impl ScriptWorkspaces {
    fn run_launch<'a>(
        &self,
        mut args: Vec<&'a std::ffi::OsStr>,
        role: Role,
        launch: &'a Launch,
        repo: &Path,
    ) -> Result<String, StartError> {
        args.push("--role".as_ref());
        args.push(role.as_str().as_ref());
        let stdin = match launch {
            Launch::Skill {
                skill,
                args: skill_args,
            } => {
                args.push("--skill".as_ref());
                args.push(skill.as_ref());
                args.push(skill_args.as_ref());
                None
            }
            Launch::Prompt(prompt) => Some(prompt.as_str()),
        };
        self.run_skill_script("work/work-start.sh", &args, repo, stdin)
            .map_err(|(code, text)| match code {
                Some(BUSY_EXIT_CODE) => StartError::Busy,
                _ => StartError::Failed(text),
            })
    }

    /// Writes `stdin` to the script (none: empty input). Gives the stdout text, or on failure the
    /// exit code (none for a signal or a failed spawn) with the stderr text.
    fn run_skill_script(
        &self,
        script: &str,
        args: &[&std::ffi::OsStr],
        folder: &Path,
        stdin: Option<&str>,
    ) -> Result<String, (Option<i32>, String)> {
        let path = self.scripts.join(script);
        let mut command = std::process::Command::new(&path);
        // bin/mux.sh finds the multiplexer of the repo with MUX_REPO instead.
        remove_multiplexer(&mut command);
        let failed = |error: std::io::Error| (None, format!("{}: {error}", path.display()));
        let mut child = command
            .env("MUX_REPO", folder)
            .args(args)
            .current_dir(folder)
            .stdin(match stdin {
                Some(_) => std::process::Stdio::piped(),
                None => std::process::Stdio::null(),
            })
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(failed)?;
        if let (Some(text), Some(mut pipe)) = (stdin, child.stdin.take()) {
            // A script that exits before it reads all input closes the pipe. Its exit code reports it.
            let _ = std::io::Write::write_all(&mut pipe, text.as_bytes());
        }
        let output = child.wait_with_output().map_err(failed)?;
        match output.status.success() {
            true => Ok(String::from_utf8_lossy(&output.stdout).to_string()),
            false => Err((
                output.status.code(),
                String::from_utf8_lossy(&output.stderr).trim_end().to_string(),
            )),
        }
    }
}

/// The daemon keeps the multiplexer variables of the pane that started it.
pub fn remove_multiplexer(command: &mut std::process::Command) {
    for (name, _) in std::env::vars_os() {
        let text = name.to_string_lossy();
        if ["HERDR_", "REX_", "MUX_"].iter().any(|prefix| text.starts_with(prefix)) {
            command.env_remove(&name);
        }
    }
}

impl Workspaces for ScriptWorkspaces {
    fn start_agent(&self, repo: &Path, start: &AgentStart) -> Result<(), StartError> {
        let mut args: Vec<&std::ffi::OsStr> = vec![
            start.title.as_ref(),
            "--branch".as_ref(),
            start.branch.as_ref(),
            "--no-track".as_ref(),
        ];
        if start.reset_local {
            args.push("--reset-local".as_ref());
        }
        self.run_launch(args, start.role, &start.launch, repo).map(|_| ())
    }

    fn start_new(&self, repo: &Path, start: &NewStart) -> Result<String, StartError> {
        let title: &std::ffi::OsStr = start.title.as_ref();
        let mut args = match &start.placeholder {
            Some(placeholder) => vec![
                placeholder.as_ref(),
                title,
                "--placeholder".as_ref(),
                placeholder.as_ref(),
            ],
            None => vec![title],
        };
        args.push("--whole-slug".as_ref());
        let output = self.run_launch(args, start.role, &start.launch, repo)?;
        serde_json::from_str::<serde_json::Value>(&output)
            .ok()
            .and_then(|json| json["branch"].as_str().map(str::to_string))
            .ok_or_else(|| StartError::Failed(format!("work-start.sh printed no branch: {output}")))
    }

    fn agent_branches(&self, repo: &Path) -> Result<Vec<String>, String> {
        let text = self
            .run_skill_script("hub/hub-status.sh", &["--repo".as_ref(), repo.as_os_str()], repo, None)
            .map_err(|(_, text)| text)?;
        // The fields: pane id, status, branch, cwd, title.
        Ok(text
            .lines()
            .filter_map(|line| line.split('\t').nth(2))
            .map(str::to_string)
            .collect())
    }
}

/// The workspaces of the tests: each call adds one line to `<dir>/calls`.
#[cfg(feature = "test-support")]
pub struct FakeWorkspaces {
    pub dir: PathBuf,
}

#[cfg(feature = "test-support")]
impl FakeWorkspaces {
    fn call(&self, line: &str) {
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join("calls"));
        if let Ok(mut log) = log {
            let _ = std::io::Write::write_all(&mut log, format!("{line}\n").as_bytes());
        }
    }

    /// The file `<dir>/start` gives the result: `ok` (also with no file), `busy`, or an error text.
    /// The file `<dir>/start-sleep` gives the seconds of the start. A start waits while the file
    /// `<dir>/start-hold` exists, but not longer than 20 seconds.
    fn start_result(&self) -> Result<(), StartError> {
        if let Ok(seconds) = std::fs::read_to_string(self.dir.join("start-sleep")) {
            std::thread::sleep(std::time::Duration::from_secs(seconds.trim().parse().unwrap_or(0)));
        }
        let held_from = std::time::Instant::now();
        while self.dir.join("start-hold").exists() && held_from.elapsed().as_secs() < 20 {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let result = std::fs::read_to_string(self.dir.join("start")).unwrap_or_default();
        match result.trim() {
            "" | "ok" => Ok(()),
            "busy" => Err(StartError::Busy),
            text => Err(StartError::Failed(text.to_string())),
        }
    }
}

#[cfg(feature = "test-support")]
fn launch_text(launch: &Launch) -> String {
    match launch {
        Launch::Skill { skill, args } => format!("{skill} {args}"),
        Launch::Prompt(prompt) => format!("prompt {prompt}"),
    }
}

#[cfg(feature = "test-support")]
impl Workspaces for FakeWorkspaces {
    fn start_agent(&self, _repo: &Path, start: &AgentStart) -> Result<(), StartError> {
        let reset = if start.reset_local { " --reset-local" } else { "" };
        self.call(&format!(
            "start_agent {}{reset} {}",
            start.branch,
            launch_text(&start.launch)
        ));
        self.start_result()
    }

    fn start_new(&self, _repo: &Path, start: &NewStart) -> Result<String, StartError> {
        self.call(&format!("start_new {} {}", start.title, launch_text(&start.launch)));
        let slug = start.title.replace(' ', "-");
        self.start_result().map(|()| match &start.placeholder {
            Some(placeholder) => format!("{placeholder}/{slug}"),
            None => slug,
        })
    }

    /// The file `<dir>/branches` gives one branch on each line, and the file `<dir>/branches-error`
    /// gives the error text of a failed list.
    fn agent_branches(&self, repo: &Path) -> Result<Vec<String>, String> {
        self.call(&format!("agent_branches {}", repo.display()));
        if let Ok(error) = std::fs::read_to_string(self.dir.join("branches-error")) {
            return Err(error);
        }
        let text = std::fs::read_to_string(self.dir.join("branches")).unwrap_or_default();
        Ok(text.lines().map(str::to_string).collect())
    }
}

pub fn workspaces_of() -> Box<dyn Workspaces> {
    #[cfg(feature = "test-support")]
    if let Some(dir) = std::env::var_os("KAMAJI_FAKE_WORKSPACES").filter(|value| !value.is_empty()) {
        return Box::new(FakeWorkspaces { dir: dir.into() });
    }
    Box::new(ScriptWorkspaces {
        scripts: root().join("skills"),
    })
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::scratch::Scratch;

    /// The `work/work-start.sh` of the folder writes its arguments to `<folder>/args`, one on each
    /// line, and its stdin to `<folder>/stdin`. It prints a branch, writes the stderr text, and
    /// exits with the code.
    fn scripts(name: &str, code: i32, stderr: &str) -> Scratch {
        let folder = Scratch::new("workspaces", name);
        std::fs::create_dir_all(folder.join("work")).unwrap();
        let script = folder.join("work/work-start.sh");
        let text = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" >\"$(dirname \"$0\")/../args\"\ncat >\"$(dirname \"$0\")/../stdin\"\n\
             echo '{{\"branch\": \"route-x-1/route-x-mr-1\"}}'\necho '{stderr}' >&2\nexit {code}\n"
        );
        std::fs::write(&script, text).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        folder
    }

    #[test]
    fn a_busy_exit_code_is_busy_and_other_failures_are_failed() {
        let start = AgentStart {
            title: "Add foo".to_string(),
            branch: "ABC-1/foo".to_string(),
            role: Role::Theirs,
            launch: Launch::Skill {
                skill: "review-pr".to_string(),
                args: "https://g/pr/5 focus on the API".to_string(),
            },
            reset_local: false,
        };
        let busy = scripts("busy", 5, "work-start: ABC-1/foo is open in workspace w1 already");
        let failed = scripts("failed", 1, "work-start: not a git repo: /x");

        let busy_result = ScriptWorkspaces {
            scripts: busy.to_path_buf(),
        }
        .start_agent(&busy, &start);
        let failed_result = ScriptWorkspaces {
            scripts: failed.to_path_buf(),
        }
        .start_agent(&failed, &start);
        let args = std::fs::read_to_string(busy.join("args"));

        assert_eq!(busy_result, Err(StartError::Busy));
        assert_eq!(
            failed_result,
            Err(StartError::Failed("work-start: not a git repo: /x".to_string()))
        );
        assert_eq!(
            args.unwrap(),
            "Add foo\n--branch\nABC-1/foo\n--no-track\n--role\ntheirs\n--skill\nreview-pr\nhttps://g/pr/5 focus on the API\n"
        );
    }

    #[test]
    fn a_start_with_reset_local_passes_the_flag() {
        let start = AgentStart {
            title: "Bump foo".to_string(),
            branch: "renovate/foo".to_string(),
            role: Role::Bot,
            launch: Launch::Skill {
                skill: "bump".to_string(),
                args: "https://g/pr/7".to_string(),
            },
            reset_local: true,
        };
        let folder = scripts("reset-local", 0, "");

        let result = ScriptWorkspaces {
            scripts: folder.to_path_buf(),
        }
        .start_agent(&folder, &start);
        let args = std::fs::read_to_string(folder.join("args"));

        assert_eq!(result, Ok(()));
        assert_eq!(
            args.unwrap(),
            "Bump foo\n--branch\nrenovate/foo\n--no-track\n--reset-local\n--role\nbot\n--skill\nbump\nhttps://g/pr/7\n"
        );
    }

    #[test]
    fn a_script_gets_the_repo_and_no_multiplexer_variables_of_the_daemon() {
        let folder = Scratch::new("workspaces", "env");
        std::fs::create_dir_all(folder.join("hub")).unwrap();
        let script = folder.join("hub/hub-status.sh");
        std::fs::write(&script, "#!/bin/sh\nenv >\"$(dirname \"$0\")/../env\"\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let result = ScriptWorkspaces {
            scripts: folder.to_path_buf(),
        }
        .agent_branches(&folder);
        let env = std::fs::read_to_string(folder.join("env")).unwrap_or_default();

        assert_eq!(result, Ok(Vec::new()));
        assert!(env.lines().any(|line| line == format!("MUX_REPO={}", folder.display())));
        let leaked: Vec<&str> = env
            .lines()
            .filter(|line| line.starts_with("HERDR_") || line.starts_with("REX_"))
            .collect();
        assert_eq!(leaked, Vec::<&str>::new());
    }

    #[test]
    fn run_skill_script_passes_stdin() {
        let folder = Scratch::new("workspaces", "stdin");
        std::fs::create_dir_all(folder.join("work")).unwrap();
        let script = folder.join("work/cat.sh");
        std::fs::write(&script, "#!/bin/sh\ncat\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let workspaces = ScriptWorkspaces {
            scripts: folder.to_path_buf(),
        };

        let with_text = workspaces.run_skill_script("work/cat.sh", &[], &folder, Some("first prompt"));
        let without = workspaces.run_skill_script("work/cat.sh", &[], &folder, None);

        assert_eq!(with_text, Ok("first prompt".to_string()));
        assert_eq!(without, Ok(String::new()));
    }

    #[test]
    fn start_new_passes_the_placeholder_and_the_launch() {
        let folder = scripts("new", 0, "");
        let workspaces = ScriptWorkspaces {
            scripts: folder.to_path_buf(),
        };
        let new_start = |launch| NewStart {
            placeholder: Some("route-x-1".to_string()),
            title: "route x mr 1".to_string(),
            role: Role::Bot,
            launch,
        };

        let skill = workspaces.start_new(
            &folder,
            &new_start(Launch::Skill {
                skill: "review-pr".to_string(),
                args: "u".to_string(),
            }),
        );
        let skill_args = std::fs::read_to_string(folder.join("args")).unwrap();
        let prompt = workspaces.start_new(&folder, &new_start(Launch::Prompt("do it".to_string())));
        let prompt_args = std::fs::read_to_string(folder.join("args")).unwrap();
        let prompt_stdin = std::fs::read_to_string(folder.join("stdin")).unwrap();

        assert_eq!(skill, Ok("route-x-1/route-x-mr-1".to_string()));
        assert_eq!(prompt, Ok("route-x-1/route-x-mr-1".to_string()));
        assert_eq!(prompt_stdin, "do it");
        assert_eq!(
            skill_args,
            "route-x-1\nroute x mr 1\n--placeholder\nroute-x-1\n--whole-slug\n--role\nbot\n--skill\nreview-pr\nu\n"
        );
        assert_eq!(
            prompt_args,
            "route-x-1\nroute x mr 1\n--placeholder\nroute-x-1\n--whole-slug\n--role\nbot\n"
        );
    }

    #[test]
    fn start_new_with_no_placeholder_passes_only_the_title() {
        let folder = scripts("new-no-placeholder", 0, "");
        let workspaces = ScriptWorkspaces {
            scripts: folder.to_path_buf(),
        };

        let result = workspaces.start_new(
            &folder,
            &NewStart {
                placeholder: None,
                title: "debug main ci 7".to_string(),
                role: Role::Mine,
                launch: Launch::Prompt("do it".to_string()),
            },
        );
        let args = std::fs::read_to_string(folder.join("args")).unwrap();

        assert!(result.is_ok());
        assert_eq!(args, "debug main ci 7\n--whole-slug\n--role\nmine\n");
    }
}
