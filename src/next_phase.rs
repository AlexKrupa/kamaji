use crate::config::{Config, PhaseEntry};
use crate::core::phase::Phase;
use crate::core::role::Role;
use crate::core::worktrees::PhaseSource;
use crate::paths::{absolute, root};

const SKIP: &str = "Skip a phase if the method says so.";

/// The method gives these two names a fixed meaning: the code goes into a PR, and the code gets into
/// the trunk.
const PR: &str = "pr";
const MERGE: &str = "merge";

pub struct CurrentWork {
    pub source: PhaseSource,
    pub phase: Option<Phase>,
    pub files: Vec<String>,
}

/// The phases that finish the code of `kind`.
struct Ending<'a> {
    kind: &'a str,
    phases: &'a [String],
}

impl Ending<'_> {
    fn has_pr(&self) -> bool {
        has(self.phases, PR)
    }
}

fn has(phases: &[String], name: &str) -> bool {
    phases.iter().any(|phase| phase == name)
}

/// Without git, there is no commit, PR, or merge, so the text does not say how code ends.
pub fn context(config: &Config, role: Option<Role>, work: Option<&CurrentWork>, has_git: bool) -> Option<String> {
    if config.kinds.0.is_empty() {
        return None;
    }
    let workflow = match role {
        Some(Role::Theirs) if config.workflow.theirs.is_empty() => return None,
        Some(Role::Theirs) => vec![format!("theirs: {}", config.workflow.theirs.join(" > "))],
        Some(Role::Hub | Role::Mine | Role::Bot) | None => match has_git {
            true => kind_lines(config, &endings(config))
                .into_iter()
                .chain(ending_rules(config))
                .collect(),
            false => kind_lines(config, &[]),
        },
    };
    let title = "# Workflow of this repo".to_string();
    let current = work.map(|work| current_lines(config, work)).unwrap_or_default();
    let lines: Vec<String> = [title].into_iter().chain(workflow).chain(current).collect();
    Some(lines.join("\n"))
}

fn kind_lines(config: &Config, endings: &[Ending]) -> Vec<String> {
    let line = |(kind, phases): (&String, &Vec<String>)| {
        let line = format!("{kind}: {}", phases.join(" > "));
        let has_own = endings.iter().any(|ending| ending.kind == kind);
        match &different(endings)[..] {
            _ if has_own => line,
            [] => line,
            [only] => format!("{line}. Code from it ends with: {}", only.phases.join(" > ")),
            several => {
                let ends = several
                    .iter()
                    .map(|ending| format!("as in `{}`: {}", ending.kind, ending.phases.join(" > ")));
                format!("{line}. Code from it ends {}", ends.collect::<Vec<_>>().join(", or "))
            }
        }
    };
    config.kinds.0.iter().map(line).collect()
}

fn ending_rules(config: &Config) -> Vec<String> {
    let uses = |name: &str| config.kinds.0.values().any(|phases| has(phases, name));
    let endings = endings(config);
    let texts = match (uses(PR), uses(MERGE)) {
        (false, true) => vec![
            "This repo does not use PRs. Finished code is merged into the trunk and pushed.",
            "Do not offer or open a PR.",
        ],
        (false, false) => vec!["This repo does not use PRs. Do not offer or open a PR."],
        (true, _) if endings.iter().all(Ending::has_pr) => {
            vec!["Finished code goes into a PR. Do not merge it yourself."]
        }
        (true, _) => return endings.iter().map(ending_rule).collect(),
    };
    texts.into_iter().map(str::to_string).collect()
}

fn ending_rule(ending: &Ending) -> String {
    let rule = match ending.has_pr() {
        true => "goes into a PR. Do not merge it yourself.",
        false => "is merged into the trunk and pushed. Do not offer or open a PR for it.",
    };
    format!("Finished code of `{}` {rule}", ending.kind)
}

