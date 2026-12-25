/// A work with no kind has no phases.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PhaseList {
    pub phases: Vec<String>,
    pub on_commit: Option<String>,
}

impl PhaseList {
    pub fn is_before_commits(&self, phase: &str) -> bool {
        let position = |name: &str| self.phases.iter().position(|known| known == name);
        let on_commit = self.on_commit.as_deref().and_then(position);
        position(phase)
            .zip(on_commit)
            .is_some_and(|(phase, on_commit)| phase < on_commit)
    }
}
