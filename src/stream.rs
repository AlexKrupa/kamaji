//! The Event Streams of GitHub: an event of a watched PR pokes the managed loop of its repo. Each
//! stream is a `gh event listen` process. Without the streams, the forge rounds go on.

use std::collections::{BTreeMap, HashSet};
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinSet;

use crate::daemon::store::log;
use crate::gh;
use crate::paths::StateDirs;
use crate::reconnect::{AUTH_WAIT, Reconnect};

/// Each process has about 21 MB of own memory.
const MAX_STREAMS: usize = 10;
/// One push gives several events in a few seconds, and one forge round sees them all.
const GROUP_TIME: Duration = Duration::from_secs(2);

const EVENT_TYPES: [&str; 6] = [
    "check_suite.status.changed",
    "comment.created",
    "head.changed",
    "merge_conflict",
    "review.submitted",
    "state.changed",
];

/// `gh` sees only at its next event that the daemon is gone, so a shell in its process group waits for
/// the end of stdin, which comes also after a `kill -9` of the daemon.
const STOP_WITH_THE_DAEMON: &str =
    r#"exec 3<&0; (read -r _ <&3; kill -9 0) >/dev/null 2>&1 & exec "$@" </dev/null 3<&-"#;

#[derive(Clone, Debug, PartialEq)]
pub struct WatchedPr {
    pub url: String,
    pub has_agent: bool,
}

pub struct Streams(Arc<Shared>);

struct Shared {
    dirs: StateDirs,
    pokes: mpsc::UnboundedSender<String>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// By slug.
    watched: BTreeMap<String, Vec<WatchedPr>>,
    /// By PR URL. The drop of a sender ends its stream.
    running: BTreeMap<String, oneshot::Sender<()>>,
    tasks: JoinSet<()>,
    /// The slugs whose poke waits for more events.
    grouped: HashSet<String>,
    /// No new stream starts: GitHub or `gh` does not give streams, or the daemon stops.
    closed: bool,
}

impl State {
    /// A running stream goes before a new one of the same rank, so that a round changes few streams.
    fn chosen(&self) -> Vec<String> {
        let mut has_agent: BTreeMap<&str, bool> = BTreeMap::new();
        for pr in self.watched.values().flatten() {
            *has_agent.entry(&pr.url).or_default() |= pr.has_agent;
        }
        let mut prs: Vec<(&str, bool)> = has_agent.into_iter().collect();
        prs.sort_by_key(|(url, has_agent)| (!has_agent, !self.running.contains_key(*url)));
        prs.truncate(MAX_STREAMS);
        prs.into_iter().map(|(url, _)| url.to_string()).collect()
    }
}

impl Streams {
    pub fn new(dirs: StateDirs) -> (Streams, mpsc::UnboundedReceiver<String>) {
        let (pokes, poked) = mpsc::unbounded_channel();
        let shared = Shared {
            dirs,
            pokes,
            state: Mutex::default(),
        };
        (Streams(Arc::new(shared)), poked)
    }

    /// `prs` are the open PRs of the repo.
    pub fn update(&self, slug: &str, prs: Vec<WatchedPr>) {
        let mut state = self.0.state();
        state.watched.insert(slug.to_string(), prs);
        self.follow(&mut state);
    }

    pub fn remove(&self, slug: &str) {
        let mut state = self.0.state();
        state.watched.remove(slug);
        self.follow(&mut state);
    }

    fn follow(&self, state: &mut State) {
        while state.tasks.try_join_next().is_some() {}
        let chosen = state.chosen();
        state.running.retain(|url, _| chosen.contains(url));
        if state.closed {
            return;
        }
        for url in chosen {
            if state.running.contains_key(&url) {
                continue;
            }
            let (sender, stopped) = oneshot::channel();
            let stream = Stream {
                shared: self.0.clone(),
                url: url.clone(),
                stopped,
            };
            state.running.insert(url, sender);
            state.tasks.spawn(stream.run());
        }
    }

    /// Returns after the end of all processes: after an `exec`, no code of the daemon knows them.
    pub async fn stop(&self) {
        let mut tasks = {
            let mut state = self.0.state();
            state.closed = true;
            state.running.clear();
            std::mem::take(&mut state.tasks)
        };
        while tasks.join_next().await.is_some() {}
    }
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn refuse(&self, reason: &str) {
        if !std::mem::replace(&mut self.state().closed, true) {
            let text = format!("streams refused: {reason}. No new stream until the next daemon start");
            log(&self.dirs, "", "", &text);
        }
    }