/// The files with the rules are here, because a compaction removes them from the context.
fn current_lines(config: &Config, work: &CurrentWork) -> Vec<String> {
    let phases = phases_of(config, &work.source);
    let kind = work
        .source
        .kind
        .as_ref()
        .filter(|_| work.source.role != Some(Role::Theirs));
    let phase = work.phase.clone().map(String::from);
    let next = match &phase {
        Some(phase) => match phases.iter().position(|name| name == phase) {
            Some(index) => &phases[index + 1..],
            None => &[],
        },
        None => &phases[..],
    };
    let phase = phase.map(|name| match config.phases.0.get(&name) {
        Some(entry) => step(config, &name, entry),
        None => format!("`{name}`."),
    });
    let method = config.workflow.instructions.as_deref().map(absolute);
    let rules = [root().join("references/workflow.md").display().to_string()]
        .into_iter()
        .chain(method);
    let list = |title: &str, files: Vec<String>| match files.is_empty() {
        true => Vec::new(),
        false => {
            let files = files.into_iter().map(|file| format!("- {file}"));
            [title.to_string()].into_iter().chain(files).collect()
        }
    };
    let texts = [
        Some("## Current work".to_string()),
        kind.map(|kind| format!("Kind: `{kind}`.")),
        phase.map(|phase| format!("Phase: {phase}")),
        steps(config, next).map(|steps| format!("Next: {steps} {SKIP}")),
    ];
    let files = list("Saved files:", work.files.clone());
    let rules = list(
        "Read these rule files again if they are not in your context:",
        rules.collect(),
    );
    texts.into_iter().flatten().chain(files).chain(rules).collect()
}

/// `theirs` work has no own code.
pub fn after_commit(config: &Config, work: &PhaseSource) -> Option<String> {
    if work.role == Some(Role::Theirs) {
        return None;
    }
    let endings = endings(config);
    let own = endings.iter().find(|ending| Some(ending.kind) == work.kind.as_deref());
    let possible = own.map_or_else(|| different(&endings), |own| vec![own]);
    let next = match possible[..] {
        [] => return None,
        [only] => format!(": {}", ending_steps(config, only)?),
        _ => {
            let steps = possible.iter().filter_map(|ending| {
                let steps = ending_steps(config, ending)?;
                Some(format!("as in `{}`: {steps}", ending.kind))
            });
            format!(", {}", steps.collect::<Vec<_>>().join(" Or "))
        }
    };
    Some(format!("When the implementation is done, next in this repo{next}"))
}

fn ending_steps(config: &Config, ending: &Ending) -> Option<String> {
    let rule = match ending.has_pr() {
        true => "Do not merge the PR.",
        false => "No PR.",
    };
    Some(format!("{} {rule}", steps(config, ending.phases)?))
}

/// The phases after the one that commits start, for each kind that has `pr` or `merge` there. In a
/// kind with no such start, they begin with the first of these two names.
fn endings(config: &Config) -> Vec<Ending<'_>> {
    let is_end = |name: &String| name == PR || name == MERGE;
    config
        .kinds
        .0
        .iter()
        .filter_map(|(kind, phases)| {
            let on_commit = config.phase_list(None, Some(kind)).on_commit;
            let start = match on_commit.and_then(|start| phases.iter().position(|name| *name == start)) {
                Some(index) => index + 1,
                None => phases.iter().position(is_end)?,
            };
            let phases = &phases[start..];
            phases.iter().any(is_end).then_some(Ending { kind, phases })
        })
        .collect()
}

/// Of the endings with the same phases, only the first one.
fn different<'a>(endings: &'a [Ending<'a>]) -> Vec<&'a Ending<'a>> {
    let mut different: Vec<&Ending> = Vec::new();
    for ending in endings {
        if !different.iter().any(|known| known.phases == ending.phases) {
            different.push(ending);
        }
    }
    different
}

/// The phases of `theirs` work do not come from its kind.
pub fn after_kind(config: &Config, work: &PhaseSource) -> Option<String> {
    if work.role == Some(Role::Theirs) {
        return None;
    }
    let kind = work.kind.as_deref()?;
    let phases = phases_of(config, work);
    let steps = steps(config, up_to_file(config, &phases))?;
    Some(format!("Kind `{kind}`. Next: {steps} {SKIP}"))
}

