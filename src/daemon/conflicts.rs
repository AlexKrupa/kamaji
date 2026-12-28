//! The part of the local round that tests the open works against each other.

use std::path::{Path, PathBuf};

use tokio::task::block_in_place;

use super::{Daemon, RepoHeads};
use crate::core::conflicts::{OpenWork, PairTest, WorkPair, open_works, pair_tests};
use crate::core::works::WorkLine;
use crate::local::tip_conflict;
use crate::platform::first_line;

impl Daemon {
    /// Only a pair with a moved branch gets git calls, with no lock. Returns true if a conflict was
    /// told.
    pub(super) async fn conflict_round(&self, heads: &RepoHeads) -> bool {
        let (states, known) = {
            let memory = self.lock().await;
            let known: Vec<Vec<WorkPair>> = heads.keys().map(|repo| memory.store.pairs(repo)).collect();
            (memory.store.worktrees(), known)
        };
        let mut told = false;
        for ((repo, heads), known) in heads.iter().zip(known) {
            let works = open_works(&states, repo, heads);
            let (pairs, lines) = block_in_place(|| self.test_pairs(repo, &works, &known));
            if pairs != known {
                told |= !lines.is_empty();
                self.lock().await.store.set_pairs(repo, pairs, lines);
            }
        }
        told
    }

    /// The new pairs of the repo, and a line for each worktree of a new conflict.
    fn test_pairs(
        &self,
        repo: &Path,
        works: &[OpenWork],
        known: &[WorkPair],
    ) -> (Vec<WorkPair>, Vec<(PathBuf, WorkLine)>) {
        let mut pairs = Vec::new();
        let mut lines = Vec::new();
        for test in pair_tests(works) {
            let (ids, key) = (test.ids(), test.key());
            let old = known.iter().find(|pair| pair.works == ids);
            if let Some(same) = old.filter(|pair| pair.key == key) {
                pairs.push(same.clone());
                continue;
            }
            let was_told = old.is_some_and(|pair| pair.has_conflict);
            let has_conflict = match conflict_files(repo, &test) {
                Ok(files) => {
                    if !files.is_empty() && !was_told {
                        let [first, second] = test.works;
                        lines.push((first.worktree.clone(), second.conflict_line(&files)));
                        lines.push((second.worktree.clone(), first.conflict_line(&files)));
                    }
                    !files.is_empty()
                }
                Err(text) => {
                    self.log("", "", &format!("{}: {}", repo.display(), first_line(&text)));
                    was_told
                }
            };
            pairs.push(WorkPair {
                works: ids,
                key,
                has_conflict,
            });
        }
        (pairs, lines)
    }
}

fn conflict_files(repo: &Path, test: &PairTest) -> Result<Vec<String>, String> {
    let mut files = Vec::new();
    for tips in &test.tips {
        files.extend(tip_conflict(repo, *tips)?);
    }
    files.sort();
    files.dedup();
    Ok(files)
}
