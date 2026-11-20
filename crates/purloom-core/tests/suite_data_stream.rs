mod suite_common;
mod suite_data;

use std::collections::{BTreeMap, BTreeSet};

use purloom_core::*;
use serde_json::json;
use suite_common::*;
use suite_data::*;

const SEEDS: [u64; 8] = [
    1,
    2,
    3,
    0x00C0_FFEE,
    0xDEAD_BEEF,
    7_777,
    31_337,
    0x5EED_5EED,
];
const NONE: u64 = 999_999;
const KEYS: [&str; 4] = ["a", "b", "gain", "p"];

#[derive(Default)]
struct Pool {
    tracks: Vec<TrackId>,
    top: Vec<DeviceId>,
    devices: Vec<DeviceId>,
    leaves: Vec<DeviceId>,
    nodes: Vec<DeviceId>,
    suites: Vec<DeviceId>,
    wires: Vec<WireId>,
    panels: Vec<(DeviceId, PanelId)>,
    assets: Vec<AssetId>,
    clips: Vec<ClipId>,
}

fn collect(device: &Device, nested: bool, pool: &mut Pool) {
    pool.devices.push(device.id);
    if nested {
        pool.nodes.push(device.id);
    }
    let Some(inner) = device.inner.as_deref() else {
        pool.leaves.push(device.id);
        return;
    };
    pool.suites.push(device.id);
    pool.wires.extend(inner.wires.iter().map(|wire| wire.id));
    pool.panels
        .extend(inner.panels.iter().map(|panel| (device.id, panel.id)));
    inner
        .nodes
        .iter()
        .for_each(|node| collect(node, true, pool));
}

fn pool(project: &Project) -> Pool {
    let mut pool = Pool::default();
    for track in project.tracks() {
        pool.tracks.push(track.id);
        for device in &track.devices {
            pool.top.push(device.id);
            collect(device, false, &mut pool);
        }
    }
    pool.assets = project.assets().keys().copied().collect();
    pool.clips = project.clips().keys().copied().collect();
    pool
}

fn pick<T: Copy>(random: &mut SplitMix64, items: &[T], missing: T) -> T {
    if items.is_empty() || random.below(40) == 0 {
        missing
    } else {
        items[random.below(items.len())]
    }
}

fn value(random: &mut SplitMix64) -> f64 {
    match random.below(30) {
        0 => 1.5,
        n => (n % 17) as f64 / 16.0,
    }
}

#[rustfmt::skip]
fn small_suite(random: &mut SplitMix64) -> Suite {
    let count = 1 + random.below(3) as u64;
    let mut suite = Suite {
        name: format!("s{}", random.below(100)),
        nodes: (1..=count).map(|id| leaf(id, "osc", &[("p", 0.5)])).collect(),
        wires: (1..count).map(|id| wire(10 + id, end(Some(id), "out"), end(Some(id + 1), "in"), 0.5)).collect(),
        exposed: vec![exposed("x", 1, "p")],
        ..Suite::default()
    };
    if random.below(2) == 0 {
        suite.presets.push(preset(50, "q", &[("x", 0.25)]));
        suite.panels.push(panel(60, "pp", &[("c", "x")], json!({ "k": [1, 2] })));
    }
    suite
}

fn init(random: &mut SplitMix64) -> Suite {
    match random.below(6) {
        0 => synth(),
        1 => nested(1 + random.below(3)),
        _ => small_suite(random),
    }
}

