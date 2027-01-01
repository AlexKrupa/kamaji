mod support;

use std::path::{Path, PathBuf};
use std::process::Child;

use serde_json::{Value, json};
use support::daemon::{Kamaji, end, session, wait_for};
use support::{Run, read_json};

/// A harness process. A failed test ends it too.
struct Harness(Option<Child>);

impl Harness {
    fn new() -> Harness {
        Harness(Some(session()))
    }

    fn pid(&self) -> u32 {
        self.0.as_ref().unwrap().id()
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.0.take().map_or((), end)
    }
}

/// A folder outside git, and a follower that keeps the daemon up.
struct Outside {
    w: Kamaji,
    folder: PathBuf,
    follower: Child,
}

impl Outside {
    fn new() -> Outside {
        let w = Kamaji::new();
        let folder = w.env.dir.join("dotfiles");
        std::fs::create_dir_all(&folder).unwrap();
        let follower = w.follower(&folder);
        Outside { w, folder, follower }
    }

    fn wait(&self, id: &str, harness: &Harness, flags: &[&str]) -> Run {
        let mut command = self.w.command();
        command
            .current_dir(&self.folder)
            .args(["wait", "--session", id, "--harness-pid", &harness.pid().to_string()])
            .args(["--dir", self.folder.to_str().unwrap()])
            .args(flags);
        self.w.run(command)
    }

    /// A harness process with the session `id`.
    fn harness(&self, id: &str) -> Harness {
        let harness = Harness::new();
        let run = self.wait(id, &harness, &[]);
        assert_eq!((run.code, run.out.as_str(), run.err.as_str()), (0, "", ""));
        harness
    }

    fn run(&self, id: &str, args: &[&str]) -> Run {
        self.w.client_in(&self.folder, &[args, &["--session", id]].concat())
    }

    fn text(&self, id: &str, args: &[&str]) -> String {
        let run = self.run(id, args);
        assert_eq!((run.code, run.err.as_str()), (0, ""), "{args:?}");
        run.out
    }

    fn file(&self, id: &str) -> PathBuf {
        self.w.kamaji.join(format!("folder-works/{id}.json"))
    }

    fn stored(&self, id: &str) -> Value {
        match self.file(id).exists() {
            true => read_json(&self.file(id)),
            false => Value::Null,
        }
    }

    /// The kind, the phase, and the progress of the only work.
    fn work(&self, id: &str) -> Value {
        let state = &self.stored(id)["state"];
        let works = state["works"].as_array().unwrap();
        assert_eq!(works.len(), 1, "{state}");
        json!([works[0]["kind"], works[0]["phase"], state["progress"]])
    }

    /// The lines of the follower with this type.
    fn followed(&self, kind: &str) -> Vec<Value> {
        let text = std::fs::read_to_string(self.w.env.dir.join("follow.out")).unwrap_or_default();
        let complete = text.rfind('\n').map_or("", |end| &text[..end]);
        let lines = complete.lines().map(|line| serde_json::from_str(line).unwrap());
        lines.filter(|line: &Value| line["type"] == kind).collect()
    }

    fn is_live(&self, id: &str) -> bool {
        self.stored(id)["away_since"].is_null()
    }
}

impl Drop for Outside {
    fn drop(&mut self) {
        let _ = self.follower.kill();
        let _ = self.follower.wait();
    }
}

fn text(run: &Run) -> (i32, &str) {
    (run.code, run.err.as_str())
}

#[test]
fn two_sessions_in_one_folder_each_have_a_work() {
    let o = Outside::new();
    let _harnesses = ["A", "B"].map(|id| o.harness(id));

    let change = o.text("A", &["kind", "change"]);
    o.text("B", &["kind", "problem"]);

    assert_eq!(
        change,
        "Kind `change`. Next: `design`, skill `refine`, then stop and wait for the approval of the user. \
         Then: `spec`, skill `refine`. Skip a phase if the method says so."
    );
    assert_eq!(o.work("A"), json!(["change", "design", null]));
    assert_eq!(o.work("B"), json!(["problem", "diagnose", null]));
    assert_eq!(o.stored("A")["state"]["path"], json!(o.folder));
    o.w.local_rounds(2);
    // `debug state` runs in the repo of the test, and adds it.
    assert_eq!(o.w.log_count("repo added"), 0, "{}", o.w.log());
    let state = o.w.state();
    assert_eq!((&state["worktrees"], &state["works"]), (&json!({}), &json!({})));
}

