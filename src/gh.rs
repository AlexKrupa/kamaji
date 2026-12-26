//! The calls of `gh api` to github.com.

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::{Mutex, PoisonError};

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::sync::Semaphore;

use crate::interval::is_network_error;
use crate::platform::{local_time, now_seconds};

/// Each one has its own rate limit. GitHub counts all calls of the user, also those of other programs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Resource {
    Graphql,
    Rest,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Budget {
    limit: u64,
    remaining: u64,
    reset_at: i64,
    /// GitHub refused a call. Until this time, no call starts.
    refused_until: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ApiError {
    /// No login, a bad token, or a token with no access.
    Access(String),
    RateLimited {
        until: i64,
        text: String,
    },
    /// GitHub stopped a query that needs too long: a smaller one can pass.
    TooLarge(String),
    NotFound(String),
    /// The call conflicts with the state of its object, for example a retry of an active run.
    Refused(String),
    Network(String),
    Other(String),
}

/// How the limit of the hour changes the next rounds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Throttle {
    None,
    /// Few points are left until this time.
    Slow(i64),
    /// GitHub refuses each call until this time.
    Stop(i64),
}

pub struct Gh {
    limit: Semaphore,
    budgets: Mutex<HashMap<Resource, Budget>>,
}

impl Default for Gh {
    fn default() -> Gh {
        Gh {
            limit: Semaphore::new(8),
            budgets: Mutex::default(),
        }
    }
}

struct Reply {
    status: u16,
    /// The names are in lower case.
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

impl Reply {
    /// The output of `gh api --include`. None if `gh` printed no response.
    fn parse(output: &[u8]) -> Option<Reply> {
        let mut rest = output;
        let mut next_line = || {
            let end = rest.iter().position(|byte| *byte == b'\n')?;
            let line = String::from_utf8_lossy(&rest[..end]).trim_end().to_string();
            rest = &rest[end + 1..];
            Some(line)
        };
        let status_line = next_line().filter(|line| line.starts_with("HTTP/"))?;
        let status = status_line.split(' ').nth(1)?.parse().ok()?;
        let mut headers = HashMap::new();
        while let Some(line) = next_line().filter(|line| !line.is_empty()) {
            if let Some((name, value)) = line.split_once(": ") {
                headers.insert(name.to_ascii_lowercase(), value.to_string());
            }
        }
        Some(Reply {
            status,
            headers,
            body: rest.to_vec(),
        })
    }

    fn number(&self, name: &str) -> Option<i64> {
        self.headers.get(name)?.parse().ok()
    }

