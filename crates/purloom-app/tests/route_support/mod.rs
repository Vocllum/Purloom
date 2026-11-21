#![allow(dead_code)]

use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

use purloom_app::{compile_published, LiveStats, PlaybackPort, SourceFactory};
use purloom_audio_io::{AssetStore, OutputFormat, WavReader, DEFAULT_BUDGET_BYTES};
use purloom_core::{
    ChangeSet, Command, Device, DeviceId, End, Exposed, History, ModuleKind, ParamKey, PortDir,
    PortDomain, Project, Suite, SuiteInit, SuitePort, Tick, TrackId, TrackMix, Wire, WireId,
    SUITE_KIND,
};
use purloom_engine::LiveHandle;
use purloom_engine::{
    compile, export_project, prepare_assets, ExportRange, ExportSettings, ModuleRegistry,
};

use crate::playback_sim::{Scene, SimPlayback, MS};

pub const RATE: u32 = 48_000;
pub const LEVELS: [f64; 3] = [0.75, 0.9, 0.6];
pub const SETTLED: usize = 1_024;

pub fn key(name: &str) -> ParamKey {
    ParamKey::new(name).unwrap()
}

pub fn add_gain(track: TrackId, position: usize, value: f64) -> Command {
    Command::AddDevice {
        track,
        position,
        kind: ModuleKind::new("purloom.gain").unwrap(),
        module_version: 1,
        enabled: true,
        params: BTreeMap::from([(key("gain_db"), value)]),
    }
}

pub fn set_level(id: DeviceId, value: f64) -> Command {
    Command::SetDeviceParam {
        id,
        key: key("gain_db"),
        value,
    }
}

pub fn bits(samples: &[f32]) -> Vec<u32> {
    samples.iter().map(|sample| sample.to_bits()).collect()
}

fn decoded(wav: Vec<u8>) -> Vec<u32> {
    let mut reader = WavReader::new(Cursor::new(wav)).unwrap();
    let (mut samples, mut chunk) = (Vec::new(), vec![0.0; 8_192]);
    loop {
        match reader.read_frames(&mut chunk).unwrap() {
            0 => return samples,
            frames => samples.extend(bits(&chunk[..frames * 2])),
        }
    }
}

pub fn offline(project: &Project, dir: &Path) -> Vec<u32> {
    let mut store = AssetStore::new(dir.to_path_buf(), DEFAULT_BUDGET_BYTES);
    let settings = ExportSettings {
        format: OutputFormat::Float32,
        range: ExportRange::Ticks(Tick(0)..Tick(1_920)),
        ..ExportSettings::default()
    };
    let (registry, mut bytes) = (ModuleRegistry::builtin(), Vec::new());
    export_project(project, &mut store, &registry, RATE, &settings, &mut bytes).unwrap();
    decoded(bytes)
}

pub fn equals(heard: &[u32], expected: &[u32], from: usize) {
    let frames = (heard.len() / 2).min(expected.len() / 2);
    assert!(
        frames >= from + 2_048,
        "too short: {frames} frames from {from}"
    );
    assert!(
        heard[from * 2..frames * 2] == expected[from * 2..frames * 2],
        "the audio from frame {from} is not the offline render"
    );
}

pub fn differs(heard: &[u32], other: &[u32], from: usize) {
    let frames = (heard.len() / 2).min(other.len() / 2);
    assert!(
        heard[from * 2..frames * 2] != other[from * 2..frames * 2],
        "the audio from frame {from} cannot tell the two renders apart"
    );
}

pub struct Fixture {
    pub scene: Scene,
    pub track: TrackId,
    pub device: DeviceId,
}

pub fn fixture(name: &str) -> Fixture {
    let mut scene = Scene::new(name);
    let (track, _) = scene.audible("tone", RATE);
    let device = DeviceId(scene.project.next_id());
    scene.run(add_gain(track, 0, LEVELS[0]));
    Fixture {
        scene,
        track,
        device,
    }
}

pub type Handles = Arc<Mutex<Vec<BTreeMap<u64, LiveHandle>>>>;

pub fn bank_bits(handle: &LiveHandle, slot: u32) -> u32 {
    let text = format!("{:?}", handle.bank);
    let (_, rest) = text.split_once("values: [").unwrap();
    let (values, _) = rest.split_once(']').unwrap();
    values
        .split(", ")
        .nth(slot as usize)
        .unwrap()
        .parse()
        .unwrap()
}

