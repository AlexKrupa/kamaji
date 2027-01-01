//! The daemon: one process for each user, with one managed loop for each managed repo.

mod conflicts;
mod schedules;
pub mod store;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use tokio::sync::{Mutex, MutexGuard, Notify, RwLock, watch};
use tokio::task::{JoinHandle, JoinSet, block_in_place};

use self::store::{Store, count_tasks};
use crate::attach::Integrations;
use crate::cable::Cables;
use crate::config::{Config, Matcher};
use crate::core::artifacts::dated;
use crate::core::eventlog::{LogLine, start_failed_line};
use crate::core::filter::{filter, handled_rows};
use crate::core::items::RowEvent;
use crate::core::phase::{Phase, commit_time, needs_commits, older_phase, phase, phase_before_end, phase_facts};
use crate::core::role::Role;
use crate::core::start::start_rule;
use crate::core::watches::{DEFAULT_MAX_INTERVAL_SECONDS, HubMode, Session, SessionKey, Watch, assignment_role};
use crate::core::worktrees::{
    ReviewLink, SpiceBranch, Target, Work, WorktreeState, conflict_tests, lookup_branch, stack_branches, stack_trees,
    targets,
};
use crate::forge::event::{Event, EventKind};
use crate::forge::kind::{ForgeKind, project_of_repo};
use crate::forge::state::OwnPr;
use crate::forge::{CheckArgs, Forge, ForgeError, Forges, PrCache, Summary, SummaryArgs, Throttle, remote_host};
use crate::interval::{INTERVAL_STEP, IntervalEnd, elapse};
use crate::key::{author_key, is_review_key, is_worktree_key, key_of, repo_slug};
use crate::local::{
    CommitReads, FETCH_TIMEOUT, FetchError, RepoReads, conflict, contains_head, fast_forward, fetch, fetch_head,
    file_time, follow_head, is_outside_git, merged_commit_time, repo_of, shared_refs, spice_log, worktree_key,
};
use crate::paths::StateDirs;
use crate::platform::{first_line, full_wake, now_seconds, online, process_alive, redirect_output};
use crate::protocol::{Answer, SubmitRequest, WatchRequest};
use crate::report::ReportInput;
use crate::router::execute::{ExecuteContext, error_cell, event_routes, execute, new_start, run_start, stale_agents};
use crate::router::retry::Retry;
use crate::router::{self, Action, Facts, RouteStart, Routing};
use crate::stream::{Streams, WatchedPr};
use crate::submit::{self, Submit, SubmitTimes};
use crate::view::View;
use crate::workspaces::{Workspaces, workspaces_of};

const LOCK_FD: &str = "KAMAJI_LOCK_FD";
const SOCKET_FD: &str = "KAMAJI_SOCKET_FD";

