use std::path::Path;
use std::process::{Output, Stdio};

use tokio::process::Command;
use tokio::sync::Semaphore;

use crate::config::glob_matches;
use crate::forge::ForgeError;
use crate::interval::is_network_error;

static LIMIT: Semaphore = Semaphore::const_new(8);

pub async fn run(dir: &Path, args: &[&str]) -> std::io::Result<Output> {
    let _permit = LIMIT.acquire().await.expect("the semaphore is never closed");
    Command::new("glab")
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
}

pub async fn api(dir: &Path, args: &[String]) -> Result<Vec<u8>, ForgeError> {
    let path = args.first().map(String::as_str).unwrap_or_default();
    let argv: Vec<&str> = std::iter::once("api").chain(args.iter().map(String::as_str)).collect();
    let output = run(dir, &argv)
        .await
        .map_err(|error| ForgeError::Other(format!("{path}: {error}")))?;
    match output.status.success() {
        true => Ok(output.stdout),
        false => Err(classify(path, &output.stderr)),
    }
}

pub fn classify(path: &str, stderr: &[u8]) -> ForgeError {
    let text = String::from_utf8_lossy(stderr);
    let joined = text.strip_suffix('\n').unwrap_or(&text).replace('\n', " ");
    if let Some(status) = auth_status(&joined) {
        return ForgeError::Permanent(format!(
            "{status} on {path}. The token needs the Read permission for {}.",
            permission_for(path)
        ));
    }
    match is_network_error(&joined) {
        true => ForgeError::Network(format!("{path}: {joined}")),
        false => ForgeError::Other(format!("{path}: {joined}")),
    }
}

fn auth_status(text: &str) -> Option<&'static str> {
    ["HTTP 401", "HTTP 403"]
        .into_iter()
        .filter_map(|status| Some((text.find(status)?, status)))
        .min()
        .map(|(_, status)| status)
}

pub fn permission_for(path: &str) -> &'static str {
    const PERMISSIONS: &[(&str, &str)] = &[
        ("user", "User (user boundary)"),
        ("users/*/events*", "Event (user boundary)"),
        ("todos*", "Todo (user boundary)"),
        (
            "projects/*/merge_requests/*/notes*",
            "Work Item (group or project boundary)",
        ),
        (
            "projects/*/merge_requests/*/discussions*",
            "Work Item (group or project boundary)",
        ),
        (
            "projects/*/merge_requests*",
            "Merge Request (group or project boundary)",
        ),
        ("projects/*/pipelines*", "Pipeline (group or project boundary)"),
        ("graphql", "Merge Request (group or project boundary)"),
    ];
    PERMISSIONS
        .iter()
        .find(|(pattern, _)| glob_matches(pattern, path))
        .map_or("Project (group or project boundary)", |(_, permission)| permission)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_for_maps_the_paths_of_the_forge_checks() {
        assert_eq!(permission_for("todos?project_id=1"), "Todo (user boundary)");
        assert_eq!(
            permission_for("projects/a/merge_requests/5/discussions?per_page=100"),
            "Work Item (group or project boundary)"
        );
        assert_eq!(permission_for("graphql"), "Merge Request (group or project boundary)");
        assert_eq!(permission_for("projects/a"), "Project (group or project boundary)");
    }
}