    fn poke(self: &Arc<Self>, url: &str) {
        let mut state = self.state();
        let watched = state.watched.iter();
        let slugs: Vec<String> = watched
            .filter(|(_, prs)| prs.iter().any(|pr| pr.url == url))
            .map(|(slug, _)| slug.clone())
            .collect();
        for slug in slugs {
            if !state.grouped.insert(slug.clone()) {
                continue;
            }
            let shared = self.clone();
            tokio::spawn(async move {
                tokio::time::sleep(GROUP_TIME).await;
                shared.state().grouped.remove(&slug);
                let _ = shared.pokes.send(slug);
            });
        }
    }
}

enum End {
    Stopped,
    Refused(String),
    /// `lived` is the time since the process first got the stream.
    Ended {
        reason: String,
        lived: Duration,
    },
}

struct Stream {
    shared: Arc<Shared>,
    url: String,
    stopped: oneshot::Receiver<()>,
}

impl Stream {
    fn log(&self, text: &str) {
        log(&self.shared.dirs, "", "", &format!("stream {}: {text}", self.url));
    }

    async fn run(mut self) {
        let mut reconnect = Reconnect::new();
        while !self.shared.state().closed {
            let (reason, lived) = match self.listen().await {
                End::Stopped => {
                    self.log("stop");
                    return;
                }
                End::Refused(reason) => {
                    self.shared.refuse(&reason);
                    return;
                }
                End::Ended { reason, lived } => (reason, lived),
            };
            let pause = match reason.contains("HTTP 401") {
                true => AUTH_WAIT,
                false => reconnect.wait_after(lived),
            };
            let reason = reason.trim_end_matches('.');
            self.log(&format!("end: {reason}. Start again in {} s", pause.as_secs()));
            tokio::select! {
                () = tokio::time::sleep(pause) => {}
                _ = &mut self.stopped => return,
            }
        }
    }

    async fn listen(&mut self) -> End {
        self.log("start");
        let mut child = match spawn(&self.url) {
            Ok(child) => child,
            Err(error) => {
                return End::Ended {
                    reason: error.to_string(),
                    lived: Duration::ZERO,
                };
            }
        };
        let end = self.read(&mut child).await;
        // The end of stdin ends the shell of `STOP_WITH_THE_DAEMON`.
        drop(child.stdin.take());
        let _ = child.start_kill();
        let _ = child.wait().await;
        end
    }

    async fn read(&mut self, child: &mut Child) -> End {
        let mut events = BufReader::new(child.stdout.take().expect("a piped stdout")).lines();
        let mut messages = BufReader::new(child.stderr.take().expect("a piped stderr")).lines();
        let mut attached: Option<Instant> = None;
        let mut errors: Vec<String> = Vec::new();
        loop {
            tokio::select! {
                _ = &mut self.stopped => return End::Stopped,
                Ok(Some(_)) = events.next_line() => self.shared.poke(&self.url),
                message = messages.next_line() => {
                    let Ok(Some(message)) = message else { break };
                    // GitHub sends no events of the time with no stream.
                    if message.starts_with("Listening for events") {
                        self.log("listening");
                        attached.get_or_insert_with(Instant::now);
                        self.shared.poke(&self.url);
                    } else if is_refusal(&message) {
                        return End::Refused(message);
                    } else if !PROGRESS_TEXTS.iter().any(|text| message.contains(text)) {
                        errors.push(message);
                    }
                }
            }
        }
        End::Ended {
            reason: errors.join(" "),
            lived: attached.map_or(Duration::ZERO, |attached| attached.elapsed()),
        }
    }
}

/// `gh` goes on after a line with one of these texts, and its other lines are the error of its end.
const PROGRESS_TEXTS: [&str; 4] = ["Changes made", "retrying: ", "reconnecting", "creating it again"];

/// An older `gh` does not have the command. An unknown event type is an error for all types.
fn is_refusal(message: &str) -> bool {
    let is_forbidden = message.contains("HTTP 403") && !message.contains("rate limit");
    is_forbidden || message.starts_with("unknown command") || message.contains("Unsupported event types")
}

fn spawn(url: &str) -> std::io::Result<Child> {
    let types = EVENT_TYPES.map(|name| format!("com.github.pull_request.{name}.v1"));
    let mut command = Command::new("sh");
    command
        .args(["-c", STOP_WITH_THE_DAEMON, "sh"])
        .args(["gh", "event", "listen", "--follow", "--resource", url])
        .args(["--event", &types.join(",")])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    gh::remove_session_variables(&mut command);
    command.spawn()
}
