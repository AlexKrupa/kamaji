//! A `wait` client keeps its connection until its delivery or an error.

use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::json;
use tokio::io::AsyncWriteExt;

use tokio::io::BufReader;
use tokio::net::{UnixListener, UnixStream};
use tokio::task::block_in_place;

use crate::attach;
use crate::core::eventlog::{LogLine, id_of, route_line};
use crate::core::role::Role;
use crate::core::watches::SessionKey;
use crate::core::works::list_text;
use crate::core::worktrees::{WorktreeState, set_role};
use crate::daemon::Daemon;
use crate::daemon::store::{NO_WORK, Store, UPGRADE_TEXT};
use crate::forge::NoForge;
use crate::key::{canonical_top, worktree_top};
use crate::local::{is_outside_git, repo_of, work_branch};
use crate::paths::session_id;
use crate::platform::{now_seconds, process_alive};
use crate::protocol::{
    DebugState, Envelope, KeyedEvent, RepoRound, RepoTimes, Request, Response, StatusReport, WaitRequest, WatchRequest,
    receive, send,
};
use crate::view::View;

const OLD_CLIENT: &str = "kamaji: this watch client is older than the daemon. Start the watch again.\n";

pub async fn serve(daemon: Arc<Daemon>, listener: UnixListener) {
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                tokio::spawn(handle(daemon.clone(), stream));
            }
            Err(error) => {
                daemon.log("", "", &format!("accept: {error}"));
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
}

