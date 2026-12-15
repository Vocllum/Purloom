use std::io::{self, ErrorKind};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use purloom_audio_io::{
    hash_regular_file_bounded, needed_bytes, AssetFailure, Error, Pcm, VerifiedWav,
};
use purloom_core::{Asset, AssetId};
use purloom_engine::{preview_stream, PreviewStream, PreviewStreamWriter};

use super::{refused, NoticeKind, Studio, StudioEvent};
use crate::audio::PreviewOutput;
use crate::editor::{AppAction, Applied};
use crate::legacy_domain::asset_name;
use crate::lifecycle::Generation;
use crate::playback::PreviewPhase;

pub const PREVIEW_BUDGET_BYTES: u64 = 64 << 20;
const RECLAIM_WAIT: Duration = Duration::from_millis(1_000);
const RECLAIM_STEP: Duration = Duration::from_millis(10);
const STREAM_WAIT: Duration = Duration::from_millis(4);
const STREAM_FILE_CHECK: Duration = Duration::from_millis(50);
const STREAM_WRITE_FRAMES: usize = 4_096;
const LOADING_NOTICE_DELAY: Duration = Duration::from_millis(400);
const STREAM_GONE: &str = "Preview stopped: the audio file is no longer available.";
const STREAM_SLOW: &str = "Preview stopped: the audio file could not be read fast enough.";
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

    pub(super) fn gain(self) -> f32 {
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

/// Called on the reader thread at every cancellation poll with the request being read; fixtures hold or count reads with it.
#[doc(hidden)]
pub type PreviewPoll = Arc<dyn Fn(u64) + Send + Sync>;

enum ReadJob {
    Audio(PreviewRead),
    File {
        request: u64,
        path: PathBuf,
        rate: u32,
    },
    Preset {
        request: u64,
        name: String,
        rate: u32,
    },
}

impl ReadJob {
    fn request(&self) -> u64 {
        match self {
            Self::Audio(read) => read.request,
            Self::File { request, .. } | Self::Preset { request, .. } => *request,
        }
    }
}

enum Input {
    Whole(Arc<Pcm>),
    Stream(PreviewStream),
}

impl Input {
    fn total_frames(&self) -> u64 {
        match self {
            Self::Whole(pcm) => pcm.available_frames(),
            Self::Stream(stream) => stream.total_frames(),
        }
    }
}

enum Update {
    Ready(Input),
    Finished(Result<(), String>),
}

struct Done {
    request: u64,
    update: Update,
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
struct Books {
    live: Vec<(Weak<Pcm>, u64)>,
    reserved: u64,
}

#[derive(Clone, Default)]
struct Ledger {
    books: Arc<Mutex<Books>>,
}

struct Reservation {
    ledger: Ledger,
    bytes: u64,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        let mut books = self.ledger.guard();
        books.reserved = books.reserved.saturating_sub(self.bytes);
    }
}

impl Ledger {
    fn guard(&self) -> MutexGuard<'_, Books> {
        self.books
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn reserve(&self, needed: u64, budget: u64) -> Option<Reservation> {
        let mut books = self.guard();
        books.live.retain(|(pcm, _)| pcm.strong_count() > 0);
        let live: u64 = books.live.iter().map(|(_, bytes)| *bytes).sum();
        if live.saturating_add(books.reserved).saturating_add(needed) > budget {
            return None;
        }
        books.reserved += needed;
        Some(Reservation {
            ledger: self.clone(),
            bytes: needed,
        })
    }

    fn admit(
        &self,
        needed: u64,
        budget: u64,
        wait: Duration,
        cancelled: &impl Fn() -> bool,
    ) -> Result<Reservation, AssetFailure> {
        let too_large = AssetFailure::TooLarge { needed, budget };
        if needed > budget {
            return Err(too_large);
        }
        let deadline = Instant::now() + wait;
        loop {
            if let Some(reservation) = self.reserve(needed, budget) {
                return Ok(reservation);
            }
            if cancelled() || Instant::now() >= deadline {
                return Err(too_large);
            }
            thread::sleep(RECLAIM_STEP);
        }
    }

    fn record(&self, pcm: &Arc<Pcm>, mut reservation: Reservation) {
        let mut books = self.guard();
        books
            .live
            .push((Arc::downgrade(pcm), pcm.samples.len() as u64 * 4));
        books.reserved = books
            .reserved
            .saturating_sub(std::mem::take(&mut reservation.bytes));
    }
}

struct DiskReader {
    ledger: Ledger,
    budget: u64,
    wait: Duration,
}

impl DiskReader {
    fn new(budget: u64, ledger: Ledger) -> Self {
        Self {
            ledger,
            budget,
            wait: RECLAIM_WAIT,
        }
    }

    fn load_preset(
        &self,
        name: &str,
        rate: u32,
        cancelled: impl Fn() -> bool,
        publish: impl Fn(Input) -> bool,
    ) -> Result<(), String> {
        if cancelled() {
            return Ok(());
        }
        let needed = super::preset_preview::frame_count(rate)?.saturating_mul(8);
        let reservation = self
            .ledger
            .admit(needed, self.budget, self.wait, &cancelled)
            .map_err(|_| "试听缓冲空间不足，请稍后再试。".to_owned())?;
        if let Some(pcm) = super::preset_preview::render(name, rate, needed, &cancelled)? {
            if pcm.samples.len() as u64 * 4 > needed {
                return Err("预设试听超出缓冲区。".to_owned());
            }
            if !cancelled() {
                self.ledger.record(&pcm, reservation);
                publish(Input::Whole(pcm));
            }
        }
        Ok(())
    }

    fn load(
        &mut self,
        read: &PreviewRead,
        cancelled: impl Fn() -> bool,
        publish: impl Fn(Input) -> bool,
    ) -> Result<(), String> {
        if cancelled() {
            return Ok(());
        }
        let name = asset_name(&read.asset.rel_path);
        let refuse = |failure: AssetFailure| failure_text(&name, &failure);
        let needed = needed_bytes(&read.asset, read.rate);
        if needed > self.budget {
            let wav = VerifiedWav::open(&read.folder, &read.asset, read.rate, &cancelled)
                .map_err(refuse)?;
            return stream(
                &read.folder.join(&read.asset.rel_path),
                read.rate,
                wav,
                &cancelled,
                publish,
            );
        }
        let reservation = self
            .ledger
            .admit(needed, self.budget, self.wait, &cancelled)
            .map_err(refuse)?;
        let wav =
            VerifiedWav::open(&read.folder, &read.asset, read.rate, &cancelled).map_err(refuse)?;
        self.decode(wav, reservation, &cancelled, publish)
            .map_err(refuse)
    }

    fn load_file(
        &self,
        request: u64,
        path: &Path,
        rate: u32,
        load: Option<&mut PreviewLoad>,
        cancelled: impl Fn() -> bool,
        publish: impl Fn(Input) -> bool,
    ) -> Result<(), String> {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| "无法试听：文件名无效。".to_owned())?;
        let refuse = |failure| {
            let reason = match failure {
                AssetFailure::Missing => "文件已移走或无法访问。",
                AssetFailure::Unreadable(_) => "无法读取音频，请检查文件格式和访问权限。",
                AssetFailure::Changed => "文件正在变化，请稍后重试。",
                AssetFailure::TooLarge { .. } => "文件或解码缓存超出试听上限。",
                AssetFailure::NotLoaded => "文件未加载，请重试。",
            };
            format!("无法试听「{name}」：{reason}")
        };
        let (wav, spec) =
            VerifiedWav::open_library_sample(path, rate, &cancelled).map_err(refuse)?;
        if let Some(load) = load {
            if cancelled() {
                return Ok(());
            }
            let (_, content_hash) = hash_regular_file_bounded(path, 4_u64 << 30)
                .map_err(|error| format!("无法试听「{name}」：{error}"))?;
            if !cancelled() {
                let read = PreviewRead {
                    request,
                    asset: Asset {
                        id: AssetId(0),
                        rel_path: name.to_owned(),
                        content_hash,
                        channels: spec.channels,
                        sample_rate: spec.sample_rate,
                        frames: i64::try_from(spec.frames).unwrap_or(i64::MAX),
                    },
                    rate,
                    folder: path
                        .parent()
                        .filter(|p| !p.as_os_str().is_empty())
                        .unwrap_or_else(|| Path::new("."))
                        .to_owned(),
                };
                publish(Input::Whole(load(&read)?));
            }
            return Ok(());
        }
        let needed = wav
            .total_frames()
            .saturating_mul(u64::from(wav.channels()))
            .saturating_mul(std::mem::size_of::<f32>() as u64);
        if needed > self.budget {
            return stream(path, rate, wav, &cancelled, publish);
        }
        let reservation = self
            .ledger
            .admit(needed, self.budget, self.wait, &cancelled)
            .map_err(refuse)?;
        self.decode(wav, reservation, &cancelled, publish)
            .map_err(refuse)
    }

    fn decode(
        &self,
        wav: VerifiedWav<impl Fn() -> bool>,
        reservation: Reservation,
        cancelled: &impl Fn() -> bool,
        publish: impl Fn(Input) -> bool,
    ) -> Result<(), AssetFailure> {
        let pcm = Arc::new(wav.decode(self.budget)?);
        if !cancelled() {
            self.ledger.record(&pcm, reservation);
            publish(Input::Whole(pcm));
        }
        Ok(())
    }
}

