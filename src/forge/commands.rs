//! The commands of the agents and of `work-start.sh`: `kamaji pr` and `kamaji ci`. They only read the
//! forge and need no daemon.
//! Exit codes: 0 ok, 1 other error, 2 no such PR, 3 more than one open PR, 4 no forge CLI or no
//! permission, 5 network error or rate limit.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use super::failure::{Failure, NETWORK, finish};
use super::kind::{ForgeKind, kind_of_repo, kind_of_url};
use super::{NoForge, github, gitlab, remote_name};
use crate::core::role::Role;
use crate::key::digits;
use crate::local::{FETCH_TIMEOUT, FetchError, fetch, git, list_worktrees};

const NO_PR: i32 = 2;
const SEVERAL_PRS: i32 = 3;

pub async fn pr(args: Vec<String>) -> i32 {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    finish(match args[..] {
        ["show", target] if !target.is_empty() => show(Path::new("."), target).await,
        ["fetch", branch] if !branch.is_empty() => move_to_remote(Path::new("."), branch).await,
        ["role", branch] if !branch.is_empty() => role(Path::new("."), branch).await,
        ["merged", branch, commit] if !branch.is_empty() && is_commit(commit) => {
            merged(Path::new("."), branch, commit).await
        }
        _ => Err(Failure::other(
            "usage: kamaji pr show <URL | number | branch>, kamaji pr fetch <branch>, \
             kamaji pr role <branch>, or kamaji pr merged <branch> <commit SHA>",
        )),
    })
}

pub async fn ci(args: Vec<String>) -> i32 {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    finish(match args[..] {
        ["failed-logs", id] if digits(id) || is_commit(id) => failed_logs(Path::new("."), id).await,
        _ => Err(Failure::other("usage: kamaji ci failed-logs <id>")),
    })
}