async fn handle(daemon: Arc<Daemon>, stream: UnixStream) {
    let (read, mut write) = stream.into_split();
    let mut reader = BufReader::new(read);
    let Envelope { folder, request } = match receive(&mut reader).await {
        Ok(Some(envelope)) => envelope,
        Ok(None) => return,
        Err(error) => {
            let text = format!("kamaji: bad request: {error}\n");
            let _ = send(&mut write, &Response::Error { text }).await;
            return;
        }
    };
    if let Some(Err(message)) = session_of(&request).map(|id| session_id(Some(id.to_string()))) {
        let text = format!("kamaji: {message}\n");
        let _ = send(&mut write, &Response::Error { text }).await;
        return;
    }
    // A follower reads all state, a waiter reads the state of its session, and an attached
    // integration belongs to a harness process: they use no repo.
    let folder = folder.filter(|_| {
        !matches!(
            request,
            Request::Follow { .. } | Request::Attach { .. } | Request::Wait(_) | Request::Subscribe(_)
        )
    });
    let folder_repo = folder.as_deref().and_then(|folder| block_in_place(|| repo_of(folder)));
    if let Some(repo) = &folder_repo {
        daemon.lock().await.store.add_repo(repo);
    }
    let folder_outside_git = folder
        .as_deref()
        .filter(|folder| folder_repo.is_none() && is_outside_git(folder));
    let response = match request {
        Request::Watch(request) => watch(&daemon, &request).await,
        Request::Wait(request) => return wait(daemon, request, reader, write).await,
        Request::Subscribe(_) => Response::Error {
            text: OLD_CLIENT.to_string(),
        },
        Request::Follow { after } => return follow(daemon, after, reader, write).await,
        Request::Attach { harness_pid } => return attach::serve(daemon, harness_pid, reader, write).await,
        Request::DebugState => {
            let memory = daemon.lock().await;
            let repos = memory
                .last_round
                .iter()
                .map(|(slug, time)| {
                    let next_round = memory.next_round.get(slug).copied();
                    (
                        slug.clone(),
                        RepoTimes {
                            last_round: *time,
                            next_round,
                        },
                    )
                })
                .collect();
            Response::State(Box::new(DebugState {
                pid: Some(std::process::id()),
                repos: Some(repos),
                rounds: Some(memory.rounds.iter().map(|(key, count)| (key.clone(), *count)).collect()),
                waiters: Some(
                    memory
                        .waiters
                        .iter()
                        .map(|(id, number)| (id.clone(), *number))
                        .collect(),
                ),
                followers: Some(daemon.followers.load(Ordering::SeqCst)),
                attached: Some(daemon.integrations.harness_pids()),
                waiting_agents: Some(daemon.integrations.waiting_pids()),
                ..memory.store.debug_disk()
            }))
        }
        Request::Unwatch {
            key,
            slug,
            role,
            session,
            repo,
        } => {
            let mut memory = daemon.lock().await;
            let result = memory.store.unwatch(&key, &slug, role, &session);
            if let Ok(keys) = &result {
                for key in keys {
                    memory.forget(key);
                }
                if let Some(repo) = repo {
                    memory
                        .store
                        .update_worktree(&repo, |state| state.set_stop_mark(role, now_seconds()));
                }
            }
            drop(memory);
            daemon.changed.notify_waiters();
            match result {
                Ok(_) => Response::Ok { work: None },
                Err(text) => Response::Error { text },
            }
        }
        // A client of format version 1 sends no folder: its workspace has no worktree path.
        Request::Role {
            role,
            session,
            hub_mode,
        } => {
            if let Some(top) = folder
                .as_deref()
                .and_then(|folder| block_in_place(|| canonical_top(folder)))
            {
                let mut memory = daemon.lock().await;
                let live = memory
                    .store
                    .watches()
                    .iter()
                    .any(|watch| watch.repo.canonicalize().is_ok_and(|repo| repo == top));
                let hub_session = session.as_deref().filter(|_| role == Role::Hub);
                memory.store.update_worktree(&top, |state| {
                    set_role(state, role, live);
                    state.first_role = Some(role);
                    if let Some(session) = hub_session {
                        state.remove_stop_mark(Role::Hub, session, hub_mode);
                    }
                });
                if let Some(session) = hub_session {
                    memory.store.link_session(session, &top, now_seconds());
                    daemon.start_for(&mut memory, session, &top);
                }
                daemon.changed.notify_waiters();
            }
            Response::Ok { work: None }
        }
        Request::Kind { kind, session } => {
            let change = |state: &mut WorktreeState, first| {
                state.set_kind(kind, first, now_seconds());
                state.phase_source()
            };
            let work = match folder_place(&daemon, folder_outside_git, session).await {
                Some(place) => {
                    let update = |store: &Store| {
                        store.update_folder_work(&place.session, &place.folder, |state| change(state, None))
                    };
                    change_folder_work(&daemon, &place.session, update).await
                }
                None => {
                    let work = update_work(&daemon, folder.as_deref(), |_, state, first| change(state, first));
                    work.await.flatten()
                }
            };
            Response::Ok { work }
        }
        Request::Work {
            ticket,
            title,
            name,
            parent,
            session,
        } => {
            if let Some(place) = folder_place(&daemon, folder_outside_git, session).await {
                let start = |store: &Store| store.start_folder_work(&place.session, &place.folder, now_seconds());
                change_folder_work(&daemon, &place.session, start).await;
            }
            let parent = match (folder_repo, parent) {
                (Some(repo), Some(parent)) => match block_in_place(|| worktree_in(&repo, &parent)) {
                    Some(top) => {
                        let memory = daemon.lock().await;
                        Ok(Some(block_in_place(|| memory.store.parent_work(&repo, &top))))
                    }
                    None => Err(format!("no worktree of this repo: {}", parent.display())),
                },
                (_, _) => Ok(None),
            };
            match parent {
                Ok(parent) => {
                    update_work(&daemon, folder.as_deref(), |store, state, first| {
                        let continued = first.as_deref().filter(|_| parent.is_none());
                        let continued = continued
                            .and_then(|first| state.continued_work(first, ticket.as_deref()))
                            .cloned();
                        let id = match &continued {
                            Some(old) => old.work_id.clone(),
                            None => Some(store.next_work_id(&state.repo, parent.flatten().as_ref())),
                        };
                        let work = state.start_work_with_ticket(first, ticket, title, now_seconds());
                        work.work_id = id;
                        work.title = name;
                        if let Some(old) = continued {
                            work.title = work.title.take().or(old.title);
                            work.after = old.after;
                            state.works.retain(|work| work.id != old.id);
                        }
                    })
                    .await;
                    Response::Ok { work: None }
                }
                Err(text) => Response::Error { text },
            }
        }
        Request::Works => match folder_repo {
            Some(repo) => {
                let memory = daemon.lock().await;
                Response::Text {
                    text: list_text(&block_in_place(|| memory.store.works(&repo))),
                }
            }
            None => Response::Error {
                text: "works needs a folder in a git repo".to_string(),
            },
        },
        Request::Message { to, text } => {
            let change = |store: &Store, top: &Path| {
                let text = store.send_message(top, &to, &text)?;
                Ok(Response::Text { text })
            };
            change_works(&daemon, folder.as_deref(), change).await
        }
        Request::After { work } => {
            let change = |store: &Store, top: &Path| store.tell_after(top, &work).map(|()| Response::Ok { work: None });
            change_works(&daemon, folder.as_deref(), change).await
        }
        Request::Done { result, session } => match folder_place(&daemon, folder_outside_git, session).await {
            Some(place) => {
                let finish = |store: &Store| store.finish_folder_work(&place.session, result);
                match change_folder_work(&daemon, &place.session, finish).await {
                    Ok(()) => Response::Ok { work: None },
                    Err(text) => Response::Error { text },
                }
            }
            None => {
                let change =
                    |store: &Store, top: &Path| store.finish_work(top, result).map(|()| Response::Ok { work: None });
                change_works(&daemon, folder.as_deref(), change).await
            }
        },
        Request::Ticket { id, title } => {
            update_work(&daemon, folder.as_deref(), |store, state, branch| {
                let tickets = store.config.get(&state.repo).tickets();
                state.set_ticket(id, title, branch, &tickets, now_seconds());
            })
            .await;
            Response::Ok { work: None }
        }
        Request::View { key } => Response::View {
            view: {
                let memory = daemon.lock().await;
                block_in_place(|| memory.store.views()).remove(&key)
            },
        },
        Request::Artifact {
            target,
            only_new,
            session,
        } => match folder_place(&daemon, folder_outside_git, session).await {
            Some(place) => {
                let add = |state: &mut WorktreeState| state.add_artifact(target, None, only_new, now_seconds());
                let update = |store: &Store| store.update_folder_work(&place.session, &place.folder, add);
                let work = change_folder_work(&daemon, &place.session, update).await;
                Response::Ok { work }
            }
            None if folder_outside_git.is_some() => Response::Ok { work: None },
            None => artifact(&daemon, folder.as_deref(), target, only_new).await,
        },
        Request::SubmitAfterTurn(request) => match daemon.submit_after_turn(request).await {
            Ok(()) => Response::Ok { work: None },
            Err(text) => Response::Error { text },
        },
        Request::Route { key, number, action } => {
            daemon
                .lock()
                .await
                .store
                .event_log(vec![LogLine::Route(route_line(now_seconds(), &key, number, action))]);
            daemon.changed.notify_waiters();
            Response::Ok { work: None }
        }
        Request::Answer {
            key,
            row,
            action,
            note,
            reset_local,
        } => match daemon.answer(&key, row, action, &note, reset_local).await {
            Ok(Some(text)) => Response::Cell { text },
            Ok(None) => Response::Ok { work: None },
            Err(text) => Response::Error { text },
        },
        Request::Report { key, role, prs, input } => match daemon.lock().await.store.report(&key, role, &prs, &input) {
            Ok(text) => Response::Report { text },
            Err(text) => Response::Error { text },
        },
        Request::Status => {
            let memory = daemon.lock().await;
            Response::Status(StatusReport {
                pid: Some(std::process::id()),
                repos: memory
                    .last_round
                    .iter()
                    .map(|(slug, time)| RepoRound {
                        slug: slug.clone(),
                        last_round: *time,
                    })
                    .collect(),
                routes: block_in_place(|| memory.store.route_status(now_seconds())),
                watches: memory.store.watch_status(),
            })
        }
    };
    let _ = send(&mut write, &response).await;
}

