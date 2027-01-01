//! The report of the deliveries of a watch since its last report and of its pending items, in the
//! sections Needs you, Agent, and Info.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::core::items::{Item, Items, Owner, RowEvent, is_pull_item};
use crate::core::role::Role;
use crate::forge::event::{Event, EventKind, TodoReason};
use crate::forge::kind::ForgeKind;
use crate::platform::local_time;

#[derive(Clone, Debug, Default, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReportInput {
    /// The Proposal or result text of a row, which a pending item keeps for the next reports.
    #[serde(default)]
    pub cells: BTreeMap<String, serde_json::Value>,
    /// The rows of the Agent section, whose pending items go away.
    #[serde(default)]
    pub agent: Vec<serde_json::Value>,
    /// Pending items to dismiss, also items that the agent added.
    #[serde(default)]
    pub dismiss: Vec<serde_json::Value>,
    #[serde(default)]
    pub add: Vec<Add>,
}

#[derive(Clone, Debug, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Add {
    pub section: AddSection,
    pub number: Option<u64>,
    pub what: Option<String>,
    pub result: Option<String>,
    /// The URL of a row with no PR, for example of a CI run.
    pub url: Option<String>,
}

/// A needs row opens an item, and an agent or info row is only in this report.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AddSection {
    Needs,
    Agent,
    Info,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, serde::Serialize)]
pub enum RowSection {
    NeedsYou,
    Agent,
    Info,
}

