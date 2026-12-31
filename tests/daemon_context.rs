//! `kamaji context`.

mod support;

use std::path::{Path, PathBuf};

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

    assert_eq!(text(&w, &["context", "--session", &id]), "");
    assert_eq!(text(&w, &["context", "--session", "other"]), BLOCK);
}

#[test]
fn theirs_work_gets_its_own_phases() {
    let w = kamaji();
    text(&w, &["role", "theirs"]);

    assert_eq!(text(&w, &["context"]).lines().nth(1), Some("theirs: look"));
}

#[test]
fn a_wrong_call_exits_1() {
    let w = kamaji();
    let run = w.client(&["context", "x"]);
    assert_eq!((run.code, run.err.as_str()), (1, "kamaji: unexpected argument: x"));
}
