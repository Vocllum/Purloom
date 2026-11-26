use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use purloom_audio_io::{needed_bytes, AssetFailure, AssetStore, Pcm};
use purloom_core::{Asset, AssetId};

use super::{refused, Studio};
use crate::audio::PreviewOutput;
use crate::editor::{AppAction, Applied};
use crate::lifecycle::Generation;
use crate::playback::PreviewPhase;
use crate::workbench::asset_name;

pub const PREVIEW_BUDGET_BYTES: u64 = 64 << 20;
const RECLAIM_WAIT: Duration = Duration::from_millis(1_000);
const RECLAIM_STEP: Duration = Duration::from_millis(10);
const READER_STOPPED: &str = "The preview could not start. Try again.";
const FILE_GONE: &str = "That audio file is no longer in the project.";
const NO_AUDIO: &str = "No audio output is available. Check your audio device.";
const DEVICE_CHANGED: &str =
    "The audio output changed while the file was loading. Press Preview to try again.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewState {
    Loading,
    Playing,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PreviewVolume {
    db: f32,
    muted: bool,
}

impl PreviewVolume {
    pub const MIN_DB: f32 = -48.0;

    pub fn db(self) -> f32 {
        self.db
    }

    pub fn muted(self) -> bool {
        self.muted
    }

    pub fn label(self) -> String {
        if self.muted {
            "Muted".to_owned()
        } else {
            format!("{:+.1} dB", self.db)
        }
    }

    fn gain(self) -> f32 {
        if self.muted || self.db == f32::NEG_INFINITY {
            0.0
        } else {
            10.0_f32.powf(self.db / 20.0)
        }
    }

