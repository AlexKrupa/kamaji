//! The client commands. `wait` exits with 0 for events or no watch, and with 1 for an error.

use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::io::BufReader;
use tokio::net::UnixStream;

use crate::config::Config;
use crate::core::eventlog::RouteAction;
use crate::core::filter::kinds;
use crate::core::role::Role;
use crate::core::watches::{DEFAULT_MAX_INTERVAL_SECONDS, HubMode};
use crate::core::works::WorkLine;
use crate::core::worktrees::PhaseSource;
use crate::daemon::store::Store;
use crate::forge::event::EventKind;
use crate::forge::pr_number;
use crate::key::{canonical_top, digits, repo_slug, watch_key, worktree_top};
use crate::local::{git, repo_of, shared_refs, work_branch};
use crate::next_phase;
use crate::paths::{ClientDirs, StateDirs, session_id};
use crate::platform::{local_time, process_alive, spawn_detached};
use crate::protocol::{
    Answer, Envelope, Request, Response, StatusReport, SubmitRequest, WaitRequest, WatchRequest, receive, send,
};
use crate::view::view_text;

fn die(message: &str) -> i32 {
    eprintln!("kamaji: {message}");
    1
}

#[derive(Default)]
struct WatchArgs {
    repo: Option<PathBuf>,
    max_interval_seconds: u64,
    session: Option<String>,
    reset: bool,
    review: bool,
    prs: Vec<u64>,
    manual: bool,
    /// Unchecked, because the role comes from the target.
    events: Vec<String>,
}

impl WatchArgs {
    fn parse(args: Vec<String>) -> Result<WatchArgs, String> {
        let mut parsed = WatchArgs {
            max_interval_seconds: DEFAULT_MAX_INTERVAL_SECONDS,
            ..WatchArgs::default()
        };
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--repo" => parsed.repo = Some(args.next().ok_or("--repo needs a path")?.into()),
                "--max-interval" => {
                    parsed.max_interval_seconds = args
                        .next()
                        .filter(|value| digits(value))
                        .and_then(|value| value.parse::<u64>().ok())
                        .filter(|minutes| *minutes > 0)
                        .and_then(|minutes| minutes.checked_mul(60))
                        .ok_or("--max-interval needs minutes")?;
                }
                "--session" => parsed.session = Some(session_id(args.next())?),
                "--reset" => parsed.reset = true,
                "--review" => parsed.review = true,
                "--manual" => parsed.manual = true,
                "--pr" => parsed.prs.push(pr_number(args.next()).ok_or("--pr needs a PR number")?),
                "--events" => {
                    let names = args.next().unwrap_or_default();
                    parsed.events = names
                        .split(',')
                        .filter(|name| !name.is_empty())
                        .map(str::to_string)
                        .collect();
                    if parsed.events.is_empty() {
                        return Err("--events needs kinds".to_string());
                    }
                }
                _ => return Err(format!("unexpected argument: {arg}")),
            }
        }
        if parsed.review && parsed.prs.len() != 1 {
            return Err("--review needs exactly one --pr".to_string());
        }
        Ok(parsed)
    }
}

fn kind_name(kind: EventKind) -> String {
    serde_json::to_value(kind)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_default()
}

fn hub_mode_of(manual: bool, role: Role) -> Result<HubMode, String> {
    match (manual, role) {
        (false, _) => Ok(HubMode::Auto),
        (true, Role::Hub) => Ok(HubMode::Manual),
        (true, Role::Mine | Role::Theirs | Role::Bot) => {
            Err(format!("--manual applies only to a hub watch, not {}", role.as_str()))
        }
    }
}

fn chosen_kinds(names: &[String], role: Role) -> Result<Vec<EventKind>, String> {
    if role == Role::Hub && !names.is_empty() {
        return Err("--events: a hub watch has no event kinds".to_string());
    }
    let allowed = kinds(role);
    names
        .iter()
        .map(|name| {
            serde_json::from_value::<EventKind>(serde_json::Value::String(name.clone()))
                .ok()
                .filter(|kind| allowed.contains(kind))
                .ok_or_else(|| {
                    let list: Vec<String> = allowed.iter().copied().map(kind_name).collect();
                    format!(
                        "--events {name}: not a kind of the {} role. Kinds: {}",
                        role.as_str(),
                        list.join(", ")
                    )
                })
        })
        .collect()
}

struct Target {
    top: PathBuf,
    slug: String,
    key: String,
    role: Role,
}

fn is_author_worktree(top: &Path) -> bool {
    let main = repo_of(top);
    if main.is_some() && main != top.canonicalize().ok() {
        return true;
    }
    let branch = git(top, &["symbolic-ref", "--short", "-q", "HEAD"]).ok();
    let branch = branch.as_deref().map(str::trim_end);
    let trunk = shared_refs(top).trunk;
    branch.is_some() && trunk.is_some() && branch != trunk.as_deref()
}