fn port(name: &str, dir: PortDir) -> SuitePort {
    SuitePort {
        key: key(name),
        domain: PortDomain::Audio,
        dir,
        channels: 2,
    }
}

fn end(node: Option<u64>, name: &str) -> End {
    End {
        node: node.map(DeviceId),
        key: key(name),
    }
}

pub fn level_suite() -> Suite {
    let node = Device {
        id: DeviceId(1),
        kind: ModuleKind::new("purloom.gain").unwrap(),
        module_version: 1,
        enabled: true,
        params: BTreeMap::from([(key("gain_db"), LEVELS[0])]),
        assets: Default::default(),
        def: 0,
        inner: None,
    };
    let wire = |id, from, to| Wire {
        id: WireId(id),
        from,
        to,
        amount: 1.0,
    };
    Suite {
        name: "Level".to_owned(),
        nodes: vec![node],
        wires: vec![
            wire(2, end(None, "in"), end(Some(1), "in")),
            wire(3, end(Some(1), "out"), end(None, "out")),
        ],
        ports: vec![port("in", PortDir::In), port("out", PortDir::Out)],
        exposed: vec![Exposed {
            key: key("level"),
            name: "Level".to_owned(),
            node: DeviceId(1),
            target: key("gain_db"),
        }],
        ..Suite::default()
    }
}

pub fn add_level_suite(track: TrackId) -> Command {
    Command::AddSuiteDevice {
        track,
        position: 0,
        kind: ModuleKind::new(SUITE_KIND).unwrap(),
        module_version: 1,
        params: BTreeMap::new(),
        inner: SuiteInit(level_suite()),
    }
}

pub fn set_exposed(id: DeviceId, value: f64) -> Command {
    Command::SetDeviceParam {
        id,
        key: key("level"),
        value,
    }
}

pub fn suite_fixture(name: &str) -> Fixture {
    let mut scene = Scene::new(name);
    let (track, _) = scene.audible("tone", RATE);
    let device = DeviceId(scene.project.next_id());
    scene.run(add_level_suite(track));
    Fixture {
        scene,
        track,
        device,
    }
}

pub struct Gate {
    permits: Sender<()>,
    started: Receiver<()>,
    pub handles: Handles,
}

impl Gate {
    pub fn open(&self) {
        self.permits.send(()).unwrap();
    }

    pub fn open_wide(&self) {
        (0..1_000).for_each(|_| self.open());
    }

    pub fn wait_started(&self) {
        for _ in 0..2_000_000 {
            if self.started.try_recv().is_ok() {
                return;
            }
            std::thread::yield_now();
        }
        panic!("no compile started");
    }

    pub fn forget_started(&self) {
        while self.started.try_recv().is_ok() {}
    }

    pub fn starts(&self) -> usize {
        self.started.try_iter().count()
    }
}

pub fn plan_only(root: PathBuf) -> SourceFactory {
    Box::new(move |published, reported| {
        let registry = ModuleRegistry::builtin();
        let mut store = AssetStore::new(root.clone(), DEFAULT_BUDGET_BYTES);
        compile_published(published, reported, move |project, rate| {
            prepare_assets(project, &mut store, rate).map_err(|error| error.to_string())?;
            let compiled =
                compile(project, &store, &registry, rate).map_err(|error| error.to_string())?;
            Ok((compiled.plan, Vec::new()))
        })
    })
}

pub fn gated(root: PathBuf) -> (SourceFactory, Gate) {
    gated_with_lines(root, Vec::new())
}

pub fn gated_with_lines(root: PathBuf, lines: Vec<String>) -> (SourceFactory, Gate) {
    let (permits, gate) = mpsc::channel::<()>();
    let (started_sender, started) = mpsc::channel::<()>();
    let handles = Handles::default();
    let mut held = Some((gate, started_sender, Arc::clone(&handles), lines));
    let source: SourceFactory = Box::new(move |published, reported| {
        let (gate, started, handles, lines) = held.take().expect("one session per gate");
        let registry = ModuleRegistry::builtin();
        let mut store = AssetStore::new(root.clone(), DEFAULT_BUDGET_BYTES);
        compile_published(published, reported, move |project, rate| {
            started.send(()).ok();
            gate.recv().map_err(|_| "the gate closed".to_owned())?;
            prepare_assets(project, &mut store, rate).map_err(|error| error.to_string())?;
            let compiled =
                compile(project, &store, &registry, rate).map_err(|error| error.to_string())?;
            handles.lock().unwrap().push(compiled.live);
            Ok((compiled.plan, lines.clone()))
        })
    });
    (
        source,
        Gate {
            permits,
            started,
            handles,
        },
    )
}

