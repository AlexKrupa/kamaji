mod support;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use support::Run;
use support::daemon::{Kamaji, wait_for};

const PANE: &str = "w1:p1";

/// A fake `bin/mux.sh`: `calls` has one line for each prompt and wait, with `|` for a newline. The
/// file `idle` ends the turn, and `session` has the session of the pane.
const MUX: &str = r#"#!/bin/bash
here=$(cd "${0%/*}/.." && pwd)
log() { printf '%s\n' "${*//$'\n'/|}" >>"$here/calls"; }
case $1 in
  agent-harness) cat "$here/harness" ;;
  agent-session) [[ -f $here/session ]] || { echo "no sessions" >&2; exit 1; }; cat "$here/session" ;;
  agent-wait)
    log "$*"
    printf '%s\n' "${HERDR_ENV-} ${HERDR_SOCKET_PATH-} ${HERDR_PANE_ID-} ${REX_SESSION-}" >"$here/multiplexer"
    until [[ -f $here/idle ]]; do sleep 0.05; done
    ;;
  agent-prompt)
    [[ ! -f $here/broken ]] || { echo "the pane is gone" >&2; exit 1; }
    log "$@"
    ;;
esac
"#;

const ADAPTER: &str = r#"#!/bin/bash
case $1 in
  harness) echo fake ;;
  clear | rename) echo "/$1 $2" ;;
  *) echo "fake: no $1 action" >&2; exit 3 ;;
esac
"#;

struct Pane {
    w: Kamaji,
}

impl Pane {
    fn new() -> Pane {
        let mut w = Kamaji::new();
        w.env.set_env("KAMAJI_SUBMIT_PAUSE", "0");
        let root = w.root();
        for folder in ["bin", "integrations/fake", "integrations/herdr"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        support::executable(&root.join("bin/mux.sh"), MUX);
        support::executable(&root.join("integrations/fake/agent.sh"), ADAPTER);
        let pane = Pane { w };
        pane.write("harness", "fake\n");
        pane
    }

    fn path(&self, name: &str) -> PathBuf {
        self.w.root().join(name)
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.path(name), text).unwrap();
    }

    fn command(&self, program: &Path, args: &[&str], prompt: &str) -> Command {
        let input = self.w.env.dir.join("prompt");
        std::fs::write(&input, prompt).unwrap();
        let mut command = self.w.command_of(program);
        command
            .args(["submit-after-turn", PANE])
            .args(args)
            .stdin(Stdio::from(std::fs::File::open(input).unwrap()));
        command
    }

    fn submit(&self, args: &[&str], prompt: &str) -> Run {
        self.w.run(self.command(support::kamaji_binary(), args, prompt))
    }

    fn calls(&self) -> Vec<String> {
        let text = std::fs::read_to_string(self.path("calls")).unwrap_or_default();
        text.lines().map(str::to_string).collect()
    }

    fn prompts(&self) -> Vec<String> {
        let prefix = format!("agent-prompt {PANE} ");
        self.calls()
            .iter()
            .filter_map(|call| call.strip_prefix(&prefix).map(str::to_string))
            .collect()
    }

    fn wait_for_prompts(&self, count: usize) -> Vec<String> {
        wait_for(10, || self.prompts().len() >= count);
        self.prompts()
    }

    fn saved_requests(&self) -> usize {
        let files = std::fs::read_dir(self.w.kamaji.join("submits")).into_iter().flatten();
        files
            .flatten()
            .filter(|file| file.path().extension().is_some_and(|extension| extension == "json"))
            .count()
    }

    fn wait_for_failure(&self) -> serde_json::Value {
        wait_for(10, || self.w.log_last()["type"] == "submit-failed");
        self.w.log_last()
    }
}

#[test]
fn submits_the_actions_and_then_the_full_prompt_after_the_turn() {
    let pane = Pane::new();
    let run = pane.submit(
        &["rename [AB-1] Add f", "rename -x y"],
        "AB-1\n\nFix `x` in \"$HOME\"\n",
    );
    assert_eq!((run.code, run.err.as_str()), (0, ""));
    assert!(wait_for(10, || pane.calls() == [format!("agent-wait {PANE}")]));
    assert_eq!(pane.prompts(), [""; 0]);

    pane.write("idle", "");
    let prompts = pane.wait_for_prompts(3);

    assert_eq!(
        prompts,
        ["/rename [AB-1] Add f", "/rename -x y", "AB-1||Fix `x` in \"$HOME\""]
    );
    assert!(wait_for(10, || pane.saved_requests() == 0));
}

#[test]
fn submits_the_requests_of_one_pane_in_their_order() {
    let pane = Pane::new();
    pane.write("idle", "");
    pane.write("session", "old\n");
    assert_eq!(pane.submit(&["--clear", "old"], "first").code, 0);
    pane.wait_for_prompts(1);
    assert_eq!(pane.submit(&["rename x"], "second").code, 0);
    std::thread::sleep(std::time::Duration::from_millis(700));
    assert_eq!(pane.prompts(), ["/clear old"]);

    pane.write("session", "new\n");

    assert_eq!(pane.wait_for_prompts(4), ["/clear old", "first", "/rename x", "second"]);
}

#[test]
fn submits_the_actions_with_no_prompt() {
    let pane = Pane::new();
    pane.write("idle", "");
    assert_eq!(pane.submit(&["rename Add f"], "").code, 0);
    assert!(wait_for(10, || pane.saved_requests() == 0));
    assert_eq!(pane.prompts(), ["/rename Add f"]);
}