#[test]
fn the_files_of_the_session_change_the_phase_from_any_folder() {
    let o = Outside::new();
    let _harness = o.harness("A");
    o.text("A", &["kind", "change"]);
    let spec = o.w.env.write_artifact("specs/s.md", "# S\n");
    let plan =
        o.w.env
            .write_artifact("plans/p.md", "### Task 1\n**Status:** done\n### Task 2\n");
    let below = o.folder.join("nvim");
    std::fs::create_dir_all(&below).unwrap();

    let saved = o.text("A", &["artifact", "--new", &spec]);
    let again = o.text("A", &["artifact", "--new", &spec]);
    let after_spec = o.work("A");
    let run = o.w.client_in(&below, &["artifact", &plan, "--session", "A"]);

    assert!(
        saved.starts_with("The file of the phase `spec` is saved. When the phase is done, next: `plan`"),
        "{saved}"
    );
    assert_eq!(again, "");
    assert_eq!(after_spec, json!(["change", "spec", null]));
    assert_eq!(text(&run), (0, ""));
    assert_eq!(o.work("A"), json!(["change", "implement", [1, 2]]));
    assert_eq!(o.stored("A")["state"]["path"], json!(o.folder));
    o.w.env.write_artifact("plans/p.md", "### Task 1\n**Status:** done\n");
    assert!(
        wait_for(10, || o.work("A") == json!(["change", "implement", [1, 1]])),
        "a change of the file with no command"
    );
}

#[test]
fn a_supporting_file_changes_no_phase() {
    let o = Outside::new();
    let _harness = o.harness("A");
    o.text("A", &["kind", "change"]);
    let spec = o.w.env.write_artifact("specs/s.md", "# S\n");
    o.text("A", &["artifact", &spec]);
    let picture = o.w.env.write_artifact("reports/mockups/a.png", "");

    let saved = o.text("A", &["artifact", "--new", &picture]);

    assert_eq!(saved, "");
    assert_eq!(o.work("A"), json!(["change", "spec", null]));
    assert_eq!(o.stored("A")["state"]["artifacts"].as_array().unwrap().len(), 1);
}

#[test]
fn done_ends_the_work_and_a_new_work_has_no_kind_and_no_files() {
    let o = Outside::new();
    let _harness = o.harness("A");
    let early = o.run("A", &["done", "Too early"]);
    o.text("A", &["kind", "change"]);
    let spec = o.w.env.write_artifact("specs/s.md", "# S\n");
    o.text("A", &["artifact", &spec]);

    o.text("A", &["done", "In the report"]);
    o.w.local_rounds(2);
    let done = o.work("A");
    o.text("A", &["kind", "change"]);
    let open_again = o.work("A");
    o.text("A", &["work"]);

    assert_eq!(text(&early), (1, "kamaji: this folder has no work"));
    assert_eq!(done, json!(["change", "done", null]));
    assert_eq!(open_again, json!(["change", "spec", null]));
    assert_eq!(o.work("A"), json!([null, null, null]));
    assert!(o.stored("A")["state"]["artifacts"].is_null());
}

#[test]
fn with_no_session_nothing_starts() {
    let o = Outside::new();
    let spec = o.w.env.write_artifact("specs/s.md", "# S\n");
    let run = |args: &[&str]| o.w.client_in(&o.folder, args);

    let runs = [&["kind", "change"][..], &["work"], &["artifact", &spec]].map(run);
    let done = run(&["done", "Nothing"]);

    for run in &runs {
        assert_eq!((run.code, run.out.as_str(), run.err.as_str()), (0, "", ""));
    }
    assert_eq!(text(&done), (1, "kamaji: this folder has no work"));
    assert_eq!(o.w.state()["folder_works"], json!({}));
}

#[test]
fn the_session_of_the_harness_is_the_default() {
    let o = Outside::new();
    let mut command = o.w.command();
    command
        .current_dir(&o.folder)
        .env("CLAUDE_CODE_SESSION_ID", "A")
        .args(["kind", "change"]);

    let run = o.w.run(command);

    assert_eq!(text(&run), (0, ""));
    assert_eq!(o.work("A"), json!(["change", "design", null]));
}

#[test]
fn a_session_of_a_managed_worktree_starts_no_work_outside_git() {
    let o = Outside::new();
    o.w.client(&["role", "mine"]);
    let mut wait = o.w.wait_command();
    wait.args(["--dir", o.w.env.repo.to_str().unwrap()]);
    let waiter = o.w.start(wait);
    let id = o.w.session_id();
    assert!(wait_for(10, || o.w.waiting(&id)));

    o.text(&id, &["kind", "change"]);

    assert_eq!(o.stored(&id), Value::Null);
    drop(waiter);
}

