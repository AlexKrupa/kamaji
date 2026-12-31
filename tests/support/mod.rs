#![allow(dead_code)]

pub mod cable;
pub mod daemon;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};

pub const URL: &str = "https://gitlab.example.com/group/sub/app/-/merge_requests";
pub const PIPELINES: &str = "https://gitlab.example.com/group/sub/app/-/pipelines";

/// The agent of each built-in route, as in the user file of `docs/config.md`.
pub const ROUTES: &str = r#"[routes.review]
skill = "review-pr"
args = "{url}"

[routes.bump]
skill = "bump"
args = "{url}"

[routes.debug]
prompt = """Run `kamaji kind problem` first.

Find why the trunk CI run {url} fails, and fix it.

Findings of a first triage:
{note}"""
"#;

pub const WORKFLOW: &str = include_str!("workflow.toml");

const FAKE_GLAB: &str = r##"#!/bin/sh
# One write for each line: calls in parallel append to one log, and printf writes a long line in
# parts.
perl -e 'syswrite STDOUT, "@ARGV\n"' -- "$@" >>"$MOCK_LOG"
if [ "$1" = auth ]; then [ -z "${MOCK_NOAUTH:-}" ] && exit; echo "$MOCK_NOAUTH" >&2; exit 1; fi
if [ "$1" = config ]; then cat "$MOCK_DIR/token" 2>/dev/null; exit 0; fi
[ "$1" = api ] || { echo "unexpected glab call: $*" >&2; exit 2; }
if [ -n "${MOCK_FAIL:-}" ]; then
  case "$2" in $MOCK_FAIL)
    n=$(($(cat "$MOCK_DIR/fails" 2>/dev/null || echo 0) + 1))
    echo "$n" >"$MOCK_DIR/fails"
    if [ "$n" -le "${MOCK_FAIL_TIMES:-$n}" ]; then echo "$MOCK_FAIL_MSG" >&2; exit 1; fi ;;
  esac
fi
if [ "$2" = graphql ]; then
  op=; iids='[]'
  for a; do
    case $a in
      query=query\ *) op=${a#query=query }; op=${op%%[!A-Za-z0-9_]*} ;;
      iids=*) iids=${a#iids=} ;;
    esac
  done
  f="$MOCK_DIR/gql_$op.json"
  if [ ! -f "$f" ]; then
    case "$op" in
      Summary)
        watched=$(printf '%s' "$iids" | jq -r '.[]' | while read -r iid; do
          cat "$MOCK_DIR/gql_$iid.json" 2>/dev/null; done | jq -s -c .)
        opened=$(cat "$MOCK_DIR/gql_opened.json" 2>/dev/null || echo '[]')
        jq -n -c --argjson watched "$watched" --argjson opened "$opened" \
          '{data: {currentUser: {username: "me"},
            project: {watched: {nodes: $watched}, opened: {nodes: $opened}}}}' ;;
      *) echo '{"data": {}}' ;;
    esac
    exit
  fi
  cat "$f"
  # Like glab: a response with errors also goes to stderr, and the exit code is 1.
  msg=$(jq -r '[.errors[]?.message] | join("; ")' "$f")
  if [ -n "$msg" ]; then echo "glab: $msg" >&2; exit 1; fi
  exit
