use purloom_app::{AppAction as A, PlaybackState, PyramidState};

use super::generate::ACTIONS;
use super::run::Run;

const ALWAYS: [A; 7] = [
    A::ZoomIn,
    A::ZoomOut,
    A::GridFiner,
    A::GridCoarser,
    A::ToggleAdaptiveGrid,
    A::NewProject,
    A::OpenProject,
];

#[derive(Debug)]
struct Facts {
    open: bool,
    exporting: bool,
    clips: usize,
    undo: usize,
    redo: usize,
    picked_clips: usize,
    picked_tracks: usize,
}

fn disabled(action: A, facts: &Facts) -> bool {
    match action {
        _ if ALWAYS.contains(&action) => false,
        _ if !facts.open => true,
        A::Undo => facts.undo == 0,
        A::Redo => facts.redo == 0,
        A::SelectClipPrev { .. }
        | A::SelectClipNext { .. }
        | A::SelectTrackAbove
        | A::SelectTrackBelow => facts.clips == 0,
        A::SelectAll => facts.clips == 0 && facts.picked_tracks == 0,
        A::DeleteSelection => facts.picked_clips == 0 && facts.picked_tracks == 0,
        A::DuplicateSelection
        | A::SplitAtPlayStart
        | A::NudgeLeft { .. }
        | A::NudgeRight { .. } => facts.picked_clips == 0,
        A::MoveTrackUp | A::MoveTrackDown => facts.picked_tracks == 0,
        A::ExportAudio => facts.exporting,
        _ => false,
    }
}

fn enabled(action: A, facts: &Facts) -> bool {
    match action {
        _ if ALWAYS.contains(&action) => true,
        A::SaveProject | A::ImportAudio | A::ToggleLoop | A::ToggleSnap => facts.open,
        A::ExportAudio => facts.open && !facts.exporting,
        _ => false,
    }
}

impl Run {
    pub fn check_queries(&self) {
        let studio = &self.session.studio;
        let project = studio.project();
        let selection = studio.editor().selection();
        let picked_clips = selection
            .clips
            .iter()
            .filter(|id| project.clips().contains_key(id))
            .count();
        let facts = Facts {
            open: studio.is_open(),
            exporting: studio.jobs().export.is_some(),
            clips: project.clips().len(),
            undo: studio.history().undo_len(),
            redo: studio.history().redo_len(),
            picked_clips,
            picked_tracks: selection.tracks.len(),
        };
        for action in ACTIONS {
            let can = studio.can(action);
            assert!(
                !(can && disabled(action, &facts)) && (can || !enabled(action, &facts)),
                "can({action:?}) is {can} for a document with {facts:?}\n{}",
                self.trail()
            );
        }
        assert!(
            picked_clips == selection.clips.len()
                && selection
                    .tracks
                    .iter()
                    .all(|id| project.tracks().iter().any(|track| track.id == *id)),
            "the selection names things the document lacks: {selection:?}\n{}",
            self.trail()
        );
        let loading = project
            .assets()
            .keys()
            .filter(|id| matches!(studio.waveform_state(**id), Some(PyramidState::Loading)))
            .count();
        assert!(
            loading <= studio.pending_waveforms(),
            "{loading} assets are loading but {} are pending\n{}",
            studio.pending_waveforms(),
            self.trail()
        );
        if let Some(status) = studio.audio() {
            let quiet = matches!(
                status.state,
                PlaybackState::Starting | PlaybackState::Running
            );
            assert!(
                !quiet || status.banner.is_none(),
                "a banner while the audio runs: {status:?}\n{}",
                self.trail()
            );
        }
    }
}
