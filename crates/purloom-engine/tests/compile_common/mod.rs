#![allow(dead_code)]

use std::convert::Infallible;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use purloom_audio_io::{encode_wav, resampled_frames, AssetStore, Dither, OutputFormat, Pcm};
use purloom_core::{
    hash_file, AssetId, ClipId, Command, DeviceId, History, ModuleKind, ParamKey, Project, Tick,
    TrackId, TrackMix,
};
use purloom_devices::ModuleRegistry;
use purloom_engine::{
    compile, compile_with_edge_fade, prepare_assets, render_blocks, Compiled, EngineConfig,
};

pub const BUDGET: u64 = 1 << 28;

pub struct TestDirectory(PathBuf);

impl TestDirectory {
    pub fn new() -> Self {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "purloom-engine-compile-{}-{nonce}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub struct SplitMix(pub u64);

impl SplitMix {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        value ^ (value >> 31)
    }

    pub fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }

    pub fn between(&mut self, low: i64, high: i64) -> i64 {
        low + self.below((high - low + 1) as u64) as i64
    }

    pub fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len() as u64) as usize]
    }

    pub fn chance(&mut self, numerator: u64, denominator: u64) -> bool {
        self.below(denominator) < numerator
    }

    pub fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
}

pub struct Studio {
    pub project: Project,
    pub history: History,
    pub dir: TestDirectory,
}

impl Studio {
    pub fn new() -> Self {
        Self {
            project: Project::new(),
            history: History::new(),
            dir: TestDirectory::new(),
        }
    }

    pub fn run(&mut self, command: Command) {
        self.history.do_(&mut self.project, command).unwrap();
    }

    pub fn try_run(&mut self, command: Command) -> bool {
        self.history.do_(&mut self.project, command).is_ok()
    }

    pub fn track(&mut self) -> TrackId {
        let id = TrackId(self.project.next_id());
        self.run(Command::AddTrack {
            name: format!("track {}", id.0),
        });
        id
    }

    pub fn mix(&mut self, track: TrackId, gain: f32, pan: f32, mute: bool, solo: bool) {
        self.run(Command::SetTrackMix {
            id: track,
            mix: TrackMix {
                gain,
                pan,
                mute,
                solo,
            },
        });
    }

    pub fn record(
        &mut self,
        name: &str,
        hash: String,
        channels: u16,
        rate: u32,
        frames: i64,
    ) -> AssetId {
        let id = AssetId(self.project.next_id());
        self.run(Command::AddAsset {
            rel_path: name.to_owned(),
            content_hash: hash,
            channels,
            sample_rate: rate,
            frames,
        });
        id
    }

    pub fn file(
        &mut self,
        name: &str,
        bytes: &[u8],
        channels: u16,
        rate: u32,
        frames: i64,
    ) -> AssetId {
        let path = self.dir.path().join(name);
        fs::write(&path, bytes).unwrap();
        let hash = hash_file(&path).unwrap();
        self.record(name, hash, channels, rate, frames)
    }

    pub fn wav(
        &mut self,
        name: &str,
        samples: &[f32],
        channels: u16,
        rate: u32,
        format: OutputFormat,
    ) -> AssetId {
        let bytes = encode_wav(samples, channels, rate, format, Dither::None).unwrap();
        let frames = (samples.len() / usize::from(channels)) as i64;
        self.file(name, &bytes, channels, rate, frames)
    }

    pub fn float(&mut self, name: &str, samples: &[f32], channels: u16, rate: u32) -> AssetId {
        self.wav(name, samples, channels, rate, OutputFormat::Float32)
    }

    pub fn clip(
        &mut self,
        track: TrackId,
        asset: AssetId,
        start: i64,
        offset: i64,
        frames: i64,
    ) -> ClipId {
        let id = ClipId(self.project.next_id());
        self.run(Command::AddClip {
            track,
            asset,
            start: Tick(start),
            source_offset: offset,
            source_frames: frames,
        });
        id
    }