fn stream<C: Fn() -> bool>(
    path: &Path,
    rate: u32,
    wav: VerifiedWav<C>,
    cancelled: &impl Fn() -> bool,
    publish: impl Fn(Input) -> bool,
) -> Result<(), String> {
    let channels = usize::from(wav.channels());
    let total = wav.total_frames();
    let capacity = rate as usize * 2;
    let prebuffer = total.min(u64::from(rate / 4).max(1)) as usize;
    let present = || -> io::Result<()> {
        if path.metadata()?.is_file() {
            Ok(())
        } else {
            Err(ErrorKind::NotFound.into())
        }
    };
    let mut next_check = Instant::now();
    let mut check = |writer: &PreviewStreamWriter| -> io::Result<()> {
        if cancelled() {
            return Err(ErrorKind::ConnectionAborted.into());
        }
        let missed = writer.underrun_frames();
        let now = Instant::now();
        if missed > 0 || now >= next_check {
            present()?;
            next_check = now + STREAM_FILE_CHECK;
        }
        if missed > 0 {
            return Err(ErrorKind::TimedOut.into());
        }
        Ok(())
    };
    let mut transfer = None;
    let result = wav.render(|chunk| {
        let stereo = |frame: &[f32]| [frame[0], frame.get(1).copied().unwrap_or(frame[0])];
        let (writer, ready) = transfer.get_or_insert_with(|| {
            let (writer, stream) = preview_stream(capacity, total, stereo(&chunk[..channels]));
            (writer, Some(stream))
        });
        let mut frames = chunk.chunks_exact(channels).map(stereo);
        while frames.len() != 0 {
            check(writer)?;
            if writer.write(frames.by_ref().take(STREAM_WRITE_FRAMES)) == 0 {
                thread::sleep(STREAM_WAIT);
            }
            if ready.is_some() && writer.buffered_frames() >= prebuffer {
                if let Some(stream) = ready.take() {
                    if !publish(Input::Stream(stream)) {
                        return Err(Error::Io(ErrorKind::ConnectionAborted.into()));
                    }
                }
            }
        }
        Ok(())
    });
    let started = transfer.as_ref().is_some_and(|(_, ready)| ready.is_none());
    let result = result.and_then(|actual| {
        if actual != total {
            return Err(Error::FrameCount {
                declared: total,
                actual,
            });
        }
        if let Some((writer, _)) = &transfer {
            while writer.buffered_frames() != 0 {
                check(writer)?;
                thread::sleep(STREAM_WAIT);
            }
            if writer.underrun_frames() != 0 {
                check(writer)?;
            }
            if cancelled() {
                return Err(Error::Io(ErrorKind::ConnectionAborted.into()));
            }
            present()?;
        }
        Ok(())
    });
    match result {
        Ok(()) => Ok(()),
        Err(_) if cancelled() => Ok(()),
        Err(Error::Io(error)) if started && error.kind() == ErrorKind::TimedOut => {
            Err(STREAM_SLOW.to_owned())
        }
        Err(_) if started => Err(STREAM_GONE.to_owned()),
        Err(error) => {
            let failure = match error {
                Error::Io(error) if error.kind() == ErrorKind::NotFound => AssetFailure::Missing,
                error => AssetFailure::Unreadable(error.to_string()),
            };
            Err(failure_text(
                &asset_name(&path.file_name().unwrap_or_default().to_string_lossy()),
                &failure,
            ))
        }
    }
}

