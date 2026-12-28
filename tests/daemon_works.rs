//! The works of a repo: their ids, their parents, and the list.

mod support;

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use support::daemon::{Kamaji, wait_for};

/// A repo with one commit, so that it can have linked worktrees.
fn repo() -> Kamaji {
    let w = Kamaji::new();
    w.env.commit(&w.env.repo, "one");
    w
}

fn add_worktree(w: &Kamaji, name: &str) -> PathBuf {
    let path = w.env.dir.join(name);
    let args = ["worktree", "add", "-q", "-b", name, path.to_str().unwrap()];
    w.env.git(&w.env.repo, &args);
    path
}

fn run_in(w: &Kamaji, folder: &Path, args: &[&str]) -> String {
    let run = w.client_in(folder, args);
    assert_eq!((run.code, run.err.as_str()), (0, ""), "{args:?}");
    run.out
}

/// A new worktree with a work, on a branch with the name of the folder.
fn work(w: &Kamaji, name: &str, parent: Option<&Path>) -> PathBuf {
    let folder = add_worktree(w, name);
    let parent = parent.map_or_else(Vec::new, |parent| vec!["--parent", parent.to_str().unwrap()]);
    run_in(w, &folder, &[&["work"][..], &parent].concat());
    folder
}

/// The id and the title of each work in the list.
fn ids(w: &Kamaji) -> Vec<String> {
    let list = run_in(w, &w.env.repo, &["works"]);
    let short = |line: &str| {
        let fields: Vec<&str> = line.split('\t').collect();
        format!("{} {}", fields[0], fields[2])
    };
    list.lines().map(short).collect()
}

#[test]
fn a_child_has_the_id_of_its_parent_and_comes_after_it() {
    let w = repo();
    let first = work(&w, "first", None);
    work(&w, "second", None);
    let child = work(&w, "child", Some(&first));
    work(&w, "below", Some(&child));
    work(&w, "sibling", Some(&first));

    assert_eq!(
        ids(&w),
        ["w1 first", "w1.1 child", "w1.1.1 below", "w1.2 sibling", "w2 second"]
    );
}

#[test]
fn the_list_has_the_phase_the_title_the_branches_and_the_files() {
    let w = repo();
    let parent = add_worktree(&w, "parent");
    run_in(&w, &parent, &["work", "--name", "GitHub\tsupport"]);
    run_in(&w, &parent, &["kind", "change"]);
    let spec = w.env.write_artifact("specs/s.md", "# Spec\n");
    let plan = w.env.write_artifact(
        "plans/p.md",
        "### Task 1\n**Status:** done\n### Task 2\n**Status:** todo\n",
    );
    run_in(&w, &parent, &["artifact", &spec]);
    run_in(&w, &parent, &["artifact", &plan]);
    let child = work(&w, "child", Some(&parent));
    w.env.git(&child, &["checkout", "-q", "-b", "child-2"]);
    w.local_rounds(2);

    let list = run_in(&w, &w.env.repo, &["works"]);

    let lines: Vec<Vec<&str>> = list.lines().map(|line| line.split('\t').collect()).collect();
    assert_eq!(lines.len(), 2, "{list}");
    let files = format!("{spec},{plan}");
    assert_eq!(lines[0], ["w1", "implement 1/2", "GitHub support", "parent", &files]);
    assert_eq!(lines[1], ["w1.1", "-", "child", "child,child-2", "-"]);
}

#[test]
fn a_follow_up_keeps_the_parent_and_gets_its_own_id() {
    let w = repo();
    let parent = work(&w, "parent", None);
    let child = work(&w, "child", Some(&parent));
    for (folder, branch) in [(&child, "child-next"), (&parent, "parent-next")] {
        w.env.git(folder, &["checkout", "-q", "-b", branch]);
        run_in(&w, folder, &["work"]);
    }

    assert_eq!(
        ids(&w),
        ["w1 parent", "w1.1 child", "w1.2 child-next", "w2 parent-next"],
        "an older work with an open branch stays in the list"
    );
}

#[test]
fn a_split_from_the_main_worktree_is_a_top_level_work() {
    let w = repo();
    run_in(&w, &w.env.repo, &["kind", "change"]);
    let main = w.env.repo.clone();

    let child = work(&w, "child", Some(&main));
    let below = work(&w, "below", Some(&child));
    w.env.git(&below, &["checkout", "-q", "-b", "next"]);
    run_in(&w, &below, &["work", "--parent", main.to_str().unwrap()]);

    assert_eq!(ids(&w), ["w1 main", "w2 child", "w2.1 below", "w3 next"]);
}

