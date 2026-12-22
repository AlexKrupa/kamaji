//! The local git state of the managed repos: thin `git` and `git-spice` calls and pure parsers.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::core::worktrees::{SpiceBranch, parse_spice_log};
use crate::interval::is_network_error;
use crate::platform::shasum12;

/// A detached or bare entry has no branch.
#[derive(Clone, Debug, PartialEq)]
pub struct Worktree {
    pub path: PathBuf,
    pub head: Option<String>,
    pub branch: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SharedRefs {
    pub spice: Option<String>,
    pub trunk: Option<String>,
    pub origin_trunk: Option<String>,
    pub heads: Vec<String>,
}

pub fn git(folder: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("git: {error}"))?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    match output.status.success() {
        true => Ok(String::from_utf8_lossy(&output.stdout).to_string()),
        false => Err(format!("git {}: {}", args.join(" "), stderr.trim_end())),
    }
}

pub fn parse_worktree_list(text: &str) -> Vec<Worktree> {
    let mut worktrees: Vec<Worktree> = Vec::new();
    for line in text.lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            worktrees.push(Worktree {
                path: PathBuf::from(path),
                head: None,
                branch: None,
            });
            continue;
        }
        let Some(worktree) = worktrees.last_mut() else {
            continue;
        };
        if let Some(head) = line.strip_prefix("HEAD ") {
            worktree.head = Some(head.to_string());
        } else if let Some(branch) = line.strip_prefix("branch ") {
            worktree.branch = Some(branch.strip_prefix("refs/heads/").unwrap_or(branch).to_string());
        }
    }
    worktrees
}

pub fn list_worktrees(repo: &Path) -> Result<Vec<Worktree>, String> {
    let text = git(repo, &["worktree", "list", "--porcelain"])?;
    Ok(parse_worktree_list(&text)
        .into_iter()
        .filter_map(|worktree| {
            let path = std::fs::canonicalize(&worktree.path).ok()?;
            Some(Worktree { path, ..worktree })
        })
        .collect())
}

/// The main worktree is the first entry of the list, also when the folder is in a linked worktree.
pub fn repo_of(folder: &Path) -> Option<PathBuf> {
    let worktrees = list_worktrees(folder).ok()?;
    worktrees.into_iter().next().map(|worktree| worktree.path)
}

/// A new HEAD, branch, git-spice data, `origin/HEAD`, local branch name, or branch of
/// `stack_branches` changes the key.
pub fn worktree_key(worktree: &Worktree, refs: &SharedRefs, stack_branches: &[String]) -> String {
    let text = |value: &Option<String>| value.clone().unwrap_or_default();
    format!(
        "{} {} {} {} {} {}",
        text(&worktree.head),
        text(&worktree.branch),
        text(&refs.spice),
        text(&refs.origin_trunk),
        shasum12(&refs.heads.join("\n")),
        stack_branches.join(" ")
    )
}

/// The file time of `path`, none for a missing file.
pub fn file_time(path: &str) -> Option<i64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    let seconds = modified.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    i64::try_from(seconds).ok()
}

/// The checked-out branch of the worktree of `folder`. The trunk and a detached HEAD give none.
pub fn work_branch(folder: &Path) -> Option<String> {
    let branch = git(folder, &["branch", "--show-current"]).ok()?.trim().to_string();
    let trunk = shared_refs(folder).trunk;
    (!branch.is_empty() && trunk.as_deref() != Some(branch.as_str())).then_some(branch)
}

pub fn shared_refs(repo: &Path) -> SharedRefs {
    let format = "--format=%(refname) %(objectname) %(symref)";
    let text = git(
        repo,
        &[
            "for-each-ref",
            format,
            "refs/spice/data",
            "refs/remotes/origin/HEAD",
            "refs/heads",
        ],
    )
    .unwrap_or_default();
    let mut refs = SharedRefs::default();
    for line in text.lines() {
        let mut fields = line.split(' ');
        let (Some(name), Some(object)) = (fields.next(), fields.next()) else {
            continue;
        };
        match name {
            "refs/spice/data" => refs.spice = Some(object.to_string()),
            "refs/remotes/origin/HEAD" => {
                refs.origin_trunk = Some(object.to_string());
                refs.trunk = fields
                    .next()
                    .and_then(|target| target.strip_prefix("refs/remotes/origin/"))
                    .map(str::to_string);
            }
            _ => refs.heads.extend(name.strip_prefix("refs/heads/").map(str::to_string)),
        }
    }
    refs
}

