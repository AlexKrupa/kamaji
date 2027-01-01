//! The config of kamaji: built-in defaults, then the user file, then the project file of the repo.
//! A project value replaces the user value for each key.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::core::artifacts::{ArtifactFolder, ArtifactFolders, HANDOFF, Scope, TaskCounter};
use crate::core::kind::PhaseList;
use crate::core::phase::Phase;
use crate::core::role::Role;
use crate::core::schedule::{Schedule, Schedules};
use crate::core::ticket::{BranchFormat, Tickets};
use crate::local::git;
use crate::paths::{absolute, home};

const DEFAULTS: &str = include_str!("../defaults.toml");

const BUILT_IN_ROUTES: [&str; 3] = ["review", "bump", "debug"];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub artifacts: Artifacts,
    pub bots: Bots,
    pub routes: Routes,
    pub branch: Branch,
    pub ticket: Ticket,
    pub workflow: Workflow,
    pub kinds: Kinds,
    pub phases: Phases,
    pub roles: Roles,
    pub skills: Skills,
}

impl Default for Config {
    fn default() -> Config {
        parse(defaults_table(), Path::new("")).expect("the built-in defaults are a valid config")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PrFiles {
    pub folder: PathBuf,
    /// A template with the variable `number`, then a glob.
    pub name: String,
}

impl Config {
    pub fn artifact_folders(&self) -> ArtifactFolders {
        ArtifactFolders::new(&self.artifacts.absolute_root(), self.folders())
    }

    fn folders(&self) -> Vec<ArtifactFolder> {
        let phases = self.phases.0.iter().filter_map(|(name, phase)| {
            Some(ArtifactFolder {
                name: name.clone(),
                folder: phase.folder.clone()?,
                is_phase: true,
                scope: phase.scope,
                newest_only: phase.newest_only,
                keep_after_end: phase.keep_after_end,
                counter: phase.counter(),
            })
        });
        let entries = self.artifacts.entries.iter().map(|(name, entry)| ArtifactFolder {
            name: name.clone(),
            folder: entry.folder.clone(),
            is_phase: false,
            scope: entry.scope,
            newest_only: entry.newest_only,
            keep_after_end: entry.keep_after_end,
            counter: None,
        });
        phases.chain(entries).chain([ArtifactFolder::handoffs()]).collect()
    }

    pub fn tickets(&self) -> Tickets {
        Tickets::new(
            &self.branch.format,
            self.ticket.placeholder.clone(),
            self.ticket.url.clone(),
        )
    }

    /// `slug` is the repo.
    pub fn theirs_pr_files(&self, slug: &str) -> Vec<PrFiles> {
        let root = self.artifacts.folder_of(slug);
        self.workflow
            .theirs
            .iter()
            .filter_map(|name| {
                let phase = self.phases.0.get(name)?;
                Some(PrFiles {
                    folder: root.join(phase.folder.as_ref()?),
                    name: phase.pr_file.clone()?,
                })
            })
            .collect()
    }

    /// A kind that is not in the config has no phases.
    pub fn phase_list(&self, role: Option<Role>, kind: Option<&str>) -> PhaseList {
        let phases = match role {
            Some(Role::Theirs) => Some(&self.workflow.theirs),
            Some(Role::Hub | Role::Mine | Role::Bot) | None => kind.and_then(|kind| self.kinds.0.get(kind)),
        };
        let phases = phases.cloned().unwrap_or_default();
        let on_commit = self.started_by_commits(&phases).next().cloned();
        PhaseList { phases, on_commit }
    }

    fn started_by_commits<'a>(&'a self, phases: &'a [String]) -> impl Iterator<Item = &'a String> {
        phases.iter().filter(|name| {
            let phase = self.phases.0.get(*name);
            phase.is_some_and(|phase| phase.starts_on == Some(StartsOn::Commit))
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Artifacts {
    /// A template with the variable `repo`. A leading `~/` is the home folder.
    pub root: String,
    #[serde(flatten)]
    pub entries: BTreeMap<String, ArtifactEntry>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactEntry {
    pub folder: String,
    #[serde(default)]
    pub scope: Scope,
    #[serde(default)]
    pub newest_only: bool,
    #[serde(default)]
    pub keep_after_end: bool,
}

impl Artifacts {
    /// With `{repo}`.
    pub fn absolute_root(&self) -> String {
        absolute(&self.root)
    }

    pub fn folder_of(&self, slug: &str) -> PathBuf {
        PathBuf::from(self.absolute_root().replace("{repo}", slug))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bots {
    /// A PR whose author name contains one of these substrings, in any case, is a bot PR.
    pub authors: Vec<String>,
}

impl Bots {
    /// The branch name does not count, because a branch rule also matches the PRs of the bot
    /// configuration.
    pub fn contain(&self, author: &str) -> bool {
        let author = author.to_lowercase();
        self.authors.iter().any(|bot| author.contains(&bot.to_lowercase()))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Routes(pub BTreeMap<String, Route>);

impl Routes {
    pub fn get(&self, name: &str) -> Option<&Route> {
        self.0.get(name)
    }

    /// A built-in route with no `skill` and no `prompt` is off.
    pub fn is_on(&self, name: &str) -> bool {
        self.get(name)
            .is_some_and(|route| route.skill.is_some() || route.prompt.is_some())
    }

    pub fn custom(&self) -> impl Iterator<Item = (&str, &Route)> {
        self.0
            .iter()
            .filter(|(name, _)| !BUILT_IN_ROUTES.contains(&name.as_str()))
            .map(|(name, route)| (name.as_str(), route))
    }

    pub fn schedules(&self) -> Schedules {
        self.custom()
            .filter_map(|(name, route)| match route.matcher()? {
                Matcher::Cron(schedule) => Some((name.to_string(), *schedule)),
                Matcher::Label(_) | Matcher::Comment { .. } | Matcher::TrunkJob(_) | Matcher::Pr { .. } => None,
            })
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Route {
    /// Required for a custom route, not allowed on a built-in route.
    #[serde(rename = "match")]
    pub matcher: Option<Match>,
    /// One of `skill` and `prompt`. A built-in route with neither is off.
    pub skill: Option<String>,
    /// A template, only with `skill`, and an empty text if missing.
    pub args: Option<String>,
    pub prompt: Option<String>,
    pub ask: Option<String>,
    #[serde(default)]
    pub notify: bool,
    /// Not allowed on `review`, which is always `theirs`.
    pub role: Option<RouteRole>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RouteRole {
    Mine,
    Bot,
}

pub fn route_role(name: &str, route: &Route) -> Role {
    let default = match name {
        "review" => return Role::Theirs,
        "bump" => RouteRole::Bot,
        _ => RouteRole::Mine,
    };
    match route.role.unwrap_or(default) {
        RouteRole::Mine => Role::Mine,
        RouteRole::Bot => Role::Bot,
    }
}

/// Exactly one of `label`, `comment`, `trunk-job`, `cron`, and a PR match. A PR match is `branch`,
/// `author`, or both. `author` with `comment` is the author of the comment.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Match {
    pub label: Option<String>,
    /// A regex.
    pub comment: Option<String>,
    /// The exact author of the comment with `comment`. Else a glob for the author of a PR.
    pub author: Option<String>,
    /// A glob.
    pub branch: Option<String>,
    /// A glob for the job name.
    pub trunk_job: Option<String>,
    /// A cron expression in local time.
    pub cron: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Matcher {
    Label(String),
    Comment {
        regex: regex::Regex,
        author: Option<String>,
    },
    TrunkJob(String),
    Cron(Box<Schedule>),
    /// Globs for a PR that opens. At least one is set, and each set glob must match.
    Pr {
        author: Option<String>,
        branch: Option<String>,
    },
}

const NEEDS_ONE: &str =
    "needs exactly one of label, comment, trunk-job, cron, and a PR match (branch, author, or both)";

impl Match {
    fn kind(&self) -> Result<Matcher, String> {
        let author = self.author.clone();
        let branch = self.branch.clone();
        if let Some(cron) = &self.cron {
            let others = [&self.label, &self.comment, &self.trunk_job, &author, &branch];
            return match others.iter().all(|other| other.is_none()) {
                true => Schedule::parse(cron)
                    .map(|schedule| Matcher::Cron(Box::new(schedule)))
                    .map_err(|error| format!("cron: {error}")),
                false => Err(NEEDS_ONE.to_string()),
            };
        }
        match (&self.label, &self.comment, &self.trunk_job) {
            (None, None, None) if author.is_some() || branch.is_some() => Ok(Matcher::Pr { author, branch }),
            (Some(_), None, None) | (None, Some(_), None) | (None, None, Some(_)) if branch.is_some() => {
                Err("branch goes only with author".to_string())
            }
            (Some(_), None, None) | (None, None, Some(_)) if author.is_some() => {
                Err("author needs a comment".to_string())
            }
            (Some(label), None, None) => Ok(Matcher::Label(label.clone())),
            (None, None, Some(job)) => Ok(Matcher::TrunkJob(job.clone())),
            (None, Some(comment), None) => regex::Regex::new(comment)
                .map(|regex| Matcher::Comment { regex, author })
                .map_err(|error| format!("comment: {error}")),
            _ => Err(NEEDS_ONE.to_string()),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Vars<'a> {
    pub url: &'a str,
    pub number: &'a str,
    pub title: &'a str,
    pub branch: &'a str,
    pub note: &'a str,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Launch {
    Skill { skill: String, args: String },
    Prompt(String),
}

impl Route {
    /// Valid after `parse`.
    pub fn matcher(&self) -> Option<Matcher> {
        self.matcher.as_ref()?.kind().ok()
    }

    pub fn is_scheduled(&self) -> bool {
        self.matcher.as_ref().is_some_and(|matcher| matcher.cron.is_some())
    }

    pub fn launch(&self, vars: &Vars) -> Result<Launch, String> {
        let mut values = vec![("note", vars.note)];
        // A scheduled route has no event.
        if !self.is_scheduled() {
            values.extend([
                ("url", vars.url),
                ("number", vars.number),
                ("title", vars.title),
                ("branch", vars.branch),
            ]);
        }
        match (&self.skill, &self.prompt) {
            (Some(skill), None) => Ok(Launch::Skill {
                skill: skill.clone(),
                args: fill(self.args.as_deref().unwrap_or_default(), &values)?,
            }),
            (None, Some(_)) if self.args.is_some() => Err("args needs a skill".to_string()),
            (None, Some(prompt)) => Ok(Launch::Prompt(fill(prompt, &values)?)),
            (Some(_), Some(_)) => Err("skill and prompt are both set".to_string()),
            (None, None) => Err("needs a skill or a prompt".to_string()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workflow {
    /// The file that the agent reads before the entry phase.
    pub instructions: Option<String>,
    /// `theirs` work has no kind.
    pub theirs: Vec<String>,
}

/// The first phase of a kind is its entry phase.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Kinds(pub BTreeMap<String, Vec<String>>);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Phases(pub BTreeMap<String, PhaseEntry>);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PhaseEntry {
    pub skill: Option<String>,
    /// The agent stops after the phase and waits for the user. kamaji does not enforce it.
    pub approval: bool,
    pub starts_on: Option<StartsOn>,
    /// Below `artifacts.root`.
    pub folder: Option<String>,
    pub scope: Scope,
    pub newest_only: bool,
    pub keep_after_end: bool,
    /// A regex for the line of a task in a file, with `done_task`.
    pub task: Option<String>,
    pub done_task: Option<String>,
    /// A template with the variable `number`, then a glob.
    pub pr_file: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StartsOn {
    /// An own commit starts the phase.
    Commit,
}

impl PhaseEntry {
    fn counter(&self) -> Option<TaskCounter> {
        Some(TaskCounter {
            task: self.task.clone()?,
            done_task: self.done_task.clone()?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Roles {
    pub mine: RoleEntry,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleEntry {
    /// The skill that tells how the agent of the role does its fixes.
    pub skill: Option<String>,
}

/// Maps a skill name to the skill that runs in its place, for example a wrapper.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Skills(pub BTreeMap<String, String>);

impl Skills {
    pub fn resolve<'a>(&'a self, name: &'a str) -> &'a str {
        self.0.get(name).map_or(name, String::as_str)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Branch {
    pub format: BranchFormat,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ticket {
    /// A template with the variable `id`.
    pub url: Option<String>,
    pub placeholder: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConfigError {
    /// Empty for an error that is not in one file.
    pub path: PathBuf,
    pub text: String,
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.path.as_os_str().is_empty() {
            true => write!(formatter, "{}", self.text),
            false => write!(formatter, "{}: {}", self.path.display(), self.text),
        }
    }
}

impl ConfigError {
    fn new(path: &Path, text: impl Into<String>) -> ConfigError {
        ConfigError {
            path: path.to_path_buf(),
            text: text.into(),
        }
    }
}

pub fn user_file() -> PathBuf {
    #[cfg(feature = "test-support")]
    if let Some(file) = std::env::var_os("KAMAJI_FAKE_USER_CONFIG").filter(|value| !value.is_empty()) {
        return file.into();
    }
    home().join(".config/kamaji/config.toml")
}

/// The file in the main checkout. A folder outside git and a bare repo have none.
fn project_file(repo: &Path) -> Option<PathBuf> {
    let common = git(repo, &["rev-parse", "--path-format=absolute", "--git-common-dir"]).ok()?;
    let common = PathBuf::from(common.trim_end());
    let bare = git(&common, &["config", "--bool", "core.bare"]).unwrap_or_default();
    match bare.trim_end() {
        "true" => None,
        _ => Some(common.parent()?.join(".kamaji.toml")),
    }
}

pub fn load(repo: &Path) -> Result<Config, ConfigError> {
    load_from(&user_file(), repo)
}

fn load_from(user: &Path, repo: &Path) -> Result<Config, ConfigError> {
    load_files(user, project_file(repo).as_deref())
}

fn load_files(user: &Path, project: Option<&Path>) -> Result<Config, ConfigError> {
    let mut table = layer(defaults_table(), user)?;
    if let Some(project) = project {
        table = layer(table, project)?;
    }
    parse(table, Path::new(""))
}

/// A missing file is the same as an empty file. The check of each layer gives the path of the file
/// that has the error.
fn layer(base: toml::Table, path: &Path) -> Result<toml::Table, ConfigError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(base),
        Err(error) => return Err(ConfigError::new(path, error.to_string())),
    };
    let file: toml::Table = toml::from_str(&text).map_err(|error| ConfigError::new(path, toml_error(&error, &text)))?;
    let table = merge(base, file);
    parse(table.clone(), path)?;
    Ok(table)
}

fn merge(mut base: toml::Table, top: toml::Table) -> toml::Table {
    for (key, value) in top {
        let value = match (base.remove(&key), value) {
            (Some(toml::Value::Table(below)), toml::Value::Table(above)) => toml::Value::Table(match key.as_str() {
                "routes" => merge_routes(below, above),
                _ => merge(below, above),
            }),
            (_, value) => value,
        };
        base.insert(key, value);
    }
    base
}

/// A built-in route takes each field of the file on top. A custom route of the file on top
/// replaces the route below, because two match kinds or both `skill` and `prompt` are an error.
fn merge_routes(mut below: toml::Table, above: toml::Table) -> toml::Table {
    for (name, route) in above {
        let route = match (below.remove(&name), route) {
            (Some(toml::Value::Table(old)), toml::Value::Table(new)) if BUILT_IN_ROUTES.contains(&name.as_str()) => {
                toml::Value::Table(merge(old, new))
            }
            (_, route) => route,
        };
        below.insert(name, route);
    }
    below
}

fn parse(table: toml::Table, path: &Path) -> Result<Config, ConfigError> {
    let config: Config = table
        .try_into()
        .map_err(|error: toml::de::Error| ConfigError::new(path, error.message()))?;
    check(&config).map_err(|text| ConfigError::new(path, text))?;
    Ok(config)
}

/// The text of an error starts with its key.
fn check(config: &Config) -> Result<(), String> {
    for (name, route) in &config.routes.0 {
        check_route(name, route)?;
    }
    fill(&config.artifacts.root, &[("repo", "")]).map_err(|text| format!("artifacts.root: {text}"))?;
    let format = config.branch.format.check();
    format.map_err(|text| format!("branch.format: {text}"))?;
    if let Some(url) = &config.ticket.url {
        fill(url, &[("id", "")]).map_err(|text| format!("ticket.url: {text}"))?;
    }
    check_workflow(config)?;
    for (name, skill) in &config.skills.0 {
        if !is_skill_name(name) || !is_skill_name(skill) {
            return Err(format!("skills.{name}: {SKILL_NAME_RULE}"));
        }
    }
    Ok(())
}

fn check_route(name: &str, route: &Route) -> Result<(), String> {
    let key = format!("routes.{name}");
    if name == "review" && route.role.is_some() {
        return Err(format!("{key}.role: the review route is always theirs"));
    }
    let built_in = BUILT_IN_ROUTES.contains(&name);
    match (&route.matcher, built_in) {
        (Some(_), true) => return Err(format!("{key}: a built-in route has no match")),
        (None, false) => return Err(format!("{key}: needs a match")),
        (Some(_), false) if !is_name(name) => return Err(format!("{key}: {NAME_RULE}")),
        (Some(matcher), false) => {
            matcher.kind().map_err(|text| format!("{key}.match: {text}"))?;
        }
        (None, true) => {}
    }
    let off = built_in && route.skill.is_none() && route.prompt.is_none() && route.args.is_none();
    if !off {
        route
            .launch(&Vars::default())
            .map_err(|text| format!("{key}: {text}"))?;
    }
    Ok(())
}

fn check_workflow(config: &Config) -> Result<(), String> {
    for (name, phase) in &config.phases.0 {
        check_phase(name, phase)?;
    }
    for name in config.artifacts.entries.keys() {
        let key = format!("artifacts.{name}");
        if !is_name(name) {
            return Err(format!("{key}: {NAME_RULE}"));
        }
        if config.phases.0.contains_key(name) {
            return Err(format!("{key}: a phase has the same name"));
        }
        if name == HANDOFF {
            return Err(format!("{key}: {BUILT_IN_RULE}"));
        }
    }
    check_folders(config)?;
    for (kind, phases) in &config.kinds.0 {
        let key = format!("kinds.{kind}");
        if !is_name(kind) {
            return Err(format!("{key}: {NAME_RULE}"));
        }
        if phases.is_empty() {
            return Err(format!("{key}: needs one or more phases"));
        }
        check_list(config, &key, phases)?;
    }
    check_list(config, "workflow.theirs", &config.workflow.theirs)?;
    match &config.roles.mine.skill {
        Some(skill) if !is_skill_name(skill) => Err(format!("roles.mine.skill: {SKILL_NAME_RULE}")),
        _ => Ok(()),
    }
}

fn check_phase(name: &str, phase: &PhaseEntry) -> Result<(), String> {
    let key = format!("phases.{name}");
    if !is_name(name) {
        return Err(format!("{key}: {NAME_RULE}"));
    }
    let is_reserved = match Phase::from(name.to_string()) {
        Phase::Watching | Phase::Stopped | Phase::Done => true,
        Phase::Workflow(_) => name == HANDOFF,
    };
    if is_reserved {
        return Err(format!("{key}: {BUILT_IN_RULE}"));
    }
    if phase.skill.as_deref().is_some_and(|skill| !is_skill_name(skill)) {
        return Err(format!("{key}.skill: {SKILL_NAME_RULE}"));
    }
    for (property, pattern) in [("task", &phase.task), ("done_task", &phase.done_task)] {
        let Some(pattern) = pattern else { continue };
        regex::Regex::new(pattern).map_err(|error| format!("{key}.{property}: {error}"))?;
    }
    if phase.task.is_some() != phase.done_task.is_some() {
        return Err(format!("{key}: needs both task and done_task, or none"));
    }
    if let Some(name) = &phase.pr_file {
        fill(name, &[("number", "")]).map_err(|text| format!("{key}.pr_file: {text}"))?;
    }
    Ok(())
}

fn check_folders(config: &Config) -> Result<(), String> {
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    let mut folders = config.folders();
    // The handoffs come first, so that the error has a key of the config.
    folders.sort_by_key(|folder| folder.name != HANDOFF);
    for folder in folders {
        let table = if folder.is_phase { "phases" } else { "artifacts" };
        let key = format!("{table}.{}.folder", folder.name);
        if folder.folder.is_empty() || folder.folder.contains('/') || folder.folder.starts_with('.') {
            return Err(format!("{key}: needs the name of one folder"));
        }
        if let Some(other) = names.insert(folder.folder.clone(), folder.name) {
            return Err(format!("{key}: {} is also the folder of {other}", folder.folder));
        }
    }
    Ok(())
}

fn check_list(config: &Config, key: &str, phases: &[String]) -> Result<(), String> {
    if let Some(unknown) = phases.iter().find(|name| !config.phases.0.contains_key(*name)) {
        return Err(format!("{key}: unknown phase: {unknown}"));
    }
    match config.started_by_commits(phases).collect::<Vec<_>>()[..] {
        [first, second, ..] => Err(format!(
            "{key}: {first} and {second} have starts_on, but a list can have only one such phase"
        )),
        _ => Ok(()),
    }
}

const BUILT_IN_RULE: &str = "kamaji has a built-in entry with this name";

const NAME_RULE: &str = "the name has only a-z, 0-9, and -";

fn is_name(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

const SKILL_NAME_RULE: &str = "a skill name has only a-z, 0-9, and -, with an optional `plugin:` prefix";

fn is_skill_name(text: &str) -> bool {
    match text.split_once(':') {
        Some((plugin, skill)) => is_name(plugin) && is_name(skill),
        None => is_name(text),
    }
}

/// The message with the line, because the full text of the toml crate has several lines.
fn toml_error(error: &toml::de::Error, text: &str) -> String {
    match error.span() {
        Some(span) => {
            let line = text[..span.start].matches('\n').count() + 1;
            format!("line {line}: {}", error.message().trim_end())
        }
        None => error.message().trim_end().to_string(),
    }
}

/// `*` matches any text, also an empty one.
pub fn glob_matches(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let Some(mut rest) = text.strip_prefix(parts.next().unwrap_or_default()) else {
        return false;
    };
    let mut middle: Vec<&str> = parts.collect();
    let Some(last) = middle.pop() else {
        return rest.is_empty();
    };
    for part in middle {
        let Some(index) = rest.find(part) else {
            return false;
        };
        rest = &rest[index + part.len()..];
    }
    rest.ends_with(last)
}

/// A `{` with no `}` stays as it is.
pub fn fill(template: &str, values: &[(&str, &str)]) -> Result<String, String> {
    let mut filled = String::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        let Some(length) = rest[start..].find('}') else {
            break;
        };
        let name = &rest[start + 1..start + length];
        let Some((_, value)) = values.iter().find(|(key, _)| *key == name) else {
            return Err(format!("unknown variable: {{{name}}}"));
        };
        filled.push_str(&rest[..start]);
        filled.push_str(value);
        rest = &rest[start + length + 1..];
    }
    filled.push_str(rest);
    Ok(filled)
}

/// The config of each repo, read again only after a change of the modification time of a file.
pub struct ConfigCache {
    user: PathBuf,
    log: Box<dyn Fn(&ConfigError) + Send + Sync>,
    repos: Mutex<HashMap<PathBuf, Cached>>,
}

struct Cached {
    project: Option<PathBuf>,
    times: [Option<SystemTime>; 2],
    config: Option<Config>,
    /// No valid config of the repo was read yet.
    is_fallback: bool,
}

fn modified(path: Option<&Path>) -> Option<SystemTime> {
    std::fs::metadata(path?).and_then(|metadata| metadata.modified()).ok()
}

impl ConfigCache {
    pub fn new(user: PathBuf, log: impl Fn(&ConfigError) + Send + Sync + 'static) -> ConfigCache {
        ConfigCache {
            user,
            log: Box::new(log),
            repos: Mutex::new(HashMap::new()),
        }
    }

    /// With an invalid file, the last valid config of the repo, else the user file alone, else the
    /// defaults. The error goes to the log one time for each change of the files.
    pub fn get(&self, repo: &Path) -> Config {
        self.cached(repo, || project_file(repo)).0
    }

    /// None in place of the user file alone or the defaults.
    pub fn valid(&self, repo: &Path) -> Option<Config> {
        let (config, is_fallback) = self.cached(repo, || project_file(repo));
        (!is_fallback).then_some(config)
    }

    /// The config of each folder outside git: the user file. It runs no git command.
    pub fn outside_git(&self) -> Config {
        self.cached(Path::new(""), || None).0
    }

    /// The config, and true for a fallback.
    fn cached(&self, repo: &Path, project: impl FnOnce() -> Option<PathBuf>) -> (Config, bool) {
        let mut repos = self.repos.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let cached = repos.entry(repo.to_path_buf()).or_insert_with(|| Cached {
            project: project(),
            times: [None, None],
            config: None,
            is_fallback: false,
        });
        let times = [modified(Some(&self.user)), modified(cached.project.as_deref())];
        if times != cached.times {
            cached.times = times;
            match load_files(&self.user, cached.project.as_deref()) {
                Ok(config) => {
                    cached.config = Some(config);
                    cached.is_fallback = false;
                }
                Err(error) => {
                    (self.log)(&error);
                    if cached.config.is_none() {
                        cached.is_fallback = true;
                        cached.config = load_files(&self.user, None).ok();
                    }
                }
            }
        }
        (cached.config.clone().unwrap_or_default(), cached.is_fallback)
    }
}

fn defaults_table() -> toml::Table {
    DEFAULTS.parse().expect("the built-in defaults are valid TOML")
}

#[cfg(test)]
impl Config {
    /// The defaults with an agent for each built-in route, as in the user file of `docs/config.md`.
    pub fn with_agents() -> Config {
        Config::of(tests::AGENTS)
    }

    pub fn with_workflow() -> Config {
        Config::of(include_str!("../tests/support/workflow.toml"))
    }

    pub fn of(text: &str) -> Config {
        parse(merge(defaults_table(), text.parse().unwrap()), Path::new("")).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, SystemTime};

    use super::*;
    use crate::scratch::Scratch;

    pub const AGENTS: &str = "[routes.review]\nskill = \"review-pr\"\nargs = \"{url}\"\n\n\
        [routes.bump]\nskill = \"bump\"\nargs = \"{url}\"\n\n\
        [routes.debug]\nprompt = \"Fix {url}. Triage: {note}\"\n";

    fn scratch(name: &str) -> Scratch {
        Scratch::new("config", name)
    }

    fn git(folder: &Path, args: &[&str]) {
        let output = Command::new("git")
            .arg("-C")
            .arg(folder)
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "T")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "T")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn repo(dir: &Path) -> PathBuf {
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        repo
    }

    fn write(path: &Path, text: &str) {
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn defaults_apply_with_no_files() {
        let dir = scratch("defaults");
        let repo = repo(&dir);

        let config = load_from(&dir.join("user.toml"), &repo).unwrap();

        let (review, bump) = (config.routes.get("review").unwrap(), config.routes.get("bump").unwrap());
        assert!(review.notify);
        assert!(bump.notify);
        assert_eq!(config.artifacts.root, "~/.ai/{repo}");
        assert_eq!(config.ticket.url, None);
        assert_eq!(config.workflow.theirs, [""; 0]);
        assert!(config.kinds.0.is_empty() && config.phases.0.is_empty());
    }

    #[test]
    fn project_value_replaces_user_value() {
        let dir = scratch("merge");
        let repo = repo(&dir);
        let user = dir.join("user.toml");
        write(
            &user,
            "[routes.review]\nskill = \"review-pr\"\nargs = \"{url} a\"\n\n[ticket]\nplaceholder = \"ABC-0\"\n",
        );
        write(&repo.join(".kamaji.toml"), "[routes.review]\nargs = \"{url} b\"\n");

        let config = load_from(&user, &repo).unwrap();

        let review = config.routes.get("review").unwrap();
        assert_eq!(review.args.as_deref(), Some("{url} b"));
        assert_eq!(review.skill.as_deref(), Some("review-pr"));
        assert_eq!(config.ticket.placeholder.as_deref(), Some("ABC-0"));
    }

    #[test]
    fn linked_worktree_uses_the_project_file_of_the_main_checkout() {
        let dir = scratch("linked");
        let repo = repo(&dir);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "one"]);
        git(&repo, &["worktree", "add", "-q", "../wt", "-b", "a"]);
        write(&repo.join(".kamaji.toml"), "[ticket]\nplaceholder = \"ABC-0\"\n");

        let config = load_from(&dir.join("user.toml"), &dir.join("wt")).unwrap();

        assert_eq!(config.ticket.placeholder.as_deref(), Some("ABC-0"));
    }

    #[test]
    fn unknown_key_is_an_error() {
        let dir = scratch("unknown-key");
        let repo = repo(&dir);
        let project = repo.join(".kamaji.toml");
        write(&project, "[routes.review]\nskil = \"x\"\n");

        let error = load_from(&dir.join("user.toml"), &repo).unwrap_err();

        let text = error.to_string();
        assert!(text.starts_with(&format!("{}: ", project.display())), "{text}");
        assert!(text.contains("skil"), "{text}");
    }

    #[test]
    fn unknown_variable_in_a_file_is_an_error() {
        let dir = scratch("unknown-variable");
        let repo = repo(&dir);
        let user = dir.join("user.toml");
        write(&user, "[routes.bump]\nskill = \"bump\"\nargs = \"{url} {nope}\"\n");

        let error = load_from(&user, &repo).unwrap_err();

        let text = error.to_string();
        assert!(text.starts_with(&format!("{}: ", user.display())), "{text}");
        assert!(text.contains("nope"), "{text}");
    }

    #[test]
    fn skill_value_with_a_bad_name_is_an_error() {
        let text = project_error("skill-name", "[skills]\ndraft-pr = \"My MR\"\n");

        assert!(text.contains("skills.draft-pr"), "{text}");
    }

    #[test]
    fn skill_key_with_a_bad_name_is_an_error() {
        let text = project_error("skill-key", "[skills]\n\"My PR\" = \"mr\"\n");

        assert!(text.contains("skills.My PR"), "{text}");
    }

    #[test]
    fn phase_with_a_bad_skill_name_is_an_error() {
        let text = project_error("phase-skill", "[phases.review]\nskill = \"My review\"\n");

        assert!(text.contains("phases.review.skill"), "{text}");
    }

    #[test]
    fn phase_with_a_bad_name_is_an_error() {
        let text = project_error("phase-name", "[phases.pr_draft]\nskill = \"draft-pr\"\n");

        assert!(text.contains("phases.pr_draft"), "{text}");
    }

    #[test]
    fn branch_format_is_only_the_slug_by_default() {
        assert_eq!(Config::default().branch.format.name(Some("ABC-1"), "login"), "login");
    }

    #[test]
    fn valid_branch_formats_load() {
        let dir = scratch("branch-format");
        let repo = repo(&dir);

        for format in ["{slug}", "{ticket-id}/{slug}", "{slug}-{ticket-id}", "alex/{slug}"] {
            write(
                &repo.join(".kamaji.toml"),
                &format!("[branch]\nformat = \"{format}\"\n"),
            );
            let config = load_from(&dir.join("user.toml"), &repo);
            assert_eq!(config.map(|_| ()), Ok(()), "{format}");
        }
    }

    #[test]
    fn branch_format_with_a_wrong_variable_or_count_is_an_error() {
        let formats = [
            ("", "needs {slug} exactly one time"),
            ("{ticket-id}", "needs {slug} exactly one time"),
            ("{slug}/{slug}", "needs {slug} exactly one time"),
            ("{ticket-id}/{ticket-id}/{slug}", "has {ticket-id} more than one time"),
            ("{kind}/{slug}", "unknown variable: {kind}"),
        ];
        for (index, (format, expected)) in formats.into_iter().enumerate() {
            let text = project_error(
                &format!("bad-branch-format-{index}"),
                &format!("[branch]\nformat = \"{format}\"\n"),
            );
            assert!(text.contains(&format!("branch.format: {expected}")), "{format}: {text}");
        }
    }

    fn project_error(name: &str, text: &str) -> String {
        let dir = scratch(name);
        let repo = repo(&dir);
        write(&repo.join(".kamaji.toml"), text);

        load_from(&dir.join("user.toml"), &repo).unwrap_err().to_string()
    }

    #[test]
    fn defaults_have_the_debug_route() {
        let config = Config::default();

        let debug = config.routes.get("debug").unwrap();

        assert!(debug.ask.is_some());
        assert!(!debug.notify);
    }

    #[test]
    fn built_in_routes_of_the_defaults_are_off() {
        let routes = Config::default().routes;

        assert!(!routes.is_on("review"));
        assert!(!routes.is_on("bump"));
        assert!(!routes.is_on("debug"));
    }

    #[test]
    fn built_in_route_with_a_skill_in_the_user_file_is_on() {
        let dir = scratch("on");
        let repo = repo(&dir);
        let user = dir.join("user.toml");
        write(&user, "[routes.bump]\nskill = \"bump\"\n");

        let config = load_from(&user, &repo).unwrap();

        assert!(config.routes.is_on("bump"));
        assert!(config.routes.get("bump").unwrap().notify);
        assert!(!config.routes.is_on("review"));
    }

    #[test]
    fn a_property_of_the_project_file_replaces_only_that_property_of_the_phase() {
        let dir = scratch("phase-merge");
        let repo = repo(&dir);
        let user = dir.join("user.toml");
        write(
            &user,
            "[kinds]\nfix = [\"spec\"]\n\n[phases.spec]\nskill = \"refine\"\nfolder = \"specs\"\n",
        );
        write(
            &repo.join(".kamaji.toml"),
            "[kinds]\nfix = [\"spec\", \"ship\"]\n\n[phases.spec]\nskill = \"to-spec\"\n\n[phases.ship]\n",
        );

        let config = load_from(&user, &repo).unwrap();

        let spec = &config.phases.0["spec"];
        assert_eq!(
            (spec.skill.as_deref(), spec.folder.as_deref()),
            (Some("to-spec"), Some("specs"))
        );
        assert_eq!(config.kinds.0["fix"], ["spec", "ship"]);
    }

    #[test]
    fn theirs_pr_files_have_the_folder_of_the_repo() {
        let config = Config::with_workflow();

        let files = |config: &Config| config.theirs_pr_files("app").into_iter().map(|files| files.folder);

        assert_eq!(files(&config).collect::<Vec<_>>(), [home().join(".ai/app/reviews")]);
        let absolute = Config {
            artifacts: Artifacts {
                root: "/r/{repo}".to_string(),
                ..config.artifacts.clone()
            },
            ..config
        };
        assert_eq!(files(&absolute).collect::<Vec<_>>(), [PathBuf::from("/r/app/reviews")]);
        assert_eq!(files(&Config::default()).count(), 0);
    }

    #[test]
    fn theirs_work_has_its_own_phases_and_a_removed_kind_has_none() {
        let config = Config::with_workflow();
        let phases = |role: Option<Role>, kind: Option<&str>| config.phase_list(role, kind).phases;

        assert_eq!(phases(Some(Role::Theirs), Some("change")), ["review"]);
        assert_eq!(
            phases(Some(Role::Mine), Some("question")),
            ["probe", "implement", "report"]
        );
        assert!(phases(None, None).is_empty());
        assert!(phases(None, Some("removed")).is_empty());
    }

    #[test]
    fn unknown_variable_in_the_artifact_folder_is_an_error() {
        let text = project_error("artifacts-variable", "[artifacts]\nroot = \"~/{slug}\"\n");

        assert!(text.contains("artifacts.root") && text.contains("slug"), "{text}");
    }

    #[test]
    fn each_workflow_error_has_the_key() {
        let phase = "[phases.a]\n";
        let cases = [
            ("[kinds]\nx = [\"nope\"]\n", "kinds.x: unknown phase: nope"),
            ("[kinds]\nx = []\n", "kinds.x: needs one or more phases"),
            (
                "[workflow]\ntheirs = [\"nope\"]\n",
                "workflow.theirs: unknown phase: nope",
            ),
            ("[phases.a]\ntask = \"(\"\ndone_task = \"x\"\n", "phases.a.task: "),
            ("[phases.a]\ntask = \"x\"\ndone_task = \"(\"\n", "phases.a.done_task: "),
            ("[phases.a]\ntask = \"x\"\n", "phases.a: needs both task and done_task"),
            ("[phases.a]\npr_file = \"{pr}.md\"\n", "phases.a.pr_file: "),
            (
                "[phases.a]\nfolder = \"x/y\"\n",
                "phases.a.folder: needs the name of one folder",
            ),
            ("[phases.watching]\n", "phases.watching: kamaji has a built-in entry"),
            (
                "[phases.a]\nfolder = \"handoffs\"\n",
                "phases.a.folder: handoffs is also the folder of handoff",
            ),
            (
                "[artifacts.handoff]\nfolder = \"x\"\n",
                "artifacts.handoff: kamaji has a built-in entry",
            ),
            (
                "[artifacts.a]\nfolder = \"x\"\n\n[phases.a]\n",
                "artifacts.a: a phase has the same name",
            ),
            ("[roles.mine]\nskill = \"a b\"\n", "roles.mine.skill: "),
            (
                "[phases.a]\nfolder = \"x\"\n\n[artifacts.b]\nfolder = \"x\"\n",
                "artifacts.b.folder: x is also the folder of a",
            ),
            (
                "[phases.a]\nstarts_on = \"commit\"\n\n[phases.b]\nstarts_on = \"commit\"\n\n[kinds]\nx = [\"a\", \"b\"]\n",
                "kinds.x: a and b have starts_on",
            ),
        ];

        for (index, (text, expected)) in cases.into_iter().enumerate() {
            let error = project_error(&format!("workflow-{index}"), text);
            assert!(
                error.contains(expected) && error.contains(".kamaji.toml"),
                "{text}: {error}"
            );
        }
        assert!(project_error("workflow-key", &format!("{phase}skil = \"x\"\n")).contains("skil"));
    }

    #[test]
    fn route_with_skill_and_prompt_is_an_error() {
        let text = project_error("both", "[routes.review]\nskill = \"x\"\nprompt = \"x\"\n");

        assert!(text.contains("routes.review"), "{text}");
    }

    #[test]
    fn route_with_neither_skill_nor_prompt_is_an_error() {
        let text = project_error("neither", "[routes.flaky]\nnotify = true\n");

        assert!(text.contains("routes.flaky"), "{text}");
    }

    #[test]
    fn args_without_skill_is_an_error() {
        let text = project_error("args", "[routes.debug]\nargs = \"x\"\n");

        assert!(text.contains("routes.debug"), "{text}");
    }

    #[test]
    fn custom_route_needs_a_match() {
        let text = project_error("no-match", "[routes.flaky]\nskill = \"fix\"\n");

        assert!(text.contains("routes.flaky"), "{text}");
    }

    #[test]
    fn custom_route_name_with_other_characters_is_an_error() {
        let text = project_error(
            "bad-name",
            "[routes.Flaky_test]\nskill = \"fix\"\nmatch = { label = \"x\" }\n",
        );

        assert!(text.contains("routes.Flaky_test"), "{text}");
    }

    #[test]
    fn empty_custom_route_name_is_an_error() {
        let text = project_error(
            "empty-name",
            "[routes.\"\"]\nskill = \"fix\"\nmatch = { label = \"x\" }\n",
        );

        assert!(text.contains("the name has only a-z, 0-9, and -"), "{text}");
    }

    #[test]
    fn cron_match_is_a_schedule() {
        let config = Config::of(
            "[routes.mine]\nskill = \"mine\"\nargs = \"{note}\"\nmatch = { cron = \"0 9 * * 1\" }\n\
             [routes.flaky]\nskill = \"fix\"\nmatch = { label = \"x\" }\n",
        );

        let schedules = config.routes.schedules();

        assert_eq!(schedules.keys().collect::<Vec<_>>(), ["mine"]);
    }

    #[test]
    fn bad_cron_expression_is_an_error() {
        for (cron, expected) in [("bad", "cron: "), ("0 0 31 2 *", "never matches a time")] {
            let text = project_error(
                "bad-cron",
                &format!("[routes.mine]\nskill = \"mine\"\nmatch = {{ cron = \"{cron}\" }}\n"),
            );

            assert!(text.contains("routes.mine.match: "), "{text}");
            assert!(text.contains(expected), "{text}");
        }
    }

    #[test]
    fn cron_with_another_kind_is_an_error() {
        for kind in ["label", "comment", "trunk-job", "author", "branch"] {
            let text = project_error(
                "cron-and-kind",
                &format!("[routes.mine]\nskill = \"mine\"\nmatch = {{ cron = \"@daily\", {kind} = \"x\" }}\n"),
            );

            assert!(
                text.contains("routes.mine.match: needs exactly one of"),
                "{kind}: {text}"
            );
            assert!(text.contains("cron"), "{kind}: {text}");
        }
    }

    #[test]
    fn event_variable_in_a_scheduled_route_is_an_error() {
        for variable in ["url", "number", "title", "branch"] {
            for template in ["skill = \"mine\"\nargs", "prompt"] {
                let text = project_error(
                    "cron-variable",
                    &format!("[routes.mine]\n{template} = \"{{{variable}}}\"\nmatch = {{ cron = \"@daily\" }}\n"),
                );

                assert!(text.contains("routes.mine: unknown variable: "), "{text}");
            }
        }
    }

    #[test]
    fn two_kinds_with_author_is_not_an_author_error() {
        let text = project_error(
            "two-kinds-author",
            "[routes.flaky]\nskill = \"fix\"\nmatch = { label = \"x\", trunk-job = \"y\", author = \"a\" }\n",
        );

        assert!(text.contains("needs exactly one of"), "{text}");
    }

    #[test]
    fn role_on_review_is_an_error() {
        let text = project_error("role-review", "[routes.review]\nrole = \"bot\"\n");

        assert!(text.contains("routes.review.role"), "{text}");
    }

    #[test]
    fn unknown_role_is_an_error() {
        let text = project_error(
            "role-unknown",
            "[routes.flaky]\nskill = \"fix\"\nrole = \"theirs\"\nmatch = { label = \"x\" }\n",
        );

        assert!(text.contains("theirs"), "{text}");
    }

    #[test]
    fn bump_route_role_is_bot_by_default() {
        let config = Config::default();
        let custom = Route {
            matcher: None,
            skill: Some("fix".to_string()),
            args: None,
            prompt: None,
            ask: None,
            notify: false,
            role: None,
        };

        assert_eq!(route_role("bump", config.routes.get("bump").unwrap()), Role::Bot);
        assert_eq!(route_role("review", config.routes.get("review").unwrap()), Role::Theirs);
        assert_eq!(route_role("debug", config.routes.get("debug").unwrap()), Role::Mine);
        assert_eq!(route_role("x", &custom), Role::Mine);
        assert_eq!(
            route_role(
                "x",
                &Route {
                    role: Some(RouteRole::Bot),
                    ..custom
                }
            ),
            Role::Bot
        );
    }

    #[test]
    fn author_match_alone_is_a_matcher() {
        let matcher = Match {
            label: None,
            comment: None,
            author: Some("copy-bot*".to_string()),
            branch: None,
            trunk_job: None,
            ..Match::default()
        };

        assert!(matches!(
            matcher.kind(),
            Ok(Matcher::Pr { author: Some(author), branch: None }) if author == "copy-bot*"
        ));
    }

    #[test]
    fn branch_match_parses_alone_and_with_author() {
        let dir = scratch("branch");
        let repo = repo(&dir);
        write(
            &repo.join(".kamaji.toml"),
            "[routes.a]\nskill = \"s\"\nmatch = { branch = \"renovate/major-*\" }\n\
             [routes.b]\nskill = \"s\"\nmatch = { branch = \"renovate/*\", author = \"renovate*\" }\n",
        );

        let config = load_from(&dir.join("user.toml"), &repo).unwrap();

        let matchers: Vec<Option<Matcher>> = config.routes.custom().map(|(_, route)| route.matcher()).collect();
        assert!(matches!(
            &matchers[0],
            Some(Matcher::Pr { author: None, branch: Some(branch) }) if branch == "renovate/major-*"
        ));
        assert!(matches!(
            &matchers[1],
            Some(Matcher::Pr { author: Some(author), branch: Some(branch) })
                if author == "renovate*" && branch == "renovate/*"
        ));
    }

    #[test]
    fn branch_with_another_kind_is_an_error() {
        for kind in ["label", "comment", "trunk-job"] {
            let text = project_error(
                &format!("branch-{kind}"),
                &format!("[routes.major]\nskill = \"fix\"\nmatch = {{ branch = \"a\", {kind} = \"x\" }}\n"),
            );

            assert!(text.contains("routes.major.match"), "{kind}: {text}");
            assert!(text.contains("branch goes only with author"), "{kind}: {text}");
        }
    }

    #[test]
    fn bots_authors_default() {
        assert_eq!(Config::default().bots.authors, ["renovate", "dependabot"]);
    }

    #[test]
    fn project_route_replaces_user_route() {
        let dir = scratch("route-replace");
        let repo = repo(&dir);
        let user = dir.join("user.toml");
        write(&user, "[routes.flaky]\nskill = \"fix\"\nmatch = { label = \"x\" }\n");
        write(
            &repo.join(".kamaji.toml"),
            "[routes.flaky]\nprompt = \"Fix {url}\"\nmatch = { comment = \"^/fix\" }\n",
        );

        let config = load_from(&user, &repo).unwrap();

        let flaky = config.routes.get("flaky").unwrap();
        assert_eq!(flaky.skill, None);
        assert_eq!(flaky.prompt.as_deref(), Some("Fix {url}"));
        assert!(matches!(flaky.matcher(), Some(Matcher::Comment { .. })));
    }

    #[test]
    fn built_in_route_with_a_match_is_an_error() {
        let text = project_error("built-in-match", "[routes.bump]\nmatch = { label = \"x\" }\n");

        assert!(text.contains("routes.bump"), "{text}");
    }

    #[test]
    fn match_with_two_kinds_is_an_error() {
        let text = project_error(
            "two-kinds",
            "[routes.flaky]\nskill = \"fix\"\nmatch = { label = \"x\", trunk-job = \"y\" }\n",
        );

        assert!(text.contains("routes.flaky.match"), "{text}");
    }

    #[test]
    fn author_without_comment_is_an_error() {
        let text = project_error(
            "author",
            "[routes.flaky]\nskill = \"fix\"\nmatch = { label = \"x\", author = \"a\" }\n",
        );

        assert!(text.contains("routes.flaky.match"), "{text}");
    }

    #[test]
    fn bad_regex_is_an_error() {
        let text = project_error(
            "regex",
            "[routes.flaky]\nskill = \"fix\"\nmatch = { comment = \"(\" }\n",
        );

        assert!(text.contains("routes.flaky.match"), "{text}");
    }

    #[test]
    fn trunk_job_route_with_ask_parses() {
        let dir = scratch("trunk-job-ask");
        let repo = repo(&dir);
        write(
            &repo.join(".kamaji.toml"),
            "[routes.lint]\nskill = \"fix\"\nask = \"Same?\"\nmatch = { trunk-job = \"detekt*\" }\n",
        );

        let config = load_from(&dir.join("user.toml"), &repo).unwrap();

        assert_eq!(config.routes.get("lint").unwrap().ask.as_deref(), Some("Same?"));
    }

    #[test]
    fn match_kinds_parse() {
        let dir = scratch("kinds");
        let repo = repo(&dir);
        write(
            &repo.join(".kamaji.toml"),
            "[routes.a]\nskill = \"s\"\nmatch = { label = \"l\" }\n\
             [routes.b]\nskill = \"s\"\nmatch = { comment = \"^/fix\", author = \"me\" }\n\
             [routes.c]\nskill = \"s\"\nmatch = { trunk-job = \"detekt*\" }\n",
        );

        let config = load_from(&dir.join("user.toml"), &repo).unwrap();

        let matchers: Vec<Option<Matcher>> = config.routes.custom().map(|(_, route)| route.matcher()).collect();
        assert!(matches!(&matchers[0], Some(Matcher::Label(label)) if label == "l"));
        assert!(matches!(
            &matchers[1],
            Some(Matcher::Comment { regex, author: Some(author) }) if regex.as_str() == "^/fix" && author == "me"
        ));
        assert!(matches!(&matchers[2], Some(Matcher::TrunkJob(job)) if job == "detekt*"));
    }

    #[test]
    fn custom_routes_come_in_name_order() {
        let dir = scratch("order");
        let repo = repo(&dir);
        write(
            &repo.join(".kamaji.toml"),
            "[routes.zed]\nskill = \"s\"\nmatch = { label = \"z\" }\n\
             [routes.alpha]\nskill = \"s\"\nmatch = { label = \"a\" }\n",
        );

        let config = load_from(&dir.join("user.toml"), &repo).unwrap();

        let names: Vec<&str> = config.routes.custom().map(|(name, _)| name).collect();
        assert_eq!(names, ["alpha", "zed"]);
    }

    #[test]
    fn glob_matches_star() {
        assert!(glob_matches("detekt*", "detekt-main"));
        assert!(!glob_matches("detekt*", "lint"));
        assert!(glob_matches("*", "anything"));
        assert!(glob_matches("*/debug-*", "x/debug-a-1"));
        assert!(!glob_matches("a*b", "a"));
    }

    #[test]
    fn project_prompt_replaces_the_debug_prompt() {
        let dir = scratch("debug-prompt");
        let repo = repo(&dir);
        write(&repo.join(".kamaji.toml"), "[routes.debug]\nprompt = \"Fix {url}\"\n");

        let config = load_from(&dir.join("user.toml"), &repo).unwrap();

        let debug = config.routes.get("debug").unwrap();
        assert_eq!(debug.prompt.as_deref(), Some("Fix {url}"));
        assert_eq!(debug.ask, Config::default().routes.get("debug").unwrap().ask);
    }

    #[test]
    fn launch_fills_note() {
        let route = Config::with_agents().routes.get("debug").unwrap().clone();

        let launch = route.launch(&Vars {
            url: "https://g/p/1",
            note: "job a: flaky",
            ..Vars::default()
        });

        let Ok(Launch::Prompt(prompt)) = launch else {
            panic!("{launch:?}");
        };
        assert!(
            prompt.contains("https://g/p/1") && prompt.contains("job a: flaky"),
            "{prompt}"
        );
    }

    #[test]
    fn launch_fills_skill_args() {
        let route = Config::with_agents().routes.get("bump").unwrap().clone();

        let launch = route
            .launch(&Vars {
                url: "u",
                ..Vars::default()
            })
            .unwrap();

        assert_eq!(
            launch,
            Launch::Skill {
                skill: "bump".to_string(),
                args: "u".to_string()
            }
        );
    }

    #[test]
    fn fill_replaces_variables() {
        assert_eq!(fill("{url} x", &[("url", "u")]).unwrap(), "u x");
    }

    #[test]
    fn fill_rejects_unknown_variable() {
        let error = fill("{nope}", &[("url", "u")]).unwrap_err();

        assert!(error.to_string().contains("nope"), "{error}");
    }

    #[test]
    fn cache_keeps_last_valid_config() {
        let dir = scratch("cache");
        let repo = repo(&dir);
        let project = repo.join(".kamaji.toml");
        write(&project, "[routes.review]\nskill = \"r\"\nargs = \"{url} b\"\n");
        let errors = Arc::new(Mutex::new(Vec::new()));
        let logged = errors.clone();
        let cache = ConfigCache::new(dir.join("user.toml"), move |error: &ConfigError| {
            logged.lock().unwrap().push(error.to_string());
        });
        let first = cache.get(&repo);
        write(&project, "[routes.review\n");
        let later = SystemTime::now() + Duration::from_secs(10);
        std::fs::File::options()
            .write(true)
            .open(&project)
            .unwrap()
            .set_modified(later)
            .unwrap();

        let second = cache.get(&repo);

        assert_eq!(first.routes.get("review").unwrap().args.as_deref(), Some("{url} b"));
        assert_eq!(second, first);
        let errors = errors.lock().unwrap();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains(&project.display().to_string()), "{errors:?}");
    }

    #[test]
    fn cache_uses_the_user_file_alone_with_an_invalid_project_file_and_no_valid_load() {
        let dir = scratch("cache-first");
        let repo = repo(&dir);
        write(&repo.join(".kamaji.toml"), "[routes.review\n");
        let user = dir.join("user.toml");
        write(&user, "[routes.review]\nskill = \"review-pr\"\n");
        let cache = ConfigCache::new(user, |_: &ConfigError| {});

        let config = cache.get(&repo);

        assert!(config.routes.is_on("review"));
    }

    #[test]
    fn folder_outside_git_uses_user_file_only() {
        let dir = scratch("outside");
        let folder = dir.join("folder");
        std::fs::create_dir_all(&folder).unwrap();
        write(&folder.join(".kamaji.toml"), "[ticket]\nplaceholder = \"P-0\"\n");
        let user = dir.join("user.toml");
        write(&user, "[ticket]\nplaceholder = \"U-0\"\n");

        let config = load_from(&user, &folder).unwrap();

        assert_eq!(config.ticket.placeholder.as_deref(), Some("U-0"));
    }

    #[test]
    fn bare_repo_has_no_project_file() {
        let dir = scratch("bare");
        let source = repo(&dir);
        git(&source, &["commit", "-q", "--allow-empty", "-m", "one"]);
        git(&dir, &["clone", "-q", "--bare", "repo", "bare.git"]);
        git(&dir.join("bare.git"), &["worktree", "add", "-q", "../wt"]);
        for folder in [dir.to_path_buf(), dir.join("bare.git"), dir.join("wt")] {
            write(&folder.join(".kamaji.toml"), "[ticket]\nplaceholder = \"P-0\"\n");
        }

        let config = load_from(&dir.join("user.toml"), &dir.join("wt")).unwrap();

        assert_eq!(config.ticket.placeholder, None);
    }
}