    pub fn device(
        &mut self,
        track: TrackId,
        kind: &str,
        version: u32,
        enabled: bool,
        params: &[(&str, f64)],
    ) -> DeviceId {
        let id = DeviceId(self.project.next_id());
        let position = self
            .project
            .tracks()
            .iter()
            .find(|candidate| candidate.id == track)
            .unwrap()
            .devices
            .len();
        self.run(Command::AddDevice {
            track,
            position,
            kind: ModuleKind::new(kind).unwrap(),
            module_version: version,
            enabled,
            params: params
                .iter()
                .map(|&(key, value)| (ParamKey::new(key).unwrap(), value))
                .collect(),
        });
        id
    }

    pub fn store(&self, budget: u64) -> AssetStore {
        AssetStore::new(self.dir.path().to_path_buf(), budget)
    }
}

pub fn build(project: &Project, store: &mut AssetStore, rate: u32) -> Compiled {
    build_with(project, store, &ModuleRegistry::builtin(), rate)
}

pub fn build_faded(project: &Project, store: &mut AssetStore, rate: u32) -> Compiled {
    prepare_assets(project, store, rate).unwrap();
    compile(project, store, &ModuleRegistry::builtin(), rate).unwrap()
}

pub fn build_with(
    project: &Project,
    store: &mut AssetStore,
    registry: &ModuleRegistry,
    rate: u32,
) -> Compiled {
    prepare_assets(project, store, rate).unwrap();
    compile_with_edge_fade(project, store, registry, rate, 0.0).unwrap()
}

pub struct Synthetic {
    pub studio: Studio,
    pub store: AssetStore,
    pub track: TrackId,
    pub rate: u32,
}

impl Synthetic {
    pub fn new(rate: u32) -> Self {
        let mut studio = Studio::new();
        let store = AssetStore::new(studio.dir.path().join("no-media-here"), BUDGET);
        let track = studio.track();
        Self {
            studio,
            store,
            track,
            rate,
        }
    }

    pub fn asset(&mut self, serial: u64, native: u32, frames: i64, pcm: Pcm) -> AssetId {
        let hash = format!("{serial:064x}");
        let channels = u16::from(pcm.channels);
        let name = format!("a{serial}.wav");
        let id = self
            .studio
            .record(&name, hash.clone(), channels, native, frames);
        self.store.insert_synthetic(&hash, self.rate, pcm);
        id
    }

    pub fn constant(&mut self, serial: u64, native: u32, frames: i64, value: f32) -> AssetId {
        let length = resampled_frames(frames as u64, native, self.rate) as usize;
        let pcm = Pcm::new(1, vec![value; length].into_boxed_slice()).unwrap();
        self.asset(serial, native, frames, pcm)
    }

    pub fn clip(&mut self, asset: AssetId, start: i64, offset: i64, frames: i64) -> ClipId {
        self.studio.clip(self.track, asset, start, offset, frames)
    }

    pub fn follow(&mut self, previous: ClipId, offset: i64, frames: i64) -> ClipId {
        let asset = self.studio.project.clips()[&previous].asset;
        let start = self.studio.project.clip_end(previous).unwrap().0;
        self.clip(asset, start, offset, frames)
    }

    pub fn compile(&mut self, faded: bool) -> Compiled {
        let build = if faded { build_faded } else { build };
        build(&self.studio.project, &mut self.store, self.rate)
    }

    pub fn placements(&mut self) -> Vec<(i64, u64, u64)> {
        let compiled = self.compile(false);
        let clips = &compiled.plan.buses()[0].clips;
        clips
            .iter()
            .map(|clip| (clip.start, clip.pcm_start, clip.frames))
            .collect()
    }

    pub fn heard(&mut self, frames: u64, faded: bool) -> Vec<f32> {
        let compiled = self.compile(faded);
        channel(&samples(compiled, self.rate, 0, frames, 480), 0)
    }
}

pub fn samples(compiled: Compiled, rate: u32, start: i64, frames: u64, block: usize) -> Vec<f32> {
    let mut out = Vec::new();
    render_blocks(
        EngineConfig::new(rate),
        compiled.plan,
        start,
        frames,
        block,
        |chunk| -> Result<(), Infallible> {
            out.extend_from_slice(chunk);
            Ok(())
        },
    )
    .unwrap();
    out
}

