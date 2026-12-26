mod support;

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::OnceLock;

use kamaji::forge::project_of_url;
use serde_json::{Value, json};
use support::Checks;
use support::daemon::{Kamaji, end, sleep, wait_for};

fn repos(w: &Kamaji) -> String {
    let path = w.kamaji.join("repos.json");
    match path.exists() {
        true => support::read_json(&path)["repos"].to_string(),
        false => "[]".to_string(),
    }
}

fn sidebar_lines(w: &Kamaji) -> Vec<Value> {
    let text = std::fs::read_to_string(w.env.dir.join("follow.out")).unwrap_or_default();
    text.lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|line| line["type"] == "sidebar")
        .collect()
}

const STACK: &str = r#"{"name":"main","ups":[{"name":"a"}]}
{"name":"a","down":{"name":"main"},"ups":[{"name":"b"}],"change":{"id":"!12","url":"https://gitlab.example.com/group/sub/app/-/merge_requests/12"}}
{"name":"b","current":true,"down":{"name":"a"}}
"#;

fn stacked_worktree(w: &Kamaji) -> PathBuf {
    let wt = w.env.dir.join("wt");
    w.env.commit(&w.env.repo, "one");
    w.env
        .git(&w.env.repo, &["worktree", "add", "-q", "-b", "b", wt.to_str().unwrap()]);
    w.env.git(&w.env.repo, &["update-ref", "refs/spice/data", "HEAD"]);
    wt
}

fn spice_calls(w: &Kamaji) -> usize {
    w.env.calls_with("git-spice").lines().count()
}

fn local_state() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let w = Kamaji::new();
        let mut c = Checks::default();
        let wt = stacked_worktree(&w);
        w.env.fake_spice(&wt, STACK);
        let follow = w.follower(&w.env.dir);
        w.client_in(&wt, &["status"]);

        wait_for(5, || !w.worktree_state(&wt).is_null());
        let state = w.worktree_state(&wt);
        c.check(
            "local state: stack, PRs, and branch from git-spice",
            r#"["a","b"] [12] "b""#,
            format!("{} {} {}", state["stack"], state["prs"], state["branch"]),
        );
        wait_for(5, || {
            sidebar_lines(&w)
                .last()
                .is_some_and(|line| !line["worktrees"][wt.to_str().unwrap()].is_null())
        });
        let last = sidebar_lines(&w).last().cloned().unwrap_or(Value::Null);
        c.check(
            "local state: the sidebar line has the stack of the worktree",
            2,
            last["worktrees"][wt.to_str().unwrap()]["stack"]
                .as_array()
                .map_or(0, Vec::len),
        );

        let calls = spice_calls(&w);
        w.local_rounds(2);
        c.check(
            "local state: no git-spice call with the same key",
            calls,
            spice_calls(&w),
        );

        w.env.commit(&wt, "two");
        wait_for(5, || spice_calls(&w) > calls);
        w.local_rounds(2);
        c.check(
            "local state: a commit gives one git-spice call",
            calls + 1,
            spice_calls(&w),
        );

        w.env.git(&w.env.repo, &["worktree", "remove", wt.to_str().unwrap()]);
        wait_for(5, || w.worktree_state(&wt).is_null());
        c.check(
            "local state: a removed worktree has no state",
            "null",
            w.worktree_state(&wt).to_string(),
        );
        c.check("local state: no herdr call", "false", w.herdr_called().to_string());
        end(follow);
        c
    })
}

#[test]
fn local_state_follows_git_spice() {
    for name in [
        "local state: stack, PRs, and branch from git-spice",
        "local state: the sidebar line has the stack of the worktree",
        "local state: no git-spice call with the same key",
        "local state: a commit gives one git-spice call",
        "local state: a removed worktree has no state",
        "local state: no herdr call",
    ] {
        local_state().assert(name);
    }
}

#[test]
fn a_change_of_another_project_gives_no_pr() {
    let w = Kamaji::new();
    let wt = stacked_worktree(&w);
    let fork = STACK.replace("group/sub/app", "group/app");
    w.env.fake_spice(&wt, &fork);

    let follow = w.follower(&w.env.dir);
    w.client_in(&wt, &["status"]);
    let found = wait_for(5, || !w.worktree_state(&wt).is_null());

    let state = w.worktree_state(&wt);
    assert!(found, "{}", w.log());
    assert_eq!((&state["stack"], &state["prs"]), (&json!(["a", "b"]), &json!([])));
    end(follow);
}

fn path_without_spice(w: &Kamaji) -> String {
    std::fs::remove_file(w.env.dir.join("bin/git-spice")).unwrap();
    let git = Command::new("which").arg("git").output().unwrap();
    let git = PathBuf::from(String::from_utf8_lossy(&git.stdout).trim_end());
    let only_git = w.env.dir.join("git-only");
    std::fs::create_dir_all(&only_git).unwrap();
    std::os::unix::fs::symlink(&git, only_git.join("git")).unwrap();
    format!(
        "{}:{}:/usr/bin:/bin",
        w.env.dir.join("bin").display(),
        only_git.display()
    )
}

#[test]
fn worktrees_of_a_repo_share_one_git_spice_call_and_the_trunk_gets_none() {
    let w = Kamaji::new();
    let (_, work) = origin(&w);
    let (a, b) = (w.env.dir.join("wt-a"), w.env.dir.join("wt-b"));
    w.env
        .git(&work, &["worktree", "add", "-q", "-b", "a", a.to_str().unwrap()]);
    w.env
        .git(&work, &["worktree", "add", "-q", "-b", "b", b.to_str().unwrap()]);
    w.env.git(&work, &["update-ref", "refs/spice/data", "HEAD"]);
    w.env.fake_spice(&work, STACK);
    let follow = w.follower(&w.env.dir);
    w.client_in(&a, &["status"]);

    wait_for(5, || !w.worktree_state(&a).is_null() && !w.worktree_state(&b).is_null());
    w.local_rounds(2);

    let calls = w.env.calls_with("git-spice");
    assert_eq!(calls.lines().count(), 1, "{calls}");
    assert!(!calls.ends_with(&format!("@ {}", work.display())), "{calls}");
    assert_eq!(w.worktree_state(&a)["stack"], json!(["a", "b"]));
    assert_eq!(w.worktree_state(&b)["stack"], json!(["a", "b"]));
    assert_eq!(w.worktree_state(&work)["stack"], json!([]));
    end(follow);
}

#[test]
fn local_state_without_git_spice_data() {
    let mut w = Kamaji::new();
    let wt = w.env.dir.join("wt");
    w.env.commit(&w.env.repo, "one");
    w.env
        .git(&w.env.repo, &["worktree", "add", "-q", "-b", "b", wt.to_str().unwrap()]);
    let path = path_without_spice(&w);
    w.env.set_env("PATH", &path);
    let follow = w.follower(&w.env.dir);
    w.client_in(&wt, &["status"]);

    wait_for(5, || !w.worktree_state(&wt).is_null());
    w.local_rounds(2);
    let no_data = (w.worktree_state(&wt)["stack"].to_string(), w.log_count("git-spice"));
    w.env.git(&w.env.repo, &["update-ref", "refs/spice/data", "HEAD"]);
    w.local_rounds(2);

    assert_eq!(no_data, ("[]".to_string(), 0), "no spice data: no git-spice call");
    assert_eq!(w.worktree_state(&wt)["stack"].to_string(), "[]");
    let line = format!("{}: git-spice is not installed", w.env.repo.display());
    assert_eq!(w.log_count(&line), 1, "{}", w.log());
    end(follow);
}

