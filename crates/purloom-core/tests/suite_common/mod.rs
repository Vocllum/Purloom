#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};

use purloom_core::*;
use serde_json::{json, Value};

pub fn key(name: &str) -> ParamKey {
    ParamKey::new(name).unwrap()
}

pub fn kind(name: &str) -> ModuleKind {
    ModuleKind::new(name).unwrap()
}

pub fn end(node: Option<u64>, name: &str) -> End {
    End {
        node: node.map(DeviceId),
        key: key(name),
    }
}

pub fn leaf(id: u64, kind_name: &str, params: &[(&str, f64)]) -> Device {
    Device {
        id: DeviceId(id),
        kind: kind(kind_name),
        module_version: 1,
        enabled: true,
        params: params
            .iter()
            .map(|(name, value)| (key(name), *value))
            .collect(),
        assets: Default::default(),
        def: 0,
        inner: None,
    }
}

pub fn suite_node(id: u64, inner: Suite) -> Device {
    Device {
        id: DeviceId(id),
        kind: kind(SUITE_KIND),
        module_version: 1,
        enabled: true,
        params: BTreeMap::new(),
        assets: Default::default(),
        def: 0,
        inner: Some(Box::new(inner)),
    }
}

pub fn port(name: &str, domain: PortDomain, dir: PortDir, channels: u8) -> SuitePort {
    SuitePort {
        key: key(name),
        domain,
        dir,
        channels,
    }
}

pub fn wire(id: u64, from: End, to: End, amount: f64) -> Wire {
    Wire {
        id: WireId(id),
        from,
        to,
        amount,
    }
}

pub fn exposed(name: &str, node: u64, target: &str) -> Exposed {
    Exposed {
        key: key(name),
        name: name.to_uppercase(),
        node: DeviceId(node),
        target: key(target),
    }
}

pub fn preset(id: u64, name: &str, values: &[(&str, f64)]) -> Preset {
    Preset {
        id: PresetId(id),
        name: name.to_owned(),
        values: values
            .iter()
            .map(|(name, value)| (key(name), *value))
            .collect(),
    }
}

pub fn panel(id: u64, name: &str, bindings: &[(&str, &str)], blob: Value) -> Panel {
    Panel {
        id: PanelId(id),
        name: name.to_owned(),
        schema: 1,
        bindings: bindings
            .iter()
            .map(|(control, exposed)| Binding {
                control: (*control).to_owned(),
                exposed: key(exposed),
            })
            .collect(),
        blob,
    }
}

pub fn synth() -> Suite {
    Suite {
        name: "Synth".to_owned(),
        nodes: vec![
            leaf(1, "osc", &[("tune", 0.5)]),
            leaf(2, "lowpass", &[("cutoff", 0.5), ("res", 0.125)]),
            leaf(3, "vca", &[("gain", 0.75)]),
        ],
        wires: vec![
            wire(4, end(Some(1), "out"), end(Some(2), "in"), 1.0),
            wire(5, end(Some(2), "out"), end(Some(3), "in"), 1.0),
            wire(6, end(Some(3), "out"), end(None, "audio_out"), 1.0),
            wire(7, end(None, "notes"), end(Some(1), "notes"), 0.5),
        ],
        ports: vec![
            port("audio_out", PortDomain::Audio, PortDir::Out, 2),
            port("notes", PortDomain::Event, PortDir::In, 1),
        ],
        exposed: vec![exposed("cutoff", 2, "cutoff"), exposed("level", 3, "gain")],
        panels: vec![panel(
            8,
            "Main",
            &[("knob1", "cutoff"), ("knob2", "level")],
            json!({ "layout": [[1, 2], [3]] }),
        )],
        presets: vec![preset(9, "Init", &[("cutoff", 0.25), ("level", 0.5)])],
        origin: Some(SuiteRef {
            kind: kind("purloom.basic-synth"),
            version: 1,
        }),
        ..Suite::default()
    }
}

