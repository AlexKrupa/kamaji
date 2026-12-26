//! Which forge a repo has, and the forms of PR texts, URLs, and refs of each forge.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{git, project_of_url, remote_url, split_remote};
use crate::key::digits;
use crate::platform::ssh_hostname;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ForgeKind {
    #[default]
    Gitlab,
    Github,
}

impl ForgeKind {
    /// The text before a PR number, for display.
    pub fn pr_prefix(self) -> char {
        match self {
            ForgeKind::Gitlab => '!',
            ForgeKind::Github => '#',
        }
    }

    pub fn head_ref(self, number: u64) -> String {
        match self {
            ForgeKind::Gitlab => format!("refs/merge-requests/{number}/head"),
            ForgeKind::Github => format!("refs/pull/{number}/head"),
        }
    }

    pub fn pr_of_url(self, url: &str, project: &str) -> Option<u64> {
        let separator = match self {
            ForgeKind::Gitlab => "/-/merge_requests/",
            ForgeKind::Github => "/pull/",
        };
        let path = project_of_url(url).to_ascii_lowercase();
        let (owner, number) = path.rsplit_once(separator)?;
        let project = project.to_ascii_lowercase();
        // A self-managed GitLab can have its web pages under a path that the SSH remote does not have.
        let is_nested = self.can_have_a_web_path(url) && owner.ends_with(&format!("/{project}"));
        match (owner == project || is_nested) && digits(number) {
            true => number.parse().ok(),
            false => None,
        }
    }

    fn can_have_a_web_path(self, url: &str) -> bool {
        match self {
            ForgeKind::Gitlab => split_remote(url).is_some_and(|(host, _)| !host.eq_ignore_ascii_case("gitlab.com")),
            ForgeKind::Github => false,
        }
    }
}

/// The error is the reason why the repo has no forge, for example the host of the remote. It runs
/// git, and `ssh` for a remote with an SSH URL.
pub fn kind_of_repo(repo: &Path) -> Result<ForgeKind, String> {
    tokio::task::block_in_place(|| {
        // A repo that git cannot read has a forge: the check gives its error.
        if git(repo, &["remote"]).is_none() {
            return Ok(ForgeKind::Gitlab);
        }
        kind_of_host(remote_url(repo).as_deref().and_then(web_host).as_deref())
    })
}

/// The host of the remote with no SSH alias.
fn web_host(url: &str) -> Option<String> {
    if url.starts_with("file://") {
        return None;
    }
    let (host, _) = split_remote(url)?;
    let is_ssh = url.split_once("://").is_none_or(|(scheme, _)| scheme.contains("ssh"));
    let resolved = match is_ssh {
        true => tokio::runtime::Handle::current().block_on(ssh_hostname(host)),
        false => None,
    };
    Some(resolved.unwrap_or_else(|| host.to_string()))
}

/// A self-managed GitLab can have any host. The `github` rule covers GitHub Enterprise and the SSH
/// aliases that `ssh` does not know.
fn kind_of_host(host: Option<&str>) -> Result<ForgeKind, String> {
    let host = host.ok_or("no remote host")?;
    match host.to_ascii_lowercase().as_str() {
        // GitHub has SSH on the HTTPS port on the second host.
        "github.com" | "ssh.github.com" => Ok(ForgeKind::Github),
        name if name.contains("github") => Err(host.to_string()),
        _ => Ok(ForgeKind::Gitlab),
    }
}

pub fn kind_of_url(url: &str) -> Result<ForgeKind, String> {
    kind_of_host(split_remote(url).map(|(host, _)| host))
}

/// The project path of the remote, for example `group/app`.
pub fn project_of_repo(repo: &Path) -> Option<String> {
    let project = project_of_url(&remote_url(repo)?);
    Some(project.trim_end_matches('/').to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_gives_the_forge() {
        for (host, expected) in [
            (Some("gitlab.com"), Ok(ForgeKind::Gitlab)),
            (Some("code.example.com"), Ok(ForgeKind::Gitlab)),
            (Some("gitlab-work"), Ok(ForgeKind::Gitlab)),
            (Some("github.com"), Ok(ForgeKind::Github)),
            (Some("GitHub.com"), Ok(ForgeKind::Github)),
            (Some("ssh.github.com"), Ok(ForgeKind::Github)),
            (Some("github.example.com"), Err("github.example.com")),
            (Some("github.com-work"), Err("github.com-work")),
            (Some("acme.github.com.evil.com"), Err("acme.github.com.evil.com")),
            (None, Err("no remote host")),
        ] {
            assert_eq!(kind_of_host(host), expected.map_err(str::to_string), "{host:?}");
        }
    }

    #[test]
    fn a_remote_with_no_host_or_an_https_url_needs_no_ssh() {
        for (url, expected) in [
            ("https://github.com/me/a.git", Some("github.com")),
            ("https://git@code.example.com/github/a.git", Some("code.example.com")),
            ("/x/a.git", None),
            ("../a.git", None),
            ("file:///x/a.git", None),
            ("file://localhost/x/a.git", None),
        ] {
            assert_eq!(web_host(url).as_deref(), expected, "{url}");
        }
    }

    #[test]
    fn the_project_of_a_remote_has_no_slash_at_its_end() {
        let repo = crate::scratch::Scratch::new("kind", "slash");
        git(&repo, &["init", "-q"]).unwrap();
        git(&repo, &["remote", "add", "origin", "https://github.com/me/app/"]).unwrap();

        assert_eq!(project_of_repo(&repo).as_deref(), Some("me/app"));
    }

    #[test]
    fn a_pr_url_gives_its_number_only_in_the_project() {
        use ForgeKind::{Github, Gitlab};
        for (kind, url, project, expected) in [
            (Github, "https://github.com/me/app/pull/5", "me/app", Some(5)),
            (Github, "https://github.com/Me/App/pull/5", "me/app", Some(5)),
            (Github, "https://github.com/upstream/app/pull/5", "me/app", None),
            (Github, "https://github.com/me/app/issues/5", "me/app", None),
            (
                Gitlab,
                "https://g.example.com/a/b/app/-/merge_requests/7",
                "a/b/app",
                Some(7),
            ),
            (Gitlab, "https://gitlab.com/a/b/app/-/merge_requests/7", "b/app", None),
            (
                Gitlab,
                "https://g.example.com/gitlab/B/app/-/merge_requests/7",
                "b/app",
                Some(7),
            ),
            (
                Gitlab,
                "https://g.example.com/gitlab/ab/app/-/merge_requests/7",
                "b/app",
                None,
            ),
            (Github, "https://github.com/a/me/app/pull/5", "me/app", None),
            (Gitlab, "https://github.com/me/app/pull/5", "me/app", None),
            (Github, "u", "me/app", None),
        ] {
            assert_eq!(kind.pr_of_url(url, project), expected, "{url}");
        }
    }
}
