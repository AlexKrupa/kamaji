//! `kamaji submit-after-turn`: an agent cannot type a slash command in its own session during its
//! turn, so the daemon submits it after the turn. An attached integration runs each text itself. The
//! daemon types the texts that it cannot run, with the scripts of the terminals and of the agents:
//! `bin/mux.sh` and `integrations/*/agent.sh`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::process::Command;

use crate::attach::Integration;
use crate::core::eventlog::{LogLine, submit_failed_line};
use crate::daemon::Daemon;
use crate::daemon::store::Store;
use crate::paths::{root, session_id};
use crate::platform::{now_seconds, output_of};
use crate::protocol::{SubmitRequest, SubmitResult};
use crate::workspaces::remove_multiplexer;

/// Each submitted text goes away from the request, so that a restart of the daemon submits no text
/// two times.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Submit {
    pane: String,
    multiplexer: BTreeMap<String, String>,
    created_at: i64,
    #[serde(rename = "stage")]
    wait_for: WaitFor,
    actions: Vec<Action>,
    prompt: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Action {
    /// The text of the integration, for example `/clear old`.
    text: String,
    clears: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WaitFor {
    Turn,
    /// The terminal reports a session other than `old`.
    Session {
        old: String,
        since: i64,
    },
    Pause,
    /// The integration has the first text. A new daemon does not know if the text ran.
    Answer,
    /// The integration ran the last text, so the next one needs no pause.
    Nothing,
}

pub struct SubmitTimes {
    pub turn: Duration,
    pub session: Duration,
    pub pause: Duration,
}

/// For a script that waits for nothing.
const SCRIPT_TIMEOUT: Duration = Duration::from_secs(30);

const POLL_INTERVAL: Duration = Duration::from_millis(200);

/// The text of each action, before anything is submitted.
pub async fn prepare(request: SubmitRequest) -> Result<Submit, String> {
    let pane = request.pane;
    let harness = mux(&request.multiplexer, &["agent-harness", &pane], SCRIPT_TIMEOUT).await?;
    if harness.is_empty() {
        return Err(format!("no agent in pane {pane}"));
    }
    let adapter = adapter_of(&harness).await?;
    let mut actions = Vec::new();
    for action in &request.actions {
        let words: Vec<&str> = action.splitn(2, ' ').collect();
        let mut command = Command::new(&adapter);
        command.args(&words);
        actions.push(Action {
            text: script_output(command, SCRIPT_TIMEOUT).await?,
            clears: words[0] == "clear",
        });
    }
    Ok(Submit {
        pane,
        multiplexer: request.multiplexer,
        created_at: now_seconds(),
        wait_for: WaitFor::Turn,
        actions,
        prompt: request.prompt,
    })
}

async fn adapter_of(harness: &str) -> Result<PathBuf, String> {
    let folders = std::fs::read_dir(root().join("integrations")).into_iter().flatten();
    for folder in folders.flatten() {
        let adapter = folder.path().join("agent.sh");
        if !adapter.is_file() {
            continue;
        }
        let mut command = Command::new(&adapter);
        command.arg("harness");
        if script_output(command, SCRIPT_TIMEOUT).await.as_deref() == Ok(harness) {
            return Ok(adapter);
        }
    }
    Err(format!("no integration for harness '{harness}'"))
}

async fn mux(multiplexer: &BTreeMap<String, String>, args: &[&str], timeout: Duration) -> Result<String, String> {
    let mut command = Command::new(root().join("bin/mux.sh"));
    remove_multiplexer(command.as_std_mut());
    command.args(args).envs(multiplexer);
    script_output(command, timeout).await
}

/// The stdout text with no trailing newlines, or the stderr text of a failure.
async fn script_output(command: Command, timeout: Duration) -> Result<String, String> {
    let program = command.as_std().get_program().to_string_lossy().into_owned();
    let output = output_of(command, timeout)
        .await
        .map_err(|error| format!("{program}: {error}"))?
        .ok_or_else(|| format!("{program}: timed out after {} s", timeout.as_secs()))?;
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim_end().to_string();
    match (output.status.success(), text(&output.stderr)) {
        (true, _) => Ok(text(&output.stdout)),
        (false, error) if error.is_empty() => Err(format!("{program}: {}", output.status)),
        (false, error) => Err(error),
    }
}

/// An error ends the request.
pub async fn run(daemon: Arc<Daemon>, id: String, mut submit: Submit) {
    let Err(error) = submit_texts(&daemon, &id, &mut submit).await else {
        return;
    };
    daemon.log("", "", &format!("submit-after-turn {}: {error}", submit.pane));
    let memory = daemon.lock().await;
    let prompt_file = memory.store.fail_submit(&id, &submit.prompt);
    let line = submit_failed_line(now_seconds(), &submit.pane, &error, prompt_file);
    memory.store.event_log(vec![LogLine::SubmitFailed(line)]);
    drop(memory);
    daemon.changed.notify_waiters();
}

async fn submit_texts(daemon: &Daemon, id: &str, submit: &mut Submit) -> Result<(), String> {
    // Texts of two requests at the same time can join in the input box of the agent.
    while has_earlier_request(daemon, id, submit).await {
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    let mut harness_pid = None;
    loop {
        wait(daemon, submit).await?;
        let action = submit.actions.first().cloned();
        let text = action.as_ref().map_or(&submit.prompt, |action| &action.text).clone();
        let ran = !text.is_empty() && run_attached(daemon, id, submit, &mut harness_pid, &text).await?;
        // A restart or a stop waits until the state file shows the submitted text.
        let _delivery = daemon.delivering.read().await;
        let wait_for = match (ran, &action) {
            (true, _) => WaitFor::Nothing,
            (false, Some(Action { clears: true, .. })) => new_session_or_pause(submit).await,
            (false, Some(Action { clears: false, .. }) | None) => WaitFor::Pause,
        };
        if !ran && !text.is_empty() {
            let args = ["agent-prompt", &submit.pane, &text];
            mux(&submit.multiplexer, &args, SCRIPT_TIMEOUT).await?;
        }
        let memory = daemon.lock().await;
        if action.is_none() {
            memory.store.remove_submit(id);
            return Ok(());
        }
        submit.actions.remove(0);
        submit.wait_for = wait_for;
        save(&memory.store, id, submit)?;
    }
}

fn save(store: &Store, id: &str, submit: &Submit) -> Result<(), String> {
    store
        .write_submit(id, submit)
        .map_err(|error| format!("the state is not saved: {error}"))
}

/// `harness_pid` keeps the process of the pane: after a clear, the daemon does not know the new
/// session yet.
async fn integration_of(daemon: &Daemon, submit: &Submit, harness_pid: &mut Option<u32>) -> Option<Integration> {
    if let Some(integration) = harness_pid.and_then(|pid| daemon.integrations.of(pid)) {
        return Some(integration);
    }
    if daemon.integrations.harness_pids().is_empty() {
        return None;
    }
    let session = session_id(session_of(submit).await).ok()?;
    *harness_pid = daemon.lock().await.store.live_harness_pid(&session);
    daemon.integrations.of((*harness_pid)?)
}

/// Returns false if no attached integration can run the text. The wait for the answer does not hold
/// up a restart.
async fn run_attached(
    daemon: &Daemon,
    id: &str,
    submit: &mut Submit,
    harness_pid: &mut Option<u32>,
    text: &str,
) -> Result<bool, String> {
    let Some(integration) = integration_of(daemon, submit, harness_pid).await else {
        return Ok(false);
    };
    if daemon.stopping() {
        // A stop would end the text before its answer. The next daemon continues the request.
        std::future::pending::<()>().await;
    }
    submit.wait_for = WaitFor::Answer;
    save(&daemon.lock().await.store, id, submit)?;
    match integration.submit(text.to_string()).await {
        Some(SubmitResult::Ok) => Ok(true),
        Some(SubmitResult::Unsupported) => Ok(false),
        Some(SubmitResult::Failed { error }) => Err(error),
        None => Err("the integration closed its connection before its answer".to_string()),
    }
}

/// The ids of the requests are in the order of their creation.
async fn has_earlier_request(daemon: &Daemon, id: &str, submit: &Submit) -> bool {
    let requests = daemon.lock().await.store.submits();
    requests
        .iter()
        .take_while(|(other, _)| other.as_str() < id)
        .any(|(_, other)| other.pane == submit.pane && other.multiplexer == submit.multiplexer)
}

/// For an integration that reports no sessions, a pause.
async fn new_session_or_pause(submit: &Submit) -> WaitFor {
    match session_of(submit).await {
        Some(old) => WaitFor::Session {
            old,
            since: now_seconds(),
        },
        None => WaitFor::Pause,
    }
}

async fn session_of(submit: &Submit) -> Option<String> {
    let args = ["agent-session", &submit.pane];
    let session = mux(&submit.multiplexer, &args, SCRIPT_TIMEOUT).await.ok()?;
    (!session.is_empty()).then_some(session)
}

async fn wait(daemon: &Daemon, submit: &Submit) -> Result<(), String> {
    let pane = &submit.pane;
    match &submit.wait_for {
        WaitFor::Turn => {
            let left = left_of(daemon.submit_times.turn, submit.created_at);
            mux(&submit.multiplexer, &["agent-wait", pane], left)
                .await
                .map(|_| ())
                .map_err(|error| format!("the agent in {pane} did not end its turn: {error}"))
        }
        WaitFor::Session { old, since } => {
            let left = left_of(daemon.submit_times.session, *since);
            tokio::time::timeout(left, new_session(submit, old))
                .await
                .map_err(|_| format!("no new session in {pane} after the clear"))
        }
        WaitFor::Pause => {
            tokio::time::sleep(daemon.submit_times.pause).await;
            Ok(())
        }
        WaitFor::Answer => Err("the daemon restarted while the integration had the text".to_string()),
        WaitFor::Nothing => Ok(()),
    }
}

fn left_of(limit: Duration, since: i64) -> Duration {
    let waited = u64::try_from(now_seconds() - since).unwrap_or(0);
    limit.saturating_sub(Duration::from_secs(waited))
}

async fn new_session(submit: &Submit, old: &str) {
    while session_of(submit).await.is_none_or(|session| session == old) {
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}