fn worktree_in(repo: &Path, folder: &Path) -> Option<PathBuf> {
    canonical_top(folder).filter(|top| repo_of(top).as_deref() == Some(repo))
}

struct FolderPlace {
    folder: PathBuf,
    session: String,
}

/// `folder` is none in git. A session in a managed worktree has its work there, also if a command of
/// it runs in a folder outside git. A work that it has outside git continues.
async fn folder_place(daemon: &Arc<Daemon>, folder: Option<&Path>, session: Option<String>) -> Option<FolderPlace> {
    let (folder, session) = (folder?.canonicalize().ok()?, session?);
    let memory = daemon.lock().await;
    let is_linked = memory
        .store
        .session(&session)
        .is_some_and(|state| state.worktree.is_some());
    if is_linked && memory.store.folder_work(&session).is_none() {
        return None;
    }
    let folder = memory.start_folder(&session).unwrap_or(folder);
    Some(FolderPlace { folder, session })
}

async fn change_folder_work<T>(daemon: &Arc<Daemon>, session: &str, change: impl FnOnce(&Store) -> T) -> T {
    let memory = daemon.lock().await;
    let result = block_in_place(|| change(&memory.store));
    memory.link_folder_work(session);
    daemon.changed.notify_waiters();
    result
}

async fn artifact(daemon: &Arc<Daemon>, folder: Option<&Path>, target: String, only_new: bool) -> Response {
    let Some(folder) = folder else {
        return Response::Error {
            text: "artifact needs the folder of the client".to_string(),
        };
    };
    let top = match block_in_place(|| worktree_top(folder)) {
        Ok(top) => top.canonicalize().unwrap_or(top),
        Err(text) => return Response::Error { text },
    };
    // The branch at the time of the write: the state can have the branch of before a checkout.
    let branch = block_in_place(|| work_branch(&top));
    let add = |state: &mut WorktreeState| state.add_artifact(target, branch, only_new, now_seconds());
    let work = daemon.lock().await.store.update_worktree(&top, add);
    daemon.changed.notify_waiters();
    Response::Ok { work }
}

