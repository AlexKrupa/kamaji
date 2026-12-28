//! The works of a repo: their ids, and the list for the agents.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::key::digits;

/// The number of a top-level work, then the number of the child at each level: `w12.1.2`. A parent
/// sorts before its children.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub struct WorkId(Vec<u64>);

impl WorkId {
    pub fn parse(text: &str) -> Option<WorkId> {
        let numbers = text.strip_prefix('w')?.split('.');
        let numbers: Option<Vec<u64>> = numbers
            .map(|number| number.parse().ok().filter(|_| digits(number)))
            .collect();
        numbers.map(WorkId)
    }

    pub fn parent(&self) -> Option<WorkId> {
        let (_, parent) = self.0.split_last()?;
        (!parent.is_empty()).then(|| WorkId(parent.to_vec()))
    }
}

impl std::fmt::Display for WorkId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        let numbers: Vec<String> = self.0.iter().map(u64::to_string).collect();
        write!(formatter, "w{}", numbers.join("."))
    }
}

impl From<WorkId> for String {
    fn from(id: WorkId) -> String {
        id.to_string()
    }
}

impl TryFrom<String> for WorkId {
    type Error = String;

    fn try_from(text: String) -> Result<WorkId, String> {
        WorkId::parse(&text).ok_or_else(|| format!("not a work id: {text}"))
    }
}

/// The state of a repo that stays after its worktrees are gone.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RepoWorks {
    /// The last used number of a top-level work.
    pub last_number: u64,
    /// The last used number of the children of each parent.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub last_children: BTreeMap<WorkId, u64>,
}

impl RepoWorks {
    pub fn next_id(&mut self, parent: Option<&WorkId>) -> WorkId {
        let last = match parent {
            Some(parent) => self.last_children.entry(parent.clone()).or_default(),
            None => &mut self.last_number,
        };
        *last += 1;
        let above = parent.map_or(&[][..], |parent| &parent.0);
        WorkId(above.iter().copied().chain([*last]).collect())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RepoWork {
    pub id: WorkId,
    pub title: Option<String>,
    /// Like `spec` or `implement 3/7`.
    pub phase: Option<String>,
    pub branches: Vec<String>,
    pub files: Vec<String>,
    pub worktree: PathBuf,
    pub is_open: bool,
}

/// One line for each open work, with a tab between the fields.
pub fn list_text(works: &[RepoWork]) -> String {
    let lines: Vec<String> = works.iter().filter(|work| work.is_open).map(line).collect();
    lines.join("\n")
}

fn line(work: &RepoWork) -> String {
    let fields = [
        work.id.to_string(),
        work.phase.clone().unwrap_or_default(),
        work.title.clone().unwrap_or_default(),
        work.branches.join(","),
        work.files.join(","),
    ];
    let shown = fields.map(|field| match field.is_empty() {
        true => "-".to_string(),
        false => field,
    });
    shown.join("\t")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(text: &str) -> WorkId {
        WorkId::parse(text).unwrap()
    }

    #[test]
    fn the_order_has_numbers_and_each_parent_before_its_children() {
        let mut ids = ["w10", "w2.10", "w2", "w2.2.1", "w3", "w2.2"].map(id);

        ids.sort();

        assert_eq!(ids, ["w2", "w2.2", "w2.2.1", "w2.10", "w3", "w10"].map(id));
    }

    #[test]
    fn parse_takes_only_the_text_of_an_id() {
        for text in ["", "w", "12", "w1.", "w1..2", "w+1", "wx", "w1 "] {
            assert_eq!(WorkId::parse(text), None, "{text}");
        }
        assert_eq!(id("w12.1.2").to_string(), "w12.1.2");
    }

    #[test]
    fn only_a_child_has_a_parent() {
        assert_eq!(id("w12.1.2").parent(), Some(id("w12.1")));
        assert_eq!(id("w12").parent(), None);
    }

    #[test]
    fn each_parent_has_its_own_numbers() {
        let mut works = RepoWorks::default();
        let first = works.next_id(None);

        let children = [works.next_id(Some(&first)), works.next_id(Some(&first))];
        let below = works.next_id(Some(&children[1]));
        let second = works.next_id(None);

        assert_eq!(children, ["w1.1", "w1.2"].map(id));
        assert_eq!((first, below, second), (id("w1"), id("w1.2.1"), id("w2")));
    }
}