    fn message(&self) -> String {
        serde_json::from_slice::<Value>(&self.body)
            .ok()
            .and_then(|body| Some(body["message"].as_str()?.to_string()))
            .unwrap_or_default()
    }
}

/// The texts of a 403 for a token or an account with no access. Another 403 is about the object.
const ACCESS_TEXTS: &[&str] = &[
    "Resource not accessible by",
    "SAML",
    "Must have admin rights",
    "organization has enabled or enforced",
    "forbids access via",
];

fn rate_limited(until: i64) -> ApiError {
    let (hour, minute, _) = local_time(until);
    ApiError::RateLimited {
        until,
        text: format!("the rate limit of GitHub is reached, until {hour:02}:{minute:02}"),
    }
}

const SECONDARY_LIMIT: &str = "secondary rate limit";

/// The end of the wait after a refused call. GitHub asks for a wait of at least one minute.
fn secondary_limit_end(reply: &Reply, now: i64) -> i64 {
    now + reply.number("retry-after").unwrap_or(60)
}

/// `now` is a Unix time.
fn classify(call: &str, reply: &Reply, now: i64) -> Option<ApiError> {
    let message = reply.message();
    let text = format!("{call}: HTTP {}: {message}", reply.status);
    let refused_until = || {
        let reset = reply
            .number("x-ratelimit-reset")
            .filter(|_| reply.number("x-ratelimit-remaining") == Some(0));
        let retry = reply.number("retry-after").map(|seconds| now + seconds);
        let secondary = message
            .contains(SECONDARY_LIMIT)
            .then(|| secondary_limit_end(reply, now));
        retry.or(reset).or(secondary)
    };
    match reply.status {
        200..=299 => None,
        401 => Some(ApiError::Access(format!("{text}. Run `gh auth login`"))),
        403 | 429 => Some(match refused_until() {
            Some(until) => rate_limited(until),
            None if ACCESS_TEXTS.iter().any(|known| message.contains(known)) => ApiError::Access(text),
            None => ApiError::Refused(text),
        }),
        404 => Some(ApiError::NotFound(format!("{call}: not found, or no access"))),
        502 | 504 => Some(ApiError::TooLarge(text)),
        500..=599 => Some(ApiError::Network(text)),
        _ => Some(ApiError::Other(text)),
    }
}

/// An error with no response.
fn classify_failure(call: &str, exit_code: Option<i32>, stderr: &str) -> ApiError {
    let text = stderr.trim().replace('\n', " ");
    // The exit code of `gh` with no login.
    if exit_code == Some(4) {
        return ApiError::Access("gh is not logged in to github.com. Run `gh auth login`".to_string());
    }
    match is_network_error(&text) {
        true => ApiError::Network(format!("{call}: {text}")),
        false => ApiError::Other(format!("{call}: {text}")),
    }
}

#[derive(Deserialize)]
struct Answer {
    data: Option<Value>,
    #[serde(default)]
    errors: Vec<AnswerError>,
}

#[derive(Deserialize)]
struct AnswerError {
    #[serde(default, rename = "type")]
    kind: String,
    message: String,
}

/// An answer can have data and errors, for example with one unknown PR. The data is then usable.
fn answer<T: DeserializeOwned>(call: &str, reply: &Reply, now: i64) -> Result<T, ApiError> {
    let bad = |error: serde_json::Error| ApiError::Other(format!("{call}: unexpected JSON: {error}"));
    let answer: Answer = serde_json::from_slice(&reply.body).map_err(bad)?;
    let has = |kind: &str| answer.errors.iter().any(|error| error.kind == kind);
    let of_reply = reply.message();
    let errors = answer.errors.iter().map(|error| error.message.as_str());
    let messages: Vec<&str> = errors
        .chain([of_reply.as_str()])
        .filter(|text| !text.is_empty())
        .collect();
    let text = format!("{call}: {}", messages.join("; "));
    // GitHub can give this limit with the status 200.
    if messages.iter().any(|message| message.contains(SECONDARY_LIMIT)) {
        return Err(rate_limited(secondary_limit_end(reply, now)));
    }
    if has("RATE_LIMITED") || has("RATE_LIMIT") {
        return Err(rate_limited(reply.number("x-ratelimit-reset").unwrap_or(now + 60)));
    }
    if has("FORBIDDEN") || has("INSUFFICIENT_SCOPES") {
        return Err(ApiError::Access(text));
    }
    // An error with no type is a fault or a timeout of GitHub. The data then has a null for the PR,
    // as for an unknown PR.
    if answer.errors.iter().any(|error| error.kind != "NOT_FOUND") {
        return Err(ApiError::TooLarge(text));
    }
    let data = answer.data.filter(|data| !data.is_null());
    match data.map(serde_json::from_value) {
        Some(Ok(data)) => Ok(data),
        // With an unknown repo, the whole `repository` is null.
        Some(Err(_)) | None if has("NOT_FOUND") => Err(ApiError::NotFound(text)),
        Some(Err(error)) => Err(bad(error)),
        None => Err(ApiError::Other(text)),
    }
}

impl Gh {
    pub async fn graphql<T: DeserializeOwned>(&self, query: &str, variables: Value) -> Result<T, ApiError> {
        let name = query.split(['(', ' ', '{']).nth(1).unwrap_or_default();
        let call = format!("graphql {name}");
        let body = json!({"query": query, "variables": variables}).to_string();
        let reply = self
            .call(Resource::Graphql, &call, &["graphql", "--input", "-"], &body)
            .await?;
        let now = now_seconds();
        let result = answer(&call, &reply, now);
        self.note_refusal(Resource::Graphql, result.as_ref().err());
        result
    }

    /// `gh` prints no log with escape sequences without the flag, and an old `gh` does not know it.
    pub async fn get_log(&self, path: &str) -> Result<Vec<u8>, ApiError> {
        let args = [path, "--allow-escape-sequences"];
        Ok(self.call(Resource::Rest, path, &args, "").await?.body)
    }

    pub async fn get_json<T: DeserializeOwned>(&self, path: &str) -> Result<T, ApiError> {
        let body = self.call(Resource::Rest, path, &[path], "").await?.body;
        serde_json::from_slice(&body).map_err(|error| ApiError::Other(format!("{path}: unexpected JSON: {error}")))
    }

    pub async fn post(&self, path: &str) -> Result<(), ApiError> {
        let args = [path, "--method", "POST"];
        self.call(Resource::Rest, path, &args, "").await.map(|_| ())
    }

    /// Of the GraphQL points, which the forge rounds use.
    pub fn throttle(&self, now: i64) -> Throttle {
        let budget = self.budget(Resource::Graphql);
        if budget.refused_until > now {
            return Throttle::Stop(budget.refused_until);
        }
        match budget.reset_at > now && budget.remaining * 5 < budget.limit {
            true => Throttle::Slow(budget.reset_at),
            false => Throttle::None,
        }
    }

