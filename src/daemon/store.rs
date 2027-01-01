//! The daemon state files, with the daemon as the only writer: each function runs under its state
//! lock.

mod folders;
mod works;

pub use self::works::NO_WORK;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::config::{Config, ConfigCache, user_file};
use crate::core::artifacts::{Dated, dated};
use crate::core::eventlog::{EventRoute, LogLine, event_line, id_of, next_id, prune_lines, stopped_line};
use crate::core::filter::{STATUS_ORDER, status};
use crate::core::items::{
    Item, Items, Owner, RowEvent, ask_item, assign_rows, daemon_item, move_items, prune_ended, prune_items, prune_moved,
};
use crate::core::phase::counted_file;
use crate::core::role::Role;
use crate::core::schedule::{Progress, Schedules, minute_text};
use crate::core::watches::{Session, SessionKey, Watch, add_ended};
use crate::core::worktrees::{
    EndedWatch, FolderWork, Repos, ReviewLink, Reviews, Stage, Target, Work, WorktreeState, set_role, stack_ended,
};
use crate::forge::event::{Ask, Event, EventKind};
use crate::forge::kind::kind_of_url;
use crate::forge::state::{PrsState, WorktreeStatus};
use crate::key::{author_key, is_review_key, is_worktree_key, repo_slug, review_key};
use crate::local::{file_time, repo_of};
use crate::paths::{StateDirs, session_id};
use crate::persist::{FORMAT_FILE, FORMAT_VERSION, Load, LoadError, load, save, write_atomic, write_json};
use crate::platform::{first_line, local_date_time, local_time, now_seconds, utc_timestamp};
use crate::protocol::{DebugState, RouteStatus, WatchRequest, WatchStatus};
use crate::report::{ReportInput, Row, RowSection, build_report, render};
use crate::router::{RouteStart, Routing};
use crate::submit::Submit;
use crate::view::{View, compose, compose_hub};

pub const ALL_ENDED: &str = "all PRs merged or closed";

pub const UPGRADE_TEXT: &str = "the state format changed. The watch of this session ended. Run `kamaji watch` again.";

/// The entries of the state folder that a format change keeps: a running daemon holds them, the
/// forge state has its own version, and a work id must not come back.
const KEPT_ENTRIES: [&str; 6] = [
    "daemon.lock",
    "daemon.pid",
    "daemon.sock",
    "kamaji.log",
    "forge",
    "works",
];

fn unreadable() -> String {
    "report: jq could not read the input or the state".to_string()
}

/// The start of a route with no answer to its ask, and the ask for the next hub session.
#[derive(Serialize, Deserialize)]
struct SavedAsk {
    start: RouteStart,
    ask: Ask,
}

pub struct Store {
    pub dirs: StateDirs,
    pub config: ConfigCache,
    last_id: std::sync::Mutex<Option<u64>>,
}

fn remove(path: &Path) {
    let _ = std::fs::remove_file(path);
}

/// From the first `# ` line of the newest file of the branch that has such a line.
fn draft_titles(dated: &[Dated]) -> BTreeMap<String, String> {
    let mut files: Vec<&Dated> = dated.iter().filter(|file| file.branch.is_some()).collect();
    files.sort_by_key(|file| file.modified);
    files
        .into_iter()
        .filter_map(|file| {
            let text = std::fs::read_to_string(&file.target).ok()?;
            let title = text.lines().find_map(|line| line.strip_prefix("# "))?;
            Some((file.branch.clone()?, title.trim().to_string()))
        })
        .collect()
}

/// The done and total tasks in the counted file of `work`.
pub fn count_tasks(state: &WorktreeState, work: &Work, dated: &[Dated]) -> Option<(u32, u32)> {
    let (path, counter) = counted_file(state, work, dated)?;
    counter.count(&std::fs::read_to_string(path).ok()?)
}

fn lines_of<T: Serialize>(values: &[T]) -> String {
    values
        .iter()
        .map(|value| serde_json::to_string(value).expect("a line serializes") + "\n")
        .collect()
}

/// Creates the file also for an empty text.
fn append(path: &Path, text: &str) {
    let file = std::fs::OpenOptions::new().create(true).append(true).open(path);
    if let Ok(mut file) = file {
        let _ = file.write_all(text.as_bytes());
    }
}

/// The log needs no state lock: each line is one append.
pub fn log(dirs: &StateDirs, slug: &str, key: &str, message: &str) {
    let dash = |text: &str| {
        if text.is_empty() {
            "-".to_string()
        } else {
            text.to_string()
        }
    };
    let line = format!(
        "{} {} {} {message}\n",
        utc_timestamp(now_seconds()),
        dash(slug),
        dash(key)
    );
    append(&dirs.log(), &line);
}

impl Store {
    pub fn new(dirs: StateDirs) -> Store {
        let log_dirs = dirs.clone();
        let config = ConfigCache::new(user_file(), move |error| {
            log(&log_dirs, "", "", &format!("config: {error}"));
        });
        Store {
            dirs,
            config,
            last_id: std::sync::Mutex::new(None),
        }
    }

    /// A broken file goes away with a log line, as a file of an unknown format does.
    fn read_json<T: DeserializeOwned>(&self, path: &Path) -> Result<Option<T>, LoadError> {
        let reason = match load(path) {
            Ok(None) => return Ok(None),
            Ok(Some(Load::Current(data))) => return Ok(Some(data)),
            Ok(Some(Load::Dropped(reason))) => reason,
            Err(LoadError::Parse(error)) => error.to_string(),
            Err(error @ LoadError::Read(_)) => return Err(error),
        };
        remove(path);
        self.log("", "", &format!("{}: {reason}, record removed", path.display()));
        Ok(None)
    }

    fn read<T: DeserializeOwned>(&self, path: &Path) -> Option<T> {
        self.read_json(path).unwrap_or_else(|error| {
            self.log("", "", &format!("{}: {error}", path.display()));
            None
        })
    }

    /// Logs a failed write. Returns false if the write failed.
    fn written(&self, slug: &str, key: &str, name: &str, result: std::io::Result<()>) -> bool {
        if let Err(error) = &result {
            self.log(slug, key, &format!("{name} not written: {error}"));
        }
        result.is_ok()
    }

    /// Returns false if the write failed.
    fn save_items(&self, path: &Path, items: &Items) -> bool {
        self.written("", "", &format!("{}: items", path.display()), save(path, items))
    }

    fn write_text(&self, path: &Path, text: &str) {
        self.written("", "", &format!("{}:", path.display()), write_atomic(path, text));
    }

    /// The file has no version. A file that is missing or broken gives the default.
    fn read_plain<T: DeserializeOwned + Default>(&self, path: &Path) -> T {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        serde_json::from_str(&text).unwrap_or_default()
    }

    /// Returns false if the write failed.
    fn write_plain<T: Serialize>(&self, key: &str, name: &str, path: &Path, value: &T) -> bool {
        let text = serde_json::to_string(value).expect("a record serializes");
        self.written("", key, name, write_atomic(path, &text))
    }

    pub fn ensure_dirs(&self) -> std::io::Result<()> {
        for dir in [
            "watches",
            "sessions",
            "inbox",
            "items",
            "worktrees",
            "asks",
            "routes",
            "schedules",
            "submits",
            "works",
            "folder-works",
        ] {
            std::fs::create_dir_all(self.dirs.kamaji.join(dir))?;
        }
        Ok(())
    }

    pub fn log(&self, slug: &str, key: &str, message: &str) {
        log(&self.dirs, slug, key, message);
    }

