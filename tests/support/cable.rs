//! A fake GitLab Action Cable server on `ws://127.0.0.1`. Each connection gets `welcome` and then a
//! ping each second, until `silence`. Each subscribe gets `confirm_subscription`. After `deny`, a
//! new connection gets `disconnect` in place of `welcome`, as gitlab.com sends for a bad token.

use std::io::ErrorKind;
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tungstenite::Message;
use tungstenite::handshake::server::{Request, Response};

pub struct FakeCable {
    pub url: String,
    connections: Arc<Mutex<Vec<Connection>>>,
    denied: Arc<AtomicBool>,
}

#[derive(Default)]
struct Connection {
    headers: [Option<String>; 3],
    /// Each command, with its identifier as a JSON value.
    commands: Vec<Value>,
    outbox: Vec<String>,
    silent: bool,
}

impl FakeCable {
    pub fn start() -> FakeCable {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}/-/cable", listener.local_addr().unwrap());
        let connections = Arc::new(Mutex::new(Vec::new()));
        let denied = Arc::new(AtomicBool::new(false));
        let (shared, denied_shared) = (connections.clone(), denied.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let connections = shared.clone();
                let denied = denied_shared.load(Ordering::SeqCst);
                std::thread::spawn(move || serve(stream, &connections, denied));
            }
        });
        FakeCable {
            url,
            connections,
            denied,
        }
    }

    pub fn deny(&self) {
        self.denied.store(true, Ordering::SeqCst);
    }

    pub fn connection_count(&self) -> usize {
        self.connections.lock().unwrap().len()
    }

    /// The `Authorization`, `Origin`, and `Sec-WebSocket-Protocol` headers of a connection.
    pub fn headers(&self, connection: usize) -> [Option<String>; 3] {
        self.connections.lock().unwrap()[connection].headers.clone()
    }

    /// The identifiers of the commands `command` of a connection, in order.
    pub fn identifiers(&self, connection: usize, command: &str) -> Vec<Value> {
        let connections = self.connections.lock().unwrap();
        let Some(connection) = connections.get(connection) else {
            return Vec::new();
        };
        connection
            .commands
            .iter()
            .filter(|sent| sent["command"] == command)
            .map(|sent| sent["identifier"].clone())
            .collect()
    }

    /// The identifier of the first subscription of the channel, as the client sent it.
    pub fn identifier_of(&self, connection: usize, channel: &str) -> String {
        let identifier = self
            .identifiers(connection, "subscribe")
            .into_iter()
            .find(|identifier| identifier["channel"] == channel)
            .unwrap();
        identifier.to_string()
    }

    pub fn send(&self, connection: usize, message: &Value) {
        self.connections.lock().unwrap()[connection]
            .outbox
            .push(message.to_string());
    }

    /// The connection sends no more pings.
    pub fn silence(&self, connection: usize) {
        self.connections.lock().unwrap()[connection].silent = true;
    }
}

fn serve(stream: TcpStream, connections: &Mutex<Vec<Connection>>, denied: bool) {
    let mut headers: [Option<String>; 3] = Default::default();
    let callback = |request: &Request, mut response: Response| {
        let header = |name: &str| {
            request
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .map(str::to_string)
        };
        headers = [
            header("Authorization"),
            header("Origin"),
            header("Sec-WebSocket-Protocol"),
        ];
        response
            .headers_mut()
            .insert("Sec-WebSocket-Protocol", "actioncable-v1-json".parse().unwrap());
        Ok(response)
    };
    let Ok(mut socket) = tungstenite::accept_hdr(stream, callback) else {
        return;
    };
    socket
        .get_ref()
        .set_read_timeout(Some(Duration::from_millis(50)))
        .unwrap();
    let index = {
        let mut connections = connections.lock().unwrap();
        let first = match denied {
            true => r#"{"type":"disconnect","reason":"invalid_request","reconnect":true}"#,
            false => r#"{"type":"welcome"}"#,
        };
        connections.push(Connection {
            headers,
            outbox: vec![first.to_string()],
            ..Connection::default()
        });
        connections.len() - 1
    };
    let mut pinged = Instant::now();
    loop {
        match socket.read() {
            Ok(Message::Text(text)) => {
                let mut command: Value = serde_json::from_str(text.as_str()).unwrap();
                let identifier = command["identifier"].as_str().unwrap().to_string();
                command["identifier"] = serde_json::from_str(&identifier).unwrap();
                let mut connections = connections.lock().unwrap();
                if command["command"] == "subscribe" {
                    let confirm = json!({"identifier": identifier, "type": "confirm_subscription"});
                    connections[index].outbox.push(confirm.to_string());
                }
                connections[index].commands.push(command);
            }
            Ok(Message::Close(_)) => return,
            Ok(_) => {}
            Err(tungstenite::Error::Io(error))
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(_) => return,
        }
        let (mut outbox, silent) = {
            let mut connections = connections.lock().unwrap();
            let connection = &mut connections[index];
            (std::mem::take(&mut connection.outbox), connection.silent)
        };
        if !silent && pinged.elapsed() >= Duration::from_secs(1) {
            outbox.push(r#"{"type":"ping","message":1}"#.to_string());
            pinged = Instant::now();
        }
        for text in outbox {
            if socket.send(Message::text(text)).is_err() {
                return;
            }
        }
    }
}