fn target(args: &WatchArgs) -> Result<Target, String> {
    let current = std::env::current_dir().map_err(|error| error.to_string())?;
    let repo = args.repo.as_ref().map_or(current.clone(), |repo| current.join(repo));
    let shown = args.repo.clone().unwrap_or(current);
    let not_a_repo = || format!("not a git repo: {}", shown.display());
    let git_dir = std::process::Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args(["rev-parse", "--git-dir"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    if !git_dir.is_ok_and(|status| status.success()) {
        return Err(not_a_repo());
    }
    let top = worktree_top(&repo)?;
    let slug = repo_slug(&repo)?;
    // A `mine` watch with no `--pr` waits for the events of all PRs of the worktree.
    let role = match (args.review, args.prs.is_empty()) {
        (true, _) => match worktree_role(&top) {
            Some(role @ (Role::Bot | Role::Mine)) => role,
            _ => Role::Theirs,
        },
        (false, false) => Role::Mine,
        (false, true) if is_author_worktree(&top) => Role::Mine,
        (false, true) => Role::Hub,
    };
    let key = watch_key(&top, role, args.review.then(|| args.prs.first().copied()).flatten())?;
    Ok(Target { top, slug, key, role })
}

fn worktree_role(top: &Path) -> Option<Role> {
    let top = top.canonicalize().ok()?;
    Store::new(StateDirs::for_client(&top).dirs).worktree(&top)?.role
}

fn current_client() -> ClientDirs {
    StateDirs::for_client(&std::env::current_dir().unwrap_or_default())
}

async fn connect(client: &ClientDirs, start: bool) -> Result<UnixStream, String> {
    let dirs = &client.dirs;
    if let Ok(stream) = UnixStream::connect(dirs.socket()).await {
        return Ok(stream);
    }
    if !client.start {
        let base = dirs.kamaji.parent().unwrap_or(&dirs.kamaji);
        return Err(format!(
            "no kamaji daemon in {}, run: kamaji/sample/sample start",
            base.display()
        ));
    }
    // A daemon that cannot make its state folder has no log.
    let failed = || match dirs.log().exists() {
        true => format!("the daemon did not start, see {}", dirs.log().display()),
        false => format!(
            "the daemon did not start, and it has no log in {}",
            dirs.kamaji.display()
        ),
    };
    if !start {
        return Err(failed());
    }
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    spawn_detached(&exe, &["daemon"]).map_err(|error| format!("{}: {error}", failed()))?;
    for _ in 0..50 {
        tokio::time::sleep(Duration::from_millis(200)).await;
        if let Ok(stream) = UnixStream::connect(dirs.socket()).await {
            return Ok(stream);
        }
    }
    Err(failed())
}

fn envelope(request: Request) -> Envelope {
    Envelope {
        folder: std::env::current_dir().ok(),
        request,
    }
}

async fn ask(client: &ClientDirs, request: &Request, start: bool) -> Result<Response, String> {
    let stream = connect(client, start).await?;
    let (read, mut write) = stream.into_split();
    send(&mut write, &envelope(request.clone()))
        .await
        .map_err(|error| error.to_string())?;
    match receive(&mut BufReader::new(read)).await {
        Ok(Some(response)) => Ok(response),
        Ok(None) => Err("the daemon closed the socket".to_string()),
        Err(error) => Err(error.to_string()),
    }
}

pub async fn watch(args: Vec<String>) -> i32 {
    let args = match WatchArgs::parse(args) {
        Ok(args) => args,
        Err(message) => return die(&message),
    };
    let Some(session) = args.session.clone() else {
        return die("watch needs --session");
    };
    let target = match target(&args) {
        Ok(target) => target,
        Err(message) => return die(&message),
    };
    let hub_mode = match hub_mode_of(args.manual, target.role) {
        Ok(hub_mode) => hub_mode,
        Err(message) => return die(&message),
    };
    let events = match chosen_kinds(&args.events, target.role) {
        Ok(events) => events,
        Err(message) => return die(&message),
    };
    let client = StateDirs::for_client(&target.top);
    let request = Request::Watch(WatchRequest {
        key: target.key,
        slug: target.slug,
        repo: target.top,
        role: target.role,
        prs: args.prs,
        max_interval_seconds: args.max_interval_seconds,
        session,
        reset: args.reset,
        events,
        hub_mode,
    });
    ask_ok(&client, &request).await
}

pub async fn wait(args: Vec<String>) -> i32 {
    let mut session = None;
    let mut harness_pid = None;
    let mut inherit_watches = false;
    let mut dir = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--session" => match session_id(args.next()) {
                Ok(id) => session = Some(id),
                Err(message) => return die(&message),
            },
            "--harness-pid" => match args
                .next()
                .filter(|value| digits(value))
                .and_then(|value| value.parse().ok())
            {
                Some(pid) => harness_pid = Some(pid),
                None => return die("--harness-pid needs a PID"),
            },
            "--inherit-watches" => inherit_watches = true,
            "--dir" => match args.next() {
                Some(path) => dir = Some(std::env::current_dir().unwrap_or_default().join(path)),
                None => return die("--dir needs a path"),
            },
            _ => return die(&format!("unexpected argument: {arg}")),
        }
    }
    let Some(session) = session else {
        return die("wait needs --session");
    };
    let Some(harness_pid) = harness_pid else {
        return die("wait needs --harness-pid");
    };
    let tick = std::env::var("WATCH_CLIENT_TICK")
        .ok()
        .and_then(|value| value.parse().ok())
        .map_or(Duration::from_secs(3), Duration::from_secs);
    let client = current_client();
    // No session record means no watch, and a stopped daemon has no watch of any session. A
    // session in a managed repo can get a watch from the start rule.
    let start = inherit_watches
        || client.dirs.session(&session).exists()
        || dir.as_deref().is_some_and(|dir| is_managed(&client, dir));
    let request = envelope(Request::Wait(WaitRequest {
        session,
        harness_pid,
        inherit_watches,
        dir,
        takes_lines: true,
    }));
    loop {
        // A gone harness process reads no events: they stay in the inbox for the next waiter.
        if !process_alive(harness_pid) {
            return 0;
        }
        let stream = match connect(&client, start).await {
            Ok(stream) => stream,
            Err(_) if !start => return 0,
            Err(message) => return die(&message),
        };
        let (read, mut write) = stream.into_split();
        if send(&mut write, &request).await.is_ok() {
            let mut reader = BufReader::new(read);
            let receiving = receive(&mut reader);
            tokio::pin!(receiving);
            let mut ticks = tokio::time::interval(tick);
            ticks.tick().await;
            let received = loop {
                // An answer that came is not lost: the daemon took its events from the inbox.
                tokio::select! {
                    biased;
                    received = &mut receiving => break received,
                    _ = ticks.tick() => {
                        if !process_alive(harness_pid) {
                            return 0;
                        }
                    }
                }
            };
            if let Ok(Some(response)) = received {
                return deliver(response);
            }
        }
        // The daemon closed the socket, for example for a restart.
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

fn is_managed(client: &ClientDirs, dir: &Path) -> bool {
    repo_of(dir).is_some_and(|repo| Store::new(client.dirs.clone()).repos().contains(&repo))
}

#[derive(serde::Serialize)]
struct GuidedLine<'a> {
    #[serde(flatten)]
    line: &'a WorkLine,
    guide: &'a Path,
}