#[test]
fn local_state_uses_canonical_paths() {
    let w = Kamaji::new();
    w.env.commit(&w.env.repo, "one");
    let canonical = w.env.dir.join("w t");
    let symlinked = PathBuf::from(canonical.to_str().unwrap().replacen("/private/", "/", 1));
    assert_ne!(symlinked, canonical, "the temp folder has a symlink");
    w.env.git(
        &w.env.repo,
        &["worktree", "add", "-q", "-b", "b", symlinked.to_str().unwrap()],
    );
    let follow = w.follower(&w.env.dir);
    w.client_in(&symlinked, &["status"]);

    wait_for(5, || !w.worktree_state(&canonical).is_null());

    assert_eq!(w.worktree_state(&canonical)["path"], json!(canonical));
    end(follow);
}

fn client_folder() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let w = Kamaji::new();
        let mut c = Checks::default();
        let follow = w.follower(&w.env.dir);
        c.check("client folder: a folder outside git adds nothing", "[]", repos(&w));

        w.client(&["status"]);
        c.check(
            "client folder: the repo of the client enters the managed set",
            json!([w.env.repo]),
            repos(&w),
        );

        std::fs::remove_dir_all(&w.env.repo).unwrap();
        wait_for(5, || repos(&w) == "[]");
        w.local_rounds(2);
        c.check("client folder: a gone repo leaves the managed set", "[]", repos(&w));
        c.check(
            "client folder: a gone repo is logged one time",
            1,
            w.log_count(&format!("repo gone: {}", w.env.repo.display())),
        );
        end(follow);
        c
    })
}

#[test]
fn client_folder_adds_the_repo() {
    client_folder().assert("client folder: a folder outside git adds nothing");
    client_folder().assert("client folder: the repo of the client enters the managed set");
}

#[test]
fn client_folder_drops_a_gone_repo() {
    client_folder().assert("client folder: a gone repo leaves the managed set");
    client_folder().assert("client folder: a gone repo is logged one time");
}

#[test]
fn daemon_start_adds_the_repo_of_each_watch() {
    let w = Kamaji::new();
    let watch = json!({
        "version": 6, "key": "app", "slug": "app", "repo": w.env.repo, "role": "hub",
        "first_role": "hub", "prs": [], "max_interval_seconds": 120, "session": w.session_id(),
    });
    w.write_state("watches/app.json", &watch.to_string());

    let follow = w.follower(&w.env.dir);

    assert_eq!(repos(&w), json!([w.env.repo]).to_string());
    end(follow);
}

fn origin(w: &Kamaji) -> (PathBuf, PathBuf) {
    let dir = &w.env.dir;
    w.env.git(dir, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
    w.env.git(dir, &["clone", "-q", "origin.git", "pusher"]);
    let pusher = dir.join("pusher");
    std::fs::write(pusher.join("f"), "one\n").unwrap();
    w.env.git(&pusher, &["add", "f"]);
    push(w, &pusher, "one");
    w.env.git(dir, &["clone", "-q", "origin.git", "work"]);
    (pusher, dir.join("work"))
}

fn push(w: &Kamaji, pusher: &Path, message: &str) {
    w.env.commit(pusher, message);
    w.env.git(pusher, &["push", "-q", "origin", "main"]);
}

/// A managed repo fetches only while it has a watch.
fn watch_in(w: &Kamaji, folder: &Path) {
    let mut watch = w.watch_command(&[]);
    watch.current_dir(folder);
    let run = w.run(watch);
    assert_eq!(run.code, 0, "{}", run.err);
}

fn head(w: &Kamaji, folder: &Path) -> String {
    w.env.git(folder, &["rev-parse", "HEAD"])
}

fn pull_lines(w: &Kamaji) -> usize {
    let text = std::fs::read_to_string(w.kamaji.join("events.jsonl")).unwrap_or_default();
    text.lines()
        .filter(|line| line.contains(r#""kind":"pull-blocked""#))
        .count()
}

fn items(w: &Kamaji, key: &str) -> String {
    let path = w.kamaji.join(format!("items/{key}.json"));
    match path.exists() {
        true => {
            let items = support::read_json(&path)["items"].clone();
            let keys: Vec<String> = items
                .as_array()
                .unwrap_or(&Vec::new())
                .iter()
                .map(|item| support::raw(&item["item"]))
                .collect();
            keys.join(" ")
        }
        false => String::new(),
    }
}

fn managed_loop() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let mut w = Kamaji::new();
        w.env.set_env("KAMAJI_MANAGED_SECONDS", "0.2");
        let mut c = Checks::default();
        let (pusher, work) = origin(&w);
        let follow = w.follower(&w.env.dir);
        watch_in(&w, &work);

        push(&w, &pusher, "two");
        wait_for(10, || head(&w, &work) == head(&w, &pusher));
        c.check(
            "managed loop: the main worktree gets the new commit of origin",
            head(&w, &pusher),
            head(&w, &work),
        );

        std::fs::write(work.join("f"), "local\n").unwrap();
        push(&w, &pusher, "three");
        wait_for(10, || pull_lines(&w) > 0);
        w.managed_rounds(2);
        c.check(
            "managed loop: a blocked fast-forward is one event and one item",
            "1 pull:main",
            format!("{} {}", pull_lines(&w), items(&w, "work")),
        );

        w.env.git(&work, &["checkout", "--", "f"]);
        wait_for(10, || items(&w, "work").is_empty());
        c.check(
            "managed loop: the item goes away after the fast-forward",
            format!(" {}", head(&w, &pusher)),
            format!("{} {}", items(&w, "work"), head(&w, &work)),
        );
        end(follow);
        c
    })
}

#[test]
fn managed_loop_fetches_and_fast_forwards() {
    for name in [
        "managed loop: the main worktree gets the new commit of origin",
        "managed loop: a blocked fast-forward is one event and one item",
        "managed loop: the item goes away after the fast-forward",
    ] {
        managed_loop().assert(name);
    }
}

#[test]
fn managed_loop_with_no_agent_does_not_fetch() {
    let mut w = Kamaji::new();
    w.env.set_env("KAMAJI_MANAGED_SECONDS", "0.2");
    let (pusher, work) = origin(&w);
    let follow = w.follower(&w.env.dir);
    w.client_in(&work, &["status"]);
    let before = head(&w, &work);

    push(&w, &pusher, "two");
    w.managed_rounds(3);

    assert_eq!(head(&w, &work), before, "{}", w.log());
    assert!(!work.join(".git/FETCH_HEAD").exists(), "no fetch");
    end(follow);
}

#[test]
fn managed_loop_without_origin_head() {
    let mut w = Kamaji::new();
    w.env.set_env("KAMAJI_MANAGED_SECONDS", "0.2");
    let (_, work) = origin(&w);
    w.env.git(&work, &["remote", "set-head", "origin", "-d"]);
    w.env.git(&work, &["switch", "-q", "-c", "b"]);
    w.env.git(&work, &["update-ref", "refs/spice/data", "HEAD"]);
    w.env.fake_spice(&work, STACK);
    let follow = w.follower(&w.env.dir);
    w.client_in(&work, &["status"]);

    wait_for(5, || !w.worktree_state(&work).is_null());
    w.managed_rounds(2);

    assert_eq!(w.log_count("no trunk: origin/HEAD is not set"), 1, "{}", w.log());
    assert!(!work.join(".git/FETCH_HEAD").exists(), "no fetch");
    assert_eq!(items(&w, "work"), "");
    assert_eq!(w.worktree_state(&work)["stack"], json!(["a", "b"]));
    end(follow);
}

#[test]
fn managed_loop_waits_for_the_network() {
    let mut w = Kamaji::new();
    w.env.set_env("KAMAJI_MANAGED_SECONDS", "0.2");
    let (_, work) = origin(&w);
    w.env.git(
        &work,
        &["remote", "set-url", "origin", "https://unreachable.invalid/x.git"],
    );
    std::fs::write(w.env.dir.join("bin/nc"), "#!/bin/sh\nexit 1\n").unwrap();
    let follow = w.follower(&w.env.dir);
    watch_in(&w, &work);

    wait_for(10, || w.log_count("network down") > 0);
    sleep(3);

    assert_eq!(w.log_count("network down"), 1, "{}", w.log());
    assert_eq!((items(&w, "work"), pull_lines(&w)), (String::new(), 0));
    end(follow);
}