pub struct Dice(pub u64);

impl Dice {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }
}

pub struct Rig {
    pub gate: Gate,
    pub pb: SimPlayback,
    pub scene: Scene,
    pub history: History,
    pub track: TrackId,
    pub device: DeviceId,
    pub heard: Vec<u32>,
}

impl Rig {
    pub fn new(name: &str, held: bool) -> Self {
        Self::ready(Self::start(name), held)
    }

    pub fn ready(mut rig: Self, held: bool) -> Self {
        if held {
            rig.gate.open();
        } else {
            rig.gate.open_wide();
        }
        rig.pb.running();
        rig.gate.forget_started();
        rig
    }

    pub fn start(name: &str) -> Self {
        Self::from(fixture(name))
    }

    pub fn from(fixture: Fixture) -> Self {
        let Fixture {
            scene,
            track,
            device,
        } = fixture;
        let (source, gate) = gated(scene.dir.clone());
        let project = scene.project.snapshot();
        let pb = SimPlayback::with(RATE, &project, &scene, |config| {
            config.source = Some(source);
        });
        Self {
            gate,
            pb,
            scene,
            history: History::new(),
            track,
            device,
            heard: Vec::new(),
        }
    }

    pub fn edit(&mut self, command: Command) -> ChangeSet {
        let project = &mut self.scene.project;
        let changes = self.history.do_changes(project, command).unwrap();
        self.pb.live.project_changed(&self.scene.project, &changes);
        changes
    }

    pub fn play(&mut self) {
        self.heard.clear();
        self.pb.live.play_from(Tick(0));
    }

    pub fn render(&mut self, frames: usize) {
        let out = self.pb.render(frames);
        self.heard.extend(bits(&out));
    }

    pub fn frame(&self) -> usize {
        self.heard.len() / 2
    }

    pub fn stats(&self) -> LiveStats {
        self.pb.live.stats()
    }

    pub fn settle(&mut self) {
        self.pb.advance(60 * MS);
        self.pb.idle();
        self.render(512);
        self.pb.live.poll();
        self.pb.idle();
    }

    pub fn until_swaps(&mut self, swaps: u64) {
        for _ in 0..2_000_000 {
            self.pb.live.poll();
            if self.stats().counters.swaps >= swaps {
                return;
            }
            std::thread::yield_now();
        }
        panic!("gave up waiting for {swaps} swaps");
    }

    pub fn until_refused(&mut self) {
        for _ in 0..2_000_000 {
            self.pb.live.poll();
            if self.stats().counters.refused_swaps > 0 {
                return;
            }
            std::thread::yield_now();
        }
        panic!("no swap was refused");
    }

    pub fn until_quiet(&mut self) {
        for _ in 0..2_000_000 {
            self.pb.live.poll();
            if !self.pb.status().compiling {
                return;
            }
            std::thread::yield_now();
        }
        panic!("a compile is still pending");
    }

    pub fn held(&self, plan: usize) -> usize {
        let handles = self.gate.handles.lock().unwrap();
        Arc::strong_count(&handles[plan][&self.track.0].bank)
    }

    pub fn level_bits(&self, plan: usize) -> u32 {
        let handles = self.gate.handles.lock().unwrap();
        let handle = &handles[plan][&self.track.0];
        bank_bits(handle, handle.map.slot(self.device.0, "gain_db").unwrap())
    }

    pub fn model(&self) -> Vec<u32> {
        offline(&self.scene.project, &self.scene.dir)
    }

    pub fn equals(&self, expected: &[u32], from: usize) {
        equals(&self.heard, expected, from);
    }

    pub fn differs(&self, other: &[u32], from: usize) {
        differs(&self.heard, other, from);
    }
}

pub fn counts(stats: LiveStats) -> (u64, u64, u64, u64) {
    (
        stats.requests,
        stats.bank_writes,
        stats.bus_targets,
        stats.escalated,
    )
}

pub fn routed(stats: LiveStats) -> (u64, u64, u64) {
    (stats.bank_writes, stats.bus_targets, stats.escalated)
}

pub fn mix_of(rig: &Rig) -> TrackMix {
    rig.scene.project.tracks()[0].mix
}

pub fn structural() -> Command {
    Command::AddTrack {
        name: "Extra".to_owned(),
    }
}
