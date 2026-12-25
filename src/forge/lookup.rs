//! The open PR of a branch, read-only: the PR of a worktree with no git-spice PR and no review
//! link.

use std::path::Path;

use serde::Deserialize;

use super::{Call, ForgeError, api_pages, args, project_ref_of, uri_encode};

#[derive(Deserialize)]
pub struct OpenPr {
    pub iid: u64,
    pub title: String,
    pub web_url: String,
}

pub async fn lookup_pr(repo: &Path, branch: &str) -> Result<Option<u64>, ForgeError> {
    let prs = open_prs(repo, &project_ref_of(repo)?, branch).await?;
    Ok(prs.first().map(|pr| pr.iid))
}

pub async fn open_prs(repo: &Path, project: &str, branch: &str) -> Result<Vec<OpenPr>, ForgeError> {
    let path = format!(
        "projects/{project}/merge_requests?source_branch={}&state=opened",
        uri_encode(branch)
    );
    let call = Call {
        dir: repo.to_path_buf(),
        args: args(&[&path]),
    };
    api_pages(call).await
}
