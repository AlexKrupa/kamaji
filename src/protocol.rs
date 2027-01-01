//! One JSON object per line, one request, and one response, except for `follow` and `attach`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};

use crate::core::eventlog::RouteAction;
use crate::core::items::{Items, RowEvent};
use crate::core::role::Role;
use crate::core::schedule::Progress;
use crate::core::watches::{HubMode, Session, SessionKey, Watch, default_max_interval_seconds};
use crate::core::works::{RepoWorks, WorkLine};
use crate::core::worktrees::{FolderWork, PhaseSource, WorktreeState};
use crate::forge::event::EventKind;
use crate::report::ReportInput;
use crate::view::View;

/// A line of an older client has no folder.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Envelope {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<PathBuf>,
    #[serde(flatten)]
    pub request: Request,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    Watch(WatchRequest),
    Wait(WaitRequest),
    /// The request of an older client. The daemon answers it with an error.
    Subscribe(serde_json::Value),
    /// `repo` is the worktree of the stop mark. An older client sends none.
    Unwatch {
        key: String,
        slug: String,
        role: Role,
        session: String,
        #[serde(default)]
        repo: Option<PathBuf>,
    },
    Status,
    /// With a session, the hub role makes the session the hub session of the worktree.
    Role {
        role: Role,
        #[serde(default)]
        session: Option<String>,
        #[serde(default)]
        hub_mode: HubMode,
    },
    /// The session has an effect only outside git, as in `Work`, `Done`, and `Artifact`.
    Kind {
        kind: String,
        #[serde(default)]
        session: Option<String>,
    },
    Work {
        #[serde(default)]
        ticket: Option<String>,
        /// The title of the ticket.
        #[serde(default)]
        title: Option<String>,
        /// The title of the work.
        #[serde(default)]
        name: Option<String>,
        /// The worktree of the parent work.
        #[serde(default)]
        parent: Option<PathBuf>,
        #[serde(default)]
        session: Option<String>,
    },
    Works,
    Message {
        to: String,
        text: String,
    },
    After {
        work: String,
    },
    Done {
        result: String,
        #[serde(default)]
        session: Option<String>,
    },
    Ticket {
        id: String,
        title: Option<String>,
    },
    Route {
        key: String,
        number: u64,
        action: RouteAction,
    },
    Answer {
        key: String,
        row: u64,
        action: Answer,
        note: String,
        #[serde(default)]
        reset_local: bool,
    },
    Report {
        key: String,
        role: Role,
        prs: Vec<u64>,
        input: ReportInput,
    },
    DebugState,
    Follow {
        after: Option<u64>,
    },
    Attach {
        harness_pid: u32,
    },
    View {
        key: String,
    },
    SubmitAfterTurn(SubmitRequest),
    Artifact {
        target: String,
        /// The answer has the work only if the file was not recorded before.
        #[serde(default)]
        only_new: bool,
        #[serde(default)]
        session: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Answer {
    Start,
    Skip,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WaitRequest {
    pub session: String,
    pub harness_pid: u32,
    /// The live session of the same harness process gives its watches to this session.
    #[serde(default)]
    pub inherit_watches: bool,
    /// The folder of the session: the daemon links the session to its managed worktree.
    #[serde(default)]
    pub dir: Option<PathBuf>,
    /// An older client ignores the work lines of an answer.
    #[serde(default)]
    pub takes_lines: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WatchRequest {
    pub key: String,
    pub slug: String,
    pub repo: PathBuf,
    pub role: Role,
    pub prs: Vec<u64>,
    #[serde(default = "default_max_interval_seconds")]
    pub max_interval_seconds: u64,
    pub session: String,
    pub reset: bool,
    /// Empty means all kinds of the role.
    #[serde(default)]
    pub events: Vec<EventKind>,
    #[serde(default)]
    pub hub_mode: HubMode,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SubmitRequest {
    pub pane: String,
    /// The variables that identify the multiplexer of the client. The daemon can have the variables
    /// of a different one.
    pub multiplexer: BTreeMap<String, String>,
    /// The name of an action of the integration, then optionally a space and one argument.
    pub actions: Vec<String>,
    pub prompt: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToIntegration {
    Submit { id: String, text: String },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FromIntegration {
    Submitted {
        id: String,
        #[serde(flatten)]
        result: SubmitResult,
    },
    /// The agent waits for the user, for example in a dialog.
    Waits { waits: bool },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum SubmitResult {
    /// The command ran, or the turn of the prompt started.
    Ok,
    /// The integration did nothing with the text.
    Unsupported,
    Failed {
        error: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct KeyedEvent {
    pub key: String,
    pub role: Role,
    #[serde(flatten)]
    pub routed: RowEvent,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Events {
        events: Vec<KeyedEvent>,
        /// The keys that a different session took.
        #[serde(default)]
        replaced: Vec<SessionKey>,
        #[serde(default)]
        started: Vec<SessionKey>,
        #[serde(default)]
        lines: Vec<WorkLine>,
    },
    /// The text for stderr, with its newline.
    Error {
        text: String,
    },
    Replaced,
    Status(StatusReport),
    /// `work` is the active work after `kind` and `artifact`. An older client ignores it, and an
    /// older daemon sends none.
    Ok {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        work: Option<PhaseSource>,
    },
    Report {
        text: String,
    },
    /// Lines for stdout, with no newline at the end.
    Text {
        text: String,
    },
    Cell {
        text: String,
    },
    State(Box<DebugState>),
    View {
        view: Option<View>,
    },
}

/// The memory fields are `None` when no daemon runs.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DebugState {
    pub pid: Option<u32>,
    pub watches: BTreeMap<String, Watch>,
    pub inbox: BTreeMap<String, Vec<RowEvent>>,
    pub errors: BTreeMap<String, String>,
    pub items: BTreeMap<String, Items>,
    pub forge: BTreeMap<String, serde_json::Value>,
    pub worktrees: BTreeMap<String, WorktreeState>,
    pub sessions: BTreeMap<String, Session>,
    #[serde(default)]
    pub works: BTreeMap<String, RepoWorks>,
    #[serde(default)]
    pub schedules: BTreeMap<String, Progress>,
    /// By session.
    #[serde(default)]
    pub folder_works: BTreeMap<String, FolderWork>,
    pub repos: Option<BTreeMap<String, RepoTimes>>,
    pub rounds: Option<BTreeMap<String, u64>>,
    pub waiters: Option<BTreeMap<String, u64>>,
    pub followers: Option<usize>,
    /// The PIDs of the harness processes with an attached integration.
    pub attached: Option<Vec<u32>>,
    /// Those of `attached` whose agent waits for the user.
    pub waiting_agents: Option<Vec<u32>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RepoTimes {
    pub last_round: i64,
    pub next_round: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StatusReport {
    pub pid: Option<u32>,
    pub repos: Vec<RepoRound>,
    #[serde(default)]
    pub routes: Vec<RouteStatus>,
    pub watches: Vec<WatchStatus>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RouteStatus {
    pub slug: String,
    pub route: String,
    /// As `2027-01-04 09:00`. None: the route is due.
    pub next: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RepoRound {
    pub slug: String,
    pub last_round: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WatchStatus {
    pub watch: Watch,
    pub live: bool,
    pub inbox_lines: usize,
}

pub async fn send<W: AsyncWrite + Unpin, T: Serialize>(writer: &mut W, value: &T) -> std::io::Result<()> {
    let mut line = serde_json::to_string(value).map_err(std::io::Error::other)?;
    line.push('\n');
    writer.write_all(line.as_bytes()).await?;
    writer.flush().await
}

/// Returns `None` when the other side closed the socket.
pub async fn receive<R, T>(reader: &mut BufReader<R>) -> std::io::Result<Option<T>>
where
    R: tokio::io::AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let mut line = String::new();
    match reader.read_line(&mut line).await? {
        0 => Ok(None),
        _ => serde_json::from_str(&line).map(Some).map_err(std::io::Error::other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answers_of_older_and_newer_versions_are_readable() {
        #[derive(Deserialize)]
        #[serde(tag = "type", rename_all = "snake_case")]
        enum OlderResponse {
            Ok,
        }
        let work = PhaseSource {
            role: Some(Role::Mine),
            kind: Some("change".to_string()),
        };
        let line = serde_json::to_string(&Response::Ok { work: Some(work) }).unwrap();

        assert!(matches!(serde_json::from_str(&line), Ok(OlderResponse::Ok)), "{line}");
        assert!(matches!(
            serde_json::from_str(r#"{"type":"ok"}"#),
            Ok(Response::Ok { work: None })
        ));
    }
}
