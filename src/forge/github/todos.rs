//! The to-dos of the user. GitHub has no list of them: a request and the later activity of the user
//! tell if one is open.

use super::hub::{HubBase, Request, Reviewer};
use super::prs::PrDetail;
use super::{Login, login};
use crate::forge::event::TodoReason;
use crate::forge::hub::{Todo, TodoPr};
use crate::platform::utc_milliseconds;

fn todo(pr: &HubBase, id: String, reason: TodoReason, actor: String, url: &str) -> Todo {
    Todo {
        id,
        reason,
        actor,
        pr: TodoPr {
            number: pr.number,
            title: pr.title.clone(),
            branch: pr.head_ref_name.clone(),
            author: Some(login(&pr.author)),
            draft: pr.is_draft,
        },
        url: url.to_string(),
    }
}

/// `pr` is in the search of the review requests, which can be some seconds old.
pub(super) fn review_request(pr: &HubBase, me: &str) -> Option<Todo> {
    let is_me = |reviewer: Option<&Reviewer>| reviewer.is_some_and(|user| user.login.as_deref() == Some(me));
    // The search also finds a request of a team of the user.
    let can_be_my_team = |reviewer: Option<&Reviewer>| reviewer.is_none_or(|reviewer| reviewer.kind == "Team");
    let mut open = pr.review_requests.iter().flat_map(|requests| &requests.nodes);
    open.find(|request| {
        let reviewer = request.requested_reviewer.as_ref();
        is_me(reviewer) || can_be_my_team(reviewer)
    })?;
    let actor_of = |matches: &dyn Fn(Option<&Reviewer>) -> bool| {
        pr.timeline_items.nodes.iter().rev().find_map(|item| match item {
            Request::Review {
                actor,
                requested_reviewer,
            } => matches(requested_reviewer.as_ref()).then_some(actor),
            Request::Assignment { .. } => None,
        })
    };
    let actor: &Option<Login> = actor_of(&is_me)
        .or_else(|| actor_of(&can_be_my_team))
        .unwrap_or(&pr.author);
    let id = format!("review-{}", pr.number);
    Some(todo(pr, id, TodoReason::ReviewRequested, login(actor), &pr.url))
}

/// Ends with a later comment, review, or reaction of the user.
pub(super) fn assignment(pr: &HubBase, detail: &PrDetail, me: &str) -> Option<Todo> {
    if !pr.assignees.nodes.iter().any(|user| user.login == me) {
        return None;
    }
    let newest = pr.timeline_items.nodes.iter().rev().find_map(|item| match item {
        Request::Assignment {
            created_at,
            actor,
            assignee,
        } => {
            let is_mine = assignee.as_ref()?.login.as_deref() == Some(me);
            is_mine.then_some((created_at, actor))
        }
        Request::Review { .. } => None,
    });
    let (time, actor) = newest.unwrap_or((&pr.created_at, &pr.author));
    if utc_milliseconds(time) <= detail.last_activity_ms(me) {
        return None;
    }
    let id = format!("assigned-{}", pr.number);
    Some(todo(pr, id, TodoReason::Assigned, login(actor), &pr.url))
}

/// The oldest mention without a later comment, review, or reaction of the user. A PR has at most one
/// to-do for its mentions. Mentions before `since_ms` do not count.
pub(super) fn mention(pr: &HubBase, detail: &PrDetail, me: &str, since_ms: i64) -> Option<Todo> {
    let answered_ms = detail.last_activity_ms(me).unwrap_or_default();
    let is_open = |time: i64| time >= since_ms && time > answered_ms;
    // The id is the same until the user answers, also when the oldest mention gets too old.
    let id = format!("mention-{}-{answered_ms}", pr.number);
    if is_open(utc_milliseconds(&pr.created_at).unwrap_or_default()) && is_mentioned(&pr.body, me) {
        return Some(todo(pr, id, TodoReason::Mentioned, login(&pr.author), &pr.url));
    }
    let comments = detail.shown_comments().into_iter().map(|shown| shown.comment);
    let mut open = comments.filter(|comment| comment.author != me && is_open(comment.order));
    let comment = open.find(|comment| is_mentioned(&comment.body, me))?;
    Some(todo(pr, id, TodoReason::Mentioned, comment.author, &comment.url))
}

