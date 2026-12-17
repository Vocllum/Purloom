use std::path::Path;

use purloom_core::{ChangeSet, LauncherSlot, LoopRange, Project, Tick, TrackId};
use purloom_engine::{ClickMix, HostedPluginSlot};

use super::{refused, NoticeKind, RecordingActivity, Studio, StudioEvent};
use crate::audio::{MidiRouting, PreviewOutput};
use crate::editor::{AppAction, Applied};
use crate::playback::{
    stop_play_start, LaunchTiming, LauncherAction, LauncherSource, LauncherState, PlaybackClock,
    PlaybackPort, PlaybackState, PlaybackStatus,
};

/// Fact 1 of per-track playback arbitration: which source currently owns audible playback.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ArbitrationOwner {
    #[default]
    Arranger,
    Launcher {
        scene: u32,
    },
    Stopped,
}

/// Fact 2 of per-track playback arbitration: optional queued transition on the launcher grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArbitrationPending {
    Launch { scene: u32 },
    Stop,
    ReturnToArranger,
}

/// 3-fact per-track playback arbitration snapshot (`owner`, `pending`, `overridden`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrackArbitrationSnapshot {
    pub track: TrackId,
    pub owner: ArbitrationOwner,
    pub pending: Option<ArbitrationPending>,
    pub overridden: bool,
}

impl TrackArbitrationSnapshot {
    pub fn from_launcher_state(track: TrackId, state: LauncherState) -> Self {
        let owner = match state.source {
            LauncherSource::Arranger => ArbitrationOwner::Arranger,
            LauncherSource::Clip(scene) => ArbitrationOwner::Launcher { scene },
            LauncherSource::Stopped => ArbitrationOwner::Stopped,
        };
        let pending = state.queued.map(|queued| match queued {
            LauncherSource::Arranger => ArbitrationPending::ReturnToArranger,
            LauncherSource::Clip(scene) => ArbitrationPending::Launch { scene },
            LauncherSource::Stopped => ArbitrationPending::Stop,
        });
        let overridden = !matches!(owner, ArbitrationOwner::Arranger)
            || matches!(
                pending,
                Some(ArbitrationPending::Launch { .. } | ArbitrationPending::Stop)
            );
        Self {
            track,
            owner,
            pending,
            overridden,
        }
    }
}

/// Project-wide 3-fact launcher arbitration report across all tracks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LauncherArbitrationReport {
    pub tracks: Vec<TrackArbitrationSnapshot>,
    pub overridden_count: usize,
}

impl LauncherArbitrationReport {
    pub fn track(&self, id: TrackId) -> Option<&TrackArbitrationSnapshot> {
        self.tracks.iter().find(|entry| entry.track == id)
    }

    pub fn has_overrides(&self) -> bool {
        self.overridden_count > 0
    }
}

pub type PlaybackFactory = Box<dyn FnMut(&Path, &Project) -> Box<dyn PlaybackPort>>;

const NOT_ATTACHED: &str = "audio playback is not attached";
const RESTART_DURING_TAKE: &str =
    "audio output was not restarted: a recording take is not finished";
const POLL_INTERVAL: f64 = 0.1;
const MIDI_POLL_INTERVAL: f64 = 1.0;
const MIDI_CAPTURE_INTERVAL: f64 = 1.0 / 30.0;
const POLL_SLACK: f64 = 1e-9;
const NOTICES_PER_POLL: usize = 8;
const RESTART_POLLS: u8 = 12;

enum RestartBlock {
    Take,
    Closed,
    Detached,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Polled {
    pub wants_frame: bool,
    pub wake_at: Option<f64>,
    pub exit: bool,
}

#[derive(Default)]
pub(super) struct Audio {
    port: Option<Box<dyn PlaybackPort>>,
    factory: Option<PlaybackFactory>,
    status: Option<PlaybackStatus>,
    loop_sent: Option<Option<LoopRange>>,
    last_poll: Option<f64>,
    audition_token: Option<u64>,
    restart_polls: u8,
    play_requested: bool,
    midi_changed: bool,
    pulled: bool,
    output_rebuilds: Option<u64>,
}

impl Audio {
    pub(super) fn new(factory: Option<PlaybackFactory>) -> Self {
        Self {
            factory,
            ..Self::default()
        }
    }

    pub(super) fn attached(&self) -> bool {
        self.port.is_some()
    }

