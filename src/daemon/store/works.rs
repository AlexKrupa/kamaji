//! The works of all worktrees of a repo.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use super::Store;
use crate::core::artifacts::{ArtifactFolders, dated};
use crate::core::conflicts::WorkPair;
use crate::core::phase::{is_ended, open_prs};
use crate::core::works::{EndState, RepoWork, RepoWorks, WorkEnd, WorkId, WorkLine};
use crate::core::worktrees::{Work, WorktreeState};
use crate::local::file_time;
use crate::persist::save;
use crate::platform::{now_seconds, process_alive};
use crate::view::phase_text;

pub const NO_WORK: &str = "this folder has no work";

impl Store {
    fn repo_works(&self, repo: &Path) -> RepoWorks {
        self.read(&self.dirs.works(repo)).unwrap_or_default()
    }

    fn write_repo_works(&self, repo: &Path, works: &RepoWorks) {
        let result = save(&self.dirs.works(repo), works);
        self.written("", "", &format!("{}: works", repo.display()), result);
    }

    pub fn next_work_id(&self, repo: &Path, parent: Option<&WorkId>) -> WorkId {
        let mut works = self.repo_works(repo);
        let id = works.next_id(parent);
        self.write_repo_works(repo, &works);
        id
    }

    /// Gives ids to the works from a version without work ids.
    pub fn add_work_ids(&self) {
        for state in self.worktrees() {
            if state.works.iter().any(|work| work.work_id.is_none()) {
                self.write_worktree(&state);
            }
        }
    }

    pub fn worktrees_of(&self, repo: &Path) -> impl Iterator<Item = WorktreeState> {
        self.worktrees().into_iter().filter(move |state| state.repo == repo)
    }

    /// The checked-out branches of the worktrees whose active work has ended.
    pub fn branches_of_ended_works(&self, repo: &Path) -> BTreeSet<String> {
        self.worktrees_of(repo)
            .filter(|state| state.active_work().is_some_and(|work| work.end.is_some()))
            .filter_map(|state| state.branch)
            .collect()
    }

    /// Each parent comes before its children.
    pub fn works(&self, repo: &Path) -> Vec<RepoWork> {
        let folders = self.config.get(repo).artifact_folders();
        let mut works: Vec<RepoWork> = self
            .worktrees_of(repo)
            .flat_map(|state| works_in(&state, &folders))
            .chain(self.repo_works(repo).gone)
            .collect();
        works.sort_by(|first, second| first.id.cmp(&second.id));
        works
    }

    /// The parent of a new child work of `top`: its active work, or none for the main worktree.
    pub fn parent_work(&self, repo: &Path, top: &Path) -> Option<WorkId> {
        if top == repo {
            return None;
        }
        self.update_worktree(top, |state| {
            state.ensure_work(now_seconds());
        });
        self.worktree(top)?.agent_work()?.work_id.clone()
    }

    /// The works that have an open child work.
    pub fn open_parents(&self) -> OpenParents {
        let parents = self.worktrees().into_iter().flat_map(|state| {
            let open = state.works.iter().filter(|work| state.is_open_work(work));
            let ids: Vec<WorkId> = open.filter_map(|work| work.work_id.as_ref()?.parent()).collect();
            ids.into_iter().map(move |id| (state.repo.clone(), id))
        });
        OpenParents(parents.collect())
    }

    /// Sets the end of each work, and tells it. Returns true if an end changed.
    pub fn update_ends(&self) -> bool {
        let mut changed = false;
        let open_parents = self.open_parents();
        for state in self.worktrees() {
            let stays = |work: &Work| {
                let has_open_child = open_parents.contains(&state.repo, work);
                !has_open_child || state.is_finished(work, has_open_child)
            };
            let ends: Vec<Option<WorkEnd>> = state
                .ends()
                .into_iter()
                .zip(&state.works)
                .map(|(end, work)| end.filter(|_| stays(work)))
                .collect();
            if state.works.iter().map(|work| &work.end).eq(&ends) {
                continue;
            }
            for (work, end) in state.works.iter().zip(&ends) {
                if let (None, Some(end)) = (&work.end, end) {
                    self.tell_end(&state.repo, work.work_id.as_ref(), work.shown_title(), end);
                }
            }
            self.update_worktree(&state.path, |state| {
                for (work, end) in state.works.iter_mut().zip(ends) {
                    work.end = end;
                }
            });
            changed = true;
        }
        changed
    }

    /// It comes before the write of the end: after a crash between the two, the end is told again and
    /// not lost.
    fn tell_end(&self, repo: &Path, id: Option<&WorkId>, title: Option<String>, end: &WorkEnd) {
        let Some(id) = id else {
            return;
        };
        let line = WorkLine::ended(id.clone(), title, end.clone());
        for mut state in self.worktrees_of(repo) {
            if state.tell_end(id, &line) {
                self.write_worktree(&state);
            }
        }
    }

