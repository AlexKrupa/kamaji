//! The compare of the hub data of a repo with its saved state.

use std::collections::BTreeMap;

use super::ci::{CiId, CiStatus};
use super::event::{Event, EventKind, TodoReason, short};
use super::state::{ENDED_KEEP_SECONDS, HubPrState, HubState, OwnPr, PrStage, Seen, TrunkCi, WorktreeStatus};

/// Comments and mentions count for this time.
pub const WINDOW_SECONDS: i64 = 14 * 24 * 3600;

/// A request of the forge for the user to act. The forge has the rule for its end.
#[derive(Clone, Debug)]
pub struct Todo {
    pub id: String,
    pub reason: TodoReason,
    pub actor: String,
    pub pr: TodoPr,
    pub url: String,
}

#[derive(Clone, Debug)]
pub struct TodoPr {
    pub number: u64,
    pub title: String,
    pub branch: String,
    pub author: Option<String>,
    pub draft: bool,
}

#[derive(Clone, Debug)]
pub struct HubPr {
    pub number: u64,
    pub title: String,
    pub state: PrStage,
    pub branch: String,
    pub url: String,
    pub author: String,
    pub labels: Vec<String>,
    /// Of a merged or closed PR, as Unix time.
    pub ended_at: Option<i64>,
    /// See `HubPrState::comments_key`.
    pub comments_key: String,
}

/// The newest comments of a PR.
#[derive(Clone, Debug, Default)]
pub struct HubComments {
    pub number: u64,
    pub comments: Vec<HubComment>,
    /// See `HubPrState::last_own_order`.
    pub last_own_order: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct HubComment {
    pub id: String,
    /// Grows with the time of the comment.
    pub order: i64,
    pub author: String,
    pub body: String,
    pub url: String,
    pub resolved: bool,
}

#[derive(Clone, Debug)]
pub struct CommentReactions {
    pub number: u64,
    pub id: String,
    pub url: String,
    pub reactions: Vec<HubReaction>,
}

#[derive(Clone, Debug)]
pub struct HubReaction {
    pub name: String,
    pub user: String,
}

/// Finished CI of the trunk.
#[derive(Clone, Debug)]
pub struct HubCi {
    pub id: CiId,
    pub status: CiStatus,
    /// See `TrunkCi::time_ms`.
    pub time_ms: i64,
    /// The argument of `failed-logs`.
    pub logs: String,
    pub url: String,
    /// Only of a run that does not count for its commit, for example a scheduled one. The forge gives
    /// the runs of each trigger in one list, which has only the newest ones.
    pub trigger: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct HubInput {
    pub me: String,
    pub trunk: String,
    pub todos: Vec<Todo>,
    /// A review request for each PR that waits for the review of the user, also with a to-do item.
    pub reviews: Vec<Todo>,
    pub opened: Vec<HubPr>,
    pub watched: Vec<HubPr>,
    /// Only the PRs of other authors. A forge that sets `comments_key` gives only the changed ones.
    pub comments: Vec<HubComments>,
    /// The PRs whose comments the token cannot read. Their saved state stays, so that the next check
    /// fetches the comments again and a first readable fetch gives no events for old comments.
    pub unread: Vec<u64>,
    /// The reactions on the comments of the user.
    pub reactions: Vec<CommentReactions>,
    pub open_reactions: Vec<CommentReactions>,
    /// The newest first.
    pub trunk_ci: Vec<HubCi>,
    pub own: Vec<u64>,
    /// The PRs of the pending items of the hub, for the end time of the merged or closed PRs.
    pub item_prs: Vec<HubPr>,
    pub route_labels: Vec<String>,
    pub now: i64,
}

struct Reaction {
    key: String,
    name: String,
    user: String,
    url: String,
}

impl HubInput {
    fn requests(&self) -> Vec<&Todo> {
        let todos = self.todos.iter();
        let reviews = self.reviews.iter().filter(|review| {
            !self
                .todos
                .iter()
                .any(|todo| todo.is_review_request() && todo.pr.number == review.pr.number)
        });
        todos.chain(reviews).filter(|todo| !todo.on_own_pr(&self.me)).collect()
    }
}

impl Todo {
    fn on_own_pr(&self, me: &str) -> bool {
        self.pr.author.as_deref() == Some(me)
    }