fn deliver(response: Response) -> i32 {
    match response {
        Response::Events {
            events,
            replaced,
            started,
            lines,
        } => {
            let started = started.iter().map(|key| {
                let name = serde_json::to_string(&key.key).expect("a key serializes");
                let role = key.role.as_str();
                let file = serde_json::to_string(&key.role.role_file().to_string_lossy()).expect("a path serializes");
                format!(r#"{{"kind":"watch-started","key":{name},"role":"{role}","role_file":{file}}}"#)
            });
            let replaced = replaced.iter().map(|key| {
                let name = serde_json::to_string(&key.key).expect("a key serializes");
                format!(r#"{{"kind":"replaced","key":{name},"role":"{}"}}"#, key.role.as_str())
            });
            let events = events
                .iter()
                .map(|event| serde_json::to_string(event).expect("an event serializes"));
            let guide = WorkLine::guide_file();
            let lines = lines.iter().map(|line| {
                let guided = GuidedLine { line, guide: &guide };
                serde_json::to_string(&guided).expect("a line serializes")
            });
            let all = started.chain(replaced).chain(events).chain(lines);
            let text: String = all.map(|line| line + "\n").collect();
            match std::io::Write::write_all(&mut std::io::stdout(), text.as_bytes()) {
                Ok(()) => 0,
                Err(error) => die(&format!("stdout: {error}")),
            }
        }
        Response::Error { text } => {
            eprint!("{text}");
            1
        }
        Response::Replaced => 0,
        Response::Status(_)
        | Response::Ok { .. }
        | Response::Report { .. }
        | Response::Text { .. }
        | Response::Cell { .. }
        | Response::State(_)
        | Response::View { .. } => die("unexpected answer of the daemon"),
    }
}

pub async fn unwatch(args: Vec<String>) -> i32 {
    let args = match WatchArgs::parse(args) {
        Ok(args) => args,
        Err(message) => return die(&message),
    };
    let Some(session) = args.session.clone() else {
        return die("unwatch needs --session");
    };
    let target = match target(&args) {
        Ok(target) => target,
        Err(message) => return die(&message),
    };
    let client = StateDirs::for_client(&target.top);
    let request = Request::Unwatch {
        key: target.key,
        slug: target.slug,
        role: target.role,
        session,
        repo: Some(target.top),
    };
    ask_ok(&client, &request).await
}

async fn ask_ok(client: &ClientDirs, request: &Request) -> i32 {
    ask_text(client, request, |_| None).await
}

async fn ask_text(client: &ClientDirs, request: &Request, text: impl FnOnce(&PhaseSource) -> Option<String>) -> i32 {
    match ask(client, request, true).await {
        Ok(Response::Ok { work }) => {
            if let Some(text) = work.as_ref().and_then(text) {
                println!("{text}");
            }
            0
        }
        Ok(Response::Error { text }) => die(&text),
        Ok(_) => die("unexpected answer of the daemon"),
        Err(message) => die(&message),
    }
}

pub async fn role(args: Vec<String>) -> i32 {
    match role_request(args) {
        Ok(request) => ask_ok(&current_client(), &request).await,
        Err(text) => die(&text),
    }
}

fn role_request(args: Vec<String>) -> Result<Request, String> {
    let mut args = args.into_iter();
    let value: Vec<String> = args.next().into_iter().collect();
    let role = one_value::<Role>(value, "role")?;
    let mut session = None;
    let mut manual = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--session" => session = Some(session_id(args.next())?),
            "--manual" => manual = true,
            _ => return Err(format!("unexpected argument: {arg}")),
        }
    }
    if role != Role::Hub && (session.is_some() || manual) {
        return Err(format!(
            "--session and --manual apply only to the hub role, not {}",
            role.as_str()
        ));
    }
    if manual && session.is_none() {
        return Err("--manual needs --session".to_string());
    }
    Ok(Request::Role {
        role,
        session,
        hub_mode: hub_mode_of(manual, role)?,
    })
}