fi
iid=$(echo "$2" | cut -d/ -f4 | cut -d'?' -f1)
case "$2" in
  projects/*/jobs/*/trace)
    cat "$MOCK_DIR/trace_$iid" 2>/dev/null || { echo "glab: 404 Not Found (HTTP 404)" >&2; exit 1; }
    exit ;;
  user) f=user ;;
  projects/group%2Fsub%2Fapp) f=project ;;
  todos\?*) f=todos ;;
  users/1/events\?*) f=events ;;
  projects/7/merge_requests\?author_username=*) f=own ;;
  projects/7/merge_requests\?*) f=commented ;;
  projects/*/merge_requests/*/notes/*/award_emoji\?*) f=award_note_$(echo "$2" | cut -d/ -f6) ;;
  projects/*/merge_requests/*/award_emoji\?*) f=award_pr_$iid ;;
  projects/group%2Fsub%2Fapp/merge_requests\?source_branch=*) f=lookup ;;
  projects/group%2Fsub%2Fapp/merge_requests/*/discussions\?*) f=discussions_$iid ;;
  projects/group%2Fsub%2Fapp/merge_requests/*) f=pr_$iid ;;
  projects/7/merge_requests/*/approvals) f=approvals_$iid ;;
  projects/7/merge_requests/*/notes\?*) f=notes_$iid ;;
  projects/*/repository/commits/*/merge_requests) f=commit_mrs ;;
  projects/*/pipelines/*/jobs\?*) f=jobs_$(echo "$2" | cut -d/ -f4) ;;
  projects/7/pipelines\?*) f=pipelines ;;
  projects/*/pipelines/*) f=pipeline_$iid ;;
  projects/*/jobs/*/retry) f=retry_$iid ;;
  projects/*/jobs/*) f=job_$iid ;;
  projects/7/merge_requests/*) f=pr_$iid ;;
  *) echo "unexpected glab api path: $2" >&2; exit 2 ;;
esac
if [ -f "$MOCK_DIR/$f.json" ]; then
  cat "$MOCK_DIR/$f.json"
  case " $* " in *" --paginate "*) cat "$MOCK_DIR/${f}_p"[0-9].json 2>/dev/null || true ;; esac
  exit
fi
case "$f" in
  pr_*) echo '{}' ;;
  approvals_*) echo '{"approved_by": []}' ;;
  *) echo '[]' ;;
esac
"##;

const FAKE_GH: &str = include_str!("fake-gh");

/// `pmset` output for full wake with the network up.
const FAKE_PMSET: &str = "#!/bin/sh\necho \"Current System Capabilities are: CPU Graphics Audio Network\"\n";
const FAKE_NC: &str = "#!/bin/sh\nexit 0\n";

/// The sample daemon puts the same file on its PATH.
const FAKE_SPICE: &str = include_str!("../../sample/bin/git-spice");

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// The `kamaji` binary of this test process: a hard link to the build. A daemon restarts when its
/// binary gets a new inode, and a cargo build of another session replaces the file in `target/`
/// during the tests.
pub fn kamaji_binary() -> &'static Path {
    static BINARY: OnceLock<PathBuf> = OnceLock::new();
    BINARY.get_or_init(|| {
        let binary = binary_folder().join("kamaji");
        let _ = std::fs::remove_dir_all(binary_folder());
        std::fs::create_dir_all(binary_folder()).unwrap();
        std::fs::hard_link(env!("CARGO_BIN_EXE_kamaji"), &binary).unwrap();
        // SAFETY: the handler is a function with no arguments, and it does not unwind.
        unsafe { libc::atexit(remove_binary_folder) };
        binary
    })
}

/// In `target/`, because a hard link stays in one file system.
fn binary_folder() -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("kamaji-test-{}", std::process::id()))
}

extern "C" fn remove_binary_folder() {
    let _ = std::fs::remove_dir_all(binary_folder());
}

pub struct TestEnv {
    pub dir: PathBuf,
    pub state: PathBuf,
    pub repo: PathBuf,
    pub mock: PathBuf,
    env: Vec<(String, String)>,
}

/// The trailing newlines are gone, as in `$(...)` of the shell.
pub struct Run {
    pub out: String,
    pub err: String,
    pub code: i32,
}

impl Run {
    pub fn of(output: Output) -> Run {
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim_end_matches('\n').to_string();
        Run {
            out: text(&output.stdout),
            err: text(&output.stderr),
            code: output.status.code().unwrap_or(-1),
        }
    }
}

pub fn executable(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

impl TestEnv {
    pub fn new() -> TestEnv {
        let number = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("kamaji-test-{}-{number}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // The forge sees the worktree top that git gives: the path with no symlinks.
        let dir = dir.canonicalize().unwrap();
        for name in ["bin", "mock", "state"] {
            std::fs::create_dir_all(dir.join(name)).unwrap();
        }
        executable(&dir.join("bin/glab"), FAKE_GLAB);
        executable(&dir.join("bin/gh"), FAKE_GH);
        executable(&dir.join("bin/pmset"), FAKE_PMSET);
        executable(&dir.join("bin/nc"), FAKE_NC);
        executable(&dir.join("bin/git-spice"), FAKE_SPICE);
        std::fs::write(
            dir.join("gitconfig"),
            "[init]\n\tdefaultBranch = main\n[user]\n\tname = T\n\temail = t@example.com\n[maintenance]\n\tauto = false\n",
        )
        .unwrap();
        let env = TestEnv {
            state: dir.join("state"),
            repo: dir.join("app"),
            mock: dir.join("mock"),
            dir,
            env: vec![("KAMAJI_FORGE_SAVE".to_string(), "1".to_string())],
        };
        env.git_repo(&env.repo, "https://gitlab.example.com/group/sub/app.git");
        env.write_config("");
        env.fixture("user", r#"{"id": 1, "username": "me"}"#);
        env.fixture("project", r#"{"id": 7, "default_branch": "dev/x"}"#);
        env
    }

    /// The repo has a GitHub remote.
    pub fn github() -> TestEnv {
        let test = TestEnv::new();
        let url = "https://github.com/me/app.git";
        test.git(&test.repo, &["remote", "set-url", "origin", url]);
        test.set_github_owner("me");
        test
    }

    /// The owner that GitHub gives for the repo. After a transfer, it is not the one of the remote.
    pub fn set_github_owner(&self, owner: &str) {
        self.gh_answer("repos_me_app.json", &json!({"owner": {"login": owner}}).to_string());
    }

    /// An answer of the fake `gh`.
    pub fn gh_answer(&self, name: &str, text: &str) {
        let path = self.mock.join("gh").join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// Writes the user file: the routes of `ROUTES`, the workflow of `WORKFLOW`, then `text`.
    pub fn write_config(&self, text: &str) {
        self.write_config_without_workflow(&format!("{WORKFLOW}\n{text}"));
    }

    pub fn write_config_without_workflow(&self, text: &str) {
        std::fs::write(self.dir.join("config.toml"), format!("{ROUTES}\n{text}")).unwrap();
    }

    pub fn write_artifact(&self, name: &str, text: &str) -> String {
        let path = self.artifact_path(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path.to_str().unwrap().to_string()
    }

    pub fn artifact_path(&self, name: &str) -> PathBuf {
        self.dir.join("home/.ai/app").join(name)
    }

    pub fn git_repo(&self, folder: &Path, origin: &str) {
        for args in [
            vec!["init", "-q", folder.to_str().unwrap()],
            vec!["-C", folder.to_str().unwrap(), "remote", "add", "origin", origin],
        ] {
            let status = Command::new("git")
                .args(args)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", self.dir.join("gitconfig"))
                .status()
                .unwrap();
            assert!(status.success());
        }
    }

    pub fn git(&self, folder: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .arg("-C")
            .arg(folder)
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.dir.join("gitconfig"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim_end().to_string()
    }

    pub fn commit(&self, folder: &Path, message: &str) {
        self.git(folder, &["commit", "-q", "--allow-empty", "-m", message]);
    }

    /// The output of the fake git-spice in all worktrees of the repo of `worktree`.
    pub fn fake_spice(&self, worktree: &Path, lines: &str) {
        let common = self.git(worktree, &["rev-parse", "--path-format=absolute", "--git-common-dir"]);
        let name = format!("spice-{}.jsonl", hash12(&Path::new(&common).canonicalize().unwrap()));
        std::fs::write(self.mock.join(name), lines).unwrap();
    }

    pub fn fixture(&self, name: &str, json: &str) {
        std::fs::write(self.mock.join(format!("{name}.json")), format!("{json}\n")).unwrap();
    }

    pub fn set_env(&mut self, name: &str, value: &str) {
        self.remove_env(name);
        self.env.push((name.to_string(), value.to_string()));
    }

    pub fn remove_env(&mut self, name: &str) {
        self.env.retain(|(key, _)| key != name);
    }

    pub fn command(&self) -> Command {
        self.command_of(kamaji_binary())
    }

    pub fn command_of(&self, program: &Path) -> Command {
        let mut command = Command::new(program);
        let path = format!(
            "{}:{}",
            self.dir.join("bin").display(),
            std::env::var("PATH").unwrap_or_default()
        );
        command
            .current_dir(&self.repo)
            .stdin(Stdio::null())
            .env("PATH", path)
            .env("HOME", self.dir.join("home"))
            .env("XDG_STATE_HOME", &self.state)
            .env("KAMAJI_FAKE_USER_CONFIG", self.dir.join("config.toml"))
            .env("MOCK_LOG", self.dir.join("calls.log"))
            .env("MOCK_DIR", &self.mock)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.dir.join("gitconfig"));
        // The tests must never reach the real herdr, and the variables of the test process do
        // not go to the child.
        for name in [
            "CLAUDE_CODE_SESSION_ID",
            "HERDR_ENV",
            "HERDR_WORKSPACE_ID",
            "HERDR_PANE_ID",
            "HERDR_SOCKET_PATH",
            "KAMAJI_PR_CACHE",
            "KAMAJI_ROOT",
            "MOCK_FAIL",
            "MOCK_FAIL_MSG",
            "MOCK_FAIL_TIMES",
            "MOCK_NOAUTH",
        ] {
            command.env_remove(name);
        }
        for (name, value) in &self.env {
            command.env(name, value);
        }
        command
    }

    pub fn run_check(&self, args: &[&str]) -> Output {
        self.command().arg("check").args(args).output().unwrap()
    }

    pub fn run(&self, args: &[&str]) -> Run {
        Run::of(self.run_check(args))
    }

    pub fn run_in(&self, folder: &Path, args: &[&str]) -> Run {
        Run::of(
            self.command()
                .current_dir(folder)
                .arg("check")
                .args(args)
                .output()
                .unwrap(),
        )
    }

    pub fn calls(&self) -> String {
        std::fs::read_to_string(self.dir.join("calls.log")).unwrap_or_default()
    }

    pub fn clear_calls(&self) {
        std::fs::write(self.dir.join("calls.log"), "").unwrap();
    }

    pub fn calls_with(&self, prefix: &str) -> String {
        self.calls()
            .lines()
            .filter(|line| line.starts_with(prefix))
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn worktree_hash(&self) -> String {
        hash12(&self.repo)
    }

    pub fn forge_state(&self, key: &str) -> PathBuf {
        self.state.join(format!("kamaji/forge/{key}.json"))
    }

    pub fn write_forge_state(&self, key: &str, json: &str) {
        let path = self.forge_state(key);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, format!("{json}\n")).unwrap();
    }
}

impl Drop for TestEnv {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Runs an agent command. Its log files go to the folder of the test.
pub fn kamaji(env: &TestEnv, args: &[&str]) -> Run {
    Run::of(env.command().env("TMPDIR", &env.dir).args(args).output().unwrap())
}

/// A real answer of GitHub for a PR, without the data of other people: one value for each query.
pub fn github_pr(name: &str) -> Value {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/github");
    read_json(&folder.join(format!("{name}.json")))
}

/// As in the state file names.
pub fn hash12(path: &Path) -> String {
    let mut child = Command::new("shasum")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    std::io::Write::write_all(child.stdin.as_mut().unwrap(), path.to_str().unwrap().as_bytes()).unwrap();
    let output = child.wait_with_output().unwrap();
    String::from_utf8_lossy(&output.stdout)[..12].to_string()
}

/// A scenario runs once, and each of its checks is one test.
#[derive(Default)]
pub struct Checks(Vec<(String, String, String)>);

impl Checks {
    pub fn check(&mut self, name: &str, expected: impl ToString, actual: impl ToString) {
        self.0
            .push((name.to_string(), expected.to_string(), actual.to_string()));
    }

    pub fn assert(&self, name: &str) {
        let (_, expected, actual) = self
            .0
            .iter()
            .find(|(check, ..)| check == name)
            .unwrap_or_else(|| panic!("no check named {name:?}"));
        assert_eq!(actual, expected, "{name}");
    }
}

pub fn raw(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

pub fn each(out: &str, key: &str) -> String {
    out.lines()
        .map(|line| raw(&serde_json::from_str::<Value>(line).unwrap()[key]))
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn read_json(path: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

pub fn field(path: &Path, key: &str) -> String {
    read_json(path)[key].to_string()
}

pub fn yes_no(path: &Path) -> &'static str {
    if path.exists() { "yes" } else { "no" }
}

/// The pending to-do items of the hub, from REST-shaped values. A `null` target gives a `null`
/// `targetEntity`.
pub fn todos(env: &TestEnv, todos: &[Value]) {
    let nodes: Vec<Value> = todos
        .iter()
        .map(|todo| {
            let target = &todo["target"];
            let entity = match target.is_null() {
                true => Value::Null,
                false => json!({"iid": target["iid"].to_string(), "title": target["title"],
                    "sourceBranch": target["source_branch"], "draft": target["draft"].as_bool().unwrap_or(false),
                    "author": target["author"]}),
            };
            json!({"id": format!("gid://gitlab/Todo/{}", todo["id"]), "action": todo["action_name"],
                "targetUrl": todo["target_url"], "author": todo["author"], "targetEntity": entity})
        })
        .collect();
    let body = json!({"data": {"currentUser": {"todos": {"nodes": nodes},
        "reviewRequestedMergeRequests": {"nodes": []}}}});
    env.fixture("gql_HubTodos", &body.to_string());
}

/// The MR lists of the hub, from REST-shaped values: `items` for the commented MRs and the items
/// of the hub, and `own` for the open MRs of the user. The counts are 0 unless a value has
/// `user_notes_count` or `resolved_discussions_count`.
pub fn hub_mrs(env: &TestEnv, items: &[Value], own: &[u64]) {
    let items: Vec<Value> = items
        .iter()
        .map(|pr| {
            json!({"iid": pr["iid"].to_string(), "title": pr["title"], "state": pr["state"],
                "updatedAt": pr["updated_at"], "sourceBranch": pr["source_branch"], "webUrl": pr["web_url"],
                "author": pr["author"], "labels": {"nodes": []}, "mergedAt": pr["merged_at"],
                "closedAt": pr["closed_at"],
                "userNotesCount": pr["user_notes_count"].as_u64().unwrap_or(0),
                "resolvedDiscussionsCount": pr["resolved_discussions_count"].as_u64().unwrap_or(0)})
        })
        .collect();
    let own: Vec<Value> = own.iter().map(|iid| json!({"iid": iid.to_string()})).collect();
    let body = json!({"data": {"project": {"items": {"nodes": items}, "own": {"nodes": own}}}});
    env.fixture("gql_HubMrs", &body.to_string());
}

pub fn counted(mut pr: Value, notes: u64, resolved: u64) -> Value {
    pr["user_notes_count"] = json!(notes);
    pr["resolved_discussions_count"] = json!(resolved);
    pr
}

pub fn gql_calls(env: &TestEnv, op: &str) -> Vec<String> {
    let mut records: Vec<String> = Vec::new();
    for line in env.calls().lines() {
        match (
            line.starts_with("api ") || line.starts_with("auth "),
            records.last_mut(),
        ) {
            (false, Some(last)) => {
                last.push('\n');
                last.push_str(line);
            }
            _ => records.push(line.to_string()),
        }
    }
    let markers = [format!("query=query {op}("), format!("query=query {op} ")];
    records
        .into_iter()
        .filter(|record| markers.iter().any(|marker| record.contains(marker)))
        .collect()
}

pub fn hub_notes_gql(env: &TestEnv, notes: &[(u64, Vec<Value>)]) {
    let nodes: Vec<Value> = notes
        .iter()
        .map(|(iid, notes)| {
            let notes: Vec<Value> = notes
                .iter()
                .map(|note| {
                    json!({"id": format!("gid://gitlab/Note/{}", note["id"]),
                        "system": note["system"].as_bool().unwrap_or(false), "body": note["body"],
                        "author": note["author"], "resolved": note["resolved"].as_bool().unwrap_or(false)})
                })
                .collect();
            json!({"iid": iid.to_string(), "notes": {"nodes": notes}})
        })
        .collect();
    let body = json!({"data": {"project": {"mergeRequests": {"nodes": nodes}}}});
    env.fixture("gql_HubNotes", &body.to_string());
}

pub fn note_emoji(env: &TestEnv, emoji: &[(u64, Vec<Value>)]) {
    let aliases: serde_json::Map<String, Value> = emoji
        .iter()
        .map(|(id, emoji)| (format!("n{id}"), json!({"awardEmoji": {"nodes": emoji}})))
        .collect();
    env.fixture("gql_HubEmoji", &json!({"data": aliases}).to_string());
}
