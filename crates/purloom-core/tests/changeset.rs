#[path = "common/gen.rs"]
mod gen;
#[path = "common/naive.rs"]
mod naive;

use std::collections::BTreeMap;

use gen::{random_command, SplitMix64};
use purloom_core::{
    validate_project, Addr, AssetId, ChangeSet, Clip, ClipId, Command, DeviceId, EdgeFadeMode,
    EdgeFades, History, LaneId, LoopRange, Meter, MeterMap, ModuleKind, ParamKey, Project, Target,
    Tempo, TempoMap, Tick, Track, TrackId, TrackMix,
};

const A: TrackId = TrackId(3);
const B: TrackId = TrackId(4);
const C: TrackId = TrackId(5);
const X: ClipId = ClipId(6);
const D1: DeviceId = DeviceId(8);

fn key(name: &str) -> ParamKey {
    ParamKey::new(name).unwrap()
}

fn device(track: TrackId, position: usize) -> Command {
    Command::AddDevice {
        track,
        position,
        kind: ModuleKind::new("filter").unwrap(),
        module_version: 1,
        enabled: true,
        params: [(key("cutoff"), 0.5)].into(),
    }
}

fn mix(id: TrackId, gain: f32, pan: f32, mute: bool, solo: bool) -> Command {
    let mix = TrackMix {
        gain,
        pan,
        mute,
        solo,
    };
    Command::SetTrackMix { id, mix }
}

fn param(id: DeviceId, name: &str, value: f64) -> Command {
    let key = key(name);
    Command::SetDeviceParam { id, key, value }
}

fn rename(id: TrackId, name: &str) -> Command {
    let name = name.into();
    Command::RenameTrack { id, name }
}

fn world() -> Project {
    let mut project = Project::new();
    for (name, hash) in [("used", "a"), ("spare", "b")] {
        let rel = format!("audio/{name}.wav");
        project
            .add_asset(&rel, hash.repeat(64), 1, 48_000, 100_000)
            .unwrap();
    }
    for name in ["A", "B", "C"] {
        project.add_track(name).unwrap();
    }
    for start in [Tick(10), Tick(900)] {
        project.add_clip(A, AssetId(1), start, 0, 500).unwrap();
    }
    for (track, position) in [(A, 0), (A, 1), (B, 0)] {
        project.apply(device(track, position)).unwrap();
    }
    assert_eq!(project.next_id(), 11);
    project
}

fn spec(text: &str) -> ChangeSet {
    let id = |name: &str| match name {
        "A" => 3,
        "B" => 4,
        "C" => 5,
        "D1" => 8,
        "D2" => 9,
        "D3" => 10,
        _ => panic!("unknown name {name}"),
    };
    let mut set = ChangeSet::default();
    for word in text.split_whitespace() {
        let (name, rest) = word.split_once('=').unwrap_or((word, ""));
        match name {
            "global" => set.global = true,
            "transport" => set.transport = true,
            "presentation" => set.presentation = true,
            "created" => set.created.push(rest.parse().unwrap()),
            "lane" => drop(set.lanes.insert(LaneId(rest.parse().unwrap()))),
            "note" => drop(set.notes.insert(ClipId(rest.parse().unwrap()))),
            "track" => set.tracks.extend(rest.split(',').map(|n| TrackId(id(n)))),
            _ => {
                let (target, value) = rest.split_once(':').unwrap();
                let target = match (name, target.split_once('.')) {
                    ("gain", _) => Target::Gain(TrackId(id(target))),
                    ("pan", _) => Target::Pan(TrackId(id(target))),
                    ("param", Some((device, name))) => Target::Param(Addr {
                        device: DeviceId(id(device)),
                        key: key(name),
                    }),
                    _ => panic!("bad word {word}"),
                };
                set.params.push((target, value.parse().unwrap()));
            }
        }
    }
    set
}

macro_rules! rows {
    ($($name:literal: $command:expr => $forward:literal, $backward:literal;)*) => {
        vec![$(($name, $command, $forward, $backward)),*]
    };
}

