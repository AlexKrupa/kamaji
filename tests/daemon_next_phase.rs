mod support;

use support::Run;
use support::daemon::Watchd;

/// The kinds, the phases, and the skills have other names than in `workflow.toml`.
const OTHER_WORKFLOW: &str = r#"
[workflow]
theirs = ["look", "answer"]

[kinds]
feature = ["think", "sketch", "build", "check", "tell"]
chore = ["build", "tell"]

[phases.think]
skill = "thinker"
folder = "thoughts"
approval = true

[phases.sketch]
folder = "sketches"

[phases.build]
approval = true

[phases.check]
skill = "checker"

[phases.tell]
folder = "news"

[phases.look]
folder = "looks"

[phases.answer]
skill = "answerer"
approval = true

[artifacts.note]
folder = "notes"

[skills]
checker = "my-checker"
"#;

fn in_repo(w: &Watchd, args: &[&str]) -> Run {
    w.client_in(&w.env.repo, args)
}

/// The stdout of a call that must exit 0.
fn text(w: &Watchd, args: &[&str]) -> String {
    let run = in_repo(w, args);
    assert_eq!((run.code, run.err.as_str()), (0, ""), "{args:?}");
    run.out
}

fn saved(w: &Watchd, file: &str) -> String {
    text(w, &["artifact", &w.env.write_artifact(file, "# T\n")])
}

#[test]
fn the_text_has_the_phases_up_to_the_next_one_with_a_folder() {
    let w = Watchd::new();

    let kind = text(&w, &["kind", "change"]);
    let files = ["specs/s.md", "plans/p.md", "reviews/r.md"].map(|file| saved(&w, file));

    assert_eq!(
        kind,
        "Kind `change`. Next: `design`, skill `refine`, then stop and wait for the approval of the user. \
         Then: `spec`, skill `refine`. Skip a phase if the method says so."
    );
    assert_eq!(
        files,
        [
            "The file of the phase `spec` is saved. When the phase is done, next: `plan`, skill `breakdown`. \
             Skip a phase if the method says so.",
            "The file of the phase `plan` is saved. When the phase is done, next: `implement`, no skill. \
             Then: `review`, skill `review-me`. Skip a phase if the method says so.",
            "The file of the phase `review` is saved. When the phase is done, next: `pr-draft`, skill `draft-pr`, \
             then stop and wait for the approval of the user. Skip a phase if the method says so.",
        ]
    );
}

#[test]
fn the_text_has_the_names_the_approvals_and_the_mapped_skills_of_the_config() {
    let w = Watchd::new();
    w.env.write_config_without_workflow(OTHER_WORKFLOW);

    let kind = text(&w, &["kind", "feature"]);
    let files = ["thoughts/t.md", "sketches/s.md"].map(|file| saved(&w, file));

    assert_eq!(
        kind,
        "Kind `feature`. Next: `think`, skill `thinker`, then stop and wait for the approval of the user. \
         Skip a phase if the method says so."
    );
    assert_eq!(
        files,
        [
            "The file of the phase `think` is saved. When the phase is done, stop and wait for the approval of \
             the user. After the approval, next: `sketch`, no skill. Skip a phase if the method says so.",
            "The file of the phase `sketch` is saved. When the phase is done, next: `build`, no skill, then stop \
             and wait for the approval of the user. Then: `check`, skill `my-checker`. Then: `tell`, no skill. \
             Skip a phase if the method says so.",
        ]
    );
}

#[test]
fn a_file_with_no_next_phase_gives_no_text() {
    let w = Watchd::new();
    w.env.write_config_without_workflow(OTHER_WORKFLOW);

    let no_kind = saved(&w, "thoughts/t.md");
    text(&w, &["kind", "feature"]);
    let last = saved(&w, "news/n.md");
    let no_phase = ["notes/n.md", "handoffs/h.md", "unknown/u.md"].map(|file| saved(&w, file));
    text(&w, &["kind", "chore"]);
    let not_in_the_list = saved(&w, "sketches/s.md");

    assert_eq!((no_kind, last, not_in_the_list), Default::default());
    assert_eq!(no_phase, ["", "", ""]);
}

#[test]
fn a_repo_with_no_workflow_config_gives_no_text() {
    let w = Watchd::new();
    w.env
        .write_config_without_workflow("[artifacts.note]\nfolder = \"notes\"\n");

    assert_eq!(saved(&w, "notes/n.md"), "");
}

#[test]
fn theirs_work_uses_its_own_phases_and_no_kind() {
    let w = Watchd::new();
    w.env.write_config_without_workflow(OTHER_WORKFLOW);
    text(&w, &["role", "theirs"]);

    assert_eq!(text(&w, &["kind", "feature"]), "");
    assert_eq!(
        saved(&w, "looks/l.md"),
        "The file of the phase `look` is saved. When the phase is done, next: `answer`, skill `answerer`, \
         then stop and wait for the approval of the user. Skip a phase if the method says so."
    );
}

#[test]
fn new_gives_the_text_only_at_the_first_record_of_the_file() {
    let w = Watchd::new();
    text(&w, &["kind", "change"]);
    let spec = w.env.write_artifact("specs/s.md", "# S\n");

    let first = text(&w, &["artifact", "--new", &spec]);
    let second = text(&w, &["artifact", "--new", &spec]);
    let without_flag = text(&w, &["artifact", &spec]);

    assert!(first.starts_with("The file of the phase `spec` is saved."), "{first}");
    assert_eq!((second.as_str(), without_flag), ("", first));
}

#[test]
fn a_change_of_the_kind_gives_the_text_of_the_new_kind() {
    let w = Watchd::new();
    text(&w, &["kind", "change"]);

    let kind = text(&w, &["kind", "question"]);

    assert_eq!(
        kind,
        "Kind `question`. Next: `probe`, skill `probe`. Then: `implement`, no skill. \
         Then: `report`, skill `probe`. Skip a phase if the method says so."
    );
}

#[test]
fn a_call_that_records_nothing_keeps_its_exit_code_and_gives_no_text() {
    let w = Watchd::new();
    let outside = w.env.dir.join("outside");
    std::fs::create_dir_all(&outside).unwrap();

    let kind = w.client_in(&outside, &["kind", "change"]);
    let unknown = in_repo(&w, &["kind", "foo"]);
    let no_path = in_repo(&w, &["artifact", "--new"]);

    assert_eq!((kind.code, kind.out, kind.err), (0, String::new(), String::new()));
    assert_eq!(
        (unknown.code, unknown.out.as_str(), unknown.err.as_str()),
        (1, "", "watchd: unknown kind: foo. Kinds: change, problem, question")
    );
    assert_eq!(
        (no_path.code, no_path.out.as_str(), no_path.err.as_str()),
        (1, "", "watchd: artifact needs a path")
    );
}