/// Outside a git worktree, nothing changes, and the result is none.
async fn update_work<T>(
    daemon: &Arc<Daemon>,
    folder: Option<&Path>,
    change: impl FnOnce(&Store, &mut WorktreeState, Option<String>) -> T,
) -> Option<T> {
    let top = folder.and_then(|folder| block_in_place(|| canonical_top(folder)))?;
    let first = block_in_place(|| work_branch(&top));
    let memory = daemon.lock().await;
    let store = &memory.store;
    let result = block_in_place(|| store.update_worktree(&top, |state| change(store, state, first)));
    daemon.changed.notify_waiters();
    Some(result)
}

async fn change_works(
    daemon: &Arc<Daemon>,
    folder: Option<&Path>,
    change: impl FnOnce(&Store, &Path) -> Result<Response, String>,
) -> Response {
    let Some(top) = folder.and_then(|folder| block_in_place(|| canonical_top(folder))) else {
        return Response::Error {
            text: NO_WORK.to_string(),
        };
    };
    let memory = daemon.lock().await;
    let result = block_in_place(|| change(&memory.store, &top));
    daemon.changed.notify_waiters();
    result.unwrap_or_else(|text| Response::Error { text })
}

/// The session ID is a file name of the daemon. A request that does not come from the client can
/// have any text.
fn session_of(request: &Request) -> Option<&str> {
    match request {
        Request::Watch(watch) => Some(&watch.session),
        Request::Wait(wait) => Some(&wait.session),
        Request::Unwatch { session, .. } => Some(session),
        Request::Role { session, .. }
        | Request::Kind { session, .. }
        | Request::Work { session, .. }
        | Request::Done { session, .. }
        | Request::Artifact { session, .. } => session.as_deref(),
        Request::Subscribe(_)
        | Request::Status
        | Request::Works
        | Request::Message { .. }
        | Request::After { .. }
        | Request::Ticket { .. }
        | Request::Route { .. }
        | Request::Answer { .. }
        | Request::SubmitAfterTurn(_)
        | Request::View { .. }
        | Request::Report { .. }
        | Request::DebugState
        | Request::Follow { .. }
        | Request::Attach { .. } => None,
    }
}