    /// The record of the repo keeps the works of a gone worktree, unless the repo is gone too.
    pub fn remove_worktrees(&self, paths: &[&PathBuf]) {
        let repos = self.repos();
        let states = paths.iter().filter_map(|path| self.worktree(path));
        for state in states.filter(|state| repos.contains(&state.repo)) {
            self.record_gone(&state);
        }
        for path in paths {
            self.remove_worktree(path);
        }
    }

    fn record_gone(&self, state: &WorktreeState) {
        let folders = self.config.get(&state.repo).artifact_folders();
        let removed = WorkEnd {
            state: EndState::Removed,
            result: None,
        };
        let new_end = |id: &WorkId| {
            let mut waiting = state.works.iter().filter(|work| work.waits_for_child);
            let waiting = waiting.find(|work| work.work_id.as_ref() == Some(id));
            waiting.map_or(removed.clone(), |work| state.branches_end(work))
        };
        let gone: Vec<RepoWork> = works_in(state, &folders)
            .into_iter()
            .map(|work| {
                let end = work.end.clone().unwrap_or_else(|| {
                    let end = new_end(&work.id);
                    self.tell_end(&state.repo, Some(&work.id), work.title.clone(), &end);
                    end
                });
                RepoWork { end: Some(end), ..work }
            })
            .collect();
        if gone.is_empty() {
            return;
        }
        let mut works = self.repo_works(&state.repo);
        works.gone.retain(|known| gone.iter().all(|work| work.id != known.id));
        works.gone.extend(gone);
        self.write_repo_works(&state.repo, &works);
    }

    /// The end of `kamaji done` for the active work of `folder`.
    pub fn finish_work(&self, folder: &Path, result: String) -> Result<(), String> {
        let state = self.worktree(folder).ok_or(NO_WORK)?;
        let work = state.agent_work().ok_or(NO_WORK)?;
        let has_open_review = || {
            let mut links = self.reviews().into_iter();
            links.any(|link| link.worktree == state.path && !is_ended(&state, link.number))
        };
        if !open_prs(&state, work).is_empty() || has_open_review() {
            return Err("the work has an open PR: it ends when the PR is merged or closed".to_string());
        }
        if self.open_parents().contains(&state.repo, work) {
            return Err("the work has an open child work: it can end after its children".to_string());
        }
        let end = WorkEnd {
            state: EndState::Done,
            result: Some(result),
        };
        self.tell_end(&state.repo, work.work_id.as_ref(), work.shown_title(), &end);
        self.update_worktree(folder, |state| {
            if let Some(work) = state.works.last_mut() {
                work.end = Some(end);
            }
        });
        Ok(())
    }

    /// The end of the work `id` goes to the active work of `folder`, at once if the work ended.
    pub fn tell_after(&self, folder: &Path, id: &str) -> Result<(), String> {
        let state = self.worktree(folder).ok_or(NO_WORK)?;
        let own = state.agent_work().ok_or(NO_WORK)?;
        let work = self.other_work(&state.repo, own.work_id.as_ref(), id)?;
        if work.end.is_none() && !work.is_open {
            return Err(format!("another work replaced it, and it has no open branch: {id}"));
        }
        self.update_worktree(folder, |state| match (work.end, state.works.last_mut()) {
            (Some(end), _) => state.add_line(WorkLine::ended(work.id, work.title, end)),
            (None, Some(own)) if !own.after.contains(&work.id) => own.after.push(work.id),
            (None, _) => {}
        });
        Ok(())
    }

    fn other_work(&self, repo: &Path, own: Option<&WorkId>, id: &str) -> Result<RepoWork, String> {
        let work = self.known_work(repo, id)?;
        match Some(&work.id) == own {
            true => Err(format!("this is the work of this folder: {id}")),
            false => Ok(work),
        }
    }

    fn known_work(&self, repo: &Path, id: &str) -> Result<RepoWork, String> {
        let known = self.works(repo).into_iter().find(|work| work.id.to_string() == id);
        known.ok_or_else(|| format!("unknown work: {id}"))
    }