fn env_seconds(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

/// Fractional seconds, as `0.2`, for the short rounds of the tests.
fn env_duration(name: &str) -> Option<Duration> {
    let seconds: f64 = std::env::var(name).ok()?.parse().ok()?;
    Duration::try_from_secs_f64(seconds).ok()
}

type Views = Arc<BTreeMap<String, View>>;

pub struct Daemon {
    /// Each read and change of the state files holds this lock: `Memory` has the `Store`.
    memory: Mutex<Memory>,
    pub dirs: StateDirs,
    pub changed: Notify,
    /// A delivery holds it for read from the inbox removal to the end of its send: a restart or a
    /// stop that takes it for write loses no delivery.
    pub delivering: RwLock<()>,
    /// True from the start of the stop.
    stop: watch::Sender<bool>,
    /// The daemon does not exit while a `follow` client is connected.
    pub followers: AtomicUsize,
    /// The daemon does not exit while an integration is attached.
    pub integrations: Integrations,
    /// A stop waits for the retry tasks, so that each retry gets its last row.
    retries: std::sync::Mutex<JoinSet<()>>,
    /// A stop waits for the starts of the due routes, because their times are used up.
    scheduled_starts: std::sync::Mutex<JoinSet<()>>,
    /// By slug: git fails if an agent start and an update of the trunk fetch one ref at the same time.
    ref_locks: std::sync::Mutex<HashMap<String, Arc<Mutex<()>>>>,
    submits: std::sync::Mutex<JoinSet<()>>,
    pub submit_times: SubmitTimes,
    pub tick: Duration,
    idle_seconds: u64,
    /// An away session ends after this time with no waiter.
    grace_seconds: u64,
    /// The test value of both intervals of the managed loops.
    test_interval: Option<Duration>,
    pub forges: Forges,
    workspaces: Box<dyn Workspaces>,
    pub retry_interval: Duration,
    /// The longest wait for a retried job, with no sleep time and no network outages.
    pub retry_timeout: Duration,
    /// The last views and the start of their build, for all `follow` clients.
    views: Mutex<Option<(Instant, Views)>>,
    cables: Cables,
    streams: Streams,
    repo_reads: RepoReads,
    commit_reads: CommitReads,
}

#[derive(Default)]
struct CheckEnd {
    /// A network error or a rate limit: the check can work later with no change.
    network: bool,
    /// The forge found an event, before the filter of the watch.
    active: bool,
}

/// The interval of a repo with a live agent, after a forge round with activity.
const BASE_INTERVAL: Duration = Duration::from_secs(120);
/// The interval of a repo with no live agent.
const IDLE_INTERVAL: Duration = Duration::from_secs(900);

fn backoff(base: Duration, cap: Duration, quiet_rounds: u32) -> Duration {
    base.saturating_mul(2_u32.saturating_pow(quiet_rounds)).min(cap)
}

/// The wait for the next round, `elapsed` after the last one. `interval` is the one with no rate limit
/// of the forge.
fn wait_left(interval: Duration, elapsed: Duration, throttle: Throttle, now: i64) -> Duration {
    let until = |time: i64| Duration::from_secs(u64::try_from(time - now).unwrap_or_default());
    let left = interval.saturating_sub(elapsed);
    match throttle {
        Throttle::None => left,
        Throttle::Slow(reset) => left.max(until(reset).min(IDLE_INTERVAL.saturating_sub(elapsed))),
        Throttle::Stop(reset) => left.max(until(reset)),
    }
}

struct Harness {
    pid: u32,
    folder: Option<PathBuf>,
}

pub struct Memory {
    pub store: Store,
    pokes: HashMap<String, String>,
    pub rounds: HashMap<String, u64>,
    fails: HashMap<String, u32>,
    pub last_round: BTreeMap<String, i64>,
    pub next_round: BTreeMap<String, i64>,
    /// The forge rounds in a row with no event and no move of the trunk.
    quiet_rounds: HashMap<String, u32>,
    /// The slugs with a backoff reset that the interval of the loop did not read yet. A wake-up
    /// alone is lost between two interval steps.
    resets: HashSet<String>,
    managed: HashMap<PathBuf, ManagedTask>,
    pub waiters: HashMap<String, u64>,
    pub next_waiter: u64,
    /// The harness of each session at its last wait. A session outside git has no session file before
    /// its first work.
    harnesses: HashMap<String, Harness>,
    /// The slugs with a `notice` event since the daemon start.
    noticed: HashSet<String>,
    /// The rounds of each slug since the daemon start or the last failed summary fetch.
    round_index: HashMap<String, u64>,
}

struct ManagedTask {
    handle: JoinHandle<()>,
    wake: Arc<Notify>,
    slug: String,
}

/// The commit of each local branch, for each repo that the scan could read.
type RepoHeads = HashMap<PathBuf, BTreeMap<String, String>>;

struct LocalRead {
    state: WorktreeState,
    trunk: Option<String>,
    /// For `WorktreeState::set_merged`.
    merged: BTreeMap<String, i64>,
}

impl Memory {
    fn new(store: Store) -> Memory {
        Memory {
            store,
            pokes: HashMap::new(),
            rounds: HashMap::new(),
            fails: HashMap::new(),
            last_round: BTreeMap::new(),
            next_round: BTreeMap::new(),
            quiet_rounds: HashMap::new(),
            resets: HashSet::new(),
            managed: HashMap::new(),
            waiters: HashMap::new(),
            next_waiter: 0,
            harnesses: HashMap::new(),
            noticed: HashSet::new(),
            round_index: HashMap::new(),
        }
    }

    /// `pokes` keeps the poke for a loop that is not in an interval. A stored wake-up would stay
    /// after the forge round that answers the poke, and give one more forge round.
    pub fn poke(&mut self, key: &str, slug: &str) {
        self.pokes.insert(key.to_string(), slug.to_string());
        self.quiet_rounds.remove(slug);
        for task in self.managed.values().filter(|task| task.slug == slug) {
            task.wake.notify_waiters();
        }
    }

    /// A `wait` shows activity in the repos of the session. The next forge round starts 120 s after
    /// the last forge round, which can be at once.
    pub fn reset_backoff(&mut self, session: &str) {
        for watch in self.store.session_watches(session) {
            if self.quiet_rounds.remove(&watch.slug).is_some_and(|quiet| quiet > 0) {
                self.resets.insert(watch.slug.clone());
                for task in self.managed.values().filter(|task| task.slug == watch.slug) {
                    task.wake.notify_waiters();
                }
            }
        }
    }

    fn is_poked(&self, slug: &str) -> bool {
        self.pokes.values().any(|poked| poked == slug)
    }

    /// A poke during the round reset the backoff, and the next round answers it.
    fn count_round(&mut self, slug: &str, round: &CheckEnd) {
        if self.is_poked(slug) {
            return;
        }
        let quiet_rounds = self.quiet_rounds.entry(slug.to_string()).or_default();
        *quiet_rounds = match (round.active, round.network) {
            (true, _) => 0,
            // A failed check shows no event, but its target can have one.
            (false, true) => *quiet_rounds,
            (false, false) => quiet_rounds.saturating_add(1),
        };
    }

    /// One harness process shows one conversation at a time.
    /// The folder of the first wait stays, because a later one can come after a `cd` of the agent.
    pub fn set_harness(&mut self, session: &str, pid: u32, folder: Option<PathBuf>) {
        let known = self.harnesses.remove(session).filter(|known| known.pid == pid);
        self.harnesses
            .retain(|_, other| other.pid != pid && process_alive(other.pid));
        let harness = known.unwrap_or(Harness { pid, folder });
        self.harnesses.insert(session.to_string(), harness);
    }

    /// The folder where the session started, none if it is not known or not outside git.
    pub fn start_folder(&self, session: &str) -> Option<PathBuf> {
        let work = self.store.folder_work(session).map(|work| work.state.path);
        work.or_else(|| self.harnesses.get(session)?.folder.clone())
            .filter(|folder| is_outside_git(folder))
    }

    /// The session file of a session with a work outside git. With no known harness process, the next
    /// wait writes it.
    pub fn link_folder_work(&self, session: &str) {
        if self.store.folder_work(session).is_some()
            && self.store.session(session).is_none()
            && let Some(harness) = self.harnesses.get(session)
        {
            let state = Session {
                harness_pid: Some(harness.pid),
                ..Session::default()
            };
            self.store.write_session(session, &state);
        }
    }

    pub fn forget(&mut self, key: &str) {
        self.pokes.remove(key);
        self.rounds.remove(key);
        self.fails.remove(key);
    }
}

impl Daemon {
    /// The caller gives the pokes of `cables` to `forward_pokes`, and those of `streams` to
    /// `forward_stream_pokes`.
    pub fn new(
        store: Store,
        forges: Forges,
        workspaces: Box<dyn Workspaces>,
        cables: Cables,
        streams: Streams,
    ) -> Daemon {
        Daemon {
            dirs: store.dirs.clone(),
            memory: Mutex::new(Memory::new(store)),
            changed: Notify::new(),
            delivering: RwLock::new(()),
            stop: watch::Sender::new(false),
            followers: AtomicUsize::new(0),
            integrations: Integrations::default(),
            retries: std::sync::Mutex::new(JoinSet::new()),
            scheduled_starts: std::sync::Mutex::new(JoinSet::new()),
            ref_locks: std::sync::Mutex::new(HashMap::new()),
            submits: std::sync::Mutex::new(JoinSet::new()),
            submit_times: SubmitTimes {
                turn: env_duration("KAMAJI_TURN_SECONDS").unwrap_or(Duration::from_secs(600)),
                session: env_duration("KAMAJI_SESSION_SECONDS").unwrap_or(Duration::from_secs(30)),
                pause: env_duration("KAMAJI_SUBMIT_PAUSE").unwrap_or(Duration::from_secs(2)),
            },
            tick: env_duration("KAMAJI_TICK").unwrap_or(Duration::from_secs(5)),
            idle_seconds: env_seconds("KAMAJI_IDLE_SECONDS", 600),
            grace_seconds: env_seconds("KAMAJI_GRACE_SECONDS", 1800),
            test_interval: env_duration("KAMAJI_MANAGED_SECONDS"),
            forges,
            workspaces,
            retry_interval: Duration::from_secs(env_seconds("KAMAJI_RETRY_INTERVAL", 30)),
            retry_timeout: Duration::from_secs(3600),
            views: Mutex::new(None),
            cables,
            streams,
            repo_reads: RepoReads::default(),
            commit_reads: CommitReads::default(),
        }
    }

    pub async fn submit_after_turn(self: &Arc<Self>, request: SubmitRequest) -> Result<(), String> {
        let submit = submit::prepare(request).await?;
        let id = self
            .lock()
            .await
            .store
            .add_submit(&submit)
            .map_err(|error| format!("the request is not saved: {error}"))?;
        self.start_submit(id, submit);
        Ok(())
    }

    fn start_submit(self: &Arc<Self>, id: String, submit: Submit) {
        let mut submits = self.submits.lock().expect("the submit lock is never poisoned");
        while submits.try_join_next().is_some() {}
        submits.spawn(submit::run(self.clone(), id, submit));
    }

    pub fn stopping(&self) -> bool {
        *self.stop.borrow()
    }

    pub async fn lock(&self) -> MutexGuard<'_, Memory> {
        self.memory.lock().await
    }

    /// A build reads many files, so the clients that wake together share a build that started at
    /// `since` or later.
    pub async fn views_since(&self, since: Instant) -> Views {
        let mut last = self.views.lock().await;
        if let Some((started, views)) = last.as_ref()
            && *started >= since
        {
            return views.clone();
        }
        let started = Instant::now();
        let memory = self.lock().await;
        let views = Arc::new(block_in_place(|| memory.store.views()));
        *last = Some((started, views.clone()));
        views
    }

    pub fn log(&self, slug: &str, key: &str, message: &str) {
        store::log(&self.dirs, slug, key, message);
    }

    pub fn ensure_managed(self: &Arc<Self>, memory: &mut Memory, repo: &Path) {
        if self.stopping() || memory.managed.get(repo).is_some_and(|task| !task.handle.is_finished()) {
            return;
        }
        let slug = match block_in_place(|| repo_slug(repo)) {
            Ok(slug) => slug,
            Err(text) => {
                self.log("", "", &format!("no managed loop for {}: {text}", repo.display()));
                return;
            }
        };
        let wake = Arc::new(Notify::new());
        let handle = tokio::spawn(managed_loop(
            self.clone(),
            repo.to_path_buf(),
            slug.clone(),
            wake.clone(),
        ));
        memory
            .managed
            .insert(repo.to_path_buf(), ManagedTask { handle, wake, slug });
    }

    /// `repo` is the managed repo of the worktree.
    pub fn start_watch(self: &Arc<Self>, memory: &mut Memory, request: &WatchRequest, repo: Option<PathBuf>) {
        if request.reset {
            let _ = std::fs::remove_file(self.dirs.forge_state(&request.key));
        }
        memory.store.start_watch(request, now_seconds());
        if request.role != Role::Hub {
            memory
                .store
                .update_worktree(&request.repo, |state| state.set_watched(now_seconds()));
        }
        memory.poke(&request.key, &request.slug);
        if let Some(repo) = repo.filter(|_| !self.stopping()) {
            memory.store.add_repo(&repo);
            self.ensure_managed(memory, &repo);
        }
        // The check of a reviewed PR goes on after the agent ends.
        if let (true, Some(number), Ok(worktree)) = (
            is_review_key(&request.key),
            request.prs.first(),
            request.repo.canonicalize(),
        ) {
            memory.store.add_review(ReviewLink {
                worktree,
                number: *number,
            });
        }
    }

    /// A forge round at once for the worktree of a session whose branch has no known PR and no
    /// lookup: the start rule of the worktree waits for the PR number of the lookup.
    pub fn poke_lookup(memory: &mut Memory, worktree: &Path) {
        let Some(state) = memory.store.worktree(worktree) else {
            return;
        };
        match state.role {
            Some(Role::Mine | Role::Theirs | Role::Bot) => {}
            Some(Role::Hub) | None => return,
        }
        let reviews = memory.store.reviews();
        if lookup_branch(&state, None, &reviews).is_none() {
            return;
        }
        let trunk = block_in_place(|| shared_refs(&state.repo)).trunk;
        let slug = memory.managed.get(&state.repo).map(|task| task.slug.clone());
        if let (Some(_), Some(slug)) = (lookup_branch(&state, trunk.as_deref(), &reviews), slug) {
            memory.poke(&slug, &slug);
        }
    }

    /// Returns true if a watch started.
    pub fn start_linked(self: &Arc<Self>, memory: &mut Memory) -> bool {
        let linked: Vec<(String, PathBuf)> = memory
            .store
            .sessions()
            .into_iter()
            .filter(|(_, session)| session.harness_gone_at.is_none())
            .filter_map(|(id, session)| Some((id, session.worktree?)))
            .collect();
        let mut started = false;
        for (id, worktree) in linked {
            started |= self.start_for(memory, &id, &worktree);
        }
        started
    }

    /// Only if no watch of the worktree is of the session or of another live session. A hub session
    /// with a new mode gets its watch again. Returns true if a watch started.
    pub fn start_for(self: &Arc<Self>, memory: &mut Memory, session: &str, worktree: &Path) -> bool {
        // A start clears the upgrade error, and the next wait must give it first.
        if memory.store.session(session).is_some_and(|session| session.upgraded) {
            return false;
        }
        let Some(state) = memory.store.worktree(worktree) else {
            return false;
        };
        let Some(start) = start_rule(&state, &memory.store.reviews(), session) else {
            return false;
        };
        let slug = match memory.managed.get(&state.repo) {
            Some(task) => task.slug.clone(),
            None => match block_in_place(|| repo_slug(&state.path)) {
                Ok(slug) => slug,
                Err(_) => return false,
            },
        };
        let author = author_key(&slug, &state.path);
        let key = key_of(&slug, &state.path, start.role, start.review);
        let review_prefix = format!("{author}-review-");
        let taken = memory
            .store
            .watches()
            .into_iter()
            .filter(|watch| match start.role {
                Role::Hub => watch.key == key,
                Role::Mine | Role::Theirs | Role::Bot => watch.key == author || watch.key.starts_with(&review_prefix),
            })
            .any(|watch| match watch.session == session {
                true => watch.role != Role::Hub || watch.hub_mode == start.hub_mode,
                // A session that a `/resume` made away keeps its watches while its harness runs.
                false => memory.store.session(&watch.session).is_some_and(|other| {
                    other.harness_gone_at.is_none() || other.harness_pid.is_some_and(process_alive)
                }),
            });
        if taken {
            return false;
        }
        let request = WatchRequest {
            key: key.clone(),
            slug,
            repo: state.path.clone(),
            role: start.role,
            prs: start.review.into_iter().collect(),
            max_interval_seconds: DEFAULT_MAX_INTERVAL_SECONDS,
            session: session.to_string(),
            reset: start.reset,
            events: Vec::new(),
            hub_mode: start.hub_mode,
        };
        self.start_watch(memory, &request, Some(state.repo.clone()));
        let mut state = memory.store.session(session).unwrap_or_default();
        let started = SessionKey { key, role: start.role };
        if !state.started.contains(&started) {
            state.started.push(started);
        }
        memory.store.write_session(session, &state);
        self.log(&request.slug, &request.key, "started by the start rule");
        true
    }

    fn begin_stop(&self) {
        self.stop.send_replace(true);
    }

    async fn sleep_or_stop(&self, seconds: u64) {
        let mut stop = self.stop.subscribe();
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(seconds)) => {}
            _ = stop.wait_for(|stopping| *stopping) => {}
        }
    }

    /// Returns whether the check had a network error and whether the forge found an event. A
    /// permanent error, or 5 other errors in a row, ends the watch of the key, if any.
    async fn check(
        self: &Arc<Self>,
        forge: Arc<dyn Forge>,
        mut target: Target,
        skip: Vec<u64>,
        cache: Arc<PrCache>,
    ) -> CheckEnd {
        let mut args = CheckArgs {
            repo: Some(target.repo.clone()),
            review: is_review_key(&target.key),
            key: Some(target.key.clone()),
            ..CheckArgs::default()
        };
        match target.role {
            Role::Hub => {
                let memory = self.lock().await;
                let config = block_in_place(|| memory.store.config.get(&target.repo));
                args.route_labels = config
                    .routes
                    .custom()
                    .filter_map(|(_, route)| match route.matcher() {
                        Some(Matcher::Label(label)) => Some(label),
                        Some(
                            Matcher::Comment { .. } | Matcher::TrunkJob(_) | Matcher::Cron(_) | Matcher::Pr { .. },
                        )
                        | None => None,
                    })
                    .collect();
                args.item_prs = memory.store.item_prs(&target.key);
                args.skip_prs = skip;
            }
            Role::Mine | Role::Theirs | Role::Bot => args.prs = target.prs.clone(),
        }
        let result = match forge.check(args, cache).await {
            Ok(events) => Ok(self.mark_pushes(forge.kind(), &target, events).await),
            Err(error @ (ForgeError::Network(_) | ForgeError::RateLimited { .. })) => Err(error),
            // Some errors of an outage have no network text, for example a failed `glab auth status`.
            Err(error @ (ForgeError::Permanent(_) | ForgeError::Other(_))) => {
                match online(remote_host(&target.repo).as_deref()).await {
                    true => Err(error),
                    false => Err(ForgeError::Network(error.message().to_string())),
                }
            }
        };
        let mut memory = self.lock().await;
        // The filter and the router of this round use the new role.
        if let Ok(events) = &result
            && let Some(watch) = memory.store.watch(&target.key)
            && let Some(role) = assignment_role(&watch, events)
        {
            memory.store.switch_role(&target.key, role);
            target.role = role;
        }
        let (slug, key) = (target.slug.as_str(), target.key.as_str());
        let mut end = CheckEnd::default();
        // The reason and the error text.
        let mut watch_end = None;
        match result {
            Ok(events) => {
                end.active = !events.is_empty();
                memory.fails.remove(key);
                let chosen = memory.store.watch(key).map(|watch| watch.events).unwrap_or_default();
                let events = filter(target.role, &chosen, events);
                let routed = match events.is_empty() {
                    true => Vec::new(),
                    false => {
                        let (relocked, routed) = self.route(memory, &target, events).await;
                        memory = relocked;
                        routed
                    }
                };
                memory.store.prune_items(&target);
                if is_worktree_key(key) {
                    memory.store.write_status(&target);
                }
                if memory.store.end_prs(&target, &routed) {
                    memory.forget(key);
                }
            }
            Err(ForgeError::Network(text)) => {
                self.log(slug, key, &format!("network error: {}", first_line(&text)));
                end.network = true;
            }
            Err(ForgeError::RateLimited { text, .. }) => {
                self.log(slug, key, first_line(&text));
                end.network = true;
            }
            Err(ForgeError::Permanent(text)) => {
                self.log(slug, key, &format!("error: {}", first_line(&text)));
                watch_end = Some(("permanent error", text));
            }
            Err(ForgeError::Other(text)) => {
                let fails = memory.fails.get(key).copied().unwrap_or(0) + 1;
                memory.fails.insert(key.to_string(), fails);
                self.log(slug, key, &format!("error {fails} of 5: {}", first_line(&text)));
                watch_end = (fails >= 5).then_some(("5 errors in a row", text));
            }
        }
        if let Some((reason, text)) = watch_end {
            if let Some(current) = memory.store.watch(key) {
                memory.store.remove_watch(&current, reason, Some(&text));
            }
            memory.forget(key);
        }
        if memory.store.watch(key).is_some() {
            let rounds = memory.rounds.get(key).copied().unwrap_or(0) + 1;
            memory.rounds.insert(key.to_string(), rounds);
        }
        drop(memory);
        self.changed.notify_waiters();
        end
    }

    /// Fetches the PR head of a push from elsewhere, so that the agent has its commits. It runs
    /// with no lock, because a fetch can take minutes.
    async fn mark_pushes(&self, kind: ForgeKind, target: &Target, mut events: Vec<Event>) -> Vec<Event> {
        for event in &mut events {
            let (EventKind::Pushed, Some(number), Some(Some(head))) =
                (event.kind, event.number, event.new_head.clone())
            else {
                continue;
            };
            if block_in_place(|| contains_head(&target.repo, &event.branch, &head)) {
                event.local = Some(true);
                continue;
            }
            if let Err(FetchError::Network(text) | FetchError::Other(text)) =
                fetch_head(&target.repo, &kind.head_ref(number), FETCH_TIMEOUT).await
            {
                self.log(&target.slug, &target.key, &format!("fetch of PR {number}: {text}"));
                continue;
            }
            match target.role {
                Role::Theirs | Role::Bot => {
                    let old_head = event.old_head.clone().flatten();
                    let result =
                        block_in_place(|| follow_head(&target.repo, &event.branch, old_head.as_deref(), &head));
                    let line = match result {
                        Ok(true) => format!("review branch {} moved to {head}", event.branch),
                        Ok(false) => continue,
                        Err(blocked) => format!("review branch stays: {}", blocked.text(&event.branch)),
                    };
                    self.log(&target.slug, &target.key, &line);
                }
                Role::Hub | Role::Mine => {}
            }
        }
        events
    }

    /// The router runs before the event lines, so that the first event line of a row with an agent
    /// start has its route. A row with an ask has no route. The lock is free during the agent
    /// starts, because a start takes seconds. With a live hub in auto mode, the events of a watch
    /// go through the custom routes, and the hub gets their asks. With no live hub, each match of
    /// a watch is an ask for the next hub session.
    async fn route<'a>(
        self: &'a Arc<Self>,
        memory: MutexGuard<'a, Memory>,
        target: &Target,
        events: Vec<Event>,
    ) -> (MutexGuard<'a, Memory>, Vec<RowEvent>) {
        let now = now_seconds();
        let mut routed = memory.store.assign(target, events, now);
        let recipient = memory.store.recipient(target, &routed);
        let first_role = memory
            .store
            .watch(&target.key)
            .map_or(target.role, |watch| watch.first_role);
        let hub_watch = memory.store.watch(&target.slug);
        let hub_mode = hub_watch.as_ref().map_or(HubMode::Auto, |hub| hub.hub_mode);
        let watch_target = recipient.as_ref().is_some_and(|(key, _)| *key != target.slug);
        let queue_routes = watch_target && hub_watch.is_none();
        // A route agent starts from the repo of the hub: in the linked worktree of a watch, the
        // start stacks the new branch on the branch of the watch.
        let hub_repo = hub_watch.filter(|hub| hub.role == Role::Hub).map(|hub| hub.repo);
        let watch_routes = (watch_target && hub_repo.is_some() && hub_mode == HubMode::Auto) || queue_routes;
        let hub = match &recipient {
            Some((key, events)) if *key == target.slug => {
                let config = block_in_place(|| memory.store.config.get(&target.repo));
                let read = router::read_facts(&config.theirs_pr_files(&target.slug), events);
                let facts = Facts {
                    worktree: match target.role {
                        Role::Hub => false,
                        Role::Mine | Role::Theirs | Role::Bot => true,
                    },
                    hub_mode,
                    routes: config.routes.clone(),
                    bots: config.bots.clone(),
                    started: memory.store.started_routes(&target.slug),
                    ..read
                };
                let decisions = router::decide(events, &facts);
                Some((decisions, config))
            }
            Some((_, events)) if watch_routes => {
                let config = block_in_place(|| memory.store.config.get(&target.repo));
                let matched: Vec<RowEvent> = events
                    .iter()
                    .filter(|routed| {
                        routed.event.number.is_some() && router::match_route(&routed.event, &config.routes).is_some()
                    })
                    .cloned()
                    .collect();
                let facts = Facts {
                    hub_mode,
                    routes: config.routes.clone(),
                    started: memory.store.started_routes(&target.slug),
                    ..Facts::default()
                };
                Some((router::decide(&matched, &facts), config))
            }
            Some(_) | None => None,
        };
        let mut routes = match &hub {
            Some((decisions, config)) => event_routes(decisions, config),
            None => BTreeMap::new(),
        };
        // Each agent start can ask after a failed start.
        let route_starts: BTreeMap<u64, RouteStart> = hub
            .iter()
            .flat_map(|(decisions, _)| decisions)
            .filter_map(|decision| Some((decision.row, decision.action.route_start()?)))
            .collect();
        // The hub and a watch can route one MR at the same time. A pair counts as started before
        // the lock is free.
        let reserved: Vec<(String, u64)> = hub
            .iter()
            .flat_map(|(decisions, _)| decisions)
            .filter_map(|decision| match &decision.action {
                Action::StartRoute(start) => Some((start.route.clone(), start.number?)),
                Action::StartReview { .. }
                | Action::StartBump { .. }
                | Action::RetryJob { .. }
                | Action::ReportOnly { .. }
                | Action::Dismiss
                | Action::AskAgent => None,
            })
            .collect();
        for (route, number) in &reserved {
            memory.store.mark_started(&target.slug, route, *number);
        }
        let branches_of_ended_works = match route_starts.is_empty() {
            true => BTreeSet::new(),
            false => memory.store.branches_of_ended_works(&target.repo),
        };
        drop(memory);
        // It stays locked until the asks are saved, because an answer that waits for it reads them.
        let _refs = match route_starts.is_empty() {
            true => None,
            false => Some(self.lock_refs(&target.slug).await),
        };
        let (mut routing, lines) = match (&recipient, hub) {
            (Some(_), Some((decisions, config))) if queue_routes => {
                (router::execute::queue(&decisions, &config), Vec::new())
            }
            (Some((_, events)), Some((decisions, config))) => {
                let spawn_retry = |retry: Retry| {
                    let mut retries = self.retries.lock().expect("the retry lock is never poisoned");
                    while retries.try_join_next().is_some() {}
                    retries.spawn(router::retry::retry(self.clone(), target.clone(), retry));
                };
                let ctx = ExecuteContext {
                    repo: hub_repo.as_deref().unwrap_or(&target.repo),
                    key: &target.slug,
                    workspaces: self.workspaces.as_ref(),
                    config: &config,
                    dirs: &self.dirs,
                    branches_of_ended_works: &branches_of_ended_works,
                    spawn_retry: &spawn_retry,
                };
                execute(decisions, events, &ctx).await
            }
            (Some(_), None) | (None, _) => (Routing::default(), Vec::new()),
        };
        // An event of a watch that does not wake its agent is an Info row, which needs no cell.
        if let Some((_, events)) = recipient.filter(|_| watch_target) {
            for row in handled_rows(target.role, first_role, &events) {
                if !routing.handled.contains(&row) && !routing.asks.contains_key(&row) {
                    routing.handled.push(row);
                }
            }
        }
        // An ask and a skipped start have no agent.
        routes.retain(|row, _| routing.input.agent.contains(&(*row).into()));
        let memory = self.lock().await;
        let waiting_pids = self.integrations.waiting_pids();
        memory.store.log_events(target, &routed, &routes, &waiting_pids, now);
        router::narrow(&mut routed, &routing.handled);
        let hub_rows = match watch_routes {
            true => memory.store.ask_hub(&target.slug, &routed, &routing),
            false => {
                memory.store.add_ask_items(&target.slug, &routed, &routing.asks);
                routing.asks.keys().map(|row| (*row, *row)).collect()
            }
        };
        for (row, hub_row) in &hub_rows {
            memory
                .store
                .save_ask(&target.slug, *hub_row, &route_starts[row], &routing.asks[row]);
        }
        for routed in routed.iter().filter(|routed| routed.event.kind == EventKind::Scheduled) {
            if let Some(start) = route_starts
                .get(&routed.row)
                .filter(|_| !routing.asks.contains_key(&routed.row))
            {
                memory.store.drop_ask(&target.slug, routed.row, start);
            }
        }
        if watch_routes {
            // The hub agent answers the asks of a watch, so they do not wake the watch.
            let asked = std::mem::take(&mut routing.asks);
            routing.handled.extend(asked.into_keys());
        }
        for (route, number) in reserved.iter().filter(|pair| !routing.started.contains(pair)) {
            memory.store.unmark_started(&target.slug, route, *number);
        }
        memory.store.event_log(lines);
        memory.store.deliver(target, &routed, &routing);
        (memory, routed)
    }

    /// Each asked row has an item. A row with no item is resolved and loses its ask entry. The lock
    /// is free during the start, as in `route`.
    pub async fn answer(
        &self,
        key: &str,
        row: u64,
        action: Answer,
        note: &str,
        reset_local: bool,
    ) -> Result<Option<String>, String> {
        let no_ask = || format!("no pending ask for row {row}");
        let _refs = match action {
            Answer::Start => Some(self.lock_refs(key).await),
            Answer::Skip => None,
        };
        let (start, ask, repo, config) = {
            let memory = self.lock().await;
            let (start, ask) = memory.store.take_ask(key, row).ok_or_else(no_ask)?;
            if !memory.store.has_row(key, row) {
                return Err(no_ask());
            }
            let repo = memory
                .store
                .watch(key)
                .ok_or_else(|| format!("no watch for row {row}"))?
                .repo;
            let config = block_in_place(|| memory.store.config.get(&repo));
            (start, ask, repo, config)
        };
        match action {
            Answer::Skip => {
                self.lock().await.store.remove_ask_item(key, &start);
                Ok(None)
            }
            Answer::Start => {
                // A config error is no failed start: the ask stays, with no `start-failed` line.
                let launch = match new_start(&config, &start, note, reset_local) {
                    Ok(launch) => launch,
                    Err(cell) => {
                        let memory = self.lock().await;
                        memory.store.save_ask(key, row, &start, &ask);
                        return Err(cell);
                    }
                };
                match run_start(self.workspaces.as_ref(), &repo, &start.route, launch) {
                    Ok((cell, _)) => {
                        let stale = match start.route.as_str() {
                            "bump" => block_in_place(|| {
                                stale_agents(self.workspaces.as_ref(), &repo, &self.dirs, key, &start.branch)
                            }),
                            _ => Vec::new(),
                        };
                        let memory = self.lock().await;
                        memory.store.remove_ask_item(key, &start);
                        if !stale.is_empty() {
                            let input = ReportInput {
                                add: stale,
                                ..ReportInput::default()
                            };
                            memory.store.add_rows(key, key, &input);
                        }
                        Ok(Some(cell))
                    }
                    Err(error) => {
                        let cell = error_cell(error);
                        let line =
                            start_failed_line(now_seconds(), key, start.number, &start.route, &start.title, &cell);
                        let memory = self.lock().await;
                        memory.store.event_log(vec![LogLine::StartFailed(line)]);
                        memory.store.save_ask(key, row, &start, &ask);
                        Err(cell)
                    }
                }
            }
        }
    }

    async fn interrupted(&self, slug: &str) -> bool {
        self.stopping() || self.lock().await.is_poked(slug)
    }

    /// Returns true for a poke, a backoff reset, or a stop before the end of `step`.
    async fn interval_step(&self, wake: &Notify, slug: &str, step: Duration) -> bool {
        let woken = wake.notified();
        tokio::pin!(woken);
        let mut stop = self.stop.subscribe();
        // `woken` exists before the read of `pokes` and `resets`: a poke or a reset after the read
        // wakes it.
        let reset = self.lock().await.resets.contains(slug);
        if reset || self.interrupted(slug).await {
            return true;
        }
        tokio::select! {
            _ = tokio::time::sleep(step) => false,
            _ = woken => true,
            _ = stop.wait_for(|stopping| *stopping) => true,
        }
    }

    /// Only a worktree with a new key gets a git-spice call and the conflict test: an error of these
    /// calls is in the log one time for each key.
    pub async fn local_round(self: &Arc<Self>) {
        let (known, repos) = {
            let memory = self.lock().await;
            let known: HashMap<PathBuf, WorktreeState> = memory
                .store
                .worktrees()
                .into_iter()
                .map(|state| (state.path.clone(), state))
                .collect();
            (known, memory.store.repos())
        };
        let (changed, seen, heads) = block_in_place(|| self.scan_worktrees(&known, repos));
        let gone: Vec<&PathBuf> = known.keys().filter(|path| !seen.contains(*path)).collect();
        let moved = !changed.is_empty() || !gone.is_empty();
        if moved {
            // The git calls ran with no lock: other writers can have changed the state since then.
            let memory = self.lock().await;
            for read in changed {
                memory.store.update_worktree(&read.state.path.clone(), |current| {
                    current.set_local(read.state, read.trunk.as_deref());
                    current.set_merged(&read.merged);
                });
            }
        }
        let phased = self.phase_round().await;
        let ended = {
            let memory = self.lock().await;
            block_in_place(|| {
                let ended = memory.store.update_ends();
                // The removal comes last, so that a merge since the last round ends the work as `done`.
                memory.store.remove_worktrees(&gone);
                ended
            })
        };
        let conflicted = self.conflict_round(&heads).await;
        let started = self.start_linked(&mut *self.lock().await);
        if phased || moved || ended || conflicted || started {
            self.changed.notify_waiters();
        }
    }

    /// Counts the tasks and reads the commits with no lock, only for the active work. Drops the
    /// artifacts of missing files after their work ended. Returns true if a state changed.
    async fn phase_round(&self) -> bool {
        let (states, watches, reviews) = {
            let memory = self.lock().await;
            let states: Vec<(WorktreeState, Config)> = memory
                .store
                .worktrees()
                .into_iter()
                .map(|state| {
                    let config = block_in_place(|| memory.store.config.get(&state.repo));
                    (state, config)
                })
                .collect();
            let watches: Vec<Watch> = block_in_place(|| {
                let canonical = |mut watch: Watch| {
                    if let Ok(repo) = watch.repo.canonicalize() {
                        watch.repo = repo;
                    }
                    watch
                };
                let live = |watch: &Watch| memory.store.live_session(&watch.session);
                memory.store.watches().into_iter().filter(live).map(canonical).collect()
            });
            (states, watches, memory.store.reviews())
        };
        let now = now_seconds();
        let list_of =
            |config: &Config, state: &WorktreeState, work: &Work| config.phase_list(state.role, work.kind.as_deref());
        let mut measured = Vec::new();
        for (mut state, config) in states {
            state.ensure_work(now);
            let Some(work) = state.active_work() else {
                continue;
            };
            let folders = config.artifact_folders();
            let (tasks, has_commits) = block_in_place(|| {
                let dated = dated(&state.artifacts, &folders, file_time);
                let tasks = count_tasks(&state, work, &dated);
                let list = list_of(&config, &state, work);
                let facts = phase_facts(&state, work, &dated, &watches, &reviews, list, tasks.is_some());
                let has_commits = needs_commits(&facts) && {
                    let time = commit_time(&state, work, &dated);
                    self.commit_reads.has_commits_since(&state.path, &state.key, time)
                };
                (tasks, has_commits)
            });
            measured.push((state.path.clone(), work.id, config, folders, tasks, has_commits));
        }
        let memory = self.lock().await;
        let open_parents = block_in_place(|| memory.store.open_parents());
        let mut moved = false;
        for (path, measured_id, config, folders, tasks, has_commits) in measured {
            let Some(stored) = memory.store.worktree(&path) else {
                continue;
            };
            let mut state = stored.clone();
            state.ensure_work(now);
            let dated = block_in_place(|| dated(&state.artifacts, &folders, file_time));
            let active_id = state.active_work().map(|work| work.id);
            // A `kamaji work` between the two locks makes another work active.
            let (tasks, has_commits) = match active_id == Some(measured_id) {
                true => (tasks, has_commits),
                false => (None, false),
            };
            let mut progress = None;
            let mut open_ids = Vec::new();
            let phases: Vec<(Option<Phase>, bool)> = state
                .works
                .iter()
                .map(|work| {
                    let has_open_child = open_parents.contains(&state.repo, work);
                    if state.is_finished(work, has_open_child) {
                        return (Some(Phase::Done), false);
                    }
                    let list = list_of(&config, &state, work);
                    let on_commit = list.on_commit.clone().map(Phase::Workflow);
                    let facts = phase_facts(&state, work, &dated, &watches, &reviews, list, tasks.is_some());
                    let is_active = Some(work.id) == active_id;
                    let phase = match is_active {
                        true => phase(&facts, has_commits),
                        false => {
                            let waited = work.waits_for_child.then_some(Phase::Done);
                            older_phase(&facts, waited.or(work.phase.clone()))
                        }
                    };
                    let waits_for_child = phase == Some(Phase::Done) && has_open_child;
                    let phase = match waits_for_child {
                        true => phase_before_end(&state, work, &dated),
                        false => phase,
                    };
                    if is_active {
                        progress = tasks.filter(|_| phase.is_some() && phase == on_commit);
                    }
                    if phase != Some(Phase::Done) {
                        open_ids.push(work.id);
                    }
                    (phase, waits_for_child)
                })
                .collect();
            for (work, (phase, waits_for_child)) in state.works.iter_mut().zip(phases) {
                work.phase = phase;
                work.waits_for_child = waits_for_child;
            }
            // A work that only `ensure_work` started stays only with a phase.
            if stored.works.is_empty() && state.works.iter().all(|work| work.phase.is_none()) {
                state.works.clear();
            }
            state.artifacts.retain(|entry| {
                open_ids.contains(&entry.work) || block_in_place(|| file_time(&entry.target)).is_some()
            });
            state.progress = progress;
            if state != stored {
                memory.store.write_worktree(&state);
                moved = true;
            }
        }
        moved
    }

    fn scan_worktrees(
        &self,
        known: &HashMap<PathBuf, WorktreeState>,
        repos: Vec<PathBuf>,
    ) -> (Vec<LocalRead>, HashSet<PathBuf>, RepoHeads) {
        let mut seen = HashSet::new();
        let mut heads = RepoHeads::new();
        let mut changed = Vec::new();
        for repo in repos {
            // After a failed read, all branches would look deleted, and works would end.
            let Ok((worktrees, refs)) = self.repo_reads.read(&repo) else {
                seen.extend(
                    known
                        .values()
                        .filter(|state| state.repo == repo)
                        .map(|state| state.path.clone()),
                );
                continue;
            };
            let mut spice: Option<Vec<SpiceBranch>> = None;
            let mut kind: Option<Option<ForgeKind>> = None;
            let checkouts: Vec<String> = worktrees
                .iter()
                .filter_map(|worktree| worktree.branch.clone())
                .collect();
            for worktree in worktrees {
                seen.insert(worktree.path.clone());
                let old = known.get(&worktree.path);
                let stack_branches = stack_branches(old, worktree.branch.as_deref(), refs.trunk.as_deref(), &checkouts);
                let merged_branches = old.map_or(&[][..], |state| &state.merged_branches);
                let key = worktree_key(&worktree, &refs, &stack_branches, merged_branches);
                if old.is_some_and(|state| state.key == key) {
                    continue;
                }
                let kind = *kind.get_or_insert_with(|| self.forges.kind(&repo).ok());
                let branches = match (&refs.spice, stack_branches.is_empty()) {
                    (Some(_), false) => {
                        let all = spice.get_or_insert_with(|| {
                            let project = project_of_repo(&repo);
                            let pr_of_url = |url: &str| kind?.pr_of_url(url, project.as_deref()?);
                            spice_log(&worktree.path, &pr_of_url).unwrap_or_else(|text| {
                                self.log("", "", &format!("{}: {}", repo.display(), first_line(&text)));
                                Vec::new()
                            })
                        });
                        stack_trees(all, &stack_branches)
                    }
                    (Some(_), true) | (None, _) => Vec::new(),
                };
                let works = old.map_or(&[][..], |state| &state.works);
                let (local_branches, deleted_branches): (Vec<String>, Vec<String>) = works
                    .iter()
                    .flat_map(|work| work.branches.iter().cloned())
                    .partition(|branch| refs.heads.contains_key(branch));
                let mut state = WorktreeState::new(worktree.path, repo.clone(), worktree.branch, key, &branches);
                state.forge = kind.unwrap_or_default();
                state.ended_branches = old.map(|old| old.ended_branches.clone()).unwrap_or_default();
                state.deleted_branches = deleted_branches;
                // A new branch goes to a work only after this read.
                let candidates: BTreeSet<String> = local_branches.into_iter().chain(state.own_branches()).collect();
                let merged = candidates
                    .into_iter()
                    .filter(|branch| Some(branch) != refs.trunk.as_ref())
                    .filter_map(|branch| {
                        let time = merged_commit_time(&state.path, &branch)?;
                        Some((branch, time))
                    })
                    .collect();
                if let Some(trunk) = &refs.trunk {
                    for test in conflict_tests(state.branch.as_deref(), trunk, &branches, &state.ended_branches) {
                        match conflict(&state.path, &format!("origin/{trunk}"), test.base.as_deref(), &test.tip) {
                            Ok(files) if files.is_empty() => {}
                            Ok(files) => {
                                state.conflict.extend(files);
                                state.conflict_tips.push(test.tip);
                            }
                            Err(text) => self.log("", "", &format!("{}: {}", state.path.display(), first_line(&text))),
                        }
                    }
                    state.conflict.sort();
                    state.conflict.dedup();
                }
                changed.push(LocalRead {
                    state,
                    trunk: refs.trunk.clone(),
                    merged,
                });
            }
            heads.insert(repo, refs.heads);
        }
        (changed, seen, heads)
    }

    async fn is_managed(&self, repo: &Path) -> bool {
        self.lock().await.store.repos().iter().any(|known| known == repo)
    }

    async fn interval_after_round(&self, slug: &str) -> Duration {
        let memory = self.lock().await;
        if let Some(interval) = self.test_interval {
            return interval;
        }
        let quiet_rounds = memory.quiet_rounds.get(slug).copied().unwrap_or(0);
        let cap = memory
            .store
            .live_watches(slug)
            .iter()
            .map(|watch| Duration::from_secs(watch.max_interval_seconds))
            .min();
        match cap {
            Some(cap) => backoff(BASE_INTERVAL, cap, quiet_rounds),
            None => IDLE_INTERVAL,
        }
    }

    /// Returns false if the loop must stop.
    pub async fn wait_network(&self, repo: &Path, host: Option<&str>) -> bool {
        while !online(host).await {
            self.sleep_or_stop(10).await;
            if self.stopping() || !self.is_managed(repo).await {
                return false;
            }
        }
        true
    }

    async fn send_to_hub(
        self: &Arc<Self>,
        memory: MutexGuard<'_, Memory>,
        slug: &str,
        repo: &Path,
        events: Vec<Event>,
    ) {
        let (memory, _) = self.route(memory, &hub_target(slug, repo), events).await;
        drop(memory);
        self.changed.notify_waiters();
    }

    /// A caller with the state lock can deadlock.
    async fn lock_refs(&self, slug: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let lock = {
            let mut locks = self.ref_locks.lock().expect("the ref lock is never poisoned");
            locks.entry(slug.to_string()).or_default().clone()
        };
        lock.lock_owned().await
    }

    /// Returns true if the trunk branch moved.
    async fn update_trunk(self: &Arc<Self>, slug: &str, repo: &Path, trunk: &str) -> Result<bool, FetchError> {
        let _refs = self.lock_refs(slug).await;
        fetch(repo, "origin", trunk, FETCH_TIMEOUT).await?;
        Ok(self.pull(slug, repo, trunk).await)
    }

    /// One pending item while the fast-forward is blocked: an unchanged reason sends no new event.
    /// Returns true if the trunk branch moved.
    async fn pull(self: &Arc<Self>, slug: &str, repo: &Path, trunk: &str) -> bool {
        let (main, branch) = (repo.to_path_buf(), trunk.to_string());
        let result = match tokio::task::spawn_blocking(move || fast_forward(&main, &branch)).await {
            Ok(result) => result,
            Err(error) => {
                self.log(slug, "", &format!("fast-forward of {trunk}: {error}"));
                return false;
            }
        };
        let item = format!("pull:{trunk}");
        let memory = self.lock().await;
        let moved = match result {
            Ok(moved) => {
                if moved {
                    self.log(slug, "", &format!("fast-forward: {trunk}"));
                }
                memory.store.remove_item(slug, &item);
                moved
            }
            Err(blocked) => {
                let text = blocked.text(trunk);
                let pending = memory.store.pending_item(slug, &item).and_then(|pending| pending.event);
                if pending.is_some_and(|event| event.detail == text) {
                    return false;
                }
                self.log(slug, "", &format!("pull blocked: {text}"));
                let event = Event {
                    item: Some(item),
                    ..Event::new(EventKind::PullBlocked, None, None, "", "", &text, trunk)
                };
                self.send_to_hub(memory, slug, repo, vec![event]).await;
                return false;
            }
        };
        drop(memory);
        self.changed.notify_waiters();
        moved
    }

    /// The targets of one forge round, and the review PRs that the hub check skips.
    async fn round_targets(&self, repo: &Path, slug: &str) -> (Vec<Target>, Vec<u64>) {
        let memory = self.lock().await;
        let worktrees: Vec<WorktreeState> = memory.store.worktrees_of(repo).collect();
        let own: Vec<OwnPr> = memory.store.forge_field(slug, "own_prs").unwrap_or_default();
        let watches = memory.store.live_watches(slug);
        let all_reviews = memory.store.reviews();
        let (kept, gone): (Vec<ReviewLink>, Vec<ReviewLink>) =
            all_reviews.into_iter().partition(|link| link.worktree.is_dir());
        if !gone.is_empty() {
            memory.store.write_reviews(kept.clone());
        }
        let reviews: Vec<ReviewLink> = kept
            .into_iter()
            .filter(|link| worktrees.iter().any(|state| state.path == link.worktree))
            .collect();
        let key_of = |path: &Path| author_key(slug, path);
        let targets = targets(repo, slug, &worktrees, &own, &reviews, &watches, &key_of);
        let mut skip = Vec::new();
        for target in targets.iter().filter(|target| is_review_key(&target.key)) {
            skip.extend(&target.prs);
            if memory.store.live_agent(&target.key) {
                memory.store.move_items(slug, &target.key, target.prs.first().copied());
            }
        }
        memory.store.prune_status(repo, &targets);
        (targets, skip)
    }

    async fn lookups(&self, forge: &dyn Forge, repo: &Path, slug: &str, trunk: Option<&str>) {
        let (states, reviews) = {
            let memory = self.lock().await;
            let states: Vec<WorktreeState> = memory.store.worktrees_of(repo).collect();
            (states, memory.store.reviews())
        };
        for state in &states {
            let Some(branch) = lookup_branch(state, trunk, &reviews) else {
                continue;
            };
            let result = forge.lookup(state.path.clone(), branch.to_string()).await;
            let memory = self.lock().await;
            let number = match result {
                Ok(number) => number,
                Err(error) => {
                    self.log(
                        slug,
                        "",
                        &format!("lookup of {branch}: {}", first_line(error.message())),
                    );
                    continue;
                }
            };
            if let Some(mut current) = memory.store.worktree(&state.path) {
                current.lookup_branch = Some(branch.to_string());
                memory.store.write_worktree(&current);
            }
            if let Some(number) = number {
                memory.store.add_review(ReviewLink {
                    worktree: state.path.clone(),
                    number,
                });
            }
        }
    }

    /// The cache has the summary of the round. A failed summary fetch fails each check of the
    /// round.
    async fn round_cache(self: &Arc<Self>, repo: &Path, slug: &str, work: Option<&RoundWork>, dir: PathBuf) -> PrCache {
        let full = {
            let memory = self.lock().await;
            memory.round_index.get(slug).copied().unwrap_or(0) % 5 == 0
        };
        let details = self.dirs.details.clone();
        let Some(RoundWork { forge, targets, .. }) = work.filter(|work| !work.targets.is_empty()) else {
            return PrCache::with_summary(dir, Ok(Summary::default()), full, details);
        };
        let hub = targets.iter().any(|target| target.role == Role::Hub);
        let mut prs: Vec<u64> = targets.iter().flat_map(|target| target.prs.iter().copied()).collect();
        prs.sort_unstable();
        prs.dedup();
        let args = SummaryArgs {
            repo: repo.to_path_buf(),
            prs: prs.clone(),
            hub,
        };
        let summary = forge.summary(args).await;
        if let Ok(summary) = &summary {
            block_in_place(|| summary.prune_details(&details, &prs));
        }
        PrCache::with_summary(dir, summary, full, details)
    }

    /// The first notice of the slug gives the log line and the `notice` event, until the daemon
    /// restarts.
    async fn notice_once(self: &Arc<Self>, slug: &str, repo: &Path, text: &str) {
        if !self.lock().await.noticed.insert(slug.to_string()) {
            return;
        }
        self.log(slug, "", &format!("notice: {text}"));
        // With no item: nothing closes it.
        let event = Event::new(EventKind::Notice, None, None, "", "", text, "");
        self.send_to_hub(self.lock().await, slug, repo, vec![event]).await;
    }

    /// `work` is None for a repo with no supported forge.
    async fn forge_round(self: &Arc<Self>, repo: &Path, slug: &str, work: Option<RoundWork>) -> CheckEnd {
        let round = self.dirs.rounds().join(format!("{slug}-{}", now_seconds()));
        let _ = std::fs::create_dir_all(&round);
        let cache = Arc::new(self.round_cache(repo, slug, work.as_ref(), round.clone()).await);
        let mut checks = tokio::task::JoinSet::new();
        let mut target_prs = Vec::new();
        if let Some(RoundWork { forge, targets, skip }) = work {
            target_prs.extend(targets.iter().map(|target| (target.key.clone(), target.prs.clone())));
            for target in targets {
                let (daemon, forge, skip, cache) = (self.clone(), forge.clone(), skip.clone(), cache.clone());
                checks.spawn(async move { daemon.check(forge, target, skip, cache).await });
            }
        }
        let mut end = CheckEnd::default();
        while let Some(result) = checks.join_next().await {
            match result {
                Ok(check) => {
                    end.network |= check.network;
                    end.active |= check.active;
                }
                Err(error) => self.log(slug, "", &format!("check task: {error}")),
            }
        }
        let _ = std::fs::remove_dir_all(&round);
        if let Some(text) = cache.notice() {
            self.notice_once(slug, repo, &text).await;
        }
        let mut memory = self.lock().await;
        let round_index = memory.round_index.entry(slug.to_string()).or_default();
        // A failed round writes no detail file. Thus the next round is full.
        *round_index = match cache.summary() {
            Ok(_) => *round_index + 1,
            Err(_) => 0,
        };
        memory.last_round.insert(slug.to_string(), now_seconds());
        self.log(slug, "", &format!("round done: {} target(s)", target_prs.len()));
        target_prs.retain(|(key, _)| memory.store.live_agent(key));
        drop(memory);
        let agent_prs = target_prs.into_iter().flat_map(|(_, prs)| prs).collect();
        self.follow_prs(repo, slug, &cache, &agent_prs).await;
        end
    }
}

