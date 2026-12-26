//! The format of the branch names of a repo, and the ticket ids in them.

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::config::fill;
use crate::core::worktrees::Work;
use crate::view::Ticket;

const TICKET_ID: &str = "{ticket-id}";
const SLUG: &str = "{slug}";

/// A template with the variables `ticket-id` and `slug`. The methods need a format that `check`
/// accepts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BranchFormat(String);

impl BranchFormat {
    pub fn check(&self) -> Result<(), String> {
        self.filled("", "").map_err(|error| error.text)?;
        let count = |variable: &str| self.0.matches(variable).count();
        match (count(SLUG), count(TICKET_ID)) {
            (1, 0 | 1) => Ok(()),
            (1, _) => Err(format!("has {TICKET_ID} more than one time")),
            _ => Err(format!("needs {SLUG} exactly one time")),
        }
    }

    pub fn has_ticket_id(&self) -> bool {
        self.0.contains(TICKET_ID)
    }

    /// With no ticket id for a format that has one, the name is only the slug.
    pub fn name(&self, ticket_id: Option<&str>, slug: &str) -> String {
        match (ticket_id, self.has_ticket_id()) {
            (None, true) => slug.to_string(),
            (_, _) => self.filled(ticket_id.unwrap_or_default(), slug).unwrap_or_default(),
        }
    }

    /// A glob for the branches with a slug that matches the glob `slug`.
    pub fn glob(&self, slug: &str) -> String {
        self.filled("*", slug).unwrap_or_default()
    }

    fn filled(&self, ticket_id: &str, slug: &str) -> Result<String, crate::config::ConfigError> {
        fill(&self.0, &[("ticket-id", ticket_id), ("slug", slug)])
    }

    /// Matches a full branch name, with the ticket id in group 1.
    fn regex(&self) -> Option<Regex> {
        if !self.has_ticket_id() {
            return None;
        }
        let pattern = regex::escape(&self.0)
            .replace(&regex::escape(TICKET_ID), "([A-Z][A-Z0-9]+-[0-9]+)")
            .replace(&regex::escape(SLUG), ".+");
        Regex::new(&format!("^{pattern}$")).ok()
    }
}

pub struct Tickets {
    branch_regex: Option<Regex>,
    placeholder: Option<String>,
    url: Option<String>,
}

impl Tickets {
    pub fn new(format: &BranchFormat, placeholder: Option<String>, url: Option<String>) -> Tickets {
        Tickets {
            branch_regex: format.regex(),
            placeholder,
            url,
        }
    }

    pub fn id_of(&self, work: Option<&Work>, branch: Option<&str>) -> Option<String> {
        self.saved_id(work).or_else(|| self.id_in(branch?))
    }

    pub fn saved_id(&self, work: Option<&Work>) -> Option<String> {
        work?.ticket.clone().filter(|id| !self.is_placeholder(id))
    }

    /// The id that `ticket_title` of the work belongs to.
    pub fn title_id(&self, work: &Work) -> Option<String> {
        let in_branch = || self.id_in(work.branches.first()?);
        work.ticket.clone().or_else(in_branch)
    }

    fn id_in(&self, branch: &str) -> Option<String> {
        let id = self.branch_regex.as_ref()?.captures(branch)?[1].to_string();
        (!self.is_placeholder(&id)).then_some(id)
    }

    fn is_placeholder(&self, id: &str) -> bool {
        self.placeholder.as_deref() == Some(id)
    }

    pub fn ticket(&self, id: String, title: Option<String>) -> Ticket {
        let url = self.url.as_ref().and_then(|url| fill(url, &[("id", &id)]).ok());
        Ticket { id, title, url }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn format(text: &str) -> BranchFormat {
        BranchFormat(text.to_string())
    }

    #[test]
    fn name_has_the_ticket_id_only_if_the_format_and_the_call_have_it() {
        assert_eq!(format("{ticket-id}/{slug}").name(Some("ABC-1"), "login"), "ABC-1/login");
        assert_eq!(format("{slug}-{ticket-id}").name(Some("ABC-1"), "login"), "login-ABC-1");
        assert_eq!(format("{ticket-id}/{slug}").name(None, "login"), "login");
        assert_eq!(format("{slug}").name(Some("ABC-1"), "login"), "login");
        assert_eq!(format("alex/{slug}").name(None, "login"), "alex/login");
    }

    #[test]
    fn glob_has_any_ticket_id() {
        assert_eq!(format("{ticket-id}/{slug}").glob("debug-*"), "*/debug-*");
        assert_eq!(format("{slug}").glob("debug-*"), "debug-*");
    }

    #[test]
    fn id_of_a_branch_needs_the_full_format() {
        let id_in = |text: &str, branch: &str| {
            let tickets = Tickets::new(&format(text), Some("ABC-0".to_string()), None);
            tickets.id_of(None, Some(branch))
        };

        assert_eq!(id_in("{ticket-id}/{slug}", "ABC-123/login").as_deref(), Some("ABC-123"));
        assert_eq!(id_in("{ticket-id}/{slug}", "feature/login"), None);
        assert_eq!(id_in("{ticket-id}/{slug}", "fix-UTF-8-parsing"), None);
        assert_eq!(id_in("{ticket-id}/{slug}", "alex/ABC-123/login"), None);
        assert_eq!(id_in("{ticket-id}/{slug}", "abc-123/login"), None);
        assert_eq!(id_in("{ticket-id}/{slug}", "ABC-0/login"), None);
        assert_eq!(id_in("{slug}-{ticket-id}", "login-ABC-123").as_deref(), Some("ABC-123"));
        assert_eq!(id_in("{slug}.{ticket-id}", "login-ABC-123"), None);
        assert_eq!(id_in("{slug}", "ABC-123/login"), None);
    }
}