async fn watch(daemon: &Arc<Daemon>, request: &WatchRequest) -> Response {
    // `--repo` can name a repo other than the folder of the client.
    let repo = block_in_place(|| repo_of(&request.repo));
    if request.role != Role::Hub
        && let Err(error) = daemon.forges.of(&request.repo)
    {
        let shown = repo.as_deref().unwrap_or(&request.repo).display();
        let text = match error {
            NoForge::Unsupported(reason) => format!("no supported forge for {shown} ({reason})"),
            NoForge::NoCli(_) => format!("{error}, and {shown} needs it"),
        };
        return Response::Error { text };
    }
    {
        let mut memory = daemon.lock().await;
        daemon.start_watch(&mut memory, request, repo);
        memory.store.update_worktree(&request.repo, |state| {
            state.remove_stop_mark(request.role, &request.session, request.hub_mode)
        });
    }
    daemon.changed.notify_waiters();
    Response::Ok { work: None }
}

/// The lines stay in the worktree for a client that does not take them.
fn pending(store: &Store, session: &str, takes_lines: bool) -> bool {
    let state = store.session(session).unwrap_or_default();
    let watches = store.session_watches(session);
    state.upgraded
        || !state.ended.is_empty()
        || !state.replaced.is_empty()
        || !state.started.is_empty()
        || watches.iter().any(|watch| store.inbox_lines(&watch.key) > 0)
        || state
            .worktree
            .filter(|_| takes_lines)
            .is_some_and(|worktree| !store.lines_for(session, &worktree).is_empty())
}

/// Returns `None` while the waiter waits, and the ended key of an `Error`. The upgrade error has
/// no key. The session takes the keys of its watches and the keys that ended since its last wait.
/// If a different session has a new watch of an ended key, the error stays here and the inbox goes
/// to the watch. An ended key stays in `ended` after its error, so that the next delivery takes
/// its inbox.
fn delivery(store: &Store, session: &str, takes_lines: bool) -> Option<(Response, Option<SessionKey>)> {
    let watches = store.session_watches(session);
    let mut state = store.session(session).unwrap_or_default();
    if state.upgraded {
        state.upgraded = false;
        store.write_session(session, &state);
        let text = format!("kamaji: {UPGRADE_TEXT}\n");
        return Some((Response::Error { text }, None));
    }
    if let Some((ended, text)) = state
        .ended
        .iter()
        .find_map(|ended| Some((ended.clone(), store.take_error(&ended.key)?)))
    {
        return Some((Response::Error { text }, Some(ended)));
    }
    let ended = state
        .ended
        .iter()
        .filter(|ended| store.watch(&ended.key).is_none())
        .map(|ended| (ended.key.clone(), ended.role, &[][..]));
    let keys: Vec<(String, Role, &[u64])> = watches
        .iter()
        .map(|watch| {
            let filter = match watch.role {
                Role::Mine => watch.prs.as_slice(),
                Role::Hub | Role::Theirs | Role::Bot => &[],
            };
            (watch.key.clone(), watch.role, filter)
        })
        .chain(ended)
        .collect();
    let mut events = Vec::new();
    for (key, role, filter) in &keys {
        let taken = store.take_inbox_of(key, filter);
        if taken.is_empty() {
            continue;
        }
        store.add_delivered(key, &taken);
        // The report shows all rows, and the agent gets the rows that the router did not handle.
        let handled = store.routing(key).handled;
        events.extend(
            taken
                .into_iter()
                .filter(|event| !handled.contains(&event.row))
                .map(|routed| KeyedEvent {
                    key: key.clone(),
                    role: *role,
                    routed,
                }),
        );
    }
    let replaced = std::mem::take(&mut state.replaced);
    let taken = std::mem::take(&mut state.started);
    if !replaced.is_empty() || !taken.is_empty() || !state.ended.is_empty() {
        for ended in std::mem::take(&mut state.ended) {
            if !state.delivered.contains(&ended.key) {
                state.delivered.push(ended.key);
            }
        }
        store.write_session(session, &state);
    }
    // A watch that ended, or that a different session took, has no start to tell.
    let started: Vec<SessionKey> = taken
        .into_iter()
        .filter(|started| watches.iter().any(|watch| watch.key == started.key))
        .collect();
    let lines = match &state.worktree {
        Some(worktree) if takes_lines => store.take_lines(session, worktree),
        Some(_) | None => Vec::new(),
    };
    // A session in a managed worktree waits for a watch from the start rule.
    let nothing = events.is_empty() && replaced.is_empty() && started.is_empty() && lines.is_empty();
    match (nothing, watches.is_empty() && state.worktree.is_none()) {
        (false, _) | (true, true) => Some((
            Response::Events {
                events,
                replaced,
                started,
                lines,
            },
            None,
        )),
        (true, false) => None,
    }
}