    /// Returns a line for each work with no running agent.
    pub fn send_message(&self, folder: &Path, to: &str, text: &str) -> Result<String, String> {
        let state = self.worktree(folder).ok_or(NO_WORK)?;
        let own = state.agent_work().ok_or(NO_WORK)?;
        let own_id = own.work_id.clone().ok_or(NO_WORK)?;
        let targets = match to {
            "parent" => {
                let parent = own_id.parent().ok_or("this work has no parent")?;
                vec![self.known_work(&state.repo, &parent.to_string())?]
            }
            "children" => {
                let mut works = self.works(&state.repo);
                works.retain(|work| work.end.is_none() && work.id.parent().as_ref() == Some(&own_id));
                // Several children can be in one worktree with one agent.
                let mut worktrees = HashSet::new();
                works.retain(|work| worktrees.insert(work.worktree.clone()));
                works
            }
            id => vec![self.other_work(&state.repo, Some(&own_id), id)?],
        };
        if targets.is_empty() {
            return Err("this work has no open child".to_string());
        }
        let line = WorkLine::Message {
            from: own_id,
            title: own.shown_title(),
            text: text.to_string(),
        };
        let mut waiting = Vec::new();
        for work in targets {
            let worktree = work
                .worktree
                .filter(|_| work.end.is_none())
                .ok_or_else(|| format!("the work has ended: {}", work.id))?;
            self.update_worktree(&worktree, |state| state.lines.push(line.clone()));
            if self.line_session(&worktree).is_none() {
                waiting.push(format!("{}: no agent runs in its worktree, the message waits", work.id));
            }
        }
        Ok(waiting.join("\n"))
    }

    pub fn pairs(&self, repo: &Path) -> Vec<WorkPair> {
        self.repo_works(repo).pairs
    }

    /// The lines come before the write of the pairs: after a crash between the two, a conflict is told
    /// again and not lost.
    pub fn set_pairs(&self, repo: &Path, pairs: Vec<WorkPair>, lines: Vec<(PathBuf, WorkLine)>) {
        for (worktree, line) in lines {
            self.update_worktree(&worktree, |state| state.add_line(line));
        }
        let works = self.repo_works(repo);
        self.write_repo_works(repo, &RepoWorks { pairs, ..works });
    }

    /// The live session of the worktree that gets its lines: the one with a watch there, else the
    /// newest one.
    fn line_session(&self, worktree: &Path) -> Option<String> {
        let watches = self.watches();
        let has_watch = |id: &str| {
            let mut own = watches.iter().filter(|watch| watch.session == id);
            own.any(|watch| watch.repo.canonicalize().is_ok_and(|repo| repo == worktree))
        };
        self.sessions()
            .into_iter()
            .filter(|(_, session)| session.worktree.as_deref() == Some(worktree))
            .filter(|(_, session)| session.harness_gone_at.is_none() && session.harness_pid.is_some_and(process_alive))
            .max_by_key(|(id, session)| (has_watch(id), session.linked_at))
            .map(|(id, _)| id)
    }

    pub fn lines_for(&self, session: &str, worktree: &Path) -> Vec<WorkLine> {
        let lines = self.worktree(worktree).map(|state| state.lines).unwrap_or_default();
        match !lines.is_empty() && self.line_session(worktree).as_deref() == Some(session) {
            true => lines,
            false => Vec::new(),
        }
    }

    pub fn take_lines(&self, session: &str, worktree: &Path) -> Vec<WorkLine> {
        let lines = self.lines_for(session, worktree);
        if !lines.is_empty() {
            self.update_worktree(worktree, |state| state.lines.clear());
        }
        lines
    }

    /// The lines go before the newer ones. A gone worktree has no agent for them.
    pub fn put_back_lines(&self, worktree: &Path, lines: &[WorkLine]) {
        if let Some(mut state) = self.worktree(worktree).filter(|_| !lines.is_empty()) {
            state.lines.splice(0..0, lines.iter().cloned());
            self.write_worktree(&state);
        }
    }
}

pub struct OpenParents(BTreeSet<(PathBuf, WorkId)>);

impl OpenParents {
    pub fn contains(&self, repo: &Path, work: &Work) -> bool {
        let id = work.work_id.clone();
        id.is_some_and(|id| self.0.contains(&(repo.to_path_buf(), id)))
    }
}

fn works_in(state: &WorktreeState, folders: &ArtifactFolders) -> Vec<RepoWork> {
    let files = dated(&state.artifacts, folders, file_time);
    let active_id = state.active_work().map(|work| work.id);
    let works = state.works.iter().filter_map(|work| {
        let progress = state.progress.filter(|_| Some(work.id) == active_id);
        let own_files = files.iter().filter(|file| state.work_id_of(file) == work.id);
        Some(RepoWork {
            id: work.work_id.clone()?,
            title: work.shown_title(),
            end: work.end.clone(),
            phase: phase_text(work.phase.clone(), progress),
            branches: work.branches.clone(),
            files: own_files.map(|file| file.target.clone()).collect(),
            worktree: Some(state.path.clone()),
            is_open: state.is_open_work(work),
        })
    });
    works.collect()
}