    fn budget(&self, resource: Resource) -> Budget {
        let budgets = self.budgets.lock().unwrap_or_else(PoisonError::into_inner);
        budgets.get(&resource).copied().unwrap_or_default()
    }

    fn update_budget(&self, resource: Resource, change: impl FnOnce(&mut Budget)) {
        let mut budgets = self.budgets.lock().unwrap_or_else(PoisonError::into_inner);
        change(budgets.entry(resource).or_default());
    }

    fn note_refusal(&self, resource: Resource, error: Option<&ApiError>) {
        if let Some(ApiError::RateLimited { until, .. }) = error {
            self.update_budget(resource, |budget| budget.refused_until = *until);
        }
    }

    async fn call(&self, resource: Resource, name: &str, args: &[&str], input: &str) -> Result<Reply, ApiError> {
        let _permit = self.limit.acquire().await.expect("the semaphore is never closed");
        let refused_until = self.budget(resource).refused_until;
        if refused_until > now_seconds() {
            return Err(rate_limited(refused_until));
        }
        let output = run(args, input).await.map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => ApiError::Access("gh is not installed".to_string()),
            _ => ApiError::Other(format!("{name}: {error}")),
        })?;
        let Some(reply) = Reply::parse(&output.stdout) else {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(classify_failure(name, output.status.code(), &stderr));
        };
        if let (Some(limit), Some(remaining), Some(reset_at)) = (
            reply.number("x-ratelimit-limit"),
            reply.number("x-ratelimit-remaining"),
            reply.number("x-ratelimit-reset"),
        ) {
            self.update_budget(resource, |budget| {
                budget.limit = limit as u64;
                budget.remaining = remaining as u64;
                budget.reset_at = reset_at;
            });
        }
        match classify(name, &reply, now_seconds()) {
            Some(error) => {
                self.note_refusal(resource, Some(&error));
                Err(error)
            }
            None => Ok(reply),
        }
    }
}

/// A token of the session of the daemon start would replace the account of `gh`. With the other two,
/// `gh` prints hints for an agent.
pub fn remove_session_variables(command: &mut Command) {
    for name in ["GH_TOKEN", "GITHUB_TOKEN", "CLAUDECODE", "AI_AGENT"] {
        command.env_remove(name);
    }
}