    pub(super) fn port(&mut self) -> Option<&mut Box<dyn PlaybackPort>> {
        self.port.as_mut()
    }

    pub(super) fn preview_played_frames(&self, request: u64, output: PreviewOutput) -> Option<u64> {
        self.port.as_ref()?.preview_played_frames(request, output)
    }

    fn attach(&mut self, port: Box<dyn PlaybackPort>) {
        *self = Self {
            port: Some(port),
            factory: self.factory.take(),
            ..Self::default()
        };
    }

    pub(super) fn create(&mut self, folder: &Path, project: &Project) {
        let port = self
            .factory
            .as_mut()
            .map(|factory| factory(folder, project));
        match port {
            Some(port) => self.attach(port),
            None => *self = Self::default(),
        }
    }

    pub(super) fn project_changed(&mut self, project: &Project, changes: &ChangeSet) {
        if self.audition_token.take().is_some() {
            self.last_poll = None;
        }
        self.update_playback(|port| port.project_changed(project, changes));
    }

    pub(super) fn preview_project_changed(
        &mut self,
        preview: &Project,
        committed: &Project,
        changes: &ChangeSet,
        token: u64,
    ) {
        if self.audition_token.replace(token) != Some(token)
            || changes.global
            || !changes.tracks.is_empty()
        {
            self.last_poll = None;
        }
        self.update_playback(|port| {
            port.preview_project_changed(preview, committed, changes, token)
        });
    }

    fn update_playback(&mut self, update: impl FnOnce(&mut dyn PlaybackPort)) {
        let Some(port) = self.port.as_deref_mut() else {
            return;
        };
        update(port);
        if self
            .status
            .as_ref()
            .is_some_and(|status| status.state == PlaybackState::Failed)
        {
            self.restart_polls = RESTART_POLLS;
        }
    }

    fn sync_loop(&mut self, wanted: Option<LoopRange>) {
        if self.loop_sent == Some(wanted) {
            return;
        }
        if let Some(port) = self.port.as_mut() {
            port.set_loop(wanted);
            self.loop_sent = Some(wanted);
        }
    }

    fn arm_midi(&mut self, track: Option<TrackId>) {
        if let Some(port) = self.port.as_mut() {
            port.arm_midi(track);
        }
    }

    pub(super) fn set_dag_workers(&mut self, workers: usize) {
        if let Some(port) = self.port.as_mut() {
            port.set_dag_workers(workers);
            if port.restart_pending() {
                self.last_poll = None;
            }
        }
    }

    pub(super) fn set_bus_plugins(
        &mut self,
        bus: u64,
        slots: Vec<HostedPluginSlot>,
    ) -> Result<(), String> {
        let Some(port) = self.port.as_mut() else {
            return Err(NOT_ATTACHED.to_owned());
        };
        port.set_bus_plugins(bus, slots)
    }
}

impl Studio {
    pub fn set_click_mix(&mut self, mix: ClickMix) {
        self.click_mix = mix;
        self.publish_click_mix();
    }

    pub(super) fn publish_click_mix(&mut self) {
        if let Some(port) = self.audio.port() {
            port.set_click_mix(self.click_mix);
        }
    }

    pub fn attach_playback(&mut self, port: Box<dyn PlaybackPort>) {
        self.interrupt_recording_clock();
        self.audio.attach(port);
        self.meter_bank.rt_probe_attached = false;
        self.audio.set_dag_workers(self.dag_workers);
        self.publish_click_mix();
        let whole = ChangeSet {
            global: true,
            ..ChangeSet::default()
        };
        self.publish_playback_project(&whole);
        self.audio.arm_midi(self.armed_midi);
        self.sync_loop();
    }

    pub fn launch_clip(&mut self, slot: LauncherSlot) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let Some(clip) = self.project.launcher_slots().get(&slot) else {
            return Applied::failed(&purloom_core::Error::MissingLauncherSlot(slot));
        };
        self.launcher(LauncherAction::Clip {
            slot,
            clip: clip.id(),
        })
    }

    pub fn launch_scene(&mut self, scene: u32) -> Applied {
        self.launcher(LauncherAction::Scene(scene))
    }

    pub fn stop_launcher(&mut self, track: TrackId) -> Applied {
        self.launcher_for_track(track, LauncherAction::Stop(track))
    }

