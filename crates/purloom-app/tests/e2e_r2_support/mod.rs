#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::Command as Process;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use purloom_app::studio::{
    InputFactory, PlaybackFactory, Polled, RecordingActivity, Services, Studio, StudioEvent,
};
use purloom_app::{
    Applied, Backend, BackendError, Content, DeviceListing, DeviceReport, DeviceSelector, Dialog,
    EventSink, InputBackend, LiveConfig, LivePlayback, PlaybackPort, PlaybackState, PlaybackStatus,
    RunningStream, Workbench,
};
use purloom_audio_io::{encode_wav, Dither, OutputFormat, WavReader, WavSpec};
use purloom_core::{AssetId, ClipId, Command, Project, Tick, TrackId};
use purloom_engine::{
    BufferCaps, CapRange, CaptureInput, Choice, Clock, DeviceCaps, DeviceFormat, ManualClock, Pump,
    Telemetry,
};
use purloom_gfx::{rasterize, Point, Rect, Scene};
use purloom_ui::{Event, Key, Modifiers, TextSystem, Ui};

pub const WATCHDOG: Duration = Duration::from_secs(90);
pub const MS: u64 = 1_000_000;
pub const WINDOW_SIZE: (u32, u32) = (1_280, 720);

static TEMP_SERIAL: AtomicU64 = AtomicU64::new(0);

pub struct TempDir {
    path: PathBuf,
}

