use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use purloom_core::Project;

use super::exec::Flight;
use super::{Input, NoticeKind, Studio, StudioEvent, NO_PROJECT};
use crate::lifecycle::recovery::{self as journal, JournalError};
use crate::lifecycle::{Generation, Job};

pub use crate::lifecycle::recovery::{
    next_unsaved_recovery_slot, probe_latest_unsaved_recovery, recovery_dir_for,
    remove_unsaved_recovery_slot, resolve_project_dir, unsaved_recovery_root, RecoveredProject,
    RecoveryProbe, RecoverySnapshotInfo, RecoveryState, RECOVERY_DIR_NAME, RECOVERY_JOURNAL_FILE,
    UNSAVED_RECOVERY_DIR_NAME,
};

const CHECKPOINT_SETTLE_LIMIT: Duration = Duration::from_secs(3);

#[derive(Debug)]
pub enum RecoveryError {
    NoProject,
    NoFolder,
    NotAvailable,
    Corrupted(String),
    Io { path: PathBuf, source: io::Error },
    Core(purloom_core::Error),
}

impl fmt::Display for RecoveryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoProject => f.write_str(NO_PROJECT),
            Self::NoFolder => f.write_str("project has no backing folder on disk"),
            Self::NotAvailable => f.write_str("no dirty crash-recovery journal is present"),
            Self::Corrupted(reason) => write!(f, "corrupted crash-recovery journal: {reason}"),
            Self::Io { path, source } => {
                write!(f, "recovery I/O error at {}: {source}", path.display())
            }
            Self::Core(err) => write!(f, "recovery project validation error: {err}"),
        }
    }
}

impl std::error::Error for RecoveryError {}

impl From<purloom_core::Error> for RecoveryError {
    fn from(value: purloom_core::Error) -> Self {
        Self::Core(value)
    }
}

