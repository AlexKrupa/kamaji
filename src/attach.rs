//! `kamaji attach`: an integration that runs texts itself keeps one connection for each harness
//! process.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::{mpsc, oneshot};

use crate::daemon::Daemon;
use crate::protocol::{FromIntegration, SubmitResult, ToIntegration, send};

/// The attached integrations, by the PID of their harness process.
#[derive(Default)]
pub struct Integrations {
    connections: Mutex<BTreeMap<u32, Connection>>,
    last_number: AtomicU64,
}

struct Connection {
    number: u64,
    texts: mpsc::UnboundedSender<Text>,
    /// The agent waits for the user, for example in a dialog.
    waits: bool,
}

struct Text {
    text: String,
    result: oneshot::Sender<SubmitResult>,
}

pub struct Integration(mpsc::UnboundedSender<Text>);

impl Integration {
    /// `None` if the connection closed before the answer. The text can have run.
    pub async fn submit(self, text: String) -> Option<SubmitResult> {
        let (result, answer) = oneshot::channel();
        let sent = self.0.send(Text { text, result });
        // Only the sender in `Integrations` keeps the connection open.
        drop(self);
        sent.ok()?;
        answer.await.ok()
    }
}

impl Integrations {
    pub fn of(&self, harness_pid: u32) -> Option<Integration> {
        let connections = self.lock();
        connections
            .get(&harness_pid)
            .map(|connection| Integration(connection.texts.clone()))
    }

    pub fn harness_pids(&self) -> Vec<u32> {
        self.lock().keys().copied().collect()
    }

    pub fn waiting_pids(&self) -> Vec<u32> {
        let connections = self.lock();
        let waiting = connections.iter().filter(|(_, connection)| connection.waits);
        waiting.map(|(harness_pid, _)| *harness_pid).collect()
    }

    fn lock(&self) -> MutexGuard<'_, BTreeMap<u32, Connection>> {
        self.connections.lock().expect("the attach lock is never poisoned")
    }

    /// Ends the older connection of the harness process.
    fn attach(&self, harness_pid: u32) -> (Attachment<'_>, mpsc::UnboundedReceiver<Text>) {
        let (texts, receiver) = mpsc::unbounded_channel();
        let number = self.last_number.fetch_add(1, Ordering::Relaxed) + 1;
        self.lock().insert(
            harness_pid,
            Connection {
                number,
                texts,
                waits: false,
            },
        );
        let attachment = Attachment {
            integrations: self,
            harness_pid,
            number,
        };
        (attachment, receiver)
    }
}

/// Removes its connection at the end of the task, also with a panic, but not a newer one.
struct Attachment<'a> {
    integrations: &'a Integrations,
    harness_pid: u32,
    number: u64,
}

impl Attachment<'_> {
    fn set_waits(&self, waits: bool) {
        if let Some(connection) = self.integrations.lock().get_mut(&self.harness_pid)
            && connection.number == self.number
        {
            connection.waits = waits;
        }
    }
}

impl Drop for Attachment<'_> {
    fn drop(&mut self) {
        let mut connections = self.integrations.lock();
        if connections
            .get(&self.harness_pid)
            .is_some_and(|connection| connection.number == self.number)
        {
            connections.remove(&self.harness_pid);
        }
    }
}

pub async fn serve(daemon: Arc<Daemon>, harness_pid: u32, reader: BufReader<OwnedReadHalf>, mut write: OwnedWriteHalf) {
    let (attachment, mut texts) = daemon.integrations.attach(harness_pid);
    let mut lines = reader.lines();
    let mut open: HashMap<String, oneshot::Sender<SubmitResult>> = HashMap::new();
    let mut last_id = 0;
    loop {
        tokio::select! {
            // `None`: a newer connection replaced this one.
            text = texts.recv() => {
                let Some(Text { text, result }) = text else { return };
                last_id += 1;
                let id = last_id.to_string();
                open.insert(id.clone(), result);
                if send(&mut write, &ToIntegration::Submit { id, text }).await.is_err() {
                    return;
                }
            }
            line = lines.next_line() => {
                let Ok(Some(line)) = line else { return };
                match serde_json::from_str(&line) {
                    Ok(FromIntegration::Submitted { id, result }) => {
                        if let Some(open) = open.remove(&id) {
                            let _ = open.send(result);
                        }
                    }
                    Ok(FromIntegration::Waits { waits }) => attachment.set_waits(waits),
                    Err(error) => {
                        daemon.log("", "", &format!("attach {harness_pid}: bad line: {error}"));
                        return;
                    }
                }
            }
        }
    }
}
