//! The GitLab Action Cable socket of each host. An event of a watched MR pokes the managed loop of
//! its repo, so that a forge round starts within seconds. A failure of the socket only stops the
//! pokes: the forge rounds go on.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::http::Uri;
use tokio_tungstenite::tungstenite::{self, ClientRequestBuilder, Message};

use crate::daemon::store::log;
use crate::forge::summary::Summary;
use crate::glab;
use crate::paths::StateDirs;

/// Two ping intervals of GitLab.
const SILENT: Duration = Duration::from_secs(6);
const FIRST_WAIT: Duration = Duration::from_secs(1);
const LONGEST_WAIT: Duration = Duration::from_secs(300);
/// A socket that dropped sooner gets the longer wait of a failed connect.
const STABLE: Duration = Duration::from_secs(60);
const AUTH_WAIT: Duration = Duration::from_secs(300);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

const STATUS_QUERY: &str = "subscription m($issuableId: IssuableID!) { mergeRequestMergeStatusUpdated(issuableId: $issuableId) { ... on MergeRequest { iid } } }";

pub struct Cables {
    dirs: StateDirs,
    pokes: mpsc::UnboundedSender<String>,
    hosts: Mutex<HashMap<String, HostCable>>,
}

struct HostCable {
    wanted: watch::Sender<Wanted>,
    task: JoinHandle<()>,
}

/// The state that the socket of a host follows.
#[derive(Clone)]
struct Wanted {
    token: Option<String>,
    /// The watched MRs of each repo slug.
    repos: BTreeMap<String, Vec<Mr>>,
}

#[derive(Clone, PartialEq)]
struct Mr {
    iid: u64,
    /// The database ids, not the `iid`.
    id: u64,
    project_id: u64,
}

impl Cables {
    /// The receiver gets the slug of each repo that an event pokes.
    pub fn new(dirs: StateDirs) -> (Cables, mpsc::UnboundedReceiver<String>) {
        let (pokes, poked) = mpsc::unbounded_channel();
        let cables = Cables {
            dirs,
            pokes,
            hosts: Mutex::new(HashMap::new()),
        };
        (cables, poked)
    }

    /// The watched MRs of the repo `slug` after a forge round with `summary`. A host has a socket
    /// while one of its repos has a watched MR. Each call reads the token of `glab` again, and a
    /// new token gives a new connection.
    pub async fn update(&self, repo: &Path, host: &str, slug: &str, summary: &Summary) {
        let mrs = watched_mrs(summary);
        let Some(url) = cable_url(host).filter(|_| !mrs.is_empty()) else {
            self.remove(slug);
            return;
        };
        let token = read_token(repo, host).await;
        let mut hosts = self.hosts.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(cable) = hosts.get(host) {
            cable.wanted.send_if_modified(|wanted| {
                let new_token = token.is_some() && wanted.token != token;
                if new_token {
                    wanted.token = token;
                }
                let new_mrs = wanted.repos.get(slug) != Some(&mrs);
                wanted.repos.insert(slug.to_string(), mrs);
                new_token || new_mrs
            });
            return;
        }
        let wanted = Wanted {
            token,
            repos: BTreeMap::from([(slug.to_string(), mrs)]),
        };
        let (sender, receiver) = watch::channel(wanted);
        let cable = Cable {
            host: host.to_string(),
            url,
            dirs: self.dirs.clone(),
            pokes: self.pokes.clone(),
        };
        let task = tokio::spawn(cable.run(receiver));
        hosts.insert(host.to_string(), HostCable { wanted: sender, task });
    }

    pub fn remove(&self, slug: &str) {
        let mut hosts = self.hosts.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        hosts.retain(|host, cable| {
            cable
                .wanted
                .send_if_modified(|wanted| wanted.repos.remove(slug).is_some());
            let keep = !cable.wanted.borrow().repos.is_empty();
            if !keep {
                cable.task.abort();
                log(&self.dirs, "", "", &format!("cable {host}: close: no watched MR"));
            }
            keep
        });
    }
}