/// The fetch always fails with a network error, and only `online_host` answers.
fn assert_rounds_go_on(remote: &str, ssh_hostname: &str, online_host: &str) {
    let mut w = Kamaji::new();
    w.env.set_env("KAMAJI_MANAGED_SECONDS", "0.2");
    let (_, work) = origin(&w);
    w.env.git(&work, &["remote", "set-url", "origin", remote]);
    let bin = w.env.dir.join("bin");
    let ssh = format!(
        "#!/bin/sh\n[ \"$1\" = -G ] && echo 'hostname {ssh_hostname}' && exit\n\
         echo 'ssh: Could not resolve hostname' >&2\nexit 255\n"
    );
    support::executable(&bin.join("ssh"), &ssh);
    support::executable(&bin.join("nc"), &format!("#!/bin/sh\n[ \"$4\" = {online_host} ]\n"));
    let follow = w.follower(&w.env.dir);

    watch_in(&w, &work);

    let goes_on = wait_for(10, || w.log_count("work - round done") > 2);
    assert!(goes_on, "{}", w.log());
    assert!(w.log_count("Could not resolve hostname") > 0, "{}", w.log());
    assert_eq!(w.log_count("network down"), 0, "{}", w.log());
    end(follow);
}

#[test]
fn managed_loop_checks_the_network_with_the_real_host_of_an_ssh_alias() {
    assert_rounds_go_on("git@gitlab-work:g/x.git", "gitlab.example.com", "gitlab.example.com");
}

#[test]
fn managed_loop_goes_on_if_only_the_host_of_the_remote_answers() {
    assert_rounds_go_on(
        "git@gitlab.example.com:g/x.git",
        "ssh.example.com",
        "gitlab.example.com",
    );
}

#[test]
fn managed_loop_wakes_for_a_new_hub() {
    let w = Kamaji::new();
    let (pusher, work) = origin(&w);
    let follow = w.follower(&w.env.dir);
    w.client_in(&work, &["status"]);
    wait_for(5, || w.log_count("round done:") > 0);
    push(&w, &pusher, "two");

    let mut hub = w.watch_command(&[]);
    hub.current_dir(&work);
    w.run(hub);
    wait_for(5, || head(&w, &work) == head(&w, &pusher));

    assert_eq!(head(&w, &work), head(&w, &pusher), "{}", w.log());
    end(follow);
}

#[test]
fn local_state_has_the_conflict_with_main() {
    let mut w = Kamaji::new();
    w.env.set_env("KAMAJI_MANAGED_SECONDS", "0.2");
    let (pusher, work) = origin(&w);
    let wt = w.env.dir.join("wt");
    w.env
        .git(&work, &["worktree", "add", "-q", "-b", "b", wt.to_str().unwrap()]);
    std::fs::write(wt.join("f"), "branch\n").unwrap();
    w.env.git(&wt, &["commit", "-q", "-am", "branch"]);
    let follow = w.follower(&w.env.dir);
    watch_in(&w, &wt);
    wait_for(5, || !w.worktree_state(&wt).is_null());
    let before = w.worktree_state(&wt)["conflict"].clone();

    std::fs::write(pusher.join("f"), "main\n").unwrap();
    w.env.git(&pusher, &["commit", "-q", "-am", "main"]);
    w.env.git(&pusher, &["push", "-q", "origin", "main"]);
    wait_for(10, || w.worktree_state(&wt)["conflict"] == json!(["f"]));

    assert_eq!(before, json!([]));
    assert_eq!(w.worktree_state(&wt)["conflict"], json!(["f"]), "{}", w.log());
    end(follow);
}

fn commit_f(w: &Kamaji, folder: &Path, text: &str) {
    std::fs::write(folder.join("f"), text).unwrap();
    w.env.git(folder, &["commit", "-q", "-am", text]);
}

const LOWER_AND_UPPER: &str = r#"{"name":"main","ups":[{"name":"lower"}]}
{"name":"lower","down":{"name":"main"},"ups":[{"name":"upper"}],"change":{"id":"!12","url":"https://gitlab.example.com/group/sub/app/-/merge_requests/12"}}
{"name":"upper","current":true,"down":{"name":"lower"},"change":{"id":"!13","url":"https://gitlab.example.com/group/sub/app/-/merge_requests/13"}}
"#;

#[test]
fn merged_lower_branch_leaves_the_conflict_test() {
    let mut w = Kamaji::new();
    w.env.set_env("KAMAJI_MANAGED_SECONDS", "0.2");
    let (pusher, work) = origin(&w);
    commit_f(&w, &pusher, "1\n2\n3\n4\n5\n");
    w.env.git(&pusher, &["push", "-q", "origin", "main"]);
    w.env.git(&work, &["pull", "-q"]);
    let project = project_of_url(w.env.dir.join("origin.git").to_str().unwrap());
    let spice = LOWER_AND_UPPER.replace("group/sub/app", &project);
    let wt = w.env.dir.join("wt");
    w.env
        .git(&work, &["worktree", "add", "-q", "-b", "lower", wt.to_str().unwrap()]);
    commit_f(&w, &wt, "1\nB\n3\n4\n5\n");
    w.env.git(&wt, &["switch", "-q", "-c", "upper"]);
    commit_f(&w, &wt, "1\nB\n3\n4\nE\n");
    w.env.git(&work, &["update-ref", "refs/spice/data", "HEAD"]);
    w.env.fake_spice(&wt, &spice);
    commit_f(&w, &pusher, "A\n2\n3\n4\n5\n");
    commit_f(&w, &pusher, "A\nB\n3\n4\n5\n");
    w.env.git(&pusher, &["push", "-q", "origin", "main"]);
    let follow = w.follower(&w.env.dir);
    watch_in(&w, &wt);
    wait_for(10, || w.worktree_state(&wt)["conflict"] == json!(["f"]));
    let before = w.worktree_state(&wt)["conflict"].clone();

    let merged = r#"{"kind":"merged","number":12,"title":"T","url":"u","actor":"anna","detail":"d","branch":"lower"}"#;
    w.events(&format!("work-{}", support::hash12(&wt)), &[merged.to_string()]);
    wait_for(10, || w.worktree_state(&wt)["conflict"] == json!([]));

    assert_eq!(before, json!(["f"]), "{}", w.log());
    assert_eq!(w.worktree_state(&wt)["conflict"], json!([]), "{}", w.log());
    end(follow);
}

#[test]
fn merged_branch_of_a_lookup_leaves_the_conflict_test() {
    let mut w = Kamaji::new();
    w.env.set_env("KAMAJI_MANAGED_SECONDS", "0.2");
    let (pusher, work) = origin(&w);
    let wb = w.env.dir.join("wb");
    w.env
        .git(&work, &["worktree", "add", "-q", "-b", "b", wb.to_str().unwrap()]);
    commit_f(&w, &wb, "branch\n");
    commit_f(&w, &pusher, "main\n");
    w.env.git(&pusher, &["push", "-q", "origin", "main"]);
    std::fs::write(w.events.join("lookup-b"), "20\n").unwrap();
    let follow = w.follower(&w.env.dir);
    watch_in(&w, &wb);
    wait_for(10, || {
        w.worktree_state(&wb)["conflict"] == json!(["f"]) && reviews(&w) != json!([])
    });
    let before = w.worktree_state(&wb)["conflict"].clone();

    let key = format!("work-{}-review-20", support::hash12(&wb));
    w.events(&key, &[support::daemon::ev("merged", 20)]);
    wait_for(10, || w.worktree_state(&wb)["conflict"] == json!([]));

    assert_eq!(before, json!(["f"]), "{}", w.log());
    assert_eq!(w.worktree_state(&wb)["conflict"], json!([]), "{}", w.log());
    end(follow);
}