pub fn is_commit(id: &str) -> bool {
    id.len() == 40 && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn no_forge(reason: String) -> Failure {
    Failure::other(NoForge::Unsupported(reason).to_string())
}

async fn show(repo: &Path, target: &str) -> Result<String, Failure> {
    // A URL can be of another project, and of another forge.
    let kind = match target.starts_with("http://") || target.starts_with("https://") {
        true => kind_of_url(target),
        false => kind_of_repo(repo),
    };
    let pr = match kind.map_err(no_forge)? {
        ForgeKind::Gitlab => gitlab::commands::show(repo, target).await?,
        ForgeKind::Github => github::commands::show(repo, target).await?,
    };
    Ok(serde_json::to_string_pretty(&pr).expect("a PR serializes"))
}

/// The role of a worktree with the open PR of `branch`.
async fn role(repo: &Path, branch: &str) -> Result<String, Failure> {
    let config = crate::config::load(repo).map_err(|error| Failure::other(error.to_string()))?;
    let (author, me) = match kind_of_repo(repo).map_err(no_forge)? {
        ForgeKind::Gitlab => (
            gitlab::commands::show(repo, branch).await?.author,
            gitlab::commands::user(repo).await?,
        ),
        ForgeKind::Github => (
            github::commands::author(repo, branch).await?,
            github::commands::user().await?,
        ),
    };
    let role = match author {
        Some(author) if author.eq_ignore_ascii_case(&me) => Role::Mine,
        Some(author) if config.bots.contain(&author) => Role::Bot,
        Some(_) => Role::Theirs,
        None => Role::Mine,
    };
    Ok(role.as_str().to_string())
}

/// The number of the merged PR of `branch` whose head is `commit`. The forge keeps the head, so a
/// local branch at `commit` has nothing that is only local.
async fn merged(repo: &Path, branch: &str, commit: &str) -> Result<String, Failure> {
    let (number, noun) = match kind_of_repo(repo).map_err(no_forge)? {
        ForgeKind::Gitlab => (gitlab::commands::merged(repo, branch, commit).await?, "MR"),
        ForgeKind::Github => (github::commands::merged(repo, branch, commit).await?, "PR"),
    };
    let missing = || {
        Failure::new(
            NO_PR,
            format!("no merged {noun} of branch '{branch}' with the head {commit}"),
        )
    };
    number.map(|number| number.to_string()).ok_or_else(missing)
}

/// The failed jobs as JSON, then the parts of the log of each job whose failure reason does not
/// show the cause.
async fn failed_logs(repo: &Path, id: &str) -> Result<String, Failure> {
    match kind_of_repo(repo).map_err(no_forge)? {
        ForgeKind::Gitlab if is_commit(id) => Err(Failure::other(format!("not a pipeline id: {id}"))),
        ForgeKind::Gitlab => gitlab::commands::failed_logs(repo, id).await,
        ForgeKind::Github => github::commands::failed_logs(repo, id).await,
    }
}

#[derive(Serialize)]
pub(super) struct ShownPr {
    pub number: u64,
    pub title: String,
    pub project_path: String,
    pub source_branch: String,
    pub target_branch: String,
    pub web_url: String,
    /// `opened`, `merged`, or `closed`.
    pub state: String,
    pub draft: bool,
    pub labels: Vec<String>,
    pub author: Option<String>,
    pub assignees: Vec<String>,
    /// A `CiStatus`, or `none`.
    pub ci_status: String,
    pub description: String,
}

/// An open PR of a branch, with the field names of both forges. A GitHub answer also has `url`, which
/// is the URL of the API.
#[derive(Deserialize)]
pub(super) struct BranchPr {
    #[serde(alias = "iid")]
    pub number: u64,
    pub title: String,
    #[serde(alias = "html_url")]
    pub web_url: String,
}

/// The number of the only open PR of `branch`.
pub(super) fn only_pr(kind: ForgeKind, branch: &str, open: &[BranchPr]) -> Result<u64, Failure> {
    let noun = match kind {
        ForgeKind::Gitlab => "MR",
        ForgeKind::Github => "PR",
    };
    match open {
        [] => Err(Failure::new(NO_PR, format!("no open {noun} for branch '{branch}'"))),
        [pr] => Ok(pr.number),
        prs => {
            let prefix = kind.pr_prefix();
            let lines: String = prs
                .iter()
                .map(|pr| format!("\n  {prefix}{}: {} ({})", pr.number, pr.title, pr.web_url))
                .collect();
            let text = format!("more than one open {noun} for branch '{branch}':{lines}");
            Err(Failure::new(SEVERAL_PRS, text))
        }
    }
}

/// Moves the local branch to the remote tip, with no checkout in the current worktree. Local commits
/// that are not on the remote stay.
async fn move_to_remote(repo: &Path, branch: &str) -> Result<String, Failure> {
    git(repo, &["rev-parse", "--git-dir"]).map_err(|_| Failure::other("not in a git repo"))?;
    let remote = remote_name(repo).ok_or_else(|| Failure::other("no git remote in the current folder"))?;
    fetch(repo, &remote, branch, FETCH_TIMEOUT)
        .await
        .map_err(|error| match error {
            FetchError::Network(text) => Failure::new(NETWORK, text),
            FetchError::Other(text) => Failure::other(text),
        })?;

    let tip = format!("{remote}/{branch}");
    let local_ref = format!("refs/heads/{branch}");
    let remote_ref = format!("refs/remotes/{tip}");
    let is_ancestor = |old: &str, new: &str| git(repo, &["merge-base", "--is-ancestor", old, new]).is_ok();
    if git(repo, &["show-ref", "--verify", "--quiet", &local_ref]).is_err() {
        git(repo, &["branch", "--quiet", "--track", branch, &tip]).map_err(Failure::other)?;
    } else if !is_ancestor(&remote_ref, &local_ref) {
        // Only for new remote commits: git refuses even a move to the same commit, for example during
        // a rebase of the branch.
        if !is_ancestor(&local_ref, &remote_ref) {
            return Err(Failure::other(format!(
                "local {branch} and {tip} diverged, reconcile them and re-run"
            )));
        }
        match checkout_of(repo, branch)? {
            Some(checkout) => {
                git(&checkout, &["merge", "--ff-only", "--quiet", &tip]).map_err(|error| {
                    let checkout = checkout.display();
                    Failure::other(format!(
                        "could not fast-forward {branch} in {checkout} to {tip}: {error}"
                    ))
                })?;
            }
            None => {
                git(repo, &["branch", "--quiet", "--force", branch, &tip]).map_err(Failure::other)?;
            }
        }
    }
    Ok(serde_json::json!({ "remote": remote, "source_branch": branch }).to_string())
}

fn checkout_of(repo: &Path, branch: &str) -> Result<Option<PathBuf>, Failure> {
    let worktrees = list_worktrees(repo).map_err(Failure::other)?;
    let checkout = worktrees
        .into_iter()
        .find(|worktree| worktree.branch.as_deref() == Some(branch));
    Ok(checkout.map(|worktree| worktree.path))
}

static HOT_LINE: LazyLock<Regex> = LazyLock::new(|| {
    let words = "error|fail(ed|ure)?|exception|fatal|panic|traceback|killed|exited with code [^0]";
    Regex::new(&format!(r"(?i)(^|\s|##\[)({words})")).expect("a valid regex")
});

static COLOR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[[0-9;]*[A-Za-z]").expect("a valid regex"));

const TAIL_LINES: usize = 200;
const HOT_LINES: usize = 60;

/// The file and the text of a log, or the error text.
pub(super) type SavedLog = Result<(PathBuf, String), String>;

/// Saves the log to a file, so that an agent can read more than the signals.
pub(super) fn save_log(name: &str, log: String) -> SavedLog {
    if log.is_empty() {
        return Err("it is empty".to_string());
    }
    let path = std::env::temp_dir().join(name);
    std::fs::write(&path, &log).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok((path, log))
}

/// How a forge marks the start of a command in a log.
pub(super) struct CommandMark {
    pub pattern: &'static LazyLock<Regex>,
    pub shown: &'static str,
}

/// The part of a log with the title `title`. `noun` is the word of the forge for a log. A missing log
/// must not hide the others.
pub(super) fn shown_log(title: &str, noun: &str, saved: SavedLog, mark: &CommandMark) -> String {
    let text = match saved {
        Ok((path, log)) => format!("== {noun}: {} ==\n\n{}", path.display(), signals(&log, mark)),
        Err(message) => format!("(no {noun}: {message})"),
    };
    format!("\n\n== {title} ==\n{text}")
}

/// The line numbers are for a look at the saved file.
fn signals(log: &str, mark: &CommandMark) -> String {
    let lines: Vec<&str> = log.split('\n').collect();
    let matches = |pattern: &Regex| -> Vec<String> {
        let numbered = lines.iter().enumerate();
        numbered
            .filter(|(_, line)| pattern.is_match(line))
            .map(|(index, line)| format!("{}:{line}", index + 1))
            .collect()
    };
    let section = |lines: &[String]| match lines.is_empty() {
        true => "(none)".to_string(),
        false => lines.join("\n"),
    };
    let hot = matches(&HOT_LINE);
    let steps: Vec<String> = matches(mark.pattern)
        .iter()
        .map(|line| COLOR.replace_all(line, "").into_owned())
        .collect();
    format!(
        "== tail (last {TAIL_LINES}) ==\n{}\n\n== hot lines (line:match, last {HOT_LINES}) ==\n{}\n\n\
         == step boundaries ({}) ==\n{}",
        lines[lines.len().saturating_sub(TAIL_LINES)..].join("\n"),
        section(&hot[hot.len().saturating_sub(HOT_LINES)..]),
        mark.shown,
        section(&steps),
    )
}