fn rows() -> Vec<(&'static str, Command, &'static str, &'static str)> {
    let tempo = |bpm| Command::SetTempoMap {
        tempo_map: TempoMap::constant(Tempo::from_bpm(bpm).unwrap()),
    };
    let meter = |beats| Command::SetMeterMap {
        meter_map: MeterMap::constant(Meter::new(beats, 4).unwrap()),
    };
    let looped = Command::SetLoopRange(Some(LoopRange {
        start: Tick(0),
        end: Tick(960),
    }));
    let batch = Command::Batch(vec![
        param(D1, "cutoff", 0.6),
        param(D1, "cutoff", 0.7),
        rename(A, "Z"),
        Command::AddTrack { name: "D".into() },
        mix(A, 0.5, 0.0, false, false),
        param(D1, "cutoff", 0.5),
    ]);
    let flagged = [rename(A, "Z"), looped.clone(), tempo(90)];
    let sandwich = [rename(A, "A"), Command::SetLoopRange(None), tempo(120)]
        .into_iter()
        .chain(flagged.clone())
        .chain(flagged)
        .collect();
    rows! {
        "add track": Command::AddTrack { name: "D".into() } => "global created=11", "global";
        "remove track": Command::RemoveTrack { id: C } => "global", "global";
        "rename": rename(A, "Z") => "presentation", "presentation";
        "rename to the same name": rename(A, "A") => "", "";
        "move track": Command::MoveTrack { id: A, position: 2 } => "global", "global";
        "move track in place": Command::MoveTrack { id: A, position: 0 } => "", "";
        "gain": mix(A, 0.5, 0.0, false, false) => "gain=A:0.5", "gain=A:1";
        "pan": mix(A, 1.0, -0.25, false, false) => "pan=A:-0.25", "pan=A:0";
        "mute": mix(A, 1.0, 0.0, true, false) => "global", "global";
        "solo": mix(A, 1.0, 0.0, false, true) => "global", "global";
        "gain, pan and mute": mix(A, 0.5, -0.25, true, false) => "gain=A:0.5 pan=A:-0.25 global", "gain=A:1 pan=A:0 global";
        "mix to the same mix": mix(A, 1.0, 0.0, false, false) => "", "";
        "add asset": Command::AddAsset { rel_path: "audio/new.wav".into(), content_hash: "c".repeat(64), channels: 1, sample_rate: 48_000, frames: 1_000 } => "global created=11", "global";
        "remove asset": Command::RemoveAsset { id: AssetId(2) } => "global", "global";
        "add clip": Command::AddClip { track: B, asset: AssetId(1), start: Tick(100), source_offset: 0, source_frames: 100 } => "track=B created=11", "track=B";
        "remove clip": Command::RemoveClip { id: X } => "track=A", "track=A";
        "move clip on its track": Command::MoveClip { id: X, track: A, start: Tick(50) } => "track=A", "track=A";
        "move clip to another track": Command::MoveClip { id: X, track: B, start: Tick(10) } => "track=A,B", "track=A,B";
        "move clip in place": Command::MoveClip { id: X, track: A, start: Tick(10) } => "", "";
        "trim clip": Command::TrimClip { id: X, start: Tick(20), source_offset: 5, source_frames: 100 } => "track=A", "track=A";
        "trim clip to its own range": Command::TrimClip { id: X, start: Tick(10), source_offset: 0, source_frames: 500 } => "", "";
        "tempo": tempo(90) => "global", "global";
        "tempo to the same map": tempo(120) => "", "";
        "meter": meter(3) => "global", "global";
        "meter to the same map": meter(4) => "", "";
        "loop range": looped => "transport", "transport";
        "loop range to none": Command::SetLoopRange(None) => "", "";
        "edge fade mode": Command::SetEdgeFades(EdgeFades { mode: EdgeFadeMode::OnDemand, ..EdgeFades::LEGACY }) => "global", "global";
        "edge fade length": Command::SetEdgeFades(EdgeFades { length_us: 2_000, ..EdgeFades::LEGACY }) => "global", "global";
        "edge fades to the same settings": Command::SetEdgeFades(EdgeFades::LEGACY) => "", "";
        "add device": device(B, 1) => "track=B created=11", "track=B";
        "remove device": Command::RemoveDevice { id: D1 } => "track=A", "track=A";
        "move device in its chain": Command::MoveDevice { id: DeviceId(9), track: A, position: 0 } => "track=A", "track=A";
        "move device to another track": Command::MoveDevice { id: D1, track: B, position: 0 } => "track=A,B", "track=A,B";
        "move device in place": Command::MoveDevice { id: D1, track: A, position: 0 } => "", "";
        "disable device": Command::SetDeviceEnabled { id: D1, enabled: false } => "track=A", "track=A";
        "enable an enabled device": Command::SetDeviceEnabled { id: D1, enabled: true } => "", "";
        "param": param(D1, "cutoff", 0.75) => "param=D1.cutoff:0.75", "param=D1.cutoff:0.5";
        "new param key": param(D1, "res", 0.25) => "param=D1.res:0.25", "track=A";
        "new param key on B": param(DeviceId(10), "res", 0.25) => "param=D3.res:0.25", "track=B";
        "param to the same value": param(D1, "cutoff", 0.5) => "", "";
        "batch": batch => "gain=A:0.5 param=D1.cutoff:0.5 presentation global created=11", "gain=A:1 param=D1.cutoff:0.5 presentation global";
        "batch of no-ops around the setters of three flags": Command::Batch(sandwich) => "global transport presentation", "global transport presentation";
        "batch that sets a parameter and removes its device": Command::Batch(vec![param(D1, "cutoff", 0.9), Command::RemoveDevice { id: D1 }]) => "param=D1.cutoff:0.9 track=A", "param=D1.cutoff:0.5 track=A";
    }
}