fn pr_lines(w: &Kamaji, number: u64) -> usize {
    let flag = format!("--pr {number}");
    w.args().lines().filter(|line| line.contains(&flag)).count()
}

fn checked_worktree(w: &mut Kamaji) -> (PathBuf, Child) {
    w.env.set_env("KAMAJI_MANAGED_SECONDS", "0.2");
    let wt = stacked_worktree(w);
    w.env.fake_spice(&wt, STACK);
    let follow = w.follower(&w.env.dir);
    w.client_in(&wt, &["status"]);
    (wt, follow)
}

#[test]
fn checks_without_an_agent() {
    let mut w = Kamaji::new();
    let (wt, follow) = checked_worktree(&mut w);

    wait_for(10, || pr_lines(&w, 12) > 0);

    let line = format!("--repo {} --pr 12", wt.display());
    assert!(w.args().lines().any(|args| args == line), "{}", w.args());
    end(follow);
}

#[test]
fn checks_of_a_worktree_stop_after_merge() {
    let mut w = Kamaji::new();
    let (wt, follow) = checked_worktree(&mut w);
    let key = format!("app-{}", support::hash12(&wt));
    wait_for(10, || pr_lines(&w, 12) > 0);

    w.events(&key, &[support::daemon::ev("merged", 12)]);
    wait_for(10, || w.worktree_state(&wt)["ended"] == json!([12]));
    w.managed_rounds(1);
    w.clear_args();
    w.managed_rounds(1);

    assert_eq!(pr_lines(&w, 12), 0, "{}", w.args());
    let key = w.worktree_state(&wt)["key"].clone();
    w.env.commit(&wt, "two");
    wait_for(5, || w.worktree_state(&wt)["key"] != key);
    assert_eq!(
        w.worktree_state(&wt)["ended"],
        json!([12]),
        "a new key keeps the ended PRs"
    );
    end(follow);
}

/// Branches 1-2-3-4-5, and 3a on top of 3. 3a has PR 6.
const FORK: &str = r#"{"name":"5","down":{"name":"4"},"change":{"id":"!5","url":"https://gitlab.example.com/group/sub/app/-/merge_requests/5"}}
{"name":"3a","down":{"name":"3"},"change":{"id":"!6","url":"https://gitlab.example.com/group/sub/app/-/merge_requests/6"}}
{"name":"4","down":{"name":"3"},"ups":[{"name":"5"}],"change":{"id":"!4","url":"https://gitlab.example.com/group/sub/app/-/merge_requests/4"}}
{"name":"main","ups":[{"name":"1"}]}
{"name":"3","down":{"name":"2"},"ups":[{"name":"4"},{"name":"3a"}],"change":{"id":"!3","url":"https://gitlab.example.com/group/sub/app/-/merge_requests/3"}}
{"name":"2","down":{"name":"1"},"ups":[{"name":"3"}],"change":{"id":"!2","url":"https://gitlab.example.com/group/sub/app/-/merge_requests/2"}}
{"name":"1","down":{"name":"main"},"ups":[{"name":"2"}],"change":{"id":"!1","url":"https://gitlab.example.com/group/sub/app/-/merge_requests/1"}}
"#;

const FORK_AFTER_SYNC: &str = r#"{"name":"3a","down":{"name":"main"},"change":{"id":"!6","url":"https://gitlab.example.com/group/sub/app/-/merge_requests/6"}}
{"name":"main","ups":[{"name":"3a"}]}
"#;

fn merged(number: u64, branch: &str) -> String {
    json!({
        "kind": "merged", "number": number, "title": "T", "url": "u", "actor": "anna", "detail": "d", "branch": branch,
    })
    .to_string()
}

const FORK_AFTER_LOWER_MERGE: &str = r#"{"name":"5","down":{"name":"4"},"change":{"id":"!5","url":"https://gitlab.example.com/group/sub/app/-/merge_requests/5"}}
{"name":"4","down":{"name":"main"},"ups":[{"name":"5"}],"change":{"id":"!4","url":"https://gitlab.example.com/group/sub/app/-/merge_requests/4"}}
{"name":"3a","down":{"name":"main"},"change":{"id":"!6","url":"https://gitlab.example.com/group/sub/app/-/merge_requests/6"}}
{"name":"main","ups":[{"name":"4"},{"name":"3a"}]}
"#;

fn fork_worktree(w: &Kamaji) -> PathBuf {
    let wt = w.env.dir.join("wt");
    w.env.commit(&w.env.repo, "one");
    for branch in ["1", "2", "3", "3a", "4"] {
        w.env.git(&w.env.repo, &["branch", branch]);
    }
    w.env
        .git(&w.env.repo, &["worktree", "add", "-q", "-b", "5", wt.to_str().unwrap()]);
    w.env.git(&w.env.repo, &["update-ref", "refs/spice/data", "HEAD"]);
    w.env.fake_spice(&wt, FORK);
    wt
}

fn sidebar_phase(w: &Kamaji, wt: &Path) -> Value {
    let last = sidebar_lines(w).last().cloned().unwrap_or(Value::Null);
    last["worktrees"][wt.to_str().unwrap()]["phase"].clone()
}

#[test]
fn a_watch_continues_for_the_branch_of_a_fork_that_the_merge_split() {
    let mut w = Kamaji::new();
    w.env.set_env("KAMAJI_MANAGED_SECONDS", "0.2");
    let wt = fork_worktree(&w);
    let follow = w.follower(&w.env.dir);
    w.client_in(&wt, &["kind", "change"]);
    watch_in(&w, &wt);
    let key = format!("app-{}", support::hash12(&wt));
    let checked = wait_for(10, || pr_lines(&w, 6) > 0);

    w.events(&key, &[merged(1, "1"), merged(2, "2"), merged(3, "3")]);
    wait_for(10, || w.worktree_state(&wt)["ended"] == json!([1, 2, 3]));
    w.env.fake_spice(&wt, FORK_AFTER_LOWER_MERGE);
    w.env.git(&w.env.repo, &["branch", "-q", "-D", "1", "2", "3"]);
    let split = wait_for(10, || w.worktree_state(&wt)["prs"] == json!([4, 5, 6]));
    w.events(&key, &[merged(4, "4"), merged(5, "5")]);
    wait_for(10, || w.worktree_state(&wt)["ended"] == json!([1, 2, 3, 4, 5]));
    w.managed_rounds(1);
    w.clear_args();
    let checked_after_merge = wait_for(10, || pr_lines(&w, 6) > 0);
    w.local_rounds(2);
    let (watched, phase) = (w.has_watch(&key), sidebar_phase(&w, &wt));
    w.events(&key, &[merged(6, "3a")]);
    let ended = wait_for(10, || !w.has_watch(&key));
    let done = wait_for(10, || sidebar_phase(&w, &wt) == "done");

    assert!(checked, "{}", w.args());
    assert!(split, "{}", w.worktree_state(&wt));
    assert!(checked_after_merge, "{}", w.args());
    assert!(watched, "{}", w.log());
    assert_ne!(phase, "done");
    assert!(ended, "{}", w.log());
    assert!(done, "{}", w.worktree_state(&wt));
    end(follow);
}