/// The agent can still edit the file, so the phase is not done yet.
pub fn after_file(config: &Config, work: &PhaseSource, phase: &str) -> Option<String> {
    let phases = phases_of(config, work);
    let position = phases.iter().position(|name| name == phase)?;
    let steps = steps(config, up_to_file(config, &phases[position + 1..]))?;
    let next = match config.phases.0.get(phase)?.approval {
        true => "stop and wait for the approval of the user. After the approval, next",
        false => "next",
    };
    Some(format!(
        "The file of the phase `{phase}` is saved. When the phase is done, {next}: {steps} {SKIP}"
    ))
}

fn phases_of(config: &Config, work: &PhaseSource) -> Vec<String> {
    config.phase_list(work.role, work.kind.as_deref()).phases
}

/// The phases up to and with the first one that has a folder: a phase with no file gives no text
/// later.
fn up_to_file<'a>(config: &Config, phases: &'a [String]) -> &'a [String] {
    let has_folder = |name: &String| config.phases.0.get(name).is_some_and(|phase| phase.folder.is_some());
    let count = phases
        .iter()
        .position(has_folder)
        .map_or(phases.len(), |index| index + 1);
    &phases[..count]
}

fn steps(config: &Config, phases: &[String]) -> Option<String> {
    let steps: Vec<String> = phases
        .iter()
        .filter_map(|name| Some(step(config, name, config.phases.0.get(name)?)))
        .collect();
    (!steps.is_empty()).then(|| steps.join(" Then: "))
}

fn step(config: &Config, name: &str, phase: &PhaseEntry) -> String {
    let skill = match &phase.skill {
        Some(skill) => format!("skill `{}`", config.skills.resolve(skill)),
        None => "no skill".to_string(),
    };
    let stop = match phase.approval {
        true => ", then stop and wait for the approval of the user",
        false => "",
    };
    format!("`{name}`, {skill}{stop}.")
}

#[cfg(test)]
mod tests {
    use super::*;

    const PHASES: &str = r#"
[workflow]
theirs = ["look"]

[phases.sketch]
skill = "refine"
folder = "sketches"
approval = true

[phases.build]
starts_on = "commit"

[phases.check]
skill = "checker"

[phases.pr]

[phases.merge]

[phases.tell]
folder = "news"

[phases.look]

[skills]
checker = "my-checker"
"#;

    fn config(kinds: &str) -> Config {
        Config::of(&format!("{PHASES}\n[kinds]\n{kinds}"))
    }

    fn source(role: Role, kind: Option<&str>) -> PhaseSource {
        PhaseSource {
            role: Some(role),
            kind: kind.map(str::to_string),
        }
    }

    fn block(kinds: &str) -> String {
        context(&config(kinds), None, None, true).unwrap_or_default()
    }

    fn commit_line(kinds: &str, kind: Option<&str>) -> Option<String> {
        after_commit(&config(kinds), &source(Role::Mine, kind))
    }

    const MERGE_ONLY: &str = r#"
change = ["sketch", "build", "check", "merge"]
question = ["build", "tell"]
"#;
    const WITH_PR: &str = r#"
change = ["sketch", "build", "check", "pr", "merge"]
question = ["build", "tell"]
"#;
    const MIXED: &str = r#"
change = ["sketch", "build", "check", "pr"]
fix = ["build", "merge"]
question = ["build", "tell"]
"#;

    #[test]
    fn a_repo_with_no_pr_phase_merges_and_opens_no_pr() {
        assert_eq!(
            block(MERGE_ONLY),
            "# Workflow of this repo\n\
             change: sketch > build > check > merge\n\
             question: build > tell. Code from it ends with: check > merge\n\
             This repo does not use PRs. Finished code is merged into the trunk and pushed.\n\
             Do not offer or open a PR."
        );
        let line = "When the implementation is done, next in this repo: `check`, skill `my-checker`. \
                    Then: `merge`, no skill. No PR.";
        for kind in [Some("change"), Some("question"), None] {
            assert_eq!(commit_line(MERGE_ONLY, kind).as_deref(), Some(line), "{kind:?}");
        }
    }