pub fn nested(levels: usize) -> Suite {
    let id = |level: usize| 10 * level as u64 + 1;
    let name = |level: usize| format!("k{level}");
    let mut suite = Suite {
        name: format!("s{levels}"),
        nodes: vec![leaf(id(levels), "osc", &[("p", 0.5)])],
        exposed: vec![exposed(&name(levels), id(levels), "p")],
        ..Suite::default()
    };
    for level in (1..levels).rev() {
        suite = Suite {
            name: format!("s{level}"),
            nodes: vec![suite_node(id(level), suite)],
            exposed: vec![exposed(&name(level), id(level), &name(level + 1))],
            ..Suite::default()
        };
    }
    suite
}

pub fn add_suite(track: TrackId, position: usize, init: Suite) -> Command {
    Command::AddSuiteDevice {
        track,
        position,
        kind: kind(SUITE_KIND),
        module_version: 1,
        params: BTreeMap::new(),
        inner: SuiteInit(init),
    }
}

pub fn add_leaf(owner: DeviceId, kind_name: &str, params: &[(&str, f64)]) -> Command {
    Command::AddNode {
        owner,
        kind: kind(kind_name),
        module_version: 1,
        params: params
            .iter()
            .map(|(name, value)| (key(name), *value))
            .collect(),
        inner: None,
    }
}

pub fn project_with_synth() -> (Project, History, TrackId, DeviceId) {
    let mut project = Project::new();
    let track = project.add_track("Lead").unwrap();
    let mut history = History::new();
    history
        .do_(&mut project, add_suite(track, 0, synth()))
        .unwrap();
    let top = project.tracks()[0].devices[0].id;
    (project, history, track, top)
}

pub fn suite_of(project: &Project, id: DeviceId) -> &Suite {
    project.device(id).unwrap().inner.as_deref().unwrap()
}

pub fn leaf_of(project: &Project, top: DeviceId) -> DeviceId {
    let mut device = project.device(top).unwrap();
    while let Some(inner) = device.inner.as_deref() {
        device = &inner.nodes[0];
    }
    device.id
}

pub fn same_modulo_next_id(left: &Project, right: &Project) -> bool {
    left.tracks() == right.tracks()
        && left.clips() == right.clips()
        && left.assets() == right.assets()
        && left.tempo_map() == right.tempo_map()
        && left.loop_range() == right.loop_range()
}

pub fn all_ids(project: &Project) -> Vec<u64> {
    fn suite(suite: &Suite, out: &mut Vec<u64>) {
        for node in &suite.nodes {
            device(node, out);
        }
        out.extend(suite.wires.iter().map(|wire| wire.id.0));
        out.extend(suite.panels.iter().map(|panel| panel.id.0));
        out.extend(suite.presets.iter().map(|preset| preset.id.0));
    }
    fn device(node: &Device, out: &mut Vec<u64>) {
        out.push(node.id.0);
        if let Some(inner) = node.inner.as_deref() {
            suite(inner, out);
        }
    }
    let mut out = Vec::new();
    for track in project.tracks() {
        out.push(track.id.0);
        track.devices.iter().for_each(|node| device(node, &mut out));
    }
    out.extend(project.assets().keys().map(|id| id.0));
    out.extend(project.clips().keys().map(|id| id.0));
    out
}

pub struct SplitMix64(pub u64);