#[test]
fn an_open_fork_branch_keeps_its_checks_after_a_sync_detaches_head() {
    let mut w = Kamaji::new();
    w.env.set_env("KAMAJI_MANAGED_SECONDS", "0.2");
    let wt = fork_worktree(&w);
    let follow = w.follower(&w.env.dir);
    w.client_in(&wt, &["kind", "change"]);
    let key = format!("app-{}", support::hash12(&wt));
    let checked_on_5 = wait_for(10, || pr_lines(&w, 5) > 0 && pr_lines(&w, 6) > 0);

    let events: Vec<String> = (1..=5).map(|number| merged(number, &number.to_string())).collect();
    w.events(&key, &events);
    wait_for(10, || w.worktree_state(&wt)["ended"] == json!([1, 2, 3, 4, 5]));
    w.local_rounds(2);
    let phase_on_5 = sidebar_phase(&w, &wt);
    w.env.git(&wt, &["checkout", "-q", "--detach"]);
    w.env.fake_spice(&wt, FORK_AFTER_SYNC);
    w.env.git(&w.env.repo, &["branch", "-q", "-D", "1", "2", "3", "4", "5"]);
    let detached = wait_for(10, || w.worktree_state(&wt)["stack"] == json!(["3a"]));
    w.managed_rounds(1);
    w.clear_args();
    let checked_detached = wait_for(10, || pr_lines(&w, 6) > 0);
    w.local_rounds(2);
    let phase_detached = sidebar_phase(&w, &wt);
    w.events(&key, &[merged(6, "3a")]);
    let done = wait_for(10, || sidebar_phase(&w, &wt) == "done");

    assert!(checked_on_5, "{}", w.args());
    assert_ne!(phase_on_5, "done");
    assert!(detached, "{}", w.worktree_state(&wt));
    assert!(checked_detached, "{}", w.args());
    assert_ne!(phase_detached, "done");
    assert!(done, "{}", w.worktree_state(&wt));
    end(follow);
}

#[test]
fn poke_of_a_key_with_no_target_ends_with_the_round() {
    let w = Kamaji::with_real_wait();
    let wt = stacked_worktree(&w);
    w.env.fake_spice(&wt, STACK);
    let follow = w.follower(&w.env.dir);
    w.client_in(&wt, &["status"]);
    wait_for(5, || !w.worktree_state(&wt).is_null());

    let run = w.watch(&["--pr", "12"]);
    let rounds = w.log_count("round done");
    w.local_rounds(3);

    assert_eq!(run.code, 0, "{}", run.err);
    assert!(w.log_count("round done") <= rounds + 1, "{}", w.log_count("round done"));
    end(follow);
}

fn comment(number: u64, item: &str) -> String {
    let line = support::daemon::ev("comment", number);
    format!("{},\"item\":\"{item}\"}}", &line[..line.len() - 1])
}

fn hub_items() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let mut w = Kamaji::new();
        let mut c = Checks::default();
        let (wt, follow) = checked_worktree(&mut w);
        let key = format!("app-{}", support::hash12(&wt));
        wait_for(10, || pr_lines(&w, 12) > 0);

        w.events(&key, &[comment(12, "comment:1")]);
        wait_for(10, || items(&w, "app") == "comment:1");
        let logged = std::fs::read_to_string(w.kamaji.join("events.jsonl")).unwrap_or_default();
        c.check(
            "no agent: the event of a worktree is a hub item, not a hub inbox line",
            "comment:1 [] 1",
            format!(
                "{} [{}] {}",
                items(&w, "app"),
                w.inbox_of("app"),
                logged.lines().filter(|line| line.contains(&key)).count()
            ),
        );

        let routed = w.log_count("routed 1 event");
        w.events(&key, &[comment(12, "comment:1")]);
        wait_for(10, || w.log_count("routed 1 event") > routed);
        w.managed_rounds(1);
        c.check(
            "no agent: the same item again is one hub item",
            "comment:1",
            items(&w, "app"),
        );

        let run = w.watch_wait(&[]);
        c.check(
            "new hub: the pending items come first",
            "0 comment:1",
            format!("{} {}", run.code, support::each(&run.out, "item")),
        );

        let hub = w.start(w.wait_command());
        wait_for(5, || w.waiting(&w.session_id()));
        w.events(&key, &[comment(12, "comment:2")]);
        let rows = || std::fs::read_to_string(w.kamaji.join("items/app.rows")).unwrap_or_default();
        let written = wait_for(10, || rows().contains(r#""item": "comment:2""#));
        c.check(
            "live hub: the item of a worktree with no agent goes to the hub rows, not to the hub",
            "true true",
            format!("{written} {}", hub.running()),
        );

        w.events(&key, &[support::daemon::ev("approved", 12)]);
        w.managed_rounds(2);
        c.check(
            "live hub: an event of a worktree with no agent and no item goes nowhere",
            "true false",
            format!("{} {}", hub.running(), rows().contains(r#""kind": "approved""#)),
        );
        w.events("app", &[support::daemon::ev("todo", 12)]);
        hub.wait(10);
        end(follow);
        c
    })
}

#[test]
fn events_of_a_worktree_without_agent_become_hub_items() {
    hub_items().assert("no agent: the event of a worktree is a hub item, not a hub inbox line");
}

#[test]
fn new_hub_gets_the_pending_items_first() {
    hub_items().assert("new hub: the pending items come first");
}

#[test]
fn same_item_of_a_worktree_without_agent_is_one_hub_item() {
    hub_items().assert("no agent: the same item again is one hub item");
}

#[test]
fn live_hub_gets_no_event_of_a_worktree_without_agent_and_item() {
    hub_items().assert("live hub: an event of a worktree with no agent and no item goes nowhere");
}

#[test]
fn hub_rows_get_the_items_of_a_worktree_without_agent() {
    hub_items().assert("live hub: the item of a worktree with no agent goes to the hub rows, not to the hub");
}

#[test]
fn route_match_of_a_worktree_without_agent_starts_from_the_main_checkout() {
    let mut w = Kamaji::new();
    w.env.write_config(
        "[ticket]\nplaceholder = \"ABC-0\"\n\n[routes.fix]\nmatch = { comment = \"^/agent fix\" }\nskill = \"fix\"\n",
    );
    let (wt, follow) = checked_worktree(&mut w);
    let key = format!("app-{}", support::hash12(&wt));
    wait_for(10, || pr_lines(&w, 12) > 0);
    w.events("app", &[support::daemon::ev("todo", 5)]);
    assert_eq!(w.watch_wait(&[]).code, 0);
    let calls = || std::fs::read_to_string(w.workspaces().join("calls")).unwrap_or_default();

    let line = comment(12, "comment:1");
    w.events(
        &key,
        &[format!("{},\"body\":\"/agent fix\"}}", &line[..line.len() - 1])],
    );
    let started = wait_for(10, || calls().contains("start_new"));
    end(follow);

    assert!(started, "{}", w.log());
    assert!(
        calls().contains(&format!("agent_branches {}\n", w.env.repo.display())),
        "{}",
        calls()
    );
    assert!(!calls().contains(&wt.display().to_string()), "{}", calls());
}

#[test]
fn no_live_hub_no_routing() {
    let mut w = Kamaji::new();
    let (wt, follow) = checked_worktree(&mut w);
    let key = format!("app-{}", support::hash12(&wt));
    wait_for(10, || pr_lines(&w, 12) > 0);

    w.events(&key, &[comment(12, "comment:1")]);
    wait_for(10, || items(&w, "app") == "comment:1");

    assert_eq!(items(&w, "app"), "comment:1");
    assert!(!w.kamaji.join("items/app.rows").exists());
    end(follow);
}

const TWO_PRS: &str = r#"{"name":"main","ups":[{"name":"a"}]}
{"name":"a","down":{"name":"main"},"ups":[{"name":"b"}],"change":{"id":"!12","url":"https://gitlab.example.com/group/sub/app/-/merge_requests/12"}}
{"name":"b","current":true,"down":{"name":"a"},"change":{"id":"!13","url":"https://gitlab.example.com/group/sub/app/-/merge_requests/13"}}
"#;

fn pushed(number: u64) -> String {
    support::daemon::ev("pushed", number)
}

fn worktree_agents() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let mut w = Kamaji::new();
        let mut c = Checks::default();
        w.env.set_env("KAMAJI_MANAGED_SECONDS", "0.2");
        let wt = stacked_worktree(&w);
        w.env.fake_spice(&wt, TWO_PRS);
        let follow = w.follower(&w.env.dir);
        w.client_in(&wt, &["status"]);
        let key = format!("app-{}", support::hash12(&wt));
        let in_wt = |args: &[&str]| {
            let mut command = w.watch_command(args);
            command.current_dir(&wt);
            command
        };
        let after_record = |args: &[&str], lines: &[String]| {
            w.run(in_wt(args));
            let agent = w.start(w.wait_command());
            wait_for(10, || w.has_watch(&key));
            w.events(&key, lines);
            agent.wait(15).map_or("timeout".to_string(), |run| {
                format!("{} {}", run.code, support::each(&run.out, "number"))
            })
        };

        c.check(
            "linked worktree: a watch with no --pr gets the events of all its PRs",
            "0 12 13",
            after_record(&[], &[pushed(12), pushed(13)]),
        );
        c.check(
            "linked worktree: --pr is a filter on the events",
            "0 13",
            after_record(&["--pr", "13"], &[pushed(12), pushed(13)]),
        );
        c.check(
            "old watch command: --pr 12 gets the PR 12 event",
            "0 12",
            after_record(&["--pr", "12"], &[pushed(12)]),
        );
        end(follow);
        c
    })
}

