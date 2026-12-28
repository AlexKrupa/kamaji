//! The works of all worktrees of a repo.

use std::path::Path;

use super::Store;
use crate::core::artifacts::{ArtifactFolders, dated};
use crate::core::works::{RepoWork, RepoWorks, WorkId};
use crate::core::worktrees::WorktreeState;
use crate::local::file_time;
use crate::persist::save;
use crate::platform::now_seconds;
use crate::view::phase_text;

impl Store {
    fn repo_works(&self, repo: &Path) -> RepoWorks {
        self.read(&self.dirs.works(repo)).unwrap_or_default()
    }

    fn write_repo_works(&self, repo: &Path, works: &RepoWorks) {
        if let Err(error) = save(&self.dirs.works(repo), works) {
            self.log("", "", &format!("{}: works not written: {error}", repo.display()));
        }
    }

    pub fn next_work_id(&self, repo: &Path, parent: Option<&WorkId>) -> WorkId {
        let mut works = self.repo_works(repo);
        let id = works.next_id(parent);
        self.write_repo_works(repo, &works);
        id
    }

    /// The works of a version with no work ids get their ids.
    pub fn add_work_ids(&self) {
        for state in self.worktrees() {
            if state.works.iter().any(|work| work.work_id.is_none()) {
                self.write_worktree(&state);
            }
        }
    }

    fn worktrees_of(&self, repo: &Path) -> impl Iterator<Item = WorktreeState> {
        self.worktrees().into_iter().filter(move |state| state.repo == repo)
    }

    /// Each parent comes before its children.
    pub fn works(&self, repo: &Path) -> Vec<RepoWork> {
        let folders = self.config.get(repo).artifact_folders();
        let mut works: Vec<RepoWork> = self
            .worktrees_of(repo)
            .flat_map(|state| works_in(&state, &folders))
            .collect();
        works.sort_by(|first, second| first.id.cmp(&second.id));
        works
    }

    /// The parent of a split from the worktree `top`: its active work, or none for the main worktree.
    pub fn split_parent(&self, repo: &Path, top: &Path) -> Option<WorkId> {
        if top == repo {
            return None;
        }
        self.update_worktree(top, |state| state.ensure_work(now_seconds()));
        self.worktree(top)?.agent_work()?.work_id.clone()
    }
}

fn works_in(state: &WorktreeState, folders: &ArtifactFolders) -> Vec<RepoWork> {
    let files = dated(&state.artifacts, folders, file_time);
    let active_id = state.active_work().map(|work| work.id);
    let works = state.works.iter().filter_map(|work| {
        let progress = state.progress.filter(|_| Some(work.id) == active_id);
        let is_own = |branch: Option<&str>, recorded: u64| {
            let owner = branch.and_then(|branch| state.work_of(branch));
            owner.map_or(recorded, |owner| owner.id) == work.id
        };
        let own_files = files.iter().filter(|file| is_own(file.branch.as_deref(), file.work));
        Some(RepoWork {
            id: work.work_id.clone()?,
            title: work.shown_title(),
            phase: phase_text(work.phase.clone(), progress),
            branches: work.branches.clone(),
            files: own_files.map(|file| file.target.clone()).collect(),
            worktree: state.path.clone(),
            is_open: state.is_open_work(work),
        })
    });
    works.collect()
}
