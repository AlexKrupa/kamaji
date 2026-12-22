//! The artifact kinds and the rules of each kind: its scope, how many files a work keeps, and
//! what stays after the work ends.

use crate::view::StoredArtifact;

pub const SPEC: &str = "spec";
pub const PLAN: &str = "plan";
pub const HANDOFF: &str = "handoff";
pub const REPORT: &str = "report";
pub const REVIEW: &str = "review";
pub const PR_DRAFT: &str = "PR draft";

/// An artifact with the time of its file, as Unix time.
#[derive(Clone, Debug, PartialEq)]
pub struct Dated {
    pub kind: String,
    pub target: String,
    pub work: u64,
    /// Only for a PR draft.
    pub branch: Option<String>,
    pub modified: i64,
}

/// A PR draft is of its branch. The other kinds are of the work.
pub fn is_branch_scope(kind: &str) -> bool {
    kind == PR_DRAFT
}

/// A work keeps only the newest file of these kinds, and a branch only its newest PR draft.
fn is_one_file(kind: &str) -> bool {
    matches!(kind, PLAN | HANDOFF | REVIEW | PR_DRAFT)
}

/// The kinds that tell what an ended work was.
pub fn is_kept_after_end(kind: &str) -> bool {
    matches!(kind, SPEC | PLAN | REPORT)
}

/// The kinds that a client can record before the file exists.
pub fn is_kept_with_no_file(kind: &str) -> bool {
    kind == REVIEW
}

/// The entries whose file exists, in record order. `modified` gives the file time, none for a
/// missing file. Of two files of a one-file kind with the same time, the later record wins.
pub fn dated(entries: &[StoredArtifact], modified: impl Fn(&str) -> Option<i64>) -> Vec<Dated> {
    let present: Vec<Dated> = entries
        .iter()
        .filter_map(|entry| {
            Some(Dated {
                kind: entry.kind.clone(),
                target: entry.target.clone(),
                work: entry.work,
                branch: entry.branch.clone().filter(|_| is_branch_scope(&entry.kind)),
                modified: modified(&entry.target)?,
            })
        })
        .collect();
    let same_place = |a: &Dated, b: &Dated| a.kind == b.kind && a.work == b.work && a.branch == b.branch;
    present
        .iter()
        .enumerate()
        .filter(|(index, artifact)| {
            !is_one_file(&artifact.kind)
                || !present.iter().enumerate().any(|(other_index, other)| {
                    other_index != *index
                        && same_place(artifact, other)
                        && (other.modified, other_index) > (artifact.modified, *index)
                })
        })
        .map(|(_, artifact)| artifact.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(kind: &str, target: &str, work: u64, branch: Option<&str>) -> StoredArtifact {
        StoredArtifact {
            kind: kind.to_string(),
            target: target.to_string(),
            work,
            branch: branch.map(str::to_string),
        }
    }

    fn targets(entries: &[StoredArtifact], times: &[(&str, i64)]) -> Vec<String> {
        let time = |path: &str| times.iter().find(|(known, _)| *known == path).map(|(_, time)| *time);
        dated(entries, time)
            .into_iter()
            .map(|artifact| artifact.target)
            .collect()
    }

    #[test]
    fn plan_handoff_and_review_keep_the_newest_file_of_the_work() {
        let entries = [
            entry(PLAN, "/p1", 1, None),
            entry(PLAN, "/p2", 1, None),
            entry(REVIEW, "/r1", 1, None),
            entry(REVIEW, "/r2", 2, None),
            entry(HANDOFF, "/h1", 1, None),
            entry(HANDOFF, "/h2", 1, None),
        ];

        let kept = targets(
            &entries,
            &[("/p1", 5), ("/p2", 3), ("/r1", 1), ("/r2", 1), ("/h1", 2), ("/h2", 2)],
        );

        assert_eq!(kept, ["/p1", "/r1", "/r2", "/h2"]);
    }

    #[test]
    fn specs_reports_and_ticket_drafts_keep_all_files() {
        let entries = [
            entry(SPEC, "/s1", 1, None),
            entry(SPEC, "/s2", 1, None),
            entry(REPORT, "/q1", 1, None),
            entry(REPORT, "/q2", 1, None),
            entry("ticket draft", "/t1", 1, None),
            entry("ticket draft", "/t2", 1, None),
        ];

        let kept = targets(
            &entries,
            &[("/s1", 1), ("/s2", 2), ("/q1", 1), ("/q2", 2), ("/t1", 1), ("/t2", 2)],
        );

        assert_eq!(kept, ["/s1", "/s2", "/q1", "/q2", "/t1", "/t2"]);
    }

    #[test]
    fn a_branch_keeps_its_newest_pr_draft() {
        let entries = [
            entry(PR_DRAFT, "/a1", 1, Some("a")),
            entry(PR_DRAFT, "/b", 1, Some("b")),
            entry(PR_DRAFT, "/a2", 1, Some("a")),
        ];

        assert_eq!(targets(&entries, &[("/a1", 1), ("/a2", 2), ("/b", 1)]), ["/b", "/a2"]);
        assert_eq!(
            targets(&entries, &[("/a1", 3), ("/a2", 2), ("/b", 1)]),
            ["/a1", "/b"],
            "a later change by another writer"
        );
    }

    #[test]
    fn a_missing_file_drops_its_entry() {
        let entries = [entry(PLAN, "/p1", 1, None), entry(PLAN, "/p2", 1, None)];

        assert_eq!(targets(&entries, &[("/p1", 1)]), ["/p1"]);
    }

    #[test]
    fn a_work_scope_kind_has_no_branch() {
        let entries = [entry(SPEC, "/s", 1, Some("a"))];

        assert_eq!(dated(&entries, |_| Some(1))[0].branch, None);
    }
}