async fn wait(
    daemon: Arc<Daemon>,
    request: WaitRequest,
    mut reader: BufReader<tokio::net::unix::OwnedReadHalf>,
    mut write: tokio::net::unix::OwnedWriteHalf,
) {
    let WaitRequest {
        session,
        harness_pid,
        inherit_watches,
        dir,
        takes_lines,
    } = request;
    // With a folder, the link of the session changes to the worktree of the folder.
    let start_folder = dir.as_deref().and_then(|dir| dir.canonicalize().ok());
    let top = dir.map(|dir| block_in_place(|| canonical_top(&dir)));
    let (number, worktree) = {
        let mut memory = daemon.lock().await;
        if inherit_watches && let Some(old) = memory.store.inherit_watches(&session, harness_pid) {
            memory.waiters.remove(&old);
        }
        let link = top.map(|top| top.filter(|top| memory.store.worktree(top).is_some()));
        memory.set_harness(&session, harness_pid, start_folder);
        // A session with no watch, no managed worktree, and no work outside git gets no session file:
        // its next wait does not start the daemon.
        let state = memory.store.session(&session);
        let mut worktree = None;
        let has_folder_work = memory.store.folder_work(&session).is_some();
        if state.is_some() || link.clone().flatten().is_some() || has_folder_work {
            let mut state = state.unwrap_or_default();
            state.harness_pid = Some(harness_pid);
            state.harness_gone_at = None;
            state.delivered.retain(|key| memory.store.has_unreported(key));
            let relinked = link.is_some_and(|link| state.link(link, now_seconds()));
            memory.store.write_session(&session, &state);
            if let Some(worktree) = &state.worktree {
                if relinked {
                    Daemon::poke_lookup(&mut memory, worktree);
                }
                daemon.start_for(&mut memory, &session, worktree);
            }
            worktree = state.worktree;
        }
        for other in memory.store.leave_other_sessions(&session, harness_pid, now_seconds()) {
            memory.waiters.remove(&other);
        }
        memory.next_waiter += 1;
        let number = memory.next_waiter;
        memory.waiters.insert(session.clone(), number);
        memory.reset_backoff(&session);
        (number, worktree)
    };
    // An older waiter of the session gets its answer.
    daemon.changed.notify_waiters();
    let mut line = String::new();
    let (response, error_key, delivering) = loop {
        let changed = daemon.changed.notified();
        tokio::pin!(changed);
        changed.as_mut().enable();
        let delivering = daemon.delivering.read().await;
        let answer = {
            let memory = daemon.lock().await;
            match memory.waiters.get(&session) == Some(&number) {
                // The events of a gone harness process stay in the inbox until the session is back.
                // The client exits at its next harness check.
                true if pending(&memory.store, &session, takes_lines) && !process_alive(harness_pid) => None,
                true => delivery(&memory.store, &session, takes_lines),
                false => Some((Response::Replaced, None)),
            }
        };
        if let Some((answer, error_key)) = answer {
            break (Some(answer), error_key, Some(delivering));
        }
        drop(delivering);
        tokio::select! {
            _ = &mut changed => {}
            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
            // The client sends nothing more: a read is the end of its connection.
            _ = tokio::io::AsyncBufReadExt::read_line(&mut reader, &mut line) => break (None, None, None),
        }
    };
    let sent = match &response {
        Some(response) => send(&mut write, response).await.is_ok(),
        None => false,
    };
    let mut memory = daemon.lock().await;
    match (&response, &error_key, sent) {
        (
            Some(Response::Events {
                events,
                replaced,
                started,
                lines,
            }),
            _,
            false,
        ) => {
            put_back(&memory.store, &session, events, replaced, started);
            // The session can have a new ID since the delivery.
            if let Some(worktree) = &worktree {
                memory.store.put_back_lines(worktree, lines);
            }
        }
        (Some(Response::Error { text }), Some(ended), false) => memory.store.put_back_error(&session, ended, text),
        (Some(Response::Error { .. }), None, false) => memory.store.put_back_upgrade(&session),
        _ => {}
    }
    drop(delivering);
    if memory.waiters.get(&session) == Some(&number) {
        memory.waiters.remove(&session);
    }
}