    fn is_review_request(&self) -> bool {
        self.reason == TodoReason::ReviewRequested
    }
}

pub fn hub_compare(input: &HubInput, old: Option<&HubState>, reviewed: &[u64]) -> (HubState, Vec<Event>) {
    let me = input.me.as_str();
    let mut by: Vec<&HubPr> = Vec::new();
    for pr in input.watched.iter().filter(|pr| pr.author != me) {
        match by.iter_mut().find(|known| known.number == pr.number) {
            Some(known) => *known = pr,
            None => by.push(pr),
        }
    }
    let comments_by: BTreeMap<u64, &HubComments> = input.comments.iter().map(|pr| (pr.number, pr)).collect();
    let mut reactions_by: BTreeMap<u64, Vec<Reaction>> = BTreeMap::new();
    for comment in &input.reactions {
        for reaction in comment.reactions.iter().filter(|reaction| reaction.user != me) {
            reactions_by.entry(comment.number).or_default().push(Reaction {
                key: format!("{}:{}:{}", comment.id, reaction.name, reaction.user),
                name: reaction.name.clone(),
                user: reaction.user.clone(),
                url: comment.url.clone(),
            });
        }
    }
    let opened: Vec<&HubPr> = input.opened.iter().filter(|pr| pr.author != me).collect();
    let trunk_ci = newest_trunk_ci(input, old);
    let trunk_failed = trunk_ci.as_ref().is_some_and(|ci| ci.status == CiStatus::Failed);

    let mut prs = BTreeMap::new();
    for pr in &by {
        let old_pr = old.and_then(|old| old.prs.get(&pr.number.to_string()));
        if input.unread.contains(&pr.number) {
            if let Some(old_pr) = old_pr {
                prs.insert(pr.number.to_string(), old_pr.clone());
            }
            continue;
        }
        let nothing = HubComments::default();
        let fetched = comments_by.get(&pr.number).copied().unwrap_or(&nothing);
        let fallback = HubPrState::default();
        let saved = old_pr.unwrap_or(&fallback);
        let last_own_order = fetched.last_own_order.unwrap_or_default().max(saved.last_own_order);
        let new_comments = new_comments(fetched, old_pr, me).map(|comment| (comment.id.clone(), comment.order));
        let mut open_comments = saved.open_comments.clone();
        open_comments.extend(new_comments);
        let reacted = |id: &str| {
            input
                .open_reactions
                .iter()
                .filter(|comment| comment.number == pr.number && comment.id == id)
                .flat_map(|comment| &comment.reactions)
                .any(|reaction| reaction.user == me)
        };
        let resolved = |id: &str| {
            fetched
                .comments
                .iter()
                .any(|comment| comment.id == id && comment.resolved)
        };
        open_comments.retain(|id, order| *order > last_own_order && !reacted(id) && !resolved(id));
        let window = fetched
            .comments
            .iter()
            .map(|comment| (comment.id.clone(), comment.order));
        let state = HubPrState {
            comments: saved.comments.with(window),
            last_own_order,
            open_comments,
            reactions: Some(
                reactions_by
                    .get(&pr.number)
                    .into_iter()
                    .flatten()
                    .map(|reaction| reaction.key.clone())
                    .collect(),
            ),
            comments_key: Some(pr.comments_key.clone()),
        };
        prs.insert(pr.number.to_string(), state);
    }

    let others_todos = input.requests();
    let mut status = Vec::new();
    if !others_todos.is_empty() {
        status.push(WorktreeStatus::Todo);
    }
    if trunk_failed {
        status.push(WorktreeStatus::CiFailed);
    }
    let ended: BTreeMap<u64, i64> = by
        .iter()
        .copied()
        .chain(&input.item_prs)
        .filter_map(|pr| Some((pr.number, pr.ended_at?)))
        .collect();
    let mut present: Vec<String> = others_todos.iter().map(|todo| format!("todo:{}", todo.id)).collect();
    let kept = |pr: &HubPr| match ended.get(&pr.number) {
        Some(at) => input.now - at < ENDED_KEEP_SECONDS,
        None => pr.state == PrStage::Opened,
    };
    for state in by
        .iter()
        .filter(|pr| kept(pr))
        .filter_map(|pr| prs.get(&pr.number.to_string()))
    {
        present.extend(state.open_comments.keys().map(|id| format!("comment:{id}")));
    }
    if trunk_failed {
        present.push(format!("trunk-failed:{}", input.trunk));
    }
    let waiting = match old {
        Some(old) => others_todos
            .iter()
            .filter(|todo| match old.waiting.contains(&todo.id) {
                true => todo.pr.draft,
                false => todo.is_review_request() && !old.todos.contains(&todo.id),
            })
            .map(|todo| todo.id.clone())
            .collect(),
        None => Vec::new(),
    };
    let labels: BTreeMap<String, Vec<String>> = input
        .opened
        .iter()
        .map(|pr| (pr.number.to_string(), route_labels_of(pr, &input.route_labels)))
        .collect();
    let label_events = old.map_or_else(Vec::new, |old| {
        let known = old.route_labels.as_deref().unwrap_or(&input.route_labels);
        labels_events(input, old.labels.as_ref(), known, &labels)
    });
    let state = HubState {
        todos: input
            .todos
            .iter()
            .chain(&input.reviews)
            .map(|todo| todo.id.clone())
            .collect(),
        opened: Some(opened.iter().map(|pr| pr.number).collect()),
        prs,
        trunk_ci,
        trunk_seen: Some(trunk_seen(input, old)),
        trunk_runs_seen: trunk_runs_seen(input, old),
        status,
        present,
        own_prs: input.own.iter().map(|number| OwnPr { number: *number }).collect(),
        waiting,
        ended,
        labels: Some(labels),
        route_labels: Some(input.route_labels.clone()),
    };
    let events = match old {
        Some(old) => hub_events(input, old, &by, &comments_by, &reactions_by, &opened)
            .into_iter()
            .chain(label_events)
            .filter(|event| match event.kind {
                EventKind::Opened | EventKind::TrunkFailed | EventKind::Labels => true,
                EventKind::Todo if event.is_review_request() => true,
                _ => !event.number.is_some_and(|number| reviewed.contains(&number)),
            })
            .collect(),
        None => Vec::new(),
    };
    (state, events)
}

/// The saved CI of the trunk stays while it is not in the window and nothing in the window is newer.
fn newest_trunk_ci(input: &HubInput, old: Option<&HubState>) -> Option<TrunkCi> {
    let newest = input.trunk_ci.first().map(|ci| TrunkCi {
        id: ci.id.clone(),
        status: ci.status,
        time_ms: ci.time_ms,
    });
    let saved = old
        .and_then(|old| old.trunk_ci.clone())
        .filter(|saved| input.trunk_ci.iter().all(|ci| ci.id != saved.id))
        .filter(|saved| newest.as_ref().is_none_or(|newest| saved.time_ms > newest.time_ms));
    saved.or(newest)
}

/// Failed CI that runs again leaves the window. It stays known until the window passes it, so that
/// its second failure gives no event.
fn trunk_seen(input: &HubInput, old: Option<&HubState>) -> Seen {
    let known = old.and_then(|old| old.trunk_seen.clone()).unwrap_or_default();
    let commits = input.trunk_ci.iter().filter(|ci| ci.trigger.is_none());
    known.with(commits.map(|ci| (ci.id.to_string(), ci.time_ms)))
}

/// As `trunk_seen`, for the runs of each trigger.
fn trunk_runs_seen(input: &HubInput, old: Option<&HubState>) -> BTreeMap<String, Seen> {
    let mut seen = old.map(|old| old.trunk_runs_seen.clone()).unwrap_or_default();
    let mut windows: BTreeMap<&str, Vec<(String, i64)>> = BTreeMap::new();
    for ci in &input.trunk_ci {
        if let Some(trigger) = &ci.trigger {
            let window = windows.entry(trigger).or_default();
            window.push((ci.id.to_string(), ci.time_ms));
        }
    }
    for (trigger, window) in windows {
        let known = seen.entry(trigger.to_string()).or_default();
        *known = known.with(window);
    }
    seen
}

/// The status of the trunk CI before the one at `index`, of any kind.
fn previous_status(input: &HubInput, old: &HubState, index: usize) -> Option<CiStatus> {
    let saved = old
        .trunk_ci
        .as_ref()
        .filter(|saved| saved.time_ms < input.trunk_ci[index].time_ms);
    let earlier = input.trunk_ci.get(index + 1).map(|ci| ci.status);
    earlier.or(saved.map(|saved| saved.status))
}

/// The comments of other people. `None` as the saved state gives none, because the first check only
/// saves them.
fn new_comments<'a>(
    fetched: &'a HubComments,
    saved: Option<&'a HubPrState>,
    me: &'a str,
) -> impl Iterator<Item = &'a HubComment> {
    let new = move |comment: &&HubComment| {
        comment.author != me && saved.is_some_and(|saved| saved.comments.is_new(&comment.id, comment.order))
    };
    fetched.comments.iter().filter(new)
}

