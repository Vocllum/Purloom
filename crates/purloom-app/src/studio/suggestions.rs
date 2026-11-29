use std::fmt;

use purloom_core::{ClipId, Command, ContainerId, DeviceId, History, LoopRange, TrackId, MAX_TIME};

use super::Studio;
use crate::editor::Applied;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SuggestionId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AskTarget {
    Project,
    Track(TrackId),
    Clip(ClipId),
    Range(LoopRange),
    Device(DeviceId),
    Container(ContainerId),
}

#[derive(Clone, Debug, PartialEq)]
pub struct SuggestionProposal {
    pub id: SuggestionId,
    pub author: String,
    pub base_revision: u64,
    pub target: AskTarget,
    pub summary: String,
    pub commands: Vec<Command>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SuggestionAudition {
    pub id: SuggestionId,
    pub base_revision: u64,
    pub target: AskTarget,
    pub summary: String,
    pub preview_isolated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SuggestionError {
    NoProject,
    Busy,
    EmptyCommands,
    StaleRevision { expected: u64, current: u64 },
    StaleTarget(AskTarget),
    Rejected(String),
}

impl fmt::Display for SuggestionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoProject => f.write_str("no project is open"),
            Self::Busy => f.write_str("cannot process suggestion while another operation is busy"),
            Self::EmptyCommands => f.write_str("suggestion proposal contains no commands"),
            Self::StaleRevision { expected, current } => write!(
                f,
                "stale suggestion revision: expected {expected}, current {current}"
            ),
            Self::StaleTarget(target) => write!(f, "stale suggestion target: {target:?}"),
            Self::Rejected(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for SuggestionError {}

impl Studio {
    pub fn suggestion_audition(&self) -> Option<SuggestionAudition> {
        self.suggestion_audition.clone()
    }

    pub(super) fn clear_suggestion_audition(&mut self) {
        self.suggestion_audition = None;
    }

    pub fn validate_suggestion(
        &self,
        proposal: &SuggestionProposal,
    ) -> Result<(), SuggestionError> {
        if !self.is_open() {
            return Err(SuggestionError::NoProject);
        }
        if self.lifecycle.replacing_or_closing() || self.editor.busy() {
            return Err(SuggestionError::Busy);
        }
        if proposal.commands.is_empty() {
            return Err(SuggestionError::EmptyCommands);
        }
        if proposal.base_revision != self.revision {
            return Err(SuggestionError::StaleRevision {
                expected: proposal.base_revision,
                current: self.revision,
            });
        }
        if !self.ask_target_exists(proposal.target) {
            return Err(SuggestionError::StaleTarget(proposal.target));
        }
        Ok(())
    }

    /// Validates and stages an isolated suggestion audition without mutating `Project`, `History`, `edits()`, or `revision()`.
    pub fn audition_suggestion(
        &mut self,
        proposal: &SuggestionProposal,
    ) -> Result<SuggestionAudition, SuggestionError> {
        self.validate_suggestion(proposal)?;
        self.dry_run_suggestion(proposal)?;
        self.enter_cue_audition_isolation();
        let audition = SuggestionAudition {
            id: proposal.id,
            base_revision: proposal.base_revision,
            target: proposal.target,
            summary: proposal.summary.clone(),
            preview_isolated: true,
        };
        self.suggestion_audition = Some(audition.clone());
        Ok(audition)
    }

    pub fn stop_suggestion_audition(&mut self) -> bool {
        self.suggestion_audition.take().is_some()
    }

    /// Atomically commits `proposal.commands` as a single `Command::Batch` `History` entry.
    pub fn accept_suggestion(
        &mut self,
        proposal: &SuggestionProposal,
    ) -> Result<Applied, SuggestionError> {
        self.validate_suggestion(proposal)?;
        self.dry_run_suggestion(proposal)?;
        let applied = self.commit(Command::Batch(proposal.commands.clone()));
        if !applied.changed {
            let reason = applied
                .message
                .unwrap_or_else(|| "suggestion batch produced no changes".to_owned());
            return Err(SuggestionError::Rejected(reason));
        }
        self.clear_suggestion_audition();
        Ok(applied)
    }

    fn ask_target_exists(&self, target: AskTarget) -> bool {
        match target {
            AskTarget::Project => true,
            AskTarget::Track(id) => self.project.track(id).is_some(),
            AskTarget::Clip(id) => {
                self.project.clips().contains_key(&id)
                    || self.project.note_clip(id).is_some()
                    || self
                        .project
                        .launcher_slots()
                        .values()
                        .any(|clip| clip.id() == id)
            }
            AskTarget::Range(range) => {
                range.start < range.end && range.start.0 >= 0 && range.end.0 <= MAX_TIME
            }
            AskTarget::Device(id) => self.project.device(id).is_some(),
            AskTarget::Container(id) => self.project.container(id).is_some(),
        }
    }

    fn dry_run_suggestion(&self, proposal: &SuggestionProposal) -> Result<(), SuggestionError> {
        let mut scratch = self.project.snapshot();
        let mut history = History::new();
        let changes = history
            .commit_changes(&mut scratch, Command::Batch(proposal.commands.clone()))
            .map_err(|err| SuggestionError::Rejected(err.to_string()))?;
        if changes.is_none() {
            return Err(SuggestionError::Rejected(
                "suggestion batch produced no changes".to_owned(),
            ));
        }
        Ok(())
    }
}
