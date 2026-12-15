use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, OnceLock};
use std::time::Duration;

use purloom_core::Project;

use super::exec::Flight;
use super::{Input, NoticeKind, Studio, StudioEvent, NO_PROJECT};
use crate::lifecycle::recovery::{
    self as journal, CheckpointTarget, Cleanup, JournalError, RecoverySession, UnsavedSlot,
};
use crate::lifecycle::{Generation, Job};

pub use crate::lifecycle::recovery::{
    next_unsaved_recovery_slot, probe_latest_unsaved_recovery, project_dir_of_journal,
    recovery_dir_for, remove_unsaved_recovery_slot, resolve_project_dir, unsaved_recovery_root,
    RecoveredProject, RecoveryProbe, RecoverySnapshotInfo, RecoveryState, RECOVERY_DIR_NAME,
    RECOVERY_JOURNAL_FILE, UNSAVED_RECOVERY_DIR_NAME,
};

const CHECKPOINT_SETTLE_LIMIT: Duration = Duration::from_secs(3);

#[derive(Debug)]
pub enum RecoveryError {
    NoProject,
    NoFolder,
    EditInProgress,
    NotAvailable,
    Changed(String),
    Corrupted(String),
    Io { path: PathBuf, source: io::Error },
    Core(purloom_core::Error),
}

impl fmt::Display for RecoveryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoProject => f.write_str(NO_PROJECT),
            Self::NoFolder => f.write_str("project has no backing folder on disk"),
            Self::EditInProgress => f.write_str("请先完成或取消当前编辑，再写入恢复检查点"),
            Self::NotAvailable => f.write_str("no dirty crash-recovery journal is present"),
            Self::Changed(reason) => f.write_str(reason),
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
            JournalError::Changed(reason) => Self::Changed(reason),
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
    pending_project_offer: bool,
    attempted_s: Option<f64>,
    written_revision: Option<u64>,
    slot: Option<UnsavedSlot>,
    session: Option<RecoverySession>,
    offered: Arc<OnceLock<UnsavedSlot>>,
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

    fn has_checkpoint(&self) -> bool {
        self.in_flight
            || self.written_revision.is_some()
            || self.slot.is_some()
            || self.session.is_some()
    }

    fn due(&self, now_s: f64, interval_s: f64) -> bool {
        self.attempted_s
            .is_none_or(|prev| now_s < prev || now_s - prev >= interval_s)
    }
}

impl Studio {
    pub fn enable_unsaved_recovery_in(&mut self, root: PathBuf) {
        if self.checkpoint.generation != self.lifecycle.generation() {
            self.retire_previous_recovery(None);
        }
        self.set_recovery_folder_override(Some(journal::next_unsaved_recovery_slot(&root)));
    }

    pub fn set_recovery_folder_override(&mut self, folder: Option<PathBuf>) {
        self.checkpoint_state().slot = folder.map(UnsavedSlot::new);
    }

    fn unsaved_slot(&self) -> Option<&UnsavedSlot> {
        self.checkpoint
            .slot
            .as_ref()
            .filter(|_| self.checkpoint.generation == self.lifecycle.generation())
    }

    pub fn recovery_folder_override(&self) -> Option<&Path> {
        self.unsaved_slot().map(UnsavedSlot::path)
    }

    pub fn unsaved_recovery_root(&self) -> Option<&Path> {
        self.recovery_folder_override()?.parent()
    }

    pub(crate) fn take_recovery_offer(
        &mut self,
        path: &Path,
    ) -> Result<UnsavedSlot, RecoveryError> {
        if self.unsaved_recovery_root().is_none() || path.parent() != self.unsaved_recovery_root() {
            return Err(RecoveryError::NotAvailable);
        }
        let offered = &mut self.checkpoint_state().offered;
        if let Some(slot) = offered.get().filter(|slot| slot.path() == path).cloned() {
            *offered = Arc::default();
            return Ok(slot);
        }
        Ok(UnsavedSlot::claim(path)?)
    }

    pub(crate) fn resume_checkpoint(&mut self, target: CheckpointTarget) {
        let state = self.checkpoint_state();
        match target {
            CheckpointTarget::Unsaved(slot) => state.slot = Some(slot),
            CheckpointTarget::Project(session) => state.session = Some(session),
        }
        self.accept_project_checkpoint();
    }

    pub fn recovery_folder(&self) -> Option<&Path> {
        self.recovery_folder_override().or(self.folder.as_deref())
    }