fn put_back(store: &Store, session: &str, events: &[KeyedEvent], replaced: &[SessionKey], started: &[SessionKey]) {
    let mut keys: Vec<(&str, Role)> = events.iter().map(|event| (event.key.as_str(), event.role)).collect();
    keys.dedup();
    let mut state = store.session(session).unwrap_or_default();
    let count = state.ended.len();
    let moved = state.replaced.len() + state.started.len();
    for taken in replaced {
        if !state.replaced.contains(taken) {
            state.replaced.push(taken.clone());
        }
    }
    for start in started {
        if !state.started.contains(start) {
            state.started.push(start.clone());
        }
    }
    for (key, role) in keys {
        let routed: Vec<_> = events
            .iter()
            .filter(|event| event.key == key)
            .map(|event| event.routed.clone())
            .collect();
        store.put_back_inbox(key, &routed);
        store.remove_delivered(key, &routed);
        let ended = SessionKey {
            key: key.to_string(),
            role,
        };
        if store.watch(key).is_none() && !state.ended.contains(&ended) {
            state.ended.push(ended);
        }
    }
    if state.ended.len() > count || state.replaced.len() + state.started.len() > moved {
        store.write_session(session, &state);
    }
}

async fn write_line(write: &mut tokio::net::unix::OwnedWriteHalf, line: &str) -> std::io::Result<()> {
    write.write_all(format!("{line}\n").as_bytes()).await?;
    write.flush().await
}

/// The inode and the byte offset of the end of the last read of the event log.
#[derive(Default)]
struct LogCursor {
    inode: u64,
    offset: u64,
}

/// The complete lines after the cursor. A prune writes a new file: with a new inode, the read starts
/// at the top again.
fn new_lines(path: &Path, cursor: &mut LogCursor) -> Vec<String> {
    let Ok(mut file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let Ok(meta) = file.metadata() else {
        return Vec::new();
    };
    if meta.ino() != cursor.inode {
        *cursor = LogCursor {
            inode: meta.ino(),
            offset: 0,
        };
    }
    let mut text = String::new();
    if file.seek(SeekFrom::Start(cursor.offset)).is_err() || file.read_to_string(&mut text).is_err() {
        return Vec::new();
    }
    // A line with no newline is not completely written yet.
    let complete = text.rfind('\n').map_or(0, |index| index + 1);
    cursor.offset += complete as u64;
    text[..complete].lines().map(str::to_string).collect()
}

/// Counts a connected follower until its task ends, also with a panic.
struct Follower<'a>(&'a AtomicUsize);