impl RowSection {
    pub fn label(self) -> &'static str {
        match self {
            RowSection::NeedsYou => "Needs you",
            RowSection::Agent => "Agent",
            RowSection::Info => "Info",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Known {
    pub title: Option<String>,
    pub url: Option<String>,
}

#[derive(Clone, Debug, Deserialize, serde::Serialize)]
pub struct Row {
    pub n: u64,
    pub section: RowSection,
    pub number: Option<u64>,
    pub title: Option<String>,
    pub url: Option<String>,
    pub event: Option<Event>,
    /// With none, the sentence comes from the event.
    pub what: Option<String>,
    pub result: String,
    /// The time of an item from an earlier delivery.
    pub since: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct Link {
    pub title: Option<String>,
    pub number: Option<u64>,
    pub url: String,
}

#[derive(Clone, Debug, Default)]
pub struct ReportData {
    pub known: BTreeMap<u64, Known>,
    pub rows: Vec<Row>,
    pub links: Vec<Link>,
}

fn text_of(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn number_of(value: &serde_json::Value) -> Option<u64> {
    text_of(value).parse().ok()
}

pub(crate) fn without_anchor(url: &str) -> String {
    url.split('#').next().unwrap_or_default().to_string()
}

pub fn build_report(
    input: &ReportInput,
    items: &Items,
    delivery: &[RowEvent],
    forge_titles: &BTreeMap<u64, String>,
    now: i64,
) -> (Items, ReportData) {
    let agent: Vec<u64> = input.agent.iter().filter_map(number_of).collect();
    let dismiss: Vec<u64> = input.dismiss.iter().filter_map(number_of).collect();
    let cell = |n: u64| input.cells.get(&n.to_string()).map(text_of);
    // Of the events of one row, a comment wins over its unaddressed line.
    let mut events: Vec<&RowEvent> = delivery.iter().collect();
    events.sort_by_key(|event| (event.row, event.event.kind == EventKind::Unaddressed));
    events.dedup_by_key(|event| event.row);
    // Each forge round with events repeats the unaddressed line of each open thread.
    let delivered: Vec<u64> = delivery
        .iter()
        .filter(|event| event.event.kind != EventKind::Unaddressed)
        .map(|event| event.row)
        .collect();
    let mut known: BTreeMap<u64, Known> = BTreeMap::new();
    let sources = delivery
        .iter()
        .map(|event| {
            (
                event.event.number,
                event.event.title.clone(),
                Some(event.event.url.clone()),
            )
        })
        .chain(
            items
                .items
                .iter()
                .map(|item| (item.number, item.title.clone(), item.url.clone())),
        );
    for (number, title, url) in sources {
        let Some(number) = number else { continue };
        known.entry(number).or_insert(Known {
            title,
            url: Some(without_anchor(&url.unwrap_or_default())),
        });
    }
    // The forge state has the titles of the PRs with no event.
    for (number, title) in forge_titles {
        known.entry(*number).or_insert(Known {
            title: Some(title.clone()),
            url: None,
        });
    }

    let mut state = items.clone();
    for item in &mut state.items {
        if let Some(text) = cell(item.n) {
            item.result = Some(text);
        }
    }
    let agent_items: Vec<Item> = state
        .items
        .iter()
        .filter(|item| agent.contains(&item.n) && !is_pull_item(&item.item))
        .cloned()
        .collect();
    state
        .items
        .retain(|item| is_pull_item(&item.item) || (!agent.contains(&item.n) && !dismiss.contains(&item.n)));
    let mut new_items: Vec<u64> = Vec::new();
    let mut added_rows: Vec<Row> = Vec::new();
    for add in &input.add {
        let n = state.next;
        state.next += 1;
        let pr = add
            .number
            .and_then(|number| known.get(&number))
            .cloned()
            .unwrap_or_default();
        let result = add.result.clone().unwrap_or_default();
        let section = match add.section {
            AddSection::Needs => {
                state.items.push(Item {
                    n,
                    item: format!("agent:{n}"),
                    owner: Owner::Agent,
                    number: add.number,
                    title: pr.title,
                    url: add.url.clone().or(pr.url),
                    what: add.what.clone(),
                    result: Some(result),
                    since: Some(now),
                    event: None,
                });
                new_items.push(n);
                continue;
            }
            AddSection::Agent => RowSection::Agent,
            AddSection::Info => RowSection::Info,
        };
        added_rows.push(Row {
            n,
            section,
            number: add.number,
            title: pr.title,
            url: add.url.clone().or(pr.url),
            event: None,
            what: add.what.clone(),
            result,
            since: None,
        });
    }
    let pending: Vec<u64> = state.items.iter().map(|item| item.n).collect();
    let item_row = |item: &Item, section: RowSection| Row {
        n: item.n,
        section,
        number: item.number,
        title: item
            .title
            .clone()
            .or_else(|| item.event.as_ref().map(|event| event.branch.clone())),
        url: item.url.clone(),
        event: item.event.clone(),
        what: item.what.clone(),
        result: item.result.clone().unwrap_or_default(),
        since: match new_items.contains(&item.n) || delivered.contains(&item.n) {
            true => None,
            false => item.since,
        },
    };
    let event_row = |event: &RowEvent, section: RowSection| Row {
        n: event.row,
        section,
        number: event.event.number,
        title: event.event.title.clone().or_else(|| Some(event.event.branch.clone())),
        url: Some(event.event.url.clone()),
        event: Some(event.event.clone()),
        what: None,
        result: cell(event.row).unwrap_or_default(),
        since: None,
    };
    let mut sorted: Vec<&Item> = state.items.iter().collect();
    sorted.sort_by_key(|item| item.n);
    let mut rows: Vec<Row> = sorted
        .into_iter()
        .map(|item| item_row(item, RowSection::NeedsYou))
        .collect();
    for id in &agent {
        let from_item = agent_items.iter().find(|item| item.n == *id);
        let row = match from_item {
            Some(item) => Some(item_row(item, RowSection::Agent)),
            None => events
                .iter()
                .find(|event| event.row == *id)
                .map(|event| event_row(event, RowSection::Agent)),
        };
        rows.extend(row);
    }
    rows.extend(
        added_rows
            .iter()
            .filter(|row| row.section == RowSection::Agent)
            .cloned(),
    );
    for event in &events {
        let row = event.row;
        if !pending.contains(&row) && !agent.contains(&row) && !dismiss.contains(&row) {
            rows.push(event_row(event, RowSection::Info));
        }
    }
    rows.extend(added_rows.iter().filter(|row| row.section == RowSection::Info).cloned());
    let mut links: Vec<(String, Link)> = Vec::new();
    for row in &rows {
        let Some(url) = row.url.as_ref().filter(|url| !url.is_empty()) else {
            continue;
        };
        let key = match row.number {
            Some(number) => format!("!{number}"),
            None => row.title.clone().unwrap_or_else(|| "null".to_string()),
        };
        if links.iter().all(|(known_key, _)| *known_key != key) {
            links.push((
                key,
                Link {
                    title: row.title.clone(),
                    number: row.number,
                    url: without_anchor(url),
                },
            ));
        }
    }
    let links = links.into_iter().map(|(_, link)| link).collect();
    (state, ReportData { known, rows, links })
}

fn capital(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn by(actor: &str, text: &str) -> String {
    match actor.is_empty() {
        true => capital(text),
        false => format!("@{actor} {text}"),
    }
}

fn line_of(event: &Event) -> String {
    let line = event.line.flatten().map_or("null".to_string(), |line| line.to_string());
    format!("{}:{line}", event.path.as_deref().unwrap_or_default())
}

pub fn sentence(event: &Event) -> String {
    let actor = event.actor.as_str();
    let detail = event.detail.as_str();
    match event.kind {
        EventKind::Todo => match TodoReason::from(detail) {
            TodoReason::ReviewRequested => by(actor, "requested your review"),
            TodoReason::Mentioned => by(actor, "mentioned you"),
            TodoReason::ApprovalRequired => by(actor, "requested your approval"),
            reason @ (TodoReason::Assigned | TodoReason::Other(_)) => {
                let text = reason.as_str().replace('_', " ");
                match actor.is_empty() {
                    true => capital(&text),
                    false => format!("@{actor}: {text}"),
                }
            }
        },
        EventKind::Comment if event.is_hub_comment() => by(actor, &format!("commented: \"{detail}\"")),
        EventKind::Comment | EventKind::Unaddressed => match event.path {
            Some(_) => by(actor, &format!("on {}: \"{detail}\"", line_of(event))),
            None => format!("@{actor}: \"{detail}\""),
        },
        EventKind::OwnComment => match event.path {
            Some(_) => format!("Your comment on {}: \"{detail}\"", line_of(event)),
            None => format!("Your comment: \"{detail}\""),
        },
        EventKind::Reaction => by(actor, &format!("reacted {detail}")),
        EventKind::Opened => by(actor, "opened a PR"),
        EventKind::TrunkFailed => failed(event),
        EventKind::Ci if event.jobs.is_some() => failed(event),
        EventKind::Ci => "CI passed".to_string(),
        EventKind::Approved => by(actor, "approved"),
        EventKind::Unapproved => by(actor, "removed the approval"),
        EventKind::Assigned => "You are an assignee".to_string(),
        EventKind::Unassigned => "You are not an assignee".to_string(),
        EventKind::Conflict => "Merge conflict".to_string(),
        EventKind::NoCi => "CI needed".to_string(),
        EventKind::Mergeable if detail.is_empty() => "Ready to merge".to_string(),
        EventKind::Mergeable => format!("Ready to merge, {detail}"),
        EventKind::Merged => "Merged".to_string(),
        EventKind::Closed => "Closed".to_string(),
        EventKind::Draft => by(actor, "marked it as draft"),
        EventKind::Ready => by(actor, "marked it as ready"),
        EventKind::Title => by(actor, "changed the title"),
        EventKind::Description => by(actor, "changed the description"),
        EventKind::Labels => by(actor, "changed the labels"),
        EventKind::Pushed => "New commits".to_string(),
        EventKind::Resolved => by(actor, "resolved your thread"),
        EventKind::PullBlocked => format!("Pull blocked: {detail}"),
        EventKind::Notice => format!("Notice: {detail}"),
        EventKind::Scheduled => format!("Route {} at {detail}", event.route.as_deref().unwrap_or_default()),
    }
}

fn failed(event: &Event) -> String {
    match event.jobs.as_deref().unwrap_or_default() {
        [] => "CI failed".to_string(),
        jobs => format!("CI failed: {}", jobs.join(", ")),
    }
}

fn cell(text: &str) -> String {
    short(text).replace('|', "\\|")
}

/// One line of 200 characters at most.
pub(crate) fn short(text: &str) -> String {
    let one_line = one_line(text);
    match one_line.chars().count() > 200 {
        true => one_line.chars().take(197).collect::<String>() + "...",
        false => one_line,
    }
}

pub(crate) fn one_line(text: &str) -> String {
    let mut one_line = String::new();
    let mut in_break = false;
    for char in text.chars() {
        match (char == '\r' || char == '\n', in_break) {
            (true, true) => {}
            (true, false) => one_line.push(' '),
            (false, _) => one_line.push(char),
        }
        in_break = char == '\r' || char == '\n';
    }
    one_line
}

pub(crate) fn what(row: &Row) -> String {
    let since = match row.since {
        Some(time) => {
            let (hour, minute, _) = local_time(time);
            format!("Since {hour:02}:{minute:02}: ")
        }
        None => String::new(),
    };
    since + &row_text(row)
}

pub(crate) fn row_text(row: &Row) -> String {
    match (&row.what, &row.event) {
        (Some(what), _) => what.clone(),
        (None, Some(event)) => sentence(event),
        (None, None) => String::new(),
    }
}

fn pad(text: &str, width: usize) -> String {
    let length = text.chars().count();
    text.to_string() + &" ".repeat(width.saturating_sub(length))
}

fn table(header: &[&str], rows: &[Vec<String>]) -> Vec<String> {
    let all: Vec<Vec<String>> = std::iter::once(header.iter().map(|text| text.to_string()).collect())
        .chain(rows.iter().cloned())
        .collect();
    let widths: Vec<usize> = (0..header.len())
        .map(|column| {
            all.iter()
                .map(|row| row[column].chars().count())
                .max()
                .unwrap_or(0)
                .max(3)
        })
        .collect();
    let line = |row: &Vec<String>| {
        let cells: Vec<String> = row.iter().zip(&widths).map(|(text, width)| pad(text, *width)).collect();
        format!("| {} |", cells.join(" | "))
    };
    let dashes: Vec<String> = widths.iter().map(|width| "-".repeat(*width)).collect();
    let mut lines = vec![line(&all[0]), format!("| {} |", dashes.join(" | "))];
    lines.extend(all[1..].iter().map(line));
    lines
}

fn title_text(title: &Option<String>) -> String {
    title.clone().unwrap_or_else(|| "null".to_string())
}

fn work_table(rows: &[&Row]) -> Vec<String> {
    let cells: Vec<Vec<String>> = rows
        .iter()
        .map(|row| {
            vec![
                row.n.to_string(),
                row.section.label().to_string(),
                cell(&what(row)),
                cell(&row.result),
            ]
        })
        .collect();
    table(&["#", "Section", "What happened", "Proposal or result"], &cells)
}

pub fn render(role: Role, time: &str, prs: &[u64], data: &ReportData, forge: ForgeKind) -> String {
    let prefix = forge.pr_prefix();
    let mut lines = vec![time.to_string()];
    match role {
        Role::Hub => {
            if data.rows.is_empty() {
                return time.to_string();
            }
            let cells: Vec<Vec<String>> = data
                .rows
                .iter()
                .map(|row| {
                    vec![
                        row.n.to_string(),
                        row.section.label().to_string(),
                        cell(row.title.as_deref().unwrap_or_default()),
                        cell(&what(row)),
                        cell(&row.result),
                    ]
                })
                .collect();
            lines.push(String::new());
            lines.extend(table(
                &["#", "Section", "PR", "What happened", "Proposal or result"],
                &cells,
            ));
            lines.push(String::new());
            for link in &data.links {
                lines.push(match link.number {
                    Some(number) => format!("- {} ({prefix}{number}) {}", title_text(&link.title), link.url),
                    None => format!("- {} {}", title_text(&link.title), link.url),
                });
            }
        }
        Role::Mine | Role::Theirs | Role::Bot => {
            // A watch with no `--pr` list reports each PR that the check knows.
            let known: Vec<u64> = data.known.keys().copied().collect();
            let prs = if prs.is_empty() { known.as_slice() } else { prs };
            for number in prs {
                let pr_rows: Vec<&Row> = data.rows.iter().filter(|row| row.number == Some(*number)).collect();
                let pr = data.known.get(number).cloned().unwrap_or_default();
                if pr_rows.is_empty() && pr.title.is_none() {
                    continue;
                }
                lines.push(String::new());
                let url = pr
                    .url
                    .filter(|url| !url.is_empty())
                    .map(|url| format!(" {url}"))
                    .unwrap_or_default();
                lines.push(format!("{} ({prefix}{number}){url}", title_text(&pr.title)));
                if !pr_rows.is_empty() {
                    lines.push(String::new());
                    lines.extend(work_table(&pr_rows));
                }
            }
            let other: Vec<&Row> = data
                .rows
                .iter()
                .filter(|row| !row.number.is_some_and(|number| prs.contains(&number)))
                .collect();
            if !other.is_empty() {
                lines.push(String::new());
                lines.extend(work_table(&other));
            }
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::items::assign_rows;
    use crate::forge::ci::CiStatus;

    const PR_URL: &str = "https://gitlab.example.com/app/-/merge_requests";
    const PL_URL: &str = "https://gitlab.example.com/app/-/pipelines";

    fn input(json: &str) -> ReportInput {
        serde_json::from_str(json).unwrap()
    }

    fn pr_event(kind: EventKind, number: u64, actor: &str, detail: &str, url: &str) -> Event {
        Event::new(kind, Some(number), Some("Add foo"), url, actor, detail, "b")
    }

    #[test]
    fn report_input_with_the_old_field_close_is_an_error() {
        let error = serde_json::from_str::<ReportInput>(r#"{"close": ["1"]}"#).unwrap_err();

        assert!(error.to_string().contains("close"), "{error}");
    }

    #[test]
    fn mergeable_row_gives_the_open_thread_count() {
        let with_threads = pr_event(EventKind::Mergeable, 5, "", "2 open threads", "u");
        let without_threads = pr_event(EventKind::Mergeable, 5, "", "", "u");

        assert_eq!(sentence(&with_threads), "Ready to merge, 2 open threads");
        assert_eq!(sentence(&without_threads), "Ready to merge");
    }

    #[test]
    fn only_the_comment_of_the_hub_check_has_a_verb_in_its_sentence() {
        let comment = |item: &str| Event {
            item: Some(item.to_string()),
            ..Event::new(EventKind::Comment, Some(5), Some("T"), "u", "anna", "Why?", "b")
        };

        assert_eq!(sentence(&comment("comment:7")), "@anna commented: \"Why?\"");
        assert_eq!(sentence(&comment("thread:d1")), "@anna: \"Why?\"");
    }

    #[test]
    fn sentence_of_a_blocked_pull_has_the_reason() {
        let event = Event::new(
            EventKind::PullBlocked,
            None,
            None,
            "",
            "",
            "the main worktree has changes in tracked files",
            "main",
        );

        assert_eq!(
            sentence(&event),
            "Pull blocked: the main worktree has changes in tracked files"
        );
    }

    #[test]
    fn opened_row_does_not_call_each_pr_a_bump() {
        let event = pr_event(EventKind::Opened, 7, "anna", "opened", "u/7");

        assert_eq!(sentence(&event), "@anna opened a PR");
    }

    #[test]
    fn scheduled_row_shows_the_route_and_the_time() {
        let event = Event::scheduled("mine", "2027-01-04 09:00");

        assert_eq!(sentence(&event), "Route mine at 2027-01-04 09:00");
    }

    #[test]
    fn notice_row_shows_the_detail() {
        let event = Event::new(EventKind::Notice, None, None, "", "", "GraphQL off: x.", "");

        assert_eq!(sentence(&event), "Notice: GraphQL off: x.");
    }

    #[test]
    fn report_of_the_hub_is_one_table_with_pr_column() {
        let todo = Event {
            item: Some("todo:11".to_string()),
            ..pr_event(EventKind::Todo, 5, "anna", "review_requested", &format!("{PR_URL}/5"))
        };
        let failed = Event {
            previous: Some(Some(CiStatus::Passed)),
            item: Some("trunk-failed:develop".to_string()),
            jobs: Some(vec!["unit-tests".to_string()]),
            ..Event::new(
                EventKind::TrunkFailed,
                None,
                None,
                &format!("{PL_URL}/88123"),
                "",
                "CI 88123 failed",
                "develop",
            )
        };
        let reaction = pr_event(
            EventKind::Reaction,
            5,
            "bob",
            ":tada: on your comment",
            &format!("{PR_URL}/5#note_7"),
        );
        let mut items = Items::default();
        let delivery = assign_rows(&mut items, vec![todo, failed, reaction], 100);
        let (items, data) = build_report(
            &input(r#"{"cells": {"2": "Retried, 1 of 2"}, "agent": ["2"]}"#),
            &items,
            &delivery,
            &BTreeMap::new(),
            200,
        );
        assert_eq!(
            render(Role::Hub, "10:00", &[], &data, ForgeKind::Gitlab),
            format!(
                "10:00

| #   | Section   | PR      | What happened                       | Proposal or result |
| --- | --------- | ------- | ----------------------------------- | ------------------ |
| 1   | Needs you | Add foo | @anna requested your review         |                    |
| 2   | Agent     | develop | CI failed: unit-tests               | Retried, 1 of 2    |
| 3   | Info      | Add foo | @bob reacted :tada: on your comment |                    |

- Add foo (!5) {PR_URL}/5
- develop {PL_URL}/88123"
            )
        );
        let pending: Vec<&str> = items.items.iter().map(|item| item.item.as_str()).collect();
        assert_eq!(pending, vec!["todo:11"]);
    }

    #[test]
    fn report_of_an_author_is_one_table_for_each_pr_with_title_and_url() {
        let delivery = vec![RowEvent {
            event: pr_event(EventKind::Approved, 5, "anna", "approved", "u"),
            row: 1,
        }];
        let titles = BTreeMap::from([(5, "Add foo".to_string()), (6, "Add bar".to_string())]);
        let (_, data) = build_report(&input("{}"), &Items::default(), &delivery, &titles, 200);
        assert_eq!(
            render(Role::Mine, "10:00", &[5, 6], &data, ForgeKind::Gitlab),
            "10:00

Add foo (!5) u

| #   | Section | What happened  | Proposal or result |
| --- | ------- | -------------- | ------------------ |
| 1   | Info    | @anna approved |                    |

Add bar (!6)"
        );
    }

    #[test]
    fn report_of_an_author_with_no_pr_list_has_a_table_for_each_known_pr() {
        let delivery = vec![RowEvent {
            event: pr_event(EventKind::Approved, 5, "anna", "approved", "u"),
            row: 1,
        }];
        let titles = BTreeMap::from([(10, "Add bar".to_string()), (5, "Add foo".to_string())]);
        let (_, data) = build_report(&input("{}"), &Items::default(), &delivery, &titles, 200);

        assert_eq!(
            render(Role::Mine, "10:00", &[], &data, ForgeKind::Gitlab),
            render(Role::Mine, "10:00", &[5, 10], &data, ForgeKind::Gitlab)
        );
        assert_ne!(render(Role::Mine, "10:00", &[], &data, ForgeKind::Gitlab), "10:00");
    }

    #[test]
    fn report_dismiss_keeps_the_item_of_a_blocked_pull() {
        let mut items = Items::default();
        let blocked = Event {
            item: Some("pull:main".to_string()),
            ..Event::new(EventKind::PullBlocked, None, None, "", "", "changes", "main")
        };
        assign_rows(&mut items, vec![blocked], 100);

        let (items, _) = build_report(
            &input(r#"{"dismiss": ["1"], "agent": ["1"]}"#),
            &items,
            &[],
            &BTreeMap::new(),
            200,
        );

        assert_eq!(items.items.len(), 1, "only a fast-forward removes it");
    }

    #[test]
    fn report_shows_a_pull_item_in_agent_one_time() {
        let mut items = Items::default();
        let blocked = Event {
            item: Some("pull:main".to_string()),
            ..Event::new(EventKind::PullBlocked, None, None, "", "", "changes", "main")
        };
        assign_rows(&mut items, vec![blocked], 100);

        let (_, data) = build_report(&input(r#"{"agent": ["1"]}"#), &items, &[], &BTreeMap::new(), 200);

        assert_eq!(data.rows.iter().filter(|row| row.n == 1).count(), 1);
    }

    #[test]
    fn report_add_needs_opens_an_agent_item_with_a_new_number() {
        let items = Items {
            next: 4,
            items: Vec::new(),
        };
        let add = r#"{"add": [{"section": "needs", "number": 5, "what": "Fix waits", "result": "Ask the agent"}]}"#;
        let (items, data) = build_report(&input(add), &items, &[], &BTreeMap::new(), 200);
        assert_eq!(items.next, 5);
        let item = &items.items[0];
        assert_eq!((item.n, item.item.as_str(), item.owner), (4, "agent:4", Owner::Agent));
        assert_eq!(
            (item.what.as_deref(), item.result.as_deref(), item.since),
            (Some("Fix waits"), Some("Ask the agent"), Some(200))
        );
        assert_eq!(data.rows[0].section, RowSection::NeedsYou);
        assert_eq!(data.rows[0].since, None);
    }

    #[test]
    fn report_repeats_unaddressed_lines_without_resetting_since() {
        let thread = Item {
            n: 1,
            item: "thread:d1".to_string(),
            owner: Owner::Daemon,
            number: Some(5),
            title: Some("Add foo".to_string()),
            url: Some("u".to_string()),
            what: None,
            result: None,
            since: Some(100),
            event: Some(pr_event(EventKind::Comment, 5, "anna", "Why?", "u")),
        };
        let items = Items {
            next: 3,
            items: vec![thread],
        };
        let unaddressed = Event {
            item: Some("thread:d1".to_string()),
            ..pr_event(EventKind::Unaddressed, 5, "anna", "Why?", "u")
        };
        let delivery = vec![
            RowEvent {
                event: pr_event(EventKind::Approved, 5, "carl", "approved", "u"),
                row: 2,
            },
            RowEvent {
                event: unaddressed,
                row: 1,
            },
        ];
        let (items, data) = build_report(&input("{}"), &items, &delivery, &BTreeMap::new(), 200);
        assert_eq!(items.items[0].since, Some(100));
        assert_eq!((data.rows[0].n, data.rows[0].since), (1, Some(100)));
        assert_eq!(data.rows.len(), 2);
    }
}