async fn run(args: &[&str], input: &str) -> std::io::Result<std::process::Output> {
    let mut command = Command::new("gh");
    command
        .args(["api", "--hostname", "github.com", "--include"])
        .args(["--header", "X-GitHub-Api-Version: 2022-11-28"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    remove_session_variables(&mut command);
    let mut child = command.spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        // `gh` can end before it reads the input: its output has the error.
        let _ = stdin.write_all(input.as_bytes()).await;
    }
    child.wait_with_output().await
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_798_291_000;

    fn reply(status: u16, headers: &[(&str, &str)], body: &str) -> Reply {
        let headers: String = headers
            .iter()
            .map(|(name, value)| format!("{name}: {value}\r\n"))
            .collect();
        Reply::parse(format!("HTTP/2.0 {status} Text\n{headers}\r\n{body}").as_bytes()).unwrap()
    }

    fn error(status: u16, headers: &[(&str, &str)], message: &str) -> ApiError {
        let body = json!({"message": message}).to_string();
        classify("a/b", &reply(status, headers, &body), NOW).unwrap()
    }

    fn until(error: ApiError) -> i64 {
        match error {
            ApiError::RateLimited { until, .. } => until,
            other => panic!("no rate limit: {other:?}"),
        }
    }

    #[test]
    fn reply_has_the_status_the_headers_and_the_body_with_its_empty_lines() {
        let reply = reply(200, &[("X-Ratelimit-Remaining", "12")], "one\n\ntwo\n");

        assert_eq!(reply.status, 200);
        assert_eq!(reply.number("x-ratelimit-remaining"), Some(12));
        assert_eq!(reply.body, b"one\n\ntwo\n");
        assert!(Reply::parse(b"").is_none());
    }

    #[test]
    fn a_refused_call_waits_for_the_time_that_github_gives() {
        let reset = ("X-Ratelimit-Reset", "1798291444");
        let none_left = [("X-Ratelimit-Remaining", "0"), reset];

        assert_eq!(until(error(403, &none_left, "API rate limit exceeded")), 1_798_291_444);
        assert_eq!(
            until(error(429, &[("Retry-After", "30"), reset], "Slow down")),
            NOW + 30
        );
        let secondary = "You have exceeded a secondary rate limit";
        assert_eq!(
            until(error(403, &[("X-Ratelimit-Remaining", "9"), reset], secondary)),
            NOW + 60
        );
    }

    #[test]
    fn a_403_is_an_access_error_only_with_an_access_text() {
        let access = "Resource not accessible by personal access token";
        let active = "The workflow run containing this job is already running";

        assert!(matches!(error(403, &[], access), ApiError::Access(_)));
        assert!(matches!(error(403, &[], active), ApiError::Refused(_)));
        assert!(matches!(error(401, &[], "Bad credentials"), ApiError::Access(_)));
        assert!(matches!(error(404, &[], "Not Found"), ApiError::NotFound(_)));
        assert!(matches!(error(502, &[], ""), ApiError::TooLarge(_)));
        assert!(matches!(error(503, &[], ""), ApiError::Network(_)));
    }

    #[test]
    fn a_failure_with_no_response_gives_its_class() {
        let offline = "error connecting to api.github.com\ncheck your internet connection";

        assert!(matches!(
            classify_failure("a", Some(4), "To get started"),
            ApiError::Access(_)
        ));
        assert!(matches!(classify_failure("a", Some(1), offline), ApiError::Network(_)));
        assert!(matches!(classify_failure("a", Some(1), "bad flag"), ApiError::Other(_)));
    }

    fn graphql(body: Value) -> Result<Value, ApiError> {
        let headers = [("X-Ratelimit-Reset", "1798291444")];
        #[derive(Deserialize)]
        struct Data {
            repository: serde_json::Map<String, Value>,
        }
        answer::<Data>("graphql Base", &reply(200, &headers, &body.to_string()), NOW)
            .map(|data| Value::Object(data.repository))
    }

    fn typed_error(kind: &str, data: Value) -> Result<Value, ApiError> {
        graphql(json!({"data": data, "errors": [{"type": kind, "message": "M"}]}))
    }

    #[test]
    fn an_answer_with_one_unknown_pr_gives_the_other_prs() {
        let data = json!({"repository": {"p1": {"number": 1}, "p9": null}});

        let prs = typed_error("NOT_FOUND", data).unwrap();

        assert_eq!(prs, json!({"p1": {"number": 1}, "p9": null}));
    }

    #[test]
    fn a_fault_of_github_does_not_look_like_an_unknown_pr() {
        let data = json!({"repository": {"p1": {"number": 1}, "p9": null}});
        let fault = json!({"data": data, "errors": [{"message": "Something went wrong"}]});

        assert!(matches!(graphql(fault), Err(ApiError::TooLarge(_))));
    }

    #[test]
    fn an_answer_with_no_data_gives_the_class_of_its_error() {
        let class = |kind: &str| typed_error(kind, json!({"repository": null})).unwrap_err();

        assert_eq!(until(class("RATE_LIMITED")), 1_798_291_444);
        assert_eq!(until(class("RATE_LIMIT")), 1_798_291_444);
        assert!(matches!(class("RESOURCE_LIMITS_EXCEEDED"), ApiError::TooLarge(_)));
        assert!(matches!(class("FORBIDDEN"), ApiError::Access(_)));
        assert!(matches!(class("INSUFFICIENT_SCOPES"), ApiError::Access(_)));
        assert!(matches!(class("NOT_FOUND"), ApiError::NotFound(_)));
        assert!(matches!(graphql(json!({"data": null})), Err(ApiError::Other(_))));
    }

    #[test]
    fn a_secondary_limit_with_status_200_is_a_rate_limit() {
        let text = "You have exceeded a secondary rate limit";

        let as_error = graphql(json!({"data": null, "errors": [{"message": text}]})).unwrap_err();
        let as_message = graphql(json!({"message": text})).unwrap_err();

        assert_eq!([until(as_error), until(as_message)], [NOW + 60, NOW + 60]);
    }

    #[test]
    fn few_points_slow_the_rounds_and_a_refusal_stops_them() {
        let gh = Gh::default();
        assert_eq!(gh.throttle(NOW), Throttle::None);

        let points = |remaining: u64| {
            gh.update_budget(Resource::Graphql, |budget| {
                (budget.limit, budget.remaining, budget.reset_at) = (5000, remaining, NOW + 600);
            });
        };
        points(1000);
        assert_eq!(gh.throttle(NOW), Throttle::None);
        points(999);
        assert_eq!(gh.throttle(NOW), Throttle::Slow(NOW + 600));
        assert_eq!(gh.throttle(NOW + 600), Throttle::None);

        gh.note_refusal(Resource::Graphql, Some(&rate_limited(NOW + 60)));
        assert_eq!(gh.throttle(NOW), Throttle::Stop(NOW + 60));
        assert_eq!(gh.throttle(NOW + 60), Throttle::Slow(NOW + 600));
    }
}
