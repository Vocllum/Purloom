mod gr_slots;
mod live;
mod null;
mod real;
mod route;
mod source;
mod tables;
mod time_map;
mod transport;

use std::sync::Arc;

use purloom_audio_io::Pcm;
use purloom_core::{ChangeSet, LoopRange, Project, Tick, TrackId};
use purloom_engine::{ClickMix, HostedPluginSlot, PreviewStream};
pub use purloom_engine::{
    LaunchTiming, LauncherAction, LauncherSource, LauncherState, PreviewPhase,
};

pub use crate::audio::Reported;
use crate::audio::{MidiRouting, PreviewOutput, SessionState};

pub use live::{BackendFactory, LiveConfig, LivePlayback, LiveStats, MidiFactory, SourceFactory};
pub(crate) use null::null_playback;
pub(crate) use real::real_playback;
pub use route::stored_value;
pub use source::{compile_published, live_compile, Published};
pub use time_map::TimeMap;
#[allow(unused_imports)]
pub(crate) use time_map::{
    BlockTimeSlice, ExactBeatProjection, ExactBeatSegment, TimeCursor, TimeDiscontinuity,
    TimedSlice, GRAPH_PERIOD_FRAMES,
};
pub use transport::{stop_play_start, Step, Wanted};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackState {
    Unavailable,
    Starting,
    Running,
    Rebuilding,
    Silent,
    Faulted,
    Failed,
}

