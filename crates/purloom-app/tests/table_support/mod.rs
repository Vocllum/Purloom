#![allow(dead_code)]

use std::io::Cursor;
use std::path::Path;

use purloom_app::{LiveStats, PlaybackPort};
use purloom_audio_io::{AssetStore, OutputFormat, WavReader, DEFAULT_BUDGET_BYTES};
use purloom_core::{
    ChangeSet, ClipId, Command, DeviceId, History, LaneId, LanePoint, ModuleKind, NewNote, NoteId,
    ParamKey, Project, Shape, Target, Tick, TrackId, TrackMix, SUITE_KIND,
};
use purloom_engine::{export_project, factory_def, ExportRange, ExportSettings, ModuleRegistry};

use crate::playback_sim::{Scene, SimPlayback, MS};
use crate::route_support::{bits, gated, Dice, Gate};

pub const SYNTH: &str = "purloom.basic-synth";
pub const CLIP_LENGTH: i64 = 3_840;

pub fn note(start: i64, length: i64, key: u8) -> NewNote {
    NewNote {
        start: Tick(start),
        length: Tick(length),
        key,
        velocity: 100,
    }
}

pub fn point(tick: i64, value: f64) -> LanePoint {
    LanePoint {
        tick: Tick(tick),
        value,
        shape: Shape::Linear,
    }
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

pub fn offline_at(project: &Project, dir: &Path, rate: u32) -> Vec<u32> {
    let mut store = AssetStore::new(dir.to_path_buf(), DEFAULT_BUDGET_BYTES);
    let settings = ExportSettings {
        format: OutputFormat::Float32,
        range: ExportRange::Ticks(Tick(0)..Tick(CLIP_LENGTH)),
        ..ExportSettings::default()
    };
    let (registry, mut bytes) = (ModuleRegistry::builtin(), Vec::new());
    export_project(project, &mut store, &registry, rate, &settings, &mut bytes).unwrap();
    decoded(bytes)
}

pub fn synth_track(
    scene: &mut Scene,
    name: &str,
    gain: f32,
    notes: &[NewNote],
) -> (TrackId, DeviceId, ClipId) {
    let track = TrackId(scene.project.next_id());
    let name = name.to_owned();
    scene.run(Command::AddTrack { name });
    let at = scene.project.tracks().len() - 1;
    let mix = TrackMix {
        gain,
        ..scene.project.tracks()[at].mix
    };
    scene.run(Command::SetTrackMix { id: track, mix });
    let def = factory_def(SYNTH, 1).unwrap().unwrap();
    let suite = DeviceId(scene.project.next_id());
    scene.run(Command::AddSuiteDevice {
        track,
        position: 0,
        kind: ModuleKind::new(SUITE_KIND).unwrap(),
        module_version: def.suite_version,
        params: Default::default(),
        inner: def.suite,
    });
    let clip = ClipId(scene.project.next_id());
    scene.run(Command::AddNoteClip {
        track,
        start: Tick(0),
        length: Tick(CLIP_LENGTH),
    });
    if !notes.is_empty() {
        let notes = notes.to_vec();
        scene.run(Command::AddNotes { clip, notes });
    }
    (track, suite, clip)
}

pub struct Bench {
    pub gate: Gate,
    pub pb: SimPlayback,
    pub scene: Scene,
    pub history: History,
    pub track: TrackId,
    pub suite: DeviceId,
    pub clip: ClipId,
    pub rate: u32,
    pub heard: Vec<u32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub requests: u64,
    pub swaps: u64,
    pub tables: u64,
    pub events: u64,
    pub lanes: u64,
    pub edits: u64,
    pub fallbacks: u64,
    pub dropped: u64,
    pub refused: u64,
}

impl Tally {
    pub fn of(stats: LiveStats) -> Self {
        let counters = stats.counters;
        Self {
            requests: stats.requests,
            swaps: counters.swaps,
            tables: counters.table_requests,
            events: counters.event_swaps,
            lanes: counters.lane_swaps,
            edits: stats.table_edits,
            fallbacks: stats.table_fallbacks,
            dropped: counters.table_dropped,
            refused: counters.refused_swaps,
        }
    }

    pub fn since(self, before: Self) -> Self {
        let sub = |now: u64, then: u64| now.saturating_sub(then);
        Self {
            requests: sub(self.requests, before.requests),
            swaps: sub(self.swaps, before.swaps),
            tables: sub(self.tables, before.tables),
            events: sub(self.events, before.events),
            lanes: sub(self.lanes, before.lanes),
            edits: sub(self.edits, before.edits),
            fallbacks: sub(self.fallbacks, before.fallbacks),
            dropped: sub(self.dropped, before.dropped),
            refused: sub(self.refused, before.refused),
        }
    }
}

impl Bench {
    pub fn new(name: &str, rate: u32, notes: &[NewNote]) -> Self {
        let mut bench = Self::held(name, rate, notes);
        bench.gate.open_wide();
        bench.pb.running();
        bench
    }

    pub fn stepped(name: &str, rate: u32, notes: &[NewNote]) -> Self {
        let mut bench = Self::held(name, rate, notes);
        bench.gate.open();
        bench.pb.running();
        bench.gate.forget_started();
        bench
    }

    pub fn node(&self, def: u32) -> DeviceId {
        let inner = self
            .scene
            .project
            .device(self.suite)
            .unwrap()
            .inner
            .as_ref();
        inner
            .unwrap()
            .nodes
            .iter()
            .find(|node| node.def == def)
            .unwrap()
            .id
    }

    pub fn fill_the_queue(&mut self) {
        for step in 0..=64 {
            let mix = self.scene.project.tracks()[0].mix;
            let mix = TrackMix {
                gain: 0.25 + 0.5 * step as f32 / 64.0,
                ..mix
            };
            self.edit(Command::SetTrackMix {
                id: self.track,
                mix,
            });
        }
    }

    pub fn limited(name: &str, rate: u32, notes: &[NewNote], limit: usize) -> Self {
        let mut bench = Self::held_with(name, rate, notes, limit);
        bench.gate.open_wide();
        bench.pb.running();
        bench
    }

    pub fn held(name: &str, rate: u32, notes: &[NewNote]) -> Self {
        Self::held_with(name, rate, notes, 4_000_000)
    }

    pub fn held_with(name: &str, rate: u32, notes: &[NewNote], limit: usize) -> Self {
        let mut scene = Scene::new(name);
        let (track, suite, clip) = synth_track(&mut scene, "Synth", 0.25, notes);
        let (source, gate) = gated(scene.dir.clone());
        let project = scene.project.snapshot();
        let pb = SimPlayback::with(rate, &project, &scene, |config| {
            config.source = Some(source);
            config.event_limit = limit;
        });
        Self {
            pb,
            scene,
            history: History::new(),
            gate,
            track,
            suite,
            clip,
            rate,
            heard: Vec::new(),
        }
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

    pub fn tally(&mut self) -> Tally {
        self.pb.status();
        Tally::of(self.stats())
    }

    pub fn undo(&mut self) -> ChangeSet {
        let changes = self.history.undo_changes(&mut self.scene.project);
        let changes = changes.unwrap().unwrap();
        self.pb.live.project_changed(&self.scene.project, &changes);
        changes
    }

    pub fn redo(&mut self) -> ChangeSet {
        let changes = self.history.redo_changes(&mut self.scene.project);
        let changes = changes.unwrap().unwrap();
        self.pb.live.project_changed(&self.scene.project, &changes);
        changes
    }

    pub fn report(&mut self, changes: &ChangeSet) {
        self.pb.live.project_changed(&self.scene.project, changes);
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

    pub fn render_in(&mut self, frames: usize, mut block: Block) {
        let mut left = frames;
        while left > 0 {
            let now = block.next().min(left);
            self.render(now);
            left -= now;
        }
    }

    pub fn stats(&self) -> LiveStats {
        self.pb.live.stats()
    }

    pub fn settle(&mut self) {
        self.settle_in(Block::Fixed(512));
    }

    pub fn settle_in(&mut self, block: Block) {
        self.pb.advance(60 * MS);
        self.pb.idle();
        self.render_in(512, block);
        self.pb.live.poll();
        self.pb.idle();
    }

    pub fn model(&self) -> Vec<u32> {
        offline_at(&self.scene.project, &self.scene.dir, self.rate)
    }

    pub fn note_ids(&self) -> Vec<NoteId> {
        let clip = self.scene.project.note_clip(self.clip).unwrap();
        clip.notes().iter().map(|row| row.id).collect()
    }

    pub fn add_notes(&mut self, notes: &[NewNote]) -> ChangeSet {
        let (clip, notes) = (self.clip, notes.to_vec());
        self.edit(Command::AddNotes { clip, notes })
    }

    pub fn remove_notes(&mut self, at: &[usize]) -> ChangeSet {
        let ids = self.note_ids();
        let ids = at.iter().map(|index| ids[*index]).collect();
        let clip = self.clip;
        self.edit(Command::RemoveNotes { clip, ids })
    }

    pub fn param(&self, name: &str) -> Target {
        let key = ParamKey::new(name).unwrap();
        Target::Param(purloom_core::Addr {
            device: self.suite,
            key,
        })
    }

    pub fn add_lane(&mut self, target: Target, points: &[LanePoint]) -> LaneId {
        let id = LaneId(self.scene.project.next_id());
        let points = points.to_vec();
        self.edit(Command::AddLane { target, points });
        id
    }
}

#[derive(Clone, Copy)]
pub enum Block {
    Fixed(usize),
    Seeded(u64),
}

impl Block {
    fn next(&mut self) -> usize {
        match self {
            Self::Fixed(size) => *size,
            Self::Seeded(seed) => {
                let mut dice = Dice(*seed);
                let size = 1 + dice.below(97);
                *seed = dice.next();
                size
            }
        }
    }
}

pub fn silent(heard: &[u32], from: usize) -> bool {
    heard[from * 2..]
        .iter()
        .all(|bits| f32::from_bits(*bits) == 0.0)
}

pub fn equals(heard: &[u32], expected: &[u32], from: usize) {
    crate::route_support::equals(heard, expected, from);
}

use purloom_core::Addr;

use crate::route_support::{add_gain, fixture, key, Rig, LEVELS};

pub struct Lanes {
    pub rig: Rig,
    pub devices: Vec<DeviceId>,
    pub lanes: Vec<LaneId>,
}

pub fn level(device: DeviceId) -> Target {
    Target::Param(Addr {
        device,
        key: key("gain_db"),
    })
}

pub fn lane_rig(
    name: &str,
    gains: usize,
    lanes: impl FnOnce(&[DeviceId], TrackId) -> Vec<(Target, Vec<LanePoint>)>,
) -> Lanes {
    let mut fixture = fixture(name);
    let mut devices = vec![fixture.device];
    for position in 1..gains {
        devices.push(DeviceId(fixture.scene.project.next_id()));
        fixture
            .scene
            .run(add_gain(fixture.track, position, LEVELS[position % 3]));
    }
    let mut ids = Vec::new();
    for (target, points) in lanes(&devices, fixture.track) {
        ids.push(LaneId(fixture.scene.project.next_id()));
        fixture.scene.run(Command::AddLane { target, points });
    }
    Lanes {
        rig: Rig::ready(Rig::from(fixture), false),
        devices,
        lanes: ids,
    }
}

pub fn until_lane_swaps(rig: &mut Rig, swaps: u64) {
    for _ in 0..2_000_000 {
        rig.pb.live.poll();
        if rig.stats().counters.lane_swaps >= swaps {
            return;
        }
        std::thread::yield_now();
    }
    panic!("gave up waiting for {swaps} lane swaps");
}

impl Bench {
    pub fn held_by(&self, plan: usize) -> usize {
        let handles = self.gate.handles.lock().unwrap();
        std::sync::Arc::strong_count(&handles[plan][&self.track.0].bank)
    }
}