#[rustfmt::skip]
fn replacement(random: &mut SplitMix64, project: &Project, id: DeviceId, others: &[u64]) -> Command {
    let mut old = Vec::new();
    project.device(id).iter().for_each(|device| order(device, &mut old));
    let mut kept: Vec<u64> = old.into_iter().skip(1).collect();
    let mut fresh = project.next_id() + random.below(3) as u64;
    let mut take = |random: &mut SplitMix64| match random.below(24) {
        0 => pick(random, others, NONE),
        1 => project.next_id() - 1,
        2 => id.0,
        _ if !kept.is_empty() && random.below(2) == 0 => kept.swap_remove(random.below(kept.len())),
        _ => {
            fresh += 1;
            fresh - 1
        }
    };
    let nodes: Vec<u64> = (0..random.below(4)).map(|_| take(random)).collect();
    let mut suite = Suite {
        name: "r".to_owned(),
        nodes: nodes.iter().map(|id| leaf(*id, "svf", &[("p", 0.25)])).collect(),
        ..Suite::default()
    };
    for pair in nodes.windows(2) {
        suite.wires.push(wire(take(random), end(Some(pair[0]), "out"), end(Some(pair[1]), "in"), 0.5));
    }
    if let Some(first) = nodes.first() {
        suite.exposed.push(exposed("x", *first, "p"));
    }
    if random.below(3) == 0 {
        suite.panels.push(panel(take(random), "pp", &[("c", "x")], json!(null)));
    }
    if random.below(3) == 0 {
        suite.presets.push(preset(take(random), "q", &[("x", 0.5)]));
    }
    let leafy = random.below(5) == 0;
    let inner = (!leafy || random.below(10) == 0).then(|| Box::new(suite));
    let params: BTreeMap<ParamKey, f64> = if leafy { [(key("p"), value(random))].into() } else { BTreeMap::new() };
    let kind_name = if leafy { "osc" } else { SUITE_KIND };
    Command::ReplaceInstance { id, kind: kind(kind_name), module_version: 1 + random.below(3) as u32, params, inner }
}

fn small_or_edge_tick(random: &mut SplitMix64) -> Tick {
    Tick(match random.below(6) {
        0 => MAX_TIME - random.below(4) as i64,
        _ => random.below(100) as i64,
    })
}

fn random_command(project: &Project, random: &mut SplitMix64) -> Command {
    if random.below(25) == 0 {
        let steps = 1 + random.below(3);
        return Command::Batch(
            (0..steps)
                .map(|_| single_command(project, random))
                .collect(),
        );
    }
    single_command(project, random)
}