fn hub_events(
    input: &HubInput,
    old: &HubState,
    by: &[&HubPr],
    comments_by: &BTreeMap<u64, &HubComments>,
    reactions_by: &BTreeMap<u64, Vec<Reaction>>,
    opened: &[&HubPr],
) -> Vec<Event> {
    let me = input.me.as_str();
    let mut events = Vec::new();
    for todo in input.requests() {
        if !old.todos.contains(&todo.id) {
            events.push(todo_event(todo));
        } else if old.waiting.contains(&todo.id) && !todo.pr.draft {
            events.push(Event {
                waited: Some(true),
                ..todo_event(todo)
            });
        }
    }
    if let Some(old_opened) = &old.opened {
        for pr in opened.iter().filter(|pr| !old_opened.contains(&pr.number)) {
            events.push(Event {
                author: Some(pr.author.clone()),
                ..Event::new(
                    EventKind::Opened,
                    Some(pr.number),
                    Some(&pr.title),
                    &pr.url,
                    &pr.author,
                    "opened",
                    &pr.branch,
                )
            });
        }
    }
    if let Some(commits_seen) = &old.trunk_seen {
        let is_new = |ci: &HubCi| {
            let seen = match &ci.trigger {
                Some(trigger) => old.trunk_runs_seen.get(trigger),
                None => Some(commits_seen),
            };
            seen.is_none_or(|seen| seen.is_new(&ci.id.to_string(), ci.time_ms))
        };
        let failed = input
            .trunk_ci
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, ci)| ci.status == CiStatus::Failed && is_new(ci));
        for (index, ci) in failed {
            events.push(Event {
                ci: Some(ci.logs.clone()),
                previous: Some(previous_status(input, old, index)),
                jobs: Some(Vec::new()),
                item: Some(format!("trunk-failed:{}", input.trunk)),
                ..Event::new(
                    EventKind::TrunkFailed,
                    None,
                    None,
                    &ci.url,
                    "",
                    &format!("CI {} failed", ci.logs),
                    &input.trunk,
                )
            });
        }
    }
    for pr in by {
        let Some(fetched) = comments_by.get(&pr.number) else {
            continue;
        };
        for comment in new_comments(fetched, old.prs.get(&pr.number.to_string()), me) {
            events.push(Event {
                item: Some(format!("comment:{}", comment.id)),
                body: Some(comment.body.clone()),
                ..Event::new(
                    EventKind::Comment,
                    Some(pr.number),
                    Some(&pr.title),
                    &comment.url,
                    &comment.author,
                    &short(&comment.body),
                    &pr.branch,
                )
            });
        }
    }
    for pr in by {
        let Some(old_reactions) = old.prs.get(&pr.number.to_string()).and_then(|o| o.reactions.as_ref()) else {
            continue;
        };
        for reaction in reactions_by.get(&pr.number).into_iter().flatten() {
            if old_reactions.contains(&reaction.key) {
                continue;
            }
            events.push(Event::new(
                EventKind::Reaction,
                Some(pr.number),
                Some(&pr.title),
                &reaction.url,
                &reaction.user,
                &format!(":{}: on your comment", reaction.name),
                &pr.branch,
            ));
        }
    }
    events
}