#[test]
fn every_command_gives_its_exact_change_set_and_so_do_its_undo_and_redo() {
    for (name, command, forward, backward) in rows() {
        let (forward, backward) = (spec(forward), spec(backward));
        let (mut project, mut history) = (world(), History::new());
        let done = history.do_changes(&mut project, command).unwrap();
        assert_eq!(done, forward, "do: {name}");
        let undone = history.undo_changes(&mut project).unwrap();
        assert_eq!(undone, Some(backward), "undo: {name}");
        let redone = history.redo_changes(&mut project).unwrap();
        assert_eq!(redone, Some(forward), "redo: {name}");
        assert_eq!(history.redo_changes(&mut project).unwrap(), None);
    }
}

#[test]
fn a_group_gives_each_command_its_own_set_and_a_drag_its_first_old_and_last_new_value() {
    let gains = |values: [f32; 3]| values.map(|gain| mix(A, gain, 0.0, false, false)).to_vec();
    let cutoffs = [0.6, 0.7, 0.8].map(|value| param(D1, "cutoff", value));
    let moved = |track, start| Command::MoveClip {
        id: X,
        track,
        start: Tick(start),
    };
    let looped = Command::SetLoopRange(Some(LoopRange {
        start: Tick(0),
        end: Tick(960),
    }));
    #[rustfmt::skip]
    let cases = [
        (gains([0.5, 0.25, 0.125]), "gain=A:0.5|gain=A:0.25|gain=A:0.125", "gain=A:1", "gain=A:0.125"),
        (gains([0.5, 1.0, 1.0]), "gain=A:0.5|gain=A:1|", "", ""),
        (cutoffs.to_vec(), "param=D1.cutoff:0.6|param=D1.cutoff:0.7|param=D1.cutoff:0.8", "param=D1.cutoff:0.5", "param=D1.cutoff:0.8"),
        (vec![moved(B, 20), moved(C, 30)], "track=A,B|track=B,C", "track=A,C", "track=A,C"),
        (vec![param(D1, "cutoff", 0.6), rename(A, "Z"), param(D1, "cutoff", 0.7)], "param=D1.cutoff:0.6|presentation|param=D1.cutoff:0.7", "param=D1.cutoff:0.5 presentation", "param=D1.cutoff:0.7 presentation"),
        (vec![rename(A, "Z"), looped, Command::AddClip { track: B, asset: AssetId(1), start: Tick(5), source_offset: 0, source_frames: 5 }], "presentation|transport|track=B created=11", "presentation transport track=B", "presentation transport track=B created=11"),
    ];
    for (commands, each, undone, redone) in cases {
        let (mut project, mut history) = (world(), History::new());
        history.begin_group().unwrap();
        let seen: Vec<ChangeSet> = commands
            .into_iter()
            .map(|command| history.do_changes(&mut project, command).unwrap())
            .collect();
        history.end_group().unwrap();
        assert_eq!(seen, each.split('|').map(spec).collect::<Vec<_>>());
        let got = history.undo_changes(&mut project).unwrap();
        assert_eq!(got, Some(spec(undone)), "{each}");
        let got = history.redo_changes(&mut project).unwrap();
        assert_eq!(got, Some(spec(redone)), "{each}");
    }
}

#[test]
fn merge_unions_every_field_and_is_empty_only_when_every_field_is() {
    #[rustfmt::skip]
    let words = ["", "global", "transport", "presentation", "track=A", "gain=A:1", "created=1", "lane=1", "note=5"];
    for (index, left) in words.iter().enumerate() {
        assert_eq!(spec(left).is_empty(), left.is_empty(), "{left}");
        for right in &words[index + 1..] {
            for (first, second) in [(left, right), (right, left)] {
                let mut merged = spec(first);
                merged.merge(spec(second));
                let joined = spec(&format!("{left} {right}"));
                assert_eq!(merged, joined, "{first} + {second}");
            }
        }
    }
    let mut merged = spec("param=D1.cutoff:0.1 gain=A:0.2 created=1");
    merged.merge(spec("param=D1.cutoff:0.3 pan=B:0.4 created=2"));
    let expected = "gain=A:0.2 param=D1.cutoff:0.3 pan=B:0.4 created=1 created=2";
    assert_eq!(merged, spec(expected));
}