#[rustfmt::skip]
fn single_command(project: &Project, random: &mut SplitMix64) -> Command {
    let pool = pool(project);
    let track = pick(random, &pool.tracks, TrackId(NONE));
    let top = pick(random, &pool.top, DeviceId(NONE));
    let device = pick(random, &pool.devices, DeviceId(NONE));
    let suite = pick(random, &pool.suites, DeviceId(NONE));
    let key_of = |random: &mut SplitMix64| KEYS[random.below(KEYS.len())];
    let owned = |owner: DeviceId| project.device(owner).and_then(|device| device.inner.as_deref()).cloned().unwrap_or_default();
    let others: Vec<u64> = pool.devices.iter().map(|id| id.0).chain(pool.assets.iter().map(|id| id.0)).chain(pool.clips.iter().map(|id| id.0)).chain(pool.tracks.iter().map(|id| id.0)).collect();
    match random.below(50) {
        0 => Command::AddTrack { name: format!("T{}", random.below(1_000)) },
        1 if random.below(4) == 0 => Command::RemoveTrack { id: track },
        2 => Command::AddDevice { track, position: random.below(3), kind: kind("gain"), module_version: 1, enabled: true, params: [(key("p"), value(random))].into() },
        3..=5 => add_suite(track, random.below(3), init(random)),
        6 => Command::RemoveDevice { id: if random.below(6) == 0 { device } else { top } },
        7 => Command::MoveDevice { id: top, track, position: random.below(3) },
        8 => Command::SetDeviceEnabled { id: device, enabled: random.below(2) == 0 },
        9 | 10 => {
            let leaf = pick(random, &pool.leaves, DeviceId(NONE));
            Command::SetDeviceParam { id: leaf, key: key(key_of(random)), value: value(random) }
        }
        11 | 12 => Command::AddNode { owner: suite, kind: kind("osc"), module_version: 1, params: BTreeMap::new(), inner: (random.below(4) == 0).then(|| SuiteInit(init(random))) },
        13 => Command::RemoveNode { id: pick(random, &pool.nodes, DeviceId(NONE)) },
        14 | 15 => {
            let nodes: Vec<DeviceId> = owned(suite).nodes.iter().map(|node| node.id).collect();
            let a = pick(random, &nodes, DeviceId(NONE));
            let b = pick(random, &nodes, DeviceId(NONE));
            Command::Connect { owner: suite, from: end(Some(a.0), "out"), to: end(Some(b.0), "in"), amount: random.below(9) as f64 / 4.0 - 1.0 }
        }
        16 => Command::Disconnect { id: pick(random, &pool.wires, WireId(NONE)) },
        17 => Command::SetWireAmount { id: pick(random, &pool.wires, WireId(NONE)), amount: random.below(9) as f64 / 4.0 - 1.0 },
        18 => Command::SetSuitePorts { owner: suite, ports: vec![port(key_of(random), PortDomain::Audio, PortDir::Out, 1 + random.below(2) as u8)] },
        19 => {
            let nodes: Vec<DeviceId> = owned(suite).nodes.iter().map(|node| node.id).collect();
            let at = pick(random, &nodes, DeviceId(NONE));
            Command::SetExposed { owner: suite, exposed: vec![exposed(key_of(random), at.0, key_of(random))] }
        }
        20 => Command::SetPresets { owner: suite, presets: vec![preset(0, "n", &[(key_of(random), value(random))])] },
        21 => Command::SetPanel { owner: suite, panel: panel(0, "n", &[("c", key_of(random))], json!(null)) },
        22 => {
            let (owner, id) = pick(random, &pool.panels, (DeviceId(NONE), PanelId(NONE)));
            Command::RemovePanel { owner, id }
        }
        23..=28 => Command::DuplicateDevice { id: if random.below(8) == 0 { device } else { top }, track, position: random.below(4), with_lanes: random.below(2) == 0 },
        29 => Command::MoveTrack { id: track, position: random.below(pool.tracks.len() + 1) },
        30 => Command::MoveClip { id: pick(random, &pool.clips, ClipId(NONE)), track, start: small_or_edge_tick(random) },
        31 => Command::TrimClip { id: pick(random, &pool.clips, ClipId(NONE)), start: small_or_edge_tick(random), source_offset: random.below(40) as i64, source_frames: random.below(12) as i64 },
        32 => Command::SetTempoMap { tempo_map: TempoMap::constant(Tempo::from_bpm([60, 120, 240, 999][random.below(4)]).unwrap()) },
        33 => Command::SetMeterMap { meter_map: MeterMap::constant(Meter::new(2 + random.below(3) as u8, 4).unwrap()) },
        40 => Command::AddAsset { rel_path: format!("a{}.wav", random.below(8)), content_hash: "a".repeat(64), channels: 1, sample_rate: 48_000, frames: 1_000 },
        41 | 42 => Command::AddClip { track, asset: pick(random, &pool.assets, AssetId(NONE)), start: Tick(random.below(100) as i64), source_offset: 0, source_frames: 10 },
        43 => Command::RemoveClip { id: pick(random, &pool.clips, ClipId(NONE)) },
        44 => Command::RemoveAsset { id: pick(random, &pool.assets, AssetId(NONE)) },
        45 => Command::RenameTrack { id: track, name: format!("R{}", random.below(100)) },
        46 => Command::SetTrackMix { id: track, mix: TrackMix { gain: 0.5, pan: 0.25, mute: random.below(2) == 0, solo: false } },
        47 => Command::SetLoopRange((random.below(3) != 0).then(|| LoopRange { start: Tick(10), end: Tick(10 * random.below(8) as i64) })),
        _ => replacement(random, project, device, &others),
    }
}

