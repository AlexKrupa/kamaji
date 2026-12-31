//! The works outside git: one for each session, in the folder where it started. No round reads them,
//! so nothing here runs git.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Value, json};

use super::{NO_WORK, Store, count_tasks, remove};
use crate::core::artifacts::dated;
use crate::core::phase::{Phase, phase, phase_facts};
use crate::core::works::{EndState, WorkEnd};
use crate::core::worktrees::{FolderWork, WorktreeState};
use crate::local::{file_time, is_outside_git};
use crate::persist::save;
use crate::view::View;

/// A session can be resumed in this time after it went away.
const KEPT_SECONDS: i64 = 7 * 86400;

impl Store {
    pub fn folder_work(&self, session: &str) -> Option<FolderWork> {
        self.read(&self.dirs.folder_work(session))
    }

    /// By session.
    pub fn folder_works(&self) -> BTreeMap<String, FolderWork> {
        self.json_files(&self.dirs.kamaji.join("folder-works"))
    }

    /// Computes the phase, so that it is never older than the facts of the write.
    pub fn write_folder_work(&self, session: &str, mut work: FolderWork) {
        self.set_folder_phase(&mut work.state);
        let result = save(&self.dirs.folder_work(session), &work);
        self.written("", "", &format!("work of session {session}"), result);
    }

    pub fn start_folder_work(&self, session: &str, folder: &Path, now: i64) {
        let mut work = FolderWork::in_folder(folder);
        work.state.start_work(None, None, now);
        self.write_folder_work(session, work);
    }

    /// The work stays in its folder, also if the client is in another one.
    pub fn update_folder_work<T>(
        &self,
        session: &str,
        folder: &Path,
        change: impl FnOnce(&mut WorktreeState) -> T,
    ) -> T {
        let mut work = self
            .folder_work(session)
            .unwrap_or_else(|| FolderWork::in_folder(folder));
        let result = change(&mut work.state);
        self.write_folder_work(session, work);
        result
    }

    pub fn finish_folder_work(&self, session: &str, result: String) -> Result<(), String> {
        let mut work = self.folder_work(session).ok_or(NO_WORK)?;
        let active = work.state.works.last_mut().ok_or(NO_WORK)?;
        active.end = Some(WorkEnd {
            state: EndState::Done,
            result: Some(result),
        });
        self.write_folder_work(session, work);
        Ok(())
    }

    /// The files of a work change with no command, and its session and its folder can go away.
    pub fn refresh_folder_works(&self, now: i64) {
        for (session, stored) in self.folder_works() {
            let mut work = stored.clone();
            work.away_since = match self.live_session(&session) {
                true => None,
                false => Some(stored.away_since.unwrap_or(now)),
            };
            let is_old = work.away_since.is_some_and(|since| now - since >= KEPT_SECONDS);
            if is_old || !is_outside_git(&work.state.path) {
                remove(&self.dirs.folder_work(&session));
                self.log("", "", &format!("work of session {session} removed"));
                continue;
            }
            self.set_folder_phase(&mut work.state);
            if work != stored {
                self.write_folder_work(&session, work);
            }
        }
    }

    pub(super) fn folder_sidebar(&self) -> Vec<Value> {
        let works = self.folder_works().into_iter().map(|(session, work)| {
            let active = work.state.active_work();
            json!({
                "path": work.state.path,
                "live": self.live_session(&session),
                "session": session,
                "role": work.state.role,
                "work_kind": active.map(|work| &work.kind),
                "phase": active.map(|work| &work.phase),
            })
        });
        works.collect()
    }

    pub(super) fn folder_views(&self) -> BTreeMap<String, View> {
        let config = self.config.outside_git();
        let views = self.folder_works().into_iter().map(|(session, work)| {
            let key = format!("session-{session}");
            let mut view = self.worktree_view(&key, &work.state, &config);
            // With no branch, a worktree has a branch with no name for its rows.
            view.works.iter_mut().for_each(|work| work.branches.clear());
            view.main = false;
            view.outside_git = true;
            view.session = Some(session);
            (key, view)
        });
        views.collect()
    }

    fn set_folder_phase(&self, state: &mut WorktreeState) {
        let Some(work) = state.active_work() else {
            return;
        };
        let config = self.config.outside_git();
        let dated = dated(&state.artifacts, &config.artifact_folders(), file_time);
        let tasks = count_tasks(state, work, &dated);
        let list = config.phase_list(state.role, work.kind.as_deref());
        let on_commit = list.on_commit.clone().map(Phase::Workflow);
        let phase = match state.is_finished(work, false) {
            true => Some(Phase::Done),
            false => {
                let facts = phase_facts(state, work, &dated, &[], &[], list, tasks.is_some());
                phase(&facts, false)
            }
        };
        state.progress = tasks.filter(|_| phase.is_some() && phase == on_commit);
        if let Some(work) = state.works.last_mut() {
            work.phase = phase;
        }
    }
}
