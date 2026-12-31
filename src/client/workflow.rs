//! The command that gives an agent the workflow of the repo.

use std::path::Path;

use super::{current_client, load_config, take_session};
use crate::config::Config;
use crate::core::artifacts::dated;
use crate::core::phase::{Phase, work_artifacts};
use crate::core::role::Role;
use crate::core::worktrees::{PhaseSource, WorktreeState};
use crate::daemon::store::Store;
use crate::key::canonical_top;
use crate::local::{file_time, is_outside_git};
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

/// The state of the worktree of the current folder. Outside git, the state of the session.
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