#[test]
fn watch_in_a_linked_worktree_waits_for_its_prs() {
    worktree_agents().assert("linked worktree: a watch with no --pr gets the events of all its PRs");
    worktree_agents().assert("linked worktree: --pr is a filter on the events");
}

#[test]
fn old_watch_command_with_pr_still_works() {
    worktree_agents().assert("old watch command: --pr 12 gets the PR 12 event");
}

#[test]
fn worktree_with_no_agent_keeps_the_status_of_its_check() {
    let mut w = Kamaji::new();
    w.env.set_env("KAMAJI_MANAGED_SECONDS", "0.2");
    let wt = stacked_worktree(&w);
    w.env.fake_spice(&wt, STACK);
    let key = format!("app-{}", support::hash12(&wt));
    w.fake(
        &key,
        "state",
        r#"{"version": 6, "status": ["ci-failed"], "present": []}"#,
    );
    let follow = w.follower(&w.env.dir);
    w.client_in(&wt, &["status"]);

    let expected = json!({key.as_str(): ["ci-failed"]});
    let found = wait_for(10, || w.worktree_state(&wt)["status"] == expected);
    end(follow);

    assert!(found, "{}", w.worktree_state(&wt));
    let sidebar = sidebar_lines(&w).pop().unwrap_or_default();
    assert_eq!(sidebar["worktrees"][wt.to_str().unwrap()]["status"], expected);
}

#[test]
fn worktree_whose_prs_go_away_loses_their_status() {
    let mut w = Kamaji::new();
    w.env.set_env("KAMAJI_MANAGED_SECONDS", "0.2");
    let wt = stacked_worktree(&w);
    w.env.fake_spice(&wt, STACK);
    let key = format!("app-{}", support::hash12(&wt));
    w.fake(
        &key,
        "state",
        r#"{"version": 6, "status": ["mergeable"], "present": []}"#,
    );
    let follow = w.follower(&w.env.dir);
    w.client_in(&wt, &["status"]);
    let found = wait_for(10, || !w.worktree_state(&wt)["status"].is_null());

    w.env.fake_spice(
        &wt,
        &STACK.replace(
            r#","change":{"id":"!12","url":"https://gitlab.example.com/group/sub/app/-/merge_requests/12"}"#,
            "",
        ),
    );
    w.env.commit(&w.env.repo, "two");
    w.env.git(&w.env.repo, &["update-ref", "refs/spice/data", "HEAD"]);
    let gone = wait_for(10, || w.worktree_state(&wt)["status"].is_null());
    end(follow);

    assert!(found, "no status at the start: {}", w.worktree_state(&wt));
    assert!(gone, "{}", w.worktree_state(&wt));
}

