use purloom_core::{AssetId, Command, TrackId};

pub use purloom_core::CueRouting;
pub use purloom_engine::CueMix;

use super::{refused, PreviewState, PreviewVolume, Studio};
use crate::editor::Applied;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PreviewCueIsolation {
    pub master_meters_isolated: bool,
    pub track_peaks_isolated: bool,
    pub offline_export_isolated: bool,
    pub history_isolated: bool,
    pub active_preview_request: Option<u64>,
    pub cue_muted: bool,
    pub cue_track_count: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CueBusState {
    pub routing: CueRouting,
    pub preview_volume: PreviewVolume,
    pub effective_preview_gain: f32,
    pub active_preview: Option<(AssetId, PreviewState)>,
    pub isolation: PreviewCueIsolation,
}

impl Studio {
    pub fn cue_routing(&self) -> CueRouting {
        if !self.is_open() {
            return CueRouting::default();
        }
        self.project.cue_routing().clone()
    }

    pub fn cue_mix(&self) -> CueMix {
        let cue = self.cue_routing();
        CueMix {
            gain: cue.gain,
            mute: cue.mute,
            output_pair: None,
        }
    }

    pub fn is_track_cued(&self, track: TrackId) -> bool {
        self.is_open() && self.project.cue_routing().cued_tracks.contains(&track)
    }

    pub fn effective_preview_gain(&self) -> f32 {
        let base = self.preview_volume().gain();
        if !self.is_open() {
            return base;
        }
        let cue = self.project.cue_routing();
        let cue_gain = if cue.mute || !cue.gain.is_finite() {
            0.0
        } else {
            cue.gain.max(0.0)
        };
        (base * cue_gain).clamp(0.0, 1.0)
    }

    pub fn preview_isolation(&self) -> PreviewCueIsolation {
        let cue = self.cue_routing();
        PreviewCueIsolation {
            master_meters_isolated: true,
            track_peaks_isolated: true,
            offline_export_isolated: true,
            history_isolated: true,
            active_preview_request: self.preview_request(),
            cue_muted: cue.mute,
            cue_track_count: cue.cued_tracks.len(),
        }
    }

    pub fn cue_bus_state(&self) -> CueBusState {
        CueBusState {
            routing: self.cue_routing(),
            preview_volume: self.preview_volume(),
            effective_preview_gain: self.effective_preview_gain(),
            active_preview: self.preview(),
            isolation: self.preview_isolation(),
        }
    }

    pub fn set_cue_routing(&mut self, cue: CueRouting) -> Applied {
        self.commit(Command::SetCueRouting { cue })
    }

    pub fn set_cue_track(&mut self, track: TrackId, cued: bool) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let mut cue = self.project.cue_routing().clone();
        if cued {
            cue.cued_tracks.insert(track);
        } else {
            cue.cued_tracks.remove(&track);
        }
        self.set_cue_routing(cue)
    }

    pub fn set_cue_gain(&mut self, gain: f32) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let mut cue = self.project.cue_routing().clone();
        cue.gain = gain;
        self.set_cue_routing(cue)
    }

    pub fn set_cue_mute(&mut self, mute: bool) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let mut cue = self.project.cue_routing().clone();
        cue.mute = mute;
        self.set_cue_routing(cue)
    }

    pub fn set_cue_solo_exclusive(&mut self, solo_exclusive: bool) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let mut cue = self.project.cue_routing().clone();
        cue.solo_exclusive = solo_exclusive;
        self.set_cue_routing(cue)
    }

    /// Stops all transient preview and suggestion audition voices without affecting project playback or Master mix.
    pub fn stop_all_cue_audition(&mut self) {
        self.stop_preview();
        self.stop_suggestion_audition();
    }

    pub(super) fn enter_cue_audition_isolation(&mut self) {
        self.stop_preview();
    }
}