impl TempDir {
    pub fn new(tag: &str) -> Self {
        let serial = TEMP_SERIAL.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "purloom-e2e-r2-{}-{tag}-{serial}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self { path: dir }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn join(&self, rel: impl AsRef<Path>) -> PathBuf {
        self.path.join(rel)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

pub struct CliResult {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

pub fn run_purloom_cli(args: &[&OsStr], clean_display: bool) -> CliResult {
    let mut cmd = Process::new(env!("CARGO_BIN_EXE_purloom"));
    cmd.args(args);
    if clean_display {
        cmd.env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("WAYLAND_SOCKET");
    }
    let out = cmd.output().expect("execute purloom CLI");
    CliResult {
        code: out.status.code(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

pub fn run_purloom_str(args: &[&str], clean_display: bool) -> CliResult {
    let os_args: Vec<OsString> = args.iter().map(OsString::from).collect();
    let refs: Vec<&OsStr> = os_args.iter().map(OsString::as_os_str).collect();
    run_purloom_cli(&refs, clean_display)
}

pub fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace repo root")
        .to_path_buf()
}

pub fn mirror_root() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("PURLOOM_MIRROR_ROOT") {
        let p = PathBuf::from(explicit);
        if p.is_dir() {
            return Some(p);
        }
    }
    let parent = repo_root().parent()?.to_path_buf();
    if parent.join("START-HERE.md").is_file() && parent.join("decisions.md").is_file() {
        Some(parent)
    } else {
        None
    }
}

pub fn walk_files(root: &Path) -> Vec<PathBuf> {
    fn visit(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            if name == ".git" || name == "target" {
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_dir() {
                visit(&path, out);
            } else {
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    visit(root, &mut out);
    out.sort();
    out
}

pub fn sha256_file_hex(path: &Path) -> Result<String, String> {
    if let Ok(out) = Process::new("sha256sum").arg(path).output() {
        if out.status.success() {
            let line = String::from_utf8_lossy(&out.stdout);
            if let Some(hex) = line.split_whitespace().next() {
                return Ok(hex.trim_start_matches('\\').to_ascii_lowercase());
            }
        }
    }
    if let Ok(out) = Process::new("shasum")
        .args(["-a", "256"])
        .arg(path)
        .output()
    {
        if out.status.success() {
            let line = String::from_utf8_lossy(&out.stdout);
            if let Some(hex) = line.split_whitespace().next() {
                return Ok(hex.trim_start_matches('\\').to_ascii_lowercase());
            }
        }
    }
    if let Ok(out) = Process::new("python3")
        .args([
            "-c",
            "import hashlib,sys; print(hashlib.sha256(open(sys.argv[1],'rb').read()).hexdigest())",
        ])
        .arg(path)
        .output()
    {
        if out.status.success() {
            return Ok(String::from_utf8_lossy(&out.stdout)
                .trim()
                .to_ascii_lowercase());
        }
    }
    #[cfg(windows)]
    if let Ok(out) = Process::new("certutil")
        .arg("-hashfile")
        .arg(path)
        .arg("SHA256")
        .output()
    {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            for line in text.lines() {
                let candidate = line.trim();
                if candidate.len() == 64 && candidate.chars().all(|c| c.is_ascii_hexdigit()) {
                    return Ok(candidate.to_ascii_lowercase());
                }
            }
        }
    }
    Err(format!("unable to compute sha256 for {}", path.display()))
}

pub fn encode_tone_wav(
    frames: usize,
    channels: u16,
    rate: u32,
    format: OutputFormat,
    freq_hz: f32,
    amp: f32,
) -> Vec<u8> {
    let mut samples = Vec::with_capacity(frames * usize::from(channels));
    for frame in 0..frames {
        let t = frame as f32 / rate as f32;
        let v = (std::f32::consts::TAU * freq_hz * t).sin() * amp;
        for _ in 0..channels {
            samples.push(v);
        }
    }
    encode_wav(&samples, channels, rate, format, Dither::None).unwrap()
}

pub fn read_wav_f32(path: &Path) -> (WavSpec, Vec<f32>) {
    let bytes = fs::read(path).expect("read wav file");
    read_wav_bytes_f32(&bytes)
}

pub fn read_wav_bytes_f32(bytes: &[u8]) -> (WavSpec, Vec<f32>) {
    let mut reader = WavReader::new(Cursor::new(bytes)).expect("valid wav");
    let spec = reader.spec();
    let ch = usize::from(spec.channels);
    let mut out = Vec::new();
    let mut block = vec![0.0_f32; 4096 * ch];
    loop {
        let frames = reader.read_frames(&mut block).expect("read wav frames");
        if frames == 0 {
            return (spec, out);
        }
        out.extend_from_slice(&block[..frames * ch]);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

struct SimOutState {
    rate: u32,
    pump: Option<Pump>,
    telemetries: Vec<Arc<Telemetry>>,
    sink: Option<EventSink>,
}

#[derive(Clone)]
pub struct SimOut {
    state: Arc<Mutex<SimOutState>>,
    clock: Arc<ManualClock>,
    released: Arc<AtomicBool>,
}

impl SimOut {
    pub fn new(clock: Arc<ManualClock>, rate: u32) -> Self {
        Self {
            state: Arc::new(Mutex::new(SimOutState {
                rate,
                pump: None,
                telemetries: Vec::new(),
                sink: None,
            })),
            clock,
            released: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn backend(&self) -> Box<dyn Backend> {
        Box::new(SimOutBackend(self.clone()))
    }

    pub fn render(&self, frames: usize) -> Vec<f32> {
        let mut guard = lock(&self.state);
        let pump = guard.pump.as_mut().expect("active pump");
        let mut out = vec![0.0_f32; frames * 2];
        pump.render(&mut out);
        out
    }

    pub fn telemetry(&self) -> Arc<Telemetry> {
        lock(&self.state)
            .telemetries
            .last()
            .cloned()
            .expect("telemetry")
    }
}

struct SimOutBackend(SimOut);

struct SimStream {
    released: Arc<AtomicBool>,
}

impl RunningStream for SimStream {
    fn released(&self) -> bool {
        self.released.load(Ordering::Acquire)
    }
}

impl Backend for SimOutBackend {
    fn probe(&mut self, _selector: &DeviceSelector) -> Result<DeviceCaps, BackendError> {
        let rate = lock(&self.0.state).rate;
        Ok(DeviceCaps {
            default_rate: Some(rate),
            ranges: vec![CapRange {
                channels: 2,
                rate_min: rate,
                rate_max: rate,
                format: Some(DeviceFormat::F32),
                buffer: BufferCaps::Range { min: 64, max: 4096 },
            }],
        })
    }

    fn open(
        &mut self,
        _selector: &DeviceSelector,
        _choice: &Choice,
        pump: Pump,
        events: EventSink,
    ) -> Result<Box<dyn RunningStream>, BackendError> {
        let mut guard = lock(&self.0.state);
        guard.telemetries.push(pump.telemetry());
        guard.pump = Some(pump);
        guard.sink = Some(events);
        self.0.released.store(false, Ordering::Release);
        Ok(Box::new(SimStream {
            released: Arc::clone(&self.0.released),
        }))
    }
}

#[derive(Clone)]
pub struct SimPlaybackPort {
    pub live: Rc<RefCell<LivePlayback>>,
    pub out: SimOut,
    pub clock: Arc<ManualClock>,
}

impl SimPlaybackPort {
    pub fn factory(rate: u32, holder: Rc<RefCell<Option<SimPlaybackPort>>>) -> PlaybackFactory {
        Box::new(move |folder: &Path, project: &Project| {
            let clock = Arc::new(ManualClock::new(0));
            let out = SimOut::new(Arc::clone(&clock), rate);
            let backend_out = out.clone();
            let clock_trait: Arc<dyn Clock> = Arc::clone(&clock) as Arc<dyn Clock>;
            let config = LiveConfig::new(
                Box::new(move || Ok(backend_out.backend())),
                clock_trait,
                folder.to_path_buf(),
            );
            let live = Rc::new(RefCell::new(LivePlayback::start(config, project)));
            let handle = SimPlaybackPort { live, out, clock };
            *holder.borrow_mut() = Some(handle.clone());
            Box::new(PortAdapter(handle))
        })
    }

    pub fn advance(&self, ns: u64) {
        self.clock.advance(ns);
    }

    pub fn now_ns(&self) -> u64 {
        self.live
            .borrow()
            .recording_clock()
            .map_or(0, |clock| clock.now_ns)
    }

    pub fn render(&self, frames: usize) -> Vec<f32> {
        self.out.render(frames)
    }
}

struct PortAdapter(SimPlaybackPort);

impl PlaybackPort for PortAdapter {
    fn play_from(&mut self, tick: Tick) {
        self.0.live.borrow_mut().play_from(tick);
    }

    fn stop(&mut self) -> Tick {
        self.0.live.borrow_mut().stop()
    }

    fn seek(&mut self, tick: Tick) {
        self.0.live.borrow_mut().seek(tick);
    }

    fn set_loop(&mut self, range: Option<purloom_core::LoopRange>) {
        self.0.live.borrow_mut().set_loop(range);
    }

    fn project_changed(&mut self, project: &Project, changes: &purloom_core::ChangeSet) {
        self.0.live.borrow_mut().project_changed(project, changes);
    }

    fn poll(&mut self) {
        self.0.live.borrow_mut().poll();
    }

    fn status(&mut self) -> PlaybackStatus {
        self.0.live.borrow_mut().status()
    }

    fn take_peaks(&mut self) -> [f32; 2] {
        self.0.live.borrow_mut().take_peaks()
    }

    fn recording_clock(&self) -> Option<purloom_app::PlaybackClock> {
        self.0.live.borrow().recording_clock()
    }

    fn track_peaks(&self) -> Vec<(TrackId, [f32; 2])> {
        self.0.live.borrow().track_peaks()
    }

    fn launcher(
        &mut self,
        action: purloom_app::LauncherAction,
        timing: purloom_app::LaunchTiming,
    ) -> Result<(), String> {
        self.0.live.borrow_mut().launcher(action, timing)
    }

    fn launch_from(
        &mut self,
        action: purloom_app::LauncherAction,
        tick: Tick,
    ) -> Result<(), String> {
        self.0.live.borrow_mut().launch_from(action, tick)
    }

    fn launcher_state(&self, track: TrackId) -> purloom_app::LauncherState {
        self.0.live.borrow().launcher_state(track)
    }

    fn restart(&mut self) {
        self.0.live.borrow_mut().restart();
    }

    fn restart_pending(&self) -> bool {
        self.0.live.borrow().restart_pending()
    }

    fn arm_midi(&mut self, track: Option<TrackId>) {
        self.0.live.borrow_mut().arm_midi(track);
    }

    fn midi_routing(&self) -> purloom_app::MidiRouting {
        self.0.live.borrow().midi_routing()
    }

    fn preview_output(&mut self) -> Result<purloom_app::PreviewOutput, String> {
        self.0.live.borrow_mut().preview_output()
    }

    fn preview_start(
        &mut self,
        request: u64,
        output: purloom_app::PreviewOutput,
        pcm: Arc<purloom_audio_io::Pcm>,
    ) -> Result<(), String> {
        self.0.live.borrow_mut().preview_start(request, output, pcm)
    }

    fn preview_start_stream(
        &mut self,
        request: u64,
        output: purloom_app::PreviewOutput,
        stream: purloom_engine::PreviewStream,
    ) -> Result<(), String> {
        self.0
            .live
            .borrow_mut()
            .preview_start_stream(request, output, stream)
    }

    fn preview_stop(&mut self, request: u64) {
        self.0.live.borrow_mut().preview_stop(request);
    }

    fn preview_phase(&mut self, request: u64) -> purloom_app::PreviewPhase {
        self.0.live.borrow_mut().preview_phase(request)
    }

    fn preview_ran_dry(&self, request: u64) -> bool {
        self.0.live.borrow().preview_ran_dry(request)
    }

    fn set_preview_gain(&mut self, linear: f32) {
        self.0.live.borrow_mut().set_preview_gain(linear);
    }

    fn preview_played_frames(
        &self,
        request: u64,
        output: purloom_app::PreviewOutput,
    ) -> Option<u64> {
        self.0.live.borrow().preview_played_frames(request, output)
    }
}

pub const SIM_INPUT_ID: &str = "sim:e2e-in";

struct SimInputState {
    rate: u32,
    capture: Option<(CaptureInput, EventSink)>,
    released: Arc<AtomicBool>,
}

#[derive(Clone)]
pub struct SimInputRig {
    state: Arc<Mutex<SimInputState>>,
}

impl SimInputRig {
    pub fn new(rate: u32) -> Self {
        Self {
            state: Arc::new(Mutex::new(SimInputState {
                rate,
                capture: None,
                released: Arc::new(AtomicBool::new(false)),
            })),
        }
    }

    pub fn factory(&self) -> InputFactory {
        let rig = self.clone();
        Box::new(move || Ok(Box::new(rig.clone())))
    }

    pub fn push_tone(&self, frames: usize, freq_hz: f32) {
        self.push_tone_at(0, frames, freq_hz);
    }

    pub fn push_tone_at(&self, time_ns: u64, frames: usize, freq_hz: f32) {
        let mut guard = lock(&self.state);
        let rate = guard.rate;
        let Some((capture, _)) = guard.capture.as_mut() else {
            return;
        };
        let mut samples = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let v = if freq_hz == 0.0 {
                0.0
            } else {
                (std::f32::consts::TAU * freq_hz * i as f32 / rate as f32).sin() * 0.25
            };
            samples.push(v);
            samples.push(v);
        }
        capture.push(time_ns, &samples, |s| s);
    }
}

impl InputBackend for SimInputRig {
    fn devices(&mut self) -> DeviceListing {
        let rate = lock(&self.state).rate;
        DeviceListing::Devices(vec![DeviceReport {
            id: SIM_INPUT_ID.to_owned(),
            description: "Simulated E2E Input".to_owned(),
            is_default: true,
            default_config: None,
            caps: Ok(DeviceCaps {
                default_rate: Some(rate),
                ranges: vec![CapRange {
                    channels: 2,
                    rate_min: rate,
                    rate_max: rate,
                    format: Some(DeviceFormat::F32),
                    buffer: BufferCaps::Range { min: 64, max: 4096 },
                }],
            }),
        }])
    }

    fn probe_input(&mut self, device_id: &str) -> Result<DeviceCaps, BackendError> {
        if device_id != SIM_INPUT_ID {
            return Err(BackendError::DeviceMissing);
        }
        let rate = lock(&self.state).rate;
        Ok(DeviceCaps {
            default_rate: Some(rate),
            ranges: vec![CapRange {
                channels: 2,
                rate_min: rate,
                rate_max: rate,
                format: Some(DeviceFormat::F32),
                buffer: BufferCaps::Range { min: 64, max: 4096 },
            }],
        })
    }

    fn open_input(
        &mut self,
        device_id: &str,
        _choice: &Choice,
        input: CaptureInput,
        events: EventSink,
    ) -> Result<Box<dyn RunningStream>, BackendError> {
        if device_id != SIM_INPUT_ID {
            return Err(BackendError::DeviceMissing);
        }
        let mut guard = lock(&self.state);
        guard.released.store(false, Ordering::Release);
        guard.capture = Some((input, events));
        Ok(Box::new(SimStream {
            released: Arc::clone(&guard.released),
        }))
    }
}

pub struct HeadlessStudio {
    pub studio: Studio,
    pub temp: TempDir,
    pub playback: Rc<RefCell<Option<SimPlaybackPort>>>,
    pub input: SimInputRig,
    pub wakes: Arc<AtomicUsize>,
    pub now: f64,
}

impl HeadlessStudio {
    pub fn new(tag: &str, rate: u32) -> Self {
        let temp = TempDir::new(tag);
        let playback = Rc::new(RefCell::new(None));
        let input = SimInputRig::new(rate);
        let wakes = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&wakes);
        let mut services = Services::headless();
        services.wake = Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        });
        services.playback = Some(SimPlaybackPort::factory(rate, Rc::clone(&playback)));
        services.input = Some(input.factory());
        let studio = Studio::empty(services);
        Self {
            studio,
            temp,
            playback,
            input,
            wakes,
            now: 0.0,
        }
    }

    pub fn poll(&mut self) -> Polled {
        self.now += 0.125;
        self.studio.poll(self.now)
    }

    pub fn until(&mut self, what: &str, done: impl Fn(&Studio) -> bool) {
        let deadline = Instant::now() + WATCHDOG;
        loop {
            self.poll();
            if done(&self.studio) {
                return;
            }
            assert!(Instant::now() < deadline, "HeadlessStudio stalled: {what}");
            thread::yield_now();
        }
    }

    pub fn idle(&mut self) {
        self.until("workers idle", |s| {
            let jobs = s.jobs();
            !jobs.saving && !jobs.opening && jobs.importing == 0 && s.pending_waveforms() == 0
        });
    }

    pub fn port(&self) -> SimPlaybackPort {
        self.playback
            .borrow()
            .clone()
            .expect("playback port initialized")
    }

    pub fn settle_audio(&mut self) {
        let port = self.port();
        port.advance(60 * MS);
        self.until("audio running", |s| {
            s.audio()
                .is_some_and(|a| a.state == PlaybackState::Running && !a.compiling)
        });
        port.render(512);
        self.until("audio compiled", |s| {
            s.audio().is_some_and(|a| !a.compiling)
        });
    }

    pub fn events(&mut self) -> Vec<StudioEvent> {
        self.studio.take_events()
    }

    pub fn wait_recording_idle(&mut self) {
        self.until("recording idle", |s| {
            s.recording_activity() == RecordingActivity::Idle
        });
    }

    pub fn commit(&mut self, cmd: Command) -> Applied {
        let applied = self.studio.commit(cmd);
        assert!(applied.changed && applied.message.is_none(), "{applied:?}");
        applied
    }
}

pub fn primary_mod() -> Modifiers {
    Modifiers {
        control: !cfg!(target_os = "macos"),
        meta: cfg!(target_os = "macos"),
        ..Modifiers::default()
    }
}

pub struct HeadlessWindow {
    pub content: Content,
    pub ui: Ui,
    pub temp: TempDir,
    pub playback: Rc<RefCell<Option<SimPlaybackPort>>>,
    pub input: SimInputRig,
    pub now: f64,
    pub scale: f32,
}

impl HeadlessWindow {
    pub fn new(tag: &str, rate: u32) -> Self {
        let temp = TempDir::new(tag);
        let playback = Rc::new(RefCell::new(None));
        let input = SimInputRig::new(rate);
        let mut services = Services::headless();
        services.playback = Some(SimPlaybackPort::factory(rate, Rc::clone(&playback)));
        services.input = Some(input.factory());
        let mut wb = Workbench::blank(services);
        wb.set_start_directory(temp.path().to_path_buf());
        let mut win = Self {
            content: Content::Workbench(Box::new(wb)),
            ui: Ui::new(TextSystem::bundled()),
            temp,
            playback,
            input,
            now: 0.0,
            scale: 1.0,
        };
        win.frame(&[]);
        win
    }

    pub fn wb(&mut self) -> &mut Workbench {
        match &mut self.content {
            Content::Workbench(wb) => wb,
            Content::DeviceChain(_) => panic!("expected Workbench"),
        }
    }

    pub fn frame_scene(&mut self, size: (u32, u32), scale: f32, events: &[Event]) -> Scene {
        self.now += 1.0 / 60.0;
        self.content
            .frame(&mut self.ui, size, scale, self.now, events)
    }

    pub fn frame(&mut self, events: &[Event]) -> Scene {
        self.frame_scene(WINDOW_SIZE, self.scale, events)
    }

    pub fn picture_png(&mut self, size: (u32, u32), scale: f32) -> Vec<u8> {
        let scene = self.frame_scene(size, scale, &[]);
        rasterize(&scene).unwrap().encode_png().unwrap()
    }

    pub fn poll(&mut self) -> Polled {
        self.now += 0.05;
        self.content.poll(self.now)
    }

    pub fn settle(&mut self) {
        let deadline = Instant::now() + WATCHDOG;
        loop {
            self.poll();
            self.frame(&[]);
            let wb = self.wb();
            let jobs = wb.studio().jobs();
            let idle = !jobs.saving
                && !jobs.opening
                && jobs.importing == 0
                && jobs.suite_files == 0
                && jobs.export.is_none()
                && wb.pending_waveforms() == 0;
            if idle {
                return;
            }
            assert!(Instant::now() < deadline, "HeadlessWindow never settled");
            thread::yield_now();
        }
    }

    pub fn settle_audio(&mut self) {
        let port = self
            .playback
            .borrow()
            .clone()
            .expect("playback port initialized");
        port.advance(60 * MS);
        let deadline = Instant::now() + WATCHDOG;
        loop {
            self.poll();
            self.frame(&[]);
            if self
                .wb()
                .studio()
                .audio()
                .is_some_and(|a| !a.compiling && a.rate.is_some())
            {
                break;
            }
            assert!(Instant::now() < deadline, "audio never settled");
            thread::yield_now();
        }
        port.render(512);
        self.poll();
        self.poll();
        self.frame(&[]);
    }

    pub fn key(&mut self, key: Key, modifiers: Modifiers) {
        self.frame(&[Event::Key {
            key,
            pressed: true,
            repeat: false,
            modifiers,
        }]);
        if modifiers != Modifiers::default() {
            self.frame(&[Event::ModifiersChanged(Modifiers::default())]);
        }
    }

    pub fn plain(&mut self, key: Key) {
        self.key(key, Modifiers::default());
    }

    pub fn text(&mut self, text: &str) {
        self.frame(&[Event::Text(text.to_owned())]);
    }

    pub fn click(&mut self, at: Point) {
        self.frame(&[Event::PointerMoved(at)]);
        self.frame(&[
            Event::PointerPressed {
                at,
                modifiers: Modifiers::default(),
            },
            Event::PointerReleased { at },
        ]);
        self.frame(&[]);
    }

    pub fn double_click(&mut self, at: Point) {
        self.frame(&[Event::PointerMoved(at)]);
        let modifiers = Modifiers::default();
        self.frame(&[
            Event::PointerPressed { at, modifiers },
            Event::PointerReleased { at },
            Event::PointerPressed { at, modifiers },
            Event::PointerReleased { at },
        ]);
        self.frame(&[]);
    }

    pub fn drag(&mut self, from: Point, to: Point, modifiers: Modifiers) {
        self.frame(&[Event::PointerMoved(from)]);
        self.frame(&[Event::PointerPressed {
            at: from,
            modifiers,
        }]);
        let mid = Point::new((from.x + to.x) * 0.5, (from.y + to.y) * 0.5);
        self.frame(&[Event::PointerMoved(mid)]);
        self.frame(&[Event::PointerMoved(to)]);
        self.frame(&[Event::PointerReleased { at: to }]);
        self.frame(&[]);
    }

    pub fn create_project(&mut self, name: &str) {
        self.key(Key::N, primary_mod());
        assert_eq!(self.wb().dialog(), Dialog::Chooser);
        self.text(name);
        self.plain(Key::Enter);
        self.settle();
        assert!(self.wb().studio().is_open());
    }

    pub fn clip_center(&mut self, id: ClipId) -> Point {
        let frame = self.wb().last_frame().cloned().expect("last frame");
        let arr = frame.arrangement.expect("arrangement output");
        let (_, rect) = arr
            .clips
            .iter()
            .find(|(cid, _)| *cid == id.0)
            .expect("clip visible");
        rect.center()
    }
}

pub fn assert_rect_inside(inner: Rect, outer: Rect, label: &str) {
    assert!(
        inner.x >= outer.x - 0.5
            && inner.y >= outer.y - 0.5
            && inner.right() <= outer.right() + 0.5
            && inner.bottom() <= outer.bottom() + 0.5,
        "{label}: {inner:?} exceeds {outer:?}"
    );
}

pub fn line_has_unnegated_marker(line: &str, needle: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    let needle_lower = needle.to_ascii_lowercase();
    let mut search_from = 0;
    while let Some(rel_idx) = lower[search_from..].find(&needle_lower) {
        let abs_idx = search_from + rel_idx;
        let prefix = &lower[..abs_idx];
        let negated = prefix.split_whitespace().any(|raw_tok| {
            let tok = raw_tok.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-');
            matches!(
                tok,
                "zero" | "no" | "not" | "never" | "without" | "forbid" | "prohibit"
            )
        });
        if !negated {
            return true;
        }
        search_from = abs_idx + needle_lower.len();
    }
    false
}

pub fn line_has_re_tool_marker(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    let tokens = [
        concat!("ghi", "dra"),
        concat!("ri", "zin"),
        concat!("bn", "db"),
        concat!("i", "da"),
        concat!("i", "da", "64"),
        concat!("i", "da", "pro"),
    ];
    for tok in lower.split(|c: char| !c.is_ascii_alphanumeric()) {
        if !tok.is_empty() && tokens.contains(&tok) {
            return true;
        }
    }
    let ext_markers = [
        concat!(".i", "db"),
        concat!(".i", "64"),
        concat!(".bn", "db"),
        concat!(".r", "ep"),
    ];
    let bytes = lower.as_bytes();
    for ext in ext_markers {
        let mut from = 0;
        while let Some(rel) = lower[from..].find(ext) {
            let abs = from + rel;
            let after = abs + ext.len();
            let before_ok = abs == 0 || !matches!(bytes[abs - 1], b'.' | b':');
            let boundary_ok = bytes
                .get(after)
                .is_none_or(|b| !b.is_ascii_alphanumeric() && *b != b'_' && *b != b':');
            if before_ok && boundary_ok {
                return true;
            }
            from = after;
        }
    }
    false
}

fn scan_code_tree(repo: &Path, dir: &Path, root_label: &str) -> Result<(), String> {
    let forbidden_literals = [
        concat!("Bitwig-", "Code-Map"),
        concat!("bitwig", "-map"),
        concat!("research/", "assets"),
        concat!("research/", "evidence"),
        concat!("0x", "140"),
    ];
    let disallowed_binary_exts = [
        concat!("r", "ep"),
        concat!("i", "db"),
        concat!("i", "64"),
        concat!("bn", "db"),
        concat!("g", "zf"),
        "exe",
        "dll",
        "pdb",
        "so",
        "dylib",
        "class",
        "jar",
        "zip",
        "7z",
        "sqlite",
        "db",
    ];
    let allowed_binary_exts = ["png", "wav", "ttf", "otf", "woff2", "ico", "icns"];
    let decomp_needle = concat!("decomp", "iled");

    for file in walk_files(dir) {
        let rel = file.strip_prefix(repo).unwrap_or(&file);
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        let ext = file
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        if disallowed_binary_exts.contains(&ext.as_str()) {
            return Err(format!(
                "disallowed binary/RE file extension in {root_label} ({rel_str})"
            ));
        }
        if allowed_binary_exts.contains(&ext.as_str()) {
            continue;
        }
        let text = fs::read_to_string(&file).map_err(|e| {
            format!("disallowed non-UTF-8/binary file in {root_label} ({rel_str}): {e}")
        })?;
        let lower = text.to_ascii_lowercase();
        for needle in forbidden_literals {
            if lower.contains(&needle.to_ascii_lowercase()) {
                return Err(format!(
                    "forbidden cleanroom marker {needle:?} in {rel_str}"
                ));
            }
        }
        for (line_idx, line) in text.lines().enumerate() {
            if line_has_unnegated_marker(line, decomp_needle) {
                return Err(format!(
                    "forbidden unnegated reference {decomp_needle:?} in {rel_str}:{}",
                    line_idx + 1
                ));
            }
            if line_has_re_tool_marker(line) {
                return Err(format!(
                    "forbidden RE tool reference in {rel_str}:{}",
                    line_idx + 1
                ));
            }
        }
    }
    Ok(())
}

pub fn cleanroom_scan_crates(repo: &Path) -> Result<(), String> {
    scan_code_tree(repo, &repo.join("crates"), "crates/")
}

pub fn cleanroom_scan_scripts(repo: &Path) -> Result<(), String> {
    let dir = repo.join("scripts");
    if dir.is_dir() {
        scan_code_tree(repo, &dir, "scripts/")?;
    }
    Ok(())
}

pub fn cleanroom_scan_docs_research(repo: &Path) -> Result<usize, String> {
    let dir = repo.join("docs/research");
    if !dir.is_dir() {
        return Err("missing docs/research directory".to_owned());
    }
    let allowed_exts = ["md", "svg", "png", "txt"];
    let universal_forbidden = [concat!("0x", "140"), concat!("research/", "evidence")];
    let decomp_needle = concat!("decomp", "iled");
    let r2_forbidden = [
        concat!("Bitwig-", "Code-Map"),
        concat!("research/", "assets"),
    ];
    let mut count = 0usize;
    for file in walk_files(&dir) {
        count += 1;
        let ext = file
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        if !allowed_exts.contains(&ext.as_str()) {
            return Err(format!(
                "disallowed file type in docs/research: {}",
                file.display()
            ));
        }
        if ext == "md" || ext == "txt" {
            let text = fs::read_to_string(&file).map_err(|e| e.to_string())?;
            let lower = text.to_ascii_lowercase();
            for needle in universal_forbidden {
                if lower.contains(&needle.to_ascii_lowercase()) {
                    return Err(format!(
                        "forbidden reference {needle:?} in {}",
                        file.display()
                    ));
                }
            }
            for (line_idx, line) in text.lines().enumerate() {
                if line_has_unnegated_marker(line, decomp_needle) {
                    return Err(format!(
                        "forbidden unnegated reference {decomp_needle:?} in {}:{}",
                        file.display(),
                        line_idx + 1
                    ));
                }
                if line_has_re_tool_marker(line) {
                    return Err(format!(
                        "forbidden RE tool reference in {}:{}",
                        file.display(),
                        line_idx + 1
                    ));
                }
            }
            let is_r2_distill = file
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("R2-"));
            if is_r2_distill {
                for needle in r2_forbidden {
                    if lower.contains(&needle.to_ascii_lowercase()) {
                        return Err(format!(
                            "forbidden reference {needle:?} in R2 cleanroom distill {}",
                            file.display()
                        ));
                    }
                }
            }
        }
    }
    if count == 0 {
        return Err("docs/research is unexpectedly empty".to_owned());
    }
    Ok(count)
}

pub fn without_next_id(text: &str) -> String {
    text.lines()
        .filter(|line| !line.trim_start().starts_with("\"next_id\""))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn workspace_crate_names(repo: &Path) -> Vec<String> {
    let cargo = fs::read_to_string(repo.join("Cargo.toml")).expect("read Cargo.toml");
    let mut crates = Vec::new();
    let mut in_members = false;
    for line in cargo.lines() {
        let t = line.trim();
        if t.starts_with("members") {
            in_members = true;
            continue;
        }
        if in_members {
            if t.starts_with(']') {
                break;
            }
            let cleaned = t.trim_matches(|c| c == '"' || c == ',' || c == ' ');
            if let Some(name) = cleaned.strip_prefix("crates/") {
                crates.push(name.to_owned());
            }
        }
    }
    crates
}

pub fn dummy_asset_map(project: &Project) -> BTreeMap<AssetId, purloom_core::AssetStatus> {
    project
        .assets()
        .keys()
        .map(|id| (*id, purloom_core::AssetStatus::Ok))
        .collect()
}