#[test]
fn waits_for_the_new_session_after_a_clear() {
    let pane = Pane::new();
    pane.write("idle", "");
    pane.write("session", "old\n");
    assert_eq!(pane.submit(&["--clear", "AB-1/old", "rename new"], "go").code, 0);
    pane.wait_for_prompts(1);
    std::thread::sleep(std::time::Duration::from_millis(700));
    assert_eq!(pane.prompts(), ["/clear AB-1/old"]);

    pane.write("session", "new\n");

    assert_eq!(pane.wait_for_prompts(3), ["/clear AB-1/old", "/rename new", "go"]);
}

#[test]
fn fails_with_no_new_session_after_a_clear() {
    let mut pane = Pane::new();
    pane.w.env.set_env("KAMAJI_SESSION_SECONDS", "1");
    pane.write("idle", "");
    pane.write("session", "old\n");
    assert_eq!(pane.submit(&["--clear", "old"], "go").code, 0);
    let line = pane.wait_for_failure();
    assert_eq!(line["error"], format!("no new session in {PANE} after the clear"));
    assert_eq!(pane.prompts(), ["/clear old"]);
}

#[test]
fn pauses_after_a_clear_with_no_session_report() {
    let pane = Pane::new();
    pane.write("idle", "");
    assert_eq!(pane.submit(&["--clear", "old"], "go").code, 0);
    assert_eq!(pane.wait_for_prompts(2), ["/clear old", "go"]);
}

#[test]
fn rejects_a_request_before_anything_is_typed() {
    let pane = Pane::new();
    pane.write("idle", "");
    let error_of = |args: &[&str], prompt: &str| {
        let run = pane.submit(args, prompt);
        assert_eq!(run.code, 1, "{args:?}");
        run.err
    };
    assert_eq!(
        error_of(&["--clear", "old", "model opus"], "go"),
        "kamaji: fake: no model action"
    );
    assert!(error_of(&["--clear"], "go").contains("--clear needs a title"));
    assert!(error_of(&["--clear", "old"], "").contains("needs a prompt on stdin or an action"));
    pane.write("harness", "other\n");
    assert_eq!(error_of(&[], "go"), "kamaji: no integration for harness 'other'");
    pane.write("harness", "");
    assert_eq!(error_of(&[], "go"), format!("kamaji: no agent in pane {PANE}"));
    assert_eq!(pane.calls(), [""; 0]);
    assert_eq!(pane.saved_requests(), 0);
}

#[test]
fn saves_the_prompt_when_the_turn_does_not_end() {
    let mut pane = Pane::new();
    pane.w.env.set_env("KAMAJI_TURN_SECONDS", "1");
    assert_eq!(pane.submit(&["rename x"], "line 1\n\nline 2").code, 0);
    let line = pane.wait_for_failure();
    let error = line["error"].as_str().unwrap();
    assert!(error.contains("did not end its turn"), "{error}");
    let file = line["prompt_file"].as_str().unwrap();
    assert_eq!(std::fs::read_to_string(file).unwrap(), "line 1\n\nline 2\n");
    assert_eq!(pane.prompts(), [""; 0]);
    assert_eq!(pane.saved_requests(), 0);
}

#[test]
fn reports_an_error_of_the_terminal() {
    let pane = Pane::new();
    pane.write("idle", "");
    pane.write("broken", "");
    assert_eq!(pane.submit(&["rename x"], "").code, 0);
    let line = pane.wait_for_failure();
    assert_eq!(line["error"], "the pane is gone");
    assert_eq!(line["pane"], PANE);
    assert!(line["prompt_file"].is_null());
}

#[test]
fn runs_in_the_multiplexer_of_the_client() {
    let mut pane = Pane::new();
    pane.w.env.set_env("HERDR_ENV", "1");
    pane.w.env.set_env("HERDR_SOCKET_PATH", "/daemon.sock");
    pane.w.env.set_env("HERDR_PANE_ID", "w9:p9");
    // This client starts the daemon, with its variables.
    pane.w.watch(&[]);
    assert!(pane.w.daemon_pid().is_some());
    pane.w.env.remove_env("HERDR_ENV");
    pane.w.env.remove_env("HERDR_SOCKET_PATH");
    pane.w.env.set_env("REX_SESSION", "s1");
    pane.write("idle", "");
    assert_eq!(pane.submit(&[], "go").code, 0);
    pane.wait_for_prompts(1);
    let multiplexer = std::fs::read_to_string(pane.path("multiplexer")).unwrap();
    assert_eq!(multiplexer, "   s1\n");
}

#[test]
fn continues_after_a_restart_of_the_daemon() {
    let pane = Pane::new();
    let copy = pane.w.env.dir.join("bin/kamaji");
    std::fs::copy(support::kamaji_binary(), &copy).unwrap();
    let command = pane.command(&copy, &["rename x"], "line 1\nline 2");
    assert_eq!(pane.w.run(command).code, 0);
    assert!(wait_for(10, || pane.calls().len() == 1));

    // The rename gives the program a new inode, as build.sh does.
    let new = copy.with_extension("new");
    std::fs::copy(&copy, &new).unwrap();
    std::fs::rename(&new, &copy).unwrap();
    assert!(wait_for(10, || pane.w.log_count("daemon start") == 2 && pane.calls().len() == 2));
    pane.write("idle", "");

    assert_eq!(pane.wait_for_prompts(2), ["/rename x", "line 1|line 2"]);
    assert!(wait_for(10, || pane.saved_requests() == 0));
    assert_eq!(pane.prompts().len(), 2);
}

#[test]
fn continues_after_a_stop_of_the_daemon() {
    let pane = Pane::new();
    assert_eq!(pane.submit(&[], "go").code, 0);
    assert!(wait_for(10, || pane.calls().len() == 1));
    pane.w.stop_daemon();
    assert_eq!(pane.saved_requests(), 1);
    pane.write("idle", "");
    pane.w.watch(&[]);
    assert_eq!(pane.wait_for_prompts(1), ["go"]);
}