impl SplitMix64 {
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

pub fn graph_init() -> Suite {
    let bank = Suite {
        name: "Bank".to_owned(),
        nodes: vec![leaf(20, "lowpass", &[("cutoff", 0.5)])],
        wires: vec![
            wire(21, end(None, "in"), end(Some(20), "in"), 1.0),
            wire(22, end(Some(20), "out"), end(None, "out"), 1.0),
        ],
        ports: vec![
            port("in", PortDomain::Audio, PortDir::In, 2),
            port("out", PortDomain::Audio, PortDir::Out, 2),
        ],
        exposed: vec![exposed("cutoff", 20, "cutoff")],
        ..Suite::default()
    };
    Suite {
        name: "Voice".to_owned(),
        nodes: vec![
            leaf(1, "osc", &[("tune", 0.5)]),
            suite_node(2, bank),
            leaf(3, "vca", &[("gain", 0.75)]),
        ],
        wires: vec![
            wire(4, end(Some(1), "out"), end(Some(2), "in"), 1.0),
            wire(5, end(Some(2), "out"), end(Some(3), "in"), 1.0),
            wire(6, end(Some(3), "out"), end(None, "audio_out"), 0.5),
            wire(7, end(None, "notes"), end(Some(1), "notes"), 1.0),
        ],
        ports: vec![
            port("audio_out", PortDomain::Audio, PortDir::Out, 2),
            port("notes", PortDomain::Event, PortDir::In, 1),
        ],
        exposed: vec![exposed("cutoff", 2, "cutoff"), exposed("level", 3, "gain")],
        panels: vec![panel(
            8,
            "Main",
            &[("knob1", "cutoff"), ("knob2", "level")],
            json!({ "layout": [[1, 2], [3]], "title": "Voice", "nested": { "list": [1, 2.5, "x", null, true] } }),
        )],
        presets: vec![preset(9, "Init", &[("cutoff", 0.25), ("level", 0.5)])],
        origin: Some(SuiteRef {
            kind: kind("purloom.basic-synth"),
            version: 1,
        }),
        ..Suite::default()
    }
}

pub fn graph_project() -> Project {
    let mut project = Project::new();
    let track = project.add_track("Lead").unwrap();
    let mut history = History::new();
    let commands = [
        add_suite(track, 0, graph_init()),
        Command::SetDeviceParam {
            id: DeviceId(2),
            key: key("level"),
            value: 0.625,
        },
        Command::SetDeviceEnabled {
            id: DeviceId(3),
            enabled: false,
        },
        Command::AddDevice {
            track,
            position: 1,
            kind: kind("gain"),
            module_version: 1,
            enabled: true,
            params: [(key("level"), 0.5)].into(),
        },
    ];
    for command in commands {
        history.do_(&mut project, command).unwrap();
    }
    project
}

pub const TRACK: TrackId = TrackId(1);
pub const TOP: DeviceId = DeviceId(2);

pub fn fails(command: Command) -> Error {
    let (mut project, mut history, _, _) = project_with_synth();
    let before = project.snapshot();
    let undo_len = history.undo_len();
    let error = history.do_(&mut project, command).unwrap_err();
    assert!(project == before);
    assert_eq!(project.next_id(), before.next_id());
    assert_eq!(history.undo_len(), undo_len);
    assert_eq!(history.redo_len(), 0);
    validate_project(&project).unwrap();
    error
}

pub fn connect_at(owner: DeviceId, from: End, to: End, amount: f64) -> Command {
    Command::Connect {
        owner,
        from,
        to,
        amount,
    }
}

pub fn connect(from: End, to: End, amount: f64) -> Command {
    connect_at(TOP, from, to, amount)
}

pub fn add_node(kind_name: &str, params: &[(&str, f64)], inner: Option<Suite>) -> Command {
    Command::AddNode {
        owner: TOP,
        kind: kind(kind_name),
        module_version: 1,
        params: params
            .iter()
            .map(|(name, value)| (key(name), *value))
            .collect(),
        inner: inner.map(SuiteInit),
    }
}

pub const V2_GRAPH: &str = include_str!("../golden/v2_graph.purloom");

pub fn debug(error: Error) -> String {
    format!("{error:?}")
}

pub fn addr(device: u64, name: &str) -> Addr {
    Addr {
        device: DeviceId(device),
        key: key(name),
    }
}

pub fn ids<T>(items: &[T], id: impl Fn(&T) -> u64) -> Vec<u64> {
    items.iter().map(id).collect()
}

pub fn with_def(mut device: Device, def: u32) -> Device {
    device.def = def;
    device
}

pub fn set_amount(id: u64, amount: f64) -> Command {
    Command::SetWireAmount {
        id: WireId(id),
        amount,
    }
}

pub fn remove_node(id: u64) -> Command {
    Command::RemoveNode { id: DeviceId(id) }
}

pub fn disconnect(id: u64) -> Command {
    Command::Disconnect { id: WireId(id) }
}

pub fn set_param(id: u64, name: &str, value: f64) -> Command {
    Command::SetDeviceParam {
        id: DeviceId(id),
        key: key(name),
        value,
    }
}

pub fn set_ports(owner: DeviceId, ports: Vec<SuitePort>) -> Command {
    Command::SetSuitePorts { owner, ports }
}

pub fn set_exposed(owner: DeviceId, exposed: Vec<Exposed>) -> Command {
    Command::SetExposed { owner, exposed }
}

pub fn set_presets(owner: DeviceId, presets: Vec<Preset>) -> Command {
    Command::SetPresets { owner, presets }
}

pub fn set_panel(owner: DeviceId, panel: Panel) -> Command {
    Command::SetPanel { owner, panel }
}

pub fn remove_panel(owner: DeviceId, id: u64) -> Command {
    Command::RemovePanel {
        owner,
        id: PanelId(id),
    }
}

pub fn structural(set: &ChangeSet) -> bool {
    set.tracks == BTreeSet::from([TRACK])
        && !set.presentation
        && !set.global
        && set.params.is_empty()
}

pub fn presentation(set: &ChangeSet) -> bool {
    set.presentation && set.tracks.is_empty() && !set.global && set.params.is_empty()
}

pub fn anything(_: &ChangeSet) -> bool {
    true
}

pub struct Run {
    pub after: Project,
    pub done: ChangeSet,
    pub undone: ChangeSet,
    pub redone: ChangeSet,
}

pub fn roundtrip_in(
    (mut project, mut history): (Project, History),
    command: Command,
    expect: fn(&ChangeSet) -> bool,
) -> Run {
    let before = project.snapshot();
    let done = history.do_changes(&mut project, command).unwrap();
    validate_project(&project).unwrap();
    assert!(expect(&done), "{done:?}");
    let after = project.snapshot();
    let undone = history.undo_changes(&mut project).unwrap().unwrap();
    assert!(same_modulo_next_id(&project, &before));
    assert_eq!(project.next_id(), after.next_id());
    assert!(undone.created.is_empty());
    assert!(expect(&undone), "{undone:?}");
    validate_project(&project).unwrap();
    let redone = history.redo_changes(&mut project).unwrap().unwrap();
    assert!(project == after);
    validate_project(&project).unwrap();
    assert!(expect(&redone), "{redone:?}");
    assert_eq!(redone.created, done.created);
    Run {
        after,
        done,
        undone,
        redone,
    }
}

pub fn leaf_json(id: u64, params: Value) -> Value {
    json!({ "id": id, "kind": "osc", "module_version": 1, "enabled": true, "params": params })
}

pub fn suite_json(id: u64, inner: Value) -> Value {
    json!({ "id": id, "kind": SUITE_KIND, "module_version": 1, "enabled": true, "params": {}, "inner": inner })
}

pub fn nest(base: u64, levels: u64, inner: Value) -> Value {
    (1..levels).fold(
        inner,
        |inner, level| json!({ "nodes": [suite_json(base + level, inner)] }),
    )
}

pub fn deep(levels: usize) -> Value {
    (0..levels).fold(json!(0), |inner, _| json!([inner]))
}

pub fn golden() -> Value {
    serde_json::from_str(V2_GRAPH).unwrap()
}

pub fn dangling(owner: u64, item: DanglingItem) -> Dangling {
    Dangling {
        owner: DeviceId(owner),
        item,
    }
}

pub fn param(project: &Project, id: u64, name: &str) -> f64 {
    project.device(DeviceId(id)).unwrap().params[&key(name)]
}

pub fn counter(start: u64) -> impl FnMut() -> Result<u64> {
    let mut next = start;
    move || {
        next += 1;
        Ok(next - 1)
    }
}