pub async fn kind(args: Vec<String>) -> i32 {
    match known_kind(args) {
        Ok((kind, config)) => {
            let text = |work: &PhaseSource| next_phase::after_kind(&config, work);
            ask_text(&current_client(), &Request::Kind { kind }, text).await
        }
        Err(text) => die(&text),
    }
}

fn known_kind(args: Vec<String>) -> Result<(String, Config), String> {
    let kind = one_value::<String>(args, "kind")?;
    let config = crate::config::load(Path::new(".")).map_err(|error| error.to_string())?;
    let kinds: Vec<&str> = config.kinds.0.keys().map(String::as_str).collect();
    match (kinds.contains(&kind.as_str()), kinds.is_empty()) {
        (true, _) => Ok((kind, config)),
        (false, false) => Err(format!("unknown kind: {kind}. Kinds: {}", kinds.join(", "))),
        (false, true) => Err(format!("unknown kind: {kind}. The kamaji config has no kinds")),
    }
}

pub async fn work(args: Vec<String>) -> i32 {
    let request = || -> Result<Request, String> {
        let mut args = args.into_iter();
        let (mut ticket, mut title, mut name, mut parent) = (None, None, None, None);
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--ticket" => ticket = Some(ticket_id(args.next())?),
                "--title" => title = Some(args.next().ok_or("--title needs a title")?),
                "--name" => name = Some(one_line(args.next()).ok_or("--name needs a title")?),
                "--parent" => {
                    let folder = args.next().filter(|folder| !folder.is_empty());
                    parent = Some(
                        std::env::current_dir()
                            .unwrap_or_default()
                            .join(folder.ok_or("--parent needs a path")?),
                    );
                }
                _ => return Err(format!("unexpected argument: {arg}")),
            }
        }
        Ok(Request::Work {
            ticket,
            title,
            name,
            parent,
        })
    };
    match request() {
        Ok(request) => ask_ok(&current_client(), &request).await,
        Err(text) => die(&text),
    }
}

/// `kamaji works` prints a title in one field of one line. None for a blank text.
fn one_line(text: Option<String>) -> Option<String> {
    let words: Vec<String> = text?.split_whitespace().map(str::to_string).collect();
    (!words.is_empty()).then(|| words.join(" "))
}

pub async fn works() -> i32 {
    print_answer(&Request::Works).await
}

pub async fn message(args: Vec<String>) -> i32 {
    match values(args, "message <work id>|parent|children <text>") {
        Ok([to, text]) => print_answer(&Request::Message { to, text }).await,
        Err(text) => die(&text),
    }
}

pub async fn after(args: Vec<String>) -> i32 {
    match values(args, "after <work id>") {
        Ok([work]) => ask_ok(&current_client(), &Request::After { work }).await,
        Err(text) => die(&text),
    }
}

pub async fn done(args: Vec<String>) -> i32 {
    match values(args, "done <result>") {
        Ok([result]) => ask_ok(&current_client(), &Request::Done { result }).await,
        Err(text) => die(&text),
    }
}

fn values<const N: usize>(args: Vec<String>, usage: &str) -> Result<[String; N], String> {
    <[String; N]>::try_from(args)
        .ok()
        .filter(|values| values.iter().all(|value| !value.trim().is_empty()))
        .ok_or_else(|| format!("usage: kamaji {usage}"))
}

async fn print_answer(request: &Request) -> i32 {
    match ask(&current_client(), request, true).await {
        Ok(Response::Text { text }) => {
            if !text.is_empty() {
                println!("{text}");
            }
            0
        }
        Ok(Response::Error { text }) => die(&text),
        Ok(_) => die("unexpected answer of the daemon"),
        Err(message) => die(&message),
    }
}

/// With no arguments, it prints the ticket id from the state files, so that a script starts no
/// daemon.
pub async fn ticket(args: Vec<String>) -> i32 {
    if args.is_empty() {
        return match current_ticket() {
            Ok(id) => {
                id.iter().for_each(|id| println!("{id}"));
                0
            }
            Err(text) => die(&text),
        };
    }
    match ticket_request(args) {
        Ok(request) => ask_ok(&current_client(), &request).await,
        Err(text) => die(&text),
    }
}

fn ticket_request(args: Vec<String>) -> Result<Request, String> {
    let mut args = args.into_iter();
    let (mut id, mut title) = (None, None);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--title" => title = Some(args.next().ok_or("--title needs a title")?),
            _ if id.is_none() && !arg.starts_with("--") => id = Some(ticket_id(Some(arg))?),
            _ => return Err(format!("unexpected argument: {arg}")),
        }
    }
    let id = id.ok_or("--title needs a ticket id")?;
    Ok(Request::Ticket { id, title })
}