impl From<JournalError> for RecoveryError {
    fn from(value: JournalError) -> Self {
        match value {
            JournalError::NotAvailable => Self::NotAvailable,
            JournalError::Corrupted(reason) => Self::Corrupted(reason),
            JournalError::Io { path, source } => Self::Io { path, source },
            JournalError::Core(error) => Self::Core(error),
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Checkpointing {
    generation: Generation,
    in_flight: bool,
    probing: bool,
    attempted_s: Option<f64>,
    written_revision: Option<u64>,
    recovery_folder_override: Option<PathBuf>,
    unsaved_recovery_root: Option<PathBuf>,
    probed_folder: Option<PathBuf>,
}

impl Checkpointing {
    fn for_generation(&mut self, generation: Generation) -> &mut Self {
        if self.generation != generation {
            *self = Self {
                generation,
                ..Self::default()
            };
        }
        self
    }

    fn due(&self, now_s: f64, interval_s: f64) -> bool {
        self.attempted_s
            .is_none_or(|prev| now_s < prev || now_s - prev >= interval_s)
    }
}

impl Studio {
    pub fn enable_unsaved_recovery_in(&mut self, root: PathBuf) {
        let slot = journal::next_unsaved_recovery_slot(&root);
        let state = self.checkpoint_state();
        state.unsaved_recovery_root = Some(root);
        state.recovery_folder_override = Some(slot);
    }

    pub fn set_recovery_folder_override(&mut self, folder: Option<PathBuf>) {
        self.checkpoint_state().recovery_folder_override = folder;
    }

    pub fn recovery_folder_override(&self) -> Option<&Path> {
        if self.checkpoint.generation == self.lifecycle.generation() {
            self.checkpoint.recovery_folder_override.as_deref()
        } else {
            None
        }
    }

    pub fn unsaved_recovery_root(&self) -> Option<&Path> {
        if self.checkpoint.generation == self.lifecycle.generation() {
            self.checkpoint.unsaved_recovery_root.as_deref()
        } else {
            None
        }
    }

    pub fn recovery_folder(&self) -> Option<&Path> {
        self.recovery_folder_override().or(self.folder.as_deref())
    }

    pub fn write_recovery_checkpoint(&self) -> Result<RecoverySnapshotInfo, RecoveryError> {
        if !self.is_open() {
            return Err(RecoveryError::NoProject);
        }
        let Some(folder) = self.recovery_folder() else {
            return Err(RecoveryError::NoFolder);
        };
        Self::write_recovery_checkpoint_to(folder, &self.project, self.revision)
    }

    pub fn write_recovery_checkpoint_to(
        project_path: &Path,
        project: &Project,
        revision: u64,
    ) -> Result<RecoverySnapshotInfo, RecoveryError> {
        Ok(journal::write_checkpoint(project_path, project, revision)?)
    }

    pub fn mark_recovery_clean_shutdown(&mut self) -> Result<(), RecoveryError> {
        let override_slot = self.recovery_folder_override().map(Path::to_path_buf);
        let Some(folder) = self.recovery_folder().map(Path::to_path_buf) else {
            return Err(RecoveryError::NoFolder);
        };
        self.settle_checkpoint();
        if let Some(slot) = override_slot {
            journal::remove_unsaved_recovery_slot(&slot)?;
            self.checkpoint_state().written_revision = None;
            return Ok(());
        }
        Self::mark_recovery_clean_shutdown_at(&folder, self.revision)
    }

    pub fn mark_recovery_clean_shutdown_at(
        project_path: &Path,
        revision: u64,
    ) -> Result<(), RecoveryError> {
        Ok(journal::mark_clean_shutdown(project_path, revision)?)
    }

    pub fn probe_recovery(project_path: &Path) -> RecoveryProbe {
        journal::probe(project_path)
    }

    pub fn recover_from_journal(project_path: &Path) -> Result<RecoveredProject, RecoveryError> {
        Ok(journal::recover(project_path)?)
    }

    pub fn clear_recovery(project_path: &Path) -> Result<(), RecoveryError> {
        Ok(journal::clear(project_path)?)
    }

    pub(crate) fn mark_unsaved(&mut self) {
        self.file_ahead = Some(self.lifecycle.generation());
    }

    pub(super) fn settle_checkpoint(&mut self) {
        let deadline = Instant::now() + CHECKPOINT_SETTLE_LIMIT;
        while self.checkpoint_state().in_flight && Instant::now() < deadline {
            self.drain_worker();
            if self.checkpoint_state().in_flight {
                thread::sleep(Duration::from_millis(1));
            }
        }
    }

    pub(super) fn forget_written_checkpoint(&mut self) {
        self.checkpoint_state().written_revision = None;
    }

    fn checkpoint_state(&mut self) -> &mut Checkpointing {
        let generation = self.lifecycle.generation();
        self.checkpoint.for_generation(generation)
    }

    fn checkpoint_wanted(&mut self) -> bool {
        // A held control may be auditioning an edit that Escape will roll back.
        if self.editor.busy() {
            return false;
        }
        let needed = self.is_open()
            && self.is_dirty()
            && self.recovery_folder().is_some()
            && !self.exec.exit
            && !self.exec.replacing_or_saving();
        let revision = self.revision;
        let state = self.checkpoint_state();
        needed && !state.in_flight && !state.probing && state.written_revision != Some(revision)
    }

    fn checkpoint_stale(&mut self) -> bool {
        let settled = self.is_open()
            && !self.is_dirty()
            && self.recovery_folder().is_some()
            && !self.exec.exit
            && !self.exec.replacing_or_saving();
        let state = self.checkpoint_state();
        settled && state.written_revision.is_some() && !state.in_flight && !state.probing
    }

    fn retire_checkpoint(&mut self) {
        let generation = self.lifecycle.generation();
        let folder = self
            .recovery_folder()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        self.checkpoint_state().in_flight = true;
        let job = Job::ClearRecovery { generation, folder };
        let landed = self
            .exec
            .dispatch(job, Flight::ClearRecovery { generation });
        for input in landed {
            self.feed(input);
        }
    }

    pub(super) fn recovery_cleared(&mut self, generation: Generation, result: Result<(), String>) {
        if generation != self.lifecycle.generation() {
            return;
        }
        let state = self.checkpoint_state();
        state.in_flight = false;
        state.written_revision = None;
        if let Err(text) = result {
            self.events.push(StudioEvent::Notice {
                kind: NoticeKind::Warning,
                text: format!("清除恢复检查点失败：{text}"),
            });
        }
    }

    pub fn checkpoint_if_due(&mut self, now_s: f64, interval_s: f64) -> bool {
        if self.checkpoint_stale() {
            self.retire_checkpoint();
            return false;
        }
        if !self.checkpoint_wanted() || !self.checkpoint_state().due(now_s, interval_s) {
            return false;
        }
        let generation = self.lifecycle.generation();
        let revision = self.revision;
        let folder = self
            .recovery_folder()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let state = self.checkpoint_state();
        state.in_flight = true;
        state.attempted_s = Some(now_s);
        let job = Job::Checkpoint {
            generation,
            revision,
            snapshot: self.project.snapshot(),
            folder,
        };
        let landed = self.exec.dispatch(
            job,
            Flight::Checkpoint {
                generation,
                revision,
            },
        );
        for input in landed {
            self.feed(input);
        }
        true
    }

    pub fn checkpoint_wake_at(&mut self, interval_s: f64) -> Option<f64> {
        if !self.checkpoint_wanted() {
            return None;
        }
        self.checkpoint_state()
            .attempted_s
            .map(|attempted| attempted + interval_s)
    }

    pub(super) fn checkpoint_finished(
        &mut self,
        generation: Generation,
        revision: u64,
        result: Result<RecoverySnapshotInfo, String>,
    ) {
        if generation != self.lifecycle.generation() {
            return;
        }
        let state = self.checkpoint_state();
        state.in_flight = false;
        match result {
            Ok(_) => state.written_revision = Some(revision),
            Err(text) => self.events.push(StudioEvent::Notice {
                kind: NoticeKind::Error,
                text: format!("自动保存恢复检查点失败：{text}"),
            }),
        }
    }

    pub(crate) fn has_session_checkpoint(&self) -> bool {
        self.checkpoint.generation == self.lifecycle.generation()
            && (self.checkpoint.in_flight
                || self.checkpoint.written_revision.is_some()
                || self.recovery_folder_override().is_some())
    }

    pub fn request_recovery_probe(&mut self) {
        for input in self.begin_recovery_probe() {
            self.feed(input);
        }
    }

    pub(super) fn begin_recovery_probe(&mut self) -> Vec<Input> {
        if let Some(root) = self.unsaved_recovery_root().map(Path::to_path_buf) {
            let current_slot = self.recovery_folder_override().map(Path::to_path_buf);
            let Some((slot_dir, _)) =
                journal::probe_latest_unsaved_recovery(&root, current_slot.as_deref())
            else {
                return Vec::new();
            };
            let generation = self.lifecycle.generation();
            let state = self.checkpoint_state();
            state.probing = true;
            state.probed_folder = Some(slot_dir.clone());
            return self.exec.dispatch(
                Job::Probe {
                    generation,
                    folder: slot_dir,
                },
                Flight::Probe { generation },
            );
        }
        let Some(folder) = self.folder.clone() else {
            return Vec::new();
        };
        let generation = self.lifecycle.generation();
        let state = self.checkpoint_state();
        state.probing = true;
        state.probed_folder = Some(folder.clone());
        self.exec.dispatch(
            Job::Probe { generation, folder },
            Flight::Probe { generation },
        )
    }

    pub(super) fn recovery_probed(&mut self, generation: Generation, probe: RecoveryProbe) {
        if generation != self.lifecycle.generation() {
            return;
        }
        self.checkpoint_state().probing = false;
        self.offer_recovery(probe);
    }

    pub(super) fn offer_recovery(&mut self, probe: RecoveryProbe) {
        let probed_folder = self.checkpoint_state().probed_folder.take();
        match probe {
            RecoveryProbe::Available(info) => {
                let folder = probed_folder
                    .or_else(|| self.folder.clone())
                    .unwrap_or_default();
                self.events
                    .push(StudioEvent::RecoveryOffered { folder, info });
            }
            RecoveryProbe::Corrupted { reason, .. } => {
                self.warn(format!("这个工程的崩溃恢复检查点无法使用：{reason}"));
            }
            RecoveryProbe::Clean | RecoveryProbe::None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::lifecycle::{Done, Opened};
    use crate::studio::{Replacement, Services};

    fn studio() -> Studio {
        Studio::from_project(
            Project::new(),
            BTreeMap::new(),
            PathBuf::from("song"),
            Services::headless(),
        )
    }

    fn info() -> RecoverySnapshotInfo {
        RecoverySnapshotInfo {
            project_identity: "song".to_owned(),
            revision: 3,
            timestamp_ms: 1,
            checkpoint_file: "checkpoint-rev-3.purloom".to_owned(),
            checkpoint_blake3: String::new(),
            checkpoint_bytes: 0,
            journal_path: PathBuf::new(),
            checkpoint_path: PathBuf::new(),
        }
    }

    fn opened(recovery: RecoveryProbe) -> Replacement {
        Replacement::Opened(Opened {
            folder: PathBuf::from("other"),
            project: Project::new(),
            statuses: Vec::new(),
            recovery,
        })
    }

    #[test]
    fn an_open_that_finds_a_dirty_journal_offers_it_together_with_the_project() {
        let mut studio = studio();
        studio.replace(opened(RecoveryProbe::Available(info())));
        assert!(matches!(
            studio.take_events().as_slice(),
            [StudioEvent::Opened { .. }, StudioEvent::RecoveryOffered { folder, .. }]
                if folder == Path::new("other")
        ));
    }

    #[test]
    fn an_open_without_a_usable_journal_offers_nothing() {
        let mut studio = studio();
        studio.replace(opened(RecoveryProbe::None));
        studio.replace(opened(RecoveryProbe::Clean));
        assert!(studio
            .take_events()
            .iter()
            .all(|event| matches!(event, StudioEvent::Opened { .. })));
    }

    #[test]
    fn a_probe_answer_for_a_replaced_project_is_dropped() {
        let mut studio = studio();
        let stale = Generation(studio.generation().0 + 1);
        studio.feed(Input::Done(Done::Probed {
            generation: stale,
            probe: RecoveryProbe::Available(info()),
        }));
        assert!(studio.take_events().is_empty());

        let current = studio.generation();
        studio.feed(Input::Done(Done::Probed {
            generation: current,
            probe: RecoveryProbe::Available(info()),
        }));
        assert!(matches!(
            studio.take_events().as_slice(),
            [StudioEvent::RecoveryOffered { .. }]
        ));
    }

    #[test]
    fn a_checkpoint_answer_for_a_replaced_project_is_dropped() {
        let mut studio = studio();
        let stale = Generation(studio.generation().0 + 1);
        studio.feed(Input::Done(Done::Checkpointed {
            generation: stale,
            revision: 1,
            result: Err("disk full".to_owned()),
        }));
        assert!(studio.take_events().is_empty());

        let current = studio.generation();
        studio.feed(Input::Done(Done::Checkpointed {
            generation: current,
            revision: 1,
            result: Err("disk full".to_owned()),
        }));
        assert!(matches!(
            studio.take_events().as_slice(),
            [StudioEvent::Notice { kind: NoticeKind::Error, text }]
                if text.starts_with("自动保存恢复检查点失败") && text.contains("disk full")
        ));
    }

    #[test]
    fn a_damaged_checkpoint_is_reported_and_not_offered() {
        let mut studio = studio();
        let current = studio.generation();
        studio.feed(Input::Done(Done::Probed {
            generation: current,
            probe: RecoveryProbe::Corrupted {
                reason: "BLAKE3 mismatch".to_owned(),
                journal_path: PathBuf::new(),
            },
        }));
        assert!(matches!(
            studio.take_events().as_slice(),
            [StudioEvent::Notice { kind: NoticeKind::Warning, text }]
                if text.starts_with("这个工程的崩溃恢复检查点无法使用") && text.contains("BLAKE3 mismatch")
        ));
    }
}