/// A project or an MR with no id has no subscription.
fn watched_mrs(summary: &Summary) -> Vec<Mr> {
    let Some(project_id) = summary.project_id else {
        return Vec::new();
    };
    summary
        .prs
        .iter()
        .filter_map(|(iid, pr)| {
            Some(Mr {
                iid: *iid,
                id: pr.id?,
                project_id,
            })
        })
        .collect()
}

#[cfg(not(feature = "test-support"))]
fn cable_url(host: &str) -> Option<String> {
    Some(format!("wss://{host}/-/cable"))
}

/// A test daemon opens a socket only to the fake server.
#[cfg(feature = "test-support")]
fn cable_url(_host: &str) -> Option<String> {
    std::env::var("WATCHD_FAKE_CABLE").ok().filter(|url| !url.is_empty())
}

/// `None` if `glab` has no token for the host.
async fn read_token(repo: &Path, host: &str) -> Option<String> {
    let output = glab::run(repo, &["config", "get", "token", "--host", host])
        .await
        .ok()?;
    let token = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (output.status.success() && !token.is_empty()).then_some(token)
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Channel {
    Status,
    Notes,
}

impl Channel {
    const ALL: [Channel; 2] = [Channel::Status, Channel::Notes];

    fn name(self) -> &'static str {
        match self {
            Channel::Status => "status",
            Channel::Notes => "notes",
        }
    }

    /// Without the nonce, two equal GraphQL subscriptions have one identifier, and GitLab ignores
    /// the second.
    fn identifier(self, mr: &Mr, nonce: u64) -> String {
        let identifier = match self {
            Channel::Status => json!({
                "channel": "GraphqlChannel",
                "query": STATUS_QUERY,
                "variables": {"issuableId": format!("gid://gitlab/MergeRequest/{}", mr.id)},
                "operationName": "m",
                "nonce": nonce.to_string(),
            }),
            Channel::Notes => json!({
                "channel": "Noteable::NotesChannel",
                "project_id": mr.project_id,
                "noteable_type": "merge_request",
                "noteable_id": mr.id,
            }),
        };
        identifier.to_string()
    }
}

enum End {
    /// The socket had a `welcome`.
    Dropped(String),
    Failed(String),
    Denied(String),
    NewToken,
}

struct Cable {
    host: String,
    url: String,
    dirs: StateDirs,
    pokes: mpsc::UnboundedSender<String>,
}

impl Cable {
    fn log(&self, slug: &str, text: &str) {
        log(&self.dirs, slug, "", &format!("cable {}: {text}", self.host));
    }

    async fn run(self, mut wanted: watch::Receiver<Wanted>) {
        // Names the provider: a second provider from a dependency makes rustls panic.
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let mut wait = FIRST_WAIT;
        loop {
            let token = wanted.borrow_and_update().token.clone();
            let connect = match token {
                Some(_) => "connect",
                None => "connect with no token",
            };
            self.log("", connect);
            let opened = Instant::now();
            let end = match self.connect(token.as_deref()).await {
                Ok(socket) => {
                    let mut connection = Connection {
                        cable: &self,
                        token,
                        mrs: BTreeMap::new(),
                        subscribed: BTreeMap::new(),
                        rejected: HashSet::new(),
                        nonce: 0,
                    };
                    connection.serve(socket, &mut wanted).await
                }
                Err(end) => end,
            };
            let pause = match end {
                End::Dropped(reason) => {
                    if opened.elapsed() >= STABLE {
                        wait = FIRST_WAIT;
                    }
                    let pause = wait;
                    wait = wait.saturating_mul(2).min(LONGEST_WAIT);
                    self.log("", &format!("drop: {reason}. Reconnect in {} s", pause.as_secs()));
                    pause
                }
                End::Failed(reason) => {
                    let pause = wait;
                    wait = wait.saturating_mul(2).min(LONGEST_WAIT);
                    self.log(
                        "",
                        &format!("connect failed: {reason}. Reconnect in {} s", pause.as_secs()),
                    );
                    pause
                }
                End::Denied(reason) => {
                    self.log(
                        "",
                        &format!("auth failure: {reason}. Retry in {} s", AUTH_WAIT.as_secs()),
                    );
                    AUTH_WAIT
                }
                End::NewToken => {
                    self.log("", "drop: new token. Reconnect now");
                    Duration::ZERO
                }
            };
            tokio::time::sleep(pause).await;
        }
    }