#[test]
fn watch_with_no_pr_in_the_main_worktree_on_a_feature_branch_is_an_author_watch() {
    let w = Kamaji::new();
    w.env.commit(&w.env.repo, "one");
    w.env
        .git(&w.env.repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    w.env.git(
        &w.env.repo,
        &["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/main"],
    );
    w.env.git(&w.env.repo, &["switch", "-q", "-c", "feature"]);

    w.watch(&[]);
    let author = wait_for(10, || w.has_watch(&w.author_key()));

    assert!(author, "no mine watch of the main worktree: {}", w.log());
    assert!(!w.has_watch("app"), "a hub watch of the main worktree");
}

fn reviews(w: &Kamaji) -> Value {
    let path = w.kamaji.join("reviews.json");
    match path.exists() {
        true => support::read_json(&path)["reviews"].clone(),
        false => json!([]),
    }
}

fn review_worktree(w: &Kamaji, name: &str) -> PathBuf {
    let folder = w.env.dir.join(name);
    w.env.commit(&w.env.repo, "one");
    w.env.git(
        &w.env.repo,
        &["worktree", "add", "-q", "-b", name, folder.to_str().unwrap()],
    );
    folder
}

#[test]
fn review_link_stays_after_the_agent_ends() {
    let mut w = Kamaji::new();
    w.env.set_env("KAMAJI_MANAGED_SECONDS", "0.2");
    let wr = review_worktree(&w, "r");
    let follow = w.follower(&w.env.dir);
    let key = format!("app-{}-review-20", support::hash12(&wr));
    let mut agent = w.watch_command(&["--review", "--pr", "20"]);
    agent.current_dir(&wr);
    w.run(agent);
    let linked = reviews(&w);

    w.client_in(
        &wr,
        &["unwatch", "--session", &w.session_id(), "--review", "--pr", "20"],
    );
    wait_for(10, || !w.has_watch(&key));
    w.clear_args();
    let line = format!("--repo {} --review --pr 20", wr.display());
    let checked = wait_for(10, || w.args().lines().any(|args| args == line));
    w.events(&key, &[support::daemon::ev("merged", 20)]);
    wait_for(10, || reviews(&w) == json!([]));

    assert_eq!(linked, json!([{"worktree": wr, "number": 20}]));
    assert!(checked, "{}", w.args());
    assert_eq!(reviews(&w), json!([]), "a merged PR ends its link");
    end(follow);
}

#[test]
fn lookup_links_a_worktree_with_no_pr() {
    let mut w = Kamaji::new();
    w.env.set_env("KAMAJI_MANAGED_SECONDS", "0.2");
    let wb = review_worktree(&w, "b");
    std::fs::write(w.events.join("lookup-b"), "20\n").unwrap();
    let follow = w.follower(&w.env.dir);
    w.client_in(&wb, &["status"]);

    wait_for(10, || reviews(&w) != json!([]));
    w.managed_rounds(2);

    assert_eq!(reviews(&w), json!([{"worktree": wb, "number": 20}]));
    let line = format!("--repo {} --review --pr 20", wb.display());
    assert!(w.args().lines().any(|args| args == line), "{}", w.args());
    assert_eq!(
        w.args().lines().filter(|args| *args == "lookup b").count(),
        1,
        "{}",
        w.args()
    );
    end(follow);
}

#[test]
fn follow_client_from_a_repo_adds_no_repo() {
    let w = Kamaji::new();

    let follow = w.follower(&w.env.repo);
    w.local_rounds(2);

    assert_eq!(repos(&w), "[]");
    end(follow);
}

#[test]
fn role_is_kept_by_worktree_path() {
    let w = Kamaji::new();
    let wt = stacked_worktree(&w);
    let follow = w.follower(&w.env.dir);

    let run = w.client_in(&wt, &["role", "theirs"]);
    wait_for(5, || {
        sidebar_lines(&w)
            .last()
            .is_some_and(|line| line["worktrees"][wt.to_str().unwrap()]["role"] == "theirs")
    });

    assert_eq!(run.code, 0, "{}", run.err);
    assert_eq!(w.worktree_state(&wt)["role"], "theirs");
    let last = sidebar_lines(&w).last().cloned().unwrap_or(Value::Null);
    assert_eq!(last["worktrees"][wt.to_str().unwrap()]["role"], "theirs");
    assert!(last.get("workspaces").is_none(), "{last}");
    end(follow);
}

#[test]
fn local_round_keeps_a_role_set_during_the_round() {
    let w = Kamaji::new();
    let wt = stacked_worktree(&w);
    w.env.fake_spice(&wt, STACK);
    let follow = w.follower(&w.env.dir);
    w.client_in(&wt, &["status"]);
    wait_for(5, || !w.worktree_state(&wt)["key"].as_str().unwrap_or("").is_empty());
    std::fs::write(w.env.mock.join("spice-sleep"), "3").unwrap();
    let calls = spice_calls(&w);

    w.env.commit(&wt, "two");
    wait_for(5, || spice_calls(&w) > calls);
    let run = w.client_in(&wt, &["role", "theirs"]);
    w.local_rounds(1);

    assert_eq!(run.code, 0, "{}", run.err);
    assert_eq!(w.worktree_state(&wt)["role"], "theirs", "{}", w.worktree_state(&wt));
    end(follow);
}

#[test]
fn progress_of_a_plan_comes_from_the_patterns_of_the_phase() {
    let w = Kamaji::new();
    let wt = stacked_worktree(&w);
    let plan = "### Task 1: A\n\n**Status:** done\n\n### Task 2: B\n\n**Blocked by:** 1 **Status:** done\n\n\
        ### Task 3: C\n\n**Status:** todo\n";
    let plan = w.env.write_artifact("plans/plan.md", plan);
    w.client_in(&wt, &["kind", "change"]);

    let run = w.client_in(&wt, &["artifact", &plan]);
    wait_for(5, || w.worktree_state(&wt)["progress"] == json!([2, 3]));

    assert_eq!(run.code, 0, "{}", run.err);
    let state = w.worktree_state(&wt);
    assert_eq!(
        (state["progress"].clone(), state["works"][0]["phase"].clone()),
        (json!([2, 3]), json!("implement")),
        "{state}"
    );
}

#[test]
fn phases_have_the_names_and_files_of_the_config() {
    let w = Kamaji::new();
    w.env.write_config_without_workflow(
        "[kinds]\nfeature = [\"think\", \"build\"]\n\n[phases.think]\nfolder = \"thoughts\"\n\n\
         [phases.build]\nstarts_on = \"commit\"\n",
    );
    let wt = stacked_worktree(&w);
    w.env.git(&wt, &["update-ref", "refs/remotes/origin/HEAD", "HEAD"]);
    w.env.commit(&wt, "own");
    let phase = |expected: Value| {
        wait_for(5, || w.worktree_state(&wt)["works"][0]["phase"] == expected);
        w.worktree_state(&wt)["works"][0]["phase"].clone()
    };

    let unknown = w.client_in(&wt, &["kind", "change"]);
    let known = w.client_in(&wt, &["kind", "feature"]);
    let committed = phase(json!("build"));
    let thought = w.env.write_artifact("thoughts/t.md", "# T\n");
    // Newer than the commits of the worktree.
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
    std::fs::File::open(&thought).unwrap().set_modified(later).unwrap();
    w.client_in(&wt, &["artifact", &thought]);
    let thinking = phase(json!("think"));

    assert_eq!(
        (unknown.code, unknown.err.as_str()),
        (1, "kamaji: unknown kind: change. Kinds: feature")
    );
    assert_eq!(known.code, 0, "{}", known.err);
    assert_eq!((committed, thinking), (json!("build"), json!("think")));
}

#[test]
fn a_state_file_with_artifact_kinds_loads_with_its_phase_and_kind() {
    let w = Kamaji::new();
    let wt = stacked_worktree(&w);
    let draft = w.env.write_artifact("prs/d.md", "# Draft title\n");
    let gone = w.env.artifact_path("specs/gone.md");
    let state = json!({"version": 6, "path": wt, "repo": w.env.repo, "branch": "b", "key": "", "stack": [], "prs": [],
    "works": [
        {"id": 1, "started_at": 1, "branches": ["merged"], "kind": "problem", "phase": "done"},
        {"id": 2, "started_at": 2, "branches": ["deleted"], "kind": null, "phase": null},
        {"id": 3, "started_at": 3, "branches": ["b"], "kind": "change", "phase": "pr-draft"},
    ],
    "artifacts": [
        {"kind": "spec", "target": gone, "work": 1, "branch": null},
        {"kind": "review", "target": gone, "work": 2, "branch": null},
        {"kind": "PR draft", "target": draft, "work": 3, "branch": "b"},
    ],
    "ended_branches": ["merged"]});
    w.write_state("repos.json", &json!({"version": 6, "repos": [w.env.repo]}).to_string());
    w.write_state(&format!("worktrees/{}.json", support::hash12(&wt)), &state.to_string());

    let follow = w.follower(&w.env.dir);
    let cleaned = wait_for(5, || {
        w.worktree_state(&wt)["artifacts"]
            .as_array()
            .is_some_and(|list| list.len() == 2)
    });
    w.local_rounds(2);

    let state = w.worktree_state(&wt);
    assert!(cleaned, "the missing file of the ended work leaves: {state}");
    let works: Vec<_> = state["works"]
        .as_array()
        .unwrap()
        .iter()
        .map(|work| (work["id"].clone(), work["kind"].clone(), work["phase"].clone()))
        .collect();
    assert_eq!(
        works[works.len() - 1],
        (json!(3), json!("change"), json!("pr-draft")),
        "{state}"
    );
    let owners = [&state["artifacts"][0]["work"], &state["artifacts"][1]["work"]];
    assert_eq!(
        owners,
        [2, 3],
        "a work with a deleted branch and no PR did not end: {state}"
    );
    end(follow);
}

#[test]
fn a_config_with_no_workflow_gives_no_phase_and_no_files() {
    let w = Kamaji::new();
    w.env.write_config_without_workflow("");
    let wt = stacked_worktree(&w);
    let spec = w.env.write_artifact("specs/s.md", "# S\n");

    let kind = w.client_in(&wt, &["kind", "change"]);
    let recorded = w.client_in(&wt, &["artifact", &spec]);
    w.client_in(&wt, &["work", "--title", "T"]);
    w.local_rounds(2);

    assert_eq!(
        (kind.code, kind.err.as_str()),
        (1, "kamaji: unknown kind: change. The kamaji config has no kinds")
    );
    assert_eq!(recorded.code, 0, "{}", recorded.err);
    let state = w.worktree_state(&wt);
    assert_eq!(state["works"][0]["phase"], Value::Null, "{state}");
    assert!(state["artifacts"].as_array().is_none_or(Vec::is_empty), "{state}");
}

#[test]
fn a_review_recorded_before_its_file_exists_counts_after_the_write() {
    let w = Kamaji::new();
    let wt = stacked_worktree(&w);
    let review = w.env.artifact_path("reviews/r.md");

    let run = w.client_in(&wt, &["artifact", review.to_str().unwrap()]);
    w.local_rounds(2);
    let before = w.worktree_state(&wt)["works"][0]["phase"].clone();
    w.env.write_artifact("reviews/r.md", "# Review\n");
    let reviewed = wait_for(5, || w.worktree_state(&wt)["works"][0]["phase"] == "review");

    assert_eq!(run.code, 0, "{}", run.err);
    assert_eq!(before, Value::Null, "no phase from a missing file");
    assert!(reviewed, "{}", w.worktree_state(&wt));
}

#[test]
fn a_work_whose_branch_is_deleted_with_no_pr_loses_its_phase() {
    let w = Kamaji::new();
    let wt = stacked_worktree(&w);
    let review = w.env.write_artifact("reviews/r.md", "# Review\n");
    let run = w.client_in(&wt, &["artifact", &review]);
    let reviewed = wait_for(5, || w.worktree_state(&wt)["works"][0]["phase"] == "review");
    w.env.git(&wt, &["checkout", "-q", "--detach"]);
    w.local_rounds(2);

    w.env.git(&w.env.repo, &["branch", "-D", "b"]);
    wait_for(5, || w.worktree_state(&wt)["works"][0]["phase"].is_null());

    assert_eq!(run.code, 0, "{}", run.err);
    assert!(reviewed, "the phase before the deletion");
    let state = w.worktree_state(&wt);
    assert_eq!(
        (state["deleted_branches"].clone(), state["works"][0]["phase"].clone()),
        (json!(["b"]), Value::Null),
        "{state}"
    );
}

/// A linked worktree with branch `a`, a work of kind `change`, a review, and an own commit.
fn reviewed_worktree(w: &Kamaji) -> (PathBuf, PathBuf) {
    let (_, main) = origin(w);
    let wt = w.env.dir.join("wt");
    w.env
        .git(&main, &["worktree", "add", "-q", "-b", "a", wt.to_str().unwrap()]);
    let review = w.env.write_artifact("reviews/r.md", "# Review\n");
    for args in [&["work"][..], &["kind", "change"], &["artifact", &review]] {
        let run = w.client_in(&wt, args);
        assert_eq!(run.code, 0, "{}", run.err);
    }
    w.env.commit(&wt, "own");
    (main, wt)
}

fn wait_phase(w: &Kamaji, wt: &Path, phase: &str) {
    let has_phase = || {
        let state = w.worktree_state(wt);
        let works = state["works"].as_array().cloned().unwrap_or_default();
        works.last().is_some_and(|work| work["phase"] == phase)
    };
    assert!(wait_for(5, has_phase), "no phase {phase}: {}", w.worktree_state(wt));
}

fn merge(w: &Kamaji, main: &Path) {
    w.env.git(main, &["merge", "-q", "--ff-only", "a"]);
}

fn push_main(w: &Kamaji, main: &Path) {
    w.env.git(main, &["push", "-q", "origin", "main"]);
}

#[test]
fn a_work_with_no_pr_is_done_while_its_branch_is_merged_on_origin() {
    let w = Kamaji::new();
    let (main, wt) = reviewed_worktree(&w);

    wait_phase(&w, &wt, "review");
    merge(&w, &main);
    w.local_rounds(2);
    wait_phase(&w, &wt, "review");
    push_main(&w, &main);
    wait_phase(&w, &wt, "done");

    w.env.commit(&wt, "new");
    wait_phase(&w, &wt, "review");
    merge(&w, &main);
    push_main(&w, &main);
    wait_phase(&w, &wt, "done");

    w.env.git(&wt, &["checkout", "-q", "--detach"]);
    w.env.git(&main, &["branch", "-D", "a"]);
    let deleted = wait_for(5, || w.worktree_state(&wt)["deleted_branches"] == json!(["a"]));
    w.local_rounds(2);
    assert!(deleted, "{}", w.worktree_state(&wt));
    wait_phase(&w, &wt, "done");
}

#[test]
fn a_new_work_on_a_merged_branch_is_done_only_after_its_own_commit() {
    let w = Kamaji::new();
    let (main, wt) = reviewed_worktree(&w);
    merge(&w, &main);
    push_main(&w, &main);
    wait_phase(&w, &wt, "done");
    // The times of the reflog and of a work are in seconds.
    sleep(1);

    w.client_in(&wt, &["work"]);
    w.client_in(&wt, &["kind", "change"]);
    wait_phase(&w, &wt, "design");
    let pusher = w.env.dir.join("pusher");
    w.env.git(&pusher, &["pull", "-q"]);
    push(&w, &pusher, "trunk");
    let key = w.worktree_state(&wt)["key"].clone();
    w.env.git(&main, &["fetch", "-q"]);
    assert!(wait_for(5, || w.worktree_state(&wt)["key"] != key));
    w.local_rounds(2);
    wait_phase(&w, &wt, "design");

    w.env.git(&main, &["merge", "-q", "--ff-only", "origin/main"]);
    w.env.git(&wt, &["rebase", "-q", "main"]);
    w.env.commit(&wt, "new");
    merge(&w, &main);
    push_main(&w, &main);
    wait_phase(&w, &wt, "done");
}

#[test]
fn a_state_file_of_a_merged_branch_from_an_older_version_becomes_done_with_no_git_change() {
    let w = Kamaji::new();
    let (main, wt) = reviewed_worktree(&w);
    merge(&w, &main);
    push_main(&w, &main);
    wait_phase(&w, &wt, "done");
    w.stop_daemon();
    let mut state = w.worktree_state(&wt);
    let head = head(&w, &wt);
    state.as_object_mut().unwrap().remove("merged_branches");
    state["key"] = json!(format!("{head} a  {head} {} a", support::hash12(Path::new("a\nmain"))));
    state["works"][0]["phase"] = json!("review");
    let file = format!("worktrees/{}.json", support::hash12(&wt));
    w.write_state(&file, &state.to_string());

    let follow = w.follower(&w.env.dir);

    wait_phase(&w, &wt, "done");
    end(follow);
}

#[test]
fn a_hub_with_no_supported_forge_stays_live_and_gets_the_trunk_with_no_forge_call() {
    let mut w = Kamaji::new();
    w.env.set_env("KAMAJI_MANAGED_SECONDS", "0.2");
    w.no_forge("github.com");
    std::fs::write(w.events.join("summary.err"), "other\n404 Project Not Found\n").unwrap();
    let (pusher, work) = origin(&w);
    let wt = w.env.dir.join("wt");
    w.env
        .git(&work, &["worktree", "add", "-q", "-b", "a", wt.to_str().unwrap()]);
    let follow = w.follower(&w.env.dir);
    watch_in(&w, &work);

    w.managed_rounds(7);
    push(&w, &pusher, "two");
    let pulled = wait_for(10, || head(&w, &work) == head(&w, &pusher));

    assert!(pulled, "{}", w.log());
    assert_eq!(w.args(), "", "no forge call");
    assert!(w.has_watch("work"), "{}", w.log());
    assert_eq!(
        w.log_count("work - no supported forge (github.com): git only"),
        1,
        "{}",
        w.log()
    );
    end(follow);
}

#[test]
fn a_repo_on_github_enterprise_gets_no_glab_call() {
    let mut w = Kamaji::with_real_forges();
    w.env.set_env("KAMAJI_MANAGED_SECONDS", "0.2");
    let url = "https://github.example.com/me/app.git";
    w.env.git(&w.env.repo, &["remote", "set-url", "origin", url]);
    let wt = review_worktree(&w, "b");
    let follow = w.follower(&w.env.dir);
    w.client_in(&wt, &["status"]);

    assert!(wait_for(5, || !w.worktree_state(&wt).is_null()), "{}", w.log());
    w.managed_rounds(3);

    assert_eq!(w.env.calls(), "");
    let line = "no supported forge (github.example.com): git only";
    assert_eq!(w.log_count(line), 1);
    end(follow);
}

#[test]
fn a_watch_of_prs_fails_with_no_supported_forge() {
    let w = Kamaji::new();
    w.no_forge("github.com");
    let wt = review_worktree(&w, "b");
    let text = format!("kamaji: no supported forge for {} (github.com)", w.env.repo.display());

    for args in [&["--pr", "20"][..], &["--review", "--pr", "20"], &[]] {
        let mut watch = w.watch_command(args);
        watch.current_dir(&wt);
        let run = w.run(watch);
        assert_eq!((run.code, run.err), (1, text.clone()), "{args:?}");
    }

    assert_eq!(w.state()["watches"], json!({}));
    assert_eq!(reviews(&w), json!([]));
}