#[test]
fn a_session_in_a_managed_worktree_ends_its_work_outside_git() {
    let o = Outside::new();
    let harness = o.harness("A");
    o.text("A", &["kind", "change"]);
    o.w.client(&["role", "mine"]);
    let mut wait = o.w.command();
    wait.args(["wait", "--session", "A", "--harness-pid", &harness.pid().to_string()])
        .args(["--dir", o.w.env.repo.to_str().unwrap()]);
    let _waiter = o.w.start(wait);
    assert!(wait_for(10, || o.w.waiting("A")));

    o.text("A", &["done", "In the report"]);

    assert_eq!(o.work("A"), json!(["change", "done", null]));
}

#[test]
fn in_a_git_repo_the_session_has_no_effect() {
    let o = Outside::new();
    let _harness = o.harness("A");
    let spec = o.w.env.write_artifact("specs/s.md", "# S\n");
    let commands = [
        &["work"][..],
        &["kind", "change"],
        &["artifact", &spec],
        &["done", "In the report"],
    ];

    for args in commands {
        let run = o.w.client(&[args, &["--session", "A"]].concat());
        assert_eq!(text(&run), (0, ""), "{args:?}");
    }

    let state = o.w.worktree_state(&o.w.env.repo.canonicalize().unwrap());
    let work = &state["works"][0];
    assert_eq!(
        json!([work["kind"], work["end"]["result"], state["artifacts"][0]["target"]]),
        json!(["change", "In the report", spec])
    );
    assert_eq!(o.w.state()["folder_works"], json!({}));
}

#[test]
fn a_worktree_that_git_cannot_read_is_not_outside_git() {
    let o = Outside::new();
    let _harness = o.harness("A");
    std::fs::write(o.folder.join(".git"), "gitdir: /gone\n").unwrap();
    let spec = o.w.env.write_artifact("specs/s.md", "# S\n");

    let kind = o.run("A", &["kind", "change"]);
    let artifact = o.run("A", &["artifact", &spec]);

    assert_eq!((kind.code, kind.out.as_str()), (0, ""));
    assert_eq!(artifact.code, 1);
    assert_eq!(o.stored("A"), Value::Null);
}

#[test]
fn a_work_starts_in_the_folder_where_the_session_started() {
    let mut o = Outside::new();
    let harness = o.harness("A");
    let below = o.folder.join("nvim");
    std::fs::create_dir_all(&below).unwrap();
    let mut wait = o.w.command();
    wait.args(["wait", "--session", "A", "--harness-pid", &harness.pid().to_string()])
        .args(["--dir", below.to_str().unwrap()]);
    assert_eq!(text(&o.w.run(wait)), (0, ""));

    let first = o.w.client_in(&below, &["work", "--session", "A"]);
    let after_first = o.stored("A")["state"]["path"].clone();
    let _ = o.follower.kill();
    o.w.stop_daemon();
    let second = o.w.client_in(&below, &["work", "--session", "A"]);

    assert_eq!((text(&first), text(&second)), ((0, ""), (0, "")));
    assert_eq!(after_first, json!(o.folder));
    assert_eq!(o.stored("A")["state"]["path"], json!(o.folder));
}

#[test]
fn a_new_repo_in_the_folder_drops_the_work() {
    let o = Outside::new();
    let _harness = o.harness("A");
    o.text("A", &["kind", "change"]);

    o.w.env.git(&o.folder, &["init", "-q"]);

    assert!(wait_for(10, || !o.file("A").exists()));
    o.text("A", &["kind", "problem"]);
    let state = o.w.worktree_state(&o.folder.canonicalize().unwrap());
    assert_eq!(state["works"][0]["kind"], json!("problem"));
    assert_eq!(o.stored("A"), Value::Null);
}

#[test]
fn a_work_stays_after_its_session_and_a_resume_continues_it() {
    let o = Outside::new();
    let harness = o.harness("A");
    o.text("A", &["kind", "change"]);
    o.w.local_rounds(2);
    let before = o.is_live("A");

    drop(harness);
    let is_away = wait_for(10, || !o.is_live("A"));
    // The grace period of the session is over.
    std::fs::remove_file(o.w.kamaji.join("sessions/A.json")).unwrap();
    let _resumed = o.harness("A");
    let is_back = wait_for(10, || o.is_live("A"));

    assert!(before && is_away && is_back);
    assert_eq!(o.work("A"), json!(["change", "design", null]));
}

#[test]
fn a_resume_with_a_work_starts_the_daemon() {
    let mut o = Outside::new();
    let harness = o.harness("A");
    o.text("A", &["kind", "change"]);
    drop(harness);
    let _ = o.follower.kill();
    o.w.stop_daemon();
    std::fs::remove_file(o.w.kamaji.join("sessions/A.json")).unwrap();

    let _resumed = o.harness("A");

    assert!(wait_for(10, || !o.w.state()["pid"].is_null()));
    assert!(wait_for(10, || o.is_live("A")));
}