    pub fn return_to_arranger(&mut self, track: TrackId) -> Applied {
        self.launcher_for_track(track, LauncherAction::ReturnToArranger(track))
    }

    /// Restores every track currently overridden by the Clip Launcher back to the Arranger,
    /// returning the count of overridden tracks that were restored.
    pub fn return_all_to_arranger(&mut self) -> usize {
        if !self.is_open() {
            return 0;
        }
        let overridden_tracks: Vec<TrackId> = self
            .project
            .tracks()
            .iter()
            .map(|track| self.track_arbitration(track.id))
            .filter(|snap| snap.overridden)
            .map(|snap| snap.track)
            .collect();
        let mut restored = 0usize;
        for track in overridden_tracks {
            let applied = self.return_to_arranger(track);
            if applied.message.is_none() {
                restored += 1;
            }
        }
        restored
    }

    pub fn launcher_state(&self, track: TrackId) -> LauncherState {
        self.audio
            .port
            .as_ref()
            .map_or_else(LauncherState::default, |port| port.launcher_state(track))
    }

    /// Queries the 3-fact playback arbitration state (`owner`, `pending`, `overridden`) for one track.
    pub fn track_arbitration(&self, track: TrackId) -> TrackArbitrationSnapshot {
        TrackArbitrationSnapshot::from_launcher_state(track, self.launcher_state(track))
    }

    /// Snapshots 3-fact playback arbitration across all tracks in the open project.
    pub fn launcher_arbitration_report(&self) -> LauncherArbitrationReport {
        if !self.is_open() {
            return LauncherArbitrationReport::default();
        }
        let tracks: Vec<TrackArbitrationSnapshot> = self
            .project
            .tracks()
            .iter()
            .map(|track| self.track_arbitration(track.id))
            .collect();
        let overridden_count = tracks.iter().filter(|entry| entry.overridden).count();
        LauncherArbitrationReport {
            tracks,
            overridden_count,
        }
    }

    fn launcher_for_track(&mut self, track: TrackId, action: LauncherAction) -> Applied {
        if !self.is_open() {
            return refused();
        }
        if !self.has_track(track) {
            return Applied::failed(&purloom_core::Error::MissingTrack(track));
        }
        self.launcher(action)
    }