#[test]
fn a_split_from_a_worktree_with_no_work_starts_the_parent_work() {
    let w = repo();
    let parent = add_worktree(&w, "parent");

    let child = work(&w, "child", Some(&parent));

    assert_eq!(w.worktree_state(&child)["works"][0]["work_id"], json!("w1.1"));
    assert_eq!(w.worktree_state(&parent)["works"][0]["work_id"], json!("w1"));
}

#[test]
fn a_parent_that_is_no_worktree_of_the_repo_starts_no_work() {
    let w = repo();
    let folder = add_worktree(&w, "child");
    let other = w.env.dir.join("other");
    w.env.git_repo(&other, "https://gitlab.example.com/group/sub/other.git");

    for parent in [&other, &w.env.dir] {
        let run = w.client_in(&folder, &["work", "--parent", parent.to_str().unwrap()]);

        let error = format!("kamaji: no worktree of this repo: {}", parent.display());
        assert_eq!((run.code, run.err), (1, error));
    }
    assert_eq!(ids(&w), Vec::<String>::new());
}

fn remove_worktree(w: &Kamaji, folder: &Path) {
    w.env.git(
        &w.env.repo,
        &["worktree", "remove", "--force", folder.to_str().unwrap()],
    );
    assert!(wait_for(5, || w.worktree_state(folder).is_null()), "{}", w.log());
}

#[test]
fn the_id_of_a_removed_worktree_does_not_come_back() {
    let w = repo();
    let parent = work(&w, "parent", None);
    let child = work(&w, "child", Some(&parent));
    let below = work(&w, "below", Some(&child));
    remove_worktree(&w, &child);
    work(&w, "second", Some(&parent));
    remove_worktree(&w, &parent);
    w.stop_daemon();
    work(&w, "last", None);

    assert_eq!(
        w.worktree_state(&below)["works"][0]["work_id"],
        json!("w1.1.1"),
        "a child keeps its id with no parent"
    );
    assert_eq!(ids(&w), ["w1.1.1 below", "w1.2 second", "w2 last"]);
}

/// Changes the state file of a worktree while no daemon runs.
fn edit_state(w: &Kamaji, folder: &Path, edit: impl FnOnce(&mut Value)) {
    w.stop_daemon();
    let mut state = w.worktree_state(folder);
    edit(&mut state);
    let file = format!("worktrees/{}.json", support::hash12(folder));
    w.write_state(&file, &state.to_string());
}

#[test]
fn the_works_from_before_the_ids_get_an_id_and_no_parent() {
    let w = repo();
    let folder = work(&w, "old", None);
    w.env.git(&folder, &["checkout", "-q", "-b", "newer"]);
    run_in(&w, &folder, &["work"]);
    edit_state(&w, &folder, |state| {
        for work in state["works"].as_array_mut().unwrap() {
            work.as_object_mut().unwrap().remove("work_id");
        }
    });
    std::fs::remove_dir_all(w.kamaji.join("works")).unwrap();

    assert_eq!(ids(&w), ["w1 old", "w2 newer"]);
}

#[test]
fn a_format_change_keeps_the_ids_and_the_used_numbers() {
    let w = repo();
    let parent = work(&w, "parent", None);
    work(&w, "child", Some(&parent));
    remove_worktree(&w, &parent);
    w.stop_daemon();
    std::fs::write(w.kamaji.join("format"), "5\n").unwrap();

    work(&w, "next", None);

    assert_eq!(ids(&w), ["w1.1 child", "w2 next"]);
}

#[test]
fn a_hub_is_not_in_the_list() {
    let w = repo();
    run_in(&w, &w.env.repo, &["kind", "change"]);
    run_in(&w, &w.env.repo, &["role", "hub"]);

    assert_eq!(ids(&w), Vec::<String>::new());
}

#[test]
fn works_outside_a_repo_is_an_error() {
    let w = repo();

    let run = w.client_in(&w.env.dir, &["works"]);

    assert_eq!(
        (run.code, run.err.as_str()),
        (1, "kamaji: works needs a folder in a git repo")
    );
}