fn end_session(o: &Outside, id: &str) {
    drop(o.harness(id));
    o.text(id, &["kind", "change"]);
    assert!(wait_for(10, || !o.is_live(id)), "{}", o.stored(id));
}

fn set_away_since(o: &Outside, id: &str, days: i64) {
    let mut stored = o.stored(id);
    stored["away_since"] = json!(stored["away_since"].as_i64().unwrap() - days * 86400);
    let file = o.file(id);
    std::fs::write(file.with_extension("new"), stored.to_string()).unwrap();
    std::fs::rename(file.with_extension("new"), file).unwrap();
}

#[test]
fn a_work_goes_away_7_days_after_its_session() {
    let o = Outside::new();
    end_session(&o, "A");
    end_session(&o, "B");

    set_away_since(&o, "A", 7);
    set_away_since(&o, "B", 6);

    assert!(wait_for(10, || !o.file("A").exists()));
    o.w.local_rounds(2);
    assert!(o.file("B").exists());
}

#[test]
fn a_deleted_folder_ends_its_works() {
    let o = Outside::new();
    let _harness = o.harness("A");
    o.text("A", &["kind", "change"]);

    std::fs::remove_dir_all(&o.folder).unwrap();

    assert!(wait_for(10, || !o.file("A").exists()));
}

#[test]
fn the_session_after_a_clear_has_no_work() {
    let o = Outside::new();
    let harness = o.harness("A");
    o.text("A", &["kind", "change"]);

    let run = o.wait("B", &harness, &["--inherit-watches"]);

    assert_eq!(text(&run), (0, ""));
    assert!(wait_for(10, || !o.is_live("A")));
    assert_eq!(o.stored("B"), Value::Null);
}

#[test]
fn a_format_change_keeps_the_work() {
    let mut o = Outside::new();
    let _harness = o.harness("A");
    o.text("A", &["kind", "change"]);
    let _ = o.follower.kill();
    o.w.stop_daemon();
    let format: &Path = &o.w.kamaji.join("format");
    std::fs::write(format, "0\n").unwrap();

    o.follower = o.w.follower(&o.folder);

    assert_eq!(o.work("A"), json!(["change", "design", null]));
    assert_eq!(o.w.log_count("state reset: format 0"), 1);
    o.w.local_rounds(2);
    assert!(o.is_live("A"));
}

#[test]
fn the_sidebar_has_each_work_with_the_state_of_its_session() {
    let o = Outside::new();
    let harness = o.harness("A");
    let _other = o.harness("B");
    let work = |session: &str, live: bool, kind: &str, phase: &str| json!({"path": o.folder, "live": live, "session": session, "role": "mine", "work_kind": kind, "phase": phase});
    let shows = |works: Value| wait_for(10, || o.followed("sidebar").last().unwrap()["folder_works"] == works);

    o.text("A", &["kind", "change"]);
    assert!(shows(json!([work("A", true, "change", "design")])));
    o.text("B", &["kind", "problem"]);
    o.text("B", &["done", "In the report"]);
    assert!(shows(json!([
        work("A", true, "change", "design"),
        work("B", true, "problem", "done")
    ])));
    drop(harness);
    assert!(shows(json!([
        work("A", false, "change", "design"),
        work("B", true, "problem", "done")
    ])));
}

#[test]
fn each_work_has_a_view_for_its_session() {
    let o = Outside::new();
    let _harnesses = ["A", "B"].map(|id| o.harness(id));
    let spec = o.w.env.write_artifact("specs/s.md", "# S\n");
    o.text("A", &["kind", "change"]);
    o.text("A", &["artifact", &spec]);
    o.text("B", &["kind", "problem"]);
    let view = |session: &str, phase: &str, artifacts: Value| {
        json!({
            "type": "view", "key": format!("session-{session}"), "path": o.folder, "hub": false, "main": false,
            "outside_git": true, "forge": "gitlab", "session": session, "ticket": null, "stack_count": 0,
            "works": [{"id": 1, "ticket": null, "phase": phase, "artifacts": artifacts, "branches": []}],
        })
    };

    let expected = [
        view("A", "spec", json!([{"kind": "spec", "target": spec}])),
        view("B", "diagnose", json!([])),
    ];

    assert!(
        wait_for(10, || expected.iter().all(|view| o.followed("view").contains(view))),
        "{:?}",
        o.followed("view")
    );
}
