//! The artifact folders of the config, and the rules of their files: the scope, how many files a
//! work keeps, and what stays after the work ends.

use std::sync::Arc;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::view::StoredArtifact;

pub const HANDOFF: &str = "handoff";
const HANDOFF_FOLDER: &str = "handoffs";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    #[default]
    Work,
    /// The files are of the branch at the time of the record.
    Branch,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ArtifactFolder {
    pub name: String,
    pub folder: String,
    pub is_phase: bool,
    pub scope: Scope,
    pub newest_only: bool,
    pub keep_after_end: bool,
    pub counter: Option<TaskCounter>,
}

impl ArtifactFolder {
    /// `/work` writes handoffs, so their folder needs no config.
    pub fn handoffs() -> ArtifactFolder {
        ArtifactFolder {
            name: HANDOFF.to_string(),
            folder: HANDOFF_FOLDER.to_string(),
            newest_only: true,
            ..ArtifactFolder::default()
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TaskCounter {
    pub task: String,
    pub done_task: String,
}

impl TaskCounter {
    /// The done tasks, then all tasks. `None` with no task.
    pub fn count(&self, text: &str) -> Option<(u32, u32)> {
        let lines = |pattern: &str| -> Option<u32> {
            let regex = Regex::new(pattern).ok()?;
            text.lines().filter(|line| regex.is_match(line)).count().try_into().ok()
        };
        let total = lines(&self.task).filter(|total| *total > 0)?;
        Some((lines(&self.done_task)?, total))
    }
}

#[derive(Clone, Debug)]
pub struct ArtifactFolders {
    path: Regex,
    folders: Vec<Arc<ArtifactFolder>>,
}

impl ArtifactFolders {
    /// `root` is an absolute path with `{repo}` for the repo.
    pub fn new(root: &str, folders: Vec<ArtifactFolder>) -> ArtifactFolders {
        let parts: Vec<String> = root.trim_end_matches('/').split("{repo}").map(regex::escape).collect();
        let path = format!("^{}/([^/]+)/.+\\.md$", parts.join("[^/]+"));
        ArtifactFolders {
            path: Regex::new(&path).expect("the parts are escaped"),
            folders: folders.into_iter().map(Arc::new).collect(),
        }
    }

    /// The other files in a folder only support a Markdown file, so they are not artifacts.
    pub fn find(&self, path: &str) -> Option<&Arc<ArtifactFolder>> {
        let captures = self.path.captures(path)?;
        self.folders.iter().find(|folder| folder.folder == captures[1])
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.folders.iter().map(|folder| folder.folder.as_str())
    }
}

/// An artifact with the time of its file, as Unix time.
#[derive(Clone, Debug, PartialEq)]
pub struct Dated {
    pub folder: Arc<ArtifactFolder>,
    pub target: String,
    pub work: u64,
    /// Only for a file of branch scope.
    pub branch: Option<String>,
    pub modified: i64,
}

/// `modified` gives none for a missing file. Of two files of a `newest_only` folder with the same
/// time, the later record wins.
pub fn dated(
    entries: &[StoredArtifact],
    folders: &ArtifactFolders,
    modified: impl Fn(&str) -> Option<i64>,
) -> Vec<Dated> {
    let present: Vec<Dated> = entries
        .iter()
        .filter_map(|entry| {
            let folder = folders.find(&entry.target)?;
            Some(Dated {
                folder: folder.clone(),
                target: entry.target.clone(),
                work: entry.work,
                branch: match folder.scope {
                    Scope::Work => None,
                    Scope::Branch => entry.branch.clone(),
                },
                modified: modified(&entry.target)?,
            })
        })
        .collect();
    let same_place = |a: &Dated, b: &Dated| a.folder == b.folder && a.work == b.work && a.branch == b.branch;
    present
        .iter()
        .enumerate()
        .filter(|(index, artifact)| {
            !artifact.folder.newest_only
                || !present.iter().enumerate().any(|(other_index, other)| {
                    other_index != *index
                        && same_place(artifact, other)
                        && (other.modified, other_index) > (artifact.modified, *index)
                })
        })
        .map(|(_, artifact)| artifact.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn entry(target: &str, work: u64, branch: Option<&str>) -> StoredArtifact {
        StoredArtifact {
            target: format!("/ai/app/{target}"),
            work,
            branch: branch.map(str::to_string),
        }
    }

    fn folders(root: &str) -> ArtifactFolders {
        let mut config = Config::with_workflow();
        config.artifacts.root = root.to_string();
        config.artifact_folders()
    }

    fn targets(entries: &[StoredArtifact], times: &[(&str, i64)]) -> Vec<String> {
        let name = |path: &str| path.trim_start_matches("/ai/app/").to_string();
        let time = |path: &str| {
            times
                .iter()
                .find(|(known, _)| *known == name(path))
                .map(|(_, time)| *time)
        };
        dated(entries, &folders("/ai/{repo}"), time)
            .into_iter()
            .map(|artifact| name(&artifact.target))
            .collect()
    }

    #[test]
    fn newest_only_keeps_the_newest_file_of_the_work() {
        let entries = [
            entry("plans/1.md", 1, None),
            entry("plans/2.md", 1, None),
            entry("reviews/1.md", 1, None),
            entry("reviews/2.md", 2, None),
            entry("handoffs/1.md", 1, None),
            entry("handoffs/2.md", 1, None),
        ];

        let kept = targets(
            &entries,
            &[
                ("plans/1.md", 5),
                ("plans/2.md", 3),
                ("reviews/1.md", 1),
                ("reviews/2.md", 1),
                ("handoffs/1.md", 2),
                ("handoffs/2.md", 2),
            ],
        );

        assert_eq!(kept, ["plans/1.md", "reviews/1.md", "reviews/2.md", "handoffs/2.md"]);
    }

    #[test]
    fn other_folders_keep_all_files() {
        let names = [
            "specs/1.md",
            "specs/2.md",
            "reports/1.md",
            "reports/2.md",
            "tickets/1.md",
            "tickets/2.md",
        ];

        let kept = targets(&names.map(|name| entry(name, 1, None)), &names.map(|name| (name, 1)));

        assert_eq!(kept, names);
    }

    #[test]
    fn a_branch_keeps_its_newest_file_of_branch_scope() {
        let entries = [
            entry("prs/a1.md", 1, Some("a")),
            entry("prs/b.md", 1, Some("b")),
            entry("prs/a2.md", 1, Some("a")),
        ];

        assert_eq!(
            targets(&entries, &[("prs/a1.md", 1), ("prs/a2.md", 2), ("prs/b.md", 1)]),
            ["prs/b.md", "prs/a2.md"]
        );
        assert_eq!(
            targets(&entries, &[("prs/a1.md", 3), ("prs/a2.md", 2), ("prs/b.md", 1)]),
            ["prs/a1.md", "prs/b.md"],
            "a later change by another writer"
        );
    }

    #[test]
    fn a_missing_file_and_a_file_in_no_known_folder_do_not_show() {
        let entries = [
            entry("plans/1.md", 1, None),
            entry("plans/2.md", 1, None),
            entry("notes/1.md", 1, None),
        ];

        assert_eq!(
            targets(&entries, &[("plans/1.md", 1), ("notes/1.md", 1)]),
            ["plans/1.md"]
        );
    }

    #[test]
    fn only_markdown_files_show() {
        let names = [
            "reports/r.md",
            "reports/mockups/a.png",
            "reports/b.html",
            "reports/md",
            "prs/ABC-0/p.md",
        ];

        let kept = targets(&names.map(|name| entry(name, 1, None)), &names.map(|name| (name, 1)));

        assert_eq!(kept, ["reports/r.md", "prs/ABC-0/p.md"]);
    }

    #[test]
    fn a_file_of_work_scope_has_no_branch() {
        let entries = [entry("specs/1.md", 1, Some("a"))];

        assert_eq!(dated(&entries, &folders("/ai/{repo}"), |_| Some(1))[0].branch, None);
    }

    #[test]
    fn the_folder_is_the_one_below_the_root_of_any_repo() {
        let found = |root: &str, path: &str| {
            let folders = folders(root);
            folders.find(path).map(|folder| folder.name.clone())
        };

        assert_eq!(found("/ai/{repo}", "/ai/x/prs/ABC-0/p.md").as_deref(), Some("pr-draft"));
        assert_eq!(found("/ai/{repo}", "/ai/x/y/prs/p.md"), None);
        assert_eq!(found("/ai/{repo}", "/ai/x/prs"), None);
        assert_eq!(
            found("/w/a.b/{repo}/docs/", "/w/a.b/x/docs/specs/s.md").as_deref(),
            Some("spec")
        );
        assert_eq!(found("/w/a.b/{repo}/docs", "/w/axb/x/docs/specs/s.md"), None);
        assert_eq!(found("/w", "/w/tickets/t.md").as_deref(), Some("ticket-draft"));
    }

    #[test]
    fn the_counter_counts_the_lines_of_each_pattern() {
        let counter = TaskCounter {
            task: "^### Task ".to_string(),
            done_task: r"\*\*Status:\*\* done *$".to_string(),
        };
        let plan = "# Plan\n\n### Task 1: A\n\n**Status:** done  \n\n### Task 2: B\n\n\
            **Blocked by:** 1 **Status:** done\n\n### Task 3: C\n\n**Blocked by:** 1 **Status:** todo\n";

        assert_eq!(counter.count(plan), Some((2, 3)));
        assert_eq!(counter.count("# Plan\n\n**Status:** done\n"), None);
    }
}