impl Daemon {
    /// The realtime events of the PRs of the round. A failed summary keeps those of the last round.
    /// `agent_prs` are the PRs with a live agent.
    async fn follow_prs(&self, repo: &Path, slug: &str, cache: &PrCache, agent_prs: &HashSet<u64>) {
        let Ok(summary) = cache.summary() else {
            return;
        };
        let streamed = match summary {
            Summary::Github(summary) => summary
                .open_prs()
                .map(|(number, url)| WatchedPr {
                    url: url.to_string(),
                    has_agent: agent_prs.contains(&number),
                })
                .collect(),
            Summary::Gitlab(_) | Summary::Empty => Vec::new(),
        };
        self.streams.update(slug, streamed);
        if let Some(host) = remote_host(repo) {
            self.cables.update(repo, &host, slug, summary).await;
        }
    }
}

async fn forward_pokes(daemon: Arc<Daemon>, mut slugs: tokio::sync::mpsc::UnboundedReceiver<String>) {
    while let Some(slug) = slugs.recv().await {
        daemon.lock().await.poke(&slug, &slug);
    }
}

/// When the rate limit slows the rounds, an event waits for the next round of the interval.
async fn forward_stream_pokes(daemon: Arc<Daemon>, mut slugs: tokio::sync::mpsc::UnboundedReceiver<String>) {
    while let Some(slug) = slugs.recv().await {
        if daemon.forges.github_throttle() == Throttle::None {
            daemon.lock().await.poke(&slug, &slug);
        }
    }
}