/// Outside a git worktree, none.
fn current_ticket() -> Result<Option<String>, String> {
    let Some(top) = canonical_top(Path::new(".")) else {
        return Ok(None);
    };
    let tickets = crate::config::load(&top).map_err(|error| error.to_string())?.tickets();
    let state = Store::new(current_client().dirs).worktree(&top);
    let branch = work_branch(&top);
    let work = state
        .as_ref()
        .and_then(|state| state.work_of_checkout(branch.as_deref()));
    let branch = branch.or_else(|| work?.branches.first().cloned());
    Ok(tickets.id_of(work, branch.as_deref()))
}

fn one_value<T: serde::de::DeserializeOwned>(args: Vec<String>, name: &str) -> Result<T, String> {
    let mut args = args.into_iter();
    let Some(value) = args.next() else {
        return Err(format!("{name} needs a {name}"));
    };
    if let Some(arg) = args.next() {
        return Err(format!("unexpected argument: {arg}"));
    }
    serde_json::from_value::<T>(serde_json::Value::String(value.clone()))
        .map_err(|_| format!("unknown {name}: {value}"))
}

/// It reads only the config.
pub fn branch_name(args: Vec<String>) -> i32 {
    let name = || -> Result<String, String> {
        let mut ticket = None;
        let mut slug = None;
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--ticket" => ticket = Some(ticket_id(args.next())?),
                _ if slug.is_none() && !arg.starts_with("--") => slug = Some(arg),
                _ => return Err(format!("unexpected argument: {arg}")),
            }
        }
        let slug = slug.filter(|slug| !slug.is_empty()).ok_or("branch-name needs a slug")?;
        let config = crate::config::load(Path::new(".")).map_err(|error| error.to_string())?;
        Ok(config.branch.format.name(ticket.as_deref(), &slug))
    };
    match name() {
        Ok(name) => {
            println!("{name}");
            0
        }
        Err(message) => die(&message),
    }
}

fn ticket_id(value: Option<String>) -> Result<String, String> {
    value
        .filter(|id| !id.is_empty() && !id.contains(char::is_whitespace))
        .ok_or_else(|| "a ticket id has one or more characters and no whitespace".to_string())
}

/// It needs no daemon and no repo.
pub fn root() -> i32 {
    println!("{}", crate::paths::root().display());
    0
}

/// A list of strings or the kinds print one line for each item. An unset key prints nothing.
pub fn config(args: Vec<String>) -> i32 {
    let mut args = args.into_iter();
    match args.next().as_deref() {
        Some("get") => {}
        Some(arg) => return die(&format!("unknown config command: {arg}")),
        None => return die("config needs a command: get"),
    }
    let mut key = None;
    let mut repo = PathBuf::from(".");
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--repo" => match args.next() {
                Some(path) => repo = PathBuf::from(path),
                None => return die("--repo needs a path"),
            },
            _ if key.is_none() => key = Some(arg),
            _ => return die(&format!("unexpected argument: {arg}")),
        }
    }
    let Some(key) = key else {
        return die("config get needs a key");
    };
    let config = match crate::config::load(&repo) {
        Ok(config) => config,
        Err(error) => return die(&error.to_string()),
    };
    if let Some(name) = key.strip_prefix("skills.") {
        println!("{}", config.skills.resolve(name));
        return 0;
    }
    if key == "kinds" {
        for (kind, phases) in &config.kinds.0 {
            println!("{kind} {}", phases.join(" "));
        }
        return 0;
    }
    if let Some(phase) = key.strip_prefix("phases.").filter(|phase| !phase.contains('.')) {
        return match phase_skill(&config, phase) {
            Ok(skill) => {
                println!("{skill}");
                0
            }
            Err(message) => die(&message),
        };
    }
    let tree = serde_json::to_value(config).unwrap_or_default();
    let value = key.split('.').try_fold(&tree, |value, part| value.get(part));
    match value {
        Some(serde_json::Value::String(text)) => println!("{text}"),
        Some(serde_json::Value::Bool(flag)) => println!("{flag}"),
        Some(serde_json::Value::Array(items)) if items.iter().all(serde_json::Value::is_string) => {
            items
                .iter()
                .filter_map(serde_json::Value::as_str)
                .for_each(|item| println!("{item}"));
        }
        Some(serde_json::Value::Null) => {}
        _ => return die(&format!("unknown key: {key}")),
    }
    0
}

fn phase_skill(config: &Config, phase: &str) -> Result<String, String> {
    let entry = config
        .phases
        .0
        .get(phase)
        .ok_or_else(|| format!("unknown phase: {phase}"))?;
    match &entry.skill {
        Some(skill) => Ok(config.skills.resolve(skill).to_string()),
        None => Err(format!(
            "no skill for the phase {phase}: set phases.{phase}.skill in the kamaji config"
        )),
    }
}