    /// The error texts of `tungstenite` have no request headers, thus no token.
    async fn connect(&self, token: Option<&str>) -> Result<Socket, End> {
        let uri: Uri = self
            .url
            .parse()
            .map_err(|error| End::Failed(format!("{}: {error}", self.url)))?;
        let mut request = ClientRequestBuilder::new(uri)
            .with_header("Origin", format!("https://{}", self.host))
            .with_sub_protocol("actioncable-v1-json");
        if let Some(token) = token {
            request = request.with_header("Authorization", format!("Bearer {token}"));
        }
        match tokio::time::timeout(CONNECT_TIMEOUT, tokio_tungstenite::connect_async(request)).await {
            Ok(Ok((socket, _))) => Ok(socket),
            Ok(Err(tungstenite::Error::Http(response))) => Err(End::Denied(format!("HTTP {}", response.status()))),
            Ok(Err(error)) => Err(End::Failed(error.to_string())),
            Err(_) => Err(End::Failed(format!("no answer in {} s", CONNECT_TIMEOUT.as_secs()))),
        }
    }
}

type Socket = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// The subscriptions of one socket, which GitLab forgets when the socket ends.
struct Connection<'a> {
    cable: &'a Cable,
    token: Option<String>,
    /// Each watched MR by its id, with the slugs of its repos.
    mrs: BTreeMap<u64, (Mr, Vec<String>)>,
    /// The identifier of each subscription.
    subscribed: BTreeMap<(u64, Channel), String>,
    /// GitLab rejected these subscriptions: their MRs get only the forge rounds until the next
    /// connection.
    rejected: HashSet<(u64, Channel)>,
    nonce: u64,
}

