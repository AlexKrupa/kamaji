//! `kamaji context` and `kamaji after-command`.

mod support;

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::json;
use support::daemon::Kamaji;

const NO_PR: &str = r#"
[workflow]
instructions = "~/method.md"
theirs = ["look"]

[kinds]
change = ["sketch", "build", "check", "merge"]
question = ["build", "tell"]

[phases.sketch]
folder = "sketches"

[phases.build]
starts_on = "commit"

[phases.check]
skill = "checker"

[phases.merge]

[phases.tell]
folder = "news"

[phases.look]
"#;

const BLOCK: &str = "# Workflow of this repo\n\
    change: sketch > build > check > merge\n\
    question: build > tell. Code from it ends with: check > merge\n\
    This repo does not use PRs. Finished code is merged into the trunk and pushed.\n\
    Do not offer or open a PR.";

const COMMIT_LINE: &str = "When the implementation is done, next in this repo: `check`, skill `checker`. \
    Then: `merge`, no skill. No PR.";

const SKETCH_TEXT: &str = "The file of the phase `sketch` is saved. When the phase is done, next: `build`, no skill. \
    Then: `check`, skill `checker`. Then: `merge`, no skill. Skip a phase if the method says so.";

fn kamaji() -> Kamaji {
    let w = Kamaji::new();
    w.env.write_config_without_workflow(NO_PR);
    w
}

fn text_in(w: &Kamaji, folder: &Path, args: &[&str]) -> String {
    let run = w.client_in(folder, args);
    assert_eq!((run.code, run.err.as_str()), (0, ""), "{args:?}");
    run.out
}

fn text(w: &Kamaji, args: &[&str]) -> String {
    text_in(w, &w.env.repo, args)
}

fn now() -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    now.as_millis().to_string()
}

fn after(w: &Kamaji, since: &str, command: &str) -> String {
    text(w, &["after-command", "--since", since, command])
}

fn recorded(w: &Kamaji) -> Vec<String> {
    let artifacts = w.worktree_state(&w.env.repo)["artifacts"].clone();
    let artifacts = artifacts.as_array().cloned().unwrap_or_default();
    let target = |artifact: &serde_json::Value| artifact["target"].as_str().unwrap().to_string();
    artifacts.iter().map(target).collect()
}

fn outside(w: &Kamaji) -> PathBuf {
    let folder = w.env.dir.join("dotfiles");
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

/// The rule files of a current work.
fn rules(w: &Kamaji) -> String {
    format!(
        "Read these rule files again if they are not in your context:\n- {}\n- {}",
        w.root().join("references/workflow.md").display(),
        w.env.dir.join("home/method.md").display()
    )
}

#[test]
fn context_with_no_work_gives_the_workflow_and_starts_nothing() {
    let w = kamaji();

    let block = text(&w, &["context", "--session", "A"]);

    assert_eq!(block, BLOCK);
    assert_eq!(w.daemon_pid(), None);
    assert!(!w.kamaji.exists());
}

#[test]
fn context_has_the_current_work_until_it_is_done() {
    let w = kamaji();
    // A work whose branch has no commit gets no phase.
    w.env.commit(&w.env.repo, "a");
    text(&w, &["kind", "change"]);
    let sketch = w.env.write_artifact("sketches/s.md", "# S\n");
    text(&w, &["artifact", &sketch]);
    w.local_rounds(2);

    let open = text(&w, &["context"]);
    text(&w, &["done", "Nothing to merge"]);
    let done = text(&w, &["context"]);

    assert_eq!(
        open,
        format!(
            "{BLOCK}\n## Current work\nKind: `change`.\nPhase: `sketch`, no skill.\n\
             Next: `build`, no skill. Then: `check`, skill `checker`. Then: `merge`, no skill. \
             Skip a phase if the method says so.\nSaved files:\n- {sketch}\n{}",
            rules(&w)
        )
    );
    assert_eq!(done, BLOCK);
}

#[test]
fn context_outside_git_has_the_work_of_the_session_and_no_ending() {
    let w = kamaji();
    let folder = outside(&w);
    let workflow = "# Workflow of this repo\nchange: sketch > build > check > merge\nquestion: build > tell";

    let before = text_in(&w, &folder, &["context", "--session", "A"]);
    let started = w.kamaji.join("folder-works/A.json").exists();
    text_in(&w, &folder, &["kind", "question", "--session", "A"]);
    let own = text_in(&w, &folder, &["context", "--session", "A"]);
    let other = text_in(&w, &folder, &["context", "--session", "B"]);

    assert_eq!((before.as_str(), started), (workflow, false));
    assert_eq!(
        own,
        format!(
            "{workflow}\n## Current work\nKind: `question`.\nPhase: `build`, no skill.\n\
             Next: `tell`, no skill. Skip a phase if the method says so.\n{}",
            rules(&w)
        )
    );
    assert_eq!(other, workflow);
}

#[test]
fn a_hub_session_gets_no_text_but_another_session_in_its_worktree_does() {
    let w = kamaji();
    let id = w.session_id();
    text(&w, &["role", "hub", "--session", &id]);
    let since = now();
    w.env.commit(&w.env.repo, "a");
    let commit = |session: &str| {
        let args = ["after-command", "--since", &since, "--session", session, "git commit"];
        text(&w, &args)
    };

    assert_eq!(text(&w, &["context", "--session", &id]), "");
    assert_eq!(text(&w, &["context", "--session", "other"]), BLOCK);
    assert_eq!((commit(&id), commit("other")), (String::new(), COMMIT_LINE.to_string()));
}

#[test]
fn theirs_work_gets_its_own_phases_and_no_commit_line() {
    let w = kamaji();
    text(&w, &["role", "theirs"]);
    let since = now();
    w.env.commit(&w.env.repo, "a");

    assert_eq!(text(&w, &["context"]).lines().nth(1), Some("theirs: look"));
    assert_eq!(after(&w, &since, "git commit"), "");
}

#[test]
fn after_command_records_a_new_and_a_moved_file() {
    let w = kamaji();
    text(&w, &["kind", "change"]);
    let moved = w.env.dir.join("draft.md");
    std::fs::write(&moved, "# D\n").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));

    let since = now();
    let new = w.env.write_artifact("sketches/below/new.md", "# N\n");
    let first = after(&w, &since, "cat >~/.ai/app/sketches/below/new.md <<'EOF'");
    let again = after(&w, &since, "cat >>~/.ai/app/sketches/below/new.md");
    let since = now();
    let target = w.env.artifact_path("sketches/draft.md");
    std::fs::rename(&moved, &target).unwrap();
    let after_move = after(&w, &since, "mv draft.md ~/.ai/app/sketches/");

    assert_eq!((first.as_str(), again.as_str()), (SKETCH_TEXT, ""));
    assert_eq!(after_move, SKETCH_TEXT);
    assert_eq!(recorded(&w), [new, target.to_str().unwrap().to_string()]);
}