struct RoundWork {
    forge: Arc<dyn Forge>,
    targets: Vec<Target>,
    /// The review PRs that the hub check skips.
    skip: Vec<u64>,
}

fn hub_target(slug: &str, repo: &Path) -> Target {
    Target {
        key: slug.to_string(),
        slug: slug.to_string(),
        role: Role::Hub,
        repo: repo.to_path_buf(),
        prs: Vec::new(),
    }
}

async fn managed_loop(daemon: Arc<Daemon>, repo: PathBuf, slug: String, wake: Arc<Notify>) {
    daemon.log(&slug, "", &format!("managed loop start: {}", repo.display()));
    let host = remote_host(&repo);
    let mut no_trunk_logged = false;
    let mut logged_error = None;
    loop {
        if daemon.stopping() || !daemon.is_managed(&repo).await {
            break;
        }
        let trunk = block_in_place(|| shared_refs(&repo)).trunk;
        // A fetch can need an unlock of the SSH agent, which a repo with no agent must not ask for.
        let has_agent = !daemon.lock().await.store.live_watches(&slug).is_empty();
        let mut moved = false;
        match trunk.clone() {
            None if no_trunk_logged => {}
            None => {
                daemon.log(&slug, "", "no trunk: origin/HEAD is not set");
                no_trunk_logged = true;
            }
            Some(trunk) if has_agent => {
                no_trunk_logged = false;
                match daemon.update_trunk(&slug, &repo, &trunk).await {
                    Ok(has_moved) => moved = has_moved,
                    Err(FetchError::Network(text)) if !online(host.as_deref()).await => {
                        daemon.log(&slug, "", &format!("network down: {}", first_line(&text)));
                        match daemon.wait_network(&repo, host.as_deref()).await {
                            true => continue,
                            false => break,
                        }
                    }
                    Err(FetchError::Network(text) | FetchError::Other(text)) => {
                        daemon.log(&slug, "", first_line(&text));
                    }
                }
            }
            Some(_) => no_trunk_logged = false,
        }
        let forge = daemon.forges.of(&repo);
        let error = forge.as_ref().err().cloned();
        if error != logged_error {
            if let Some(error) = &error {
                daemon.log(&slug, "", &format!("{error}: git only"));
            }
            logged_error = error;
        }
        // A later poke can be about a change that this round does not see, so it starts one more
        // round.
        daemon.lock().await.pokes.retain(|_, poked| *poked != slug);
        let work = match forge.clone() {
            Ok(forge) => {
                daemon.lookups(&*forge, &repo, &slug, trunk.as_deref()).await;
                let (targets, skip) = daemon.round_targets(&repo, &slug).await;
                Some(RoundWork { forge, targets, skip })
            }
            Err(_) => None,
        };
        let mut round = daemon.forge_round(&repo, &slug, work).await;
        round.active |= moved;
        if daemon.stopping() {
            break;
        }
        daemon.lock().await.count_round(&slug, &round);
        // A network error with the network up, as for HTTP 502, gets the normal interval.
        if round.network && !online(host.as_deref()).await {
            match daemon.wait_network(&repo, host.as_deref()).await {
                true => continue,
                false => break,
            }
        }
        let round_end = Instant::now();
        // A wake-up with no poke and no stop is a reset of the backoff: the interval continues with
        // the new interval.
        let end = loop {
            daemon.lock().await.resets.remove(&slug);
            let throttle = forge.as_ref().map_or(Throttle::None, |forge| forge.throttle());
            let interval = daemon.interval_after_round(&slug).await;
            let left = wait_left(interval, round_end.elapsed(), throttle, now_seconds());
            daemon
                .lock()
                .await
                .next_round
                .insert(slug.clone(), now_seconds() + left.as_secs() as i64);
            let sleep = |step| {
                let (daemon, wake, slug) = (daemon.clone(), wake.clone(), slug.clone());
                async move { daemon.interval_step(&wake, &slug, step).await }
            };
            let end = elapse(left, INTERVAL_STEP, now_seconds, sleep, full_wake()).await;
            if end == IntervalEnd::Interrupted && !daemon.interrupted(&slug).await {
                continue;
            }
            break end;
        };
        if end == IntervalEnd::Asleep && !daemon.wait_network(&repo, host.as_deref()).await {
            break;
        }
    }
    daemon.cables.remove(&slug);
    daemon.streams.remove(&slug);
    let mut memory = daemon.lock().await;
    memory.last_round.remove(&slug);
    memory.next_round.remove(&slug);
    memory.quiet_rounds.remove(&slug);
    memory.resets.remove(&slug);
    daemon.log(&slug, "", &format!("managed loop stop: {}", repo.display()));
}

