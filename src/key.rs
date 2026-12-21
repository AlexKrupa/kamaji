use std::path::{Path, PathBuf};

use crate::core::role::Role;
use crate::local::git;
use crate::platform::shasum12;

/// The name of the repo as lowercase ASCII words with `-` between them. All linked worktrees of
/// a repo have one slug. A folder outside git has the slug `_no-repo`.
pub fn repo_slug(repo: &Path) -> Result<String, String> {
    if !repo.is_dir() {
        return Err(format!("no folder: {}", repo.display()));
    }
    let Ok(common) = git(repo, &["rev-parse", "--path-format=absolute", "--git-common-dir"]) else {
        return Ok("_no-repo".to_string());
    };
    let common = common.trim_end();
    let base = |path: &str| path.rsplit('/').next().unwrap_or_default().to_string();
    // Regular repo: `/x/app/.git`. Bare repo: `/x/app.git`. Submodule: `/x/.git/modules/<name>`.
    let name = match common.strip_suffix("/.git") {
        Some(top) => base(top),
        None => match common.strip_suffix(".git") {
            Some(stem) => base(stem),
            None => base(common),
        },
    };
    Ok(slugify(&name))
}

/// Lowercase ASCII words with `-` between them. Each other character is a separator.
fn slugify(text: &str) -> String {
    let mut ascii = String::new();
    for character in text.chars() {
        match TRANSLIT.iter().find(|(from, _)| *from == character) {
            Some((_, to)) => ascii.push_str(to),
            None => ascii.push(character.to_ascii_lowercase()),
        }
    }
    ascii
        .split(|character: char| !matches!(character, 'a'..='z' | '0'..='9'))
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

const TRANSLIT: [(char, &str); 107] = [
    ('à', "a"),
    ('á', "a"),
    ('â', "a"),
    ('ã', "a"),
    ('ä', "a"),
    ('å', "a"),
    ('ā', "a"),
    ('ă', "a"),
    ('ą', "a"),
    ('ç', "c"),
    ('ć', "c"),
    ('č', "c"),
    ('ð', "d"),
    ('đ', "d"),
    ('ď', "d"),
    ('è', "e"),
    ('é', "e"),
    ('ê', "e"),
    ('ë', "e"),
    ('ē', "e"),
    ('ė', "e"),
    ('ę', "e"),
    ('ě', "e"),
    ('ì', "i"),
    ('í', "i"),
    ('î', "i"),
    ('ï', "i"),
    ('ī', "i"),
    ('į', "i"),
    ('ı', "i"),
    ('ł', "l"),
    ('ľ', "l"),
    ('ñ', "n"),
    ('ń', "n"),
    ('ň', "n"),
    ('ò', "o"),
    ('ó', "o"),
    ('ô', "o"),
    ('õ', "o"),
    ('ö', "o"),
    ('ø', "o"),
    ('ō', "o"),
    ('ő', "o"),
    ('ř', "r"),
    ('ś', "s"),
    ('š', "s"),
    ('ş', "s"),
    ('ť', "t"),
    ('ţ', "t"),
    ('ù', "u"),
    ('ú', "u"),
    ('û', "u"),
    ('ü', "u"),
    ('ū', "u"),
    ('ů', "u"),
    ('ű', "u"),
    ('ý', "y"),
    ('ÿ', "y"),
    ('ź', "z"),
    ('ż', "z"),
    ('ž', "z"),
    ('æ', "ae"),
    ('œ', "oe"),
    ('ß', "ss"),
    ('þ', "th"),
    ('À', "a"),
    ('Á', "a"),
    ('Â', "a"),
    ('Ã', "a"),
    ('Ä', "a"),
    ('Å', "a"),
    ('Ą', "a"),
    ('Ç', "c"),
    ('Ć', "c"),
    ('Ð', "d"),
    ('Đ', "d"),
    ('È', "e"),
    ('É', "e"),
    ('Ê', "e"),
    ('Ë', "e"),
    ('Ę', "e"),
    ('Ì', "i"),
    ('Í', "i"),
    ('Î', "i"),
    ('Ï', "i"),
    ('Ł', "l"),
    ('Ñ', "n"),
    ('Ń', "n"),
    ('Ò', "o"),
    ('Ó', "o"),
    ('Ô', "o"),
    ('Õ', "o"),
    ('Ö', "o"),
    ('Ø', "o"),
    ('Ś', "s"),
    ('Š', "s"),
    ('Ù', "u"),
    ('Ú', "u"),
    ('Û', "u"),
    ('Ü', "u"),
    ('Ý', "y"),
    ('Ź', "z"),
    ('Ż', "z"),
    ('Ž', "z"),
    ('Æ', "ae"),
    ('Œ', "oe"),
    ('Þ', "th"),
];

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
    use crate::scratch::Scratch;
    use std::path::PathBuf;
    use std::process::Command;

    fn temp_repo(name: &str) -> (Scratch, PathBuf) {
        let dir = Scratch::new("key", name);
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
        let repo = repo.canonicalize().unwrap();
        (dir, repo)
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

    fn run_git(folder: &Path, args: &[&str]) {
        let output = Command::new("git")
            .arg("-C")
            .arg(folder)
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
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
    }

    fn slug(folder: &Path) -> String {
        repo_slug(folder).unwrap()
    }

    #[test]
    fn repo_slug_is_the_name_of_the_main_checkout_for_each_worktree() {
        let dir = Scratch::new("key", "slug-linked");
        run_git(&dir, &["init", "-q", "app"]);
        run_git(&dir.join("app"), &["commit", "-q", "--allow-empty", "-m", "one"]);
        run_git(&dir.join("app"), &["worktree", "add", "-q", "../wt", "-b", "a"]);

        assert_eq!(slug(&dir.join("app")), "app");
        assert_eq!(slug(&dir.join("wt")), "app");
    }

    #[test]
    fn repo_slug_of_a_bare_repo_drops_the_git_suffix() {
        let dir = Scratch::new("key", "slug-bare");
        run_git(&dir, &["init", "-q", "app"]);
        run_git(&dir.join("app"), &["commit", "-q", "--allow-empty", "-m", "one"]);
        run_git(&dir, &["clone", "-q", "--bare", "app", "Bare.git"]);
        run_git(&dir.join("Bare.git"), &["worktree", "add", "-q", "../wt"]);

        assert_eq!(slug(&dir.join("Bare.git")), "bare");
        assert_eq!(slug(&dir.join("wt")), "bare");
    }

    #[test]
    fn repo_slug_of_a_submodule_is_the_last_part_of_its_name() {
        let dir = Scratch::new("key", "slug-submodule");
        for name in ["app", "sub"] {
            run_git(&dir, &["init", "-q", name]);
            run_git(&dir.join(name), &["commit", "-q", "--allow-empty", "-m", "one"]);
        }
        run_git(
            &dir.join("app"),
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                "-q",
                "../sub",
                "libs/Core Lib",
            ],
        );

        assert_eq!(slug(&dir.join("app/libs/Core Lib")), "core-lib");
    }

    #[test]
    fn repo_slug_is_lowercase_ascii_words() {
        let dir = Scratch::new("key", "slug-ascii");
        run_git(&dir, &["init", "-q", "Zażółć Gęślą JAŹŃ_v2"]);

        assert_eq!(slug(&dir.join("Zażółć Gęślą JAŹŃ_v2")), "zazolc-gesla-jazn-v2");
    }

    #[test]
    fn repo_slug_outside_git_is_no_repo() {
        let dir = Scratch::new("key", "slug-outside");

        assert_eq!(slug(&dir), "_no-repo");
    }

    #[test]
    fn watch_key_is_the_slug_then_the_worktree_hash_then_the_reviewed_pr() {
        let (_scratch, repo) = temp_repo("match");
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
