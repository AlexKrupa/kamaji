//! The commands that give an agent the workflow of the repo.

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use super::{current_client, load_config, record_artifact, take_session};
use crate::config::Config;
use crate::core::artifacts::dated;
use crate::core::phase::{Phase, work_artifacts};
use crate::core::role::Role;
use crate::core::worktrees::{PhaseSource, WorktreeState};
use crate::daemon::store::Store;
use crate::key::canonical_top;
use crate::local::{file_time, git, is_outside_git};
use crate::next_phase::{self, CurrentWork};

/// Reads the state files, so that it starts no daemon and no work.
pub fn context(mut args: Vec<String>, harness_session: Option<String>) -> Result<i32, String> {
    let session = take_session(&mut args, harness_session)?;
    if let Some(arg) = args.first() {
        return Err(format!("unexpected argument: {arg}"));
    }
    let config = load_config(Path::new("."))?;
    let state = current_state(session.as_deref());
    if state.as_ref().is_some_and(|state| is_hub(state, session.as_deref())) {
        return Ok(0);
    }
    let role = state.as_ref().and_then(|state| state.role);
    let work = state.as_ref().and_then(|state| current_work(&config, state));
    let has_git = !is_outside_git(Path::new("."));
    if let Some(text) = next_phase::context(&config, role, work.as_ref(), has_git) {
        println!("{text}");
    }
    Ok(0)
}

/// The files go to the daemon oldest first: of two files with the same time, the later record is the
/// newer one.
pub async fn after_command(mut args: Vec<String>, harness_session: Option<String>) -> Result<i32, String> {
    const USAGE: &str = "usage: kamaji after-command --since <Unix milliseconds> [--session <id>] <command text>";
    let session = take_session(&mut args, harness_session)?;
    let [flag, since, command] = <[String; 3]>::try_from(args).map_err(|_| USAGE)?;
    let since: i64 = since.parse().ok().filter(|_| flag == "--since").ok_or(USAGE)?;
    let config = load_config(Path::new("."))?;
    for file in written_files(&config, &command, since) {
        record_artifact(&config, file, true, session.clone()).await?;
    }
    if !has_new_commit(since) {
        return Ok(0);
    }
    let state = current_state(session.as_deref());
    if state.as_ref().is_some_and(|state| is_hub(state, session.as_deref())) {
        return Ok(0);
    }
    let source = PhaseSource {
        role: state.as_ref().and_then(|state| state.role),
        kind: state
            .as_ref()
            .and_then(|state| current_work(&config, state)?.source.kind),
    };
    if let Some(text) = next_phase::after_commit(&config, &source) {
        println!("{text}");
    }
    Ok(0)
}

fn current_state(session: Option<&str>) -> Option<WorktreeState> {
    let store = Store::new(current_client().dirs);
    match canonical_top(Path::new(".")) {
        Some(top) => store.worktree(&top),
        None if is_outside_git(Path::new(".")) => Some(store.folder_work(session?)?.state),
        None => None,
    }
}

/// Another session in the worktree of a hub, for example with a question, is not a hub session.
fn is_hub(state: &WorktreeState, session: Option<&str>) -> bool {
    let is_other = |hub: &str| session.is_some_and(|session| session != hub);
    state.role == Some(Role::Hub) && !state.hub.as_ref().is_some_and(|hub| is_other(&hub.session))
}

fn current_work(config: &Config, state: &WorktreeState) -> Option<CurrentWork> {
    let work = state.agent_work()?;
    if work.end.is_some() || work.phase == Some(Phase::Done) {
        return None;
    }
    let kind = work.kind.clone().filter(|kind| config.kinds.0.contains_key(kind));
    if kind.is_none() && work.phase.is_none() {
        return None;
    }
    let files = dated(&state.artifacts, &config.artifact_folders(), file_time);
    Some(CurrentWork {
        source: PhaseSource { role: state.role, kind },
        phase: work.phase.clone(),
        files: work_artifacts(state, work, &files)
            .into_iter()
            .map(|file| file.target.clone())
            .collect(),
    })
}

/// The artifact files that changed since `since` and have their name in `command`. The name keeps
/// out the files that other sessions write at the same time. The change time also covers `mv`, which
/// keeps the modification time.
fn written_files(config: &Config, command: &str, since: i64) -> Vec<String> {
    let folders = config.artifact_folders();
    let is_named = |path: &Path| {
        let name = path.file_name().and_then(|name| name.to_str());
        name.is_some_and(|name| command.contains(name))
    };
    let mut files: Vec<(i64, String)> = repo_roots(&config.artifacts.absolute_root())
        .iter()
        .flat_map(|root| folders.names().map(|name| root.join(name)))
        .flat_map(|folder| files_below(&folder))
        .filter(|path| is_named(path))
        .filter_map(|path| Some((change_time(&path)?, path.to_str()?.to_string())))
        .filter(|(time, path)| *time >= since && folders.find(path).is_some())
        .collect();
    files.sort();
    files.into_iter().map(|(_, path)| path).collect()
}

/// `root` is an absolute path with `{repo}` for the repo.
fn repo_roots(root: &str) -> Vec<PathBuf> {
    root.split('/')
        .filter(|name| !name.is_empty())
        .fold(vec![PathBuf::from("/")], |roots, name| match name.contains("{repo}") {
            true => roots.iter().flat_map(|root| entries(root)).collect(),
            false => roots.iter().map(|root| root.join(name)).collect(),
        })
}

fn files_below(folder: &Path) -> Vec<PathBuf> {
    let (folders, files): (Vec<PathBuf>, Vec<PathBuf>) = entries(folder)
        .into_iter()
        .partition(|path| path.is_dir() && !path.is_symlink());
    let below = folders.iter().flat_map(|folder| files_below(folder));
    files.into_iter().chain(below).collect()
}

/// A missing folder has none.
fn entries(folder: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries.map(|entry| entry.path()).collect()
}

/// In Unix milliseconds.
fn change_time(path: &Path) -> Option<i64> {
    let metadata = std::fs::metadata(path).ok()?;
    Some(metadata.ctime() * 1000 + metadata.ctime_nsec() / 1_000_000)
}

/// The time of a commit has only seconds. The reflog file shows if HEAD moved since `since`, and the
/// time of the commit shows that HEAD did not move to an older commit.
fn has_new_commit(since: i64) -> bool {
    let read = |args: &[&str]| Some(git(Path::new("."), args).ok()?.trim_end().to_string());
    let commit_time = || read(&["log", "-1", "--format=%ct"])?.parse::<i64>().ok();
    let head_time = || change_time(Path::new(&read(&["rev-parse", "--git-path", "logs/HEAD"])?));
    commit_time().is_some_and(|time| time >= since / 1000) && head_time().is_none_or(|time| time >= since)
}
