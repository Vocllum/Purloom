#[path = "suite_stream/oracle.rs"]
mod oracle;
mod suite_common;

use std::collections::BTreeMap;

use oracle::{check, new_ids};
use purloom_core::*;
use serde_json::{json, Value};
use suite_common::*;

#[rustfmt::skip]
const SEEDS: [u64; 8] = [1, 2, 3, 0x00C0_FFEE, 0xDEAD_BEEF, 7_777, 31_337, 0x5EED_5EED];
const KEYS: [&str; 5] = ["a", "b", "c", "gain", "p"];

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
    presets: Vec<(DeviceId, PresetId)>,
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
    pool.presets
        .extend(inner.presets.iter().map(|preset| (device.id, preset.id)));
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
    match random.below(40) {
        0 => 1.5,
        1 => f64::NAN,
        n => (n % 17) as f64 / 16.0,
    }
}

fn amount(random: &mut SplitMix64) -> f64 {
    match random.below(30) {
        0 => 2.0,
        1 => -0.0,
        n => (n % 17) as f64 / 8.0 - 1.0,
    }
}

fn key_of(random: &mut SplitMix64) -> &'static str {
    KEYS[random.below(KEYS.len())]
}

#[rustfmt::skip]
fn small_suite(random: &mut SplitMix64) -> Suite {
    let count = 1 + random.below(3) as u64;
    let mut suite = Suite {
        name: format!("s{}", random.below(100)),
        nodes: (1..=count).map(|id| leaf(id, "osc", &[("p", 0.5)])).collect(),
        wires: (1..count).map(|id| wire(10 + id, end(Some(id), "out"), end(Some(id + 1), "in"), 0.5)).collect(),
        ports: vec![port("audio_out", PortDomain::Audio, PortDir::Out, 1)],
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
    match random.below(8) {
        0 => synth(),
        1 => nested(1 + random.below(5)),
        2 => Suite::default(),
        _ => small_suite(random),
    }
}

fn blob(random: &mut SplitMix64) -> Value {
    match random.below(3) {
        0 => Value::Null,
        1 => json!(random.below(100)),
        _ => json!({ "a": [1, { "b": random.below(9) }] }),
    }
}

fn edit<T>(
    random: &mut SplitMix64,
    mut list: Vec<T>,
    add: impl FnOnce(&mut SplitMix64) -> T,
    change: impl FnOnce(&mut SplitMix64, &mut T),
) -> Vec<T> {
    match random.below(3) {
        0 if !list.is_empty() => drop(list.remove(random.below(list.len()))),
        1 => list.push(add(random)),
        _ if !list.is_empty() => {
            let at = random.below(list.len());
            change(random, &mut list[at]);
        }
        _ => {}
    }
    list
}

#[rustfmt::skip]
fn edit_ports(random: &mut SplitMix64, ports: Vec<SuitePort>) -> Vec<SuitePort> {
    let add = |random: &mut SplitMix64| {
        let domain = [PortDomain::Audio, PortDomain::Control, PortDomain::Event][random.below(3)];
        let dir = if random.below(2) == 0 { PortDir::In } else { PortDir::Out };
        let channels = if domain == PortDomain::Audio { 1 + random.below(2) as u8 } else { 1 };
        port(key_of(random), domain, dir, channels)
    };
    let flip = |_: &mut SplitMix64, port: &mut SuitePort| port.dir = if port.dir == PortDir::In { PortDir::Out } else { PortDir::In };
    edit(random, ports, add, flip)
}

#[rustfmt::skip]
fn edit_exposed(random: &mut SplitMix64, list: Vec<Exposed>, nodes: &[DeviceId]) -> Vec<Exposed> {
    let target = pick(random, nodes, DeviceId(999_999));
    let add = |random: &mut SplitMix64| exposed(key_of(random), target.0, key_of(random));
    let retarget = |random: &mut SplitMix64, entry: &mut Exposed| {
        entry.node = target;
        entry.target = key(key_of(random));
    };
    edit(random, list, add, retarget)
}

#[rustfmt::skip]
fn edit_presets(random: &mut SplitMix64, list: Vec<Preset>) -> Vec<Preset> {
    let add = |random: &mut SplitMix64| preset(0, "new", &[(key_of(random), value(random))]);
    let rewrite = |random: &mut SplitMix64, entry: &mut Preset| {
        entry.values.insert(key(key_of(random)), value(random));
    };
    edit(random, list, add, rewrite)
}

#[rustfmt::skip]
fn random_command(project: &Project, random: &mut SplitMix64) -> Command {
    let pool = pool(project);
    let track = pick(random, &pool.tracks, TrackId(999_999));
    let top = pick(random, &pool.top, DeviceId(999_999));
    let device = pick(random, &pool.devices, DeviceId(999_999));
    let suite = pick(random, &pool.suites, DeviceId(999_999));
    let owned = |owner: DeviceId| project.device(owner).and_then(|device| device.inner.as_deref()).cloned().unwrap_or_default();
    let nodes_of = |owner: DeviceId| owned(owner).nodes.iter().map(|node| node.id).collect::<Vec<_>>();
    let assets = || project.assets().keys().copied().collect::<Vec<_>>();
    let clips = || project.clips().keys().copied().collect::<Vec<_>>();
    let at = |random: &mut SplitMix64| Tick(random.below(8) as i64 * 960);
    match random.below(40) {
        0 => Command::AddTrack { name: format!("T{}", random.below(1_000)) },
        1 => Command::RenameTrack { id: track, name: format!("R{}", random.below(1_000)) },
        2 => Command::MoveTrack { id: track, position: random.below(4) },
        3 => Command::SetTrackMix {
            id: track,
            mix: TrackMix { gain: random.below(9) as f32 / 4.0, pan: random.below(5) as f32 / 2.0 - 1.0, mute: random.below(2) == 0, solo: random.below(5) == 0 },
        },
        4 if random.below(4) == 0 => Command::RemoveTrack { id: track },
        5 => Command::AddDevice { track, position: random.below(3), kind: kind(if random.below(8) == 0 { SUITE_KIND } else { "gain" }), module_version: 1, enabled: true, params: [(key("p"), value(random))].into() },
        6 | 7 => add_suite(track, random.below(3), init(random)),
        8 => Command::RemoveDevice { id: if random.below(6) == 0 { device } else { top } },
        9 => Command::MoveDevice { id: top, track, position: random.below(3) },
        10 => Command::SetDeviceEnabled { id: device, enabled: random.below(2) == 0 },
        11 | 12 => {
            let leaf = pick(random, &pool.leaves, DeviceId(999_999));
            let aliases: Vec<String> = owned(suite).exposed.iter().map(|alias| alias.key.as_str().to_owned()).collect();
            let (id, name) = if !aliases.is_empty() && random.below(2) == 0 {
                (suite, aliases[random.below(aliases.len())].clone())
            } else {
                (leaf, key_of(random).to_owned())
            };
            Command::SetDeviceParam { id, key: key(&name), value: value(random) }
        }
        13 | 14 => Command::AddNode {
            owner: suite,
            kind: kind(if random.below(4) == 0 { SUITE_KIND } else { "osc" }),
            module_version: 1,
            params: BTreeMap::new(),
            inner: (random.below(4) == 0).then(|| SuiteInit(init(random))),
        },
        15 => Command::RemoveNode { id: pick(random, &pool.nodes, DeviceId(999_999)) },
        16 | 17 => {
            let nodes = nodes_of(suite);
            let endpoint = |random: &mut SplitMix64| {
                let node = pick(random, &nodes, DeviceId(999_999));
                if random.below(4) == 0 { end(None, ["audio_out", "notes", "in"][random.below(3)]) } else { End { node: Some(node), key: key(["in", "out", "a"][random.below(3)]) } }
            };
            let (from, to) = (endpoint(random), endpoint(random));
            Command::Connect { owner: suite, from, to, amount: amount(random) }
        }
        18 => Command::Disconnect { id: pick(random, &pool.wires, WireId(999_999)) },
        19 => Command::SetWireAmount { id: pick(random, &pool.wires, WireId(999_999)), amount: amount(random) },
        20 => Command::SetSuitePorts { owner: suite, ports: edit_ports(random, owned(suite).ports) },
        21 => Command::SetExposed { owner: suite, exposed: edit_exposed(random, owned(suite).exposed, &nodes_of(suite)) },
        22 => Command::SetPresets { owner: suite, presets: edit_presets(random, owned(suite).presets) },
        23 | 24 => {
            let panels = owned(suite).panels;
            let mut next = panel(0, "new", &[("c", key_of(random))], blob(random));
            if !panels.is_empty() && random.below(2) == 0 {
                next.id = panels[random.below(panels.len())].id;
            }
            Command::SetPanel { owner: suite, panel: next }
        }
        25 => {
            let (owner, id) = pick(random, &pool.panels, (DeviceId(999_999), PanelId(999_999)));
            Command::RemovePanel { owner, id }
        }
        26 | 27 => {
            let (owner, id) = pick(random, &pool.presets, (DeviceId(999_999), PresetId(999_999)));
            project.preset_commands(owner, id).unwrap_or(Command::Disconnect { id: WireId(999_999) })
        }
        30 => Command::AddAsset { rel_path: format!("audio/a{}.wav", random.below(8)), content_hash: "a".repeat(64), channels: 1 + random.below(2) as u16, sample_rate: [44_100, 48_000][random.below(2)], frames: 1_000 },
        31 => Command::RemoveAsset { id: pick(random, &assets(), AssetId(999_999)) },
        32 | 33 => Command::AddClip { track, asset: pick(random, &assets(), AssetId(999_999)), start: at(random), source_offset: 0, source_frames: 100 + random.below(500) as i64 },
        34 => Command::RemoveClip { id: pick(random, &clips(), ClipId(999_999)) },
        35 => Command::MoveClip { id: pick(random, &clips(), ClipId(999_999)), track, start: at(random) },
        36 => Command::TrimClip { id: pick(random, &clips(), ClipId(999_999)), start: at(random), source_offset: random.below(100) as i64, source_frames: 100 + random.below(500) as i64 },
        37 => {
            let tempo = |random: &mut SplitMix64| Tempo::from_bpm(60 + random.below(120) as u32).unwrap();
            let (first, second) = (tempo(random), tempo(random));
            let changes = if random.below(2) == 0 { Vec::new() } else { vec![(Tick(960 * (1 + random.below(4) as i64)), second)] };
            Command::SetTempoMap { tempo_map: TempoMap::new(first, &changes).unwrap() }
        }
        38 => Command::SetMeterMap { meter_map: MeterMap::constant(Meter::new(1 + random.below(7) as u8, [2, 4, 8][random.below(3)]).unwrap()) },
        39 => Command::SetLoopRange(if random.below(4) == 0 { None } else { let start = at(random); Some(LoopRange { start, end: Tick(start.0 + 960 * (1 + random.below(4) as i64)) }) }),
        _ => add_leaf(suite, key_of(random), &[("p", value(random))]),
    }
}

type Tally = BTreeMap<String, [u32; 2]>;

fn step(
    project: &mut Project,
    history: &mut History,
    command: Command,
    exact: bool,
    label: &str,
    tally: &mut Tally,
) -> bool {
    let before = project.snapshot();
    let name = format!("{command:?}");
    let name: String = name.chars().take_while(|c| c.is_alphanumeric()).collect();
    let counts = tally.entry(name).or_default();
    match history.do_changes(project, command) {
        Ok(set) => {
            counts[0] += 1;
            check(
                label,
                &before,
                project,
                &set,
                new_ids(&before, project),
                exact,
            );
            true
        }
        Err(_) => {
            counts[1] += 1;
            assert!(*project == before, "{label}");
            false
        }
    }
}

fn run(seed: u64, tally: &mut Tally) {
    let mut random = SplitMix64(seed);
    let mut project = Project::new();
    project.add_track("T0").unwrap();
    let start = project.snapshot();
    let mut history = History::with_limit(10_000);
    let (mut undo_flags, mut redo_flags): (Vec<bool>, Vec<bool>) = (Vec::new(), Vec::new());
    for step_number in 0..2_000 {
        let label = format!("seed {seed} step {step_number}");
        let before = project.snapshot();
        match random.below(100) {
            0..=11 => match history.undo_changes(&mut project).unwrap() {
                Some(set) => {
                    let exact = undo_flags.pop().unwrap();
                    redo_flags.push(exact);
                    check(&label, &before, &project, &set, Vec::new(), exact);
                }
                None => assert!(undo_flags.is_empty(), "{label}"),
            },
            12..=19 => match history.redo_changes(&mut project).unwrap() {
                Some(set) => {
                    let exact = redo_flags.pop().unwrap();
                    undo_flags.push(exact);
                    let created = new_ids(&before, &project);
                    check(&label, &before, &project, &set, created, exact);
                }
                None => assert!(redo_flags.is_empty(), "{label}"),
            },
            20..=24 => {
                history.begin_group().unwrap();
                let mut any = false;
                for _ in 0..2 + random.below(3) {
                    let command = random_command(&project, &mut random);
                    any |= step(&mut project, &mut history, command, true, &label, tally);
                }
                history.end_group().unwrap();
                if any {
                    undo_flags.push(false);
                    redo_flags.clear();
                }
            }
            _ => {
                let command = random_command(&project, &mut random);
                let exact = !matches!(command, Command::Batch(_));
                if step(&mut project, &mut history, command, exact, &label, tally) {
                    undo_flags.push(exact);
                    redo_flags.clear();
                }
            }
        }
        validate_project(&project).unwrap_or_else(|error| panic!("{label}: {error:?}"));
        assert_eq!(history.undo_len(), undo_flags.len(), "{label}");
    }
    while history.redo(&mut project).unwrap() {}
    let end = project.snapshot();
    while history.undo(&mut project).unwrap() {}
    assert!(same_modulo_next_id(&project, &start), "seed {seed}");
    assert_eq!(project.next_id(), end.next_id(), "seed {seed}");
    validate_project(&project).unwrap();
    while history.redo(&mut project).unwrap() {}
    assert!(project == end, "seed {seed}");
    validate_project(&project).unwrap();
}

#[rustfmt::skip]
const COMMANDS: [&str; 24] = [
    "AddSuiteDevice", "AddNode", "RemoveNode", "Connect", "Disconnect", "SetWireAmount", "SetSuitePorts", "SetExposed",
    "SetPresets", "SetPanel", "RemovePanel", "Batch", "SetDeviceParam", "RemoveDevice", "AddDevice", "AddAsset",
    "RemoveAsset", "AddClip", "RemoveClip", "MoveClip", "TrimClip", "SetTempoMap", "SetMeterMap", "SetLoopRange",
];

#[test]
fn seeded_command_streams_keep_every_invariant_and_every_change_set_equals_an_independent_diff() {
    let mut tally = Tally::default();
    for seed in SEEDS {
        run(seed, &mut tally);
    }
    for name in COMMANDS {
        let [done, failed] = tally.get(name).copied().unwrap_or_default();
        assert!(done >= 15, "{name} succeeded {done} times: {tally:?}");
        let cannot_fail = ["Batch", "SetTempoMap", "SetMeterMap", "SetLoopRange"].contains(&name);
        assert!(failed >= 1 || cannot_fail, "{name} never failed");
    }
}
