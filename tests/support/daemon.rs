//! A client of the test starts the daemon, and the end of the test stops it.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{Run, TestEnv};

/// A client that hangs fails its test after this limit.
pub const CLIENT_SECONDS: u64 = 15;

static NEXT_OUTPUT: AtomicUsize = AtomicUsize::new(0);

/// One test daemon at a time, because parallel daemons slow the 1-second forge rounds that the
/// checks wait for.
static SERIAL: Mutex<()> = Mutex::new(());

pub struct Kamaji {
    pub env: TestEnv,
    pub session: Child,
    pub events: PathBuf,
    pub kamaji: PathBuf,
    fake_forge: bool,
    _serial: MutexGuard<'static, ()>,
}

pub fn ev(kind: &str, number: u64) -> String {
    format!(
        r#"{{"kind":"{kind}","number":{number},"title":"Add foo","url":"u","actor":"anna","detail":"d","branch":"b"}}"#
    )
}

/// The daemon adds `key` and `role` as the first fields, and `row` as the last field.
pub fn norow(text: &str) -> String {
    text.lines()
        .map(|line| {
            let event = line.strip_prefix(r#"{"key":"#).and_then(|rest| {
                rest.find(r#","kind":"#)
                    .map(|start| format!("{{{}", &rest[start + 1..]))
            });
            let line = event.unwrap_or_else(|| line.to_string());
            match line.rfind(r#","row":"#) {
                Some(start) if line.ends_with('}') => format!("{}}}", &line[..start]),
                _ => line,
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Sorts the keys, to compare a value of `debug state` with an expected text.
pub fn norm(text: &str) -> String {
    serde_json::from_str::<Value>(text).unwrap().to_string()
}

pub fn alive(pid: u32) -> bool {
    unsafe { libc::kill(pid as i32, 0) == 0 }
}

pub fn is_daemon(pid: Option<u32>) -> bool {
    let Some(pid) = pid else { return false };
    let output = Command::new("ps")
        .args(["-o", "command=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout).contains("kamaji daemon")
}

pub fn wait_for(seconds: u64, mut condition: impl FnMut() -> bool) -> bool {
    for _ in 0..seconds * 20 {
        if condition() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

pub fn sleep(seconds: u64) {
    std::thread::sleep(Duration::from_secs(seconds));
}

pub fn session() -> Child {
    Command::new("sleep").arg("600").spawn().unwrap()
}

pub fn end(mut child: Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// A command that does not stop in time is killed and gets exit code 124, as with `timeout`.
pub fn run_limited(mut command: Command, folder: &Path, seconds: u64) -> Run {
    let number = NEXT_OUTPUT.fetch_add(1, Ordering::SeqCst);
    let (out_path, err_path) = (
        folder.join(format!("run-{number}.out")),
        folder.join(format!("run-{number}.err")),
    );
    let mut child = command
        .stdout(std::fs::File::create(&out_path).unwrap())
        .stderr(std::fs::File::create(&err_path).unwrap())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let code = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status.code().unwrap_or(-1);
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            break 124;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let text = |path: &Path| {
        std::fs::read_to_string(path)
            .unwrap_or_default()
            .trim_end_matches('\n')
            .to_string()
    };
    Run {
        out: text(&out_path),
        err: text(&err_path),
        code,
    }
}

pub struct Background(JoinHandle<Run>);

impl Background {
    pub fn wait(self, seconds: u64) -> Option<Run> {
        if wait_for(seconds, || self.0.is_finished()) {
            self.0.join().ok()
        } else {
            None
        }
    }

    pub fn running(&self) -> bool {
        !self.0.is_finished()
    }

    pub fn code(self) -> String {
        self.wait(10).map_or(String::new(), |run| run.code.to_string())
    }
}

impl Kamaji {
    pub fn new() -> Kamaji {
        // A failed test leaves the lock poisoned: the next test can still run.
        let serial = SERIAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut env = TestEnv::new();
        // A short wait after each forge round, with no backoff.
        env.set_env("KAMAJI_MANAGED_SECONDS", "1");
        let events = env.dir.join("events");
        std::fs::create_dir_all(&events).unwrap();
        let herdr = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >>\"{}\"\nexit 0\n",
            env.dir.join("herdr.log").display()
        );
        super::executable(&env.dir.join("bin/herdr"), &herdr);
        std::fs::create_dir_all(env.dir.join("workspaces")).unwrap();
        let kamaji = env.state.join("kamaji");
        Kamaji {
            session: session(),
            events,
            kamaji,
            env,
            fake_forge: true,
            _serial: serial,
        }
    }

    /// The managed loops use the real waits: 120 s after a forge round.
    pub fn with_real_wait() -> Kamaji {
        let mut kamaji = Kamaji::new();
        kamaji.env.remove_env("KAMAJI_MANAGED_SECONDS");
        kamaji
    }

    pub fn with_real_forges() -> Kamaji {
        let mut kamaji = Kamaji::new();
        kamaji.fake_forge = false;
        kamaji
    }

    pub fn session_pid(&self) -> u32 {
        self.session.id()
    }

    pub fn session_id(&self) -> String {
        format!("session-{}", self.session_pid())
    }

    pub fn command(&self) -> Command {
        self.command_of(super::kamaji_binary())
    }

    pub fn command_of(&self, program: &Path) -> Command {
        let mut command = self.env.command_of(program);
        for name in ["KAMAJI_FAKE_FORGE", "KAMAJI_IDLE_SECONDS", "KAMAJI_FORGE_SAVE"] {
            command.env_remove(name);
        }
        if self.fake_forge {
            command.env("KAMAJI_FAKE_FORGE", &self.events);
        }
        command
            .env("KAMAJI_TICK", "0.2")
            .env("WATCH_CLIENT_TICK", "1")
            .env("KAMAJI_FAKE_WORKSPACES", self.workspaces())
            .env("KAMAJI_ROOT", self.root());
        command
    }

    pub fn workspaces(&self) -> PathBuf {
        self.env.dir.join("workspaces")
    }

    pub fn root(&self) -> PathBuf {
        self.env.dir.join("root")
    }

    pub fn watch_command(&self, args: &[&str]) -> Command {
        let mut command = self.command();
        command.args(["watch", "--session", &self.session_id()]).args(args);
        command
    }

    pub fn wait_command(&self) -> Command {
        let mut command = self.command();
        let pid = self.session_pid().to_string();
        command.args(["wait", "--session", &self.session_id(), "--harness-pid", &pid]);
        command
    }

    pub fn wait(&self) -> Run {
        self.run(self.wait_command())
    }

    /// The `watch` must exit 0. Returns the `wait` run.
    pub fn watch_wait(&self, args: &[&str]) -> Run {
        let watch = self.watch(args);
        assert_eq!(watch.code, 0, "watch {args:?}: {}", watch.err);
        self.wait()
    }

    /// The same command with the values of `--session` and `--harness-pid` of a different session.
    pub fn as_session(&self, command: Command, id: &str, pid: u32) -> Command {
        let mut changed = Command::new(command.get_program());
        let mut args = command.get_args();
        while let Some(arg) = args.next() {
            changed.arg(arg);
            match arg.to_str() {
                Some("--session") => {
                    args.next();
                    changed.arg(id);
                }
                Some("--harness-pid") => {
                    args.next();
                    changed.arg(pid.to_string());
                }
                _ => {}
            }
        }
        for (key, value) in command.get_envs() {
            match value {
                Some(value) => changed.env(key, value),
                None => changed.env_remove(key),
            };
        }
        if let Some(folder) = command.get_current_dir() {
            changed.current_dir(folder);
        }
        changed.stdin(std::process::Stdio::null());
        changed
    }

    pub fn unwatch(&self, args: &[&str]) -> Run {
        let mut command = self.command();
        command.args(["unwatch", "--session", &self.session_id()]).args(args);
        self.run(command)
    }

    pub fn waiting(&self, id: &str) -> bool {
        !self.state()["waiters"][id].is_null()
    }

    pub fn run(&self, command: Command) -> Run {
        run_limited(command, &self.env.dir, CLIENT_SECONDS)
    }

    pub fn watch(&self, args: &[&str]) -> Run {
        self.run(self.watch_command(args))
    }

    pub fn client(&self, args: &[&str]) -> Run {
        let mut command = self.command();
        command.args(args);
        self.run(command)
    }

    pub fn client_in(&self, folder: &Path, args: &[&str]) -> Run {
        let mut command = self.command();
        command.current_dir(folder).args(args);
        self.run(command)
    }

    pub fn worktree_state(&self, path: &Path) -> Value {
        let file = self.kamaji.join(format!("worktrees/{}.json", super::hash12(path)));
        match file.exists() {
            true => super::read_json(&file),
            false => Value::Null,
        }
    }

    pub fn report(&self, json: &str, flags: &[&str]) -> Run {
        let input = self.env.dir.join("report.json");
        std::fs::write(&input, json).unwrap();
        let mut command = self.command();
        command
            .arg("report")
            .args(flags)
            .stdin(std::fs::File::open(&input).unwrap());
        let run = self.run(command);
        let out = [run.out.as_str(), run.err.as_str()]
            .into_iter()
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        Run {
            out,
            err: String::new(),
            code: run.code,
        }
    }

    pub fn start(&self, command: Command) -> Background {
        let folder = self.env.dir.clone();
        Background(std::thread::spawn(move || {
            run_limited(command, &folder, CLIENT_SECONDS)
        }))
    }

    pub fn events(&self, key: &str, lines: &[String]) {
        let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
        let path = self.events.join(format!("{key}.jsonl"));
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        std::io::Write::write_all(&mut file, text.as_bytes()).unwrap();
    }

    /// `suffix` is `exit`, `err`, `state`, or `sleep`.
    pub fn fake(&self, key: &str, suffix: &str, text: &str) {
        std::fs::write(self.events.join(format!("{key}.{suffix}")), text).unwrap();
    }

    /// `reason` is the host, or another reason, as in the texts of the daemon.
    pub fn no_forge(&self, reason: &str) {
        std::fs::write(self.events.join("no-forge"), reason).unwrap();
    }

    pub fn args(&self) -> String {
        std::fs::read_to_string(self.events.join("args")).unwrap_or_default()
    }

    pub fn clear_args(&self) {
        std::fs::write(self.events.join("args"), "").unwrap();
    }

    /// A state file that a test writes before the daemon starts needs the format file of the
    /// state folder: with no format file, the daemon deletes the state.
    pub fn write_state(&self, path: &str, text: &str) {
        let file = self.kamaji.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(self.kamaji.join("format"), "6\n").unwrap();
        std::fs::write(file, text).unwrap();
    }

    pub fn log(&self) -> String {
        std::fs::read_to_string(self.kamaji.join("kamaji.log")).unwrap_or_default()
    }

    pub fn log_count(&self, text: &str) -> usize {
        self.log().lines().filter(|line| line.contains(text)).count()
    }

    /// A local round that runs during the call counts. To see the effect of an action, ask for 2.
    pub fn local_rounds(&self, count: usize) {
        self.rounds("local round end", count);
    }

    /// Only for a loop that runs a forge round each second: a loop with a long interval does not
    /// end a forge round.
    pub fn managed_rounds(&self, count: usize) {
        self.rounds("round done:", count);
    }

    fn rounds(&self, line: &str, count: usize) {
        let target = self.log_count(line) + count;
        let done = wait_for(5 + 2 * count as u64, || self.log_count(line) >= target);
        assert!(done, "no {count} more lines `{line}`: {}", self.log());
    }

    pub fn daemon_pid(&self) -> Option<u32> {
        std::fs::read_to_string(self.kamaji.join("daemon.pid"))
            .ok()?
            .trim()
            .parse()
            .ok()
    }

    /// The state on disk when no daemon runs.
    pub fn state(&self) -> Value {
        let run = self.client(&["debug", "state"]);
        serde_json::from_str(&run.out).unwrap_or(Value::Null)
    }

    pub fn watch_of(&self, key: &str) -> Value {
        self.state()["watches"][key].clone()
    }

    pub fn has_watch(&self, key: &str) -> bool {
        !self.watch_of(key).is_null()
    }

    pub fn watch_gone(&self, key: &str) -> &'static str {
        if self.has_watch(key) { "no" } else { "yes" }
    }

    pub fn inbox_of(&self, key: &str) -> String {
        let inbox = self.state()["inbox"][key].clone();
        let events = inbox.as_array().cloned().unwrap_or_default();
        events
            .into_iter()
            .map(|mut event| {
                event.as_object_mut().map(|event| event.remove("row"));
                event.to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn has_error(&self, key: &str) -> bool {
        self.state()["errors"][key]
            .as_str()
            .is_some_and(|text| !text.is_empty())
    }

    pub fn items_of(&self, key: &str) -> Value {
        self.state()["items"][key].clone()
    }

    pub fn rounds_of(&self, key: &str) -> u64 {
        self.state()["rounds"][key].as_u64().unwrap_or(0)
    }

    pub fn author_key(&self) -> String {
        format!("app-{}", self.env.worktree_hash())
    }

    pub fn herdr_called(&self) -> bool {
        self.env.dir.join("herdr.log").exists()
    }

    pub fn log_last(&self) -> Value {
        let text = std::fs::read_to_string(self.kamaji.join("events.jsonl")).unwrap_or_default();
        text.lines()
            .last()
            .map_or(Value::Null, |line| serde_json::from_str(line).unwrap())
    }

    /// It keeps the daemon up until the end of the test.
    pub fn follower(&self, folder: &Path) -> Child {
        let mut command = self.command();
        command.current_dir(folder).arg("follow");
        let (child, output) = self.spawn_logged(command, "follow.out");
        wait_for(10, || std::fs::metadata(&output).is_ok_and(|meta| meta.len() > 0));
        child
    }

    pub fn spawn_logged(&self, mut command: Command, name: &str) -> (Child, PathBuf) {
        let path = self.env.dir.join(name);
        let file = std::fs::File::create(&path).unwrap();
        let child = command.stdout(file.try_clone().unwrap()).stderr(file).spawn().unwrap();
        (child, path)
    }

    pub fn stop_daemon(&self) {
        let pid = self.daemon_pid();
        if is_daemon(pid) {
            let pid = pid.unwrap();
            unsafe { libc::kill(pid as i32, libc::SIGTERM) };
            // A client that started the daemon keeps it as a zombie, which `alive` still sees.
            wait_for(10, || !is_daemon(Some(pid)));
        }
    }
}

impl Drop for Kamaji {
    fn drop(&mut self) {
        self.stop_daemon();
        let _ = self.session.kill();
        let _ = self.session.wait();
    }
}

/// The `kamaji attach` client of an integration.
pub struct Attached {
    pub child: Child,
    harness_pid: u32,
    stdin: ChildStdin,
    pub lines: Receiver<Value>,
}

impl Attached {
    pub fn new(w: &Kamaji, harness_pid: u32) -> Attached {
        Attached::of(w, w.command(), harness_pid)
    }

    /// `command` runs the `kamaji` program, and starts the daemon if none runs.
    pub fn of(w: &Kamaji, mut command: Command, harness_pid: u32) -> Attached {
        let mut child = command
            .args(["attach", "--harness-pid", &harness_pid.to_string()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let (sender, lines) = channel();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        std::thread::spawn(move || {
            for line in stdout.lines().map_while(Result::ok) {
                let _ = sender.send(serde_json::from_str(&line).unwrap());
            }
        });
        let attached = || {
            let pids = w.state()["attached"].as_array().cloned();
            pids.unwrap_or_default().contains(&json!(harness_pid))
        };
        assert!(wait_for(10, attached));
        Attached {
            stdin: child.stdin.take().unwrap(),
            harness_pid,
            child,
            lines,
        }
    }

    /// The id and the text of the next line.
    pub fn next(&self) -> (String, String) {
        let line = self.lines.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(line["type"], "submit");
        let field = |name: &str| line[name].as_str().unwrap().to_string();
        (field("id"), field("text"))
    }

    pub fn answer(&mut self, id: &str, mut result: Value) {
        result["type"] = json!("submitted");
        result["id"] = json!(id);
        writeln!(self.stdin, "{result}").unwrap();
    }

    pub fn send_waits(&mut self, w: &Kamaji, waits: bool) {
        writeln!(self.stdin, "{}", json!({"type": "waits", "waits": waits})).unwrap();
        let waiting = || {
            let pids = w.state()["waiting_agents"].as_array().cloned();
            pids.unwrap_or_default().contains(&json!(self.harness_pid))
        };
        assert!(wait_for(10, || waiting() == waits));
    }

    /// Answers the next text with `ok`, and returns it.
    pub fn run_next(&mut self) -> String {
        let (id, text) = self.next();
        self.answer(&id, json!({"result": "ok"}));
        text
    }
}

impl Drop for Attached {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