#[test]
fn after_command_records_no_file_that_was_only_read_or_is_not_in_the_command() {
    let w = kamaji();
    text(&w, &["kind", "change"]);
    let read = w.env.write_artifact("sketches/read.md", "# R\n");
    std::thread::sleep(std::time::Duration::from_millis(20));

    let since = now();
    std::fs::read(&read).unwrap();
    w.env.write_artifact("sketches/other.md", "# O\n");
    let text = after(&w, &since, "cat ~/.ai/app/sketches/read.md");

    assert_eq!((text.as_str(), recorded(&w)), ("", Vec::new()));
}

#[test]
fn after_command_outside_git_records_the_file_for_the_session() {
    let w = kamaji();
    let folder = outside(&w);
    let since = now();
    let file = w.env.write_artifact("news/n.md", "# N\n");

    let args = ["after-command", "--since", &since, "--session", "A", "cat >news/n.md"];
    text_in(&w, &folder, &args);

    let work = support::read_json(&w.kamaji.join("folder-works/A.json"));
    assert_eq!(work["state"]["artifacts"][0]["target"], json!(file));
}

#[test]
fn after_command_gives_the_next_phases_only_after_a_new_commit() {
    let w = kamaji();
    text(&w, &["kind", "question"]);
    let since = now();
    w.env.commit(&w.env.repo, "a");
    let after_commit = after(&w, &since, "git commit -m a");
    std::thread::sleep(std::time::Duration::from_millis(20));

    let since = now();
    let after_log = after(&w, &since, "git log # commit");
    let no_repo = text_in(
        &w,
        &outside(&w),
        &["after-command", "--since", "0", "--session", "A", "git commit"],
    );

    assert_eq!(after_commit, COMMIT_LINE);
    assert_eq!((after_log.as_str(), no_repo.as_str()), ("", ""));
}

#[test]
fn after_command_gives_no_line_when_head_moves_to_an_old_commit() {
    let w = kamaji();
    let repo = &w.env.repo;
    w.env.commit(repo, "a");
    w.env.commit(repo, "b");
    // The time of a commit has only seconds.
    support::daemon::sleep(1);

    let since = now();
    w.env.git(repo, &["reset", "-q", "HEAD~1"]);

    assert_eq!(after(&w, &since, "git reset HEAD~1 # commit"), "");
}

#[test]
fn a_wrong_call_exits_1() {
    let w = kamaji();
    let usage = "kamaji: usage: kamaji after-command --since <Unix milliseconds> [--session <id>] <command text>";

    for args in [&["after-command", "ls"][..], &["after-command", "--since", "now", "ls"]] {
        let run = w.client(args);
        assert_eq!((run.code, run.err.as_str()), (1, usage), "{args:?}");
    }
    let run = w.client(&["context", "x"]);
    assert_eq!((run.code, run.err.as_str()), (1, "kamaji: unexpected argument: x"));
}