    /// No migrations: at a different format, all state goes away, except the watches, the review
    /// links, the works of each repo, and the facts of each worktree and of each work outside git
    /// that the current format can read. Each session of a watch that it cannot read gets the upgrade
    /// error at its next wait. A new folder only gets the format file.
    pub fn reset_on_format_change(&self) {
        let format_path = self.dirs.kamaji.join(FORMAT_FILE);
        let format = std::fs::read_to_string(&format_path)
            .ok()
            .map(|text| text.trim().to_string());
        if format == Some(FORMAT_VERSION.to_string()) {
            return;
        }
        let entries: Vec<PathBuf> = std::fs::read_dir(&self.dirs.kamaji)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| !KEPT_ENTRIES.iter().any(|kept| entry.file_name() == *kept))
            .map(|entry| entry.path())
            .collect();
        let format_line = format!("{FORMAT_VERSION}\n");
        if entries.is_empty() {
            self.write_text(&format_path, &format_line);
            return;
        }
        // The raw fields, because the files can have a different format. A session file with no
        // watch means that the watch ended or that the user stopped it. A session that still waits
        // for the upgrade error of an earlier reset keeps it, because that reset deleted the
        // watches.
        // The harness process lets an inherit after `/clear` take the upgrade error.
        let raw = |path: PathBuf| {
            let text = std::fs::read_to_string(path).ok()?;
            serde_json::from_str::<serde_json::Value>(&text).ok()
        };
        let paths_in = |folder: &str| {
            let entries = std::fs::read_dir(self.dirs.kamaji.join(folder));
            entries.into_iter().flatten().flatten().map(|entry| entry.path())
        };
        let mut sessions: BTreeMap<String, Session> = BTreeMap::new();
        let mut keep_session = |id: &str, upgraded: bool| {
            let Ok(id) = session_id(Some(id.to_string())) else {
                return;
            };
            let old = raw(self.dirs.session(&id)).unwrap_or_default();
            let session = sessions.entry(id).or_default();
            session.harness_pid = old["harness_pid"].as_u64().and_then(|pid| u32::try_from(pid).ok());
            session.harness_started_at_micros = old["harness_started_at_micros"].as_u64();
            session.upgraded |= upgraded;
        };
        let mut watches: Vec<Watch> = Vec::new();
        for raw_watch in paths_in("watches").filter_map(raw) {
            let watch = serde_json::from_value::<Watch>(raw_watch.clone());
            if let Some(id) = raw_watch["session"].as_str() {
                keep_session(id, watch.is_err());
            }
            watches.extend(watch);
        }
        for path in paths_in("sessions") {
            if let Some(id) = path.file_stem().and_then(|stem| stem.to_str())
                && raw(path.clone()).is_some_and(|session| session["upgraded"] == true)
            {
                keep_session(id, true);
            }
        }
        let worktrees: Vec<WorktreeState> = paths_in("worktrees")
            .filter_map(|path| WorktreeState::from_facts(raw(path)?))
            .collect();
        let folder_works: Vec<(String, WorktreeState)> = paths_in("folder-works")
            .filter_map(|path| {
                let id = path.file_stem()?.to_str()?.to_string();
                Some((id, WorktreeState::from_facts(raw(path)?["state"].take())?))
            })
            .collect();
        // The harness process keeps the works of live sessions live.
        for (id, _) in &folder_works {
            keep_session(id, false);
        }
        let reviews: Option<Reviews> = raw(self.dirs.reviews()).and_then(|value| serde_json::from_value(value).ok());
        let mut failed = false;
        for path in entries {
            let removed = match path.is_dir() {
                true => std::fs::remove_dir_all(&path),
                false => std::fs::remove_file(&path),
            };
            if let Err(error) = removed {
                self.log("", "", &format!("{}: not deleted: {error}", path.display()));
                failed = true;
            }
        }
        for folder in ["sessions", "watches", "worktrees", "folder-works"] {
            let _ = std::fs::create_dir_all(self.dirs.kamaji.join(folder));
        }
        for (id, session) in sessions {
            self.write_session(&id, &session);
        }
        for worktree in worktrees {
            // A local round removes a worktree that is in no known repo.
            self.add_repo(&worktree.repo);
            self.write_worktree(&worktree);
        }
        for (session, state) in folder_works {
            self.write_folder_work(&session, FolderWork::new(state));
        }
        if let Some(Reviews { reviews }) = reviews {
            self.write_reviews(reviews);
        }
        for watch in watches {
            self.write_watch(&watch);
            self.update_worktree(&watch.repo, |state| {
                state.role.get_or_insert(watch.role);
            });
        }
        let old = format.filter(|format| !format.is_empty());
        let old = old.as_deref().unwrap_or("none");
        // With no format file, the next start tries the reset again.
        if failed {
            self.log("", "", &format!("state reset: format {old} stays, a delete failed"));
            return;
        }
        self.write_text(&format_path, &format_line);
        self.log("", "", &format!("state reset: format {old} to {FORMAT_VERSION}"));
    }

    /// Shrinks the log in place, because the log file is the stdout of the daemon.
    pub fn trim_log(&self) {
        let Ok(text) = std::fs::read_to_string(self.dirs.log()) else {
            return;
        };
        let lines: Vec<&str> = text.lines().collect();
        if lines.len() <= 10_000 {
            return;
        }
        let kept: String = lines[lines.len() - 5000..]
            .iter()
            .map(|line| format!("{line}\n"))
            .collect();
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(self.dirs.log())
        {
            let _ = file.write_all(kept.as_bytes());
        }
    }

    pub fn watch(&self, key: &str) -> Option<Watch> {
        self.read(&self.dirs.watch(key))
    }

    pub fn watches(&self) -> Vec<Watch> {
        let watches: BTreeMap<String, Watch> = self.json_files(&self.dirs.kamaji.join("watches"));
        watches.into_values().collect()
    }

    /// A watch stays while its session is away: the events of the key wait in its inbox.
    pub fn live_watches(&self, slug: &str) -> Vec<Watch> {
        self.watches().into_iter().filter(|watch| watch.slug == slug).collect()
    }

    pub fn session_watches(&self, id: &str) -> Vec<Watch> {
        self.watches().into_iter().filter(|watch| watch.session == id).collect()
    }

    pub fn session(&self, id: &str) -> Option<Session> {
        self.read(&self.dirs.session(id))
    }

    pub fn sessions(&self) -> Vec<(String, Session)> {
        self.json_files(&self.dirs.kamaji.join("sessions"))
            .into_iter()
            .collect()
    }

    pub fn write_session(&self, id: &str, session: &Session) {
        self.written("", "", &format!("session {id}"), save(&self.dirs.session(id), session));
    }

    pub fn remove_session(&self, id: &str) {
        remove(&self.dirs.session(id));
    }

    /// A session is away from the end of its harness process to the next wait.
    pub fn live_session(&self, id: &str) -> bool {
        self.session(id)
            .is_some_and(|session| session.harness_gone_at.is_none())
    }

    /// Returns the keys of the ended watches.
    pub fn end_sessions(&self, now: i64, grace_seconds: i64) -> Vec<String> {
        let mut keys = Vec::new();
        for (id, mut session) in self.sessions() {
            let gone_at = match session.harness_gone_at {
                Some(gone_at) => gone_at,
                None if session.harness_runs() => continue,
                None => {
                    session.harness_gone_at = Some(now);
                    self.write_session(&id, &session);
                    now
                }
            };
            if now - gone_at < grace_seconds {
                continue;
            }
            for watch in self.session_watches(&id) {
                self.remove_watch(&watch, &format!("session {id} is gone"), None);
                keys.push(watch.key);
            }
            self.remove_session(&id);
        }
        keys
    }

    /// A new session in the same harness process has a new session ID. The watches of the live
    /// session of the harness process move to the new ID. An away session keeps its watches: a
    /// different process can have its PID now. Returns the old ID.
    pub fn inherit_watches(&self, id: &str, harness_pid: u32) -> Option<String> {
        if self.session(id).is_some() {
            return None;
        }
        let (old, state) = self.sessions().into_iter().find(|(_, state)| {
            state.harness_pid == Some(harness_pid) && state.harness_gone_at.is_none() && state.harness_runs()
        })?;
        for watch in self.session_watches(&old) {
            self.write_watch(&Watch {
                session: id.to_string(),
                ..watch
            });
        }
        self.write_session(id, &state);
        self.remove_session(&old);
        if let Some(mut worktree) = state.worktree.and_then(|path| self.worktree(&path))
            && let Some(hub) = worktree.hub.as_mut().filter(|hub| hub.session == old)
        {
            hub.session = id.to_string();
            self.write_worktree(&worktree);
        }
        Some(old)
    }

    /// A new session is away until its first wait.
    pub fn link_session(&self, id: &str, worktree: &Path, now: i64) {
        let mut session = self.session(id).unwrap_or(Session {
            harness_gone_at: Some(now),
            ..Session::default()
        });
        session.link(Some(worktree.to_path_buf()), now);
        self.write_session(id, &session);
    }

    /// One harness process shows one conversation at a time: its other live sessions are away.
    /// Returns their IDs.
    pub fn leave_other_sessions(&self, id: &str, harness_pid: u32, now: i64) -> Vec<String> {
        let mut left = Vec::new();
        for (other, mut state) in self.sessions() {
            if other != id && state.harness_pid == Some(harness_pid) && state.harness_gone_at.is_none() {
                state.harness_gone_at = Some(now);
                self.write_session(&other, &state);
                left.push(other);
            }
        }
        left
    }

    /// After `/resume`, the process of an away session runs a different one.
    pub fn live_harness_pid(&self, id: &str) -> Option<u32> {
        let session = self.session(id)?;
        session.harness_pid.filter(|_| session.harness_gone_at.is_none())
    }

    /// Returns the keys of the ended watches.
    pub fn end_gone_worktrees(&self) -> Vec<String> {
        let mut keys = Vec::new();
        for watch in self.watches().into_iter().filter(|watch| !watch.repo.is_dir()) {
            let error = format!("kamaji: the worktree is gone: {}\n", watch.repo.display());
            self.remove_watch(&watch, "worktree gone", Some(&error));
            keys.push(watch.key);
        }
        keys
    }

    pub fn write_watch(&self, watch: &Watch) {
        let result = save(&self.dirs.watch(&watch.key), watch);
        self.written(&watch.slug, &watch.key, "watch", result);
    }

    pub fn repos(&self) -> Vec<PathBuf> {
        let repos: Option<Repos> = self.read(&self.dirs.repos());
        repos.unwrap_or_default().repos
    }

    fn write_repos(&self, repos: Vec<PathBuf>) {
        self.written("", "", "repos", save(&self.dirs.repos(), &Repos { repos }));
    }

    pub fn add_repo(&self, repo: &Path) {
        let mut repos = self.repos();
        if repos.iter().any(|known| known == repo) {
            return;
        }
        repos.push(repo.to_path_buf());
        repos.sort();
        self.write_repos(repos);
        self.log("", "", &format!("repo added: {}", repo.display()));
    }

    pub fn drop_gone_repos(&self) -> Vec<PathBuf> {
        let (kept, gone): (Vec<PathBuf>, Vec<PathBuf>) = self.repos().into_iter().partition(|repo| repo.is_dir());
        if !gone.is_empty() {
            self.write_repos(kept);
        }
        for repo in &gone {
            remove(&self.dirs.works(repo));
            remove(&self.dirs.schedules(repo));
        }
        gone
    }

    pub fn reviews(&self) -> Vec<ReviewLink> {
        let reviews: Option<Reviews> = self.read(&self.dirs.reviews());
        reviews.unwrap_or_default().reviews
    }

    pub fn write_reviews(&self, reviews: Vec<ReviewLink>) {
        self.written("", "", "reviews", save(&self.dirs.reviews(), &Reviews { reviews }));
    }

    pub fn add_review(&self, link: ReviewLink) {
        let mut reviews = self.reviews();
        if !reviews.contains(&link) {
            self.log(
                "",
                "",
                &format!("review link: {} PR {}", link.worktree.display(), link.number),
            );
            reviews.push(link);
            self.write_reviews(reviews);
        }
    }

    pub fn worktrees(&self) -> Vec<WorktreeState> {
        let states: BTreeMap<String, WorktreeState> = self.json_files(&self.dirs.kamaji.join("worktrees"));
        states.into_values().collect()
    }

    pub fn worktree(&self, path: &Path) -> Option<WorktreeState> {
        self.read(&self.dirs.worktree(path))
    }

    /// A work with no work id becomes a top-level work.
    pub fn write_worktree(&self, state: &WorktreeState) {
        let mut state = state.clone();
        for work in state.works.iter_mut().filter(|work| work.work_id.is_none()) {
            work.work_id = Some(self.next_work_id(&state.repo, None));
        }
        let result = save(&self.dirs.worktree(&state.path), &state);
        self.written("", "", &format!("{}: state", state.path.display()), result);
    }

    pub fn remove_worktree(&self, path: &Path) {
        remove(&self.dirs.worktree(path));
    }

    pub fn inbox_lines(&self, key: &str) -> usize {
        std::fs::read_to_string(self.dirs.inbox(key)).map_or(0, |text| text.lines().count())
    }

    fn inbox_has_events(&self, key: &str) -> bool {
        std::fs::metadata(self.dirs.inbox(key)).is_ok_and(|meta| meta.len() > 0)
    }

    pub fn take_inbox_of(&self, key: &str, prs: &[u64]) -> Vec<RowEvent> {
        let events = self.take_inbox(key);
        if prs.is_empty() {
            return events;
        }
        let (taken, kept): (Vec<RowEvent>, Vec<RowEvent>) = events
            .into_iter()
            .partition(|event| event.event.number.is_some_and(|number| prs.contains(&number)));
        self.put_back_inbox(key, &kept);
        taken
    }

    pub fn pending_events(&self, key: &str) -> Vec<RowEvent> {
        let items: Items = self.read(&self.dirs.items(key)).unwrap_or_default();
        let mut asks = self.asks(key);
        items
            .items
            .into_iter()
            .filter(|item| item.owner == Owner::Daemon)
            .filter_map(|item| {
                let ask = asks.remove(&item.n).map(|saved| saved.ask);
                Some(RowEvent {
                    event: Event { ask, ..item.event? },
                    row: item.n,
                })
            })
            .collect()
    }

    pub fn take_inbox(&self, key: &str) -> Vec<RowEvent> {
        let events = self.inbox(key);
        remove(&self.dirs.inbox(key));
        events
    }

    fn inbox(&self, key: &str) -> Vec<RowEvent> {
        self.events_in(&self.dirs.inbox(key), key)
    }

    fn events_in(&self, path: &Path, key: &str) -> Vec<RowEvent> {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let mut events = Vec::new();
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            match serde_json::from_str(line) {
                Ok(event) => events.push(event),
                Err(error) => self.log("", key, &format!("event line dropped: {error}: {line}")),
            }
        }
        events
    }

    pub fn put_back_inbox(&self, key: &str, events: &[RowEvent]) {
        let path = self.dirs.inbox(key);
        let newer = std::fs::read_to_string(&path).unwrap_or_default();
        self.write_text(&path, &(lines_of(events) + &newer));
    }

    /// No values create no file: the sweep removes an inbox file of a key with no watch.
    fn append_lines<T: Serialize>(&self, path: &Path, values: &[T]) {
        if !values.is_empty() {
            append(path, &lines_of(values));
        }
    }

    /// Adds the events to the next `report`.
    pub fn add_delivered(&self, key: &str, events: &[RowEvent]) {
        let path = self.dirs.delivered(key);
        let older = std::fs::read_to_string(&path).unwrap_or_default();
        self.write_text(&path, &(older + &lines_of(events)));
    }

    /// An equal event of an older delivery stays.
    pub fn remove_delivered(&self, key: &str, events: &[RowEvent]) {
        let path = self.dirs.delivered(key);
        let mut delivered = self.events_in(&path, key);
        for event in events {
            if let Some(index) = delivered.iter().rposition(|known| known == event) {
                delivered.remove(index);
            }
        }
        match delivered.is_empty() {
            true => remove(&path),
            false => self.write_text(&path, &lines_of(&delivered)),
        }
    }

    pub fn has_unreported(&self, key: &str) -> bool {
        self.dirs.delivered(key).exists()
    }

    pub fn last_id(&self) -> u64 {
        let mut last_id = self.last_id.lock().expect("the id lock is never poisoned");
        *last_id.get_or_insert_with(|| {
            let text = std::fs::read_to_string(self.dirs.events()).unwrap_or_default();
            text.lines().map(id_of).max().unwrap_or(0)
        })
    }

    pub fn event_log(&self, mut lines: Vec<LogLine>) {
        let mut last = self.last_id();
        let mut last_id = self.last_id.lock().expect("the id lock is never poisoned");
        let millis = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_millis() as u64);
        for line in &mut lines {
            last = next_id(last, millis);
            line.set_id(last);
        }
        *last_id = Some(last);
        append(&self.dirs.events(), &lines_of(&lines));
    }

    /// A worktree with no state gets a state with no git key: the next local round fills it.
    pub fn update_worktree<T>(&self, path: &Path, change: impl FnOnce(&mut WorktreeState) -> T) -> T {
        let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let mut state = self.worktree(&path).unwrap_or_else(|| {
            let repo = tokio::task::block_in_place(|| repo_of(&path)).unwrap_or_else(|| path.clone());
            WorktreeState::new(path.clone(), repo, None, String::new(), &[])
        });
        let result = change(&mut state);
        self.write_worktree(&state);
        result
    }

    fn forge_value(&self, key: &str) -> Option<serde_json::Value> {
        self.read(&self.dirs.forge_state(key))
    }

    pub fn forge_field<T: DeserializeOwned>(&self, key: &str, name: &str) -> Option<T> {
        serde_json::from_value(self.forge_value(key)?[name].take()).ok()
    }

    /// Writes the error before it removes the watch: the next wait of the session must see the
    /// error first.
    pub fn remove_watch(&self, watch: &Watch, reason: &str, error: Option<&str>) {
        if let Some(text) = error {
            // The text names the watch: a session can have more than one, with the same error.
            let detail = text.strip_prefix("kamaji: ").unwrap_or(text);
            let named = format!("kamaji: {} watch {}: {detail}", watch.role.as_str(), watch.key);
            self.write_text(&self.dirs.error(&watch.key), &named);
            let title = match watch.role {
                Role::Hub => None,
                Role::Mine | Role::Theirs | Role::Bot => watch.prs.first().and_then(|number| {
                    let forge = self.forge_value(&watch.key)?;
                    forge["prs"][number.to_string()]["title"].as_str().map(str::to_string)
                }),
            };
            let line = stopped_line(
                &watch.slug,
                &watch.key,
                watch.role,
                now_seconds(),
                title,
                first_line(text),
            );
            self.event_log(vec![LogLine::Stopped(line)]);
        }
        if let Some(mut session) = self.session(&watch.session) {
            let ended = SessionKey {
                key: watch.key.clone(),
                role: watch.role,
            };
            if !session.ended.contains(&ended) {
                session.ended.push(ended);
                self.write_session(&watch.session, &session);
            }
        }
        match watch.role {
            Role::Mine | Role::Theirs | Role::Bot => self.move_items(&watch.key, &watch.slug, None),
            Role::Hub => {}
        }
        remove(&self.dirs.watch(&watch.key));
        self.log(&watch.slug, &watch.key, &format!("watch removed: {reason}"));
        // An error needs the user: the start rule does not start the watch again.
        self.update_worktree(&watch.repo, |state| {
            state.stage = match reason == ALL_ENDED {
                true => stack_ended(state).then_some(Stage::Done),
                false => Some(Stage::Stopped),
            };
            if error.is_some() {
                state.set_stop_mark(watch.role, now_seconds());
            }
        });
    }

    fn status_of(&self, key: &str, role: Role) -> Vec<WorktreeStatus> {
        let present: Vec<WorktreeStatus> = self.forge_field(key, "status").unwrap_or_default();
        status(role, &present)
    }

    pub fn write_status(&self, target: &Target) {
        let statuses = self.status_of(&target.key, target.role);
        self.update_worktree(&target.repo, |state| match statuses.is_empty() {
            true => {
                state.status.remove(&target.key);
            }
            false => {
                state.status.insert(target.key.clone(), statuses);
            }
        });
    }

    /// No check clears the status of a key that is no longer a target.
    pub fn prune_status(&self, repo: &Path, targets: &[Target]) {
        for mut state in self.worktrees_of(repo) {
            let count = state.status.len();
            state
                .status
                .retain(|key, _| targets.iter().any(|target| target.key == *key));
            if state.status.len() < count {
                self.write_worktree(&state);
            }
        }
    }

    /// The hub keeps its items: the present rules remove them, and a new hub session gets them.
    /// An ended key keeps its results until its session waits again after a report.
    pub fn sweep(&self) {
        let mut keys = Vec::new();
        let inbox = &[".last.jsonl", ".delivered.jsonl", ".jsonl", ".error"][..];
        for (dir, suffixes) in [("inbox", inbox), ("items", &[".json", ".rows"][..])] {
            let Ok(entries) = std::fs::read_dir(self.dirs.kamaji.join(dir)) else {
                continue;
            };
            for name in entries.filter_map(|entry| entry.ok()?.file_name().into_string().ok()) {
                let Some(key) = suffixes.iter().find_map(|suffix| name.strip_suffix(suffix)) else {
                    continue;
                };
                if dir == "items" && !is_worktree_key(key) {
                    continue;
                }
                keys.push(key.to_string());
            }
        }
        keys.sort();
        keys.dedup();
        let ended: HashSet<String> = self
            .sessions()
            .into_iter()
            .flat_map(|(_, session)| {
                session
                    .ended
                    .into_iter()
                    .map(|ended| ended.key)
                    .chain(session.delivered)
            })
            .collect();
        for key in keys {
            if self.dirs.watch(&key).exists() || ended.contains(&key) {
                continue;
            }
            self.remove_results(&key);
            if is_worktree_key(&key) {
                remove(&self.dirs.items(&key));
                remove(&self.dirs.rows(&key));
            }
            self.log("", &key, "results of an ended watch removed");
        }
    }

    pub fn assign(&self, target: &Target, events: Vec<Event>, now: i64) -> Vec<RowEvent> {
        let owner = match (self.live_agent(&target.key), target.role) {
            (false, Role::Mine | Role::Theirs | Role::Bot) => {
                // The items that an ended agent left in the file of the key.
                self.move_items(&target.key, &target.slug, None);
                &target.slug
            }
            _ => &target.key,
        };
        let path = self.dirs.items(owner);
        match self.read_json::<Items>(&path) {
            Ok(items) => {
                let mut items = items.unwrap_or_else(|| Items {
                    next: self.first_free_row(owner),
                    ..Items::default()
                });
                let routed = assign_rows(&mut items, events, now);
                self.save_items(&path, &items);
                routed
            }
            // The forge saved its state already: events that do not go out now are lost.
            Err(_) => {
                self.log(&target.slug, &target.key, "no rows: the items file is not readable");
                assign_rows(&mut Items::default(), events, now)
            }
        }
    }

    /// The items file goes away with its watch, but the events of the watch can wait for a report.
    fn first_free_row(&self, key: &str) -> u64 {
        let delivered = self.events_in(&self.dirs.delivered(key), key);
        let events = self.inbox(key).into_iter().chain(delivered);
        events.map(|event| event.row + 1).max().unwrap_or(1)
    }

    /// `waiting_pids` has the harness processes whose agent waits for the user.
    pub fn log_events(
        &self,
        target: &Target,
        events: &[RowEvent],
        routes: &BTreeMap<u64, EventRoute>,
        waiting_pids: &[u32],
        now: i64,
    ) {
        let waiting_rows = self.waiting_rows(target, events, waiting_pids);
        let mut routed_rows = BTreeSet::new();
        let lines = events
            .iter()
            .map(|event| {
                let mut line = event_line(&target.slug, &target.key, target.role, now, event.clone());
                if routed_rows.insert(event.row) {
                    line.route = routes.get(&event.row).cloned();
                }
                line.agent_waits = waiting_rows.contains(&event.row);
                LogLine::Event(Box::new(line))
            })
            .collect();
        self.event_log(lines);
    }

    fn waiting_rows(&self, target: &Target, events: &[RowEvent], waiting_pids: &[u32]) -> Vec<u64> {
        let Some((key, events)) = self.recipient(target, events) else {
            return Vec::new();
        };
        let harness_pid = self.watch(&key).and_then(|watch| self.live_harness_pid(&watch.session));
        match harness_pid {
            Some(pid) if waiting_pids.contains(&pid) => events.iter().map(|event| event.row).collect(),
            Some(_) | None => Vec::new(),
        }
    }

    /// A live agent of the key gets all events, else a live hub gets the worktree events with an item.
    pub fn recipient(&self, target: &Target, routed: &[RowEvent]) -> Option<(String, Vec<RowEvent>)> {
        match (self.live_agent(&target.key), target.role) {
            (true, _) => Some((target.key.clone(), routed.to_vec())),
            (false, Role::Mine | Role::Theirs | Role::Bot) if self.live_hub(&target.slug) => {
                let items = routed
                    .iter()
                    .filter(|event| event.event.item.is_some())
                    .cloned()
                    .collect();
                Some((target.slug.clone(), items))
            }
            (false, _) => None,
        }
    }

    /// With only handled rows, the rows file gets the report and the inbox gets nothing. Else the
    /// inbox gets all events, and the `.routing` file keeps the fields of the handled rows.
    pub fn deliver(&self, target: &Target, routed: &[RowEvent], routing: &Routing) {
        if let Some((key, events)) = self.recipient(target, routed)
            && !events.is_empty()
        {
            let all_handled = events.iter().all(|event| routing.handled.contains(&event.row));
            match all_handled {
                true => {
                    let (role, prs) = match key == target.slug {
                        true => (Role::Hub, &[][..]),
                        false => (target.role, target.prs.as_slice()),
                    };
                    if let Err(error) = self.build(&key, role, prs, &routing.input, &events) {
                        self.log(&target.slug, &key, &format!("rows: {error}"));
                    }
                }
                false => {
                    let mut saved = self.routing(&key);
                    // A pending item keeps its row: a row that an earlier forge round handled can
                    // wake now, and a row with a waking event in the inbox stays waking.
                    let waiting: Vec<u64> = self
                        .inbox(&key)
                        .into_iter()
                        .map(|event| event.row)
                        .filter(|row| !saved.handled.contains(row))
                        .collect();
                    let waking: Vec<u64> = events
                        .iter()
                        .map(|event| event.row)
                        .filter(|row| !routing.handled.contains(row))
                        .chain(waiting)
                        .collect();
                    let events: Vec<RowEvent> = events
                        .into_iter()
                        .map(|mut routed| {
                            routed.event.ask = routing.asks.get(&routed.row).cloned();
                            routed
                        })
                        .collect();
                    self.append_lines(&self.dirs.inbox(&key), &events);
                    let stale = saved.handled.iter().any(|row| waking.contains(row));
                    // An asked row is not handled, but the next report needs its cell.
                    if stale || !routing.handled.is_empty() || !routing.input.cells.is_empty() {
                        saved.add(routing.clone());
                        saved.handled.retain(|row| !waking.contains(row));
                        self.write_routing(&key, &saved);
                    }
                }
            }
        }
        self.log(&target.slug, &target.key, &format!("routed {} event(s)", routed.len()));
    }

    pub fn add_rows(&self, slug: &str, key: &str, input: &ReportInput) {
        for add in &input.add {
            let text = add.what.as_deref().or(add.result.as_deref()).unwrap_or_default();
            self.log(slug, key, &format!("row: {text}"));
        }
        if let Err(error) = self.build(slug, Role::Hub, &[], input, &[]) {
            self.log(slug, key, &format!("rows: {error}"));
        }
    }

    fn retry_counts(&self, key: &str) -> BTreeMap<String, u32> {
        self.read_plain(&self.dirs.retries(key))
    }

    /// `job` is `<ci field of the event>:<job name>`.
    pub fn retry_count(&self, key: &str, job: &str) -> u32 {
        self.retry_counts(key).get(job).copied().unwrap_or(0)
    }

    pub fn set_retry_count(&self, key: &str, job: &str, count: u32) {
        let mut counts = self.retry_counts(key);
        counts.insert(job.to_string(), count);
        self.write_plain(key, "retry count", &self.dirs.retries(key), &counts);
    }

    fn asks(&self, key: &str) -> BTreeMap<u64, SavedAsk> {
        self.read_plain(&self.dirs.asks(key))
    }

    fn write_asks(&self, key: &str, asks: &BTreeMap<u64, SavedAsk>) {
        let path = self.dirs.asks(key);
        if asks.is_empty() {
            remove(&path);
            return;
        }
        self.write_plain(key, "asks", &path, asks);
    }

    pub fn save_ask(&self, key: &str, row: u64, start: &RouteStart, ask: &Ask) {
        let mut asks = self.asks(key);
        let saved = SavedAsk {
            start: start.clone(),
            ask: ask.clone(),
        };
        asks.insert(row, saved);
        self.write_asks(key, &asks);
    }

    pub fn add_ask_items(&self, key: &str, events: &[RowEvent], asks: &BTreeMap<u64, Ask>) {
        if asks.is_empty() {
            return;
        }
        let path = self.dirs.items(key);
        let Ok(Some(mut items)) = self.read_json::<Items>(&path) else {
            return;
        };
        let count = items.items.len();
        for routed in events {
            let Some(ask) = asks.get(&routed.row) else {
                continue;
            };
            if items.items.iter().any(|item| item.n == routed.row) {
                continue;
            }
            let key = ask_item(&ask.route, routed.event.number);
            let event = Event {
                item: Some(key.clone()),
                ..routed.event.clone()
            };
            items.items.push(daemon_item(routed.row, key, &event, now_seconds()));
        }
        if items.items.len() > count {
            self.save_items(&path, &items);
        }
    }

    /// The hub agent answers the asks of a watch: each asked row gets a hub row with an ask item,
    /// and its event goes to the hub inbox. Returns the hub row of each asked row.
    pub fn ask_hub(&self, slug: &str, events: &[RowEvent], routing: &Routing) -> BTreeMap<u64, u64> {
        let path = self.dirs.items(slug);
        let mut items = match self.read_json::<Items>(&path) {
            Ok(items) => items.unwrap_or_default(),
            Err(_) => {
                self.log(slug, slug, "asks lost: the items file of the hub is not readable");
                return BTreeMap::new();
            }
        };
        let mut rows = Vec::new();
        let mut asked = Vec::new();
        for routed in events {
            let Some(ask) = routing.asks.get(&routed.row) else {
                continue;
            };
            if rows.contains(&routed.row) {
                continue;
            }
            rows.push(routed.row);
            asked.push(Event {
                item: Some(ask_item(&ask.route, routed.event.number)),
                ..routed.event.clone()
            });
        }
        let hub_events = assign_rows(&mut items, asked, now_seconds());
        self.save_items(&path, &items);
        let mut hub_rows = BTreeMap::new();
        let mut inbox = Vec::new();
        for (row, mut hub) in rows.into_iter().zip(hub_events) {
            hub_rows.insert(row, hub.row);
            hub.event.ask = routing.asks.get(&row).cloned();
            inbox.push(hub);
        }
        self.append_lines(&self.dirs.inbox(slug), &inbox);
        hub_rows
    }

    /// An item of the forge stays: the forge ends it.
    pub fn remove_ask_item(&self, key: &str, start: &RouteStart) {
        self.remove_item(key, &ask_item(&start.route, start.number));
    }

    /// Ends an ask that got no answer.
    pub fn drop_ask(&self, key: &str, row: u64, start: &RouteStart) {
        self.remove_ask_item(key, start);
        self.take_ask(key, row);
    }

    pub fn take_ask(&self, key: &str, row: u64) -> Option<(RouteStart, Ask)> {
        let mut asks = self.asks(key);
        let saved = asks.remove(&row)?;
        self.write_asks(key, &asks);
        Some((saved.start, saved.ask))
    }

    pub fn started_routes(&self, key: &str) -> BTreeSet<(String, u64)> {
        self.read_plain(&self.dirs.started_routes(key))
    }

    pub fn mark_started(&self, key: &str, route: &str, number: u64) {
        let mut started = self.started_routes(key);
        started.insert((route.to_string(), number));
        self.write_started(key, &started);
    }

    pub fn unmark_started(&self, key: &str, route: &str, number: u64) {
        let mut started = self.started_routes(key);
        started.remove(&(route.to_string(), number));
        self.write_started(key, &started);
    }

    fn write_started(&self, key: &str, started: &BTreeSet<(String, u64)>) {
        self.write_plain(key, "started routes", &self.dirs.started_routes(key), started);
    }

    /// None with an invalid config: its routes are not known, and they must keep their times.
    fn schedules(&self, repo: &Path) -> Option<(Schedules, Progress)> {
        let schedules = self.config.valid(repo)?.routes.schedules();
        Some((schedules, self.read_plain(&self.dirs.schedules(repo))))
    }

    fn write_progress(&self, repo: &Path, progress: &Progress) -> bool {
        self.write_plain("", "schedules", &self.dirs.schedules(repo), progress)
    }

    /// The first call for a new route saves the time from which it counts.
    pub fn has_due_route(&self, repo: &Path, now: i64) -> bool {
        let Some((schedules, saved)) = self.schedules(repo) else {
            return false;
        };
        let mut progress = saved.clone();
        progress.update(&schedules, now);
        if progress != saved {
            self.write_progress(repo, &progress);
        }
        !progress.take_due(&schedules, &local_date_time(now)).is_empty()
    }

    /// Each due route with its last time. The times are done before the starts, so that a restart gives
    /// no second start.
    pub fn take_due_routes(&self, repo: &Path, now: i64) -> Vec<(String, String)> {
        let Some((schedules, mut progress)) = self.schedules(repo) else {
            return Vec::new();
        };
        progress.update(&schedules, now);
        let due = progress.take_due(&schedules, &local_date_time(now));
        // With no saved time, each tick would start the routes again.
        if due.is_empty() || !self.write_progress(repo, &progress) {
            return Vec::new();
        }
        due.into_iter()
            .map(|(route, time)| (route, minute_text(&time)))
            .collect()
    }

    pub fn has_row(&self, key: &str, row: u64) -> bool {
        let items: Option<Items> = self.read(&self.dirs.items(key));
        items.is_some_and(|items| items.items.iter().any(|item| item.n == row))
    }

    pub fn routing(&self, key: &str) -> Routing {
        self.read_plain(&self.dirs.routing(key))
    }

    fn write_routing(&self, key: &str, routing: &Routing) {
        let path = self.dirs.routing(key);
        if routing.handled.is_empty() && routing.input.cells.is_empty() {
            remove(&path);
            return;
        }
        self.write_plain(key, "routing", &path, routing);
    }

    pub fn pending_item(&self, key: &str, item: &str) -> Option<Item> {
        let items: Items = self.read(&self.dirs.items(key))?;
        items.items.into_iter().find(|pending| pending.item == item)
    }

    fn live_hub(&self, slug: &str) -> bool {
        self.live_watches(slug).iter().any(|watch| watch.role == Role::Hub)
    }

    pub fn remove_item(&self, key: &str, item: &str) {
        let path = self.dirs.items(key);
        let Ok(Some(mut items)) = self.read_json::<Items>(&path) else {
            return;
        };
        let count = items.items.len();
        items.items.retain(|pending| pending.item != item);
        if items.items.len() < count {
            self.save_items(&path, &items);
        }
    }

    pub fn prune_items(&self, target: &Target) {
        let Some(present) = self.forge_field::<Vec<String>>(&target.key, "present") else {
            return;
        };
        let path = self.dirs.items(&target.key);
        if let Ok(Some(mut items)) = self.read_json::<Items>(&path) {
            let hub: Option<Vec<String>> = match target.role {
                Role::Hub => None,
                Role::Mine | Role::Theirs | Role::Bot => self.forge_field(&target.slug, "present"),
            };
            prune_items(&mut items, &present, hub.as_deref(), target.role);
            if target.role == Role::Hub {
                prune_ended(&mut items, &self.ended(&target.key), now_seconds());
            }
            self.save_items(&path, &items);
            self.remove_rows(&target.key, &items, &[]);
        }
        if target.role == Role::Hub {
            return;
        }
        let hub_path = self.dirs.items(&target.slug);
        if let Ok(Some(mut hub_items)) = self.read_json::<Items>(&hub_path) {
            prune_moved(&mut hub_items, &target.prs, &present);
            self.save_items(&hub_path, &hub_items);
            self.remove_rows(&target.slug, &hub_items, &target.prs);
        }
    }

    /// The rows file changes only at a report. Without this, a removed item keeps its Needs you
    /// row, and an ended PR with no items or a PR in `watched` keeps its rows, until the next
    /// report. `watched` has the PRs of a worktree watch.
    fn remove_rows(&self, key: &str, items: &Items, watched: &[u64]) {
        let ended = self.ended(key);
        let mut rows = self.rows(key);
        let count = rows.len();
        rows.retain(|row| match row.section {
            RowSection::NeedsYou => items.items.iter().any(|item| item.n == row.n),
            RowSection::Agent | RowSection::Info => row.number.is_none_or(|number| {
                !watched.contains(&number)
                    && (!ended.contains_key(&number) || items.items.iter().any(|item| item.number == Some(number)))
            }),
        });
        if rows.len() == count {
            return;
        }
        self.written("", key, "rows", write_json(&self.dirs.rows(key), &rows));
    }

    fn ended(&self, key: &str) -> BTreeMap<u64, i64> {
        self.forge_field(key, "ended").unwrap_or_default()
    }

    pub fn item_prs(&self, key: &str) -> Vec<u64> {
        let items = self.read::<Items>(&self.dirs.items(key)).unwrap_or_default();
        let mut numbers: Vec<u64> = items.items.iter().filter_map(|item| item.number).collect();
        numbers.sort_unstable();
        numbers.dedup();
        numbers
    }

    pub fn live_agent(&self, key: &str) -> bool {
        self.watch(key).is_some()
    }

    /// The merged and closed PRs leave the checks of the worktree. Returns true if this ended
    /// the watch of the key.
    pub fn end_prs(&self, target: &Target, routed: &[RowEvent]) -> bool {
        let ended_events: Vec<&RowEvent> = routed
            .iter()
            .filter(|event| matches!(event.event.kind, EventKind::Merged | EventKind::Closed))
            .collect();
        if ended_events.is_empty() {
            return false;
        }
        let ended: Vec<u64> = ended_events.iter().filter_map(|event| event.event.number).collect();
        if is_review_key(&target.key) {
            let reviews = self.reviews();
            let kept: Vec<ReviewLink> = reviews
                .iter()
                .filter(|link| link.worktree != target.repo || !ended.contains(&link.number))
                .cloned()
                .collect();
            if kept.len() < reviews.len() {
                self.write_reviews(kept);
            }
        }
        if let Some(mut state) = self.worktree(&target.repo) {
            if matches!(target.role, Role::Mine) {
                state.ended.extend(&ended);
                state.ended.sort_unstable();
                state.ended.dedup();
            }
            for ended in &ended_events {
                let event = &ended.event;
                let Some(number) = event.number else {
                    continue;
                };
                let state_name = match event.kind {
                    EventKind::Merged => "merged",
                    _ => "closed",
                };
                state.set_closed(&event.branch, event.kind == EventKind::Closed);
                state.ended_watches.retain(|ended| ended.number != number);
                state.ended_watches.push(EndedWatch {
                    branch: event.branch.clone(),
                    number,
                    title: event.title.clone(),
                    url: event.url.clone(),
                    state: state_name.to_string(),
                    stack: state.stack.clone(),
                });
            }
            state
                .ended_branches
                .extend(ended_events.iter().map(|event| event.event.branch.clone()));
            state.ended_branches.sort_unstable();
            state.ended_branches.dedup();
            // The next local round runs the conflict test again, without the ended branches.
            state.key.clear();
            self.write_worktree(&state);
        }
        let Some(mut watch) = self.watch(&target.key) else {
            return false;
        };
        let all = add_ended(&mut watch, routed, &target.prs);
        self.write_watch(&watch);
        if all {
            self.remove_watch(&watch, ALL_ENDED, None);
        }
        all
    }

    pub fn move_items(&self, source: &str, target: &str, number: Option<u64>) {
        let source_path = self.dirs.items(source);
        let Ok(Some(mut from)) = self.read_json::<Items>(&source_path) else {
            return;
        };
        let target_path = self.dirs.items(target);
        let Ok(to) = self.read_json::<Items>(&target_path) else {
            return;
        };
        let mut to = to.unwrap_or_default();
        if move_items(&mut from, &mut to, number) > 0 {
            match self.save_items(&target_path, &to) {
                true => self.save_items(&source_path, &from),
                false => return,
            };
        }
        if number.is_none() {
            remove(&source_path);
        }
    }

    pub fn submits(&self) -> BTreeMap<String, Submit> {
        self.json_files(&self.dirs.submits())
    }

    pub fn add_submit(&self, submit: &Submit) -> std::io::Result<String> {
        let millis = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_millis());
        let id = (millis..)
            .map(|number| number.to_string())
            .find(|id| !self.submit_file(id, "json").exists())
            .expect("the numbers do not end");
        self.write_submit(&id, submit)?;
        Ok(id)
    }

    pub fn write_submit(&self, id: &str, submit: &Submit) -> std::io::Result<()> {
        save(&self.submit_file(id, "json"), submit)
    }

    pub fn remove_submit(&self, id: &str) {
        remove(&self.submit_file(id, "json"));
    }

    /// Keeps the prompt in the returned file.
    pub fn fail_submit(&self, id: &str, prompt: &str) -> Option<PathBuf> {
        if prompt.is_empty() {
            self.remove_submit(id);
            return None;
        }
        let file = self.submit_file(id, "md");
        match write_atomic(&file, &format!("{prompt}\n")) {
            Ok(()) => self.remove_submit(id),
            Err(error) => {
                self.log("", "", &format!("{}: not written: {error}", file.display()));
                // The request also has the prompt, and a rename needs no space on a full disk.
                std::fs::rename(self.submit_file(id, "json"), &file).ok()?;
            }
        }
        Some(file)
    }

    fn submit_file(&self, id: &str, extension: &str) -> PathBuf {
        self.dirs.submits().join(format!("{id}.{extension}"))
    }

    pub fn prune(&self, now: i64) {
        let cut = now - 7 * 86400;
        for entry in std::fs::read_dir(self.dirs.submits()).into_iter().flatten().flatten() {
            let path = entry.path();
            let is_prompt = path.extension().is_some_and(|extension| extension == "md");
            if is_prompt && file_time(&path.to_string_lossy()).is_some_and(|time| time < cut) {
                remove(&path);
            }
        }
        if let Ok(text) = std::fs::read_to_string(self.dirs.events()) {
            self.write_text(&self.dirs.events(), &prune_lines(&text, cut));
        }
        let Ok(entries) = std::fs::read_dir(&self.dirs.forge) else {
            return;
        };
        for entry in entries.filter_map(Result::ok) {
            let name = entry.file_name().to_string_lossy().to_string();
            let Some(key) = name.strip_suffix(".json") else {
                continue;
            };
            let is_old = file_time(&entry.path().to_string_lossy()).is_some_and(|time| time < cut);
            if !self.dirs.watch(key).exists() && is_old {
                remove(&entry.path());
                self.log("", key, "old forge state removed");
            }
        }
    }

    /// A new hub gets the pending items of the hub first. A new session is away until its first
    /// wait: with no waiter, its watches end after the grace period.
    pub fn start_watch(&self, request: &WatchRequest, now: i64) {
        let old = self.watch(&request.key);
        let replaced = old.as_ref().filter(|old| old.session != request.session);
        if let Some(old) = replaced
            && let Some(mut first) = self.session(&old.session)
        {
            let taken = SessionKey {
                key: old.key.clone(),
                role: old.role,
            };
            if !first.replaced.contains(&taken) {
                first.replaced.push(taken);
                self.write_session(&old.session, &first);
            }
        }
        match self.session(&request.session) {
            // A session that takes its key back has the watch again, and an upgraded session ran the
            // watch command again, as the upgrade error tells.
            Some(mut own) => {
                let count = own.replaced.len();
                own.replaced.retain(|taken| taken.key != request.key);
                if own.replaced.len() < count || own.upgraded {
                    own.upgraded = false;
                    self.write_session(&request.session, &own);
                }
            }
            None => {
                let session = Session {
                    harness_gone_at: Some(now),
                    ..Session::default()
                };
                self.write_session(&request.session, &session);
            }
        }
        if old.is_none() && request.role == Role::Hub && !self.inbox_has_events(&request.key) {
            self.append_lines(&self.dirs.inbox(&request.key), &self.pending_events(&request.key));
        }
        // A new watch with the same key keeps the first role of the old watch. A new `mine` watch with
        // a review key, in a worktree that an assignment switched, gets the role before the switch.
        let first_role = match (&old, request.role) {
            (Some(old), _) => old.first_role,
            (None, Role::Mine) if is_review_key(&request.key) => self
                .worktree(&request.repo)
                .and_then(|state| state.first_role)
                .unwrap_or(Role::Mine),
            (None, role) => role,
        };
        let ended: Vec<u64> = old
            .map(|old| {
                old.ended_prs
                    .into_iter()
                    .filter(|number| request.prs.contains(number))
                    .collect()
            })
            .unwrap_or_default();
        let watch = Watch {
            key: request.key.clone(),
            slug: request.slug.clone(),
            repo: request.repo.clone(),
            role: request.role,
            first_role,
            prs: request.prs.clone(),
            max_interval_seconds: request.max_interval_seconds,
            session: request.session.clone(),
            ended_prs: ended,
            events: request.events.clone(),
            hub_mode: request.hub_mode,
        };
        self.write_watch(&watch);
        self.update_worktree(&watch.repo, |state| {
            state.role.get_or_insert(watch.role);
        });
        let prs: Vec<String> = watch.prs.iter().map(u64::to_string).collect();
        self.log(
            &watch.slug,
            &watch.key,
            &format!("watching: {} {}", watch.role.as_str(), prs.join(" ")),
        );
    }

    /// The key stays: the agent keeps the key that it computed.
    pub fn switch_role(&self, key: &str, role: Role) {
        let Some(mut watch) = self.watch(key) else {
            return;
        };
        let old = std::mem::replace(&mut watch.role, role);
        self.write_watch(&watch);
        self.update_worktree(&watch.repo, |state| set_role(state, role, true));
        self.log(
            &watch.slug,
            key,
            &format!("role: {} -> {}", old.as_str(), role.as_str()),
        );
    }

    pub fn take_error(&self, key: &str) -> Option<String> {
        let text = std::fs::read_to_string(self.dirs.error(key)).ok()?;
        remove(&self.dirs.error(key));
        Some(text)
    }

    pub fn put_back_error(&self, session: &str, ended: &SessionKey, text: &str) {
        let result = write_atomic(&self.dirs.error(&ended.key), text);
        self.written("", &ended.key, "error file", result);
        let mut state = self.session(session).unwrap_or_default();
        if !state.ended.contains(ended) {
            state.ended.push(ended.clone());
            self.write_session(session, &state);
        }
    }

    pub fn put_back_upgrade(&self, session: &str) {
        let mut state = self.session(session).unwrap_or_default();
        state.upgraded = true;
        self.write_session(session, &state);
    }

    /// An author key also ends each review-key watch of the session in the same worktree: a
    /// plain unwatch stops all watches of the session there. Returns the ended keys.
    pub fn unwatch(&self, key: &str, slug: &str, role: Role, session: &str) -> Result<Vec<String>, String> {
        if let Some(watch) = self.watch(key)
            && watch.session != session
            && self.live_session(&watch.session)
        {
            return Err(format!("the watch {key} is of session {}", watch.session));
        }
        let mut keys = vec![(key.to_string(), role)];
        if is_worktree_key(key) && !is_review_key(key) {
            let prefix = format!("{key}-review-");
            keys.extend(
                self.session_watches(session)
                    .into_iter()
                    .filter(|watch| watch.key.starts_with(&prefix))
                    .map(|watch| (watch.key, watch.role)),
            );
        }
        for (key, role) in &keys {
            self.unwatch_key(key, slug, *role);
        }
        Ok(keys.into_iter().map(|(key, _)| key).collect())
    }

    fn unwatch_key(&self, key: &str, slug: &str, role: Role) {
        let watch = self.watch(key);
        match role {
            Role::Mine | Role::Theirs | Role::Bot => self.move_items(key, slug, None),
            Role::Hub => {}
        }
        remove(&self.dirs.watch(key));
        self.remove_results(key);
        if let Some(watch) = watch {
            self.update_worktree(&watch.repo, |state| state.stage = Some(Stage::Stopped));
        }
        self.log(slug, key, "unwatched");
    }

    fn remove_results(&self, key: &str) {
        for path in [
            self.dirs.inbox(key),
            self.dirs.error(key),
            self.dirs.delivered(key),
            self.dirs.last(key),
        ] {
            remove(&path);
        }
    }

    pub fn report(&self, key: &str, role: Role, prs: &[u64], input: &ReportInput) -> Result<String, String> {
        let delivered = self.dirs.delivered(key);
        let last = self.dirs.last(key);
        let is_new = self.has_unreported(key);
        let delivery = self.events_in(if is_new { &delivered } else { &last }, key);
        let rows: Vec<u64> = delivery.iter().map(|event| event.row).collect();
        let mut saved = self.routing(key);
        let routed = saved.take(&rows).input;
        let mut input = input.clone();
        for (row, cell) in routed.cells {
            input.cells.entry(row).or_insert(cell);
        }
        input.agent.extend(routed.agent);
        input.dismiss.extend(routed.dismiss);
        input.add.extend(routed.add);
        let text = self.build(key, role, prs, &input, &delivery)?;
        self.write_routing(key, &saved);
        if is_new {
            let result = std::fs::rename(&delivered, &last);
            self.written("", key, "last report", result);
        }
        Ok(text)
    }

    fn build(
        &self,
        key: &str,
        role: Role,
        prs: &[u64],
        input: &ReportInput,
        delivery: &[RowEvent],
    ) -> Result<String, String> {
        let path = self.dirs.items(key);
        let items = self
            .read_json::<Items>(&path)
            .map_err(|_| unreadable())?
            .unwrap_or_default();
        let mut titles = BTreeMap::new();
        let mut known_url = String::new();
        if let Some(forge) = self.forge_value(key)
            && let Some(prs) = forge["prs"].as_object()
        {
            for (number, pr) in prs {
                if let (Ok(number), Some(title)) = (number.parse(), pr["title"].as_str()) {
                    titles.insert(number, title.to_string());
                }
                if let Some(url) = pr["url"].as_str() {
                    known_url = url.to_string();
                }
            }
        }
        let (items, data) = build_report(input, &items, delivery, &titles, now_seconds());
        save(&path, &items).map_err(|error| format!("report: {}: {error}", path.display()))?;
        let (hour, minute, _) = local_time(now_seconds());
        let time = format!("{hour:02}:{minute:02}");
        // The state has no ended PR, but the links have it.
        let link = data.links.iter().find(|link| link.number.is_some());
        let forge = kind_of_url(link.map_or(&known_url, |link| &link.url)).unwrap_or_default();
        let text = render(role, &time, prs, &data, forge);
        self.written("", key, "rows", write_json(&self.dirs.rows(key), &data.rows));
        Ok(text)
    }

    fn rows(&self, key: &str) -> Vec<Row> {
        self.read_plain(&self.dirs.rows(key))
    }

    fn forge_state(&self, key: &str) -> PrsState {
        self.forge_value(key)
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or_default()
    }

    fn worktree_view(&self, key: &str, worktree: &WorktreeState, config: &Config) -> View {
        let dated = dated(&worktree.artifacts, &config.artifact_folders(), file_time);
        compose(
            key,
            worktree,
            &dated,
            &self.forge_state(key),
            &self.rows(key),
            &draft_titles(&dated),
            &config.tickets(),
        )
    }

    /// One view for each worktree of a repo with a watch, for each `theirs` watch, and for each hub
    /// watch. The view of a `theirs` watch takes the place of the `mine` view of its worktree. Each
    /// view has the session of the watch of its key. Also one view for each work outside git.
    pub fn views(&self) -> BTreeMap<String, View> {
        let watches = self.watches();
        let worktrees = self.worktrees();
        let state_of = |path: &Path| worktrees.iter().find(|state| state.path == path);
        let slugs: BTreeMap<PathBuf, String> = watches
            .iter()
            .map(|watch| {
                let repo = state_of(&watch.repo).map_or_else(|| watch.repo.clone(), |state| state.repo.clone());
                (repo, watch.slug.clone())
            })
            .collect();
        let mut views = BTreeMap::new();
        for state in &worktrees {
            if let Some(slug) = slugs.get(&state.repo) {
                let key = author_key(slug, &state.path);
                views.insert(
                    key.clone(),
                    self.worktree_view(&key, state, &self.config.get(&state.repo)),
                );
            }
        }
        let links = self.reviews().into_iter().map(|link| (link.worktree, link.number));
        let review_watches = watches
            .iter()
            .filter(|watch| is_review_key(&watch.key))
            .filter_map(|watch| Some((watch.repo.clone(), *watch.prs.first()?)));
        for (worktree, number) in links.chain(review_watches) {
            let Some(state) = state_of(&worktree) else {
                continue;
            };
            let Some(slug) = slugs.get(&state.repo) else {
                continue;
            };
            let author = author_key(slug, &worktree);
            views.remove(&author);
            let reviewed = WorktreeState {
                stack: Vec::new(),
                prs: vec![number],
                branch_prs: BTreeMap::new(),
                ..state.clone()
            };
            let key = review_key(&author, number);
            views.insert(
                key.clone(),
                self.worktree_view(&key, &reviewed, &self.config.get(&state.repo)),
            );
        }
        for watch in watches.iter().filter(|watch| watch.role == Role::Hub) {
            let own = self.forge_state(&format!("{}-own", watch.slug));
            let forge = state_of(&watch.repo).map(|state| state.forge).unwrap_or_default();
            views.insert(
                watch.key.clone(),
                compose_hub(&watch.key, &watch.repo, forge, &self.rows(&watch.key), &own),
            );
        }
        for watch in &watches {
            if let Some(view) = views.get_mut(&watch.key) {
                view.session = Some(watch.session.clone());
            }
        }
        views.extend(self.folder_views());
        views
    }

    fn json_files<T: DeserializeOwned>(&self, dir: &Path) -> BTreeMap<String, T> {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return BTreeMap::new();
        };
        entries
            .filter_map(|entry| {
                let entry = entry.ok()?;
                let name = entry.file_name().into_string().ok()?;
                let key = name.strip_suffix(".json")?.to_string();
                let value = self.read(&entry.path())?;
                Some((key, value))
            })
            .collect()
    }

    pub fn sidebar(&self) -> serde_json::Value {
        let watches = self.watches();
        let forge_status: BTreeMap<String, Vec<WorktreeStatus>> = watches
            .iter()
            .map(|watch| (watch.key.clone(), self.status_of(&watch.key, watch.role)))
            .collect();
        let watches: Vec<serde_json::Value> = watches
            .into_iter()
            .map(|watch| {
                let live = self.live_session(&watch.session);
                let mut value = serde_json::to_value(watch).expect("a watch serializes");
                value["live"] = serde_json::Value::Bool(live);
                value
            })
            .collect();
        let worktrees: BTreeMap<String, serde_json::Value> = self
            .worktrees()
            .into_iter()
            .map(|state| {
                let shown = state.shown_work();
                let (kind, phase) = (shown.map(|work| &work.kind), shown.map(|work| &work.phase));
                let mut value = serde_json::to_value(&state).expect("a worktree state serializes");
                value["work_kind"] = serde_json::json!(kind);
                value["phase"] = serde_json::json!(phase);
                value["work_id"] = serde_json::json!(shown.and_then(|work| work.work_id.as_ref()));
                (state.path.display().to_string(), value)
            })
            .collect();
        serde_json::json!({
            "type": "sidebar",
            "watches": watches,
            "forge_status": forge_status,
            "status_order": STATUS_ORDER,
            "worktrees": worktrees,
            "folder_works": self.folder_sidebar(),
        })
    }

    pub fn debug_disk(&self) -> DebugState {
        let mut inbox = BTreeMap::new();
        let mut errors = BTreeMap::new();
        if let Ok(entries) = std::fs::read_dir(self.dirs.kamaji.join("inbox")) {
            for name in entries.filter_map(|entry| entry.ok()?.file_name().into_string().ok()) {
                if let Some(key) = name
                    .strip_suffix(".jsonl")
                    .filter(|key| ![".last", ".delivered"].iter().any(|suffix| key.ends_with(suffix)))
                {
                    let text = std::fs::read_to_string(self.dirs.inbox(key)).unwrap_or_default();
                    let events: Vec<RowEvent> = text
                        .lines()
                        .filter_map(|line| serde_json::from_str(line).ok())
                        .collect();
                    inbox.insert(key.to_string(), events);
                }
                if let Some(key) = name.strip_suffix(".error") {
                    errors.insert(
                        key.to_string(),
                        std::fs::read_to_string(self.dirs.error(key)).unwrap_or_default(),
                    );
                }
            }
        }
        DebugState {
            watches: self.json_files(&self.dirs.kamaji.join("watches")),
            inbox,
            errors,
            items: self.json_files(&self.dirs.kamaji.join("items")),
            forge: self.json_files(&self.dirs.forge),
            worktrees: self
                .worktrees()
                .into_iter()
                .map(|state| (state.path.display().to_string(), state))
                .collect(),
            sessions: self.json_files(&self.dirs.kamaji.join("sessions")),
            works: self.json_files(&self.dirs.kamaji.join("works")),
            schedules: self.json_files(&self.dirs.kamaji.join("schedules")),
            folder_works: self.folder_works(),
            ..DebugState::default()
        }
    }

    pub fn route_status(&self, now: i64) -> Vec<RouteStatus> {
        let mut status = Vec::new();
        for repo in self.repos() {
            let Some((schedules, mut progress)) = self.schedules(&repo) else {
                continue;
            };
            if schedules.is_empty() {
                continue;
            }
            let Ok(slug) = repo_slug(&repo) else {
                continue;
            };
            progress.update(&schedules, now);
            let times = progress.next_times(&schedules, &local_date_time(now));
            status.extend(times.into_iter().map(|(route, time)| RouteStatus {
                slug: slug.clone(),
                route,
                next: time.as_ref().map(minute_text),
            }));
        }
        status
    }

    pub fn watch_status(&self) -> Vec<WatchStatus> {
        self.watches()
            .into_iter()
            .map(|watch| WatchStatus {
                live: self.live_session(&watch.session),
                inbox_lines: self.inbox_lines(&watch.key),
                watch,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::watches::HubMode;
    use crate::report::{Add, AddSection};
    use crate::scratch::Scratch;
    use crate::view::StoredArtifact;

    #[test]
    fn record_of_an_unknown_format_is_removed_with_a_log_line() {
        let base = Scratch::new("store", "format");
        let store = Store::new(StateDirs::from_base(&base));
        store.ensure_dirs().unwrap();
        std::fs::write(store.dirs.watch("app"), r#"{"version": 9, "key": "app"}"#).unwrap();

        assert!(store.watch("app").is_none());

        assert!(!store.dirs.watch("app").exists());
        let log = std::fs::read_to_string(store.dirs.log()).unwrap();
        let expected = format!(
            "{}: format 9 not supported, record removed\n",
            store.dirs.watch("app").display()
        );
        assert!(log.ends_with(&expected), "{log}");
    }

    #[test]
    fn a_failed_request_keeps_its_prompt_when_the_prompt_file_cannot_be_written() {
        let base = Scratch::new("store", "submit");
        let store = Store::new(StateDirs::from_base(&base));
        store.ensure_dirs().unwrap();
        std::fs::write(store.submit_file("1", "json"), r#"{"prompt": "go on"}"#).unwrap();
        // A folder with the name of the temp file makes the write fail.
        std::fs::create_dir(store.dirs.submits().join("1.md.tmp")).unwrap();

        let file = store.fail_submit("1", "go on").unwrap();

        assert!(std::fs::read_to_string(file).unwrap().contains("go on"));
        assert!(!store.submit_file("1", "json").exists());
    }

    #[test]
    fn a_failed_delete_at_a_format_change_logs_the_path_and_writes_no_format_file() {
        use std::os::unix::fs::PermissionsExt;
        let base = Scratch::new("store", "reset");
        let store = Store::new(StateDirs::from_base(&base));
        let items = store.dirs.kamaji.join("items");
        std::fs::create_dir_all(items.join("app")).unwrap();
        std::fs::write(items.join("app/5.json"), "{}").unwrap();
        std::fs::set_permissions(items.join("app"), std::fs::Permissions::from_mode(0o500)).unwrap();

        store.reset_on_format_change();
        let format = store.dirs.kamaji.join(FORMAT_FILE).exists();
        let log = std::fs::read_to_string(store.dirs.log()).unwrap_or_default();
        std::fs::set_permissions(items.join("app"), std::fs::Permissions::from_mode(0o755)).unwrap();

        assert!(!format);
        assert!(log.contains(&format!("{}: not deleted: ", items.display())), "{log}");
        assert!(log.contains("state reset: format none stays, a delete failed"), "{log}");
    }

    #[test]
    fn a_repeat_reset_keeps_the_upgrade_error_of_a_session_that_did_not_wait() {
        let base = Scratch::new("store", "repeat");
        let store = Store::new(StateDirs::from_base(&base));
        store.ensure_dirs().unwrap();
        let upgraded = r#"{"version": 6, "harness_pid": 7, "upgraded": true}"#;
        std::fs::write(store.dirs.session("s1"), upgraded).unwrap();
        std::fs::write(store.dirs.session("s2"), r#"{"version": 6, "harness_pid": 8}"#).unwrap();

        store.reset_on_format_change();
        let s1 = store.session("s1");
        let s2 = store.session("s2");

        let expected = Session {
            harness_pid: Some(7),
            upgraded: true,
            ..Session::default()
        };
        assert_eq!(s1, Some(expected));
        assert_eq!(s2, None);
    }

    #[test]
    fn sidebar_has_the_status_of_the_role() {
        let base = Scratch::new("store", "sidebar");
        let store = Store::new(StateDirs::from_base(&base));
        store.ensure_dirs().unwrap();
        for (key, role) in [("app-1-review-5", Role::Theirs), ("app-2", Role::Mine)] {
            let watch = Watch {
                key: key.to_string(),
                slug: "app".to_string(),
                repo: "/r".into(),
                role,
                first_role: role,
                prs: vec![5],
                max_interval_seconds: 600,
                session: "s".to_string(),
                ended_prs: Vec::new(),
                events: Vec::new(),
                hub_mode: HubMode::Auto,
            };
            save(&store.dirs.watch(key), &watch).unwrap();
            let forge = serde_json::json!({"status": ["draft", "unaddressed", "unaddressed-to-you", "new-commits"]});
            std::fs::create_dir_all(store.dirs.forge_state(key).parent().unwrap()).unwrap();
            save(&store.dirs.forge_state(key), &forge).unwrap();
        }

        let sidebar = store.sidebar();

        assert_eq!(
            sidebar["forge_status"],
            serde_json::json!({"app-1-review-5": ["unaddressed", "new-commits"], "app-2": ["unaddressed", "draft"]})
        );
        assert_eq!(sidebar["status_order"][0], "todo");
    }

    #[test]
    fn sidebar_has_the_work_id_of_each_worktree() {
        let base = Scratch::new("store", "sidebar-work-id");
        let store = Store::new(StateDirs::from_base(&base));
        store.ensure_dirs().unwrap();
        let mut state = WorktreeState::new("/r-wt".into(), "/r".into(), None, String::new(), &[]);
        state.start_work(None, None, 0);
        store.write_worktree(&state);

        assert_eq!(store.sidebar()["worktrees"]["/r-wt"]["work_id"], "w1");
    }

    #[test]
    fn views_have_the_main_worktree_and_the_session_of_the_watch() {
        let base = Scratch::new("store", "views");
        let store = Store::new(StateDirs::from_base(&base));
        store.ensure_dirs().unwrap();
        let hub = Watch {
            key: "app".to_string(),
            slug: "app".to_string(),
            repo: "/r".into(),
            role: Role::Hub,
            first_role: Role::Hub,
            prs: Vec::new(),
            max_interval_seconds: 600,
            session: "s1".to_string(),
            ended_prs: Vec::new(),
            events: Vec::new(),
            hub_mode: HubMode::Auto,
        };
        save(&store.dirs.watch("app"), &hub).unwrap();
        for path in ["/r", "/r-wt"] {
            store.write_worktree(&WorktreeState::new(path.into(), "/r".into(), None, String::new(), &[]));
        }

        let views = store.views();

        let main = &views[&author_key("app", Path::new("/r"))];
        let linked = &views[&author_key("app", Path::new("/r-wt"))];
        assert_eq!((views["app"].main, views["app"].session.as_deref()), (true, Some("s1")));
        assert_eq!((main.main, main.session.as_deref()), (true, None));
        assert_eq!((linked.main, linked.session.as_deref()), (false, None));
    }

    #[test]
    fn ticket_url_comes_from_config() {
        let base = Scratch::new("store", "ticket");
        std::fs::create_dir_all(base.join("repo")).unwrap();
        let repo = base.join("repo").canonicalize().unwrap();
        crate::local::git(&repo, &["init", "-q"]).unwrap();
        std::fs::write(
            repo.join(".kamaji.toml"),
            "[branch]\nformat = \"{ticket-id}-{slug}\"\n\n[ticket]\nurl = \"https://t/{id}\"\n",
        )
        .unwrap();
        let store = Store::new(StateDirs::from_base(&base));
        store.ensure_dirs().unwrap();
        let hub = Watch {
            key: "app".to_string(),
            slug: "app".to_string(),
            repo: repo.clone(),
            role: Role::Hub,
            first_role: Role::Hub,
            prs: Vec::new(),
            max_interval_seconds: 600,
            session: "s1".to_string(),
            ended_prs: Vec::new(),
            events: Vec::new(),
            hub_mode: HubMode::Auto,
        };
        save(&store.dirs.watch("app"), &hub).unwrap();
        let worktree = WorktreeState::new(
            repo.clone(),
            repo.clone(),
            Some("ABC-1-x".to_string()),
            String::new(),
            &[],
        );
        store.write_worktree(&worktree);

        let view = &store.views()[&author_key("app", &repo)];

        let ticket = view.ticket.as_ref().and_then(|ticket| ticket.url.as_deref());
        assert_eq!(ticket, Some("https://t/ABC-1"));
    }

    #[test]
    fn put_back_inbox_puts_the_events_before_the_newer_lines() {
        let base = Scratch::new("store", "put-back");
        let store = Store::new(StateDirs::from_base(&base));
        store.ensure_dirs().unwrap();
        let line = |row| {
            format!(
                r#"{{"kind":"unaddressed","number":5,"title":"T","url":"u","actor":"anna","detail":"d","branch":"b","row":{row}}}"#
            )
        };
        std::fs::write(store.dirs.inbox("app"), format!("{}\n{}\n", line(1), line(2))).unwrap();
        let taken = store.take_inbox("app");
        std::fs::write(store.dirs.inbox("app"), format!("{}\n", line(3))).unwrap();

        store.put_back_inbox("app", &taken);

        let rows: Vec<u64> = store.take_inbox("app").iter().map(|event| event.row).collect();
        assert_eq!(rows, [1, 2, 3]);
    }

    #[test]
    fn put_back_error_gives_the_error_to_the_next_wait_of_the_session() {
        let base = Scratch::new("store", "put-back-error");
        let store = Store::new(StateDirs::from_base(&base));
        store.ensure_dirs().unwrap();
        let ended = SessionKey {
            key: "app".to_string(),
            role: Role::Hub,
        };
        store.write_session("s1", &Session::default());
        std::fs::write(store.dirs.error("app"), "kamaji: HTTP 403\n").unwrap();
        let text = store.take_error("app").unwrap();

        store.put_back_error("s1", &ended, &text);
        store.put_back_error("s1", &ended, &text);

        assert_eq!(store.take_error("app").as_deref(), Some("kamaji: HTTP 403\n"));
        assert_eq!(store.session("s1").unwrap().ended, [ended]);
    }

    #[test]
    fn report_has_the_handled_rows_of_its_delivery_and_keeps_the_others() {
        let base = Scratch::new("store", "routing");
        let store = Store::new(StateDirs::from_base(&base));
        store.ensure_dirs().unwrap();
        let todo = |row: u64| RowEvent {
            event: Event::new(
                EventKind::Todo,
                Some(row),
                Some("Add foo"),
                "u",
                "anna",
                "mentioned",
                "b",
            ),
            row,
        };
        store.add_delivered("app", &[todo(1), todo(2)]);
        let mut routing = Routing::default();
        for row in [1, 3] {
            routing
                .input
                .cells
                .insert(row.to_string(), format!("router cell {row}").into());
            routing.handled.push(row);
        }
        store.write_routing("app", &routing);

        let text = store.report("app", Role::Hub, &[], &ReportInput::default()).unwrap();

        assert!(text.contains("router cell 1"), "{text}");
        assert_eq!(store.routing("app").handled, [3]);
    }

    #[test]
    fn take_ask_gives_the_saved_start_one_time() {
        let base = Scratch::new("store", "asks");
        let store = Store::new(StateDirs::from_base(&base));
        store.ensure_dirs().unwrap();
        let start = |ci: u64| RouteStart {
            route: "debug".to_string(),
            number: None,
            title: format!("debug main ci {ci}"),
            pr_title: String::new(),
            branch: "main".to_string(),
            url: format!("u/-/pipelines/{ci}"),
        };
        let ask = Ask {
            route: "debug".to_string(),
            text: "Find the cause.".to_string(),
            workspaces: Vec::new(),
            error: None,
            failed: None,
        };
        store.save_ask("app", 3, &start(7), &ask);
        store.save_ask("app", 4, &start(8), &ask);

        let first = store.take_ask("app", 3);
        let again = store.take_ask("app", 3);

        assert_eq!(first, Some((start(7), ask.clone())));
        assert_eq!(again, None);
        assert_eq!(store.take_ask("app", 4), Some((start(8), ask)));
        assert_eq!(store.take_ask("other", 4), None);
    }

    #[test]
    fn sweep_removes_the_rows_file_of_an_ended_worktree_key() {
        let base = Scratch::new("store", "sweep-rows");
        let store = Store::new(StateDirs::from_base(&base));
        store.ensure_dirs().unwrap();
        let key = "app-0123456789ab";
        store.report(key, Role::Mine, &[], &ReportInput::default()).unwrap();
        store.report("app", Role::Hub, &[], &ReportInput::default()).unwrap();

        store.sweep();

        assert!(!store.dirs.rows(key).exists(), "the rows file of {key} stays");
        assert!(store.dirs.rows("app").exists(), "the hub rows file is gone");
    }

    #[test]
    fn sweep_keeps_the_delivered_events_of_an_ended_key_only_for_its_session() {
        let base = Scratch::new("store", "sweep-last");
        let store = Store::new(StateDirs::from_base(&base));
        store.ensure_dirs().unwrap();
        let (delivered, ended) = ("app-0123456789ab", "app-ba9876543210");
        store.add_delivered(delivered, &[]);
        store.add_delivered(ended, &[]);
        let session = Session {
            delivered: vec![delivered.to_string()],
            ..Session::default()
        };
        store.write_session("s", &session);

        store.sweep();

        assert!(store.has_unreported(delivered));
        assert!(!store.has_unreported(ended));
    }

    #[test]
    fn report_writes_the_rows_file() {
        let base = Scratch::new("store", "rows");
        let store = Store::new(StateDirs::from_base(&base));
        store.ensure_dirs().unwrap();
        let input = ReportInput {
            add: vec![Add {
                section: AddSection::Info,
                number: None,
                what: Some("Fixed lint".to_string()),
                result: None,
                url: None,
            }],
            ..ReportInput::default()
        };

        store.report("app", Role::Hub, &[], &input).unwrap();
        store
            .report("app-r-review-7", Role::Theirs, &[7], &ReportInput::default())
            .unwrap();

        let rows: Vec<Row> = serde_json::from_str(&std::fs::read_to_string(store.dirs.rows("app")).unwrap()).unwrap();
        let texts: Vec<Option<&str>> = rows.iter().map(|row| row.what.as_deref()).collect();
        assert_eq!(texts, [Some("Fixed lint")]);
        assert!(
            store.dirs.rows("app-r-review-7").exists(),
            "no rows file of app-r-review-7"
        );
    }

    #[test]
    fn prune_removes_the_needs_you_rows_of_the_removed_items() {
        let base = Scratch::new("store", "prune-rows");
        let store = Store::new(StateDirs::from_base(&base));
        store.ensure_dirs().unwrap();
        let key = "app-r-review-7";
        let item = |n: u64, item: &str| Item {
            n,
            item: item.to_string(),
            owner: Owner::Daemon,
            number: Some(7),
            title: None,
            url: None,
            what: None,
            result: Some("pending".to_string()),
            since: None,
            event: None,
        };
        let items = Items {
            next: 3,
            items: vec![item(1, "thread:d1"), item(2, "thread:d2")],
        };
        save(&store.dirs.items(key), &items).unwrap();
        let row = |n: u64, section: RowSection| Row {
            n,
            section,
            number: Some(7),
            title: None,
            url: None,
            event: None,
            what: None,
            result: "pending".to_string(),
            since: None,
        };
        let rows = [
            row(1, RowSection::NeedsYou),
            row(2, RowSection::NeedsYou),
            row(1, RowSection::Info),
        ];
        write_json(&store.dirs.rows(key), &rows).unwrap();
        std::fs::create_dir_all(&store.dirs.forge).unwrap();
        save(
            &store.dirs.forge_state(key),
            &serde_json::json!({"present": ["thread:d2"]}),
        )
        .unwrap();
        let target = Target {
            key: key.to_string(),
            slug: "app".to_string(),
            role: Role::Theirs,
            repo: base.to_path_buf(),
            prs: vec![7],
        };

        store.prune_items(&target);

        let left: Vec<(u64, RowSection)> = store.rows(key).iter().map(|row| (row.n, row.section)).collect();
        assert_eq!(left, [(2, RowSection::NeedsYou), (1, RowSection::Info)]);
    }

    #[test]
    fn hub_prune_removes_the_items_and_rows_of_a_pr_a_day_after_its_end() {
        let base = Scratch::new("store", "prune-ended");
        let store = Store::new(StateDirs::from_base(&base));
        store.ensure_dirs().unwrap();
        let now = now_seconds();
        let item = |n: u64, item: &str, number: u64| Item {
            n,
            item: item.to_string(),
            owner: Owner::Daemon,
            number: Some(number),
            title: None,
            url: None,
            what: None,
            result: None,
            since: None,
            event: None,
        };
        let items = Items {
            next: 10,
            items: vec![
                item(1, "thread:d1", 9),
                item(2, "ci:13", 13),
                Item {
                    owner: Owner::Agent,
                    ..item(3, "agent:3", 9)
                },
                Item {
                    owner: Owner::Agent,
                    ..item(4, "agent:4", 14)
                },
            ],
        };
        save(&store.dirs.items("app"), &items).unwrap();
        let row = |n: u64, section: RowSection, number: u64| Row {
            n,
            section,
            number: Some(number),
            title: None,
            url: None,
            event: None,
            what: None,
            result: String::new(),
            since: None,
        };
        let rows = [
            row(1, RowSection::NeedsYou, 9),
            row(2, RowSection::NeedsYou, 13),
            row(5, RowSection::NeedsYou, 12),
            row(7, RowSection::Info, 9),
            row(8, RowSection::Info, 10),
            row(9, RowSection::Info, 13),
        ];
        write_json(&store.dirs.rows("app"), &rows).unwrap();
        std::fs::create_dir_all(&store.dirs.forge).unwrap();
        let forge = serde_json::json!({"present": [], "ended": {"9": now - 2 * 86400, "13": now - 3600}});
        save(&store.dirs.forge_state("app"), &forge).unwrap();
        let target = Target {
            key: "app".to_string(),
            slug: "app".to_string(),
            role: Role::Hub,
            repo: base.to_path_buf(),
            prs: Vec::new(),
        };

        store.prune_items(&target);

        let items: Items = store.read_json(&store.dirs.items("app")).unwrap().unwrap();
        let keys: Vec<&str> = items.items.iter().map(|item| item.item.as_str()).collect();
        assert_eq!(keys, ["ci:13", "agent:4"]);
        let left: Vec<u64> = store.rows("app").iter().map(|row| row.n).collect();
        assert_eq!(left, [2, 8, 9]);
        assert_eq!(store.item_prs("app"), [13, 14]);
    }

    #[test]
    fn worktree_prune_removes_the_hub_rows_of_the_prs_of_the_watch() {
        let base = Scratch::new("store", "prune-watched");
        let store = Store::new(StateDirs::from_base(&base));
        store.ensure_dirs().unwrap();
        save(&store.dirs.items("app"), &Items::default()).unwrap();
        let row = |n: u64, section: RowSection, number: Option<u64>| Row {
            n,
            section,
            number,
            title: None,
            url: None,
            event: None,
            what: None,
            result: String::new(),
            since: None,
        };
        let rows = [
            row(1, RowSection::Agent, Some(7)),
            row(2, RowSection::Info, Some(7)),
            row(3, RowSection::Agent, Some(8)),
            row(4, RowSection::Info, None),
        ];
        write_json(&store.dirs.rows("app"), &rows).unwrap();
        let key = "app-r-review-7";
        std::fs::create_dir_all(&store.dirs.forge).unwrap();
        save(&store.dirs.forge_state(key), &serde_json::json!({"present": []})).unwrap();
        let target = Target {
            key: key.to_string(),
            slug: "app".to_string(),
            role: Role::Theirs,
            repo: base.to_path_buf(),
            prs: vec![7],
        };

        store.prune_items(&target);

        let left: Vec<u64> = store.rows("app").iter().map(|row| row.n).collect();
        assert_eq!(left, [3, 4]);
    }

    fn artifact_store(name: &str) -> (Scratch, Store, PathBuf) {
        let base = Scratch::new("store", name);
        let store = Store::new(StateDirs::from_base(&base));
        store.ensure_dirs().unwrap();
        let path = base.join("wt");
        store.write_worktree(&WorktreeState::new(
            path.clone(),
            base.join("repo"),
            Some("a/x".to_string()),
            String::new(),
            &[],
        ));
        (base, store, path)
    }

    #[test]
    fn artifact_gets_the_active_work_and_the_branch_of_the_record() {
        let (_scratch, store, path) = artifact_store("artifact-branch");
        let add = |target: String, branch: Option<String>| {
            store.update_worktree(&path, |state| state.add_artifact(target, branch, false, 1));
        };

        add("/s.md".to_string(), Some("a/x".to_string()));
        store.update_worktree(&path, |state| state.start_work(Some("a/y".to_string()), None, 1).id);
        add("/d.md".to_string(), Some("a/y".to_string()));
        add("/s.md".to_string(), None);

        let state = store.worktree(&path).unwrap();
        let entry = |target: &str, work: u64, branch: &str| StoredArtifact {
            target: target.to_string(),
            work,
            branch: Some(branch.to_string()),
        };
        assert_eq!(
            state.artifacts,
            [entry("/s.md", 1, "a/x"), entry("/d.md", 2, "a/y")],
            "the same file again adds nothing"
        );
        assert_eq!(state.works[0].branches, ["a/x"], "the first artifact started a work");
    }

    #[test]
    fn ended_pr_gets_an_ended_watch() {
        let (_scratch, store, path) = artifact_store("ended-watch");
        let target = Target {
            key: "app".to_string(),
            slug: "app".to_string(),
            role: Role::Mine,
            repo: path.clone(),
            prs: vec![7],
        };
        let merged = RowEvent {
            event: Event::new(
                EventKind::Merged,
                Some(7),
                Some("Add foo"),
                "https://g/-/merge_requests/7",
                "bob",
                "merged",
                "a/x",
            ),
            row: 1,
        };

        store.end_prs(&target, &[merged]);

        assert_eq!(
            store.worktree(&path).unwrap().ended_watches,
            [EndedWatch {
                branch: "a/x".to_string(),
                number: 7,
                title: Some("Add foo".to_string()),
                url: "https://g/-/merge_requests/7".to_string(),
                state: "merged".to_string(),
                stack: Vec::new(),
            }]
        );
    }

    #[test]
    fn an_ended_watch_stays_only_for_the_work_of_the_worktree() {
        let kept_after = |name: &str, checked_out: &str, ended: &str| {
            let (_scratch, store, path) = artifact_store(name);
            let on_branch =
                || WorktreeState::new(path.clone(), path.clone(), Some(checked_out.into()), "k".into(), &[]);
            store.update_worktree(&path, |state| state.set_local(on_branch(), None));
            let target = Target {
                key: "app".to_string(),
                slug: "app".to_string(),
                role: Role::Mine,
                repo: path.clone(),
                prs: vec![7],
            };
            let merged = RowEvent {
                event: Event::new(EventKind::Merged, Some(7), None, "u", "bob", "merged", ended),
                row: 1,
            };
            store.end_prs(&target, &[merged]);
            store.update_worktree(&path, |state| state.set_local(on_branch(), None));
            !store.worktree(&path).unwrap().ended_watches.is_empty()
        };

        assert!(kept_after("ended-own", "a/x", "a/x"));
        assert!(
            !kept_after("ended-other", "main", "a/x"),
            "a PR with no worktree ends in the main worktree"
        );
    }
}
