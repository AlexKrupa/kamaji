//! The CI words of all forges.

use serde::{Deserialize, Serialize};

/// The result of all CI of one commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CiStatus {
    Running,
    Passed,
    Failed,
    /// It waits for a person.
    Held,
    Canceled,
    Skipped,
}

impl CiStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            CiStatus::Running => "running",
            CiStatus::Passed => "passed",
            CiStatus::Failed => "failed",
            CiStatus::Held => "held",
            CiStatus::Canceled => "canceled",
            CiStatus::Skipped => "skipped",
        }
    }
}

/// Only the forge knows its content. A re-run that must give a new event has a different id.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct CiId(String);

impl CiId {
    pub fn new(id: impl ToString) -> CiId {
        CiId(id.to_string())
    }
}

impl std::fmt::Display for CiId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        self.0.fmt(formatter)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CiResult {
    pub id: CiId,
    pub status: CiStatus,
}

/// Why a job failed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FailureClass {
    /// A problem of the runner or of the forge, not of the job. A retry can help.
    Runner,
    Timeout,
    Canceled,
    Script,
    #[default]
    Unknown,
}