    pub fn write_recovery_checkpoint(&mut self) -> Result<RecoverySnapshotInfo, RecoveryError> {
        if !self.is_open() {
            return Err(RecoveryError::NoProject);
        }
        if self.edit_in_progress() {
            return Err(RecoveryError::EditInProgress);
        }
        if self.checkpoint_state().pending_project_offer {
            return Err(RecoveryError::NotAvailable);
        }
        let folder = self.folder.clone().ok_or(RecoveryError::NoFolder)?;
        let target = self.checkpoint_target(&folder);
        let info = target.write(&folder, &self.project, self.revision)?;
        self.accept_project_checkpoint();
        Ok(info)
    }

    fn checkpoint_target(&mut self, folder: &Path) -> CheckpointTarget {
        if let Some(slot) = self.unsaved_slot() {
            return CheckpointTarget::Unsaved(slot.clone());
        }
        let state = self.checkpoint_state();
        let session = state
            .session
            .get_or_insert_with(|| RecoverySession::new(folder));
        if session.project_dir() != folder {
            *session = RecoverySession::new(folder);
        }
        CheckpointTarget::Project(session.clone())
    }

    pub fn write_recovery_checkpoint_to(
        project_path: &Path,
        project: &Project,
        revision: u64,
    ) -> Result<RecoverySnapshotInfo, RecoveryError> {
        Ok(journal::write_checkpoint(project_path, project, revision)?)
    }

    pub fn mark_recovery_clean_shutdown(&mut self) -> Result<(), RecoveryError> {
        let cleanup = if let Some(slot) = self.checkpoint_state().slot.take() {
            Cleanup::Remove(slot)
        } else if let Some(session) = self.checkpoint.session.take() {
            Cleanup::CleanShutdownSession {
                session,
                revision: self.revision,
            }
        } else {
            let folder = self.folder.clone().ok_or(RecoveryError::NoFolder)?;
            Cleanup::CleanShutdown {
                folder,
                revision: self.revision,
            }
        };
        self.finish_recovery(cleanup)
    }

    pub(super) fn retire_previous_recovery(&mut self, left: Option<PathBuf>) {
        let session = self.checkpoint.session.take();
        let cleanup = match (self.checkpoint.slot.take(), session, left) {
            (Some(slot), _, _) => Cleanup::Remove(slot),
            (None, Some(session), Some(_)) => Cleanup::ClearSession(session),
            (None, _, Some(folder)) if self.checkpoint.has_checkpoint() => Cleanup::Clear(folder),
            (None, _, _) => return,
        };
        if let Err(error) = self.finish_recovery(cleanup) {
            self.warn(format!("清除恢复检查点失败：{error}"));
        }
    }