struct Reader {
    jobs: Option<Sender<ReadJob>>,
    done: Receiver<Done>,
    thread: Option<JoinHandle<()>>,
    wanted: Arc<AtomicU64>,
    custom: bool,
}

impl Reader {
    fn start(
        mut load: Option<PreviewLoad>,
        budget: u64,
        ledger: Ledger,
        poll: Option<PreviewPoll>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> io::Result<Self> {
        let (jobs, queue) = mpsc::channel::<ReadJob>();
        let (sender, done) = mpsc::channel::<Done>();
        let wanted = Arc::new(AtomicU64::new(0));
        let requested = Arc::clone(&wanted);
        let custom = load.is_some();
        let thread = thread::Builder::new()
            .name("purloom-preview".to_owned())
            .spawn(move || {
                let mut disk = DiskReader::new(budget, ledger);
                for read in queue {
                    let request = read.request();
                    let cancelled = || {
                        if let Some(poll) = poll.as_ref() {
                            poll(request);
                        }
                        requested.load(Ordering::Acquire) != request
                    };
                    let publish = |update| {
                        let sent = sender.send(Done { request, update }).is_ok();
                        if sent {
                            let _ = catch_unwind(AssertUnwindSafe(|| (*wake)()));
                        }
                        sent
                    };
                    let ready = |input| !cancelled() && publish(Update::Ready(input));
                    let result = catch_unwind(AssertUnwindSafe(|| match &read {
                        ReadJob::Audio(read) => match load.as_mut() {
                            Some(load) => {
                                ready(Input::Whole(load(read)?));
                                Ok(())
                            }
                            None => disk.load(read, cancelled, ready),
                        },
                        ReadJob::File { request, path, rate } => {
                            disk.load_file(*request, path, *rate, load.as_mut(), cancelled, ready)
                        }
                        ReadJob::Preset { name, rate, .. } => {
                            disk.load_preset(name, *rate, cancelled, ready)
                        }
                    }))
                    .unwrap_or_else(|_| match &read {
                        ReadJob::Audio(read) => Err(format!(
                            "Cannot preview {}: something went wrong while reading the audio file. Try again.",
                            asset_name(&read.asset.rel_path)
                        )),
                        ReadJob::File { .. } => Err("无法读取试听文件。".to_owned()),
                        ReadJob::Preset { .. } => Err("无法合成预设试听。".to_owned()),
                    });
                    if !publish(Update::Finished(result)) {
                        return;
                    }
                }
            })?;
        Ok(Self {
            jobs: Some(jobs),
            done,
            thread: Some(thread),
            wanted,
            custom,
        })
    }

    fn cancel(&self) {
        self.wanted.store(0, Ordering::Release);
    }

    fn submit(&self, read: ReadJob) -> bool {
        self.wanted.store(read.request(), Ordering::Release);
        self.jobs
            .as_ref()
            .is_some_and(|jobs| jobs.send(read).is_ok())
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.cancel();
        self.jobs.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Loading,
    Playing { total_frames: u64, streaming: bool },
}

#[derive(Clone, Copy)]
struct StartNotice {
    text: &'static str,
    shown_at: Option<f64>,
}

enum Source {
    Asset(Asset),
    File(PathBuf),
    Preset(String),
}

impl Source {
    fn label(&self) -> String {
        match self {
            Self::Asset(asset) => asset_name(&asset.rel_path),
            Self::File(path) => asset_name(&path.file_name().unwrap_or_default().to_string_lossy()),
            Self::Preset(name) => name.clone(),
        }
    }
}

struct Current {
    request: u64,
    source: Source,
    generation: Generation,
    output: PreviewOutput,
    phase: Phase,
    loading_notice_at: Option<Instant>,
}

pub(super) struct Preview {
    wake: Arc<dyn Fn() + Send + Sync>,
    poll: Option<PreviewPoll>,
    load: Option<PreviewLoad>,
    budget: u64,
    ledger: Ledger,
    reader: Option<Reader>,
    last: u64,
    current: Option<Current>,
    reading: Option<u64>,
    queued: Option<ReadJob>,
    rendering_preset: bool,
    volume: PreviewVolume,
    started: Option<StartNotice>,
}

impl Preview {
    pub(super) fn new(
        wake: Arc<dyn Fn() + Send + Sync>,
        load: Option<PreviewLoad>,
        budget: u64,
        poll: Option<PreviewPoll>,
    ) -> Self {
        Self {
            wake,
            poll,
            load,
            budget,
            ledger: Ledger::default(),
            reader: None,
            last: 0,
            current: None,
            reading: None,
            rendering_preset: false,
            queued: None,
            volume: PreviewVolume::default(),
            started: None,
        }
    }

    fn fresh(&mut self) -> u64 {
        self.last += 1;
        self.last
    }

    fn defers(&self) -> bool {
        self.reading.is_some()
            && (self.rendering_preset || self.reader.as_ref().is_some_and(|reader| reader.custom))
    }

    fn abandon_reader(&mut self) {
        if let Some(mut reader) = self.reader.take() {
            reader.cancel();
            drop(reader.thread.take());
        }
        self.reading = None;
    }

    fn submit(&mut self, read: ReadJob) -> Result<(), String> {
        if self.reading.is_some() && !self.defers() {
            self.abandon_reader();
        }
        if self.reader.is_none() {
            let reader = Reader::start(
                self.load.take(),
                self.budget,
                self.ledger.clone(),
                self.poll.clone(),
                Arc::clone(&self.wake),
            )
            .map_err(|_| READER_STOPPED.to_owned())?;
            self.reader = Some(reader);
        }
        self.rendering_preset = matches!(read, ReadJob::Preset { .. });
        let request = read.request();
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

    fn cancel_read(&mut self) {
        self.queued = None;
        if let Some(reader) = &self.reader {
            reader.cancel();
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
        let gain = self.effective_preview_gain();
        if let Some(port) = self.audio.port() {
            port.set_preview_gain(gain);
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
        let Phase::Playing { total_frames, .. } = current.phase else {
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
        let Source::Asset(asset) = &current.source else {
            return None;
        };
        let state = match current.phase {
            Phase::Loading => PreviewState::Loading,
            Phase::Playing { .. } => PreviewState::Playing,
        };
        Some((asset.id, state))
    }

    pub fn preview_file_path(&self) -> Option<(&Path, PreviewState)> {
        let current = self.preview.current.as_ref()?;
        let Source::File(path) = &current.source else {
            return None;
        };
        let state = match current.phase {
            Phase::Loading => PreviewState::Loading,
            Phase::Playing { .. } => PreviewState::Playing,
        };
        Some((path, state))
    }

    /// Reads an external audio file via the isolated CueBus preview output without adding it to project assets.
    pub fn preview_file(&mut self, path: &Path) -> Applied {
        if !self.is_open() {
            return refused();
        }
        self.enter_cue_audition_isolation();
        self.publish_preview_gain();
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
        self.preview.cancel_read();
        self.preview.current = Some(Current {
            request,
            source: Source::File(path.to_path_buf()),
            generation: self.lifecycle.generation(),
            output,
            phase: Phase::Loading,
            loading_notice_at: Some(Instant::now() + LOADING_NOTICE_DELAY),
        });
        if let Err(text) = self.queue_preview(ReadJob::File {
            request,
            path: path.to_owned(),
            rate: output.rate,
        }) {
            self.warn(text);
        }
        Applied::default()
    }

    /// Reads the project audio `asset` in the background and plays it next to the project; the project and its history stay untouched.
    pub fn preview_asset(&mut self, asset: AssetId) -> Applied {
        if !self.is_open() {
            return refused();
        }
        self.enter_cue_audition_isolation();
        self.publish_preview_gain();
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
        let disk = self.preview.load.is_none()
            && self
                .preview
                .reader
                .as_ref()
                .is_none_or(|reader| !reader.custom);
        let loading_notice_at = (disk && needed_bytes(&record, output.rate) > self.preview.budget)
            .then(|| Instant::now() + LOADING_NOTICE_DELAY);
        self.preview.cancel_read();
        self.preview.current = Some(Current {
            request,
            source: Source::Asset(record),
            generation: self.lifecycle.generation(),
            output,
            phase: Phase::Loading,
            loading_notice_at,
        });
        if let Err(text) = self.queue_preview(ReadJob::Audio(read)) {
            self.warn(text);
        }
        Applied::default()
    }

    fn queue_preview(&mut self, job: ReadJob) -> Result<(), String> {
        if self.preview.defers() {
            self.preview.queued = Some(job);
        } else if let Err(text) = self.preview.submit(job) {
            self.preview.current = None;
            return Err(text);
        }
        Ok(())
    }

    /// Starts an isolated phrase through the same cancellable, bounded Cue reader as WAVs.
    pub(crate) fn preview_synth_preset(&mut self, name: &str) -> Result<u64, String> {
        if !self.is_open()
            || super::catalog::factory_preset_params("purloom.basic-synth", name).is_none()
        {
            return Err("找不到可试听的合成器预设。".to_owned());
        }
        self.enter_cue_audition_isolation();
        self.publish_preview_gain();
        let output = self.audio.port().ok_or(NO_AUDIO)?.preview_output()?;
        let needed = super::preset_preview::frame_count(output.rate)?.saturating_mul(8);
        if needed > self.preview.budget {
            return Err("预设试听需要更多缓冲空间。".to_owned());
        }
        let request = self.preview.fresh();
        self.preview.started = None;
        if let Some(port) = self.audio.port() {
            port.preview_stop(request);
        }
        self.preview.cancel_read();
        self.preview.current = Some(Current {
            request,
            source: Source::Preset(name.to_owned()),
            generation: self.lifecycle.generation(),
            output,
            phase: Phase::Loading,
            loading_notice_at: Some(Instant::now() + LOADING_NOTICE_DELAY),
        });
        self.queue_preview(ReadJob::Preset {
            request,
            name: name.to_owned(),
            rate: output.rate,
        })?;
        Ok(request)
    }

    pub fn preview_preset_name(&self) -> Option<&str> {
        match &self.preview.current.as_ref()?.source {
            Source::Preset(name) => Some(name),
            _ => None,
        }
    }

    /// Ends the preview, also while its file is still loading; the project's own playback is not touched.
    pub fn stop_preview(&mut self) {
        let had = self.preview.current.take().is_some();
        self.preview.cancel_read();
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
        if let Some(current) = self.preview.current.as_mut() {
            if current
                .loading_notice_at
                .take_if(|at| Instant::now() >= *at)
                .is_some()
            {
                let name = current.source.label();
                self.events.push(StudioEvent::Notice {
                    kind: NoticeKind::Info,
                    text: format!("Loading \"{name}\"…"),
                });
            }
        }
    }

    pub(super) fn check_preview(&mut self) {
        if let Some((request, streaming)) = self.audit_preview() {
            self.finish_preview(request, streaming);
        }
    }

    fn current_preview_source_valid(&mut self, check_file: bool) -> bool {
        let Some(current) = self.preview.current.as_ref() else {
            return false;
        };
        if !self.is_open() || self.lifecycle.generation() != current.generation {
            return false;
        }
        match &current.source {
            Source::Asset(asset) => self.project.assets().get(&asset.id) == Some(asset),
            Source::File(path) => {
                if !check_file || path.symlink_metadata().is_ok_and(|meta| meta.is_file()) {
                    return true;
                }
                let name = current.source.label();
                self.warn(format!("无法试听「{name}」：文件已移走或无法访问。"));
                false
            }
            Source::Preset(_) => true,
        }
    }

    fn audit_preview(&mut self) -> Option<(u64, bool)> {
        let current = self.preview.current.as_ref()?;
        let (request, output, phase) = (current.request, current.output, current.phase);
        // Validate the path at delivery and on the streaming worker, not on each UI poll.
        if !self.current_preview_source_valid(false) {
            self.stop_preview();
            return None;
        }
        let port = self.audio.port();
        let same_output = port.is_some_and(|port| port.preview_output() == Ok(output));
        if !same_output {
            self.stop_preview();
            if phase == Phase::Loading {
                self.warn(DEVICE_CHANGED.to_owned());
            }
        } else if let Phase::Playing { streaming, .. } = phase {
            match self.audio.port().map(|port| port.preview_phase(request)) {
                Some(PreviewPhase::Ended) => return Some((request, streaming)),
                Some(PreviewPhase::Gone) => self.stop_preview(),
                _ => {}
            }
        }
        None
    }

    fn finish_preview(&mut self, request: u64, streaming: bool) {
        let starved = streaming
            && self
                .audio
                .port()
                .is_some_and(|port| port.preview_ran_dry(request));
        if starved {
            self.stop_preview();
            self.warn(STREAM_SLOW.to_owned());
        } else if !streaming || self.preview.reading != Some(request) {
            self.preview.current = None;
        }
    }

    pub(super) fn previewing(&self) -> bool {
        self.preview.current.is_some()
    }

    fn land_preview(&mut self, done: Done) {
        let Done { request, update } = done;
        let finished = matches!(&update, Update::Finished(_));
        if self.preview_request() == Some(request) {
            match update {
                Update::Ready(input) => {
                    self.pull_once();
                    self.deliver_preview(request, input);
                }
                Update::Finished(Err(text)) => {
                    self.pull_once();
                    self.audit_preview();
                    if self.preview_request() == Some(request) {
                        self.stop_preview();
                        self.warn(text);
                    }
                }
                Update::Finished(Ok(())) => {}
            }
        }
        if finished && self.preview.reading == Some(request) {
            self.preview.reading = None;
            if let Some(read) = self.preview.queued.take() {
                if let Err(text) = self.preview.submit(read) {
                    self.preview.current = None;
                    self.warn(text);
                }
            }
        }
    }

    fn deliver_preview(&mut self, request: u64, input: Input) {
        let Some(current) = self
            .preview
            .current
            .as_ref()
            .filter(|current| current.request == request)
        else {
            return;
        };
        let output = current.output;
        if !self.current_preview_source_valid(true) {
            self.stop_preview();
            return;
        }
        let total_frames = input.total_frames();
        let streaming = matches!(&input, Input::Stream(_));
        let sent = match self.audio.port() {
            Some(port) => match port.preview_output() {
                Ok(now) if now == output => match input {
                    Input::Whole(pcm) => port.preview_start(request, output, pcm),
                    Input::Stream(stream) => port.preview_start_stream(request, output, stream),
                },
                Ok(_) => Err(DEVICE_CHANGED.to_owned()),
                Err(text) => Err(text),
            },
            None => Err(NO_AUDIO.to_owned()),
        };
        match sent {
            Ok(()) => {
                if let Some(current) = self.preview.current.as_mut() {
                    current.phase = Phase::Playing {
                        total_frames,
                        streaming,
                    };
                    current.loading_notice_at = None;
                }
                self.preview.started = self.preview.volume.notice().map(|text| StartNotice {
                    text,
                    shown_at: None,
                });
            }
            Err(text) => {
                self.stop_preview();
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

    fn held(ledger: &Ledger, pcm: &Arc<Pcm>) {
        let bytes = pcm.samples.len() as u64 * 4;
        let reservation = ledger
            .admit(bytes, u64::MAX, Duration::ZERO, &|| false)
            .unwrap();
        ledger.record(pcm, reservation);
    }

    fn fits(ledger: &Ledger, needed: u64, budget: u64) -> Result<(), AssetFailure> {
        ledger
            .admit(needed, budget, Duration::ZERO, &|| false)
            .map(drop)
    }

    #[test]
    fn a_decode_that_would_pass_the_total_is_refused_until_the_live_audio_is_gone() {
        let ledger = Ledger::default();
        let live = pcm_of(400);
        held(&ledger, &live);
        assert_eq!(fits(&ledger, 600, 1_000), Ok(()));
        let refused = AssetFailure::TooLarge {
            needed: 601,
            budget: 1_000,
        };
        assert_eq!(fits(&ledger, 601, 1_000), Err(refused));
        drop(live);
        assert_eq!(fits(&ledger, 601, 1_000), Ok(()));
        assert!(ledger.guard().live.is_empty());
    }

    #[test]
    fn a_decode_larger_than_the_whole_budget_is_refused_without_waiting() {
        let ledger = Ledger::default();
        let refused = AssetFailure::TooLarge {
            needed: 1_001,
            budget: 1_000,
        };
        assert_eq!(
            ledger
                .admit(1_001, 1_000, Duration::from_secs(60), &|| false)
                .map(drop),
            Err(refused)
        );
    }

    #[test]
    fn a_decode_waits_for_audio_that_is_being_reclaimed() {
        let ledger = Ledger::default();
        let live = pcm_of(800);
        held(&ledger, &live);
        let reclaimer = thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            drop(live);
        });
        assert_eq!(
            ledger
                .admit(500, 1_000, Duration::from_secs(20), &|| false)
                .map(drop),
            Ok(())
        );
        reclaimer.join().unwrap();
    }

    #[test]
    fn a_reader_started_later_counts_the_live_audio_of_the_one_it_replaced() {
        let first = Ledger::default();
        let second = first.clone();
        let live = pcm_of(800);
        held(&first, &live);
        let refused = AssetFailure::TooLarge {
            needed: 500,
            budget: 1_000,
        };
        assert_eq!(fits(&second, 500, 1_000), Err(refused));
        drop(live);
        assert_eq!(fits(&second, 500, 1_000), Ok(()));
    }

    #[test]
    fn a_reader_started_later_counts_the_decode_of_the_one_it_replaced_until_that_read_returns() {
        let first = Ledger::default();
        let second = first.clone();
        let stuck = first.admit(800, 1_000, Duration::ZERO, &|| false).unwrap();
        let refused = AssetFailure::TooLarge {
            needed: 500,
            budget: 1_000,
        };
        assert_eq!(fits(&second, 500, 1_000), Err(refused));
        drop(stuck);
        assert_eq!(fits(&second, 500, 1_000), Ok(()));
        assert_eq!(second.guard().reserved, 0);
    }

    #[test]
    fn a_registered_decode_counts_once_and_keeps_counting_while_its_audio_lives() {
        let ledger = Ledger::default();
        let reservation = ledger.admit(400, 1_000, Duration::ZERO, &|| false).unwrap();
        let refused = AssetFailure::TooLarge {
            needed: 601,
            budget: 1_000,
        };
        assert_eq!(fits(&ledger, 601, 1_000), Err(refused.clone()));
        let live = pcm_of(400);
        ledger.record(&live, reservation);
        assert_eq!(ledger.guard().reserved, 0);
        assert_eq!(fits(&ledger, 600, 1_000), Ok(()));
        assert_eq!(fits(&ledger, 601, 1_000), Err(refused));
        drop(live);
        assert_eq!(fits(&ledger, 1_000, 1_000), Ok(()));
    }

    #[test]
    fn a_read_that_fails_gives_its_reservation_back() {
        let ledger = Ledger::default();
        let mut reader = DiskReader::new(PREVIEW_BUDGET_BYTES, ledger.clone());
        reader.wait = Duration::ZERO;
        let text = reader
            .load(&read_of(mono_record(1_000)), || false, |_| unreachable!())
            .unwrap_err();
        assert!(text.contains("is missing"), "{text}");
        assert_eq!(ledger.guard().reserved, 0);
    }

    #[test]
    fn a_file_over_the_budget_is_still_checked_on_disk() {
        let mut reader = DiskReader::new(PREVIEW_BUDGET_BYTES, Ledger::default());
        reader.wait = Duration::ZERO;
        let text = reader
            .load(
                &read_of(mono_record(100_000_000)),
                || false,
                |_| unreachable!(),
            )
            .unwrap_err();
        assert_eq!(
            text,
            "Cannot preview long.wav: the audio file is missing. Import it again to hear it."
        );
    }

    #[test]
    fn a_sounding_preview_counts_against_the_total_until_its_audio_is_dropped() {
        let mut reader = DiskReader::new(PREVIEW_BUDGET_BYTES, Ledger::default());
        reader.wait = Duration::ZERO;
        let live = pcm_of(40 << 20);
        held(&reader.ledger, &live);
        let thirty_mib_of_frames = (30 << 20) / 4;
        let read = read_of(mono_record(thirty_mib_of_frames));
        let text = reader
            .load(&read, || false, |_| unreachable!())
            .unwrap_err();
        assert!(text.contains("too large"), "{text}");
        drop(live);
        let text = reader
            .load(&read, || false, |_| unreachable!())
            .unwrap_err();
        assert!(text.contains("is missing"), "{text}");
    }
}