fn inode(path: &std::path::Path) -> Option<u64> {
    std::fs::metadata(path).ok().map(|meta| meta.ino())
}

fn inherited_fd(name: &str) -> Option<RawFd> {
    let fd = std::env::var(name).ok()?.parse().ok()?;
    // SAFETY: no other thread reads or writes the environment: the runtime runs no task but this
    // one yet.
    unsafe { std::env::remove_var(name) };
    // SAFETY: fcntl reads no memory, and it fails on a descriptor that is not open.
    match unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } {
        -1 => None,
        _ => Some(fd),
    }
}

/// A `flock` goes away with the process, also after `kill -9`.
/// None: a different daemon holds the lock.
fn take_lock(dirs: &StateDirs) -> std::io::Result<Option<std::fs::File>> {
    if let Some(fd) = inherited_fd(LOCK_FD) {
        // SAFETY: the image before the exec left this descriptor open for this image.
        return Ok(Some(unsafe { std::fs::File::from_raw_fd(fd) }));
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dirs.lock())?;
    // SAFETY: flock on an open descriptor.
    match unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } {
        0 => Ok(Some(file)),
        _ => Ok(None),
    }
}

fn listen(dirs: &StateDirs) -> std::io::Result<std::os::unix::net::UnixListener> {
    if let Some(fd) = inherited_fd(SOCKET_FD) {
        // SAFETY: the image before the exec left this listener open for this image.
        return Ok(unsafe { std::os::unix::net::UnixListener::from_raw_fd(fd) });
    }
    // With the lock held, a socket file is from a daemon that died.
    let _ = std::fs::remove_file(dirs.socket());
    std::os::unix::net::UnixListener::bind(dirs.socket())
}