    fn notice(self) -> Option<&'static str> {
        if self.muted {
            Some("Preview is muted.")
        } else if self.db == f32::NEG_INFINITY {
            Some("Preview volume is off.")
        } else if self.db < -40.0 {
            Some("Preview volume is low.")
        } else {
            None
        }
    }

    fn stepped(self, step: f32) -> f32 {
        if self.db == f32::NEG_INFINITY && step > 0.0 {
            Self::MIN_DB
        } else if self.db == Self::MIN_DB && step < 0.0 {
            f32::NEG_INFINITY
        } else {
            self.db + step
        }
    }

    fn apply(mut self, action: PreviewVolumeAction) -> Self {
        let db = match action {
            PreviewVolumeAction::SetDb(db) => db,
            PreviewVolumeAction::StepDb(step) if step.is_finite() => self.stepped(step),
            PreviewVolumeAction::Reset => 0.0,
            PreviewVolumeAction::ToggleMute => {
                self.muted = !self.muted;
                return self;
            }
            PreviewVolumeAction::StepDb(_) => return self,
        };
        if db.is_finite() {
            self.db = db.clamp(Self::MIN_DB, 0.0) + 0.0;
        } else if db == f32::NEG_INFINITY {
            self.db = db;
        }
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PreviewVolumeAction {
    SetDb(f32),
    StepDb(f32),
    Reset,
    ToggleMute,
}

impl AppAction {
    pub(crate) fn preview_volume(self) -> Option<PreviewVolumeAction> {
        match self {
            Self::PreviewVolumeUp => Some(PreviewVolumeAction::StepDb(1.0)),
            Self::PreviewVolumeDown => Some(PreviewVolumeAction::StepDb(-1.0)),
            Self::ResetPreviewVolume => Some(PreviewVolumeAction::Reset),
            Self::MutePreview => Some(PreviewVolumeAction::ToggleMute),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PreviewProgress {
    pub played_frames: u64,
    pub total_frames: u64,
    pub sample_rate: u32,
}

#[derive(Clone, Debug)]
pub struct PreviewRead {
    pub request: u64,
    pub asset: Asset,
    pub rate: u32,
    pub folder: PathBuf,
}

pub type PreviewLoad = Box<dyn FnMut(&PreviewRead) -> Result<Arc<Pcm>, String> + Send>;

struct Done {
    request: u64,
    result: Result<Arc<Pcm>, String>,
}

fn failure_text(name: &str, failure: &AssetFailure) -> String {
    let reason = match failure {
        AssetFailure::Missing => "the audio file is missing. Import it again to hear it.",
        AssetFailure::Changed => {
            "the audio file has changed since it was imported. Import it again to hear the new version."
        }
        AssetFailure::Unreadable(_) => {
            "the audio file cannot be read. Import it again or replace the file."
        }
        AssetFailure::TooLarge { .. } => "the audio file is too large to load for previewing.",
        AssetFailure::NotLoaded => "the audio file was not loaded. Try again.",
    };
    format!("Cannot preview {name}: {reason}")
}

#[derive(Default)]
struct Ledger {
    held: Vec<(Weak<Pcm>, u64)>,
}

impl Ledger {
    fn in_use(&mut self) -> u64 {
        self.held.retain(|(pcm, _)| pcm.strong_count() > 0);
        self.held.iter().map(|(_, bytes)| *bytes).sum()
    }

    fn admit(&mut self, needed: u64, budget: u64, wait: Duration) -> Result<(), AssetFailure> {
        let too_large = AssetFailure::TooLarge { needed, budget };
        if needed > budget {
            return Err(too_large);
        }
        let deadline = Instant::now() + wait;
        while self.in_use().saturating_add(needed) > budget {
            if Instant::now() >= deadline {
                return Err(too_large);
            }
            thread::sleep(RECLAIM_STEP);
        }
        Ok(())
    }

    fn record(&mut self, pcm: &Arc<Pcm>) {
        self.held
            .push((Arc::downgrade(pcm), pcm.samples.len() as u64 * 4));
    }
}

struct DiskReader {
    ledger: Ledger,
    budget: u64,
    wait: Duration,
}

impl DiskReader {
    fn new() -> Self {
        Self {
            ledger: Ledger::default(),
            budget: PREVIEW_BUDGET_BYTES,
            wait: RECLAIM_WAIT,
        }
    }

    fn load(&mut self, read: &PreviewRead) -> Result<Arc<Pcm>, String> {
        let name = asset_name(&read.asset.rel_path);
        let refuse = |failure: AssetFailure| failure_text(&name, &failure);
        self.ledger
            .admit(needed_bytes(&read.asset, read.rate), self.budget, self.wait)
            .map_err(refuse)?;
        let mut store = AssetStore::new(read.folder.clone(), self.budget);
        let pcm = store
            .ensure_verified(&read.asset, read.rate)
            .map_err(refuse)?;
        self.ledger.record(&pcm);
        Ok(pcm)
    }
}

struct Reader {
    jobs: Option<Sender<PreviewRead>>,
    done: Receiver<Done>,
    thread: Option<JoinHandle<()>>,
}

impl Reader {
    fn start(mut load: PreviewLoad, wake: Arc<dyn Fn() + Send + Sync>) -> io::Result<Self> {
        let (jobs, queue) = mpsc::channel::<PreviewRead>();
        let (sender, done) = mpsc::channel::<Done>();
        let thread = thread::Builder::new()
            .name("purloom-preview".to_owned())
            .spawn(move || {
                for read in queue {
                    let request = read.request;
                    let result =
                        catch_unwind(AssertUnwindSafe(|| load(&read))).unwrap_or_else(|_| {
                            Err(format!(
                                "Cannot preview {}: something went wrong while reading the audio file. Try again.",
                                asset_name(&read.asset.rel_path)
                            ))
                        });
                    if sender.send(Done { request, result }).is_err() {
                        return;
                    }
                    let _ = catch_unwind(AssertUnwindSafe(|| (*wake)()));
                }
            })?;
        Ok(Self {
            jobs: Some(jobs),
            done,
            thread: Some(thread),
        })
    }

    fn submit(&self, read: PreviewRead) -> bool {
        self.jobs
            .as_ref()
            .is_some_and(|jobs| jobs.send(read).is_ok())
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.jobs.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Loading,
    Playing { total_frames: u64 },
}

#[derive(Clone, Copy)]
struct StartNotice {
    text: &'static str,
    shown_at: Option<f64>,
}

struct Current {
    request: u64,
    asset: AssetId,
    record: Asset,
    generation: Generation,
    output: PreviewOutput,
    phase: Phase,
}

pub(super) struct Preview {
    wake: Arc<dyn Fn() + Send + Sync>,
    load: Option<PreviewLoad>,
    reader: Option<Reader>,
    last: u64,
    current: Option<Current>,
    reading: Option<u64>,
    queued: Option<PreviewRead>,
    volume: PreviewVolume,
    started: Option<StartNotice>,
}

impl Preview {
    pub(super) fn new(wake: Arc<dyn Fn() + Send + Sync>, load: Option<PreviewLoad>) -> Self {
        Self {
            wake,
            load,
            reader: None,
            last: 0,
            current: None,
            reading: None,
            queued: None,
            volume: PreviewVolume::default(),
            started: None,
        }
    }

    fn fresh(&mut self) -> u64 {
        self.last += 1;
        self.last
    }

    fn submit(&mut self, read: PreviewRead) -> Result<(), String> {
        if self.reader.is_none() {
            let load: PreviewLoad = match self.load.take() {
                Some(load) => load,
                None => {
                    let mut disk = DiskReader::new();
                    Box::new(move |read: &PreviewRead| disk.load(read))
                }
            };
            let reader = Reader::start(load, Arc::clone(&self.wake))
                .map_err(|_| READER_STOPPED.to_owned())?;
            self.reader = Some(reader);
        }
        let request = read.request;
        let sent = self
            .reader
            .as_ref()
            .is_some_and(|reader| reader.submit(read));
        if sent {
            self.reading = Some(request);
            Ok(())
        } else {
            self.reader = None;
            self.reading = None;
            Err(READER_STOPPED.to_owned())
        }
    }

    fn try_done(&mut self) -> Option<Done> {
        self.reader.as_ref()?.done.try_recv().ok()
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        if self.reading.is_some() {
            if let Some(reader) = self.reader.as_mut() {
                drop(reader.thread.take());
            }
        }
    }
}

impl Studio {
    pub fn preview_volume(&self) -> PreviewVolume {
        self.preview.volume
    }

    pub fn adjust_preview_volume(&mut self, action: PreviewVolumeAction) -> bool {
        let volume = self.preview.volume.apply(action);
        if volume == self.preview.volume {
            return false;
        }
        self.preview.volume = volume;
        self.publish_preview_gain();
        true
    }

    pub(super) fn publish_preview_gain(&mut self) {
        if let Some(port) = self.audio.port() {
            port.set_preview_gain(self.preview.volume.gain());
        }
    }

    pub fn preview_volume_notice(&self) -> Option<&'static str> {
        let current = self.preview.current.as_ref()?;
        if current.phase == Phase::Loading {
            return None;
        }
        self.preview.volume.notice()
    }

    /// The start notice of a preview that ended before any frame showed it, given out for the frame time `now` that first took it.
    pub fn take_preview_start_notice(&mut self, now: f64) -> Option<&'static str> {
        let notice = self.preview.started?;
        let owed = match notice.shown_at {
            None => self.preview.current.is_none(),
            Some(at) => at == now,
        };
        self.preview.started = owed.then_some(StartNotice {
            shown_at: Some(now),
            ..notice
        });
        owed.then_some(notice.text)
    }

    pub fn preview_progress(&self) -> Option<PreviewProgress> {
        let current = self.preview.current.as_ref()?;
        let Phase::Playing { total_frames } = current.phase else {
            return None;
        };
        Some(PreviewProgress {
            played_frames: self
                .audio
                .preview_played_frames(current.request, current.output)?,
            total_frames,
            sample_rate: current.output.rate,
        })
    }

    pub fn preview_request(&self) -> Option<u64> {
        self.preview.current.as_ref().map(|current| current.request)
    }

    pub fn preview(&self) -> Option<(AssetId, PreviewState)> {
        let current = self.preview.current.as_ref()?;
        let state = match current.phase {
            Phase::Loading => PreviewState::Loading,
            Phase::Playing { .. } => PreviewState::Playing,
        };
        Some((current.asset, state))
    }

    /// Reads the project audio `asset` in the background and plays it next to the project; the project and its history stay untouched.
    pub fn preview_asset(&mut self, asset: AssetId) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let Some(record) = self.project.assets().get(&asset).cloned() else {
            self.warn(FILE_GONE.to_owned());
            return Applied::default();
        };
        let Some(folder) = self.folder.clone() else {
            return refused();
        };
        let output = match self.audio.port() {
            Some(port) => port.preview_output(),
            None => Err(NO_AUDIO.to_owned()),
        };
        let output = match output {
            Ok(output) => output,
            Err(text) => {
                self.warn(text);
                return Applied::default();
            }
        };
        let request = self.preview.fresh();
        self.preview.started = None;
        if let Some(port) = self.audio.port() {
            port.preview_stop(request);
        }
        let read = PreviewRead {
            request,
            asset: record.clone(),
            rate: output.rate,
            folder,
        };
        self.preview.current = Some(Current {
            request,
            asset,
            record,
            generation: self.lifecycle.generation(),
            output,
            phase: Phase::Loading,
        });
        self.preview.queued = None;
        let started = if self.preview.reading.is_some() {
            self.preview.queued = Some(read);
            Ok(())
        } else {
            self.preview.submit(read)
        };
        if let Err(text) = started {
            self.preview.current = None;
            self.warn(text);
        }
        Applied::default()
    }

    /// Ends the preview, also while its file is still loading; the project's own playback is not touched.
    pub fn stop_preview(&mut self) {
        let had = self.preview.current.take().is_some();
        self.preview.queued = None;
        self.preview.started = None;
        if had {
            let request = self.preview.fresh();
            if let Some(port) = self.audio.port() {
                port.preview_stop(request);
            }
        }
    }

    pub(super) fn poll_preview(&mut self) {
        while let Some(done) = self.preview.try_done() {
            self.land_preview(done);
        }
    }

    pub(super) fn check_preview(&mut self) {
        let Some((request, output, phase)) = self
            .preview
            .current
            .as_ref()
            .map(|current| (current.request, current.output, current.phase))
        else {
            return;
        };
        match phase {
            Phase::Playing { .. } => {
                let (same_output, heard) = match self.audio.port() {
                    Some(port) => (
                        port.preview_output() == Ok(output),
                        port.preview_phase(request),
                    ),
                    None => (false, PreviewPhase::Gone),
                };
                if !same_output {
                    self.stop_preview();
                } else if matches!(heard, PreviewPhase::Ended | PreviewPhase::Gone) {
                    self.preview.current = None;
                }
            }
            Phase::Loading => {
                let same_output = self
                    .audio
                    .port()
                    .is_some_and(|port| port.preview_output() == Ok(output));
                if !same_output {
                    self.stop_preview();
                    self.warn(DEVICE_CHANGED.to_owned());
                }
            }
        }
    }

    pub(super) fn previewing(&self) -> bool {
        self.preview.current.is_some()
    }

    fn land_preview(&mut self, done: Done) {
        if self.preview.reading == Some(done.request) {
            self.preview.reading = None;
        }
        let waiting = self.preview.current.as_ref().is_some_and(|current| {
            current.request == done.request && current.phase == Phase::Loading
        });
        if waiting {
            match done.result {
                Ok(pcm) => self.deliver_preview(done.request, pcm),
                Err(text) => {
                    self.preview.current = None;
                    self.warn(text);
                }
            }
        }
        if self.preview.reading.is_none() {
            if let Some(read) = self.preview.queued.take() {
                if let Err(text) = self.preview.submit(read) {
                    self.preview.current = None;
                    self.warn(text);
                }
            }
        }
    }

    fn deliver_preview(&mut self, request: u64, pcm: Arc<Pcm>) {
        let Some(current) = self
            .preview
            .current
            .as_ref()
            .filter(|current| current.request == request)
        else {
            return;
        };
        let (asset, output, generation) = (current.asset, current.output, current.generation);
        let unchanged = self.project.assets().get(&asset) == Some(&current.record);
        if !(self.is_open() && generation == self.lifecycle.generation() && unchanged) {
            self.preview.current = None;
            return;
        }
        self.pull_once();
        let total_frames = pcm.available_frames();
        let sent = match self.audio.port() {
            Some(port) => match port.preview_output() {
                Ok(now) if now == output => port.preview_start(request, output, pcm),
                Ok(_) => Err(DEVICE_CHANGED.to_owned()),
                Err(text) => Err(text),
            },
            None => Err(NO_AUDIO.to_owned()),
        };
        match sent {
            Ok(()) => {
                if let Some(current) = self.preview.current.as_mut() {
                    current.phase = Phase::Playing { total_frames };
                }
                self.preview.started = self.preview.volume.notice().map(|text| StartNotice {
                    text,
                    shown_at: None,
                });
            }
            Err(text) => {
                self.preview.current = None;
                self.warn(text);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pcm_of(bytes: u64) -> Arc<Pcm> {
        let samples = usize::try_from(bytes / 4).unwrap();
        Arc::new(Pcm::new(1, vec![0.0; samples].into_boxed_slice()).unwrap())
    }

    fn mono_record(frames: i64) -> Asset {
        Asset {
            id: AssetId(1),
            rel_path: "media/long.wav".to_owned(),
            content_hash: "00".to_owned(),
            channels: 1,
            sample_rate: 48_000,
            frames,
        }
    }

    fn read_of(asset: Asset) -> PreviewRead {
        PreviewRead {
            request: 1,
            asset,
            rate: 48_000,
            folder: PathBuf::from("/nonexistent-purloom-preview-folder"),
        }
    }

    #[test]
    fn a_decode_that_would_pass_the_total_is_refused_until_the_live_audio_is_gone() {
        let mut ledger = Ledger::default();
        let live = pcm_of(400);
        ledger.record(&live);
        assert_eq!(ledger.admit(600, 1_000, Duration::ZERO), Ok(()));
        let refused = AssetFailure::TooLarge {
            needed: 601,
            budget: 1_000,
        };
        assert_eq!(ledger.admit(601, 1_000, Duration::ZERO), Err(refused));
        drop(live);
        assert_eq!(ledger.admit(601, 1_000, Duration::ZERO), Ok(()));
        assert!(ledger.held.is_empty());
    }

    #[test]
    fn a_decode_larger_than_the_whole_budget_is_refused_without_waiting() {
        let mut ledger = Ledger::default();
        let refused = AssetFailure::TooLarge {
            needed: 1_001,
            budget: 1_000,
        };
        assert_eq!(
            ledger.admit(1_001, 1_000, Duration::from_secs(60)),
            Err(refused)
        );
    }

    #[test]
    fn a_decode_waits_for_audio_that_is_being_reclaimed() {
        let mut ledger = Ledger::default();
        let live = pcm_of(800);
        ledger.record(&live);
        let reclaimer = thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            drop(live);
        });
        assert_eq!(ledger.admit(500, 1_000, Duration::from_secs(20)), Ok(()));
        reclaimer.join().unwrap();
    }

    #[test]
    fn the_disk_reader_refuses_a_file_over_the_budget_before_it_touches_the_file() {
        let mut reader = DiskReader::new();
        reader.wait = Duration::ZERO;
        let text = reader.load(&read_of(mono_record(100_000_000))).unwrap_err();
        assert_eq!(
            text,
            "Cannot preview long.wav: the audio file is too large to load for previewing."
        );
    }

    #[test]
    fn a_sounding_preview_counts_against_the_total_until_its_audio_is_dropped() {
        let mut reader = DiskReader::new();
        reader.wait = Duration::ZERO;
        let live = pcm_of(40 << 20);
        reader.ledger.record(&live);
        let thirty_mib_of_frames = (30 << 20) / 4;
        let read = read_of(mono_record(thirty_mib_of_frames));
        let text = reader.load(&read).unwrap_err();
        assert!(text.contains("too large"), "{text}");
        drop(live);
        let text = reader.load(&read).unwrap_err();
        assert!(text.contains("is missing"), "{text}");
    }
}