/// A path prints the text for the phases after the phase of the file, with `--new` only at the
/// first record of the file. A file outside the artifact folders needs no daemon.
pub async fn artifact(args: Vec<String>) -> i32 {
    let mut args = args.into_iter().peekable();
    let only_new = args.next_if(|arg| arg == "--new").is_some();
    let Some(target) = args.next() else {
        return die("artifact needs a path");
    };
    if let Some(arg) = args.next() {
        return die(&format!("unexpected argument: {arg}"));
    }
    let config = match crate::config::load(Path::new(".")) {
        Ok(config) => config,
        Err(error) => return die(&error.to_string()),
    };
    let folders = config.artifact_folders();
    if target == "--folders" {
        folders.names().for_each(|name| println!("{name}"));
        return 0;
    }
    let target = match std::path::absolute(&target) {
        Ok(path) => path.to_string_lossy().into_owned(),
        Err(error) => return die(&format!("{target}: {error}")),
    };
    let Some(folder) = folders.find(&target) else {
        return 0;
    };
    let text = |work: &PhaseSource| {
        let phase = folder.is_phase.then_some(&folder.name)?;
        next_phase::after_file(&config, work, phase)
    };
    ask_text(&current_client(), &Request::Artifact { target, only_new }, text).await
}

/// It needs no daemon and no repo.
pub fn artifacts_root(args: Vec<String>) -> i32 {
    let folder = || -> Result<PathBuf, String> {
        let slug = match optional_value(args)? {
            Some(name) => name,
            None => repo_slug(Path::new("."))?,
        };
        let config = crate::config::load(Path::new(".")).map_err(|error| error.to_string())?;
        Ok(config.artifacts.folder_of(&slug))
    };
    match folder() {
        Ok(folder) => {
            println!("{}", folder.display());
            0
        }
        Err(message) => die(&message),
    }
}

/// It needs no daemon and no repo.
pub fn repo_name(args: Vec<String>) -> i32 {
    let folder = optional_value(args).map(|folder| folder.unwrap_or_else(|| ".".to_string()));
    match folder.and_then(|folder| repo_slug(Path::new(&folder))) {
        Ok(name) => {
            println!("{name}");
            0
        }
        Err(message) => die(&message),
    }
}

fn optional_value(args: Vec<String>) -> Result<Option<String>, String> {
    let mut args = args.into_iter();
    let value = args.next();
    match args.next() {
        Some(arg) => Err(format!("unexpected argument: {arg}")),
        None => Ok(value),
    }
}

/// The variables that `bin/mux.sh` and its backends read to find the multiplexer and its session.
const MULTIPLEXER: [&str; 4] = ["HERDR_ENV", "HERDR_SOCKET_PATH", "REX_SESSION", "REX_BIN_DIR"];

pub async fn submit_after_turn(args: Vec<String>) -> i32 {
    let mut args = args.into_iter().peekable();
    let Some(pane) = args.next().filter(|pane| !pane.is_empty()) else {
        return die("submit-after-turn needs a pane");
    };
    let mut clear = None;
    if args.next_if(|arg| arg == "--clear").is_some() {
        match args.next().filter(|title| !title.is_empty()) {
            Some(title) => clear = Some(format!("clear {title}")),
            None => return die("--clear needs a title"),
        }
    }
    let actions: Vec<String> = args.collect();
    let mut prompt = String::new();
    if let Err(error) = std::io::Read::read_to_string(&mut std::io::stdin(), &mut prompt) {
        return die(&format!("submit-after-turn: could not read the prompt: {error}"));
    }
    let prompt = prompt.trim_end_matches('\n').to_string();
    if prompt.is_empty() && actions.is_empty() {
        return die("submit-after-turn needs a prompt on stdin or an action");
    }
    let multiplexer = MULTIPLEXER
        .iter()
        .filter_map(|name| Some((name.to_string(), std::env::var(name).ok()?)))
        .collect();
    let request = Request::SubmitAfterTurn(SubmitRequest {
        pane,
        multiplexer,
        actions: clear.into_iter().chain(actions).collect(),
        prompt,
    });
    ask_ok(&current_client(), &request).await
}

pub async fn route(args: Vec<String>) -> i32 {
    let mut repo = None;
    let mut number = None;
    let mut row = None;
    let mut note = None;
    let mut reset_local = false;
    let mut action = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--repo" => match args.next() {
                Some(path) => repo = Some(PathBuf::from(path)),
                None => return die("--repo needs a path"),
            },
            "--pr" => match pr_number(args.next()) {
                Some(parsed) => number = Some(parsed),
                None => return die("--pr needs a PR number"),
            },
            "--row" => match args.next().and_then(|text| text.parse::<u64>().ok()) {
                Some(parsed) => row = Some(parsed),
                None => return die("--row needs a row number"),
            },
            "--note" => match args.next() {
                Some(text) => note = Some(text),
                None => return die("--note needs a text"),
            },
            "--reset-local" => reset_local = true,
            "--action" => match args.next() {
                Some(value) => action = Some(value),
                None => return die("--action needs an action"),
            },
            "--session" => {
                if let Err(message) = session_id(args.next()) {
                    return die(&message);
                }
            }
            _ => return die(&format!("unexpected argument: {arg}")),
        }
    }
    let action_text = action.unwrap_or_default();
    let unknown = || die(&format!("unknown action: {action_text}"));
    let choice = match (number, row) {
        (Some(_), Some(_)) => return die("give one of --pr and --row"),
        (None, None) => return die("route needs --pr or --row"),
        (Some(_), None) if reset_local => return die("--reset-local needs --row"),
        (Some(number), None) => match (RouteAction::parse(&action_text), &note) {
            (_, Some(_)) => return die("--note needs --row"),
            (Some(action), None) => RouteChoice::Action(number, action),
            (None, None) => return unknown(),
        },
        (None, Some(row)) => match (Answer::parse(&action_text), &note) {
            (Some(answer), _) => RouteChoice::Answer(row, answer),
            (None, _) => return unknown(),
        },
    };
    let target = match target(&WatchArgs {
        repo,
        ..WatchArgs::default()
    }) {
        Ok(target) => target,
        Err(message) => return die(&message),
    };
    let client = StateDirs::for_client(&target.top);
    let key = target.key;
    match choice {
        RouteChoice::Action(number, action) => ask_ok(&client, &Request::Route { key, number, action }).await,
        RouteChoice::Answer(row, action) => {
            let note = note.unwrap_or_default();
            let answer = Request::Answer {
                key,
                row,
                action,
                note,
                reset_local,
            };
            match ask(&client, &answer, true).await {
                Ok(Response::Cell { text }) => {
                    println!("{text}");
                    0
                }
                Ok(Response::Ok { .. }) => 0,
                Ok(Response::Error { text }) if action == Answer::Start => {
                    eprintln!("{text}");
                    1
                }
                Ok(Response::Error { text }) => die(&text),
                Ok(_) => die("unexpected answer of the daemon"),
                Err(message) => die(&message),
            }
        }
    }
}