pub fn render(studio: &Studio, rate: u32, frames: u64) -> Vec<f32> {
    let mut store = studio.store(BUDGET);
    let compiled = build(&studio.project, &mut store, rate);
    samples(compiled, rate, 0, frames, 512)
}

pub fn bits(values: &[f32]) -> Vec<u32> {
    values.iter().map(|value| value.to_bits()).collect()
}

pub fn constant_stereo(left: f32, right: f32, frames: usize) -> Vec<f32> {
    (0..frames).flat_map(|_| [left, right]).collect()
}

pub fn channel(interleaved: &[f32], index: usize) -> Vec<f32> {
    interleaved.iter().skip(index).step_by(2).copied().collect()
}

pub fn cosine(frames: usize, hz: f64, rate: f64, amplitude: f64) -> Vec<f32> {
    (0..frames)
        .map(|index| (amplitude * (std::f64::consts::TAU * hz * index as f64 / rate).cos()) as f32)
        .collect()
}

pub fn nearest(position: i128, engine: u32, native: u32) -> i128 {
    let product = position * i128::from(engine);
    let native = i128::from(native);
    let whole = product / native;
    if 2 * (product % native) >= native {
        whole + 1
    } else {
        whole
    }
}

const GUARD_WINDOW_BITS: u32 = 31;

#[derive(Debug)]
pub struct ExactPosition {
    numerator: i128,
    denominator: i128,
}

fn gcd(mut a: i128, mut b: i128) -> i128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a.abs()
}

fn checked(value: Option<i128>) -> i128 {
    value.expect("the exact position leaves i128")
}

impl ExactPosition {
    fn reduced(numerator: i128, denominator: i128) -> Self {
        let divisor = gcd(numerator, denominator);
        Self {
            numerator: numerator / divisor,
            denominator: denominator / divisor,
        }
    }

    fn plus(&self, other: &Self) -> Self {
        let shared = gcd(self.denominator, other.denominator);
        let (left, right) = (other.denominator / shared, self.denominator / shared);
        let scaled = checked(self.numerator.checked_mul(left));
        let other_scaled = checked(other.numerator.checked_mul(right));
        Self::reduced(
            checked(scaled.checked_add(other_scaled)),
            checked(self.denominator.checked_mul(left)),
        )
    }

    fn within_guard_window(&self) -> bool {
        let to_next = self.denominator - (self.numerator - self.floor() * self.denominator);
        checked(to_next.checked_mul(1 << GUARD_WINDOW_BITS)) < self.denominator
    }

    pub fn floor(&self) -> i128 {
        self.numerator.div_euclid(self.denominator)
    }

    pub fn fraction(&self) -> f64 {
        (self.numerator - self.floor() * self.denominator) as f64 / self.denominator as f64
    }

    pub fn is_below(&self, frame: i128) -> bool {
        self.numerator < checked(frame.checked_mul(self.denominator))
    }

    pub fn is_floor_or_guarded_next(&self, start: i128) -> bool {
        let floor = self.floor();
        start == floor || (start == floor + 1 && self.within_guard_window())
    }
}

fn segment_frames(ticks: i64, milli: u32, rate: u32) -> ExactPosition {
    ExactPosition::reduced(
        i128::from(ticks) * 125 * i128::from(rate),
        2 * i128::from(milli),
    )
}

pub fn exact_position(initial: u32, changes: &[(i64, u32)], tick: i64, rate: u32) -> ExactPosition {
    let (mut from, mut milli) = (0, initial);
    let mut total = ExactPosition::reduced(0, 1);
    for &(at, next) in changes {
        if at > tick {
            break;
        }
        total = total.plus(&segment_frames(at - from, milli, rate));
        (from, milli) = (at, next);
    }
    total.plus(&segment_frames(tick - from, milli, rate))
}

pub fn reference_start(initial: u32, changes: &[(i64, u32)], tick: i64, rate: u32) -> i128 {
    let exact = exact_position(initial, changes, tick, rate);
    assert!(
        !exact.within_guard_window(),
        "tick {tick} lies within 2^-{GUARD_WINDOW_BITS} frame below the next frame: {exact:?}"
    );
    exact.floor()
}