fn keep_open(fd: RawFd) -> std::io::Result<()> {
    // SAFETY: fcntl reads no memory, and it fails on a descriptor that is not open.
    match unsafe { libc::fcntl(fd, libc::F_SETFD, 0) } {
        -1 => Err(std::io::Error::last_os_error()),
        _ => Ok(()),
    }
}

enum End {
    Stop,
    Restart,
}

pub async fn main() -> i32 {
    let _ = std::env::set_current_dir("/");
    let dirs = StateDirs::from_env();
    let store = Store::new(dirs.clone());
    if let Err(error) = std::fs::create_dir_all(&dirs.kamaji) {
        eprintln!("kamaji: {}: {error}", dirs.kamaji.display());
        return 1;
    }
    // The output goes to the log before the lock, so that the log has the errors from here on.
    let log = std::fs::OpenOptions::new().create(true).append(true).open(dirs.log());
    if let Err(error) = log.and_then(|log| redirect_output(&log)) {
        eprintln!("kamaji: {}: {error}", dirs.log().display());
        return 1;
    }
    let lock = match take_lock(&dirs) {
        Ok(Some(lock)) => lock,
        Ok(None) => return 0,
        Err(error) => {
            eprintln!("kamaji: {}: {error}", dirs.lock().display());
            return 1;
        }
    };
    // The folders come after the reset, so that a new state folder gets no reset.
    store.reset_on_format_change();
    if let Err(error) = store.ensure_dirs() {
        eprintln!("kamaji: {}: {error}", dirs.kamaji.display());
        return 1;
    }
    store.add_work_ids();
    store.trim_log();
    let _ = std::fs::remove_dir_all(dirs.rounds());
    let listener = match listen(&dirs) {
        Ok(listener) => listener,
        Err(error) => {
            store.log("", "", &format!("no socket: {error}"));
            return 1;
        }
    };
    let pid = std::process::id();
    let _ = std::fs::write(dirs.pid(), format!("{pid}\n"));
    store.log("", "", &format!("daemon start {pid}"));
    let (cables, pokes) = Cables::new(dirs.clone());
    let (streams, stream_pokes) = Streams::new(dirs.clone());
    let forges = Forges::new(&dirs);
    let daemon = Arc::new(Daemon::new(store, forges, workspaces_of(), cables, streams));
    tokio::spawn(forward_pokes(daemon.clone(), pokes));
    tokio::spawn(forward_stream_pokes(daemon.clone(), stream_pokes));
    let submits = daemon.lock().await.store.submits();
    for (id, submit) in submits {
        daemon.start_submit(id, submit);
    }
    let socket_fd = listener.as_raw_fd();
    let _ = listener.set_nonblocking(true);
    let listener = tokio::net::UnixListener::from_std(listener).expect("a listener in the runtime");
    tokio::spawn(crate::server::serve(daemon.clone(), listener));
    let end = run(&daemon).await;
    daemon.begin_stop();
    daemon.streams.stop().await;
    let tasks: Vec<JoinHandle<()>> = daemon
        .lock()
        .await
        .managed
        .drain()
        .map(|(_, task)| task.handle)
        .collect();
    for task in tasks {
        let _ = task.await;
    }
    let mut retries = std::mem::take(&mut *daemon.retries.lock().expect("the retry lock is never poisoned"));
    while retries.join_next().await.is_some() {}
    let starts = &daemon.scheduled_starts;
    let mut starts = std::mem::take(&mut *starts.lock().expect("the schedule lock is never poisoned"));
    while starts.join_next().await.is_some() {}
    let _deliveries = daemon.delivering.write().await;
    // The state folder has the requests: the next daemon continues them.
    let mut submits = std::mem::take(&mut *daemon.submits.lock().expect("the submit lock is never poisoned"));
    submits.shutdown().await;
    match end {
        End::Restart => {
            let _memory = daemon.lock().await;
            let exe = std::env::current_exe().unwrap_or_default();
            if let Err(error) = keep_open(lock.as_raw_fd()).and_then(|()| keep_open(socket_fd)) {
                daemon.log("", "", &format!("restart failed: {error}"));
                return 1;
            }
            let error = std::os::unix::process::CommandExt::exec(
                std::process::Command::new(&exe)
                    .arg("daemon")
                    .env(LOCK_FD, lock.as_raw_fd().to_string())
                    .env(SOCKET_FD, socket_fd.to_string()),
            );
            daemon.log("", "", &format!("restart failed: {}: {error}", exe.display()));
            1
        }
        End::Stop => {
            let _memory = daemon.lock().await;
            let pid_file = std::fs::read_to_string(dirs.pid()).unwrap_or_default();
            if pid_file.trim() == pid.to_string() {
                let _ = std::fs::remove_file(dirs.pid());
            }
            daemon.log("", "", &format!("daemon stop {pid}"));
            0
        }
    }
}