enum RouteChoice {
    Action(u64, RouteAction),
    Answer(u64, Answer),
}

/// With no view, it prints nothing.
pub async fn rows(args: Vec<String>) -> i32 {
    let args = match WatchArgs::parse(args) {
        Ok(args) => args,
        Err(message) => return die(&message),
    };
    let target = match target(&args) {
        Ok(target) => target,
        Err(message) => return die(&message),
    };
    let request = Request::View { key: target.key };
    match ask(&StateDirs::for_client(&target.top), &request, true).await {
        Ok(Response::View { view }) => {
            if let Some(view) = view {
                print!("{}", view_text(&view));
            }
            0
        }
        Ok(Response::Error { text }) => die(&text),
        Ok(_) => die("unexpected answer of the daemon"),
        Err(message) => die(&message),
    }
}

/// Without `--print`, only errors print.
pub async fn report(args: Vec<String>) -> i32 {
    let print = args.iter().any(|arg| arg == "--print");
    let args = args.into_iter().filter(|arg| arg != "--print").collect();
    let args = match WatchArgs::parse(args) {
        Ok(args) => args,
        Err(message) => return die(&message),
    };
    let target = match target(&args) {
        Ok(target) => target,
        Err(message) => return die(&message),
    };
    let mut text = String::new();
    let _ = std::io::Read::read_to_string(&mut std::io::stdin(), &mut text);
    if text.trim().is_empty() {
        text = "{}".to_string();
    }
    let value: serde_json::Value = match serde_json::from_str(&text) {
        Ok(value @ serde_json::Value::Object(_)) => value,
        _ => return die("report needs a JSON object on stdin"),
    };
    let input = match serde_json::from_value(value) {
        Ok(input) => input,
        Err(error) => return die(&format!("report: could not read the input: {error}")),
    };
    let request = Request::Report {
        key: target.key,
        role: target.role,
        prs: args.prs.clone(),
        input,
    };
    match ask(&StateDirs::for_client(&target.top), &request, true).await {
        Ok(Response::Report { text }) => {
            if print {
                println!("{text}");
            }
            0
        }
        Ok(Response::Error { text }) => die(&text),
        Ok(_) => die("unexpected answer of the daemon"),
        Err(message) => die(&message),
    }
}

pub async fn status() -> i32 {
    let client = current_client();
    let report = match ask(&client, &Request::Status, false).await {
        Ok(Response::Status(report)) => report,
        Err(message) if !client.start => return die(&message),
        _ => StatusReport {
            pid: None,
            repos: Vec::new(),
            watches: Store::new(client.dirs).watch_status(),
        },
    };
    match report.pid {
        Some(pid) => println!("daemon {pid}"),
        None => println!("no daemon"),
    }
    for repo in &report.repos {
        let (hour, minute, second) = local_time(repo.last_round);
        println!("{} last round {hour:02}:{minute:02}:{second:02}", repo.slug);
    }
    for status in &report.watches {
        let watch = &status.watch;
        let prs: Vec<String> = watch.prs.iter().map(u64::to_string).collect();
        let prs = if prs.is_empty() { "-".to_string() } else { prs.join(",") };
        let live = if status.live { "live" } else { "away" };
        println!(
            "{}\t{}\t{prs}\t{live}\t{}",
            watch.key,
            watch.role.as_str(),
            status.inbox_lines
        );
    }
    0
}

/// Reads the state files, so that a hook starts no daemon.
pub fn watches(args: Vec<String>) -> i32 {
    let mut session = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--session" => match session_id(args.next()) {
                Ok(id) => session = Some(id),
                Err(message) => return die(&message),
            },
            _ => return die(&format!("unexpected argument: {arg}")),
        }
    }
    let Some(session) = session else {
        return die("watches needs --session");
    };
    for watch in Store::new(current_client().dirs).watches() {
        if watch.session == session {
            let prs: Vec<String> = watch.prs.iter().map(u64::to_string).collect();
            let prs = if prs.is_empty() { "-".to_string() } else { prs.join(",") };
            println!("{}\t{}\t{prs}", watch.role.as_str(), watch.repo.display());
        }
    }
    0
}

