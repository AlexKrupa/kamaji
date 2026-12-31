//! Thin `git` and `git-spice` calls, and pure parsers.

use std::collections::{BTreeMap, HashMap};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use crate::core::conflicts::WorkTip;
use crate::core::worktrees::{SpiceBranch, parse_spice_log};
use crate::interval::is_network_error;
use crate::platform::{output_of, shasum12};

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
    /// The commit of each local branch.
    pub heads: BTreeMap<String, String>,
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
    Ok(present(registered_worktrees(repo)?))
}

/// Also the worktrees whose folder is gone, until `git worktree prune`.
fn registered_worktrees(repo: &Path) -> Result<Vec<Worktree>, String> {
    let text = git(repo, &["worktree", "list", "--porcelain"])?;
    Ok(parse_worktree_list(&text))
}

fn present(registered: Vec<Worktree>) -> Vec<Worktree> {
    registered
        .into_iter()
        .filter_map(|worktree| {
            let path = std::fs::canonicalize(&worktree.path).ok()?;
            Some(Worktree { path, ..worktree })
        })
        .collect()
}

/// The inode, size, and modification time in seconds and nanoseconds.
type FileStamp = (u64, u64, i64, i64);

/// Git writes a ref to a new file and renames it, so each write changes the inode or the time.
type RefFiles = BTreeMap<PathBuf, FileStamp>;

fn ref_files(repo: &Path) -> RefFiles {
    let mut files = RefFiles::new();
    let Some(git_dir) = git_dir(repo) else {
        return files;
    };
    for name in [
        "HEAD",
        "packed-refs",
        "refs/heads",
        "refs/spice",
        "refs/remotes/origin",
        "reftable",
    ] {
        add_files(&git_dir.join(name), &mut files);
    }
    let worktrees = std::fs::read_dir(git_dir.join("worktrees"));
    for worktree in worktrees.into_iter().flatten().flatten() {
        for name in ["HEAD", "gitdir", "reftable"] {
            add_files(&worktree.path().join(name), &mut files);
        }
    }
    files
}

/// None for a `.git` file: the git folder is in a different place.
fn git_dir(repo: &Path) -> Option<PathBuf> {
    let dot_git = repo.join(".git");
    match std::fs::metadata(&dot_git) {
        Ok(meta) => meta.is_dir().then_some(dot_git),
        Err(_) => Some(repo.to_path_buf()),
    }
}

fn add_files(path: &Path, files: &mut RefFiles) {
    let Ok(meta) = std::fs::metadata(path) else {
        return;
    };
    if meta.is_dir() {
        for entry in std::fs::read_dir(path).into_iter().flatten().flatten() {
            add_files(&entry.path(), files);
        }
    } else {
        let stamp = (meta.ino(), meta.size(), meta.mtime(), meta.mtime_nsec());
        files.insert(path.to_path_buf(), stamp);
    }
}

struct RepoRead {
    files: RefFiles,
    registered: Vec<Worktree>,
    refs: SharedRefs,
}

/// Runs git again for a repo only after a change of the files of its worktrees and refs.
#[derive(Default)]
pub struct RepoReads(Mutex<HashMap<PathBuf, RepoRead>>);

impl RepoReads {
    pub fn read(&self, repo: &Path) -> Result<(Vec<Worktree>, SharedRefs), String> {
        // Before the git calls: a write during them gives a new read at the next call.
        let files = ref_files(repo);
        if let Some(last) = self.reads().get(repo)
            && !files.is_empty()
            && last.files == files
        {
            return Ok((present(last.registered.clone()), last.refs.clone()));
        }
        let registered = registered_worktrees(repo)?;
        let refs = read_refs(repo)?;
        let read = RepoRead {
            files,
            registered: registered.clone(),
            refs: refs.clone(),
        };
        self.reads().insert(repo.to_path_buf(), read);
        Ok((present(registered), refs))
    }

