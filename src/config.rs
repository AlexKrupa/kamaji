//! The config of watchd: built-in defaults, then the user file, then the project file of the repo.
//! A project value replaces the user value for each key.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::local::git;
use crate::paths::home;

const DEFAULTS: &str = r#"
[routes.review]
skill = "review-pr"
args = "{url}"
notify = true

[routes.bump]
skill = "bump"
args = "{url}"
notify = true

[ticket]
"#;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub routes: Routes,
    pub ticket: Ticket,
}

impl Default for Config {
    fn default() -> Config {
        parse(defaults_table(), Path::new("")).expect("the built-in defaults are a valid config")
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Routes {
    pub review: Route,
    pub bump: Route,
}

/// The agent that the hub starts for a route action.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Route {
    pub skill: String,
    /// A template with the variables `url`, `number`, `title`, and `branch`.
    pub args: String,
    /// The followers show one notification for the start of the agent.
    pub notify: bool,
}

impl Route {
    pub fn fill_args(&self, url: &str, number: &str, title: &str, branch: &str) -> Result<String, ConfigError> {
        fill(
            &self.args,
            &[("url", url), ("number", number), ("title", title), ("branch", branch)],
        )
    }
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
    if let Some(file) = std::env::var_os("WATCHD_FAKE_USER_CONFIG").filter(|value| !value.is_empty()) {
        return file.into();
    }
    home().join(".config/watchd/config.toml")
}

/// The file in the main checkout. A folder outside git and a bare repo have none.
fn project_file(repo: &Path) -> Option<PathBuf> {
    let common = git(repo, &["rev-parse", "--path-format=absolute", "--git-common-dir"]).ok()?;
    let common = PathBuf::from(common.trim_end());
    let bare = git(&common, &["config", "--bool", "core.bare"]).unwrap_or_default();
    match bare.trim_end() {
        "true" => None,
        _ => Some(common.parent()?.join(".watchd.toml")),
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

/// The table with the values of the file on top. A missing file is the same as an empty file. The
/// check of each layer gives the path of the file that has the error.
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
            (Some(toml::Value::Table(below)), toml::Value::Table(above)) => toml::Value::Table(merge(below, above)),
            (_, value) => value,
        };
        base.insert(key, value);
    }
    base
}

fn parse(table: toml::Table, path: &Path) -> Result<Config, ConfigError> {
    let config: Config = table
        .try_into()
        .map_err(|error: toml::de::Error| ConfigError::new(path, error.message()))?;
    let error = |key: &str, error: ConfigError| ConfigError::new(path, format!("{key}: {}", error.text));
    for (name, route) in [("review", &config.routes.review), ("bump", &config.routes.bump)] {
        route
            .fill_args("", "", "", "")
            .map_err(|text| error(&format!("routes.{name}.args"), text))?;
    }
    if let Some(url) = &config.ticket.url {
        fill(url, &[("id", "")]).map_err(|text| error("ticket.url", text))?;
    }
    Ok(config)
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

/// A `{` with no `}` stays as it is.
pub fn fill(template: &str, values: &[(&str, &str)]) -> Result<String, ConfigError> {
    let mut filled = String::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        let Some(length) = rest[start..].find('}') else {
            break;
        };
        let name = &rest[start + 1..start + length];
        let Some((_, value)) = values.iter().find(|(key, _)| *key == name) else {
            return Err(ConfigError::new(Path::new(""), format!("unknown variable: {{{name}}}")));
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
    config: Config,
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

    /// With an invalid file, the last valid config of the repo, or the defaults. The error goes to
    /// the log one time for each change of the files.
    pub fn get(&self, repo: &Path) -> Config {
        let mut repos = self.repos.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let cached = repos.entry(repo.to_path_buf()).or_insert_with(|| Cached {
            project: project_file(repo),
            times: [None, None],
            config: Config::default(),
        });
        let times = [modified(Some(&self.user)), modified(cached.project.as_deref())];
        if times != cached.times {
            cached.times = times;
            match load_files(&self.user, cached.project.as_deref()) {
                Ok(config) => cached.config = config,
                Err(error) => (self.log)(&error),
            }
        }
        cached.config.clone()
    }
}

fn defaults_table() -> toml::Table {
    DEFAULTS.parse().expect("the built-in defaults are valid TOML")
}

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, SystemTime};

    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("watchd-config-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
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

        assert_eq!(config.routes.review.skill, "review-pr");
        assert_eq!(config.routes.bump.skill, "bump");
        assert_eq!(config.routes.bump.args, "{url}");
        assert!(config.routes.review.notify);
        assert!(config.routes.bump.notify);
        assert_eq!(config.ticket.url, None);
    }

    #[test]
    fn project_value_replaces_user_value() {
        let dir = scratch("merge");
        let repo = repo(&dir);
        let user = dir.join("user.toml");
        write(
            &user,
            "[routes.review]\nargs = \"{url} a\"\n\n[ticket]\nplaceholder = \"ABC-0\"\n",
        );
        write(&repo.join(".watchd.toml"), "[routes.review]\nargs = \"{url} b\"\n");

        let config = load_from(&user, &repo).unwrap();

        assert_eq!(config.routes.review.args, "{url} b");
        assert_eq!(config.routes.review.skill, "review-pr");
        assert_eq!(config.ticket.placeholder.as_deref(), Some("ABC-0"));
    }

    #[test]
    fn linked_worktree_uses_the_project_file_of_the_main_checkout() {
        let dir = scratch("linked");
        let repo = repo(&dir);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "one"]);
        git(&repo, &["worktree", "add", "-q", "../wt", "-b", "a"]);
        write(&repo.join(".watchd.toml"), "[ticket]\nplaceholder = \"ABC-0\"\n");

        let config = load_from(&dir.join("user.toml"), &dir.join("wt")).unwrap();

        assert_eq!(config.ticket.placeholder.as_deref(), Some("ABC-0"));
    }

    #[test]
    fn unknown_key_is_an_error() {
        let dir = scratch("unknown-key");
        let repo = repo(&dir);
        let project = repo.join(".watchd.toml");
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
        write(&user, "[routes.bump]\nargs = \"{url} {nope}\"\n");

        let error = load_from(&user, &repo).unwrap_err();

        let text = error.to_string();
        assert!(text.starts_with(&format!("{}: ", user.display())), "{text}");
        assert!(text.contains("nope"), "{text}");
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
        let project = repo.join(".watchd.toml");
        write(&project, "[routes.review]\nargs = \"{url} b\"\n");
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

        assert_eq!(first.routes.review.args, "{url} b");
        assert_eq!(second, first);
        let errors = errors.lock().unwrap();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains(&project.display().to_string()), "{errors:?}");
    }

    #[test]
    fn folder_outside_git_uses_user_file_only() {
        let dir = scratch("outside");
        let folder = dir.join("folder");
        std::fs::create_dir_all(&folder).unwrap();
        write(&folder.join(".watchd.toml"), "[ticket]\nplaceholder = \"P-0\"\n");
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
        for folder in [dir.clone(), dir.join("bare.git"), dir.join("wt")] {
            write(&folder.join(".watchd.toml"), "[ticket]\nplaceholder = \"P-0\"\n");
        }

        let config = load_from(&dir.join("user.toml"), &dir.join("wt")).unwrap();

        assert_eq!(config.ticket.placeholder, None);
    }
}