    #[test]
    fn a_repo_with_a_pr_phase_does_not_let_the_agent_merge() {
        assert_eq!(
            block(WITH_PR),
            "# Workflow of this repo\n\
             change: sketch > build > check > pr > merge\n\
             question: build > tell. Code from it ends with: check > pr > merge\n\
             Finished code goes into a PR. Do not merge it yourself."
        );
        assert_eq!(
            commit_line(WITH_PR, Some("question")).unwrap(),
            "When the implementation is done, next in this repo: `check`, skill `my-checker`. \
             Then: `pr`, no skill. Then: `merge`, no skill. Do not merge the PR."
        );
    }

    #[test]
    fn different_endings_each_have_their_kind() {
        assert_eq!(
            block(MIXED),
            "# Workflow of this repo\n\
             change: sketch > build > check > pr\n\
             fix: build > merge\n\
             question: build > tell. Code from it ends as in `change`: check > pr, or as in `fix`: merge\n\
             Finished code of `change` goes into a PR. Do not merge it yourself.\n\
             Finished code of `fix` is merged into the trunk and pushed. Do not offer or open a PR for it."
        );
        assert_eq!(
            commit_line(MIXED, Some("fix")).unwrap(),
            "When the implementation is done, next in this repo: `merge`, no skill. No PR."
        );
        assert_eq!(
            commit_line(MIXED, Some("question")).unwrap(),
            "When the implementation is done, next in this repo, as in `change`: `check`, skill `my-checker`. \
             Then: `pr`, no skill. Do not merge the PR. Or as in `fix`: `merge`, no skill. No PR."
        );
    }

    #[test]
    fn kinds_with_no_ending_give_no_commit_line() {
        let kinds = r#"question = ["build", "tell"]"#;

        assert_eq!(
            block(kinds),
            "# Workflow of this repo\n\
             question: build > tell\n\
             This repo does not use PRs. Do not offer or open a PR."
        );
        assert_eq!(commit_line(kinds, Some("question")), None);
    }

    #[test]
    fn an_ending_with_no_commit_phase_starts_at_the_pr_or_the_merge() {
        let kinds = r#"change = ["sketch", "check", "pr", "merge"]"#;

        assert_eq!(
            commit_line(kinds, Some("change")).unwrap(),
            "When the implementation is done, next in this repo: `pr`, no skill. Then: `merge`, no skill. \
             Do not merge the PR."
        );
    }

    #[test]
    fn theirs_work_has_only_its_own_phases() {
        let config = config(MERGE_ONLY);

        assert_eq!(
            context(&config, Some(Role::Theirs), None, true).unwrap(),
            "# Workflow of this repo\ntheirs: look"
        );
        assert_eq!(after_commit(&config, &source(Role::Theirs, Some("change"))), None);
    }

    #[test]
    fn a_config_with_no_kinds_gives_no_text() {
        assert_eq!(context(&config(""), None, None, true), None);
        assert_eq!(commit_line("", None), None);
    }

    #[test]
    fn the_current_work_has_all_its_next_phases() {
        let current = |phase: Option<&str>| {
            let work = CurrentWork {
                source: source(Role::Mine, Some("change")),
                phase: phase.map(|name| Phase::from(name.to_string())),
                files: Vec::new(),
            };
            let text = context(&config(MERGE_ONLY), Some(Role::Mine), Some(&work), true).unwrap();
            let (_, current) = text.split_once("## Current work\n").unwrap();
            let (current, _) = current.split_once("\nRead these rule files").unwrap();
            current.to_string()
        };

        assert_eq!(
            current(Some("sketch")),
            "Kind: `change`.\n\
             Phase: `sketch`, skill `refine`, then stop and wait for the approval of the user.\n\
             Next: `build`, no skill. Then: `check`, skill `my-checker`. Then: `merge`, no skill. \
             Skip a phase if the method says so."
        );
        assert_eq!(current(Some("merge")), "Kind: `change`.\nPhase: `merge`, no skill.");
        assert_eq!(current(Some("watching")), "Kind: `change`.\nPhase: `watching`.");
        assert!(current(None).starts_with("Kind: `change`.\nNext: `sketch`, skill `refine`"));
    }
}