    fn reads(&self) -> MutexGuard<'_, HashMap<PathBuf, RepoRead>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// For a folder with no `repo_of`. A `.git` entry is a repo that git cannot read, for example a
/// worktree whose repo was moved.
pub fn is_outside_git(folder: &Path) -> bool {
    let has_git_entry = |folder: &Path| folder.join(".git").exists();
    folder
        .canonicalize()
        .is_ok_and(|folder| !folder.ancestors().any(has_git_entry))
}

/// The main worktree is the first entry of the list, also when the folder is in a linked worktree.
pub fn repo_of(folder: &Path) -> Option<PathBuf> {
    let worktrees = list_worktrees(folder).ok()?;
    worktrees.into_iter().next().map(|worktree| worktree.path)
}

/// Increase it for a new field of the read: each worktree then gets one new read.
const READ_VERSION: u32 = 3;

/// A new HEAD, branch, git-spice data, `origin/HEAD`, local branch name, branch of `stack_branches`,
/// or head of a branch of `merged_branches` changes the key.
pub fn worktree_key(
    worktree: &Worktree,
    refs: &SharedRefs,
    stack_branches: &[String],
    merged_branches: &[String],
) -> String {
    let text = |value: &Option<String>| value.clone().unwrap_or_default();
    let names: Vec<&str> = refs.heads.keys().map(String::as_str).collect();
    let merged_heads: Vec<&str> = merged_branches
        .iter()
        .filter_map(|branch| refs.heads.get(branch).map(String::as_str))
        .collect();
    format!(
        "{READ_VERSION} {} {} {} {} {} {} {}",
        text(&worktree.head),
        text(&worktree.branch),
        text(&refs.spice),
        text(&refs.origin_trunk),
        shasum12(&names.join("\n")),
        stack_branches.join(" "),
        merged_heads.join(" ")
    )
}

/// None for a missing file.
pub fn file_time(path: &str) -> Option<i64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    let seconds = modified.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    i64::try_from(seconds).ok()
}

/// The trunk and a detached HEAD give none.
pub fn work_branch(folder: &Path) -> Option<String> {
    let branch = git(folder, &["branch", "--show-current"]).ok()?.trim().to_string();
    let trunk = shared_refs(folder).trunk;
    (!branch.is_empty() && trunk.as_deref() != Some(branch.as_str())).then_some(branch)
}

/// No refs after an error.
pub fn shared_refs(repo: &Path) -> SharedRefs {
    read_refs(repo).unwrap_or_default()
}

fn read_refs(repo: &Path) -> Result<SharedRefs, String> {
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
    )?;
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
            _ => {
                let branch = name.strip_prefix("refs/heads/");
                refs.heads
                    .extend(branch.map(|branch| (branch.to_string(), object.to_string())));
            }
        }
    }
    Ok(refs)
}

#[derive(Debug)]
pub enum FetchError {
    Network(String),
    Other(String),
}

/// A connection that a system sleep broke can hang for hours.
pub const FETCH_TIMEOUT: Duration = Duration::from_secs(120);

pub async fn fetch(repo: &Path, remote: &str, branch: &str, timeout: Duration) -> Result<(), FetchError> {
    git_fetch(repo, &[remote, branch], timeout).await
}

/// The agent needs only the commits: the fetch writes no ref and no `FETCH_HEAD`.
pub async fn fetch_head(repo: &Path, head_ref: &str, timeout: Duration) -> Result<(), FetchError> {
    git_fetch(repo, &["--no-write-fetch-head", "origin", head_ref], timeout).await
}

/// No prompt for credentials: the daemon has no terminal. At the timeout, the fetch and its child
/// processes stop.
async fn git_fetch(repo: &Path, args: &[&str], timeout: Duration) -> Result<(), FetchError> {
    let mut command = tokio::process::Command::new("git");
    command
        .arg("-C")
        .arg(repo)
        .args(["fetch", "-q"])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0");
    let output = output_of(command, timeout)
        .await
        .map_err(|error| FetchError::Other(format!("git fetch: {error}")))?
        .ok_or_else(|| FetchError::Network(format!("git fetch: timed out after {} s", timeout.as_secs())))?;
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

/// The files of a merge of `top` into `base` that conflict. With `merge_base`, only the commits of
/// `top` that are not in `merge_base` count.
pub fn conflict(folder: &Path, base: &str, merge_base: Option<&str>, top: &str) -> Result<Vec<String>, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(["merge-tree", "--write-tree", "--name-only", "--no-messages"])
        .args(merge_base.map(|commit| format!("--merge-base={commit}")))
        .args([base, top])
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

/// After a squash merge of a base, a plain merge gives a false conflict with a tip that has the
/// squash commit. So the merge with each base as the merge base must conflict too.
pub fn tip_conflict(folder: &Path, tips: [&WorkTip; 2]) -> Result<Vec<String>, String> {
    let [first, second] = tips;
    let mut files = conflict(folder, &first.head, None, &second.head)?;
    for base in [&first.base, &second.base].into_iter().flatten() {
        if files.is_empty() {
            break;
        }
        files = conflict(folder, &first.head, Some(base), &second.head)?;
    }
    Ok(files)
}

/// The same in each worktree. `pr_of_url` gives the PR number of the URL of a change.
pub fn spice_log(worktree: &Path, pr_of_url: &dyn Fn(&str) -> Option<u64>) -> Result<Vec<SpiceBranch>, String> {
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
        true => Ok(parse_spice_log(&String::from_utf8_lossy(&output.stdout), pr_of_url)),
        false => Err(format!(
            "git-spice log: {}",
            String::from_utf8_lossy(&output.stderr).trim_end()
        )),
    }
}