fn route_labels_of(pr: &HubPr, route_labels: &[String]) -> Vec<String> {
    pr.labels
        .iter()
        .filter(|label| route_labels.contains(label))
        .cloned()
        .collect()
}

/// No saved labels, no events: the first check only saves. A label that is not in `known`, the
/// route labels of the last check, also only saves.
fn labels_events(
    input: &HubInput,
    old: Option<&BTreeMap<String, Vec<String>>>,
    known: &[String],
    new: &BTreeMap<String, Vec<String>>,
) -> Vec<Event> {
    let Some(old) = old else {
        return Vec::new();
    };
    input
        .opened
        .iter()
        .flat_map(|pr| {
            let saved = old.get(&pr.number.to_string());
            new[&pr.number.to_string()]
                .iter()
                .filter(move |label| known.contains(label) && !saved.is_some_and(|saved| saved.contains(label)))
                .map(move |label| {
                    Event::new(
                        EventKind::Labels,
                        Some(pr.number),
                        Some(&pr.title),
                        &pr.url,
                        &pr.author,
                        &format!("+{label}"),
                        &pr.branch,
                    )
                })
        })
        .collect()
}

fn todo_event(todo: &Todo) -> Event {
    Event {
        item: Some(format!("todo:{}", todo.id)),
        author: todo.pr.author.clone(),
        draft: todo.is_review_request().then_some(todo.pr.draft),
        ..Event::new(
            EventKind::Todo,
            Some(todo.pr.number),
            Some(&todo.pr.title),
            &todo.url,
            &todo.actor,
            todo.reason.as_str(),
            &todo.pr.branch,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const URL: &str = "https://gitlab.example.com/group/sub/app/-/merge_requests";

    fn todo(id: u64, reason: TodoReason, number: u64) -> Todo {
        Todo {
            id: id.to_string(),
            reason,
            actor: "anna".to_string(),
            pr: TodoPr {
                number,
                title: "Add foo".to_string(),
                branch: "ABC-1/foo".to_string(),
                author: Some("bob".to_string()),
                draft: false,
            },
            url: format!("{URL}/{number}"),
        }
    }

    fn review_todo(id: u64, number: u64, draft: bool) -> Todo {
        let mut todo = todo(id, TodoReason::ReviewRequested, number);
        todo.pr.draft = draft;
        todo
    }

    fn input(todos: Vec<Todo>) -> HubInput {
        HubInput {
            me: "me".to_string(),
            trunk: "main".to_string(),
            todos,
            ..HubInput::default()
        }
    }

    fn hub_pr(number: u64, title: &str, branch: &str, author: &str) -> HubPr {
        HubPr {
            number,
            title: title.to_string(),
            state: PrStage::Opened,
            branch: branch.to_string(),
            url: format!("{URL}/{number}"),
            author: author.to_string(),
            labels: Vec::new(),
            ended_at: None,
            comments_key: String::new(),
        }
    }

    fn commented(number: u64, id: u64, body: &str) -> HubComments {
        HubComments {
            number,
            comments: vec![HubComment {
                id: id.to_string(),
                order: id as i64,
                author: "anna".to_string(),
                body: body.to_string(),
                url: format!("{URL}/{number}#note_{id}"),
                resolved: false,
            }],
            last_own_order: None,
        }
    }

    fn state_of(value: serde_json::Value) -> HubState {
        serde_json::from_value(value).unwrap()
    }

    fn texts(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| id.to_string()).collect()
    }

    fn lines(events: &[Event]) -> Vec<String> {
        events
            .iter()
            .map(|event| serde_json::to_string(event).unwrap())
            .collect()
    }

    fn unread_input() -> HubInput {
        HubInput {
            watched: vec![hub_pr(9, "Fix bar", "ABC-2/bar", "bob")],
            unread: vec![9],
            ..input(Vec::new())
        }
    }

    #[test]
    fn unread_pr_keeps_its_saved_state() {
        let saved = HubPrState {
            comments: Seen::default().with([("40".to_string(), 40)]),
            comments_key: Some("2:1".to_string()),
            ..HubPrState::default()
        };
        let old = HubState {
            prs: BTreeMap::from([("9".to_string(), saved)]),
            ..HubState::default()
        };

        let (state, _) = hub_compare(&unread_input(), Some(&old), &[]);

        let kept = &state.prs["9"];
        assert_eq!(kept.comments_key.as_deref(), Some("2:1"));
        assert!(!kept.comments.is_new("40", 40));
    }

    #[test]
    fn unread_pr_with_no_saved_state_gets_no_state() {
        let (state, _) = hub_compare(&unread_input(), Some(&HubState::default()), &[]);

        assert!(state.prs.is_empty(), "{:?}", state.prs);
    }

    #[test]
    fn hub_first_check_saves_state_and_gives_no_events() {
        let (state, events) = hub_compare(&input(vec![todo(11, TodoReason::Mentioned, 5)]), None, &[]);
        assert!(events.is_empty());
        assert_eq!(state.todos, texts(&["11"]));
        assert_eq!(state.present, vec!["todo:11"]);
    }

    #[test]
    fn hub_new_todo_gives_todo_event_with_item() {
        let old = HubState::default();
        let (_, events) = hub_compare(&input(vec![todo(11, TodoReason::ReviewRequested, 5)]), Some(&old), &[]);
        assert_eq!(
            lines(&events),
            vec![format!(
                r#"{{"kind":"todo","number":5,"title":"Add foo","url":"{URL}/5","actor":"anna","detail":"review_requested","branch":"ABC-1/foo","item":"todo:11","author":"bob","draft":false}}"#
            )]
        );
    }

    #[test]
    fn hub_new_review_request_is_held_with_its_draft_state() {
        let old = HubState::default();
        let (state, events) = hub_compare(&input(vec![review_todo(11, 5, true)]), Some(&old), &[]);
        assert_eq!(state.waiting, texts(&["11"]));
        assert_eq!(events.len(), 1);
        assert_eq!((events[0].draft, events[0].waited), (Some(true), None));
    }

    #[test]
    fn hub_held_request_of_a_draft_pr_stays_held() {
        let old = HubState {
            todos: texts(&["11"]),
            waiting: texts(&["11"]),
            ..HubState::default()
        };
        let (state, events) = hub_compare(&input(vec![review_todo(11, 5, true)]), Some(&old), &[]);
        assert!(events.is_empty());
        assert_eq!(state.waiting, texts(&["11"]));
    }

    #[test]
    fn hub_held_request_of_a_ready_pr_is_released() {
        let old = HubState {
            todos: texts(&["11"]),
            waiting: texts(&["11"]),
            ..HubState::default()
        };
        let (state, events) = hub_compare(&input(vec![review_todo(11, 5, false)]), Some(&old), &[]);
        assert!(state.waiting.is_empty());
        assert_eq!(
            lines(&events),
            vec![format!(
                r#"{{"kind":"todo","number":5,"title":"Add foo","url":"{URL}/5","actor":"anna","detail":"review_requested","branch":"ABC-1/foo","item":"todo:11","author":"bob","draft":false,"waited":true}}"#
            )]
        );
    }

    #[test]
    fn hub_held_request_that_is_no_longer_pending_is_dropped() {
        let old = HubState {
            todos: texts(&["11"]),
            waiting: texts(&["11"]),
            ..HubState::default()
        };
        let (state, events) = hub_compare(&input(Vec::new()), Some(&old), &[]);
        assert!(events.is_empty());
        assert!(state.waiting.is_empty());
    }

    #[test]
    fn hub_first_check_holds_no_request() {
        let (state, _) = hub_compare(&input(vec![review_todo(11, 5, false)]), None, &[]);
        assert!(state.waiting.is_empty());
    }

    #[test]
    fn hub_review_request_on_an_own_pr_is_not_held() {
        let mut todo = review_todo(11, 5, false);
        todo.pr.author = Some("me".to_string());
        let old = HubState::default();
        let (state, events) = hub_compare(&input(vec![todo]), Some(&old), &[]);
        assert!(events.is_empty());
        assert!(state.waiting.is_empty());
    }

    fn review_with_no_todo(number: u64) -> Todo {
        Todo {
            id: format!("review-{number}"),
            actor: "me".to_string(),
            ..review_todo(0, number, false)
        }
    }

    #[test]
    fn hub_review_with_no_todo_gives_a_review_request() {
        let input = HubInput {
            reviews: vec![review_with_no_todo(5)],
            ..input(Vec::new())
        };

        let (state, events) = hub_compare(&input, Some(&HubState::default()), &[]);

        let item = "todo:review-5";
        assert_eq!(
            lines(&events),
            vec![format!(
                r#"{{"kind":"todo","number":5,"title":"Add foo","url":"{URL}/5","actor":"me","detail":"review_requested","branch":"ABC-1/foo","item":"{item}","author":"bob","draft":false}}"#
            )]
        );
        assert_eq!(state.present, vec![item]);
    }

    #[test]
    fn hub_review_with_a_review_todo_gives_only_the_todo_event() {
        let input = HubInput {
            reviews: vec![review_with_no_todo(5)],
            ..input(vec![review_todo(11, 5, false)])
        };

        let (state, events) = hub_compare(&input, Some(&HubState::default()), &[]);

        let items: Vec<_> = events.iter().map(|event| event.item.clone()).collect();
        assert_eq!(items, vec![Some("todo:11".to_string())]);
        assert_eq!(state.present, vec!["todo:11"]);
        assert_eq!(state.todos, texts(&["11", "review-5"]));
    }

    #[test]
    fn hub_review_gives_no_event_after_its_todo_ends() {
        let old = HubState {
            todos: texts(&["11", "review-5"]),
            ..HubState::default()
        };
        let input = HubInput {
            reviews: vec![review_with_no_todo(5)],
            ..input(Vec::new())
        };

        let (state, events) = hub_compare(&input, Some(&old), &[]);

        assert!(events.is_empty());
        assert_eq!(state.present, vec!["todo:review-5"]);
    }

    #[test]
    fn hub_state_with_no_waiting_field_loads() {
        let state: HubState = state_of(json!({"todos": ["11"]}));
        assert!(state.waiting.is_empty());
    }

    #[test]
    fn hub_skip_pr_keeps_only_review_requested_todo_and_opened() {
        let old: HubState = serde_json::from_value(json!({"todos": [], "opened": [],
            "prs": {"9": {"comments": {"300": 300}, "last_own_order": 0,
                          "open_comments": {}, "reactions": []}}}))
        .unwrap();
        let mut input = input(vec![
            todo(21, TodoReason::Mentioned, 9),
            todo(22, TodoReason::ReviewRequested, 9),
        ]);
        input.watched = vec![hub_pr(9, "Fix bar", "ABC-2/bar", "bob")];
        input.opened = vec![hub_pr(30, "Bump", "renovate/x", "renovate-bot")];
        input.comments = vec![commented(9, 301, "Odd")];
        let (_, events) = hub_compare(&input, Some(&old), &[9]);
        let kinds: Vec<_> = events
            .iter()
            .map(|event| (event.kind, event.item.clone(), event.author.clone()))
            .collect();
        assert_eq!(
            kinds,
            vec![
                (EventKind::Todo, Some("todo:22".to_string()), Some("bob".to_string())),
                (EventKind::Opened, None, Some("renovate-bot".to_string()))
            ]
        );
    }

    #[test]
    fn hub_own_reaction_closes_the_open_comment() {
        let old: HubState = serde_json::from_value(json!({"todos": [], "opened": [],
            "prs": {"9": {"comments": {"302": 302}, "last_own_order": 0,
                          "open_comments": {"301": 301, "302": 302}, "reactions": []}}}))
        .unwrap();
        let mut input = input(Vec::new());
        input.watched = vec![hub_pr(9, "Fix bar", "ABC-2/bar", "bob")];
        let reacted = |id: u64, name: &str, user: &str| CommentReactions {
            number: 9,
            id: id.to_string(),
            url: String::new(),
            reactions: vec![HubReaction {
                name: name.to_string(),
                user: user.to_string(),
            }],
        };
        input.open_reactions = vec![reacted(301, "thumbsup", "me"), reacted(302, "eyes", "anna")];

        let (state, events) = hub_compare(&input, Some(&old), &[]);

        assert!(events.is_empty());
        assert_eq!(state.present, vec!["comment:302"]);
    }

    fn ended_pr(number: u64, state: PrStage, at: Option<i64>) -> HubPr {
        HubPr {
            state,
            ended_at: at,
            ..hub_pr(number, "T", "b", "bob")
        }
    }

    #[test]
    fn hub_saves_the_end_time_of_merged_and_closed_prs() {
        let now = 1_793_000_000;
        let mut input = input(Vec::new());
        input.now = now;
        input.watched = vec![ended_pr(9, PrStage::Merged, Some(now - 60))];
        input.item_prs = vec![
            ended_pr(12, PrStage::Closed, Some(now - 120)),
            ended_pr(13, PrStage::Opened, None),
        ];

        let (state, _) = hub_compare(&input, None, &[]);

        assert_eq!(state.ended, BTreeMap::from([(9, now - 60), (12, now - 120)]));
    }

    #[test]
    fn hub_keeps_the_open_comments_of_a_pr_for_a_day_after_its_merge() {
        let now = 1_793_000_000;
        let old: HubState = serde_json::from_value(json!({"todos": [], "opened": [],
            "prs": {"9": {"comments": {"301": 301}, "open_comments": {"301": 301}},
                    "10": {"comments": {"401": 401}, "open_comments": {"401": 401}}}}))
        .unwrap();
        let mut input = input(Vec::new());
        input.now = now;
        input.watched = vec![
            ended_pr(9, PrStage::Merged, Some(now - 3600)),
            ended_pr(10, PrStage::Merged, Some(now - 86400)),
        ];

        let (state, _) = hub_compare(&input, Some(&old), &[]);

        assert_eq!(state.present, vec!["comment:301"]);
    }

    fn labeled_pr(number: u64, labels: &[&str]) -> HubPr {
        HubPr {
            labels: texts(labels),
            ..hub_pr(number, "Fix bar", "ABC-2/bar", "bob")
        }
    }

    fn labels_input(route_labels: &[&str], prs: Vec<HubPr>) -> HubInput {
        let mut input = input(Vec::new());
        input.route_labels = route_labels.iter().map(|label| label.to_string()).collect();
        input.opened = prs;
        input
    }

    fn saved_labels(labels: serde_json::Value) -> HubState {
        serde_json::from_value(json!({"todos": [], "labels": labels})).unwrap()
    }

    #[test]
    fn comment_event_has_the_full_body() {
        let body = "x".repeat(300);
        let old: HubState = serde_json::from_value(json!({"todos": [], "opened": [],
            "prs": {"9": {"comments": {"300": 300}, "open_comments": {}}}}))
        .unwrap();
        let mut input = input(Vec::new());
        input.watched = vec![hub_pr(9, "Fix bar", "ABC-2/bar", "bob")];
        input.comments = vec![commented(9, 301, &body)];

        let (_, events) = hub_compare(&input, Some(&old), &[]);

        assert_eq!(events[0].body.as_deref(), Some(body.as_str()));
        assert_eq!(events[0].detail.chars().count(), 100);
    }

    #[test]
    fn hub_gives_a_labels_event_for_a_new_route_label() {
        let old = saved_labels(json!({"9": []}));
        let input = labels_input(&["fix-me"], vec![labeled_pr(9, &["fix-me", "other"])]);

        let (state, events) = hub_compare(&input, Some(&old), &[]);

        assert_eq!(
            lines(&events),
            vec![format!(
                r#"{{"kind":"labels","number":9,"title":"Fix bar","url":"{URL}/9","actor":"bob","detail":"+fix-me","branch":"ABC-2/bar"}}"#
            )]
        );
        assert_eq!(
            state.labels,
            Some(BTreeMap::from([(9.to_string(), vec!["fix-me".to_string()])]))
        );
    }

    #[test]
    fn hub_gives_no_labels_event_for_a_label_that_joins_the_routes() {
        let old: HubState =
            serde_json::from_value(json!({"todos": [], "labels": {"9": []}, "route_labels": []})).unwrap();
        let input = labels_input(&["fix-me"], vec![labeled_pr(9, &["fix-me"])]);

        let (state, events) = hub_compare(&input, Some(&old), &[]);
        let readded = labels_input(&["fix-me"], vec![labeled_pr(9, &[])]);
        let (state, _) = hub_compare(&readded, Some(&state), &[]);
        let (_, later) = hub_compare(&input, Some(&state), &[]);

        assert!(events.is_empty());
        assert_eq!(later.len(), 1);
    }

    #[test]
    fn hub_gives_a_labels_event_for_a_skipped_mr() {
        let old = saved_labels(json!({"9": []}));
        let input = labels_input(&["fix-me"], vec![labeled_pr(9, &["fix-me"])]);

        let (_, events) = hub_compare(&input, Some(&old), &[9]);

        assert_eq!(events.len(), 1);
        assert_eq!(events[0].detail, "+fix-me");
    }

    #[test]
    fn hub_gives_no_labels_event_for_a_label_that_stays() {
        let old = saved_labels(json!({"9": ["fix-me"]}));
        let input = labels_input(&["fix-me"], vec![labeled_pr(9, &["fix-me"])]);

        let (_, events) = hub_compare(&input, Some(&old), &[]);

        assert!(events.is_empty());
    }

    #[test]
    fn hub_gives_a_labels_event_for_a_route_label_added_again() {
        let old = saved_labels(json!({"9": ["fix-me"]}));
        let removed = labels_input(&["fix-me"], vec![labeled_pr(9, &[])]);
        let (state, events) = hub_compare(&removed, Some(&old), &[]);
        assert!(events.is_empty());

        let added = labels_input(&["fix-me"], vec![labeled_pr(9, &["fix-me"])]);
        let (_, events) = hub_compare(&added, Some(&state), &[]);

        assert_eq!(events.len(), 1);
        assert_eq!(events[0].detail, "+fix-me");
    }

    #[test]
    fn hub_first_check_gives_no_labels_event() {
        let old = HubState::default();
        let input = labels_input(&["fix-me"], vec![labeled_pr(9, &["fix-me"])]);

        let (state, events) = hub_compare(&input, Some(&old), &[]);

        assert!(events.is_empty());
        assert_eq!(
            state.labels,
            Some(BTreeMap::from([(9.to_string(), vec!["fix-me".to_string()])]))
        );
    }

    #[test]
    fn hub_ignores_labels_with_no_route() {
        let old = saved_labels(json!({"9": []}));
        let input = labels_input(&["fix-me"], vec![labeled_pr(9, &["other"])]);

        let (state, events) = hub_compare(&input, Some(&old), &[]);

        assert!(events.is_empty());
        assert_eq!(state.labels, Some(BTreeMap::from([(9.to_string(), Vec::new())])));
    }

    /// The newest first. The id is also the time.
    fn trunk_input(runs: &[(u64, CiStatus)]) -> HubInput {
        let mut input = input(Vec::new());
        input.trunk_ci = runs.iter().map(|(id, status)| run(*id, *status, *id as i64)).collect();
        input
    }

    fn run(id: u64, status: CiStatus, time_ms: i64) -> HubCi {
        HubCi {
            id: CiId::new(id),
            status,
            time_ms,
            logs: id.to_string(),
            url: format!("https://p/{id}"),
            trigger: None,
        }
    }

    fn scheduled(id: u64, status: CiStatus) -> HubCi {
        HubCi {
            trigger: Some("schedule".to_string()),
            ..run(id, status, id as i64)
        }
    }

    fn trunk_details(events: &[Event]) -> Vec<(String, Option<Option<CiStatus>>)> {
        events
            .iter()
            .filter(|event| event.kind == EventKind::TrunkFailed)
            .map(|event| (event.detail.clone(), event.previous))
            .collect()
    }

    const PASSED: Option<Option<CiStatus>> = Some(Some(CiStatus::Passed));

    #[test]
    fn hub_two_failed_trunk_ci_in_one_check_give_two_events() {
        let (state, _) = hub_compare(&trunk_input(&[(70, CiStatus::Passed)]), Some(&HubState::default()), &[]);

        let input = trunk_input(&[
            (73, CiStatus::Failed),
            (72, CiStatus::Passed),
            (71, CiStatus::Failed),
            (70, CiStatus::Passed),
        ]);
        let (_, events) = hub_compare(&input, Some(&state), &[]);

        assert_eq!(
            trunk_details(&events),
            vec![
                ("CI 71 failed".to_string(), PASSED),
                ("CI 73 failed".to_string(), PASSED),
            ]
        );
    }

    #[test]
    fn hub_trunk_ci_that_finishes_after_a_newer_one_gives_an_event() {
        let (state, _) = hub_compare(
            &trunk_input(&[(71, CiStatus::Passed), (69, CiStatus::Passed)]),
            Some(&HubState::default()),
            &[],
        );

        let input = trunk_input(&[(71, CiStatus::Passed), (70, CiStatus::Failed), (69, CiStatus::Passed)]);
        let (state, events) = hub_compare(&input, Some(&state), &[]);

        assert_eq!(trunk_details(&events), vec![("CI 70 failed".to_string(), PASSED)]);
        assert_eq!(
            state.trunk_ci,
            Some(TrunkCi {
                id: CiId::new(71),
                status: CiStatus::Passed,
                time_ms: 71,
            })
        );
    }

    #[test]
    fn hub_trunk_ci_uses_the_time_and_not_the_id() {
        let mut first = input(Vec::new());
        first.trunk_ci = vec![run(9, CiStatus::Passed, 100)];
        let (state, _) = hub_compare(&first, Some(&HubState::default()), &[]);

        let mut second = input(Vec::new());
        second.trunk_ci = vec![run(3, CiStatus::Failed, 200), run(9, CiStatus::Passed, 100)];
        let (state, events) = hub_compare(&second, Some(&state), &[]);

        assert_eq!(trunk_details(&events), vec![("CI 3 failed".to_string(), PASSED)]);
        assert_eq!(state.trunk_ci.map(|ci| ci.id), Some(CiId::new(3)));
        assert_eq!(state.status, vec![WorktreeStatus::CiFailed]);
    }

    #[test]
    fn hub_retried_trunk_ci_that_fails_again_gives_no_event() {
        let first = trunk_input(&[(72, CiStatus::Failed), (71, CiStatus::Passed)]);
        let (state, _) = hub_compare(&first, Some(&HubState::default()), &[]);
        let (state, _) = hub_compare(&trunk_input(&[(71, CiStatus::Passed)]), Some(&state), &[]);

        let (_, events) = hub_compare(
            &trunk_input(&[(72, CiStatus::Failed), (71, CiStatus::Passed)]),
            Some(&state),
            &[],
        );

        assert!(trunk_details(&events).is_empty());
    }

    #[test]
    fn hub_previous_is_the_ci_before_of_any_kind() {
        let check = |old: &HubState, trunk_ci: Vec<HubCi>| {
            let mut input = input(Vec::new());
            input.trunk_ci = trunk_ci;
            hub_compare(&input, Some(old), &[])
        };
        let first = vec![scheduled(71, CiStatus::Passed)];
        let (state, _) = check(&HubState::default(), first.clone());

        let new = vec![
            run(74, CiStatus::Failed, 74),
            scheduled(73, CiStatus::Failed),
            run(72, CiStatus::Failed, 72),
        ];
        let (_, in_window) = check(&state, [new.clone(), first].concat());
        let (_, saved) = check(&state, new);

        let failed = Some(Some(CiStatus::Failed));
        let expected = [
            ("CI 72 failed", PASSED),
            ("CI 73 failed", failed),
            ("CI 74 failed", failed),
        ];
        let expected = expected.map(|(detail, previous)| (detail.to_string(), previous));
        assert_eq!(trunk_details(&in_window), expected);
        assert_eq!(trunk_details(&saved), expected);
    }

    /// The first commit of a repo passed. Then a late check of it failed.
    #[test]
    fn hub_previous_is_null_with_no_ci_before() {
        let (state, _) = hub_compare(&trunk_input(&[(71, CiStatus::Passed)]), Some(&HubState::default()), &[]);

        let mut late = trunk_input(&[(71, CiStatus::Failed)]);
        late.trunk_ci[0].id = CiId::new("71:failed");
        let (_, events) = hub_compare(&late, Some(&state), &[]);

        assert_eq!(trunk_details(&events), [("CI 71 failed".to_string(), Some(None))]);
    }

    #[test]
    fn hub_old_commit_that_comes_into_its_window_is_not_new_because_of_an_older_separate_run() {
        let mut first = input(Vec::new());
        first.trunk_ci = vec![run(72, CiStatus::Passed, 72), scheduled(10, CiStatus::Passed)];
        let (state, _) = hub_compare(&first, Some(&HubState::default()), &[]);

        let mut second = first.clone();
        second.trunk_ci.insert(1, run(60, CiStatus::Failed, 60));
        let (_, events) = hub_compare(&second, Some(&state), &[]);

        assert!(trunk_details(&events).is_empty());
    }

    #[test]
    fn hub_first_trunk_check_gives_no_event() {
        let (state, events) = hub_compare(&trunk_input(&[(71, CiStatus::Failed)]), Some(&HubState::default()), &[]);

        assert!(trunk_details(&events).is_empty());
        assert_eq!(state.trunk_seen, Some(Seen::default().with([("71".to_string(), 71)])));
    }
}
