//! The works of a repo: their ids, their parents, their ends, their messages, and the list.

mod support;

use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};
use support::daemon::{Background, Kamaji, end, session, wait_for};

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
fn a_follow_up_is_a_top_level_work() {
    let w = repo();
    let parent = work(&w, "parent", None);
    let child = work(&w, "child", Some(&parent));
    for (folder, branch) in [(&child, "child-next"), (&parent, "parent-next")] {
        w.env.git(folder, &["checkout", "-q", "-b", branch]);
        run_in(&w, folder, &["work"]);
    }

    assert_eq!(
        ids(&w),
        ["w1 parent", "w1.1 child", "w2 child-next", "w3 parent-next"],
        "an older work with an open branch stays in the list"
    );
}

#[test]
fn a_work_that_starts_again_on_its_branch_keeps_its_id_and_ends_once() {
    let w = repo();
    let parent = work(&w, "parent", None);
    let child = work(&w, "child", Some(&parent));
    run_in(&w, &child, &["work", "--name", "Again"]);

    assert_eq!(ids(&w), ["w1 parent", "w1.1 Again"]);

    remove_worktree(&w, &child);
    w.local_rounds(2);

    assert_eq!(next_lines(&w, &parent), ended("w1.1", "Again", "removed"));
}

#[test]
fn a_work_with_the_main_worktree_as_parent_is_a_top_level_work() {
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
fn a_child_of_a_worktree_with_no_work_starts_the_parent_work() {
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

fn wait_command(w: &Kamaji, id: &str, folder: &Path) -> Command {
    let mut command = w.as_session(w.wait_command(), id, w.session_pid());
    command.args(["--dir", folder.to_str().unwrap()]);
    command
}

/// An idle agent in `folder`.
fn idle_agent(w: &Kamaji, folder: &Path) -> Background {
    let waiter = w.start(wait_command(w, "agent", folder));
    assert!(wait_for(5, || w.waiting("agent")), "{}", w.log());
    waiter
}

/// The next wait of the agent, which has lines already.
fn next_lines(w: &Kamaji, folder: &Path) -> String {
    output(w.start(wait_command(w, "agent", folder)))
}

/// The lines without their guide.
fn output(waiter: Background) -> String {
    let run = waiter.wait(10).expect("the wait ends");
    assert_eq!((run.code, run.err.as_str()), (0, ""));
    without_guides(&run.out)
}

fn without_guides(out: &str) -> String {
    let without_guide = |line: &str| {
        let (line, guide) = line.rsplit_once(r#","guide":""#).expect("a guide");
        assert!(guide.ends_with(r#"/references/works.md"}"#), "{guide}");
        format!("{line}}}")
    };
    let lines: Vec<String> = out.lines().map(without_guide).collect();
    lines.join("\n")
}

/// The next wait of the agent has nothing to give.
fn assert_waits(w: &Kamaji, folder: &Path) {
    let waiter = idle_agent(w, folder);
    w.local_rounds(3);
    assert!(waiter.running(), "{}", w.worktree_state(folder));
}

fn ended(work: &str, title: &str, state: &str) -> String {
    format!(r#"{{"kind":"work-ended","work":"{work}","title":"{title}","state":"{state}"}}"#)
}

fn ended_with(work: &str, title: &str, result: &str) -> String {
    ended(work, title, "done").replace('}', &format!(r#","result":"{result}"}}"#))
}

fn spice_line(name: &str, down: &str, pr: Option<u64>) -> String {
    let mut line = json!({"name": name, "down": {"name": down}});
    if let Some(pr) = pr {
        line["change"] = json!({"id": format!("!{pr}"), "url": format!("{}/{pr}", support::URL)});
    }
    format!("{line}\n")
}

/// A parent work, and a child with the stack `child`, `top`, with the PRs 1 and 2.
fn parent_and_stack(w: &Kamaji) -> (PathBuf, PathBuf) {
    let parent = work(w, "parent", None);
    let child = work(w, "child", Some(&parent));
    w.env.git(&child, &["checkout", "-q", "-b", "top"]);
    let trunk = r#"{"name":"main","ups":[{"name":"child"}]}"#;
    let lines = [
        spice_line("child", "main", Some(1)).replace("}\n", r#","ups":[{"name":"top"}]}"#),
        spice_line("top", "child", Some(2)),
    ];
    w.env
        .fake_spice(&child, &format!("{trunk}\n{}\n{}", lines[0], lines[1]));
    w.env.git(&w.env.repo, &["update-ref", "refs/spice/data", "HEAD"]);
    let has_prs = wait_for(5, || w.worktree_state(&child)["prs"] == json!([1, 2]));
    assert!(has_prs, "{}", w.worktree_state(&child));
    (parent, child)
}

/// The forge gives the end of a PR.
fn end_pr(w: &Kamaji, folder: &Path, kind: &str, number: u64, branch: &str) {
    let event = json!({
        "kind": kind, "number": number, "title": "T", "url": "u", "actor": "anna", "detail": "d", "branch": branch,
    });
    w.events(&format!("app-{}", support::hash12(folder)), &[event.to_string()]);
    let has_ended = || {
        let ended = w.worktree_state(folder)["ended"].clone();
        ended.as_array().is_some_and(|ended| ended.contains(&json!(number)))
    };
    assert!(wait_for(10, has_ended), "{}", w.log());
}

#[test]
fn a_child_is_done_only_after_all_branches_of_its_stack_are_merged() {
    let w = repo();
    let (parent, child) = parent_and_stack(&w);
    let agent = idle_agent(&w, &parent);

    end_pr(&w, &child, "merged", 1, "child");
    w.local_rounds(3);
    assert!(agent.running(), "a part of the stack is open");
    end_pr(&w, &child, "merged", 2, "top");

    assert_eq!(output(agent), ended("w1.1", "child", "done"));
    assert_eq!(ids(&w), ["w1 parent", "w1.1 child"]);
    assert_waits(&w, &parent);
}

#[test]
fn a_merged_work_with_an_open_child_ends_after_the_child() {
    let w = repo();
    let (parent, child) = parent_and_stack(&w);
    run_in(&w, &child, &["kind", "change"]);
    let deep = work(&w, "deep", Some(&child));
    let agent = idle_agent(&w, &parent);

    end_pr(&w, &child, "merged", 1, "child");
    end_pr(&w, &child, "merged", 2, "top");
    w.local_rounds(3);
    assert!(agent.running(), "the child of the merged work is open");
    assert_eq!(ids(&w), ["w1 parent", "w1.1 child", "w1.1.1 deep"]);
    assert_ne!(w.worktree_state(&child)["works"][0]["phase"], "done");
    assert_eq!(
        run_in(&w, &deep, &["message", "parent", "Hello"]),
        format!("w1.1: {WAITS}")
    );
    run_in(&w, &deep, &["done", "Report"]);

    assert_eq!(output(agent), ended("w1.1", "child", "done"));
    assert_eq!(w.worktree_state(&child)["works"][0]["phase"], "done");
}

#[test]
fn a_merged_work_that_a_follow_up_replaced_ends_after_its_child() {
    let w = repo();
    let (parent, child) = parent_and_stack(&w);
    run_in(&w, &child, &["kind", "change"]);
    let deep = work(&w, "deep", Some(&child));
    end_pr(&w, &child, "merged", 1, "child");
    end_pr(&w, &child, "merged", 2, "top");
    w.local_rounds(2);
    let agent = idle_agent(&w, &parent);

    w.env.git(&child, &["checkout", "-q", "-b", "next", "main"]);
    run_in(&w, &child, &["work"]);
    w.env.fake_spice(&child, r#"{"name":"main"}"#);
    w.env.commit(&w.env.repo, "two");
    w.env.git(&w.env.repo, &["update-ref", "refs/spice/data", "HEAD"]);
    let has_no_prs = wait_for(5, || w.worktree_state(&child)["prs"] == json!([]));
    assert!(has_no_prs, "{}", w.worktree_state(&child));
    w.local_rounds(2);
    assert!(w.worktree_state(&child)["ended_watches"].is_null());
    assert_eq!(ids(&w), ["w1 parent", "w1.1 child", "w1.1.1 deep", "w2 next"]);
    assert!(agent.running(), "the child of the merged work is open");
    run_in(&w, &deep, &["done", "Report"]);

    assert_eq!(output(agent), ended("w1.1", "child", "done"));
    assert_waits(&w, &parent);
}

#[test]
fn a_merged_work_with_an_open_child_is_done_when_its_worktree_goes_away() {
    let w = repo();
    let (parent, child) = parent_and_stack(&w);
    work(&w, "deep", Some(&child));
    end_pr(&w, &child, "merged", 1, "child");
    end_pr(&w, &child, "merged", 2, "top");
    w.local_rounds(2);

    remove_worktree(&w, &child);

    assert_eq!(next_lines(&w, &parent), ended("w1.1", "child", "done"));
    assert_waits(&w, &parent);
}

#[test]
fn a_child_that_opens_again_does_not_open_a_replaced_work_after_done() {
    let w = repo();
    let parent = work(&w, "parent", None);
    let child = work(&w, "child", Some(&parent));
    run_in(&w, &child, &["done", "Part"]);
    run_in(&w, &parent, &["done", "Report"]);
    w.env.git(&parent, &["checkout", "-q", "-b", "parent-next"]);
    run_in(&w, &parent, &["work"]);
    run_in(&w, &child, &["kind", "change"]);
    w.local_rounds(2);

    assert!(w.worktree_state(&child)["works"][0]["end"].is_null());
    let old = &w.worktree_state(&parent)["works"][0];
    assert_eq!(old["end"], json!({"state": "done", "result": "Report"}));
    assert_eq!(old["phase"], "done");
}

#[test]
fn a_new_child_opens_an_ended_work_again() {
    let w = repo();
    let parent = work(&w, "parent", None);
    run_in(&w, &parent, &["kind", "change"]);
    run_in(&w, &parent, &["done", "Report"]);
    w.local_rounds(2);
    let child = work(&w, "child", Some(&parent));
    w.local_rounds(2);

    assert_eq!(ids(&w), ["w1 parent", "w1.1 child"]);
    assert_eq!(w.worktree_state(&parent)["works"][0]["phase"], "design");
    assert_eq!(
        run_in(&w, &child, &["message", "parent", "Hello"]),
        format!("w1: {WAITS}")
    );
}

#[test]
fn done_fails_with_an_open_child() {
    let w = repo();
    let parent = work(&w, "parent", None);
    let child = work(&w, "child", Some(&parent));

    let run = w.client_in(&parent, &["done", "Report"]);
    run_in(&w, &child, &["done", "Report"]);

    let error = "kamaji: the work has an open child work: it can end after its children";
    assert_eq!((run.code, run.err.as_str()), (1, error));
    run_in(&w, &parent, &["done", "Report"]);
}

#[test]
fn a_follow_up_of_an_ended_child_does_not_keep_the_parent_open() {
    let w = repo();
    let parent = work(&w, "parent", None);
    let child = work(&w, "child", Some(&parent));
    run_in(&w, &child, &["done", "Part"]);
    w.env.git(&child, &["checkout", "-q", "-b", "next"]);
    run_in(&w, &child, &["work"]);

    run_in(&w, &parent, &["done", "Report"]);

    assert_eq!(ids(&w), ["w2 next"]);
}

#[test]
fn a_child_with_a_pr_that_was_not_merged_is_closed() {
    let w = repo();
    let (parent, child) = parent_and_stack(&w);
    let agent = idle_agent(&w, &parent);

    end_pr(&w, &child, "closed", 1, "child");
    end_pr(&w, &child, "merged", 2, "top");

    assert_eq!(output(agent), ended("w1.1", "child", "closed"));
}

#[test]
fn a_child_with_a_removed_worktree_is_removed_and_stays_in_the_list_of_its_parent() {
    let w = repo();
    let parent = work(&w, "parent", None);
    let child = work(&w, "child", Some(&parent));
    let agent = idle_agent(&w, &parent);

    remove_worktree(&w, &child);

    assert_eq!(output(agent), ended("w1.1", "child", "removed"));
    let list = run_in(&w, &parent, &["works"]);
    assert_eq!(list.lines().last(), Some("w1.1\tremoved\tchild\tchild\t-"));
    run_in(&w, &parent, &["done", "Report"]);
    assert_eq!(ids(&w), Vec::<String>::new(), "the parent ended");
}

#[test]
fn a_merged_child_whose_worktree_is_gone_before_the_next_round_is_done() {
    let w = repo();
    let (parent, child) = parent_and_stack(&w);
    edit_state(&w, &child, |state| state["ended"] = json!([1, 2]));
    let args = ["worktree", "remove", "--force", child.to_str().unwrap()];
    w.env.git(&w.env.repo, &args);

    assert_eq!(next_lines(&w, &parent), ended("w1.1", "child", "done"));
    assert_waits(&w, &parent);
}

#[test]
fn done_ends_a_work_with_nothing_to_merge_and_gives_the_result() {
    let w = repo();
    let parent = work(&w, "parent", None);
    let child = work(&w, "child", Some(&parent));
    let agent = idle_agent(&w, &parent);

    run_in(&w, &child, &["done", "See /report.md"]);

    assert_eq!(output(agent), ended_with("w1.1", "child", "See /report.md"));
    remove_worktree(&w, &child);
    assert_waits(&w, &parent);
    let list = run_in(&w, &parent, &["works"]);
    assert_eq!(list.lines().last(), Some("w1.1\tdone\tchild\tchild\t-"));
}

#[test]
fn done_gives_the_phase_done_until_kind_opens_the_work_again() {
    let w = repo();
    let folder = work(&w, "report", None);
    let phase = || w.worktree_state(&folder)["works"][0]["phase"].clone();
    w.env
        .git(&w.env.repo, &["update-ref", "refs/remotes/origin/HEAD", "HEAD"]);
    run_in(&w, &folder, &["kind", "change"]);
    w.local_rounds(2);
    assert_eq!(phase(), "design");

    run_in(&w, &folder, &["done", "Report"]);
    w.local_rounds(2);
    let after_done = phase();
    w.env.commit(&folder, "two");
    w.local_rounds(2);
    let after_commit = phase();
    run_in(&w, &folder, &["kind", "change"]);
    w.local_rounds(2);

    assert_eq!((after_done, after_commit), (json!("done"), json!("done")));
    assert_eq!(phase(), "implement");
    assert!(w.worktree_state(&folder)["works"][0]["end"].is_null());
}

#[test]
fn a_hub_has_no_phase_after_done() {
    let w = repo();
    let folder = work(&w, "report", None);
    run_in(&w, &folder, &["done", "Report"]);
    run_in(&w, &folder, &["role", "hub"]);
    w.local_rounds(2);

    let work = &w.worktree_state(&folder)["works"][0];
    assert_eq!(work["phase"], json!(null));
    assert_eq!(work["end"], json!({"state": "done", "result": "Report"}));
}

#[test]
fn done_fails_with_an_open_pr() {
    let w = repo();
    let (_, child) = parent_and_stack(&w);

    let run = w.client_in(&child, &["done", "Report"]);

    let error = "kamaji: the work has an open PR: it ends when the PR is merged or closed";
    assert_eq!((run.code, run.err.as_str()), (1, error));
    assert!(w.worktree_state(&child)["works"][0]["end"].is_null());
}

#[test]
fn done_fails_for_a_review_of_an_open_pr() {
    let w = repo();
    let review = work(&w, "review", None);
    run_in(&w, &review, &["role", "theirs"]);
    run_in(&w, &review, &["watch", "--session", "agent", "--review", "--pr", "5"]);

    let run = w.client_in(&review, &["done", "Report"]);

    let error = "kamaji: the work has an open PR: it ends when the PR is merged or closed";
    assert_eq!((run.code, run.err.as_str()), (1, error));
}

#[test]
fn kind_after_done_opens_the_work_again() {
    let w = repo();
    let parent = work(&w, "parent", None);
    let child = work(&w, "child", Some(&parent));
    run_in(&w, &child, &["done", "Report"]);
    let first = next_lines(&w, &parent);

    run_in(&w, &child, &["kind", "change"]);
    w.local_rounds(2);
    let list = run_in(&w, &w.env.repo, &["works"]);
    let agent = idle_agent(&w, &parent);
    run_in(&w, &child, &["done", "Changed"]);

    assert_eq!(first, ended_with("w1.1", "child", "Report"));
    assert_eq!(list.lines().last(), Some("w1.1\tdesign\tchild\tchild\t-"));
    assert_eq!(output(agent), ended_with("w1.1", "child", "Changed"));
}

#[test]
fn after_gives_the_end_of_another_work_one_time() {
    let w = repo();
    let first = work(&w, "first", None);
    let second = work(&w, "second", None);
    run_in(&w, &second, &["after", "w1"]);
    run_in(&w, &second, &["after", "w1"]);
    let agent = idle_agent(&w, &second);
    w.local_rounds(2);
    assert!(agent.running(), "the other work is open");

    run_in(&w, &first, &["done", "Report"]);

    assert_eq!(output(agent), ended_with("w1", "first", "Report"));
    assert_waits(&w, &second);
}

#[test]
fn after_a_work_that_ended_gives_the_end_at_once() {
    let w = repo();
    let first = work(&w, "first", None);
    let gone = work(&w, "gone", None);
    let last = work(&w, "last", None);
    run_in(&w, &first, &["done", "Report"]);
    remove_worktree(&w, &gone);

    run_in(&w, &last, &["after", "w1"]);
    run_in(&w, &last, &["after", "w2"]);

    let lines = [ended_with("w1", "first", "Report"), ended("w2", "gone", "removed")];
    assert_eq!(next_lines(&w, &last), lines.join("\n"));
}

#[test]
fn after_and_done_need_a_work_and_a_known_id() {
    let w = repo();
    let folder = work(&w, "first", None);
    let replaced = add_worktree(&w, "replaced");
    w.env.git(&replaced, &["checkout", "-q", "--detach"]);
    run_in(&w, &replaced, &["work"]);
    run_in(&w, &replaced, &["work"]);
    let empty = add_worktree(&w, "empty");
    let cases = [
        (&folder, &["after", "w9"][..], "unknown work: w9"),
        (&folder, &["after", "w1"], "this is the work of this folder: w1"),
        (
            &folder,
            &["after", "w2"],
            "another work replaced it, and it has no open branch: w2",
        ),
        (&folder, &["after"], "usage: kamaji after <work id>"),
        (&folder, &["done", " "], "usage: kamaji done <result>"),
        (&empty, &["after", "w1"], "this folder has no work"),
        (&empty, &["done", "Report"], "this folder has no work"),
        (&w.env.dir, &["done", "Report"], "this folder has no work"),
    ];

    for (folder, args, error) in cases {
        let run = w.client_in(folder, args);

        assert_eq!((run.code, run.err), (1, format!("kamaji: {error}")), "{args:?}");
    }
}

fn message(from: &str, title: &str, text: &str) -> String {
    format!(r#"{{"kind":"message","from":"{from}","title":"{title}","text":"{text}"}}"#)
}

const WAITS: &str = "no agent runs in its worktree, the message waits";

#[test]
fn a_message_wakes_an_idle_agent_and_names_the_guide() {
    let w = repo();
    let first = work(&w, "first", None);
    let second = work(&w, "second", None);
    let agent = idle_agent(&w, &first);

    let answer = run_in(&w, &second, &["message", "w1", "I change src/main.rs"]);

    let run = agent.wait(10).expect("the wait ends");
    let guide = w.root().join("references/works.md");
    let line = message("w2", "second", "I change src/main.rs");
    let line = line.replace("\"}", &format!(r#"","guide":"{}"}}"#, guide.display()));
    assert_eq!((answer.as_str(), run.out), ("", line));
    let source = Path::new(env!("CARGO_MANIFEST_DIR"));
    assert!(source.join("references/works.md").is_file());
    assert_waits(&w, &first);
}

#[test]
fn messages_during_a_turn_arrive_in_order_at_its_end() {
    let w = repo();
    let first = work(&w, "first", None);
    let second = work(&w, "second", None);
    let agent = idle_agent(&w, &first);
    run_in(&w, &second, &["message", "w1", "One"]);
    output(agent);

    let answers = ["Two", "Three", "Three"].map(|text| run_in(&w, &second, &["message", "w1", text]));

    assert_eq!(answers, ["", "", ""], "the agent runs");
    let lines = ["Two", "Three", "Three"].map(|text| message("w2", "second", text));
    assert_eq!(next_lines(&w, &first), lines.join("\n"));
}

#[test]
fn a_message_waits_for_the_next_agent_of_the_worktree() {
    let w = repo();
    let first = work(&w, "first", None);
    let second = work(&w, "second", None);
    let closed = session();
    let mut wait = w.as_session(w.wait_command(), "closed", closed.id());
    wait.args(["--dir", first.to_str().unwrap()]);
    let waiter = w.start(wait);
    assert!(wait_for(5, || w.waiting("closed")));
    end(closed);
    waiter.wait(10);

    let answer = run_in(&w, &second, &["message", "w1", "Hello"]);
    // A follow-up replaces the work and its agent.
    run_in(&w, &first, &["work", "--name", "follow-up"]);

    assert_eq!(answer, format!("w1: {WAITS}"));
    assert_eq!(next_lines(&w, &first), message("w2", "second", "Hello"));
}

#[test]
fn a_message_goes_to_the_parent_and_to_the_open_children() {
    let w = repo();
    let parent = work(&w, "parent", None);
    let one = work(&w, "one", Some(&parent));
    let two = work(&w, "two", Some(&parent));
    let three = work(&w, "three", Some(&parent));
    let deep = work(&w, "deep", Some(&one));
    run_in(&w, &three, &["done", "Report"]);
    next_lines(&w, &parent);

    let to_parent = run_in(&w, &two, &["message", "parent", "Up"]);
    let to_children = run_in(&w, &parent, &["message", "children", "Down"]);

    assert_eq!(to_parent, "");
    assert_eq!(to_children, format!("w1.1: {WAITS}\nw1.2: {WAITS}"));
    assert_eq!(next_lines(&w, &parent), message("w1.2", "two", "Up"));
    assert_eq!(next_lines(&w, &one), message("w1", "parent", "Down"));
    for folder in [&three, &deep] {
        assert!(w.worktree_state(folder)["lines"].is_null());
    }
}

#[test]
fn two_children_in_one_worktree_get_a_message_to_the_children_once() {
    let w = repo();
    let parent = work(&w, "parent", None);
    let child = work(&w, "child", Some(&parent));
    w.env.git(&child, &["checkout", "-q", "-b", "next"]);
    run_in(&w, &child, &["work", "--parent", parent.to_str().unwrap()]);

    run_in(&w, &parent, &["message", "children", "Down"]);

    assert_eq!(next_lines(&w, &child), message("w1", "parent", "Down"));
}

#[test]
fn a_message_needs_a_text_and_an_open_target() {
    let w = repo();
    let first = work(&w, "first", None);
    let ended = work(&w, "ended", None);
    let gone = work(&w, "gone", None);
    let empty = add_worktree(&w, "empty");
    run_in(&w, &ended, &["done", "Report"]);
    remove_worktree(&w, &gone);
    let usage = "usage: kamaji message <work id>|parent|children <text>";
    let cases = [
        (&first, &["message", "w9", "Hi"][..], "unknown work: w9"),
        (&first, &["message", "w1", "Hi"], "this is the work of this folder: w1"),
        (&first, &["message", "w2", "Hi"], "the work has ended: w2"),
        (&first, &["message", "w3", "Hi"], "the work has ended: w3"),
        (&first, &["message", "parent", "Hi"], "this work has no parent"),
        (&first, &["message", "children", "Hi"], "this work has no open child"),
        (&first, &["message", "w2"], usage),
        (&first, &["message", "w2", " "], usage),
        (&empty, &["message", "w1", "Hi"], "this folder has no work"),
    ];

    for (folder, args, error) in cases {
        let run = w.client_in(folder, args);

        assert_eq!((run.code, run.err), (1, format!("kamaji: {error}")), "{args:?}");
    }
}

#[test]
fn an_end_during_a_turn_arrives_after_clear_and_after_a_restart() {
    let w = repo();
    let parent = work(&w, "parent", None);
    let child = work(&w, "child", Some(&parent));
    let turn = idle_agent(&w, &parent);
    let newer = w.start(wait_command(&w, "agent", &parent));
    output(turn);
    run_in(&w, &child, &["done", "One"]);
    let first = output(newer);

    run_in(&w, &child, &["done", "Two"]);
    w.stop_daemon();
    let mut cleared = wait_command(&w, "cleared", &parent);
    cleared.arg("--inherit-watches");
    let second = w.run(cleared);
    w.stop_daemon();

    assert_eq!(first, ended_with("w1.1", "child", "One"));
    assert_eq!(
        without_guides(&second.out),
        ended_with("w1.1", "child", "Two"),
        "{}",
        second.err
    );
    let waiter = w.start(wait_command(&w, "cleared", &parent));
    assert!(wait_for(10, || w.waiting("cleared")));
    w.local_rounds(3);
    assert!(waiter.running(), "each end arrives one time");
}

/// The wait request of the agent in `folder` with the fields of `extra`, from no client.
fn send_wait(w: &Kamaji, folder: &Path, extra: &Value) -> UnixStream {
    let mut request = json!({"type": "wait", "session": "agent", "harness_pid": w.session_pid(), "dir": folder});
    let fields = extra.as_object().unwrap().clone();
    request.as_object_mut().unwrap().extend(fields);
    let mut stream = UnixStream::connect(w.kamaji.join("daemon.sock")).unwrap();
    stream.write_all(format!("{request}\n").as_bytes()).unwrap();
    stream
}

#[test]
fn a_line_waits_for_a_client_that_knows_lines() {
    let w = repo();
    let parent = work(&w, "parent", None);
    let child = work(&w, "child", Some(&parent));
    let old_client = send_wait(&w, &parent, &json!({}));
    assert!(wait_for(5, || w.waiting("agent")), "{}", w.log());

    run_in(&w, &child, &["done", "Report"]);
    w.local_rounds(2);

    assert!(w.waiting("agent"), "the old client still waits");
    assert_eq!(next_lines(&w, &parent), ended_with("w1.1", "child", "Report"));
    drop(old_client);
}

#[test]
fn a_failed_send_leaves_the_line_for_the_next_wait() {
    let w = repo();
    let parent = work(&w, "parent", None);
    let child = work(&w, "child", Some(&parent));
    // Larger than the socket buffer: the send blocks until the client closes.
    let result = "x".repeat(500_000);
    run_in(&w, &child, &["done", &result]);
    let has_line = || w.worktree_state(&parent)["lines"].is_array();
    assert!(has_line());

    let stream = send_wait(&w, &parent, &json!({"takes_lines": true}));
    let taken = wait_for(10, || !has_line());
    drop(stream);

    assert!(taken, "the daemon did not start the send");
    let out = next_lines(&w, &parent);
    assert!(out == ended_with("w1.1", "child", &result), "{} bytes", out.len());
}

#[test]
fn the_session_with_the_watch_gets_the_lines_else_the_newest_one() {
    let w = repo();
    let parent = work(&w, "parent", None);
    let child = work(&w, "child", Some(&parent));
    let other = session();
    let first = idle_agent(&w, &parent);
    // The time of a link is in seconds.
    support::daemon::sleep(1);
    let mut newest = w.as_session(w.wait_command(), "newest", other.id());
    newest.args(["--dir", parent.to_str().unwrap()]);
    let newest = w.start(newest);
    assert!(wait_for(5, || w.waiting("newest")));

    run_in(&w, &child, &["done", "One"]);
    let without_watch = output(newest);
    let first_runs = first.running();
    run_in(&w, &parent, &["watch", "--session", "agent"]);
    run_in(&w, &child, &["done", "Two"]);

    assert_eq!(without_watch, ended_with("w1.1", "child", "One"));
    assert!(first_runs);
    assert_eq!(output(first), ended_with("w1.1", "child", "Two"));
    end(other);
}

/// Writes each git call of the daemon to a file. It must run before the daemon starts.
fn log_git(w: &Kamaji) {
    let find = Command::new("sh").args(["-c", "command -v git"]).output().unwrap();
    let git = String::from_utf8(find.stdout).unwrap();
    let log = w.env.dir.join("git.log");
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >>\"{}\"\nexec {} \"$@\"\n",
        log.display(),
        git.trim_end()
    );
    support::executable(&w.env.dir.join("bin/git"), &script);
}

fn merge_tests(w: &Kamaji) -> usize {
    let log = std::fs::read_to_string(w.env.dir.join("git.log")).unwrap_or_default();
    log.lines().filter(|line| line.contains("merge-tree")).count()
}

/// A repo with the file `f`, whose git calls are in a log.
fn repo_with_file() -> Kamaji {
    let w = Kamaji::new();
    log_git(&w);
    std::fs::write(w.env.repo.join("f"), "one\n").unwrap();
    w.env.git(&w.env.repo, &["add", "f"]);
    w.env.commit(&w.env.repo, "one");
    w
}

fn commit_file(w: &Kamaji, folder: &Path, name: &str, text: &str) {
    std::fs::write(folder.join(name), text).unwrap();
    w.env.git(folder, &["add", name]);
    w.env.commit(folder, text.trim_end());
}

fn work_with_role(w: &Kamaji, name: &str, role: &str) -> PathBuf {
    let folder = work(w, name, None);
    run_in(w, &folder, &["role", role]);
    folder
}

fn conflict_with(work: &str, title: &str) -> String {
    format!(r#"{{"kind":"work-conflict","work":"{work}","title":"{title}","files":["f"]}}"#)
}

fn has_lines(w: &Kamaji, folder: &Path) -> bool {
    w.worktree_state(folder)["lines"].is_array()
}

#[test]
fn a_conflict_of_two_works_is_told_once_to_both() {
    let w = repo_with_file();
    let first = work_with_role(&w, "first", "mine");
    let second = work_with_role(&w, "second", "mine");
    commit_file(&w, &first, "f", "first\n");
    commit_file(&w, &second, "f", "second\n");

    assert_eq!(next_lines(&w, &first), conflict_with("w2", "second"));
    assert_eq!(next_lines(&w, &second), conflict_with("w1", "first"));

    let tests = merge_tests(&w);
    w.stop_daemon();
    run_in(&w, &first, &["works"]);
    w.local_rounds(2);
    assert_eq!(merge_tests(&w), tests, "no branch moved");
    commit_file(&w, &first, "f", "first again\n");
    assert!(wait_for(5, || merge_tests(&w) > tests), "{}", w.log());
    w.local_rounds(2);
    assert!(!has_lines(&w, &first) && !has_lines(&w, &second), "the conflict stayed");
}

#[test]
fn a_conflict_that_comes_back_is_told_again() {
    let w = repo_with_file();
    let first = work_with_role(&w, "first", "mine");
    let second = work_with_role(&w, "second", "mine");
    commit_file(&w, &first, "f", "first\n");
    commit_file(&w, &second, "f", "second\n");
    next_lines(&w, &first);
    next_lines(&w, &second);

    let tests = merge_tests(&w);
    w.env.git(&second, &["reset", "-q", "--hard", "HEAD~1"]);
    assert!(wait_for(5, || merge_tests(&w) > tests), "{}", w.log());
    w.local_rounds(2);
    assert!(!has_lines(&w, &first) && !has_lines(&w, &second), "no conflict");
    commit_file(&w, &second, "f", "back\n");

    assert_eq!(next_lines(&w, &first), conflict_with("w2", "second"));
    assert_eq!(next_lines(&w, &second), conflict_with("w1", "first"));
}

/// The pairs of works that the daemon knows.
fn pairs(w: &Kamaji) -> Value {
    let file = w.kamaji.join(format!("works/{}.json", support::hash12(&w.env.repo)));
    support::read_json(&file)["pairs"].clone()
}

#[test]
fn an_ended_or_removed_work_leaves_the_pairs() {
    let w = repo_with_file();
    let first = work_with_role(&w, "first", "mine");
    let second = work_with_role(&w, "second", "mine");
    let third = work_with_role(&w, "third", "mine");
    for folder in [&first, &second, &third] {
        commit_file(&w, folder, "f", &format!("{}\n", folder.display()));
    }
    assert!(wait_for(5, || pairs(&w)
        .as_array()
        .is_some_and(|pairs| pairs.len() == 3)));

    run_in(&w, &first, &["done", "Report"]);
    w.local_rounds(2);
    let after_end = pairs(&w);
    remove_worktree(&w, &third);
    w.local_rounds(2);

    assert_eq!(after_end.as_array().map(Vec::len), Some(1));
    assert_eq!(after_end[0]["works"], json!(["w2", "w3"]));
    assert_eq!(pairs(&w), Value::Null);
}

#[test]
fn only_works_of_the_user_in_different_worktrees_are_tested() {
    let w = repo_with_file();
    let own = work_with_role(&w, "own", "mine");
    let review = work_with_role(&w, "review", "theirs");
    let bot = work_with_role(&w, "bot", "bot");
    for folder in [&own, &review, &bot] {
        commit_file(&w, folder, "f", &format!("{}\n", folder.display()));
    }
    w.env.git(&own, &["checkout", "-q", "-b", "own-2", "main"]);
    run_in(&w, &own, &["work"]);
    commit_file(&w, &own, "f", "own-2\n");
    w.local_rounds(3);

    assert_eq!(ids(&w).len(), 4, "all works are open");
    assert_eq!(merge_tests(&w), 0);
    for folder in [&own, &review, &bot] {
        assert!(!has_lines(&w, folder), "{}", w.worktree_state(folder));
    }
}

#[test]
fn a_branch_that_contains_the_other_one_is_no_conflict() {
    let w = repo_with_file();
    let lower = work_with_role(&w, "lower", "mine");
    commit_file(&w, &lower, "f", "lower\n");
    let upper = work_with_role(&w, "upper", "mine");
    w.env.git(&upper, &["reset", "-q", "--hard", "lower"]);
    commit_file(&w, &upper, "f", "upper\n");

    assert!(wait_for(5, || pairs(&w).is_array()), "{}", w.log());
    w.local_rounds(3);

    assert_eq!(pairs(&w)[0]["has_conflict"], json!(false));
    assert!(!has_lines(&w, &lower) && !has_lines(&w, &upper));
}