struct CommitRead {
    key: String,
    time: i64,
    has_commits: bool,
}

#[derive(Default)]
pub struct CommitReads(Mutex<HashMap<PathBuf, CommitRead>>);

impl CommitReads {
    /// `key` is the `worktree_key`: it changes with HEAD and `origin/HEAD`. The answer for an empty
    /// key is not saved. A failed `git log` counts as no commits.
    pub fn has_commits_since(&self, worktree: &Path, key: &str, time: i64) -> bool {
        if let Some(last) = self.reads().get(worktree)
            && (last.key.as_str(), last.time) == (key, time)
        {
            return last.has_commits;
        }
        let Ok(has_commits) = has_commits_since(worktree, time) else {
            return false;
        };
        if !key.is_empty() {
            let read = CommitRead {
                key: key.to_string(),
                time,
                has_commits,
            };
            self.reads().insert(worktree.to_path_buf(), read);
        }
        has_commits
    }

    fn reads(&self) -> MutexGuard<'_, HashMap<PathBuf, CommitRead>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Uses the author time because a rebase keeps it.
fn has_commits_since(worktree: &Path, time: i64) -> Result<bool, String> {
    let args = ["log", "--format=%at", "HEAD", "--not", "refs/remotes/origin/HEAD"];
    let text = git(worktree, &args)?;
    Ok(text
        .lines()
        .filter_map(|line| line.trim().parse::<i64>().ok())
        .any(|author_time| author_time >= time))
}

/// The time of the newest own commit of a branch whose head is on the trunk of `origin`. A new
/// branch with no commits also has its head there, but its reflog has no own commit.
pub fn merged_commit_time(worktree: &Path, branch: &str) -> Option<i64> {
    let is_on_trunk = |commit: &str| is_ancestor(worktree, commit, "refs/remotes/origin/HEAD");
    let reference = format!("refs/heads/{branch}");
    if !is_on_trunk(&reference) {
        return None;
    }
    let entries = reflog(worktree, &reference);
    let mut has_dropped = false;
    for (index, entry) in entries.iter().enumerate() {
        let time = match entry.is_creation() {
            true => detached_commit_time(worktree, branch, &entry.commit),
            false => entry.own_commit_time(),
        };
        // A commit that a reset dropped is not on the trunk. The old commit of a restack is also not there,
        // but it counts.
        if time.is_some() && (!has_dropped || is_on_trunk(&entry.commit)) {
            return time;
        }
        if !has_dropped && entry.is_reset() {
            has_dropped = entries.get(index + 1).is_some_and(|older| !is_on_trunk(&older.commit));
        }
    }
    None
}

/// `git-spice branch create` commits on a detached HEAD, creates the branch there, and checks it
/// out. Only the reflog of HEAD has this commit.
fn detached_commit_time(worktree: &Path, branch: &str, commit: &str) -> Option<i64> {
    let checkout = format!("checkout: moving from {commit} to {branch}");
    let entries = reflog(worktree, "HEAD");
    entries.windows(2).find_map(|pair| {
        let [entry, older] = pair else { return None };
        older.own_commit_time().filter(|_| entry.message == checkout)
    })
}

struct ReflogEntry {
    /// The head after the action.
    commit: String,
    time: i64,
    message: String,
}

impl ReflogEntry {
    /// `line` is `<commit> <reference>@{<time>} <message>`.
    fn parse(line: &str) -> Option<ReflogEntry> {
        let (commit, rest) = line.split_once(' ')?;
        let (time, message) = rest.split_once("@{")?.1.split_once('}')?;
        Some(ReflogEntry {
            commit: commit.to_string(),
            time: time.parse().ok()?,
            message: message.trim_start().to_string(),
        })
    }

    /// The actions `branch`, `rebase`, `reset`, `merge`, and `pull` can move a branch with no own
    /// commit.
    fn own_commit_time(&self) -> Option<i64> {
        let action = self.message.split([' ', ':']).next()?;
        let is_own = matches!(action, "commit" | "cherry-pick" | "am" | "revert") || self.is_split();
        is_own.then_some(self.time)
    }

    /// `git-spice branch split` creates a branch only at a commit of the split branch.
    fn is_split(&self) -> bool {
        self.message.ends_with(": create new branch")
    }

    fn is_creation(&self) -> bool {
        self.message.starts_with("branch: Created from ")
    }