fn diff(a: &Project, b: &Project) -> ChangeSet {
    let order = |p: &Project| p.tracks().iter().map(|t| t.id).collect::<Vec<_>>();
    let shape = |p: &Project, t: &Track| {
        let mut devices = t.devices.clone();
        devices.iter_mut().for_each(|d| d.params.clear());
        let clips = p.clips().values().filter(|clip| clip.track == t.id);
        (devices, clips.copied().collect::<Vec<Clip>>())
    };
    let mut set = ChangeSet {
        global: (a.tempo_map(), a.meter_map(), a.assets(), order(a))
            != (b.tempo_map(), b.meter_map(), b.assets(), order(b)),
        transport: a.loop_range() != b.loop_range(),
        ..ChangeSet::default()
    };
    for &track in a.saved_inserts().keys().chain(b.saved_inserts().keys()) {
        if a.saved_insert(track) != b.saved_insert(track) {
            set.tracks.insert(track);
        }
    }
    let mut params = BTreeMap::new();
    for new in b.tracks() {
        let Some(old) = a.tracks().iter().find(|t| t.id == new.id) else {
            continue;
        };
        set.presentation |= old.name != new.name;
        set.global |= (old.mix.mute, old.mix.solo) != (new.mix.mute, new.mix.solo);
        let mixes = [
            (Target::Gain(new.id), old.mix.gain, new.mix.gain),
            (Target::Pan(new.id), old.mix.pan, new.mix.pan),
        ];
        for (target, _, now) in mixes.into_iter().filter(|(_, was, now)| was != now) {
            params.insert(target, f64::from(now));
        }
        if shape(a, old) != shape(b, new) {
            set.tracks.insert(new.id);
        }
        for device in &new.devices {
            let Some(was) = old.devices.iter().find(|d| d.id == device.id) else {
                continue;
            };
            for (name, value) in &device.params {
                if was.params.get(name) != Some(value) {
                    let key = name.clone();
                    params.insert(
                        Target::Param(Addr {
                            device: device.id,
                            key,
                        }),
                        *value,
                    );
                }
            }
            if was
                .params
                .keys()
                .any(|name| !device.params.contains_key(name))
            {
                set.tracks.insert(new.id);
            }
        }
    }
    set.params = params.into_iter().collect();
    set
}

fn union(into: &mut ChangeSet, from: &ChangeSet) {
    let mut params: BTreeMap<Target, f64> = into.params.drain(..).collect();
    params.extend(from.params.iter().cloned());
    into.params = params.into_iter().collect();
    into.tracks.extend(&from.tracks);
    into.created.extend(&from.created);
    into.global |= from.global;
    into.transport |= from.transport;
    into.presentation |= from.presentation;
}

fn sorted(mut set: ChangeSet) -> ChangeSet {
    set.params.sort_by(|left, right| left.0.cmp(&right.0));
    set
}

fn flatten(command: &Command) -> Vec<Command> {
    match command {
        Command::Batch(members) if !members.is_empty() => {
            members.iter().flat_map(flatten).collect()
        }
        other => vec![other.clone()],
    }
}

struct Stream {
    project: Project,
    history: History,
    stacks: [Vec<(ChangeSet, ChangeSet)>; 2],
    random: SplitMix64,
    sets: Vec<ChangeSet>,
}

