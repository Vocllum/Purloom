use std::collections::VecDeque;
use std::path::PathBuf;

use purloom_core::{DeviceId, TrackId};

use super::{RecordedClip, RecordingError};

use crate::export_job::ExportSummary;
use crate::lifecycle::recovery::RecoverySnapshotInfo;
use crate::lifecycle::{Generation, SuiteInsertTarget};
use crate::playback::PlaybackState;

pub const EVENT_LIMIT: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeKind {
    Info,
    Warning,
    Error,
}

#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum StudioEvent {
    Notice {
        kind: NoticeKind,
        text: String,
    },
    Opened {
        folder: PathBuf,
    },
    Saved,
    ImportFinished {
        added: usize,
        skipped: usize,
    },
    SuiteSaveFinished {
        generation: Generation,
        path: PathBuf,
        source: DeviceId,
        result: Result<(), String>,
    },
    SuiteInsertFinished {
        generation: Generation,
        path: PathBuf,
        target: SuiteInsertTarget,
        result: Result<DeviceId, String>,
    },
    ExportFinished(ExportSummary),
    ExportCancelled,
    ExportFailed(Vec<String>),
    AudioState(PlaybackState),
    RecordingFinished {
        generation: Generation,
        track: TrackId,
        result: Result<RecordedClip, RecordingError>,
    },
    RecoveryOffered {
        folder: PathBuf,
        info: RecoverySnapshotInfo,
    },
}

#[derive(Debug, Default)]
pub struct EventQueue {
    events: VecDeque<StudioEvent>,
    dropped: u64,
}

impl EventQueue {
    pub fn push(&mut self, event: StudioEvent) {
        if self.events.len() >= EVENT_LIMIT {
            self.events.pop_front();
            self.dropped = self.dropped.saturating_add(1);
        }
        self.events.push_back(event);
    }

    pub(super) fn discard(&mut self, count: usize) {
        self.dropped = self.dropped.saturating_add(count as u64);
    }

    pub fn take(&mut self) -> Vec<StudioEvent> {
        self.events.drain(..).collect()
    }

    pub fn dropped(&self) -> u64 {
        self.dropped
    }
}