pub async fn debug_state() -> i32 {
    let client = current_client();
    let state = match ask(&client, &Request::DebugState, false).await {
        Ok(Response::State(state)) => *state,
        Err(message) if !client.start => return die(&message),
        _ => Store::new(client.dirs).debug_disk(),
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&state).expect("the state serializes")
    );
    0
}

pub async fn follow(after: Option<u64>) -> i32 {
    // A follower has no repo. The sample follower selects its daemon with `XDG_STATE_HOME`.
    let client = ClientDirs {
        dirs: StateDirs::from_env(),
        start: true,
    };
    let stream = match connect(&client, true).await {
        Ok(stream) => stream,
        Err(message) => return die(&message),
    };
    let (read, mut write) = stream.into_split();
    if let Err(error) = send(&mut write, &envelope(Request::Follow { after })).await {
        return die(&error.to_string());
    }
    let mut reader = BufReader::new(read);
    let mut line = String::new();
    loop {
        line.clear();
        match tokio::io::AsyncBufReadExt::read_line(&mut reader, &mut line).await {
            Ok(0) | Err(_) => return 0,
            Ok(_) => {
                use std::io::Write;
                let mut stdout = std::io::stdout().lock();
                if stdout.write_all(line.as_bytes()).and_then(|()| stdout.flush()).is_err() {
                    return 0;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pr_flag_takes_one_bang_prefix() {
        let parse = |value: &str| WatchArgs::parse(vec!["--pr".into(), value.into()]).map(|args| args.prs);

        assert_eq!(parse("!5"), Ok(vec![5]));
        assert_eq!(parse("!!5"), Err("--pr needs a PR number".to_string()));
    }

    #[test]
    fn max_interval_takes_minutes_and_stores_seconds() {
        let parse = |flags: &[&str]| {
            WatchArgs::parse(flags.iter().map(|flag| flag.to_string()).collect()).map(|args| args.max_interval_seconds)
        };
        let needs = Err("--max-interval needs minutes".to_string());

        assert_eq!(parse(&[]), Ok(120));
        assert_eq!(parse(&["--max-interval", "30"]), Ok(1800));
        assert_eq!(parse(&["--max-interval", "0"]), needs);
        assert_eq!(parse(&["--max-interval", "1m"]), needs);
    }

    fn parse_events(flags: &[&str]) -> Result<Vec<EventKind>, String> {
        let args = WatchArgs::parse(flags.iter().map(|flag| flag.to_string()).collect())?;
        chosen_kinds(&args.events, Role::Theirs)
    }

    #[test]
    fn events_parses_kinds() {
        let chosen = parse_events(&["--review", "--pr", "5", "--events", "pushed,comment"]);

        assert_eq!(chosen, Ok(vec![EventKind::Pushed, EventKind::Comment]));
    }

    #[test]
    fn events_needs_kinds() {
        let needs = Err("--events needs kinds".to_string());
        assert_eq!(parse_events(&["--review", "--pr", "5", "--events"]), needs);
        assert_eq!(parse_events(&["--review", "--pr", "5", "--events", ""]), needs);
    }

    #[test]
    fn events_rejects_a_kind_outside_the_role() {
        let names: Vec<String> = kinds(Role::Theirs).iter().copied().map(kind_name).collect();

        let chosen = parse_events(&["--review", "--pr", "5", "--events", "todo"]);

        let expected = format!(
            "--events todo: not a kind of the theirs role. Kinds: {}",
            names.join(", ")
        );
        assert_eq!(chosen, Err(expected));
    }

    #[test]
    fn events_on_a_hub_watch_has_its_own_error() {
        let chosen = chosen_kinds(&["todo".to_string()], Role::Hub);

        assert_eq!(chosen, Err("--events: a hub watch has no event kinds".to_string()));
    }

    #[test]
    fn manual_on_a_mine_watch_has_its_own_error() {
        assert_eq!(
            hub_mode_of(true, Role::Mine),
            Err("--manual applies only to a hub watch, not mine".to_string())
        );
        assert_eq!(
            hub_mode_of(true, Role::Theirs),
            Err("--manual applies only to a hub watch, not theirs".to_string())
        );
    }

    #[test]
    fn manual_parses_for_the_report_and_rows_flags() {
        let parse = |flags: &[&str]| WatchArgs::parse(flags.iter().map(|flag| flag.to_string()).collect()).unwrap();

        let manual = parse(&["--session", "s", "--manual"]);
        let plain = parse(&["--session", "s"]);

        assert!(manual.manual);
        assert_eq!(
            (manual.repo, manual.review, manual.prs, manual.session),
            (plain.repo, plain.review, plain.prs, plain.session)
        );
        assert_eq!(hub_mode_of(true, Role::Hub), Ok(HubMode::Manual));
        assert_eq!(hub_mode_of(false, Role::Hub), Ok(HubMode::Auto));
    }

    #[test]
    fn watch_flags_with_session_parse_for_report() {
        let args = WatchArgs::parse(["--session", "s", "--pr", "5"].map(String::from).to_vec());

        assert_eq!(args.map(|args| args.prs), Ok(vec![5]));
    }
}
