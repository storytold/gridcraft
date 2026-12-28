//! What the clipboard held while undo groups are open, so a rollback puts back what a replay of the
//! journal ends up with: the clipboard as the commands that weren't rolled back left it.

use crate::Clipboard;

/// The clipboard as one command left it.
#[derive(Clone, Debug)]
struct Step {
    /// The undo group the command ran in, if a rollback can still take it back.
    group: Option<u64>,
    clipboard: Option<Clipboard>,
}

/// The clipboard's steps that can still matter, oldest first: at most one per open group and one
/// that no rollback reaches. Empty while no group is open.
#[derive(Clone, Debug, Default)]
pub(crate) struct ClipLog(Vec<Step>);

impl ClipLog {
    /// Which copy the last step left, if there is a step.
    pub fn last_id(&self) -> Option<Option<u64>> {
        self.0.last().map(|step| step.clipboard.as_ref().map(|c| c.id))
    }

    /// Whether a rollback could still bring back a copy after one in `group` is cancelled now.
    pub fn can_bring_back(&self, group: Option<u64>) -> bool {
        // The group's own last step stays, so what came before it is hidden.
        let from = self.0.iter().rposition(|step| step.group == group).unwrap_or(0);
        self.0.iter().skip(from).any(|step| step.clipboard.is_some())
    }

    /// A command in `group` (`None`: in none) left this on the clipboard.
    pub fn note(&mut self, group: Option<u64>, clipboard: Option<Clipboard>) {
        self.0.push(Step { group, clipboard });
        self.tidy();
    }

    /// The groups `ended` were kept: what ran in them is now part of `outer`.
    pub fn keep(&mut self, ended: &[u64], outer: Option<u64>) {
        for step in self.0.iter_mut().filter(|step| step.group.is_some_and(|g| ended.contains(&g))) {
            step.group = outer;
        }
        self.tidy();
    }

    /// The groups `gone` were rolled back. Returns the clipboard without what ran in them.
    pub fn roll_back(&mut self, gone: &[u64]) -> Option<Clipboard> {
        self.0.retain(|step| step.group.is_none_or(|g| !gone.contains(&g)));
        self.0.last().and_then(|step| step.clipboard.clone())
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// Drops the steps a later one hides whatever is rolled back: those before one no rollback
    /// reaches, and those of the same group.
    fn tidy(&mut self) {
        let last_kept = self.0.iter().rposition(|step| step.group.is_none()).unwrap_or(0);
        self.0.drain(..last_kept);
        let groups: Vec<Option<u64>> = self.0.iter().map(|step| step.group).collect();
        let mut i = 0;
        self.0.retain(|step| {
            i += 1;
            !groups.iter().skip(i).any(|later| *later == step.group)
        });
    }
}