#[rustfmt::skip]
fn changed_tracks(before: &Project, after: &Project) -> BTreeSet<TrackId> {
    after
        .tracks()
        .iter()
        .filter(|track| before.tracks().iter().find(|old| old.id == track.id).is_none_or(|old| old.devices != track.devices))
        .map(|track| track.id)
        .collect()
}

fn new_ids(before: &Project, after: &Project) -> Vec<u64> {
    let known: BTreeSet<u64> = all_ids(before).into_iter().collect();
    created_ids(all_ids(after).into_iter().filter(|id| !known.contains(id)))
}

fn name_of(command: &Command) -> String {
    format!("{command:?}")
        .chars()
        .take_while(|character| character.is_alphanumeric())
        .collect()
}

fn resolves(device: &Device, key: &ParamKey) -> bool {
    let Some(inner) = device.inner.as_deref() else {
        return true;
    };
    match inner.exposed.iter().find(|exposed| exposed.key == *key) {
        Some(exposed) => inner
            .nodes
            .iter()
            .find(|node| node.id == exposed.node)
            .is_some_and(|node| resolves(node, &exposed.target)),
        None => inner.ports.iter().any(|port| port.key == *key),
    }
}

#[rustfmt::skip]
fn lost(device: &Device, out: &mut Vec<Dangling>) {
    let Some(inner) = device.inner.as_deref() else {
        return;
    };
    let owner = device.id;
    for exposed in inner.exposed.iter().filter(|exposed| !resolves(device, &exposed.key)) {
        out.push(Dangling { owner, item: DanglingItem::Exposed(exposed.key.clone()) });
    }
    for panel in &inner.panels {
        for binding in panel.bindings.iter().filter(|binding| !resolves(device, &binding.exposed)) {
            out.push(Dangling { owner, item: DanglingItem::Binding { panel: panel.id, control: binding.control.clone() } });
        }
    }
    for preset in &inner.presets {
        for key in preset.values.keys().filter(|key| !resolves(device, key)) {
            out.push(Dangling { owner, item: DanglingItem::PresetValue { preset: preset.id, key: key.clone() } });
        }
    }
    inner.nodes.iter().for_each(|node| lost(node, out));
}

fn check_dangling(project: &Project, label: &str) {
    let mut expected = Vec::new();
    for track in project.tracks() {
        track
            .devices
            .iter()
            .for_each(|device| lost(device, &mut expected));
    }
    assert_eq!(project.dangling(), expected, "{label}");
}

#[rustfmt::skip]
fn check_content(echo: &Command, before: &Project, project: &Project, label: &str) {
    match echo {
        Command::ReplaceInstance { id, kind, module_version, params, inner } => {
            let old = before.device(*id).unwrap();
            let expected = Device { id: *id, kind: kind.clone(), module_version: *module_version, enabled: old.enabled, params: params.clone(), assets: Default::default(), def: old.def, inner: inner.clone() };
            assert_eq!(project.device(*id), Some(&expected), "{label}");
            assert_eq!(project.owner_track(*id), before.owner_track(*id), "{label}");
        }
        Command::DuplicateDevice { id, track, position, .. } => {
            let source = before.device(*id).unwrap();
            let (expected, _) = expected_copy(source, before.next_id());
            let devices = &project.tracks().iter().find(|candidate| candidate.id == *track).unwrap().devices;
            assert_eq!(devices[*position], expected, "{label}");
            assert_eq!(project.device(*id), Some(source), "{label}");
        }
        _ => {}
    }
}