    fn is_reset(&self) -> bool {
        self.message.starts_with("reset: ") || self.message.starts_with("branch: Reset to ")
    }
}

/// Newest first.
fn reflog(folder: &Path, reference: &str) -> Vec<ReflogEntry> {
    let args = ["log", "--walk-reflogs", "--date=unix", "--format=%H %gd %gs", reference];
    let text = git(folder, &args).unwrap_or_default();
    text.lines().filter_map(ReflogEntry::parse).collect()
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
        block_on(fetch(repo, "origin", branch, timeout))
    }

    fn push(pusher: &Path, file: &str) {
        std::fs::write(pusher.join(file), "pushed\n").unwrap();
        git(pusher, &["add", file]);
        git(pusher, &["commit", "-q", "-m", file]);
        git(pusher, &["push", "-q", "origin", "main"]);
    }

    #[test]
    fn fetch_head_gets_the_commits() {
        let (_scratch, pusher, clone) = origin_and_clones("pr-head");
        git(&pusher, &["switch", "-q", "-c", "feature"]);
        std::fs::write(pusher.join("g"), "feature\n").unwrap();
        git(&pusher, &["add", "g"]);
        git(&pusher, &["commit", "-q", "-m", "feature"]);
        let head = git(&pusher, &["rev-parse", "HEAD"]);
        git(&pusher, &["push", "-q", "origin", "HEAD:refs/heads/tmp"]);
        let origin = pusher.parent().unwrap().join("origin.git");
        git(&origin, &["update-ref", "refs/pull/5/head", &head]);
        git(&origin, &["update-ref", "-d", "refs/heads/tmp"]);
        fetch_now(&clone, "main", FETCH_TIMEOUT).unwrap();
        let file_before = std::fs::read_to_string(clone.join(".git/FETCH_HEAD")).unwrap();

        block_on(fetch_head(&clone, "refs/pull/5/head", FETCH_TIMEOUT)).unwrap();

        git(&clone, &["cat-file", "-e", &head]);
        assert_eq!(
            std::fs::read_to_string(clone.join(".git/FETCH_HEAD")).unwrap(),
            file_before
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

        assert_eq!(conflict(&clone, "origin/main", None, "b"), Ok(vec!["f".to_string()]));
        assert_eq!(conflict(&clone, "origin/main", None, "c"), Ok(Vec::new()));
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

        assert_eq!(
            conflict(&clone, "origin/main", None, "upper"),
            Ok(vec!["f".to_string()])
        );
        assert_eq!(conflict(&clone, "origin/main", Some("lower"), "upper"), Ok(Vec::new()));
    }

    #[test]
    fn tip_conflict_leaves_out_a_merged_branch_below() {
        let dir = scratch("tip-conflict");
        let repo = repo_with_commit(&dir);
        commit_f(&repo, "1\n2\n3\n4\n5\n");
        let commit_on = |branch: &str, start: &str, text: &str| {
            git(&repo, &["switch", "-q", "-c", branch, start]);
            commit_f(&repo, text);
        };
        commit_on("lower", "main", "1\nB\n3\n4\n5\n");
        commit_on("upper", "lower", "1\nC\n3\n4\n5\n");
        commit_on("before-merge", "main", "1\n2\n3\n4\nE\n");
        commit_on("squash", "main", "1\nB\n3\n4\n5\n");
        commit_on("after-merge", "squash", "1\nB\n3\n4\nE\n");
        commit_on("same-line", "squash", "1\nD\n3\n4\n5\n");
        let tip = |branch: &str, base: Option<&str>| WorkTip {
            branch: branch.to_string(),
            head: git(&repo, &["rev-parse", branch]),
            base: base.map(|base| git(&repo, &["rev-parse", base])),
        };
        let upper = tip("upper", Some("lower"));

        for (other, files) in [("before-merge", &[][..]), ("after-merge", &[]), ("same-line", &["f"])] {
            let other_tip = tip(other, None);
            assert_eq!(tip_conflict(&repo, [&upper, &other_tip]).unwrap(), files, "{other}");
            assert_eq!(tip_conflict(&repo, [&other_tip, &upper]).unwrap(), files, "{other}");
        }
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
            heads: BTreeMap::from([("main".to_string(), head.clone())]),
            ..SharedRefs::default()
        };
        assert_eq!(shared_refs(&repo), main_only);
        assert!(read_refs(&dir).is_err());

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
            origin_trunk: Some(head.clone()),
            heads: BTreeMap::from([("a/b".to_string(), head.clone()), ("main".to_string(), head)]),
        };
        assert_eq!(shared_refs(&repo), expected);
    }

    #[test]
    fn a_deleted_branch_changes_the_worktree_key() {
        let dir = scratch("key-heads");
        let repo = repo_with_commit(&dir);
        git(&repo, &["branch", "a"]);
        let worktree = list_worktrees(&repo).unwrap().remove(0);
        let before = worktree_key(&worktree, &shared_refs(&repo), &[], &[]);

        git(&repo, &["branch", "-D", "a"]);

        assert_ne!(worktree_key(&worktree, &shared_refs(&repo), &[], &[]), before);
    }

    #[test]
    fn a_new_commit_on_a_merged_branch_changes_the_worktree_key() {
        let dir = scratch("key-merged");
        let repo = repo_with_commit(&dir);
        git(&repo, &["worktree", "add", "-q", "../wt", "-b", "a"]);
        let worktree = list_worktrees(&repo).unwrap().remove(0);
        let key = |merged: &[String]| worktree_key(&worktree, &shared_refs(&repo), &[], merged);
        let merged = ["a".to_string()];
        let before = (key(&[]), key(&merged));

        commit_f(&dir.join("wt"), "new\n");

        assert_eq!(key(&[]), before.0);
        assert_ne!(key(&merged), before.1);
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
    fn has_commits_since_finds_an_own_commit_at_or_after_the_time() {
        let (_scratch, _, clone) = origin_and_clones("commits-since");
        let trunk_time: i64 = git(&clone, &["log", "-1", "--format=%at"]).parse().unwrap();
        let no_own_commit = has_commits_since(&clone, 0);
        std::fs::write(clone.join("g"), "two\n").unwrap();
        git(&clone, &["add", "g"]);
        git(&clone, &["commit", "-q", "-m", "two"]);
        let time: i64 = git(&clone, &["log", "-1", "--format=%at"]).parse().unwrap();

        assert_eq!(no_own_commit, Ok(false), "a trunk commit at {trunk_time} counts");
        assert_eq!(has_commits_since(&clone, time), Ok(true));
        assert_eq!(has_commits_since(&clone, time + 1), Ok(false));
        assert!(has_commits_since(&repo_with_commit(&scratch("commits-no-origin")), 0).is_err());
    }

    /// Each git call in the repo fails until the drop.
    struct BrokenConfig {
        config: PathBuf,
        text: String,
    }

    impl BrokenConfig {
        fn new(git_dir: &Path) -> Self {
            let config = git_dir.join("config");
            let text = std::fs::read_to_string(&config).unwrap();
            std::fs::write(&config, "[broken\n").unwrap();
            Self { config, text }
        }
    }

    impl Drop for BrokenConfig {
        fn drop(&mut self) {
            std::fs::write(&self.config, &self.text).unwrap();
        }
    }

    #[test]
    fn commit_reads_run_git_again_only_after_a_new_key_or_time() {
        let (_scratch, _, clone) = origin_and_clones("commit-reads");
        commit_f(&clone, "own\n");
        let reads = CommitReads::default();
        let has_commits = |key: &str, time: i64| reads.has_commits_since(&clone, key, time);
        assert!(has_commits("k1", 0));

        let broken = BrokenConfig::new(&clone.join(".git"));
        assert!(has_commits("k1", 0));
        assert!(!has_commits("k2", 0));
        assert!(!has_commits("k1", 1));
        drop(broken);

        assert!(has_commits("k2", 0), "the failed call is not saved");
        assert!(!has_commits("k2", i64::MAX));
    }

    #[test]
    fn commit_reads_do_not_save_the_answer_of_an_empty_key() {
        let (_scratch, _, clone) = origin_and_clones("commit-reads-empty");
        let reads = CommitReads::default();
        assert!(!reads.has_commits_since(&clone, "", 0));

        commit_f(&clone, "own\n");

        assert!(reads.has_commits_since(&clone, "", 0));
    }

    type FreshRead = (Vec<Worktree>, SharedRefs);

    fn fresh_read(repo: &Path) -> FreshRead {
        (list_worktrees(repo).unwrap(), read_refs(repo).unwrap())
    }

    /// Makes each change, and compares the next read with git.
    fn check_changes(repo: &Path, git_dir: &Path, changes: &[(&str, &dyn Fn())]) {
        let reads = RepoReads::default();
        let mut last = reads.read(repo).unwrap();
        assert_eq!(last, fresh_read(repo));
        for (name, change) in changes {
            change();

            let read = reads.read(repo).unwrap();
            assert_eq!(read, fresh_read(repo), "{name}");
            if *name != "pack" {
                assert_ne!(read, last, "{name} changes nothing");
            }
            let broken = BrokenConfig::new(git_dir);
            assert_eq!(
                reads.read(repo).as_ref(),
                Ok(&read),
                "git runs with no change after: {name}"
            );
            drop(broken);
            last = read;
        }
    }

    fn commit_empty(folder: &Path, message: &str) {
        git(folder, &["commit", "-q", "--allow-empty", "-m", message]);
    }

    /// All changes in a repo whose first worktree is in `folder`.
    fn check_all_changes(repo: &Path, git_dir: &Path, folder: &Path) {
        let run = |args: &[&str]| drop(git(folder, args));
        let base = folder.parent().unwrap();
        let away = base.join("away");
        run(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        run(&["update-ref", "refs/remotes/origin/next", "HEAD"]);
        run(&["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/main"]);

        check_changes(
            repo,
            git_dir,
            &[
                ("commit", &|| commit_empty(folder, "two")),
                ("amend", &|| {
                    run(&["commit", "-q", "--amend", "--allow-empty", "-m", "amended"])
                }),
                ("new branch", &|| run(&["branch", "a"])),
                ("new branch with a slash", &|| run(&["branch", "dev/a"])),
                ("renamed branch", &|| run(&["branch", "-m", "dev/a", "dev/b/c"])),
                ("deleted branch", &|| run(&["branch", "-D", "dev/b/c"])),
                ("checkout", &|| run(&["switch", "-q", "a"])),
                ("detached HEAD", &|| run(&["switch", "-q", "--detach"])),
                ("checkout after a detached HEAD", &|| run(&["switch", "-q", "a"])),
                ("pack", &|| run(&["pack-refs", "--all"])),
                ("commit after the pack", &|| commit_empty(folder, "three")),
                ("deleted packed branch", &|| run(&["branch", "-D", "main"])),
                ("new spice data", &|| run(&["update-ref", "refs/spice/data", "HEAD"])),
                ("next spice data", &|| run(&["update-ref", "refs/spice/data", "HEAD~1"])),
                ("fetched trunk", &|| {
                    run(&["update-ref", "refs/remotes/origin/main", "HEAD"])
                }),
                ("other trunk", &|| {
                    run(&["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/next"]);
                }),
                ("added worktree", &|| {
                    run(&["worktree", "add", "-q", "../wt", "-b", "wt"])
                }),
                ("commit in the worktree", &|| commit_empty(&base.join("wt"), "four")),
                ("checkout in the worktree", &|| {
                    drop(git(&base.join("wt"), &["switch", "-q", "-c", "wt2"]))
                }),
                ("moved worktree", &|| run(&["worktree", "move", "../wt", "../moved"])),
                ("deleted folder", &|| {
                    std::fs::rename(base.join("moved"), &away).unwrap()
                }),
                ("folder comes back", &|| {
                    std::fs::rename(&away, base.join("moved")).unwrap()
                }),
                ("removed worktree", &|| run(&["worktree", "remove", "../moved"])),
            ],
        );
    }

    fn repo_of_format(name: &str, format: &str) -> (Scratch, PathBuf) {
        let dir = scratch(name);
        let repo = dir.join("repo");
        git(
            &dir,
            &["init", "-q", "-b", "main", &format!("--ref-format={format}"), "repo"],
        );
        commit_empty(&repo, "one");
        (dir, repo)
    }

    #[test]
    fn repo_reads_follow_each_change_of_the_files_format() {
        let (_scratch, repo) = repo_of_format("reads-files", "files");

        check_all_changes(&repo, &repo.join(".git"), &repo);
    }

    #[test]
    fn repo_reads_follow_each_change_of_the_reftable_format() {
        let (_scratch, repo) = repo_of_format("reads-reftable", "reftable");

        check_all_changes(&repo, &repo.join(".git"), &repo);
    }

    #[test]
    fn repo_reads_follow_each_change_of_a_bare_repo() {
        for format in ["files", "reftable"] {
            let (dir, _) = repo_of_format(&format!("reads-bare-{format}"), format);
            let bare = dir.join("bare.git");
            let clone = [
                "clone",
                "-q",
                "--bare",
                &format!("--ref-format={format}"),
                "repo",
                "bare.git",
            ];
            git(&dir, &clone);
            git(&bare, &["worktree", "add", "-q", "../first", "-b", "first"]);
            let first = dir.join("first");
            assert_eq!(repo_of(&first), Some(bare.clone()));

            check_all_changes(&bare, &bare, &first);
        }
    }

    #[test]
    fn repo_reads_do_not_save_a_failed_read() {
        let (_scratch, repo) = repo_of_format("reads-failed", "files");
        let reads = RepoReads::default();

        let broken = BrokenConfig::new(&repo.join(".git"));
        assert!(reads.read(&repo).is_err());
        drop(broken);
        assert_eq!(reads.read(&repo), Ok(fresh_read(&repo)));

        commit_empty(&repo, "two");
        let broken = BrokenConfig::new(&repo.join(".git"));
        assert!(reads.read(&repo).is_err());
        drop(broken);
        assert_eq!(reads.read(&repo), Ok(fresh_read(&repo)));
    }

    #[test]
    fn repo_reads_run_git_each_time_for_a_git_file_in_the_main_worktree() {
        let dir = scratch("reads-git-file");
        git(&dir, &["init", "-q", "-b", "main", "--separate-git-dir=data", "repo"]);
        let repo = dir.join("repo");
        std::fs::write(repo.join("HEAD"), "a file of the project\n").unwrap();
        let reads = RepoReads::default();
        commit_empty(&repo, "one");
        assert_eq!(reads.read(&repo), Ok(fresh_read(&repo)));

        commit_empty(&repo, "two");

        assert_eq!(reads.read(&repo), Ok(fresh_read(&repo)));
    }

    fn newest_entry_time(repo: &Path, branch: &str) -> i64 {
        let entry = git(repo, &["log", "-g", "-1", "--date=unix", "--format=%gd", branch]);
        let time = entry.split_once("@{").unwrap().1;
        time.trim_end_matches('}').parse().unwrap()
    }

    #[test]
    fn merged_commit_time_needs_the_merge_on_origin() {
        let (_scratch, _, clone) = origin_and_clones("merged-pushed");
        git(&clone, &["switch", "-q", "-c", "a"]);
        commit_f(&clone, "own\n");
        let time = newest_entry_time(&clone, "a");
        let before_merge = merged_commit_time(&clone, "a");
        git(&clone, &["switch", "-q", "main"]);
        git(&clone, &["merge", "-q", "--ff-only", "a"]);
        let before_push = merged_commit_time(&clone, "a");
        git(&clone, &["push", "-q", "origin", "main"]);
        let after_push = merged_commit_time(&clone, "a");
        git(&clone, &["switch", "-q", "a"]);
        commit_f(&clone, "new\n");

        assert_eq!((before_merge, before_push), (None, None));
        assert_eq!(after_push, Some(time));
        assert_eq!(merged_commit_time(&clone, "a"), None, "a new commit");
        assert_eq!(merged_commit_time(&clone, "missing"), None);
    }

    #[test]
    fn merged_commit_time_skips_a_branch_with_no_own_commit() {
        let (_scratch, pusher, clone) = origin_and_clones("merged-new");
        git(&clone, &["branch", "new"]);
        for branch in ["restacked", "reset", "forwarded"] {
            git(&clone, &["branch", branch]);
        }
        push(&pusher, "g");
        fetch_now(&clone, "main", FETCH_TIMEOUT).unwrap();
        for (branch, args) in [
            ("restacked", ["rebase", "-q", "origin/main"]),
            ("reset", ["reset", "--hard", "origin/main"]),
            ("forwarded", ["merge", "--ff-only", "origin/main"]),
        ] {
            git(&clone, &["switch", "-q", branch]);
            git(&clone, &args);
            assert_eq!(
                git(&clone, &["rev-parse", branch]),
                git(&clone, &["rev-parse", "origin/main"])
            );
        }

        for branch in ["new", "restacked", "reset", "forwarded"] {
            assert_eq!(merged_commit_time(&clone, branch), None, "{branch}");
        }
    }

    #[test]
    fn merged_commit_time_counts_each_way_to_make_a_commit() {
        let (_scratch, _, clone) = origin_and_clones("merged-ways");
        git(&clone, &["switch", "-q", "-c", "source"]);
        std::fs::write(clone.join("g"), "picked\n").unwrap();
        git(&clone, &["add", "g"]);
        git(&clone, &["commit", "-q", "-m", "picked"]);
        git(&clone, &["format-patch", "-1", "-o", "../patch"]);
        let patch = std::fs::read_dir(clone.join("../patch")).unwrap().next().unwrap();
        let patch = patch.unwrap().path().display().to_string();
        let ways: [(&str, &[&str]); 4] = [
            ("picked", &["cherry-pick", "source"]),
            ("mailed", &["am", "-q", &patch]),
            ("amended", &["commit", "-q", "--amend", "-m", "amended"]),
            ("reverted", &["revert", "--no-edit", "HEAD"]),
        ];

        for (branch, args) in ways {
            git(&clone, &["switch", "-q", "-c", branch, "main"]);
            git(&clone, args);
            let time = newest_entry_time(&clone, branch);
            git(&clone, &["push", "-q", "-f", "origin", "HEAD:main"]);

            assert_eq!(merged_commit_time(&clone, branch), Some(time), "{branch}");
        }
    }

    #[test]
    fn merged_commit_time_gives_the_newest_own_commit_and_not_the_restack() {
        let (_scratch, pusher, clone) = origin_and_clones("merged-restack");
        let at = |time: &str, args: &[&str]| {
            let status = Command::new("git")
                .arg("-C")
                .arg(&clone)
                .args(args)
                .env("GIT_COMMITTER_NAME", "T")
                .env("GIT_COMMITTER_EMAIL", "t@example.com")
                .env("GIT_COMMITTER_DATE", format!("{time} +0000"))
                .env("GIT_AUTHOR_NAME", "T")
                .env("GIT_AUTHOR_EMAIL", "t@example.com")
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        };
        at("1000000000", &["switch", "-q", "-c", "a"]);
        at("1000000001", &["commit", "-q", "--allow-empty", "-m", "first"]);
        at("1000000002", &["commit", "-q", "--allow-empty", "-m", "second"]);
        push(&pusher, "g");
        fetch_now(&clone, "main", FETCH_TIMEOUT).unwrap();
        at("1000000003", &["rebase", "-q", "origin/main"]);
        git(&clone, &["branch", "-f", "main", "a"]);
        git(&clone, &["push", "-q", "origin", "main"]);

        assert_eq!(newest_entry_time(&clone, "a"), 1_000_000_003);
        assert_eq!(merged_commit_time(&clone, "a"), Some(1_000_000_002));
    }

    #[test]
    fn merged_commit_time_counts_the_commit_that_git_spice_makes_before_the_branch() {
        let (_scratch, _, clone) = origin_and_clones("merged-spice");
        git(&clone, &["switch", "-q", "--detach"]);
        commit_f(&clone, "own\n");
        let time = newest_entry_time(&clone, "HEAD");
        git(&clone, &["branch", "a"]);
        git(&clone, &["switch", "-q", "a"]);
        git(&clone, &["switch", "-q", "--detach"]);
        git(&clone, &["switch", "-q", "a"]);
        git(&clone, &["switch", "-q", "-c", "empty"]);
        let reason = "git-spice: create new branch";
        git(&clone, &["update-ref", "-m", reason, "refs/heads/split", "a"]);
        git(&clone, &["push", "-q", "origin", "a:main"]);

        assert_eq!(merged_commit_time(&clone, "a"), Some(time));
        assert_eq!(merged_commit_time(&clone, "empty"), None);
        assert!(merged_commit_time(&clone, "split").is_some());
    }

    #[test]
    fn merged_commit_time_skips_a_commit_that_a_reset_dropped() {
        let (_scratch, _, clone) = origin_and_clones("merged-dropped");
        for branch in ["dropped", "moved", "kept"] {
            git(&clone, &["switch", "-q", "-c", branch, "main"]);
            commit_f(&clone, branch);
        }
        let time = newest_entry_time(&clone, "kept");
        git(&clone, &["push", "-q", "origin", "kept:main"]);
        commit_f(&clone, "dropped\n");
        git(&clone, &["reset", "-q", "--keep", "HEAD^"]);
        git(&clone, &["branch", "-f", "moved", "main"]);
        git(&clone, &["switch", "-q", "dropped"]);
        git(&clone, &["reset", "-q", "--soft", "HEAD^"]);

        assert_eq!(merged_commit_time(&clone, "dropped"), None);
        assert_eq!(merged_commit_time(&clone, "moved"), None);
        assert_eq!(merged_commit_time(&clone, "kept"), Some(time));
    }

    #[test]
    fn merged_commit_time_stays_after_a_reset_to_a_newer_trunk() {
        let (_scratch, pusher, clone) = origin_and_clones("merged-reset");
        git(&clone, &["switch", "-q", "-c", "a"]);
        commit_f(&clone, "own\n");
        let time = newest_entry_time(&clone, "a");
        git(&clone, &["push", "-q", "origin", "a:main"]);
        git(&pusher, &["pull", "-q", "--ff-only"]);
        push(&pusher, "g");
        fetch_now(&clone, "main", FETCH_TIMEOUT).unwrap();

        git(&clone, &["reset", "-q", "--keep", "origin/main"]);

        assert_eq!(merged_commit_time(&clone, "a"), Some(time));
    }

    #[test]
    fn merged_commit_time_needs_the_trunk_of_origin() {
        let dir = scratch("merged-no-origin");
        let repo = repo_with_commit(&dir);
        git(&repo, &["switch", "-q", "-c", "a"]);
        commit_f(&repo, "own\n");
        git(&repo, &["branch", "-f", "main", "a"]);

        assert_eq!(merged_commit_time(&repo, "a"), None);
    }

    #[test]
    fn file_time_of_a_missing_file_is_none() {
        assert_eq!(file_time("/no/such/file"), None);
        assert!(file_time(env!("CARGO_MANIFEST_DIR")).is_some());
    }
}