    fn launcher(&mut self, action: LauncherAction) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let Some(port) = self.audio.port.as_mut() else {
            return Applied::failed(&NOT_ATTACHED);
        };
        let starts_transport = !self.audio.play_requested
            && matches!(
                action,
                LauncherAction::Clip { .. } | LauncherAction::Scene(_)
            );
        let admitted = if starts_transport {
            port.launch_from(action, self.editor.play_start())
        } else {
            let timing = if self.audio.play_requested
                && !matches!(action, LauncherAction::ReturnToArranger(_))
            {
                LaunchTiming::NextBar
            } else {
                LaunchTiming::Immediate
            };
            port.launcher(action, timing)
        };
        if let Err(error) = admitted {
            return Applied::failed(&error);
        }
        self.invalidate_insert_job_for_transport();
        self.audio.play_requested |= starts_transport;
        self.audio.restart_polls = RESTART_POLLS;
        Applied::default()
    }

    pub fn arm_midi(&mut self, track: Option<TrackId>) -> Applied {
        if !self.is_open() {
            return refused();
        }
        if track.is_some_and(|id| !self.has_track(id)) {
            return Applied {
                message: Some("the MIDI target track no longer exists".to_owned()),
                ..Applied::default()
            };
        }
        Applied {
            changed: self.set_midi_arm(track),
            ..Applied::default()
        }
    }

    pub fn armed_midi_track(&self) -> Option<TrackId> {
        self.armed_midi
    }

    pub(crate) fn recent_midi(
        &mut self,
        track: TrackId,
    ) -> Result<Option<purloom_engine::RecentMidi>, purloom_engine::MidiCaptureError> {
        if !self.is_open()
            || self.lifecycle.replacing_or_closing()
            || self.armed_midi != Some(track)
            || self.midi_routing() != MidiRouting::Routed
        {
            return Err(purloom_engine::MidiCaptureError::Unavailable);
        }
        self.audio
            .port()
            .ok_or(purloom_engine::MidiCaptureError::Unavailable)?
            .recent_midi(track)
    }

    pub(crate) fn consume_midi(&mut self, recent: &purloom_engine::RecentMidi) {
        if let Some(port) = self.audio.port() {
            port.consume_midi(recent);
        }
    }

    pub fn midi_routing(&self) -> MidiRouting {
        let routing = self
            .audio
            .port
            .as_ref()
            .map_or(MidiRouting::Unavailable, |port| port.midi_routing());
        if self.armed_midi.is_none() && routing != MidiRouting::Pending {
            MidiRouting::Unarmed
        } else {
            routing
        }
    }

    pub(super) fn set_midi_arm(&mut self, track: Option<TrackId>) -> bool {
        if self.armed_midi == track {
            return false;
        }
        self.armed_midi = track;
        self.audio.arm_midi(track);
        true
    }

    pub fn audio(&self) -> Option<&PlaybackStatus> {
        self.audio.status.as_ref()
    }

    pub fn take_peaks(&mut self) -> [f32; 2] {
        let peaks = self
            .audio
            .port
            .as_mut()
            .map_or([0.0; 2], |port| port.take_peaks());
        let clip_l = !peaks[0].is_finite() || peaks[0] >= 1.0;
        let clip_r = !peaks[1].is_finite() || peaks[1] >= 1.0;
        if clip_l || clip_r {
            self.latch_master_clip(clip_l, clip_r);
        }
        peaks
    }

    pub(crate) fn dsp_probe_graph(&self) -> crate::DspProbeGraph {
        self.audio
            .port
            .as_ref()
            .map_or(crate::DspProbeGraph::Pending, |port| port.dsp_probe_graph())
    }

    pub(crate) fn dsp_probe_slot_revision(&self, track: u64, slot: u16) -> u64 {
        self.audio
            .port
            .as_ref()
            .map_or(0, |port| port.dsp_probe_slot_revision(track, slot))
    }

    pub(crate) fn dsp_probe_attached(&self) -> bool {
        self.meter_bank.rt_probe_attached
    }

    pub fn take_dsp_probe_consumer(&mut self) -> Option<purloom_engine::DspProbeConsumer> {
        let rx = self
            .audio
            .port
            .as_mut()
            .and_then(|port| port.take_dsp_probe_consumer());
        if rx.is_some() {
            self.meter_bank.rt_probe_attached = true;
        }
        rx
    }

    /// Latest complete callback's stereo peaks where each track joins the main mix.
    pub fn track_peaks(&self) -> Vec<(TrackId, [f32; 2])> {
        let Some(port) = self.audio.port.as_ref().filter(|_| self.is_open()) else {
            return Vec::new();
        };
        let mut peaks = port.track_peaks();
        if !peaks.is_empty() {
            let mut ids: Vec<_> = self.project.tracks().iter().map(|track| track.id).collect();
            ids.sort_unstable();
            peaks.retain(|(track, _)| ids.binary_search(track).is_ok());
        }
        peaks
    }

    fn restart_block(&self) -> Option<RestartBlock> {
        if self.recording_activity() != RecordingActivity::Idle {
            Some(RestartBlock::Take)
        } else if !self.is_open() {
            Some(RestartBlock::Closed)
        } else if !self.audio.attached() {
            Some(RestartBlock::Detached)
        } else {
            None
        }
    }

    pub fn can_restart_audio(&self) -> bool {
        self.restart_block().is_none()
    }

    pub(super) fn dag_worker_change_block(&self) -> Option<&'static str> {
        if self.recording_activity() != RecordingActivity::Idle {
            return Some("录音或预备拍尚未结束，暂不能更改并行渲染线程数。");
        }
        if self.play_requested()
            || self.audio().is_some_and(|status| status.playing)
            || self.previewing()
        {
            return Some("请先停止播放和试听，再更改并行渲染线程数。");
        }
        if self
            .audio
            .port
            .as_ref()
            .is_some_and(|port| port.restart_pending())
            || self
                .audio()
                .is_some_and(|status| status.state == PlaybackState::Rebuilding)
        {
            return Some("音频输出正在重建，请稍后再更改并行渲染线程数。");
        }
        if self.lifecycle.replacing_or_closing()
            || self.insert_job_pending()
            || self.export.is_some()
        {
            return Some("请等当前工程、插件或导出任务结束，再更改并行渲染线程数。");
        }
        None
    }

    pub fn restart_audio(&mut self) -> Applied {
        match self.restart_block() {
            Some(RestartBlock::Take) => return Applied::failed(&RESTART_DURING_TAKE),
            Some(RestartBlock::Closed) => return refused(),
            Some(RestartBlock::Detached) => return Applied::failed(&NOT_ATTACHED),
            None => {}
        }
        self.stop_preview();
        if let Some(port) = self.audio.port.as_mut() {
            port.restart();
            self.audio.output_rebuilds = None;
            self.audio.restart_polls = RESTART_POLLS;
        }
        Applied::default()
    }

    pub fn wants_frame(&self) -> bool {
        self.polled().wants_frame
    }

    pub fn poll(&mut self, now: f64) -> Polled {
        self.audio.pulled = false;
        self.drain_worker();
        self.poll_preview();
        self.poll_waveforms();
        self.poll_insert_job();
        self.poll_export();
        let due = now.is_finite()
            && self
                .audio
                .last_poll
                .is_none_or(|at| now < at || now >= at + POLL_INTERVAL - POLL_SLACK);
        if due {
            self.pull_once();
            self.check_preview();
            self.poll_recording();
            self.poll_meters(now);
            self.audio.last_poll = Some(now);
        }
        let mut result = self.polled();
        if now.is_finite()
            && self
                .audio
                .port
                .as_mut()
                .is_some_and(|p| p.drain_midi_capture())
        {
            let drain = now + MIDI_CAPTURE_INTERVAL;
            result.wake_at = Some(result.wake_at.map_or(drain, |next| next.min(drain)));
        }
        result
    }

    fn polled(&self) -> Polled {
        let jobs = self.jobs();
        let working = self.insert_job_pending()
            || jobs.saving
            || jobs.opening
            || jobs.importing > 0
            || jobs.suite_files > 0
            || jobs.export.is_some();
        let audio = self.audio_polled();
        let recording = self.recording_activity() != RecordingActivity::Idle;
        Polled {
            wants_frame: audio.wants_frame || working || recording || self.pending_waveforms() > 0,
            exit: self.exec.exit && !recording,
            wake_at: if recording {
                self.audio.last_poll.map(|at| at + POLL_INTERVAL)
            } else {
                audio.wake_at
            },
        }
    }

    fn audio_polled(&self) -> Polled {
        let Some(status) = self.audio.status.as_ref() else {
            return Polled::default();
        };
        let waiting = matches!(
            status.state,
            PlaybackState::Starting | PlaybackState::Rebuilding
        );
        let routing = self.midi_routing();
        let restarting = self
            .audio
            .port
            .as_ref()
            .is_some_and(|port| port.restart_pending());
        let wants_frame = status.playing || status.compiling || waiting || self.audio.midi_changed;
        let interval = if wants_frame
            || self.audio.restart_polls > 0
            || restarting
            || routing == MidiRouting::Pending
            || self.previewing()
        {
            Some(POLL_INTERVAL)
        } else if routing == MidiRouting::Routed {
            Some(MIDI_POLL_INTERVAL)
        } else {
            None
        };
        Polled {
            wants_frame,
            wake_at: self
                .audio
                .last_poll
                .zip(interval)
                .map(|(at, delay)| at + delay),
            exit: false,
        }
    }

    pub(super) fn pull_once(&mut self) {
        if !self.audio.pulled {
            self.pull();
        }
    }

    pub(super) fn pull(&mut self) {
        self.audio.pulled = true;
        let before_midi = self.midi_routing();
        let Some(port) = self.audio.port.as_mut() else {
            return;
        };
        port.poll();
        let mut status = port.status();
        let output_changed = if status.state == PlaybackState::Running && !port.restart_pending() {
            let rebuilds = port
                .recording_clock()
                .map(|clock| clock.rebuilds)
                .or(self.audio.output_rebuilds)
                .unwrap_or_default();
            self.audio.output_rebuilds.replace(rebuilds) != Some(rebuilds)
        } else {
            false
        };
        if status.state == PlaybackState::Running {
            self.publish_preview_gain();
        }
        let before = self.audio.status.as_ref().map(|known| known.state);
        if before != Some(status.state) {
            self.events.push(StudioEvent::AudioState(status.state));
        }
        let notices = std::mem::take(&mut status.notices);
        let skipped = notices.len().saturating_sub(NOTICES_PER_POLL);
        self.events.discard(skipped);
        for text in notices.into_iter().skip(skipped) {
            let kind = NoticeKind::Warning;
            self.events.push(StudioEvent::Notice { kind, text });
        }
        if let Some((token, reason)) = self
            .audio
            .port
            .as_mut()
            .and_then(|p| p.try_take_rejection(&status))
        {
            if token == self.comp_audition.token {
                self.comp_audition.clear();
                self.audio.audition_token = None;
                self.audio.restart_polls = self.audio.restart_polls.max(2);
                self.warn(reason);
            }
        }
        self.audio.restart_polls = self.audio.restart_polls.saturating_sub(1);
        let flush_pos = status.position;
        let flush_playing = status.playing;
        self.audio.status = Some(status);
        if output_changed {
            self.meter_bank.rt_probe_attached = false;
            self.restore_output_plugins();
        }
        if !self.plugin_records.is_empty() {
            self.prune_track_plugins();
        }
        self.audio.midi_changed = before_midi != self.midi_routing();
        self.flush_pending_graph_commits(flush_pos, flush_playing);
    }

    pub(super) fn recording_clock(&self) -> Option<PlaybackClock> {
        self.audio.port.as_ref()?.recording_clock()
    }

    pub(super) fn recording_telemetry(&self) -> Option<std::sync::Arc<purloom_engine::Telemetry>> {
        self.audio.port.as_ref()?.recording_telemetry()
    }

    pub(crate) fn play_requested(&self) -> bool {
        self.audio.play_requested
    }

    pub(super) fn count_in_ready(&self) -> bool {
        self.click_mix.gain.is_finite()
            && self.click_mix.gain > 0.0
            && !self.audio.play_requested
            && self
                .audio
                .port
                .as_ref()
                .is_some_and(|port| port.can_count_in())
    }

    pub(super) fn start_count_in_transport(
        &mut self,
        marker: Tick,
        spec: purloom_engine::CountInSpec,
    ) -> Result<(), super::RecordingError> {
        let port = self
            .audio
            .port
            .as_mut()
            .ok_or(super::RecordingError::TransportUnavailable)?;
        port.play_after_count_in(marker, spec)
            .map_err(|_| super::RecordingError::TransportUnavailable)?;
        self.invalidate_insert_job_for_transport();
        self.audio.play_requested = true;
        self.audio.restart_polls = RESTART_POLLS;
        Ok(())
    }

    pub(super) fn stop_count_in_transport(&mut self) {
        self.audio.play_requested = false;
        if let Some(port) = self.audio.port.as_mut() {
            port.stop();
        }
    }

    pub(super) fn start_recording_transport(&mut self, marker: Tick) {
        if let Some(port) = self.audio.port.as_mut() {
            port.play_from(marker);
            self.invalidate_insert_job_for_transport();
            self.audio.play_requested = true;
            self.audio.restart_polls = RESTART_POLLS;
        }
    }

    pub(super) fn sync_loop(&mut self) {
        self.check_recording_loop();
        let wanted = self
            .editor
            .loop_enabled()
            .then(|| self.project.loop_range())
            .flatten();
        self.audio.sync_loop(wanted);
    }

    pub(super) fn follow_marker(&mut self) {
        if self.audio.play_requested {
            self.interrupt_recording_clock();
            let tick = self.editor.play_start();
            if let Some(port) = self.audio.port.as_mut() {
                port.seek(tick);
            }
        }
    }

    pub(super) fn transport(&mut self, action: AppAction) -> Applied {
        self.pull();
        if self.audio.play_requested && self.recording_status().is_some() {
            let _ = self.stop_recording();
            if !self.audio.play_requested {
                return Applied::default();
            }
        }
        let (Some(port), Some(status)) = (self.audio.port.as_mut(), self.audio.status.as_ref())
        else {
            return Applied {
                message: Some(NOT_ATTACHED.to_owned()),
                ..Applied::default()
            };
        };
        let start = if self.audio.play_requested {
            self.audio.play_requested = false;
            Some(stop_play_start(true, port.stop()))
        } else if action == AppAction::PlayStop {
            self.audio.play_requested = true;
            port.play_from(self.editor.play_start());
            None
        } else {
            let start = stop_play_start(false, status.position);
            port.seek(start);
            Some(start)
        };
        self.invalidate_insert_job_for_transport();
        if let Some(start) = start {
            self.editor.set_play_start(start.0 as f64);
        }
        Applied::default()
    }
}
