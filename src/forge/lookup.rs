//! The open PR of a branch, read-only: the PR of a worktree with no git-spice PR and no review
//! link.

use std::path::Path;

use serde::Deserialize;

use super::{Call, ForgeError, api_pages, args, project_of_url, remote_url, uri_encode};

#[derive(Deserialize)]
struct Iid {
    iid: u64,
}

pub async fn lookup_pr(repo: &Path, branch: &str) -> Result<Option<u64>, ForgeError> {
    let remote = remote_url(repo).ok_or_else(|| ForgeError::Other(format!("no git remote in {}", repo.display())))?;
    let project = uri_encode(&project_of_url(&remote));
    let path = format!(
        "projects/{project}/merge_requests?source_branch={}&state=opened",
        uri_encode(branch)
    );
    let call = Call {
        dir: repo.to_path_buf(),
        args: args(&[&path]),
    };
    let prs: Vec<Iid> = api_pages(call).await?;
    Ok(prs.first().map(|pr| pr.iid))
}