impl From<SessionState> for PlaybackState {
    fn from(state: SessionState) -> Self {
        match state {
            SessionState::Starting => Self::Starting,
            SessionState::Running => Self::Running,
            SessionState::Rebuilding => Self::Rebuilding,
            SessionState::Silent => Self::Silent,
            SessionState::Faulted => Self::Faulted,
            SessionState::Failed => Self::Failed,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlaybackStatus {
    pub state: PlaybackState,
    pub rate: Option<u32>,
    pub buffer_frames: Option<u32>,
    pub muted: bool,
    /// Peak callback cost since the last status on the current output stream,
    /// as a percentage of each callback's own frame budget.
    pub cpu_pct: f32,
    pub latency_ms: f32,
    pub playing: bool,
    pub position: Tick,
    pub compiling: bool,
    pub deadline_misses: u64,
    pub late_callbacks: u64,
    pub max_callback_ns: u64,
    pub notices: Vec<String>,
    pub banner: Option<String>,
}

impl PlaybackStatus {
    /// Failed or rebuilding hosts can still expose their previous configuration.
    pub(crate) fn current_sample_rate(&self) -> Option<u32> {
        self.rate
            .filter(|&rate| self.state == PlaybackState::Running && rate > 0)
    }
}

/// The newest notice, or a fixed text per state; none while audio runs.
pub fn banner(state: PlaybackState, newest_notice: Option<&str>) -> Option<String> {
    let fixed = match state {
        PlaybackState::Starting | PlaybackState::Running => return None,
        PlaybackState::Unavailable => "audio output is not available",
        PlaybackState::Rebuilding => "audio output is reopening",
        PlaybackState::Silent => "audio output is silent",
        PlaybackState::Faulted => "the audio callback failed and stays silent",
        PlaybackState::Failed => "audio output failed",
    };
    Some(newest_notice.unwrap_or(fixed).to_owned())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlaybackClock {
    pub now_ns: u64,
    pub sample_rate: u32,
    pub rebuilds: u64,
    pub xruns: u64,
    pub start_anchor: Option<purloom_engine::OutputAnchor>,
    pub anchor: Option<purloom_engine::OutputAnchor>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DspProbeGraph {
    #[default]
    Untracked,
    Pending,
    Applied {
        session: u64,
        stream: u64,
        plan: u64,
    },
}

pub trait PlaybackPort {
    fn play_from(&mut self, tick: Tick);

    /// A one-shot count-in is never replayed after losing the audio device.
    fn can_count_in(&self) -> bool {
        false
    }
    fn play_after_count_in(
        &mut self,
        _marker: Tick,
        _spec: purloom_engine::CountInSpec,
    ) -> Result<(), String> {
        Err("count-in is not available on this playback port".to_owned())
    }
    /// Returns the playhead tick at the request.
    fn stop(&mut self) -> Tick;
    fn seek(&mut self, tick: Tick);
    fn set_loop(&mut self, range: Option<LoopRange>);
    fn project_changed(&mut self, project: &Project, changes: &ChangeSet);
    fn preview_project_changed(
        &mut self,
        preview: &Project,
        _committed: &Project,
        changes: &ChangeSet,
        _token: u64,
    ) {
        self.project_changed(preview, changes);
    }
    /// The rejected preview is no longer the playback source.
    fn try_take_rejection(&mut self, _status: &PlaybackStatus) -> Option<(u64, String)> {
        None
    }
    fn poll(&mut self);
    fn status(&mut self) -> PlaybackStatus;
    fn take_peaks(&mut self) -> [f32; 2];
    fn recording_clock(&self) -> Option<PlaybackClock> {
        None
    }
    fn recording_telemetry(&self) -> Option<Arc<purloom_engine::Telemetry>> {
        None
    }
    fn track_peaks(&self) -> Vec<(TrackId, [f32; 2])> {
        Vec::new()
    }
    fn take_dsp_probe_consumer(&mut self) -> Option<purloom_engine::DspProbeConsumer> {
        None
    }

    /// Only `Applied` confirms the current graph with the output callback, not its compile request.
    fn dsp_probe_graph(&self) -> DspProbeGraph {
        DspProbeGraph::Untracked
    }

    fn dsp_probe_slot_revision(&self, _track: u64, _slot: u16) -> u64 {
        0
    }
    fn launcher(&mut self, _action: LauncherAction, _timing: LaunchTiming) -> Result<(), String> {
        Err("the playback port does not support the launcher".to_owned())
    }
    fn launch_from(&mut self, _action: LauncherAction, _tick: Tick) -> Result<(), String> {
        Err("the playback port does not support the launcher".to_owned())
    }
    fn launcher_state(&self, _track: TrackId) -> LauncherState {
        LauncherState::default()
    }
    fn restart(&mut self) {}
    /// An explicitly requested restart is queued, or the output session is rebuilding.
    fn restart_pending(&self) -> bool {
        false
    }
    fn arm_midi(&mut self, _track: Option<TrackId>) {}
    /// True when an armed, connected input needs another drain before the ordinary poll.
    fn drain_midi_capture(&mut self) -> bool {
        false
    }
    fn recent_midi(
        &mut self,
        _track: TrackId,
    ) -> Result<Option<purloom_engine::RecentMidi>, purloom_engine::MidiCaptureError> {
        Err(purloom_engine::MidiCaptureError::Unavailable)
    }
    fn consume_midi(&mut self, _recent: &purloom_engine::RecentMidi) {}
    fn set_dag_workers(&mut self, _workers: usize) {}
    fn rebase_media_root(&mut self, _folder: &std::path::Path) {}
    fn set_bus_plugins(&mut self, _bus: u64, _slots: Vec<HostedPluginSlot>) -> Result<(), String> {
        Err("the playback port does not support external plugins".to_owned())
    }
    fn midi_routing(&self) -> MidiRouting {
        MidiRouting::Unavailable
    }
    fn preview_output(&mut self) -> Result<PreviewOutput, String> {
        Err(PREVIEW_UNSUPPORTED.to_owned())
    }
    /// Plays `pcm` next to the project; `request` must exceed every earlier start and `output` must still be the device's output.
    fn preview_start(
        &mut self,
        _request: u64,
        _output: PreviewOutput,
        _pcm: Arc<Pcm>,
    ) -> Result<(), String> {
        Err(PREVIEW_UNSUPPORTED.to_owned())
    }
    fn preview_start_stream(
        &mut self,
        _request: u64,
        _output: PreviewOutput,
        _stream: PreviewStream,
    ) -> Result<(), String> {
        Err(PREVIEW_UNSUPPORTED.to_owned())
    }
    /// Silences the preview and every start older than `request`.
    fn preview_stop(&mut self, _request: u64) {}
    fn preview_phase(&mut self, _request: u64) -> PreviewPhase {
        PreviewPhase::Gone
    }
    /// True once the engine ended `request` because its stream ran dry, whatever the played position says.
    fn preview_ran_dry(&self, _request: u64) -> bool {
        false
    }
    fn set_click_mix(&mut self, _mix: ClickMix) {}
    fn set_preview_gain(&mut self, _linear: f32) {}
    fn preview_played_frames(&self, _request: u64, _output: PreviewOutput) -> Option<u64> {
        None
    }
}

const PREVIEW_UNSUPPORTED: &str = "Previewing is not available with this audio output.";
