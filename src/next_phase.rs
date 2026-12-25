//! The text that tells the agent the next phases of its work.

use crate::config::{Config, PhaseEntry};
use crate::core::role::Role;
use crate::core::worktrees::PhaseSource;

const SKIP: &str = "Skip a phase if the method says so.";

/// The phases of `theirs` work do not come from its kind.
pub fn after_kind(config: &Config, work: &PhaseSource) -> Option<String> {
    if work.role == Some(Role::Theirs) {
        return None;
    }
    let kind = work.kind.as_deref()?;
    let steps = steps(config, &phases_of(config, work))?;
    Some(format!("Kind `{kind}`. Next: {steps} {SKIP}"))
}

/// The text after a file of `phase` is saved. The agent can still edit the file, so the phase is not
/// done yet.
pub fn after_file(config: &Config, work: &PhaseSource, phase: &str) -> Option<String> {
    let phases = phases_of(config, work);
    let position = phases.iter().position(|name| name == phase)?;
    let steps = steps(config, &phases[position + 1..])?;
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
fn steps(config: &Config, phases: &[String]) -> Option<String> {
    let entries: Vec<(&String, &PhaseEntry)> = phases
        .iter()
        .filter_map(|name| Some((name, config.phases.0.get(name)?)))
        .collect();
    let count = entries
        .iter()
        .position(|(_, phase)| phase.folder.is_some())
        .map_or(entries.len(), |index| index + 1);
    let steps: Vec<String> = entries[..count]
        .iter()
        .map(|(name, phase)| step(config, name, phase))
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