#[rustfmt::skip]
fn run(seed: u64, tally: &mut BTreeMap<String, [u32; 2]>) {
    let mut random = SplitMix64(seed);
    let mut project = Project::new();
    project.add_track("T0").unwrap();
    let start = project.snapshot();
    let mut history = History::with_byte_budget(10_000, 1 << 30);
    let mut states = vec![project.snapshot()];
    let mut at = 0;
    for step in 0..1_000 {
        let label = format!("seed {seed} step {step}");
        let before = project.snapshot();
        match random.below(100) {
            0..=9 => {
                let moved = history.undo(&mut project).unwrap();
                assert_eq!(moved, at > 0, "{label}");
                at -= usize::from(moved);
                assert!(same_modulo_next_id(&project, &states[at]), "{label}");
            }
            10..=14 => {
                let moved = history.redo(&mut project).unwrap();
                assert_eq!(moved, at + 1 < states.len(), "{label}");
                at += usize::from(moved);
                assert!(same_modulo_next_id(&project, &states[at]), "{label}");
            }
            _ => {
                let command = random_command(&project, &mut random);
                let mine = matches!(command, Command::DuplicateDevice { .. } | Command::ReplaceInstance { .. });
                let echo = mine.then(|| command.clone());
                let replaced = match &command {
                    Command::ReplaceInstance { id, .. } => Some(*id),
                    _ => None,
                };
                let counts = tally.entry(name_of(&command)).or_default();
                match history.do_changes(&mut project, command) {
                    Ok(changes) => {
                        counts[0] += 1;
                        states.truncate(at + 1);
                        states.push(project.snapshot());
                        at += 1;
                        if mine {
                            assert_eq!(changes.tracks, changed_tracks(&before, &project), "{label}");
                            assert_eq!(created_ids(changes.created.clone()), new_ids(&before, &project), "{label}");
                            assert!(!changes.global && changes.params.is_empty() && changes.lanes.is_empty(), "{label}");
                            assert_subtree(&project, replaced.unwrap_or_else(|| DeviceId(changes.created[0])));
                            check_content(echo.as_ref().unwrap(), &before, &project, &label);
                        }
                    }
                    Err(_) => {
                        counts[1] += 1;
                        assert!(project == before, "{label}");
                    }
                }
            }
        }
        validate_project(&project).unwrap_or_else(|error| panic!("{label}: {error:?}"));
        assert!(project.next_id() >= before.next_id(), "{label}");
        assert_gone(&project, &before);
        if step % 25 == 0 {
            assert_present(&project);
        }
        check_dangling(&project, &label);
    }
    while history.redo(&mut project).unwrap() {}
    let end = project.snapshot();
    while history.undo(&mut project).unwrap() {}
    assert!(same_modulo_next_id(&project, &start), "seed {seed}");
    assert_eq!(project.next_id(), end.next_id(), "seed {seed}");
    validate_project(&project).unwrap();
    assert_present(&project);
    while history.redo(&mut project).unwrap() {}
    assert!(project == end, "seed {seed}");
    assert_present(&project);
}

#[test]
#[rustfmt::skip]
fn seeded_streams_with_duplicates_and_replacements_keep_every_invariant_and_undo_exactly() {
    let mut tally = BTreeMap::new();
    for seed in SEEDS {
        run(seed, &mut tally);
    }
    for name in ["DuplicateDevice", "ReplaceInstance", "AddSuiteDevice", "AddNode", "Connect", "SetExposed", "SetPanel", "RemoveNode", "AddAsset", "AddClip", "RemoveClip", "RenameTrack", "SetTrackMix", "SetLoopRange", "MoveTrack", "MoveClip", "TrimClip", "SetTempoMap", "Batch"] {
        let [done, failed] = tally.get(name).copied().unwrap_or_default();
        assert!(done >= 15, "{name} succeeded {done} times: {tally:?}");
        assert!(failed >= 1, "{name} never failed: {tally:?}");
    }
    let [meters, _] = tally.get("SetMeterMap").copied().unwrap_or_default();
    assert!(meters >= 15, "SetMeterMap succeeded {meters} times: {tally:?}");
}