#[derive(Debug)]
pub enum FetchError {
    Network(String),
    Other(String),
}

/// A connection that a system sleep broke can hang for hours.
pub const FETCH_TIMEOUT: Duration = Duration::from_secs(120);

pub async fn fetch(repo: &Path, branch: &str, timeout: Duration) -> Result<(), FetchError> {
    git_fetch(repo, &["origin", branch], timeout).await
}

/// The agent needs only the commits: the fetch writes no ref and no `FETCH_HEAD`.
pub async fn fetch_pr_head(repo: &Path, number: u64, timeout: Duration) -> Result<(), FetchError> {
    let head = format!("refs/merge-requests/{number}/head");
    git_fetch(repo, &["--no-write-fetch-head", "origin", &head], timeout).await
}

/// No prompt for credentials: the daemon has no terminal. At the timeout, the fetch and its child
/// processes stop.
async fn git_fetch(repo: &Path, args: &[&str], timeout: Duration) -> Result<(), FetchError> {
    let child = tokio::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["fetch", "-q"])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| FetchError::Other(format!("git fetch: {error}")))?;
    let group = child.id().and_then(|pid| libc::pid_t::try_from(pid).ok());
    let output = match tokio::time::timeout(timeout, child.wait_with_output()).await {
        Ok(output) => output.map_err(|error| FetchError::Other(format!("git fetch: {error}")))?,
        Err(_) => {
            if let Some(group) = group {
                // SAFETY: kill with a negative PID sends the signal to the process group of the fetch.
                unsafe { libc::kill(-group, libc::SIGKILL) };
            }
            return Err(FetchError::Network(format!(
                "git fetch: timed out after {} s",
                timeout.as_secs()
            )));
        }
    };
    let text = String::from_utf8_lossy(&output.stderr).trim_end().replace('\n', " ");
    match (output.status.success(), is_network_error(&text)) {
        (true, _) => Ok(()),
        (false, true) => Err(FetchError::Network(format!("git fetch: {text}"))),
        (false, false) => Err(FetchError::Other(format!("git fetch: {text}"))),
    }
}

#[derive(Debug, PartialEq)]
pub enum Blocked {
    OtherBranch(String),
    Changes,
    NoFastForward,
    LocalCommits,
    Failed(String),
}

impl Blocked {
    pub fn text(&self, trunk: &str) -> String {
        match self {
            Blocked::OtherBranch(branch) => format!("the main worktree is on {branch}, not {trunk}"),
            Blocked::Changes => "the main worktree has changes in tracked files".to_string(),
            Blocked::NoFastForward => format!("cannot fast-forward {trunk} to origin/{trunk}"),
            Blocked::LocalCommits => format!("{trunk} has local commits"),
            Blocked::Failed(error) => error.clone(),
        }
    }
}

fn is_ancestor(folder: &Path, ancestor: &str, commit: &str) -> bool {
    git(folder, &["merge-base", "--is-ancestor", ancestor, commit]).is_ok()
}

/// All worktrees share the branch refs and reflogs. A head that a later amend or restack took out of
/// the branch is still in the reflog.
pub fn contains_head(repo: &Path, branch: &str, head: &str) -> bool {
    let reference = format!("refs/heads/{branch}");
    is_ancestor(repo, head, &reference)
        || git(repo, &["rev-list", "--walk-reflogs", &reference])
            .is_ok_and(|text| text.lines().any(|line| line == head))
}