impl Connection<'_> {
    async fn serve(&mut self, mut socket: Socket, wanted: &mut watch::Receiver<Wanted>) -> End {
        let mut welcomed = false;
        let mut connect_round = false;
        let lost = |welcomed: bool, reason: String| match welcomed {
            true => End::Dropped(reason),
            false => End::Failed(reason),
        };
        loop {
            let commands = tokio::select! {
                next = tokio::time::timeout(SILENT, socket.next()) => {
                    let text = match next {
                        Ok(Some(Ok(Message::Text(text)))) => text,
                        Ok(Some(Ok(Message::Close(frame)))) => {
                            let reason = frame.map_or(String::new(), |frame| format!(": {} {}", frame.code, frame.reason));
                            return lost(welcomed, format!("close frame{reason}"));
                        }
                        Ok(Some(Ok(_))) => continue,
                        Ok(Some(Err(error))) => return lost(welcomed, error.to_string()),
                        Ok(None) => return lost(welcomed, "socket closed".to_string()),
                        Err(_) => return lost(welcomed, format!("no message for {} s", SILENT.as_secs())),
                    };
                    let Ok(message) = serde_json::from_str::<Value>(text.as_str()) else {
                        continue;
                    };
                    match message["type"].as_str() {
                        Some("welcome") if !welcomed => {
                            welcomed = true;
                            self.cable.log("", "welcome");
                            connect_round = true;
                            match self.follow(wanted) {
                                Some(commands) => commands,
                                None => return End::NewToken,
                            }
                        }
                        Some("disconnect") => {
                            let reason = format!("disconnect {}", message["reason"].as_str().unwrap_or_default());
                            return match welcomed {
                                true => End::Dropped(reason),
                                false => End::Denied(reason),
                            };
                        }
                        Some("confirm_subscription") => {
                            self.confirmed(&message);
                            Vec::new()
                        }
                        Some("reject_subscription") => {
                            self.reject(&message, "reject_subscription");
                            Vec::new()
                        }
                        Some(_) => Vec::new(),
                        None => {
                            self.event(&message);
                            Vec::new()
                        }
                    }
                }
                changed = wanted.changed(), if welcomed => {
                    if changed.is_err() {
                        return End::Dropped("no watched MR".to_string());
                    }
                    match self.follow(wanted) {
                        Some(commands) => commands,
                        None => return End::NewToken,
                    }
                }
            };
            for command in commands {
                if let Err(error) = socket.send(Message::text(command)).await {
                    return lost(welcomed, error.to_string());
                }
            }
            // GitLab sends no events of the time with no socket.
            if std::mem::take(&mut connect_round) {
                for slug in wanted.borrow().repos.keys() {
                    let _ = self.cable.pokes.send(slug.clone());
                }
            }
        }
    }

    /// The commands that bring the subscriptions to the wanted MRs. `None` for a new token.
    fn follow(&mut self, wanted: &mut watch::Receiver<Wanted>) -> Option<Vec<String>> {
        let wanted = wanted.borrow_and_update().clone();
        if wanted.token != self.token {
            return None;
        }
        self.mrs.clear();
        for (slug, mrs) in &wanted.repos {
            for mr in mrs {
                let entry = self.mrs.entry(mr.id).or_insert_with(|| (mr.clone(), Vec::new()));
                entry.1.push(slug.clone());
            }
        }
        let mut commands = Vec::new();
        let mrs = &self.mrs;
        self.subscribed.retain(|(id, _), identifier| {
            let keep = mrs.contains_key(id);
            if !keep {
                commands.push(json!({"command": "unsubscribe", "identifier": identifier}).to_string());
            }
            keep
        });
        for (id, (mr, _)) in &self.mrs {
            for channel in Channel::ALL {
                let key = (*id, channel);
                if self.subscribed.contains_key(&key) || self.rejected.contains(&key) {
                    continue;
                }
                self.nonce += 1;
                let identifier = channel.identifier(mr, self.nonce);
                commands.push(json!({"command": "subscribe", "identifier": identifier}).to_string());
                self.subscribed.insert(key, identifier);
            }
        }
        Some(commands)
    }

    fn subscription(&self, message: &Value) -> Option<((u64, Channel), &Mr, &[String])> {
        let identifier = message["identifier"].as_str()?;
        let (key, _) = self.subscribed.iter().find(|(_, known)| *known == identifier)?;
        let (mr, slugs) = self.mrs.get(&key.0)?;
        Some((*key, mr, slugs))
    }

    fn log_mr(&self, mr: &Mr, slugs: &[String], channel: Channel, text: &str) {
        let slug = slugs.first().map_or("", String::as_str);
        self.cable.log(slug, &format!("{text} !{} {}", mr.iid, channel.name()));
    }

    fn confirmed(&self, message: &Value) {
        if let Some(((_, channel), mr, slugs)) = self.subscription(message) {
            self.log_mr(mr, slugs, channel, "confirm_subscription");
        }
    }

    /// GitLab confirms a GraphQL subscription with an error, and sends the error as a message.
    fn event(&mut self, message: &Value) {
        let body = &message["message"];
        let errors = [&body["result"]["errors"], &body["errors"]]
            .into_iter()
            .filter_map(Value::as_array)
            .find(|errors| !errors.is_empty());
        if let Some(errors) = errors {
            let text = errors[0]["message"].as_str().unwrap_or("error").to_string();
            self.reject(message, &text);
            return;
        }
        if let Some((_, _, slugs)) = self.subscription(message) {
            for slug in slugs {
                let _ = self.cable.pokes.send(slug.clone());
            }
        }
    }

    fn reject(&mut self, message: &Value, reason: &str) {
        let Some((key, mr, slugs)) = self.subscription(message) else {
            return;
        };
        self.log_mr(mr, slugs, key.1, &format!("rejected subscription ({reason}):"));
        self.subscribed.remove(&key);
        self.rejected.insert(key);
    }
}