impl<'a> Follower<'a> {
    fn new(count: &'a AtomicUsize) -> Follower<'a> {
        count.fetch_add(1, Ordering::SeqCst);
        Follower(count)
    }
}

impl Drop for Follower<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The client gets the sidebar state with the newest log id, the log lines after `after`, then each
/// new line, sidebar change, and view change. The lines come from the file: `changed` only wakes
/// the client up.
async fn follow(
    daemon: Arc<Daemon>,
    after: Option<u64>,
    mut reader: BufReader<tokio::net::unix::OwnedReadHalf>,
    mut write: tokio::net::unix::OwnedWriteHalf,
) {
    let _follower = Follower::new(&daemon.followers);
    let (mut sidebar, newest) = {
        let memory = daemon.lock().await;
        (memory.store.sidebar(), memory.store.last_id())
    };
    let mut views = Arc::new(BTreeMap::new());
    // After a tick, a build from the last tick is new enough, because each change also wakes the client.
    let mut since = Instant::now();
    let mut first = sidebar.clone();
    first["last_id"] = json!(newest);
    let mut last = after.unwrap_or(newest);
    let mut ok = write_line(&mut write, &first.to_string()).await.is_ok();
    let mut closed = String::new();
    let mut cursor = LogCursor::default();
    while ok {
        // Before the read, so that a line that comes during the read wakes the client up.
        let changed = daemon.changed.notified();
        tokio::pin!(changed);
        changed.as_mut().enable();
        let after = last;
        for line in new_lines(&daemon.dirs.events(), &mut cursor)
            .into_iter()
            .filter(|line| id_of(line) > after)
        {
            last = last.max(id_of(&line));
            ok = ok && write_line(&mut write, &line).await.is_ok();
        }
        let now = daemon.lock().await.store.sidebar();
        if now != sidebar {
            sidebar = now;
            ok = ok && write_line(&mut write, &sidebar.to_string()).await.is_ok();
        }
        let now = daemon.views_since(since).await;
        for line in view_lines(&views, &now) {
            ok = ok && write_line(&mut write, &line.to_string()).await.is_ok();
        }
        views = now;
        if !ok {
            break;
        }
        tokio::select! {
            _ = &mut changed => since = Instant::now(),
            _ = tokio::time::sleep(daemon.tick) => {
                since = Instant::now().checked_sub(daemon.tick).unwrap_or_else(Instant::now);
            }
            _ = tokio::io::AsyncBufReadExt::read_line(&mut reader, &mut closed) => break,
        }
    }
}

fn view_lines(sent: &BTreeMap<String, View>, now: &BTreeMap<String, View>) -> Vec<serde_json::Value> {
    let changed = now
        .iter()
        .filter(|(key, view)| sent.get(*key) != Some(view))
        .map(|(_, view)| {
            let mut line = json!(view);
            line["type"] = json!("view");
            line
        });
    let removed = sent
        .keys()
        .filter(|key| !now.contains_key(*key))
        .map(|key| json!({"type": "view", "key": key, "removed": true}));
    changed.chain(removed).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_lines_sends_a_changed_view_and_a_removed_key() {
        let view = |key: &str, session: &str| View {
            key: key.to_string(),
            path: std::path::PathBuf::from("/r"),
            hub: false,
            main: false,
            outside_git: false,
            forge: crate::forge::kind::ForgeKind::Gitlab,
            session: Some(session.to_string()),
            ticket: None,
            stack_count: 0,
            works: Vec::new(),
        };
        let sent = BTreeMap::from([("a".to_string(), view("a", "A-1")), ("b".to_string(), view("b", "B-1"))]);
        let now = BTreeMap::from([("a".to_string(), view("a", "A-2"))]);

        let lines = view_lines(&sent, &now);

        assert_eq!(lines.len(), 2, "{lines:?}");
        assert_eq!((&lines[0]["key"], &lines[0]["session"]), (&json!("a"), &json!("A-2")));
        assert_eq!(lines[1], json!({"type": "view", "key": "b", "removed": true}));
    }

    #[test]
    fn new_lines_skips_a_partial_line_and_reads_a_new_file_from_the_top() {
        let dir = crate::scratch::Scratch::new("server", "cursor");
        let path = dir.join("events.jsonl");
        let mut cursor = LogCursor::default();
        std::fs::write(&path, "a\nb").unwrap();

        let first = new_lines(&path, &mut cursor);
        std::fs::write(dir.join("new"), "c\n").unwrap();
        std::fs::rename(dir.join("new"), &path).unwrap();
        let after_prune = new_lines(&path, &mut cursor);

        assert_eq!(first, ["a"]);
        assert_eq!(after_prune, ["c"]);
    }
}
