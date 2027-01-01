//! The part of the main loop that starts the due scheduled routes.

use std::path::Path;
use std::sync::Arc;

use tokio::task::block_in_place;

use super::{Daemon, Memory};
use crate::core::items::ask_item;
use crate::core::role::Role;
use crate::core::watches::HubMode;
use crate::forge::event::Event;
use crate::local::{FetchError, repo_of, shared_refs};
use crate::platform::{full_wake, now_seconds};

impl Daemon {
    /// The starts run in a task, because one takes seconds. While it runs, the next due routes wait.
    pub(super) fn start_due_routes(self: &Arc<Self>) {
        let mut starts = self
            .scheduled_starts
            .lock()
            .expect("the schedule lock is never poisoned");
        while starts.try_join_next().is_some() {}
        if starts.is_empty() {
            let daemon = self.clone();
            starts.spawn(async move { daemon.schedule_round().await });
        }
    }

    async fn schedule_round(self: &Arc<Self>) {
        let repos = self.lock().await.store.repos();
        for repo in repos {
            // A stop waits for the starts of one repo at most. The other routes stay due.
            if self.stopping() {
                return;
            }
            let slug = {
                let memory = self.lock().await;
                let Some(slug) = memory.managed.get(&repo).map(|task| task.slug.clone()) else {
                    continue;
                };
                if !block_in_place(|| memory.has_due_route(&slug, &repo)) {
                    continue;
                }
                slug
            };
            if !self.can_start(&slug, &repo).await || self.stopping() {
                continue;
            }
            let memory = self.lock().await;
            let events = block_in_place(|| memory.take_due_events(&slug, &repo));
            if !events.is_empty() {
                self.send_to_hub(memory, &slug, &repo, events).await;
            }
        }
    }

    /// Only a fetch shows that the fetch of the start can work: the host can have no HTTPS, or an SSH
    /// proxy before it.
    async fn can_start(self: &Arc<Self>, slug: &str, repo: &Path) -> bool {
        if !full_wake().await {
            return false;
        }
        let Some(trunk) = block_in_place(|| shared_refs(repo)).trunk else {
            return true;
        };
        // With another error, the start runs and shows it.
        !matches!(self.update_trunk(slug, repo, &trunk).await, Err(FetchError::Network(_)))
    }
}

impl Memory {
    fn has_due_route(&self, slug: &str, repo: &Path) -> bool {
        // Also with no active hub: a new route counts from now.
        let is_due = self.store.has_due_route(repo, now_seconds());
        is_due && self.has_active_hub(slug, repo)
    }

    /// Two repos can have one slug, and the hub is in one of them.
    fn has_active_hub(&self, slug: &str, repo: &Path) -> bool {
        self.store.watch(slug).is_some_and(|hub| {
            hub.role == Role::Hub && hub.hub_mode == HubMode::Auto && repo_of(&hub.repo).as_deref() == Some(repo)
        })
    }

    /// Empty with no active hub. An event takes the row of an open ask of its route: the new time
    /// replaces the old one.
    fn take_due_events(&self, slug: &str, repo: &Path) -> Vec<Event> {
        if !self.has_active_hub(slug, repo) {
            return Vec::new();
        }
        let event = |(route, time): (String, String)| {
            let item = ask_item(&route, None);
            Event {
                item: self.store.pending_item(slug, &item).map(|_| item),
                ..Event::scheduled(&route, &time)
            }
        };
        let due = self.store.take_due_routes(repo, now_seconds());
        due.into_iter().map(event).collect()
    }
}