/// Returns false if the main worktree has all commits of `origin/<branch>` already.
pub fn fast_forward(main: &Path, branch: &str) -> Result<bool, Blocked> {
    let current = git(main, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default();
    if current.trim_end() != branch {
        return Err(Blocked::OtherBranch(current.trim_end().to_string()));
    }
    let remote = format!("origin/{branch}");
    if is_ancestor(main, &remote, "HEAD") {
        return Ok(false);
    }
    if !is_ancestor(main, "HEAD", &remote) {
        return Err(Blocked::NoFastForward);
    }
    // The refresh makes a file with a new time but the same content count as unchanged.
    let _ = git(main, &["update-index", "-q", "--refresh"]);
    if git(main, &["diff-index", "--quiet", "HEAD"]).is_err() {
        return Err(Blocked::Changes);
    }
    git(main, &["merge", "-q", "--ff-only", &remote]).map_err(Blocked::Failed)?;
    Ok(true)
}

/// After a force push, it resets only a branch with no commit outside `old_head` and the past heads
/// of `origin/<branch>`. Returns false if the branch has `new_head` already.
pub fn follow_head(worktree: &Path, branch: &str, old_head: Option<&str>, new_head: &str) -> Result<bool, Blocked> {
    let current = git(worktree, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default();
    if current.trim_end() != branch {
        return Err(Blocked::OtherBranch(current.trim_end().to_string()));
    }
    if is_ancestor(worktree, new_head, "HEAD") {
        return Ok(false);
    }
    let _ = git(worktree, &["update-index", "-q", "--refresh"]);
    if git(worktree, &["diff-index", "--quiet", "HEAD"]).is_err() {
        return Err(Blocked::Changes);
    }
    let moved = if is_ancestor(worktree, "HEAD", new_head) {
        git(worktree, &["merge", "-q", "--ff-only", new_head])
    } else if only_remote_commits(worktree, branch, old_head) {
        // `--hard` can overwrite untracked files, `--keep` stops.
        git(worktree, &["reset", "-q", "--keep", new_head])
    } else {
        return Err(Blocked::LocalCommits);
    };
    moved.map_err(Blocked::Failed)?;
    let remote = format!("refs/remotes/origin/{branch}");
    let _ = git(worktree, &["update-ref", &remote, new_head]);
    Ok(true)
}

/// A pull can take the branch past `old_head` of the forge. The reflog of `origin/<branch>` keeps
/// the remote heads that a force push replaced.
fn only_remote_commits(worktree: &Path, branch: &str, old_head: Option<&str>) -> bool {
    let remote = format!("refs/remotes/origin/{branch}");
    let reflog = git(worktree, &["rev-list", "--walk-reflogs", &remote]).unwrap_or_default();
    let remote_heads: Vec<&str> = reflog.lines().chain(old_head).collect();
    let args = [&["rev-list", "--max-count=1", "HEAD", "--not"][..], &remote_heads].concat();
    git(worktree, &args).is_ok_and(|local| local.trim().is_empty())
}

/// With `merge_base`, only the commits of `top` that are not in `merge_base` count.
pub fn conflict(worktree: &Path, trunk: &str, merge_base: Option<&str>, top: &str) -> Result<Vec<String>, String> {
    let base = format!("origin/{trunk}");
    let output = Command::new("git")
        .arg("-C")
        .arg(worktree)
        .args(["merge-tree", "--write-tree", "--name-only", "--no-messages"])
        .args(merge_base.map(|commit| format!("--merge-base={commit}")))
        .args([&base, top])
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("git merge-tree: {error}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    match output.status.code() {
        Some(0) => Ok(Vec::new()),
        // The first line is the tree.
        Some(1) => Ok(stdout
            .lines()
            .skip(1)
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect()),
        _ => Err(format!(
            "git merge-tree {base} {top}: {}",
            String::from_utf8_lossy(&output.stderr).trim_end()
        )),
    }
}

/// All tracked branches of the repo, the same in each worktree.
pub fn spice_log(worktree: &Path) -> Result<Vec<SpiceBranch>, String> {
    let output = Command::new("git-spice")
        .args(["log", "short", "--all", "--json", "--no-cr-status", "--no-cr-comments"])
        .current_dir(worktree)
        .stdin(Stdio::null())
        .output();
    let output = match output {
        Ok(output) => output,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err("git-spice is not installed".to_string());
        }
        Err(error) => return Err(format!("git-spice: {error}")),
    };
    match output.status.success() {
        true => Ok(parse_spice_log(&String::from_utf8_lossy(&output.stdout))),
        false => Err(format!(
            "git-spice log: {}",
            String::from_utf8_lossy(&output.stderr).trim_end()
        )),
    }
}

pub const PROGRESS_TIMEOUT: Duration = Duration::from_secs(10);

/// The script finds the plan workspace from the git root of `worktree`. The timeout protects the
/// daemon loop, which waits for the script.
pub async fn progress(script: &Path, worktree: &Path, plan: &str, timeout: Duration) -> Option<(u32, u32)> {
    let child = tokio::process::Command::new(script)
        .arg(plan)
        .current_dir(worktree)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    let output = tokio::time::timeout(timeout, child.wait_with_output())
        .await
        .ok()?
        .ok()
        .filter(|output| output.status.success())?;
    let text = String::from_utf8_lossy(&output.stdout);
    let mut words = text.split_whitespace();
    let counts = (words.next()?.parse().ok()?, words.next()?.parse().ok()?);
    words.next().is_none().then_some(counts)
}

/// Uses the author time because a rebase keeps it.
pub fn has_commits_since(worktree: &Path, time: i64) -> bool {
    git(
        worktree,
        &["log", "--format=%at", "HEAD", "--not", "refs/remotes/origin/HEAD"],
    )
    .is_ok_and(|text| {
        text.lines()
            .filter_map(|line| line.trim().parse::<i64>().ok())
            .any(|author_time| author_time >= time)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch::Scratch;

    /// The global git configuration of the user can sign commits, which fails with no agent.
    fn git(folder: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .arg("-C")
            .arg(folder)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "T")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "T")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim_end().to_string()
    }

    fn scratch(name: &str) -> Scratch {
        Scratch::new("local", name)
    }

    fn repo_with_commit(dir: &Path) -> PathBuf {
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("f"), "one\n").unwrap();
        git(&repo, &["add", "f"]);
        git(&repo, &["commit", "-q", "-m", "one"]);
        repo
    }

    fn origin_and_clones(name: &str) -> (Scratch, PathBuf, PathBuf) {
        let dir = scratch(name);
        git(&dir, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
        git(&dir, &["clone", "-q", "origin.git", "pusher"]);
        let pusher = dir.join("pusher");
        std::fs::write(pusher.join("f"), "one\n").unwrap();
        git(&pusher, &["add", "f"]);
        git(&pusher, &["commit", "-q", "-m", "one"]);
        git(&pusher, &["push", "-q", "origin", "main"]);
        git(&dir, &["clone", "-q", "origin.git", "clone"]);
        let clone = dir.join("clone");
        (dir, pusher, clone)
    }

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(future)
    }

    fn fetch_now(repo: &Path, branch: &str, timeout: Duration) -> Result<(), FetchError> {
        block_on(fetch(repo, branch, timeout))
    }

    fn push(pusher: &Path, file: &str) {
        std::fs::write(pusher.join(file), "pushed\n").unwrap();
        git(pusher, &["add", file]);
        git(pusher, &["commit", "-q", "-m", file]);
        git(pusher, &["push", "-q", "origin", "main"]);
    }

    #[test]
    fn fetch_pr_head_gets_the_commits() {
        let (_scratch, pusher, clone) = origin_and_clones("pr-head");
        git(&pusher, &["switch", "-q", "-c", "feature"]);
        std::fs::write(pusher.join("g"), "feature\n").unwrap();
        git(&pusher, &["add", "g"]);
        git(&pusher, &["commit", "-q", "-m", "feature"]);
        let head = git(&pusher, &["rev-parse", "HEAD"]);
        git(&pusher, &["push", "-q", "origin", "HEAD:refs/heads/tmp"]);
        let origin = pusher.parent().unwrap().join("origin.git");
        git(&origin, &["update-ref", "refs/merge-requests/5/head", &head]);
        git(&origin, &["update-ref", "-d", "refs/heads/tmp"]);
        fetch_now(&clone, "main", FETCH_TIMEOUT).unwrap();
        let fetch_head = std::fs::read_to_string(clone.join(".git/FETCH_HEAD")).unwrap();

        block_on(fetch_pr_head(&clone, 5, FETCH_TIMEOUT)).unwrap();

        git(&clone, &["cat-file", "-e", &head]);
        assert_eq!(
            std::fs::read_to_string(clone.join(".git/FETCH_HEAD")).unwrap(),
            fetch_head
        );
    }

    #[test]
    fn contains_head_counts_an_amend_after_the_push() {
        let dir = scratch("contains-head-amend");
        let repo = repo_with_commit(&dir);
        commit_f(&repo, "pushed\n");
        let pushed = git(&repo, &["rev-parse", "HEAD"]);

        git(&repo, &["commit", "-q", "--amend", "-m", "amended"]);

        assert!(contains_head(&repo, "main", &pushed));
    }

    #[test]
    fn contains_head_counts_a_commit_after_the_push() {
        let dir = scratch("contains-head");
        let repo = repo_with_commit(&dir);
        let pushed = git(&repo, &["rev-parse", "HEAD"]);
        git(&repo, &["switch", "-q", "-c", "other"]);
        commit_f(&repo, "other\n");
        let other = git(&repo, &["rev-parse", "HEAD"]);
        git(&repo, &["switch", "-q", "main"]);
        commit_f(&repo, "after the push\n");
        let tip = git(&repo, &["rev-parse", "HEAD"]);

        assert!(contains_head(&repo, "main", &tip));
        assert!(contains_head(&repo, "main", &pushed));
        assert!(!contains_head(&repo, "main", &other));
    }

    #[test]
    fn fast_forward_moves_main_to_origin() {
        let (_scratch, pusher, clone) = origin_and_clones("ff");
        push(&pusher, "g");

        fetch_now(&clone, "main", FETCH_TIMEOUT).unwrap();

        assert_eq!(fast_forward(&clone, "main"), Ok(true));
        assert_eq!(
            git(&clone, &["rev-parse", "HEAD"]),
            git(&pusher, &["rev-parse", "HEAD"])
        );
        assert_eq!(fast_forward(&clone, "main"), Ok(false));
    }

    #[test]
    fn fast_forward_is_blocked_on_another_branch() {
        let (_scratch, pusher, clone) = origin_and_clones("ff-branch");
        git(&clone, &["switch", "-q", "-c", "other"]);
        push(&pusher, "g");
        fetch_now(&clone, "main", FETCH_TIMEOUT).unwrap();

        let blocked = fast_forward(&clone, "main").unwrap_err();

        assert_eq!(blocked.text("main"), "the main worktree is on other, not main");
    }

    #[test]
    fn fast_forward_is_blocked_with_changes_in_tracked_files() {
        let (_scratch, pusher, clone) = origin_and_clones("ff-changes");
        std::fs::write(clone.join("f"), "local\n").unwrap();
        push(&pusher, "g");
        fetch_now(&clone, "main", FETCH_TIMEOUT).unwrap();

        let blocked = fast_forward(&clone, "main").unwrap_err();

        assert_eq!(blocked.text("main"), "the main worktree has changes in tracked files");
    }

    #[test]
    fn fast_forward_is_blocked_when_main_diverged() {
        let (_scratch, pusher, clone) = origin_and_clones("ff-diverged");
        std::fs::write(clone.join("h"), "local\n").unwrap();
        git(&clone, &["add", "h"]);
        git(&clone, &["commit", "-q", "-m", "local"]);
        push(&pusher, "g");
        fetch_now(&clone, "main", FETCH_TIMEOUT).unwrap();

        let blocked = fast_forward(&clone, "main").unwrap_err();

        assert_eq!(blocked.text("main"), "cannot fast-forward main to origin/main");
    }

    #[test]
    fn fast_forward_reports_the_git_error_of_a_failed_merge() {
        let (_scratch, pusher, clone) = origin_and_clones("ff-untracked");
        push(&pusher, "g");
        fetch_now(&clone, "main", FETCH_TIMEOUT).unwrap();
        std::fs::write(clone.join("g"), "local\n").unwrap();

        let blocked = fast_forward(&clone, "main").unwrap_err();

        assert!(
            matches!(&blocked, Blocked::Failed(error) if error.contains("untracked")),
            "{blocked:?}"
        );
        assert_eq!(std::fs::read_to_string(clone.join("g")).unwrap(), "local\n");
    }

    fn review_clone(name: &str) -> (Scratch, PathBuf, PathBuf, String, String) {
        let (scratch, pusher, clone) = origin_and_clones(name);
        let old_head = git(&clone, &["rev-parse", "HEAD"]);
        push(&pusher, "g");
        fetch_now(&clone, "main", FETCH_TIMEOUT).unwrap();
        let new_head = git(&pusher, &["rev-parse", "HEAD"]);
        (scratch, pusher, clone, old_head, new_head)
    }

    #[test]
    fn follow_head_fast_forwards_the_branch() {
        let (_scratch, _, clone, old_head, new_head) = review_clone("follow-ff");
        git(&clone, &["update-ref", "refs/remotes/origin/main", &old_head]);

        assert_eq!(follow_head(&clone, "main", Some(&old_head), &new_head), Ok(true));

        assert_eq!(git(&clone, &["rev-parse", "HEAD"]), new_head);
        assert_eq!(git(&clone, &["rev-parse", "origin/main"]), new_head);
        assert_eq!(follow_head(&clone, "main", Some(&old_head), &new_head), Ok(false));
    }

    #[test]
    fn follow_head_resets_the_branch_after_a_force_push() {
        let (_scratch, pusher, clone, _, _) = review_clone("follow-force");
        git(&clone, &["merge", "-q", "--ff-only", "origin/main"]);
        let reviewed = git(&clone, &["rev-parse", "HEAD"]);
        git(&pusher, &["commit", "-q", "--amend", "-m", "amended"]);
        git(&pusher, &["push", "-q", "-f", "origin", "main"]);
        fetch_now(&clone, "main", FETCH_TIMEOUT).unwrap();
        let amended = git(&pusher, &["rev-parse", "HEAD"]);

        assert_eq!(follow_head(&clone, "main", Some(&reviewed), &amended), Ok(true));

        assert_eq!(git(&clone, &["rev-parse", "HEAD"]), amended);
    }

    #[test]
    fn follow_head_resets_a_branch_with_a_replaced_remote_commit_after_old_head() {
        let (_scratch, pusher, clone, old_head, _) = review_clone("follow-pulled");
        git(&clone, &["merge", "-q", "--ff-only", "origin/main"]);
        git(&pusher, &["commit", "-q", "--amend", "-m", "amended"]);
        git(&pusher, &["push", "-q", "-f", "origin", "main"]);
        fetch_now(&clone, "main", FETCH_TIMEOUT).unwrap();
        let amended = git(&pusher, &["rev-parse", "HEAD"]);

        assert_eq!(follow_head(&clone, "main", Some(&old_head), &amended), Ok(true));

        assert_eq!(git(&clone, &["rev-parse", "HEAD"]), amended);
    }

    #[test]
    fn follow_head_keeps_local_commits() {
        let (_scratch, pusher, clone, old_head, _) = review_clone("follow-local");
        commit_f(&clone, "local\n");
        let local = git(&clone, &["rev-parse", "HEAD"]);
        git(&pusher, &["commit", "-q", "--amend", "-m", "amended"]);
        git(&pusher, &["push", "-q", "-f", "origin", "main"]);
        fetch_now(&clone, "main", FETCH_TIMEOUT).unwrap();
        let amended = git(&pusher, &["rev-parse", "HEAD"]);

        let blocked = follow_head(&clone, "main", Some(&old_head), &amended).unwrap_err();

        assert_eq!(blocked, Blocked::LocalCommits);
        assert_eq!(git(&clone, &["rev-parse", "HEAD"]), local);
    }

    #[test]
    fn follow_head_keeps_changes_in_tracked_files() {
        let (_scratch, _, clone, old_head, new_head) = review_clone("follow-changes");
        std::fs::write(clone.join("f"), "local\n").unwrap();

        let blocked = follow_head(&clone, "main", Some(&old_head), &new_head).unwrap_err();

        assert_eq!(blocked, Blocked::Changes);
        assert_eq!(git(&clone, &["rev-parse", "HEAD"]), old_head);
    }

    #[test]
    fn follow_head_keeps_untracked_files_after_a_force_push() {
        let (_scratch, pusher, clone, _, _) = review_clone("follow-untracked");
        git(&clone, &["merge", "-q", "--ff-only", "origin/main"]);
        let reviewed = git(&clone, &["rev-parse", "HEAD"]);
        std::fs::write(pusher.join("u"), "pushed\n").unwrap();
        git(&pusher, &["add", "u"]);
        git(&pusher, &["commit", "-q", "--amend", "-m", "amended"]);
        git(&pusher, &["push", "-q", "-f", "origin", "main"]);
        fetch_now(&clone, "main", FETCH_TIMEOUT).unwrap();
        let amended = git(&pusher, &["rev-parse", "HEAD"]);
        std::fs::write(clone.join("u"), "local\n").unwrap();

        let blocked = follow_head(&clone, "main", Some(&reviewed), &amended).unwrap_err();

        assert!(matches!(blocked, Blocked::Failed(_)), "{blocked:?}");
        assert_eq!(std::fs::read_to_string(clone.join("u")).unwrap(), "local\n");
        assert_eq!(git(&clone, &["rev-parse", "HEAD"]), reviewed);
    }

    #[test]
    fn follow_head_keeps_another_branch() {
        let (_scratch, _, clone, old_head, new_head) = review_clone("follow-branch");
        git(&clone, &["switch", "-q", "-c", "other"]);

        let blocked = follow_head(&clone, "main", Some(&old_head), &new_head).unwrap_err();

        assert_eq!(blocked, Blocked::OtherBranch("other".to_string()));
        assert_eq!(git(&clone, &["rev-parse", "main"]), old_head);
    }

    #[test]
    fn conflict_lists_the_conflicting_files() {
        let (_scratch, pusher, clone) = origin_and_clones("conflict");
        git(&clone, &["switch", "-q", "-c", "b"]);
        std::fs::write(clone.join("f"), "branch\n").unwrap();
        git(&clone, &["commit", "-q", "-am", "branch"]);
        git(&clone, &["switch", "-q", "-c", "c", "main"]);
        std::fs::write(clone.join("g"), "other file\n").unwrap();
        git(&clone, &["add", "g"]);
        git(&clone, &["commit", "-q", "-m", "other file"]);
        std::fs::write(pusher.join("f"), "main\n").unwrap();
        git(&pusher, &["commit", "-q", "-am", "main"]);
        git(&pusher, &["push", "-q", "origin", "main"]);
        fetch_now(&clone, "main", FETCH_TIMEOUT).unwrap();

        assert_eq!(conflict(&clone, "main", None, "b"), Ok(vec!["f".to_string()]));
        assert_eq!(conflict(&clone, "main", None, "c"), Ok(Vec::new()));
    }

    fn commit_f(folder: &Path, text: &str) {
        std::fs::write(folder.join("f"), text).unwrap();
        git(folder, &["commit", "-q", "-am", text]);
    }

    #[test]
    fn conflict_leaves_out_the_commits_of_the_merge_base() {
        let (_scratch, pusher, clone) = origin_and_clones("conflict-merge-base");
        commit_f(&pusher, "1\n2\n3\n4\n5\n");
        git(&pusher, &["push", "-q", "origin", "main"]);
        git(&clone, &["pull", "-q"]);
        git(&clone, &["switch", "-q", "-c", "lower"]);
        commit_f(&clone, "1\nB\n3\n4\n5\n");
        git(&clone, &["switch", "-q", "-c", "upper"]);
        commit_f(&clone, "1\nB\n3\n4\nE\n");
        commit_f(&pusher, "A\n2\n3\n4\n5\n");
        commit_f(&pusher, "A\nB\n3\n4\n5\n");
        git(&pusher, &["push", "-q", "origin", "main"]);
        fetch_now(&clone, "main", FETCH_TIMEOUT).unwrap();

        assert_eq!(conflict(&clone, "main", None, "upper"), Ok(vec!["f".to_string()]));
        assert_eq!(conflict(&clone, "main", Some("lower"), "upper"), Ok(Vec::new()));
    }

    #[test]
    fn fetch_reports_a_network_error() {
        let (_scratch, _, clone) = origin_and_clones("fetch-network");
        git(
            &clone,
            &["remote", "set-url", "origin", "https://unreachable.invalid/x.git"],
        );

        let result = fetch_now(&clone, "main", FETCH_TIMEOUT);

        assert!(matches!(result, Err(FetchError::Network(_))), "{result:?}");
    }

    #[test]
    fn fetch_stops_at_the_timeout() {
        let (_scratch, _, clone) = origin_and_clones("fetch-timeout");
        let hang = clone.parent().unwrap().join("hang");
        std::fs::write(&hang, "#!/bin/sh\nsleep 20\n").unwrap();
        std::fs::set_permissions(&hang, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        git(&clone, &["config", "remote.origin.uploadpack", hang.to_str().unwrap()]);
        let start = std::time::Instant::now();

        let result = fetch_now(&clone, "main", Duration::from_secs(1));

        assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
        assert!(
            matches!(&result, Err(FetchError::Network(text)) if text.contains("timed out")),
            "{result:?}"
        );
    }

    #[test]
    fn parse_worktree_list_reads_branch_and_detached_entries() {
        let text = "worktree /r\nHEAD 1111\nbranch refs/heads/main\n\nworktree /r/.wt/a\nHEAD 2222\nbranch refs/heads/a\n\nworktree /r/.wt/d\nHEAD 3333\ndetached\n\n";

        let worktrees = parse_worktree_list(text);

        let branches: Vec<Option<&str>> = worktrees.iter().map(|worktree| worktree.branch.as_deref()).collect();
        assert_eq!(branches, [Some("main"), Some("a"), None]);
        assert_eq!(worktrees[1].path, PathBuf::from("/r/.wt/a"));
        assert_eq!(worktrees[2].head.as_deref(), Some("3333"));
    }

    #[test]
    fn shared_refs_reads_spice_data_the_trunk_of_origin_and_the_local_branches() {
        let dir = scratch("shared-refs");
        let repo = repo_with_commit(&dir);
        let head = git(&repo, &["rev-parse", "HEAD"]);
        let main_only = SharedRefs {
            heads: vec!["main".to_string()],
            ..SharedRefs::default()
        };
        assert_eq!(shared_refs(&repo), main_only);

        git(&repo, &["update-ref", "refs/remotes/origin/dev/x", "HEAD"]);
        git(
            &repo,
            &["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/dev/x"],
        );
        git(&repo, &["update-ref", "refs/spice/data", "HEAD"]);
        git(&repo, &["branch", "a/b"]);

        let expected = SharedRefs {
            spice: Some(head.clone()),
            trunk: Some("dev/x".to_string()),
            origin_trunk: Some(head),
            heads: vec!["a/b".to_string(), "main".to_string()],
        };
        assert_eq!(shared_refs(&repo), expected);
    }

    #[test]
    fn a_deleted_branch_changes_the_worktree_key() {
        let dir = scratch("key-heads");
        let repo = repo_with_commit(&dir);
        git(&repo, &["branch", "a"]);
        let worktree = list_worktrees(&repo).unwrap().remove(0);
        let before = worktree_key(&worktree, &shared_refs(&repo), &[]);

        git(&repo, &["branch", "-D", "a"]);

        assert_ne!(worktree_key(&worktree, &shared_refs(&repo), &[]), before);
    }

    #[test]
    fn repo_of_gives_the_main_worktree_for_a_linked_worktree() {
        let dir = scratch("repo-of");
        let repo = repo_with_commit(&dir);
        git(&repo, &["worktree", "add", "-q", "../wt", "-b", "a"]);
        std::fs::create_dir_all(dir.join("wt/sub")).unwrap();
        let outside = dir.join("outside");
        std::fs::create_dir_all(&outside).unwrap();

        assert_eq!(repo_of(&dir.join("wt/sub")), Some(repo.canonicalize().unwrap()));
        assert_eq!(repo_of(&outside), None);
    }

    #[test]
    fn progress_takes_only_two_counts_from_a_script_that_succeeds() {
        let folder = scratch("progress");
        let script = folder.join("progress.sh");
        let measure = |body: &str, timeout: Duration| {
            std::fs::write(&script, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
            block_on(progress(&script, &folder, "/p.md", timeout))
        };

        assert_eq!(measure("echo 3 7", PROGRESS_TIMEOUT), Some((3, 7)));
        assert_eq!(measure("echo 3", PROGRESS_TIMEOUT), None);
        assert_eq!(measure("echo 3 7 9", PROGRESS_TIMEOUT), None);
        assert_eq!(measure("echo three 7", PROGRESS_TIMEOUT), None);
        assert_eq!(measure("echo 3 7; exit 1", PROGRESS_TIMEOUT), None);
        assert_eq!(measure("sleep 5; echo 3 7", Duration::from_millis(200)), None);
        assert_eq!(
            block_on(progress(&folder.join("none.sh"), &folder, "/p.md", PROGRESS_TIMEOUT)),
            None
        );
    }

    #[test]
    fn has_commits_since_finds_an_own_commit_at_or_after_the_time() {
        let (_scratch, _, clone) = origin_and_clones("commits-since");
        let trunk_time: i64 = git(&clone, &["log", "-1", "--format=%at"]).parse().unwrap();
        let no_own_commit = has_commits_since(&clone, 0);
        std::fs::write(clone.join("g"), "two\n").unwrap();
        git(&clone, &["add", "g"]);
        git(&clone, &["commit", "-q", "-m", "two"]);
        let time: i64 = git(&clone, &["log", "-1", "--format=%at"]).parse().unwrap();

        assert!(!no_own_commit, "a trunk commit at {trunk_time} counts");
        assert!(has_commits_since(&clone, time));
        assert!(!has_commits_since(&clone, time + 1));
        assert!(!has_commits_since(&repo_with_commit(&scratch("commits-no-origin")), 0));
    }

    #[test]
    fn file_time_of_a_missing_file_is_none() {
        assert_eq!(file_time("/no/such/file"), None);
        assert!(file_time(env!("CARGO_MANIFEST_DIR")).is_some());
    }
}
