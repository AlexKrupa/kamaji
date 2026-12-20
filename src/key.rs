use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::core::role::Role;
use crate::local::git;
use crate::paths::home;
use crate::platform::shasum12;

pub fn repo_slug(repo: &Path) -> Result<String, String> {
    let script = home().join(".config/agents/bin/repo-slug.sh");
    let output = Command::new(&script)
        .current_dir(repo)
        .stderr(Stdio::inherit())
        .output()
        .map_err(|error| format!("{}: {error}", script.display()))?;
    match output.status.success() {
        true => Ok(String::from_utf8_lossy(&output.stdout).trim_end().to_string()),
        false => Err(format!("{} failed in {}", script.display(), repo.display())),
    }
}

pub fn worktree_top(repo: &Path) -> Result<PathBuf, String> {
    let top =
        git(repo, &["rev-parse", "--show-toplevel"]).map_err(|_| format!("not a git worktree: {}", repo.display()))?;
    Ok(PathBuf::from(top.trim_end()))
}

/// The worktree hash keeps the key of a `mine` watch apart from the hub watch of the same repo.
pub fn author_key(slug: &str, top: &Path) -> String {
    format!("{slug}-{}", shasum12(&top.to_string_lossy()))
}

pub fn review_key(author: &str, number: u64) -> String {
    format!("{author}-review-{number}")
}

pub fn digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

/// The key of a `--review` watch. A role switch keeps it.
pub fn is_review_key(key: &str) -> bool {
    key.rsplit_once("-review-")
        .is_some_and(|(author, number)| digits(number) && is_worktree_key(author))
}

pub fn is_worktree_key(key: &str) -> bool {
    let key = match key.rsplit_once("-review-") {
        Some((front, number)) if digits(number) => front,
        _ => key,
    };
    key.len() > 13
        && key.as_bytes()[key.len() - 13] == b'-'
        && key[key.len() - 12..]
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// `review` is the PR number of a `--review` watch. The key comes from it and not from the role:
/// a watch keeps its key when its role changes. `top` is the worktree.
pub fn key_of(slug: &str, top: &Path, role: Role, review: Option<u64>) -> String {
    match (role, review) {
        (Role::Hub, _) => slug.to_string(),
        (_, Some(number)) => review_key(&author_key(slug, top), number),
        (_, None) => author_key(slug, top),
    }
}

pub fn watch_key(repo: &Path, role: Role, review: Option<u64>) -> Result<String, String> {
    Ok(key_of(&repo_slug(repo)?, &worktree_top(repo)?, role, review))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::Command;

    fn temp_repo(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("watchd-key-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo = dir.join("app");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| {
            assert!(
                Command::new("git")
                    .arg("-C")
                    .arg(&repo)
                    .args(args)
                    .status()
                    .unwrap()
                    .success()
            );
        };
        git(&["init", "-q"]);
        git(&["remote", "add", "origin", "https://gitlab.example.com/group/app.git"]);
        repo.canonicalize().unwrap()
    }

    fn hash(path: &Path) -> String {
        let mut child = Command::new("shasum")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        std::io::Write::write_all(child.stdin.as_mut().unwrap(), path.to_str().unwrap().as_bytes()).unwrap();
        String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()[..12].to_string()
    }

    #[test]
    fn watch_key_is_the_slug_then_the_worktree_hash_then_the_reviewed_pr() {
        let repo = temp_repo("match");
        let author = format!("app-{}", hash(&repo));
        assert_eq!(watch_key(&repo, Role::Hub, None).unwrap(), "app");
        assert_eq!(watch_key(&repo, Role::Mine, None).unwrap(), author);
        assert_eq!(
            watch_key(&repo, Role::Mine, Some(5)).unwrap(),
            watch_key(&repo, Role::Theirs, Some(5)).unwrap()
        );
        assert_eq!(
            watch_key(&repo, Role::Theirs, Some(5)).unwrap(),
            format!("{author}-review-5")
        );
        assert_eq!(
            watch_key(&repo, Role::Bot, Some(5)).unwrap(),
            format!("{author}-review-5")
        );
        std::fs::remove_dir_all(repo.parent().unwrap()).unwrap();
    }

    #[test]
    fn key_of_is_the_slug_for_the_hub_and_else_the_author_or_review_key() {
        let top = Path::new("/w");
        let author = author_key("app", top);

        assert_eq!(key_of("app", top, Role::Hub, Some(5)), "app");
        assert_eq!(key_of("app", top, Role::Mine, None), author);
        assert_eq!(key_of("app", top, Role::Bot, Some(5)), format!("{author}-review-5"));
        assert_eq!(key_of("app", top, Role::Theirs, Some(5)), format!("{author}-review-5"));
    }

    #[test]
    fn worktree_keys_have_the_hash_of_the_worktree() {
        assert!(is_worktree_key("app-0123456789ab"));
        assert!(is_worktree_key("app-0123456789ab-review-5"));
        assert!(!is_worktree_key("app"));
        assert!(!is_worktree_key("my-app"));
        assert!(!is_worktree_key("app-0123456789ab-review-"));
    }

    #[test]
    fn review_keys_have_the_worktree_hash_and_a_pr_number() {
        assert!(is_review_key("app-0123456789ab-review-5"));
        assert!(!is_review_key("app-0123456789ab"));
        assert!(!is_review_key("app-review-5"), "a hub slug");
        assert!(!is_review_key("app-0123456789ab-review-"));
    }
}