impl Stream {
    fn step(&mut self) -> &'static str {
        let label = match self.random.choose(10) {
            0..=5 => self.apply(),
            6..=7 => self.replay(true),
            _ => self.replay(false),
        };
        validate_project(&self.project).unwrap();
        label
    }

    fn apply(&mut self) -> &'static str {
        let command = random_command(&self.project, &mut self.random, 0);
        let before = self.project.snapshot();
        let mut shadow = before.snapshot();
        let members = flatten(&command);
        let mut diffs = Vec::new();
        for member in &members {
            let prior = shadow.snapshot();
            if shadow.apply(member.clone()).is_err() {
                break;
            }
            diffs.push((diff(&prior, &shadow), diff(&shadow, &prior)));
        }
        let result = self.history.do_changes(&mut self.project, command);
        if diffs.len() != members.len() {
            assert!(
                result.is_err() && self.project == before,
                "accepted what the members refused"
            );
            return "rejected";
        }
        let got = result.expect("refused what the members accepted");
        assert!(self.project == shadow);
        let (mut forward, mut backward) = (ChangeSet::default(), ChangeSet::default());
        diffs.iter().for_each(|(f, _)| union(&mut forward, f));
        diffs
            .iter()
            .rev()
            .for_each(|(_, b)| union(&mut backward, b));
        forward.created = (before.next_id()..self.project.next_id()).collect();
        assert_eq!(sorted(got.clone()), forward);
        self.sets.push(got);
        self.stacks[0].push((forward, backward));
        self.stacks[1].clear();
        "done"
    }

    fn replay(&mut self, undo: bool) -> &'static str {
        let got = match undo {
            true => self.history.undo_changes(&mut self.project),
            false => self.history.redo_changes(&mut self.project),
        };
        let (from, to) = if undo { (0, 1) } else { (1, 0) };
        match (self.stacks[from].pop(), got.unwrap()) {
            (None, None) => "empty",
            (Some(pair), Some(got)) => {
                let (forward, backward) = pair.clone();
                assert_eq!(sorted(got.clone()), if undo { backward } else { forward });
                self.sets.push(got);
                self.stacks[to].push(pair);
                ["redone", "undone"][to]
            }
            _ => panic!("the history and the model disagree about the stacks"),
        }
    }
}

#[test]
fn seeded_streams_give_exactly_the_independent_diff_of_every_command_undo_and_redo() {
    let seeds = [
        (0x0123_4567_89AB_CDEF, 2_000),
        (7, 1_000),
        (0xFEED_FACE, 1_000),
    ];
    for (seed, steps) in seeds {
        let mut stream = Stream {
            project: world(),
            history: History::with_limit(100_000),
            stacks: Default::default(),
            random: SplitMix64(seed),
            sets: Vec::new(),
        };
        let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
        for _ in 0..steps {
            *seen.entry(stream.step()).or_default() += 1;
        }
        let with = |holds: fn(&ChangeSet) -> bool| stream.sets.iter().filter(|s| holds(s)).count();
        #[rustfmt::skip]
        let counts = [
            ("done", seen["done"], 300), ("rejected", seen["rejected"], 120), ("undone", seen["undone"], 150),
            ("redone", seen["redone"], 40), ("params", with(|s| !s.params.is_empty()), 40),
            ("tracks", with(|s| !s.tracks.is_empty()), 300), ("global", with(|s| s.global), 180),
            ("created", with(|s| !s.created.is_empty()), 100), ("presentation", with(|s| s.presentation), 8),
            ("transport", with(|s| s.transport), 10), ("empty", with(ChangeSet::is_empty), 4),
        ];
        for (what, count, least) in counts {
            assert!(
                count >= least * steps / 1000,
                "{seed:#x} {what}: {count} of {steps}"
            );
        }
    }
}

#[test]
fn saved_insert_changes_touch_only_the_actual_owners_through_undo_and_redo() {
    use purloom_core::{SavedInsert, SavedInsertFormat};

    let save = |track, slot_id, byte: u8| Command::SetSavedInsert {
        track,
        insert: Some(SavedInsert {
            slot_id,
            format: SavedInsertFormat::Clap,
            stable_id: "org.example.synth".into(),
            name: "Synth".into(),
            version: "1".into(),
            binary_hash: [17; 32],
            state: [byte].into(),
            state_hash: *blake3::hash(&[byte]).as_bytes(),
        }),
    };
    let clear = |track| Command::SetSavedInsert {
        track,
        insert: None,
    };
    let mut project = world();
    project.apply(save(A, 51, 6)).unwrap();
    let mut history = History::new();

    for (command, expected) in [
        (save(B, 52, 6), "track=B"),
        (save(B, 52, 8), "track=B"),
        (clear(B), "track=B"),
        (save(B, 52, 8), "track=B"),
        (Command::Batch(vec![clear(B), save(C, 52, 8)]), "track=B,C"),
        (Command::RemoveTrack { id: C }, "global track=C"),
    ] {
        let before = project.snapshot();
        let done = history.do_changes(&mut project, command).unwrap();
        let after = project.snapshot();
        assert_eq!(done, spec(expected));
        assert_eq!(done, diff(&before, &after));
        assert_eq!(
            history.undo_changes(&mut project).unwrap(),
            Some(diff(&after, &before))
        );
        assert!(project == before);
        assert_eq!(history.redo_changes(&mut project).unwrap(), Some(done));
        assert!(project == after);
    }
}