async fn run(daemon: &Arc<Daemon>) -> End {
    use tokio::signal::unix::{SignalKind, signal};
    let (Ok(mut terminate), Ok(mut interrupt)) = (signal(SignalKind::terminate()), signal(SignalKind::interrupt()))
    else {
        daemon.log("", "", "no signal handlers");
        return End::Stop;
    };
    let exe = std::env::current_exe().unwrap_or_default();
    let start = inode(&exe);
    let mut seen = start;
    let mut idle_since = now_seconds();
    let mut pruned_at = 0;
    {
        let memory = daemon.lock().await;
        for watch in memory.store.watches() {
            if let Some(repo) = block_in_place(|| repo_of(&watch.repo)) {
                memory.store.add_repo(&repo);
            }
        }
    }
    loop {
        // An install renames a new file over the binary: a new inode that stays for one tick is a
        // complete update.
        let current = inode(&exe);
        if current.is_some() && current != start && current == seen {
            daemon.log("", "", "restart: waiting for the repo loops");
            return End::Restart;
        }
        seen = current;
        let now = now_seconds();
        let mut memory = daemon.lock().await;
        if now - pruned_at >= 3600 {
            memory.store.prune(now);
            pruned_at = now;
        }
        let mut ended = memory.store.end_sessions(now, daemon.grace_seconds as i64);
        ended.extend(memory.store.end_gone_worktrees());
        for key in &ended {
            memory.forget(key);
        }
        block_in_place(|| memory.store.refresh_folder_works(now));
        memory.store.sweep();
        for repo in memory.store.drop_gone_repos() {
            daemon.log("", "", &format!("repo gone: {}", repo.display()));
        }
        // A live session in a managed worktree can get a watch from the start rule.
        let linked = memory
            .store
            .sessions()
            .iter()
            .any(|(_, session)| session.worktree.is_some() && session.harness_gone_at.is_none());
        let submitting = !memory.store.submits().is_empty();
        let connected = daemon.followers.load(Ordering::SeqCst) > 0 || !daemon.integrations.harness_pids().is_empty();
        if linked || submitting || connected || !memory.store.watches().is_empty() {
            idle_since = now;
        } else if now - idle_since >= daemon.idle_seconds as i64 {
            daemon.log("", "", "idle stop");
            return End::Stop;
        }
        for repo in memory.store.repos() {
            daemon.ensure_managed(&mut memory, &repo);
        }
        drop(memory);
        daemon.start_due_routes();
        daemon.local_round().await;
        // The tests count local rounds to know that an action had its effect.
        #[cfg(feature = "test-support")]
        daemon.log("", "", "local round end");
        daemon.changed.notify_waiters();
        tokio::select! {
            _ = tokio::time::sleep(daemon.tick) => {}
            _ = terminate.recv() => return End::Stop,
            _ = interrupt.recv() => return End::Stop,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch::Scratch;

    #[test]
    fn inherited_fd_closes_on_the_next_exec() {
        let file = std::fs::File::open("/dev/null").unwrap();
        keep_open(file.as_raw_fd()).unwrap();
        // SAFETY: no other test reads this variable.
        unsafe { std::env::set_var("KAMAJI_TEST_INHERITED_FD", file.as_raw_fd().to_string()) };

        let fd = inherited_fd("KAMAJI_TEST_INHERITED_FD").unwrap();

        // SAFETY: fcntl on an open descriptor.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        assert_eq!(flags & libc::FD_CLOEXEC, libc::FD_CLOEXEC);
    }

    /// A daemon with a managed loop task of the slug `app`, and the wake-up of that task.
    fn interval_daemon(name: &str) -> (Scratch, Arc<Daemon>, Arc<Notify>) {
        let base = Scratch::new("interval", name);
        let fake = base.join("fake");
        std::fs::create_dir_all(&fake).unwrap();
        let dirs = StateDirs::from_base(&base);
        let forge = crate::forge::fake::FakeForge {
            dir: fake.clone(),
            forge_dir: dirs.forge.clone(),
        };
        let workspaces = crate::workspaces::FakeWorkspaces { dir: fake };
        let (cables, _) = Cables::new(dirs.clone());
        let (streams, _) = Streams::new(dirs.clone());
        let daemon = Arc::new(Daemon::new(
            Store::new(dirs.clone()),
            Forges::with_fake(forge, &dirs),
            Box::new(workspaces),
            cables,
            streams,
        ));
        let wake = Arc::new(Notify::new());
        let task = ManagedTask {
            handle: tokio::spawn(async {}),
            wake: wake.clone(),
            slug: "app".to_string(),
        };
        daemon.memory.try_lock().unwrap().managed.insert(base.join("app"), task);
        (base, daemon, wake)
    }

    #[tokio::test]
    async fn a_poke_that_a_round_answers_leaves_no_wake_up_for_the_next_interval_step() {
        let (_scratch, daemon, wake) = interval_daemon("answered");
        daemon.lock().await.poke("app-review-5", "app");
        daemon.lock().await.pokes.clear();

        let woken = daemon.interval_step(&wake, "app", Duration::from_millis(50)).await;

        assert!(
            !woken,
            "the interval step ends early: a wake-up of an answered poke is left"
        );
    }

    #[tokio::test]
    async fn a_poke_during_an_interval_step_ends_it() {
        let (_scratch, daemon, wake) = interval_daemon("during");
        let stepping = {
            let daemon = daemon.clone();
            tokio::spawn(async move { daemon.interval_step(&wake, "app", Duration::from_secs(10)).await })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;

        daemon.lock().await.poke("app-review-5", "app");

        let woken = tokio::time::timeout(Duration::from_secs(2), stepping).await;
        assert!(woken.is_ok_and(|woken| woken.unwrap()));
    }

    #[test]
    fn backoff_doubles_after_each_quiet_round_up_to_the_cap() {
        let (base, cap) = (Duration::from_secs(120), Duration::from_secs(600));

        let intervals: Vec<u64> = (0..5).map(|quiet| backoff(base, cap, quiet).as_secs()).collect();

        assert_eq!(intervals, [120, 240, 480, 600, 600]);
        assert_eq!(backoff(base, cap, u32::MAX), cap);
    }

    #[test]
    fn a_rate_limit_makes_the_interval_longer() {
        let after = |elapsed: u64, interval: u64, throttle: Throttle| {
            let [interval, elapsed] = [interval, elapsed].map(Duration::from_secs);
            wait_left(interval, elapsed, throttle, 1000).as_secs()
        };
        let seconds = |interval: u64, throttle: Throttle| after(0, interval, throttle);

        assert_eq!(seconds(120, Throttle::None), 120);
        assert_eq!(seconds(120, Throttle::Slow(4000)), 900);
        assert_eq!(seconds(120, Throttle::Slow(1300)), 300);
        assert_eq!(seconds(1800, Throttle::Slow(4000)), 1800);
        assert_eq!(after(840, 120, Throttle::Slow(4000)), 60);
        assert_eq!(seconds(120, Throttle::Stop(4000)), 3000);
        assert_eq!(seconds(120, Throttle::Stop(900)), 120);
    }

    #[test]
    fn backoff_with_a_cap_below_the_base_is_the_cap() {
        let interval = backoff(Duration::from_secs(120), Duration::from_secs(60), 0);

        assert_eq!(interval, Duration::from_secs(60));
    }

    fn hub_watch(base: &Path, key: &str, max_interval_seconds: u64) -> WatchRequest {
        WatchRequest {
            key: key.to_string(),
            slug: "app".to_string(),
            repo: base.join("app"),
            role: Role::Hub,
            prs: Vec::new(),
            max_interval_seconds,
            session: "s".to_string(),
            reset: false,
            events: Vec::new(),
            hub_mode: HubMode::Auto,
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_interval_after_a_round_uses_the_smallest_cap_of_the_repo() {
        let (base, daemon, _) = interval_daemon("cap");
        {
            let mut memory = daemon.lock().await;
            memory.store.ensure_dirs().unwrap();
            memory.store.start_watch(&hub_watch(&base, "app", 1800), now_seconds());
            memory
                .store
                .start_watch(&hub_watch(&base, "app-own", 300), now_seconds());
            memory.quiet_rounds.insert("app".to_string(), 5);
        }

        let interval = daemon.interval_after_round("app").await;

        assert_eq!(interval, Duration::from_secs(300));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_wait_resets_the_backoff_and_wakes_the_interval_with_no_poke() {
        let (base, daemon, wake) = interval_daemon("reset");
        {
            let mut memory = daemon.lock().await;
            memory.store.ensure_dirs().unwrap();
            memory.store.start_watch(&hub_watch(&base, "app", 600), now_seconds());
            memory.quiet_rounds.insert("app".to_string(), 3);
        }
        let stepping = {
            let daemon = daemon.clone();
            tokio::spawn(async move { daemon.interval_step(&wake, "app", Duration::from_secs(10)).await })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;

        daemon.lock().await.reset_backoff("s");

        let woken = tokio::time::timeout(Duration::from_secs(2), stepping).await;
        assert!(woken.is_ok_and(|woken| woken.unwrap()));
        assert!(!daemon.lock().await.quiet_rounds.contains_key("app"));
        assert!(!daemon.interrupted("app").await, "the reset starts a round");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_reset_before_the_interval_step_ends_the_step() {
        let (base, daemon, wake) = interval_daemon("reset-before");
        {
            let mut memory = daemon.lock().await;
            memory.store.ensure_dirs().unwrap();
            memory.store.start_watch(&hub_watch(&base, "app", 600), now_seconds());
            memory.quiet_rounds.insert("app".to_string(), 3);
            memory.reset_backoff("s");
        }

        let woken = daemon.interval_step(&wake, "app", Duration::from_secs(10)).await;

        assert!(woken);
    }

    #[tokio::test]
    async fn a_quiet_round_adds_one_a_network_error_keeps_the_count_and_activity_resets_it() {
        let (_scratch, daemon, _) = interval_daemon("count");
        let mut memory = daemon.lock().await;

        let quiet = CheckEnd::default();
        let failed = CheckEnd {
            network: true,
            active: false,
        };
        let active = CheckEnd {
            network: false,
            active: true,
        };

        memory.count_round("app", &quiet);
        memory.count_round("app", &quiet);
        memory.count_round("app", &failed);
        let counted = memory.quiet_rounds["app"];
        memory.count_round("app", &active);

        assert_eq!((counted, memory.quiet_rounds["app"]), (2, 0));
    }

    #[tokio::test]
    async fn a_poke_resets_the_backoff() {
        let (_scratch, daemon, _) = interval_daemon("poke-reset");
        let mut memory = daemon.lock().await;
        memory.quiet_rounds.insert("app".to_string(), 3);

        memory.poke("app-review-5", "app");

        assert!(!memory.quiet_rounds.contains_key("app"));
    }

    #[tokio::test]
    async fn a_poke_during_a_quiet_round_keeps_the_backoff_reset() {
        let (_scratch, daemon, _) = interval_daemon("poke-during-round");
        let mut memory = daemon.lock().await;
        memory.quiet_rounds.insert("app".to_string(), 3);

        memory.poke("app-review-5", "app");
        memory.count_round("app", &CheckEnd::default());

        assert!(!memory.quiet_rounds.contains_key("app"));
    }
}