    fn finish_recovery(&mut self, cleanup: Cleanup) -> Result<(), RecoveryError> {
        if self.checkpoint.in_flight {
            let (completion, receipt) = mpsc::channel();
            self.queue_cleanup(cleanup, Some(completion));
            match receipt.recv_timeout(CHECKPOINT_SETTLE_LIMIT) {
                Ok(result) => result?,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(RecoveryError::NotAvailable)
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        } else {
            cleanup.run()?;
        }
        self.checkpoint.written_revision = None;
        Ok(())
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

    pub fn probe_recovery_points(project_path: &Path) -> Vec<RecoverySnapshotInfo> {
        journal::probe_all(project_path)
    }

    pub fn recover_from_journal_at(journal_path: &Path) -> Result<RecoveredProject, RecoveryError> {
        Ok(journal::recover_at(journal_path)?)
    }

    pub fn recover_from_journal(project_path: &Path) -> Result<RecoveredProject, RecoveryError> {
        Ok(journal::recover(project_path)?)
    }

    pub(crate) fn resume_project(
        folder: &Path,
        offered: Option<&RecoverySnapshotInfo>,
    ) -> Result<(RecoveredProject, CheckpointTarget), RecoveryError> {
        let (recovered, session) = journal::resume_project(folder, offered)?;
        Ok((recovered, CheckpointTarget::Project(session)))
    }

    pub fn clear_recovery(project_path: &Path) -> Result<(), RecoveryError> {
        Ok(journal::clear(project_path)?)
    }

    pub(crate) fn clear_recovery_primary(project_path: &Path) -> Result<(), RecoveryError> {
        Ok(journal::clear_primary(project_path)?)
    }

    pub fn discard_recovery_point(info: &RecoverySnapshotInfo) -> Result<(), RecoveryError> {
        Ok(journal::discard_point(info)?)
    }

    pub(crate) fn clear_own_recovery(&mut self) -> Result<(), RecoveryError> {
        if let Some(session) = self.checkpoint.session.take() {
            session.clear()?;
        } else if let Some(folder) = self.folder.clone() {
            Self::clear_recovery_primary(&folder)?;
        }
        self.forget_written_checkpoint();
        Ok(())
    }

    pub(crate) fn mark_unsaved(&mut self) {
        self.file_ahead = Some(self.lifecycle.generation());
    }

    pub(crate) fn accept_project_checkpoint(&mut self) {
        let revision = self.revision;
        let state = self.checkpoint_state();
        state.written_revision = Some(revision);
        state.pending_project_offer = false;
    }

    pub(crate) fn resume_autosave_after_offer(&mut self, offered: &RecoverySnapshotInfo) {
        let state = self.checkpoint_state();
        if state.slot.is_some() || (state.session.is_some() && !state.pending_project_offer) {
            return;
        }
        let Some(folder) = self.folder.as_deref() else {
            return;
        };
        if self.is_dirty()
            && project_dir_of_journal(&offered.journal_path).as_deref() == Some(folder)
        {
            self.checkpoint
                .session
                .get_or_insert_with(|| RecoverySession::for_deferred_offer(folder));
            self.dismiss_project_checkpoint();
        }
    }

    pub(crate) fn dismiss_project_checkpoint(&mut self) {
        self.checkpoint_state().pending_project_offer = false;
    }

    pub(super) fn forget_written_checkpoint(&mut self) {
        self.checkpoint_state().written_revision = None;
    }

    fn checkpoint_state(&mut self) -> &mut Checkpointing {
        let generation = self.lifecycle.generation();
        self.checkpoint.for_generation(generation)
    }

    fn checkpoint_wanted(&mut self) -> bool {
        if self.edit_in_progress() {
            return false;
        }
        let needed = self.is_open()
            && self.is_dirty()
            && self.recovery_folder().is_some()
            && !self.exec.exit
            && !self.exec.replacing_or_saving();
        let revision = self.revision;
        let state = self.checkpoint_state();
        needed
            && !state.pending_project_offer
            && !state.in_flight
            && !state.probing
            && state.written_revision != Some(revision)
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

    fn queue_cleanup(
        &mut self,
        cleanup: Cleanup,
        completion: Option<mpsc::Sender<Result<(), JournalError>>>,
    ) {
        let generation = self.checkpoint.generation;
        self.checkpoint.in_flight = true;
        let job = Job::ClearRecovery {
            generation,
            cleanup,
            completion,
        };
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
            if let Some(slot) = self.unsaved_slot() {
                self.queue_cleanup(Cleanup::Reset(slot.clone()), None);
            } else if let Some(session) = self.checkpoint.session.clone() {
                self.queue_cleanup(Cleanup::ClearSession(session), None);
            } else if let Some(folder) = self.folder.clone() {
                self.queue_cleanup(Cleanup::Clear(folder), None);
            }
            return false;
        }
        if !self.checkpoint_wanted() || !self.checkpoint_state().due(now_s, interval_s) {
            return false;
        }
        let generation = self.lifecycle.generation();
        let revision = self.revision;
        let Some(folder) = self.folder.clone() else {
            return false;
        };
        let target = self.checkpoint_target(&folder);
        let state = self.checkpoint_state();
        state.in_flight = true;
        state.attempted_s = Some(now_s);
        let job = Job::Checkpoint {
            generation,
            revision,
            snapshot: self.project.snapshot(),
            folder,
            target,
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
            && self.checkpoint.has_checkpoint()
    }

    pub fn request_recovery_probe(&mut self) {
        for input in self.begin_recovery_probe() {
            self.feed(input);
        }
    }

    pub(super) fn begin_recovery_probe(&mut self) -> Vec<Input> {
        let generation = self.lifecycle.generation();
        if self.checkpoint_state().probing || self.checkpoint.offered.get().is_some() {
            return Vec::new();
        }
        let (folder, claim) = if let Some(root) = self.unsaved_recovery_root() {
            (root.to_owned(), Some(Arc::clone(&self.checkpoint.offered)))
        } else if let Some(folder) = self.folder.clone() {
            (folder, None)
        } else {
            return Vec::new();
        };
        self.checkpoint.probing = true;
        self.exec.dispatch(
            Job::Probe {
                generation,
                folder,
                claim,
            },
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
        match probe {
            RecoveryProbe::Available(info) => {
                self.checkpoint_state().pending_project_offer = self.unsaved_slot().is_none();
                let folder = self
                    .checkpoint_state()
                    .offered
                    .get()
                    .map(|slot| slot.path().to_owned())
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
