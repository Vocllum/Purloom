use std::fmt;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;
use std::thread::JoinHandle;

use purloom_audio_io::{ImportedWav, PreparedRecording};
use purloom_core::{
    AssetId, ChangeSet, ClipId, Command, LoopRange, TempoMap, Tick, TrackId, MAX_TIME,
};
use purloom_engine::OutputAnchor;

use super::{NoticeKind, Studio, StudioEvent};
use crate::audio::{
    recording_channels, BackendError, BackendEvent, Capture, DeviceListing, InputBackend,
};
use crate::editor::Applied;
use crate::lifecycle::Generation;
use crate::PlaybackClock;

const TIMEOUT_NS: u64 = 2_000_000_000;
const NANOS_PER_SECOND: i128 = 1_000_000_000;
const RECORDING_SALVAGED_NOTICE: &str = "录音在故障处中断，已保留前半段录音";

pub type InputFactory = Box<dyn FnMut() -> Result<Box<dyn InputBackend>, String>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputChannels {
    Mono(u16),
    Stereo([u16; 2]),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputRoute {
    pub device_id: String,
    pub channels: InputChannels,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordingInputChoice {
    pub id: String,
    pub description: String,
    pub is_default: bool,
    pub channels: Result<u16, String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecordingInputChoices {
    NotBuilt,
    Unavailable(String),
    Devices(Vec<RecordingInputChoice>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordingPhase {
    Starting,
    Recording,
    Stopping,
    Finalizing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecordingStatus {
    pub phase: RecordingPhase,
    pub generation: Generation,
    pub track: TrackId,
    pub start: Option<Tick>,
    pub sample_rate: u32,
    pub frames: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordingActivity {
    Idle,
    Active(RecordingStatus),
    Discarding,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecordedClip {
    pub clip: ClipId,
    pub asset: AssetId,
    pub start: Tick,
    pub sample_rate: u32,
    pub frames: u64,
    pub salvaged_on_fault: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RecordingError {
    Busy,
    NoRecording,
    TargetChanged,
    LoopEnabled,
    TransportUnavailable,
    TransportChanged,
    InvalidInput,
    InputUnavailable(String),
    InputInterrupted(BackendEvent),
    InputStalled,
    DroppedFrames(u64),
    MalformedInput,
    NoAudio,
    Media(String),
    Edit(String),
    Cancelled,
}

impl RecordingError {
    pub(crate) fn media(error: impl fmt::Display) -> Self {
        Self::Media(error.to_string())
    }

    pub(crate) fn input(error: BackendError) -> Self {
        let reason = match error {
            BackendError::DeviceMissing => "the selected input device is unavailable".to_owned(),
            BackendError::Busy => "the selected input device is busy".to_owned(),
            BackendError::Permission => {
                "permission for the selected input device was denied".to_owned()
            }
            other => other.to_string(),
        };
        Self::InputUnavailable(reason)
    }
}

impl fmt::Display for RecordingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy => f.write_str("another recording or project operation is in progress"),
            Self::NoRecording => f.write_str("there is no active recording"),
            Self::TargetChanged => f.write_str("the recording track or project changed"),
            Self::LoopEnabled => f.write_str("turn off the Arranger Loop before recording audio"),
            Self::TransportUnavailable => {
                f.write_str("the playback clock is not ready for recording")
            }
            Self::TransportChanged => {
                f.write_str("the playback clock was interrupted during recording")
            }
            Self::InvalidInput => {
                f.write_str("select a usable input device and one or two distinct channels")
            }
            Self::InputUnavailable(reason) => write!(f, "cannot open audio input: {reason}"),
            Self::InputInterrupted(event) => write!(f, "audio input was interrupted ({event:?})"),
            Self::InputStalled => f.write_str("audio input stopped delivering frames"),
            Self::DroppedFrames(frames) => write!(f, "audio input dropped {frames} frames"),
            Self::MalformedInput => f.write_str("audio input delivered an incomplete frame"),
            Self::NoAudio => f.write_str("the recording contains no audio"),
            Self::Media(reason) => write!(f, "cannot write the recording: {reason}"),
            Self::Edit(reason) => {
                write!(f, "cannot add the recording to the arrangement: {reason}")
            }
            Self::Cancelled => f.write_str("recording cancelled"),
        }
    }
}

impl std::error::Error for RecordingError {}

struct Finalizer {
    receive: Receiver<Result<PreparedRecording, RecordingError>>,
    thread: JoinHandle<()>,
}

pub(super) struct Recorder {
    factory: Option<InputFactory>,
    backend: Option<Box<dyn InputBackend>>,
    take: Option<Take>,
    discarding: Option<JoinHandle<()>>,
}

#[derive(Clone, Copy)]
struct LoopCapture {
    range: LoopRange,
    first_frame: i64,
}

struct Take {
    status: RecordingStatus,
    loop_capture: Option<LoopCapture>,
    tempo: TempoMap,
    salvaged_on_fault: bool,
    job: Job,
}

enum CaptureStep {
    Continue,
    Finish,
    SalvageOnFault,
}

enum Job {
    Capture(Box<Active>),
    Finalize(Finalizer),
    Ready(PreparedRecording),
}

struct Active {
    capture: Capture,
    clock: PlaybackClock,
    marker: Option<Tick>,
    skip: u64,
    stop_at: Option<u64>,
    start_anchor: Option<OutputAnchor>,
    last_anchor: Option<OutputAnchor>,
}

impl Recorder {
    pub(super) fn new(factory: Option<InputFactory>) -> Self {
        Self {
            factory,
            backend: None,
            take: None,
            discarding: None,
        }
    }

    fn backend(&mut self) -> Result<&mut Box<dyn InputBackend>, RecordingError> {
        if self.backend.is_none() {
            let factory = self.factory.as_mut().ok_or_else(|| {
                RecordingError::InputUnavailable("no input backend is attached".to_owned())
            })?;
            self.backend = Some(factory().map_err(RecordingError::InputUnavailable)?);
        }
        self.backend.as_mut().ok_or(RecordingError::InvalidInput)
    }

    fn reap_cancelled(&mut self) {
        if self
            .discarding
            .as_ref()
            .is_some_and(JoinHandle::is_finished)
        {
            self.discarding = None;
        }
    }
}

impl Studio {
    pub fn take_lane_loop_recording(&self) -> bool {
        self.take_lane_loop_recording
    }

    pub fn set_take_lane_loop_recording(&mut self, enabled: bool) {
        self.take_lane_loop_recording = enabled;
    }

    pub fn recording_inputs(&mut self) -> DeviceListing {
        if self.recorder.factory.is_none() {
            return DeviceListing::NotBuilt;
        }
        match self.recorder.backend() {
            Ok(backend) => backend.devices(),
            Err(error) => DeviceListing::Unavailable(error.to_string()),
        }
    }

    pub fn recording_input_choices(&mut self) -> RecordingInputChoices {
        match self.recording_inputs() {
            DeviceListing::NotBuilt => RecordingInputChoices::NotBuilt,
            DeviceListing::Unavailable(reason) => RecordingInputChoices::Unavailable(reason),
            DeviceListing::Devices(devices) => RecordingInputChoices::Devices(
                devices
                    .into_iter()
                    .map(|device| RecordingInputChoice {
                        id: device.id,
                        description: device.description,
                        is_default: device.is_default,
                        channels: device.caps.and_then(recording_channels),
                    })
                    .collect(),
            ),
        }
    }

    pub fn start_recording(
        &mut self,
        generation: Generation,
        track: TrackId,
        route: InputRoute,
    ) -> Result<(), RecordingError> {
        self.start_recording_with_loop_mode(generation, track, route, self.take_lane_loop_recording)
    }

    pub(crate) fn start_recording_with_loop_mode(
        &mut self,
        generation: Generation,
        track: TrackId,
        route: InputRoute,
        allow_loop_takes: bool,
    ) -> Result<(), RecordingError> {
        self.recorder.reap_cancelled();
        if self.recording_activity() != RecordingActivity::Idle
            || self.lifecycle.replacing_or_closing()
            || self.editor.busy()
        {
            return Err(RecordingError::Busy);
        }
        if self.exec.exit
            || !self.is_open()
            || generation != self.generation()
            || !self.has_track(track)
        {
            return Err(RecordingError::TargetChanged);
        }
        let loop_range = self.recording_loop();
        if loop_range.is_some() && (!allow_loop_takes || self.play_requested()) {
            return Err(RecordingError::LoopEnabled);
        }
        let folder = self
            .folder
            .as_deref()
            .ok_or(RecordingError::TargetChanged)?;
        let clock = self
            .recording_clock()
            .ok_or(RecordingError::TransportUnavailable)?;
        let marker = if self.play_requested() {
            if clock.anchor.is_none() {
                return Err(RecordingError::TransportUnavailable);
            }
            None
        } else {
            if clock.anchor.is_some() {
                return Err(RecordingError::TransportUnavailable);
            }
            Some(loop_range.map_or_else(|| self.editor.play_start(), |range| range.start))
        };
        let output = self.recording_telemetry();
        let backend = self.recorder.backend()?;
        let capture = Capture::open(
            backend.as_mut(),
            &route,
            folder,
            clock.sample_rate,
            output,
            Arc::clone(&self.exec.wake),
        )?;
        let status = RecordingStatus {
            phase: RecordingPhase::Starting,
            generation,
            track,
            start: None,
            sample_rate: capture.rate,
            frames: 0,
        };
        let job = Job::Capture(Box::new(Active {
            capture,
            clock,
            marker,
            skip: 0,
            stop_at: None,
            start_anchor: None,
            last_anchor: None,
        }));
        self.recorder.take = Some(Take {
            status,
            loop_capture: loop_range.map(|range| LoopCapture {
                range,
                first_frame: 0,
            }),
            tempo: self.project.tempo_map().clone(),
            salvaged_on_fault: false,
            job,
        });
        if let Some(marker) = marker {
            self.start_recording_transport(marker);
        }
        (self.exec.wake)();
        Ok(())
    }

    pub fn recording_status(&self) -> Option<RecordingStatus> {
        self.recorder.take.as_ref().map(|take| take.status)
    }

    pub(crate) fn recording_blocks_removal(&self, track: TrackId) -> Option<&'static str> {
        self.recording_status()
            .filter(|take| take.track == track)
            .map(|_| "请等录音保存后再删除这条轨道。")
    }

    pub(crate) fn recording_blocks_loop_change(&self) -> Option<&'static str> {
        let take = self.recorder.take.as_ref()?;
        (take.loop_capture.is_none()
            && matches!(&take.job, Job::Capture(active) if active.stop_at.is_none()))
        .then_some("请先结束录音，再设置循环。")
    }

    pub(super) fn recording_blocks_seek(&self) -> bool {
        self.play_requested()
            && self
                .recorder
                .take
                .as_ref()
                .is_some_and(|take| matches!(&take.job, Job::Capture(_)))
    }

    pub(crate) fn recording_blocks_command(&self, command: &Command) -> Option<&'static str> {
        self.recording_status()?;
        match command {
            Command::SetTempoMap { .. } => Some("请等录音写入轨道后，再调整速度（BPM）。"),
            Command::RemoveTrack { id } => self.recording_blocks_removal(*id),
            Command::SetLoopRange(Some(_)) if self.editor.loop_enabled() => {
                self.recording_blocks_loop_change()
            }
            Command::Batch(commands) => commands
                .iter()
                .find_map(|cmd| self.recording_blocks_command(cmd)),
            _ => None,
        }
    }

    pub fn recording_activity(&self) -> RecordingActivity {
        match self.recording_status() {
            Some(status) => RecordingActivity::Active(status),
            None if self.recorder.discarding.is_some() => RecordingActivity::Discarding,
            None => RecordingActivity::Idle,
        }
    }

    pub fn stop_recording(&mut self) -> Result<(), RecordingError> {
        let clock = self.recording_clock();
        let stream_fault_or_rebuild = {
            let take = self
                .recorder
                .take
                .as_ref()
                .ok_or(RecordingError::NoRecording)?;
            match &take.job {
                Job::Capture(active) => match clock {
                    Some(c) => {
                        c.rebuilds != active.clock.rebuilds
                            || c.sample_rate != active.clock.sample_rate
                    }
                    None => true,
                },
                _ => return Ok(()),
            }
        };
        if stream_fault_or_rebuild {
            self.poll_recording();
            return if self.recorder.take.is_some() {
                (self.exec.wake)();
                Ok(())
            } else {
                Err(RecordingError::TransportChanged)
            };
        }
        let take = self
            .recorder
            .take
            .as_mut()
            .ok_or(RecordingError::NoRecording)?;
        let Job::Capture(active) = &mut take.job else {
            return Ok(());
        };
        if active.stop_at.is_none() {
            let result = (|| -> Result<(), RecordingError> {
                let clock = clock.ok_or(RecordingError::TransportChanged)?;
                active.check_clock(clock)?;
                active.align(
                    &mut take.status,
                    &take.tempo,
                    clock,
                    take.loop_capture.as_mut(),
                )?;
                active.capture.stop_at(clock.now_ns);
                active.stop_at = Some(clock.now_ns);
                take.status.phase = RecordingPhase::Stopping;
                Ok(())
            })();
            if let Err(error) = result {
                self.end_recording(error.clone());
                return Err(error);
            }
            (self.exec.wake)();
        }
        Ok(())
    }

    pub fn cancel_recording(&mut self) -> bool {
        self.end_recording(RecordingError::Cancelled)
    }

    pub(super) fn end_recording(&mut self, error: RecordingError) -> bool {
        let Some(take) = self.recorder.take.take() else {
            return false;
        };
        if let Job::Finalize(job) = take.job {
            self.recorder.discarding = Some(job.thread);
        }
        self.recording_event(take.status, Err(error));
        true
    }

    pub(super) fn check_recording_target(&mut self) {
        if self
            .recorder
            .take
            .as_ref()
            .is_some_and(|take| !self.recording_target_matches(take))
        {
            self.end_recording(RecordingError::TargetChanged);
        }
    }

    pub(super) fn interrupt_recording_clock(&mut self) {
        if self
            .recorder
            .take
            .as_ref()
            .is_some_and(|take| matches!(take.job, Job::Capture(_)))
        {
            self.end_recording(RecordingError::TransportChanged);
        }
    }

    pub(super) fn poll_recording(&mut self) {
        self.recorder.reap_cancelled();
        self.check_recording_target();
        let Some(mut take) = self.recorder.take.take() else {
            return;
        };
        let advanced = match take.job {
            Job::Capture(mut active) => self
                .advance_capture(
                    &mut active,
                    &mut take.status,
                    &take.tempo,
                    take.loop_capture.as_mut(),
                )
                .and_then(|step| match step {
                    CaptureStep::Continue => Ok(Job::Capture(active)),
                    CaptureStep::Finish | CaptureStep::SalvageOnFault => {
                        if matches!(step, CaptureStep::SalvageOnFault) {
                            take.salvaged_on_fault = true;
                        }
                        take.status.frames = active.capture.frames();
                        take.status.phase = RecordingPhase::Finalizing;
                        let (receive, thread) = active.capture.finish()?;
                        Ok(Job::Finalize(Finalizer { receive, thread }))
                    }
                }),
            Job::Finalize(job) => match job.receive.try_recv() {
                Ok(Ok(media)) => Ok(Job::Ready(media)),
                Ok(Err(RecordingError::NoAudio)) if take.salvaged_on_fault => {
                    Err(RecordingError::TransportChanged)
                }
                Ok(Err(error)) => Err(error),
                Err(TryRecvError::Empty) => Ok(Job::Finalize(job)),
                Err(TryRecvError::Disconnected) => {
                    Err(RecordingError::media("the recording worker stopped"))
                }
            },
            Job::Ready(media) => Ok(Job::Ready(media)),
        };
        match advanced {
            Ok(next) => {
                take.job = next;
                match take.job {
                    Job::Ready(media) if !self.editor.busy() => {
                        let result = self.commit_recording(
                            take.status,
                            media,
                            take.loop_capture,
                            take.salvaged_on_fault,
                        );
                        if take.salvaged_on_fault && result.is_ok() {
                            self.events.push(StudioEvent::Notice {
                                kind: NoticeKind::Warning,
                                text: RECORDING_SALVAGED_NOTICE.to_owned(),
                            });
                        }
                        self.recording_event(take.status, result);
                    }
                    _ => self.recorder.take = Some(take),
                }
            }
            Err(error) => self.recording_event(take.status, Err(error)),
        }
    }

    fn advance_capture(
        &self,
        active: &mut Active,
        status: &mut RecordingStatus,
        tempo: &TempoMap,
        loop_capture: Option<&mut LoopCapture>,
    ) -> Result<CaptureStep, RecordingError> {
        let clock = match self.recording_clock() {
            Some(clock)
                if clock.rebuilds == active.clock.rebuilds
                    && clock.sample_rate == active.clock.sample_rate =>
            {
                clock
            }
            _ => {
                active.capture.close_input()?;
                let mut original = active.clock;
                if let Some((first, last)) = active.capture.anchors_before_fault() {
                    original.start_anchor = Some(first);
                    original.anchor = Some(last);
                }
                active.align(status, tempo, original, loop_capture)?;
                if status.start.is_some() {
                    active.capture.arm(active.skip);
                    return Ok(CaptureStep::SalvageOnFault);
                }
                return Err(RecordingError::TransportChanged);
            }
        };
        active.capture.check()?;
        active.check_clock(clock)?;
        active.align(status, tempo, clock, loop_capture)?;
        if active.stop_at.is_some() && active.capture.ended() {
            if status.start.is_none() {
                return Err(RecordingError::NoAudio);
            }
            active.capture.arm(active.skip);
            return Ok(CaptureStep::Finish);
        }
        active.check_progress(clock)?;
        if status.start.is_some() {
            active.capture.arm(active.skip);
            status.frames = active.capture.frames();
            if active.stop_at.is_none() {
                status.phase = RecordingPhase::Recording;
            }
        }
        Ok(CaptureStep::Continue)
    }

    fn recording_target_matches(&self, take: &Take) -> bool {
        !self.exec.exit
            && !self.lifecycle.replacing_or_closing()
            && self.generation() == take.status.generation
            && self.has_track(take.status.track)
            && self.project.tempo_map() == &take.tempo
    }

    fn recording_loop(&self) -> Option<LoopRange> {
        self.project
            .loop_range()
            .filter(|_| self.editor.loop_enabled())
    }

    pub(super) fn check_recording_loop(&mut self) {
        let Some(take) = &self.recorder.take else {
            return;
        };
        if !matches!(&take.job, Job::Capture(active) if active.stop_at.is_none())
            || take.loop_capture.map(|capture| capture.range) == self.recording_loop()
        {
            return;
        }
        if take.loop_capture.is_some() {
            let _ = self.stop_recording();
        } else {
            self.interrupt_recording_clock();
        }
    }

    fn commit_recording(
        &mut self,
        status: RecordingStatus,
        media: PreparedRecording,
        loop_capture: Option<LoopCapture>,
        salvaged_on_fault: bool,
    ) -> Result<RecordedClip, RecordingError> {
        let start = status.start.ok_or(RecordingError::NoAudio)?;
        let published = media
            .publish(&self.project)
            .map_err(RecordingError::media)?;
        let wav = published.wav();
        let frames = u64::try_from(wav.frames).unwrap_or(0);
        let asset = AssetId(self.project.next_id());
        if let Some(capture) = loop_capture {
            let clip = self.commit_loop_take(&status, wav, asset, capture)?;
            self.adopt(vec![published.keep()]);
            return Ok(RecordedClip {
                clip,
                asset,
                start,
                sample_rate: status.sample_rate,
                frames,
                salvaged_on_fault,
            });
        }
        let clip = ClipId(asset.0.saturating_add(1));
        let insert = Command::AddClip {
            track: status.track,
            asset,
            start,
            source_offset: 0,
            source_frames: wav.frames,
        };
        let applied = self.commit(Command::Batch(vec![wav.add_asset(), insert]));
        if !applied.changed {
            return Err(RecordingError::Edit(
                applied
                    .message
                    .unwrap_or_else(|| "the project rejected the take".to_owned()),
            ));
        }
        self.adopt(vec![published.keep()]);
        Ok(RecordedClip {
            clip,
            asset,
            start,
            sample_rate: status.sample_rate,
            frames,
            salvaged_on_fault,
        })
    }

    fn commit_loop_take(
        &mut self,
        status: &RecordingStatus,
        wav: &ImportedWav,
        asset: AssetId,
        capture: LoopCapture,
    ) -> Result<ClipId, RecordingError> {
        self.history
            .begin_group()
            .map_err(|error| RecordingError::Edit(error.to_string()))?;
        match self.place_loop_take(status, wav, asset, capture) {
            Ok(clip) => {
                self.history
                    .end_group()
                    .map_err(|error| RecordingError::Edit(error.to_string()))?;
                Ok(clip)
            }
            Err(error) => {
                if self.history.cancel_group(&mut self.project).is_ok() {
                    self.settle(Applied {
                        changed: true,
                        changes: ChangeSet {
                            global: true,
                            ..ChangeSet::default()
                        },
                        ..Applied::default()
                    });
                }
                Err(error)
            }
        }
    }

    fn place_loop_take(
        &mut self,
        status: &RecordingStatus,
        wav: &ImportedWav,
        asset: AssetId,
        capture: LoopCapture,
    ) -> Result<ClipId, RecordingError> {
        let applied = self.commit(wav.add_asset());
        if !applied.changed {
            return Err(RecordingError::Edit(applied.message.unwrap_or_else(|| {
                "the project rejected the loop take asset".to_owned()
            })));
        }
        let report = self
            .split_take_asset(
                status.track,
                asset,
                capture.range.start,
                capture.range.end,
                super::comping::TakeLength::CapturedAsset {
                    first_frame: capture.first_frame,
                },
            )
            .map_err(|e| RecordingError::Edit(e.to_string()))?;
        Ok(report
            .passes
            .last()
            .map_or(ClipId(asset.0), |pass| pass.clip_id))
    }

    fn recording_event(
        &mut self,
        status: RecordingStatus,
        result: Result<RecordedClip, RecordingError>,
    ) {
        self.events.push(StudioEvent::RecordingFinished {
            generation: status.generation,
            track: status.track,
            result,
        });
    }
}

impl Active {
    fn check_clock(&self, clock: PlaybackClock) -> Result<(), RecordingError> {
        if (clock.sample_rate, clock.rebuilds, clock.xruns)
            != (
                self.clock.sample_rate,
                self.clock.rebuilds,
                self.clock.xruns,
            )
        {
            return Err(RecordingError::TransportChanged);
        }
        Ok(())
    }

    fn check_progress(&self, clock: PlaybackClock) -> Result<(), RecordingError> {
        let input_ns = self
            .stop_at
            .unwrap_or_else(|| self.capture.last_block_ns().max(self.clock.now_ns));
        if clock.now_ns.saturating_sub(input_ns) >= TIMEOUT_NS {
            return Err(RecordingError::InputStalled);
        }
        let output_ns = self
            .last_anchor
            .map_or(self.clock.now_ns, |anchor| anchor.time_ns);
        if self.stop_at.is_none() && clock.now_ns.saturating_sub(output_ns) >= TIMEOUT_NS {
            return Err(RecordingError::TransportChanged);
        }
        Ok(())
    }

    fn align(
        &mut self,
        status: &mut RecordingStatus,
        tempo: &TempoMap,
        clock: PlaybackClock,
        loop_capture: Option<&mut LoopCapture>,
    ) -> Result<(), RecordingError> {
        if self.stop_at.is_none() {
            self.last_anchor = clock.anchor.or(self.last_anchor);
            if self.marker.is_some() {
                self.start_anchor = self.start_anchor.or(clock.start_anchor);
            }
        }
        let Some(anchor) = self.start_anchor.or(self.last_anchor) else {
            return Ok(());
        };
        if status.start.is_some() {
            return Ok(());
        }
        let Some(first) = self.capture.first_sample_ns() else {
            return Ok(());
        };
        let map = tempo
            .at_rate(clock.sample_rate)
            .map_err(|_| RecordingError::TransportChanged)?;
        let rate = i128::from(clock.sample_rate);
        // DSP: keep fractional nanoseconds until converting once to native input frames.
        let origin = i128::from(anchor.time_ns);
        let first = i128::from(first);
        let native_rate = i128::from(self.capture.rate);
        let earliest = if let Some(tick) = self.marker {
            let distance = i128::from(anchor.frame) - i128::from(map.frame_at(tick));
            (origin - first) * rate - distance * NANOS_PER_SECOND
        } else {
            let punch = (i128::from(self.clock.now_ns) - first) * rate;
            let zero = (origin - first) * rate - i128::from(anchor.frame) * NANOS_PER_SECOND;
            punch.max(zero)
        };
        let unit = NANOS_PER_SECOND * rate;
        let trim = (earliest.max(0) * native_rate + unit - 1) / unit;
        self.skip = u64::try_from(trim).map_err(|_| RecordingError::TransportChanged)?;
        if let Some(capture) = loop_capture {
            let native_map = tempo
                .at_rate(self.capture.rate)
                .map_err(|_| RecordingError::TransportChanged)?;
            let begin = native_map.frame_at(capture.range.start);
            let period = native_map.frame_at(capture.range.end) - begin;
            if period <= 0 {
                return Err(RecordingError::TransportChanged);
            }
            let late = ((-earliest).max(0) * native_rate + unit / 2) / unit;
            capture.first_frame = begin + (late % i128::from(period)) as i64;
            status.start = Some(native_map.tick_at(capture.first_frame));
            return Ok(());
        }
        let elapsed = (first - origin) * native_rate + trim * NANOS_PER_SECOND;
        let frame =
            i128::from(anchor.frame) + (elapsed * rate).div_euclid(NANOS_PER_SECOND * native_rate);
        let frame = i64::try_from(frame).map_err(|_| RecordingError::TransportChanged)?;
        let tick = map
            .tick_at(frame)
            .0
            .clamp(self.marker.unwrap_or(Tick(0)).0, MAX_TIME);
        status.start = Some(Tick(tick));
        Ok(())
    }
}