/// `text` without the parts from `start` to `end`. A start with no end stays.
fn without(text: &str, start: &str, end: &str) -> String {
    let mut kept = String::new();
    let mut rest = text;
    while let Some((before, part)) = rest.split_once(start) {
        kept.push_str(before);
        kept.push(' ');
        rest = part.split_once(end).map_or(part, |(_, after)| after);
    }
    kept + rest
}

/// `text` without its code spans and code blocks. A span ends in its paragraph.
fn without_code(text: &str) -> String {
    let ticks = |text: &str| text.len() - text.trim_start_matches('`').len();
    let mut kept = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('`') {
        let (before, code) = rest.split_at(start);
        let (fence, after) = code.split_at(ticks(code));
        let scope = match fence.len() {
            1 | 2 => after.split("\n\n").next().unwrap_or(after),
            _ => after,
        };
        let mut closing = scope.match_indices(fence).map(|(index, _)| index);
        let end = closing.find(|index| !scope[..*index].ends_with('`') && ticks(&scope[*index..]) == fence.len());
        kept.push_str(before);
        kept.push(' ');
        rest = end.map_or(after, |end| &after[end + fence.len()..]);
    }
    kept + rest
}

/// As on GitHub: not in code, in a comment, in an email address, in a longer name, or in the name of
/// a team.
fn is_mentioned(text: &str, user: &str) -> bool {
    let is_word = |char: char| char.is_alphanumeric() || char == '_';
    let text = text.to_ascii_lowercase().replace("\r\n", "\n");
    let text = without(&without_code(&text), "<!--", "-->");
    let mention = format!("@{}", user.to_ascii_lowercase());
    text.match_indices(&mention).any(|(start, _)| {
        let rest = &text[start + mention.len()..];
        let ends_name = match rest.chars().next() {
            None => true,
            Some('-' | '/') => false,
            // The end of a sentence, and not a domain.
            Some('.') => !rest.trim_start_matches('.').starts_with(is_word),
            Some(char) => !is_word(char),
        };
        ends_name && !text[..start].ends_with(is_word)
    })
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    const MINUTE: i64 = 60_000;

    /// `minute` after `START`.
    fn time(minute: i64) -> String {
        format!("2026-12-01T10:{minute:02}:00Z")
    }

    fn start_ms() -> i64 {
        utc_milliseconds(&time(0)).unwrap()
    }

    /// A PR that `bob` opened at minute 1 and assigned to the user at minute 5.
    fn pr(body: &str) -> HubBase {
        serde_json::from_value(json!({
            "number": 5, "title": "T", "url": "u", "state": "OPEN", "isDraft": false, "body": body,
            "createdAt": time(1), "mergedAt": null, "closedAt": null, "headRefName": "foo",
            "author": {"login": "bob"}, "assignees": {"nodes": [{"login": "me"}]}, "reviewRequests": null,
            "timelineItems": {"nodes": [{"__typename": "AssignedEvent", "createdAt": time(5),
                "actor": {"login": "anna"}, "assignee": {"login": "me"}}]},
            "updatedAt": time(9), "totalCommentsCount": 0, "reviews": null, "reviewThreads": {"nodes": []}}))
        .unwrap()
    }

    fn comment(author: &str, minute: i64, body: &str) -> Value {
        json!({"fullDatabaseId": minute.to_string(), "url": format!("u#{minute}"), "body": body,
            "createdAt": time(minute), "publishedAt": time(minute), "author": {"login": author},
            "reactions": {"nodes": []}})
    }

    fn detail(change: impl FnOnce(&mut Value)) -> PrDetail {
        let mut detail = json!({
            "key": {"updated_at": "", "comment_count": 0, "review_count": 0, "resolved_threads": []},
            "body_editor": null, "reactions": [], "comments": [], "reviews": [], "threads": [], "timeline": []});
        change(&mut detail);
        serde_json::from_value(detail).unwrap()
    }

    fn reaction(user: &str, minute: i64) -> Value {
        json!({"content": "EYES", "createdAt": time(minute), "user": {"login": user}})
    }

    #[test]
    fn a_name_in_a_text_is_a_mention_only_as_on_github() {
        for text in [
            "@me",
            "cc @Me.",
            "(@me)",
            "@me, look",
            "ask @me...",
            "a\n@me\nb",
            "@me's PR",
            "`a` @me `b`",
            "a stray ` here\n\n@me and ` there",
            "```\ncode\n```\n@me",
            "<!-- hint --> @me",
        ] {
            assert!(is_mentioned(text, "me"), "{text}");
        }
        for text in [
            "me",
            "a@me.com",
            "@me.com",
            "@me-too",
            "@men",
            "@me_",
            "@me/team",
            "@org/me",
            "x_@me",
            "`@me`",
            "``a ` @me``",
            "```java\r\n\r\n@me\r\n```",
            "<!-- ask @me -->",
        ] {
            assert!(!is_mentioned(text, "me"), "{text}");
        }
        assert!(is_mentioned("@men and @me", "me"));
    }

    #[test]
    fn only_a_later_activity_of_the_user_ends_an_assignment() {
        type Change = fn(&mut Value, i64);
        let activities: [(&str, Change); 5] = [
            ("comment", |detail, at| {
                detail["comments"] = json!([comment("me", at, "Hi")])
            }),
            ("review with no text", |detail, at| {
                detail["reviews"] = json!([comment("me", at, "")])
            }),
            ("thread", |detail, at| {
                detail["threads"] = json!([{"id": "T", "isResolved": true, "path": "a", "line": 1,
                    "originalLine": 1, "resolvedBy": null,
                    "comments": {"pageInfo": {}, "nodes": [comment("me", at, "Hi")]}}]);
            }),
            ("reaction", |detail, at| {
                detail["reactions"] = json!([reaction("me", at)])
            }),
            ("reaction on a comment", |detail, at| {
                detail["comments"] = json!([comment("anna", 2, "Hi")]);
                detail["comments"][0]["reactions"]["nodes"] = json!([reaction("me", at)]);
            }),
        ];
        let is_open = |detail: PrDetail| assignment(&pr(""), &detail, "me").is_some();

        for (name, change) in activities {
            assert!(is_open(detail(|detail| change(detail, 4))), "{name} before");
            assert!(!is_open(detail(|detail| change(detail, 6))), "{name} after");
        }
        assert!(is_open(detail(|detail| {
            detail["comments"] = json!([comment("anna", 6, "Hi")]);
            detail["reactions"] = json!([reaction("anna", 7)]);
        })));
    }

    #[test]
    fn a_review_that_is_not_submitted_ends_nothing() {
        let detail = detail(|detail| {
            detail["reviews"] = json!([comment("me", 6, "Draft")]);
            detail["reviews"][0]["state"] = json!("PENDING");
        });

        assert!(assignment(&pr(""), &detail, "me").is_some());
    }

    #[test]
    fn the_oldest_mention_after_the_last_activity_of_the_user_counts() {
        let detail = detail(|detail| {
            detail["comments"] = json!([
                comment("anna", 2, "@me old"),
                comment("me", 3, "I ask @me"),
                comment("bob", 4, "no name"),
                comment("carol", 5, "@me first"),
                comment("anna", 6, "@me second"),
            ]);
        });

        let todo = mention(&pr("@me"), &detail, "me", start_ms()).unwrap();

        assert_eq!((todo.actor.as_str(), todo.url.as_str()), ("carol", "u#5"));
    }

    #[test]
    fn a_review_text_and_a_comment_on_a_line_can_have_a_mention() {
        let in_review = detail(|detail| detail["reviews"] = json!([comment("anna", 6, "@me")]));
        let in_thread = detail(|detail| {
            detail["threads"] = json!([{"id": "T", "isResolved": false, "path": "a", "line": 1,
                "originalLine": 1, "resolvedBy": null,
                "comments": {"pageInfo": {}, "nodes": [comment("anna", 6, "@me")]}}]);
        });

        for detail in [in_review, in_thread] {
            let todo = mention(&pr(""), &detail, "me", start_ms()).unwrap();
            assert_eq!((todo.actor.as_str(), todo.url.as_str()), ("anna", "u#6"));
        }
    }

    #[test]
    fn a_mention_that_gets_too_old_keeps_the_id_for_the_next_one() {
        let detail = detail(|detail| detail["comments"] = json!([comment("anna", 6, "@me")]));
        let at = |minute: i64| mention(&pr("@me"), &detail, "me", start_ms() + minute * MINUTE);

        let (first, second) = (at(0).unwrap(), at(3).unwrap());

        assert_eq!((first.actor.as_str(), second.actor.as_str()), ("bob", "anna"));
        assert_eq!(first.id, second.id);
        assert!(at(7).is_none());
    }
}
