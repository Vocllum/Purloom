#![allow(dead_code)]

use std::collections::BTreeMap;

use purloom_core::{
    Addr, Binding, Command, Device, DeviceId, End, Exposed, History, ModuleKind, Panel, PanelId,
    ParamKey, PortDir, PortDomain, Preset, PresetId, Project, Rename, Suite, SuiteDef, SuiteInit,
    SuitePort, SuiteRef, TrackId, Wire, WireId, SUITE_KIND,
};
use purloom_devices::{
    Build, Caps, Curve, Dir, Domain, EffectModule, ModuleDef, ModuleDescription, ModuleEntry,
    ModuleMigration, ModuleRegistry, ModuleRuntime, ParameterDefinition, ParameterId, ParameterSet,
    ParameterSpec, PortDesc, ScopeCap, StereoEffect, Unit,
};
use purloom_engine::{Dropped, UpgradeError};

pub fn label<T>(result: &Result<T, UpgradeError>) -> &'static str {
    match result {
        Ok(_) => "ok",
        Err(UpgradeError::NotASuite) => "not a suite",
        Err(UpgradeError::UnknownKind) => "unknown kind",
        Err(UpgradeError::NoMigration) => "no migration",
        Err(UpgradeError::Core(_)) => "core",
    }
}

pub fn refusal<T>(result: &Result<T, UpgradeError>) -> String {
    match result {
        Err(UpgradeError::Core(error)) => format!("{error:?}"),
        _ => label(result).to_owned(),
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
}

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

pub fn wire(id: u64, from: End, to: End, amount: f64) -> Wire {
    Wire {
        id: WireId(id),
        from,
        to,
        amount,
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

pub fn exposed(name: &str, node: u64, target: &str) -> Exposed {
    Exposed {
        key: key(name),
        name: name.to_uppercase(),
        node: DeviceId(node),
        target: key(target),
    }
}

pub fn panel(id: u64, name: &str, bindings: &[(&str, &str)]) -> Panel {
    let bindings = bindings.iter().map(|(control, target)| Binding {
        control: (*control).to_owned(),
        exposed: key(target),
    });
    Panel {
        id: PanelId(id),
        name: name.to_owned(),
        schema: 1,
        bindings: bindings.collect(),
        blob: Default::default(),
    }
}

pub fn preset(id: u64, name: &str, values: &[(&str, f64)]) -> Preset {
    let values = values.iter().map(|(name, value)| (key(name), *value));
    Preset {
        id: PresetId(id),
        name: name.to_owned(),
        values: values.collect(),
    }
}

pub fn node(id: u64, kind_name: &str, version: u32, params: &[(&str, f64)], def: u32) -> Device {
    Device {
        id: DeviceId(id),
        kind: kind(kind_name),
        module_version: version,
        enabled: true,
        params: params
            .iter()
            .map(|(name, value)| (key(name), *value))
            .collect(),
        assets: Default::default(),
        def,
        inner: None,
    }
}

pub fn leaf(id: u64, kind_name: &str, version: u32, params: &[(&str, f64)]) -> Device {
    node(id, kind_name, version, params, 0)
}

pub fn suite_node(id: u64, def: u32, inner: Suite) -> Device {
    Device {
        inner: Some(Box::new(inner)),
        ..node(id, SUITE_KIND, 1, &[], def)
    }
}

pub fn add_device(
    track: TrackId,
    at: usize,
    name: &str,
    version: u32,
    params: &[(&str, f64)],
) -> Command {
    let device = leaf(0, name, version, params);
    Command::AddDevice {
        track,
        position: at,
        kind: device.kind,
        module_version: version,
        enabled: true,
        params: device.params,
    }
}

pub fn add_node(owner: DeviceId, kind_name: &str, params: &[(&str, f64)]) -> Command {
    let node = leaf(0, kind_name, 1, params);
    Command::AddNode {
        owner,
        kind: node.kind,
        module_version: 1,
        params: node.params,
        inner: None,
    }
}

pub fn set_param(id: u64, name: &str, value: f64) -> Command {
    Command::SetDeviceParam {
        id: DeviceId(id),
        key: key(name),
        value,
    }
}

pub fn add_suite(track: TrackId, position: usize, suite: Suite) -> Command {
    Command::AddSuiteDevice {
        track,
        position,
        kind: kind(SUITE_KIND),
        module_version: 1,
        params: BTreeMap::new(),
        inner: SuiteInit(suite),
    }
}

pub fn project_on_one_track() -> (Project, History, TrackId) {
    let mut project = Project::new();
    let track = project.add_track("Lead").unwrap();
    (project, History::new(), track)
}

pub type Spec<'a> = (&'a str, u32, &'a [(&'a str, f64)]);

pub const NONE: &[(&str, f64)] = &[];

pub fn on_track(devices: &[Spec<'_>]) -> (Project, History, Vec<DeviceId>) {
    let (mut project, mut history, track) = project_on_one_track();
    for (position, (name, version, params)) in devices.iter().enumerate() {
        let add = add_device(track, position, name, *version, params);
        history.do_(&mut project, add).unwrap();
    }
    let ids = project.tracks()[0].devices.iter().map(|d| d.id).collect();
    (project, history, ids)
}

pub fn project_with(suite: Suite) -> (Project, History, DeviceId) {
    let (mut project, mut history, track) = project_on_one_track();
    let add = add_suite(track, 0, suite);
    history.do_(&mut project, add).unwrap();
    let top = project.tracks()[0].devices[0].id;
    (project, history, top)
}

pub fn lone(nodes: Vec<Device>, version: u32) -> Suite {
    Suite {
        nodes,
        origin: origin("test.synth", version),
        ..Suite::default()
    }
}

pub fn plain_def(version: u32, nodes: Vec<Device>) -> SuiteDef {
    let suite = Suite {
        nodes,
        ..Suite::default()
    };
    def(version, suite, Vec::new())
}

pub fn applied(project: &Project, command: Command) -> Project {
    let mut after = project.snapshot();
    History::new().do_(&mut after, command).unwrap();
    after
}

pub fn suite_of(project: &Project, id: DeviceId) -> &Suite {
    project.device(id).unwrap().inner.as_deref().unwrap()
}

pub fn origin(name: &str, version: u32) -> Option<SuiteRef> {
    Some(SuiteRef {
        kind: kind(name),
        version,
    })
}

pub fn addr(device: u64, name: &str) -> Addr {
    Addr {
        device: DeviceId(device),
        key: key(name),
    }
}

pub fn lost(node: DeviceId, name: &str) -> Dropped {
    Dropped::Param {
        node,
        key: key(name),
    }
}

pub fn exp_normalized(actual: f64, min: f64, max: f64) -> f64 {
    (actual / min).ln() / (max / min).ln()
}

pub fn exp_actual(normalized: f64, min: f64, max: f64) -> f64 {
    min * (max / min).powf(normalized)
}

pub fn lin_normalized(actual: f64, min: f64, max: f64) -> f64 {
    (actual - min) / (max - min)
}

pub fn close(left: f64, right: f64) {
    assert!((left - right).abs() < 1e-6, "{left} vs {right}");
}

pub fn rename(from_version: u32, def: u32, from: &str, to: &str) -> Rename {
    Rename {
        from_version,
        def,
        from: from.to_owned(),
        to: to.to_owned(),
    }
}

pub fn def(version: u32, suite: Suite, renames: Vec<Rename>) -> SuiteDef {
    SuiteDef {
        kind: "test.synth".to_owned(),
        suite_version: version,
        name: "Synth".to_owned(),
        suite: SuiteInit(suite),
        renames,
    }
}

pub fn v2_def() -> SuiteDef {
    let wires = vec![
        wire(31, end(Some(1), "out"), end(Some(2), "in"), 1.0),
        wire(32, end(Some(2), "out"), end(Some(12), "in"), 1.0),
        wire(33, end(Some(12), "out"), end(Some(3), "in"), 1.0),
        wire(34, end(Some(3), "out"), end(None, "audio_out"), 1.0),
        wire(35, end(None, "notes"), end(Some(1), "notes"), 0.5),
    ];
    let ports = vec![
        port("audio_out", PortDomain::Audio, PortDir::Out, 2),
        port("notes", PortDomain::Event, PortDir::In, 1),
        port("fx", PortDomain::Control, PortDir::In, 1),
    ];
    let suite = Suite {
        name: "Synth 2".to_owned(),
        nodes: vec![
            leaf(1, "test.osc", 1, &[("tune", 0.5), ("detune", 0.2)]),
            leaf(2, "test.filter", 2, &[("freq", 0.5), ("resonance", 0.25)]),
            leaf(3, "test.amp", 1, &[("level", 0.75)]),
            leaf(12, "test.delay", 1, &[("time", 0.3)]),
        ],
        wires,
        ports,
        exposed: vec![
            exposed("cutoff", 2, "freq"),
            exposed("level", 3, "level"),
            exposed("delay_time", 12, "time"),
        ],
        panels: vec![
            panel(41, "Main", &[("knob1", "cutoff"), ("knob2", "level")]),
            panel(42, "Extra", &[]),
        ],
        presets: vec![
            preset(51, "Init", &[("cutoff", 0.5), ("level", 0.75)]),
            preset(52, "Bright", &[("cutoff", 0.9)]),
        ],
        origin: origin("test.synth", 2),
        ..Suite::default()
    };
    let renames = vec![
        rename(1, 3, "gain", "level"),
        rename(0, 3, "level", "bogus"),
    ];
    def(2, suite, renames)
}

#[derive(Clone)]
struct Null;

impl StereoEffect for Null {
    fn process(&mut self, _left: &mut [f32], _right: &mut [f32]) {}
}

fn build_null(build: &Build<'_>) -> Box<dyn ModuleRuntime> {
    Box::new(EffectModule::new(Null, build.values))
}

fn null_effect(_values: &[f32], _rate: u32) -> Box<dyn StereoEffect> {
    Box::new(Null)
}

pub fn param(
    id: &str,
    name: &str,
    unit: Unit,
    range: (f32, f32, f32),
    curve: Curve,
) -> ParameterDefinition {
    let spec = ParameterSpec::new(range.0, range.1, range.2, curve, true).unwrap();
    ParameterDefinition::new(ParameterId::new(id).unwrap(), name, unit, spec).unwrap()
}

pub fn linear(id: &str, name: &str, unit: Unit, range: (f32, f32, f32)) -> ParameterDefinition {
    param(id, name, unit, range, Curve::Linear)
}

pub fn desc_port(id: &str, domain: Domain, dir: Dir, channels: u8, fallback: bool) -> PortDesc {
    PortDesc {
        id: ParameterId::new(id).unwrap(),
        name: id.into(),
        domain,
        dir,
        unit: Unit::Unitless,
        channels,
        fallback,
    }
}

pub fn described(
    kind: &'static str,
    version: u32,
    ports: Vec<PortDesc>,
    params: Vec<ParameterDefinition>,
) -> ModuleDef {
    let caps = Caps {
        scope: ScopeCap::Either,
        latency_frames: 0,
        cost: 1,
        state_bytes: 0,
    };
    let params = ParameterSet::new(params).unwrap();
    let description = ModuleDescription::new(kind, version, ports, params, caps).unwrap();
    ModuleDef {
        description,
        build: build_null,
    }
}

pub fn legacy(kind: &'static str, version: u32, params: Vec<ParameterDefinition>) -> ModuleEntry {
    ModuleEntry {
        kind,
        version,
        parameters: ParameterSet::new(params).unwrap(),
        build: null_effect,
    }
}

type Names = &'static [(&'static str, &'static str)];

fn migration(renames: Names, ports: Names, dropped: &[&'static str]) -> ModuleMigration {
    ModuleMigration {
        renames: renames.to_vec(),
        port_renames: ports.to_vec(),
        dropped: dropped.to_vec(),
    }
}

pub fn filter_params(version: u32) -> Vec<ParameterDefinition> {
    let hz = |min, max| {
        let range = (min, max, 1000.0);
        param("freq", "Frequency", Unit::Hertz, range, Curve::Exponential)
    };
    let db = |min, max| linear("gain_db", "Gain", Unit::Decibels, (min, max, 0.0));
    let unit = |id| linear(id, id, Unit::Unitless, (0.0, 1.0, 0.5));
    let seconds = |min, curve| param("time", "Time", Unit::Seconds, (min, 2.0, 0.5), curve);
    match version {
        1 => vec![
            hz(20.0, 20_000.0),
            unit("res"),
            db(-24.0, 24.0),
            seconds(0.0, Curve::Linear),
            unit("legacy"),
        ],
        _ => vec![
            hz(10.0, 22_050.0),
            unit("resonance"),
            db(-12.0, 12.0),
            seconds(0.001, Curve::Exponential),
        ],
    }
}

pub fn synth_module() -> ModuleDef {
    let port = |id, domain, dir, fallback| desc_port(id, domain, dir, 1, fallback);
    let ports = vec![
        port("notes", Domain::Event, Dir::In, false),
        port("cv", Domain::Control, Dir::In, false),
        port("out", Domain::Audio, Dir::Out, false),
        port("cutoff", Domain::Control, Dir::In, true),
    ];
    let cutoff = (20.0, 20_000.0, 1_000.0);
    let params = vec![
        param("cutoff", "Cutoff", Unit::Hertz, cutoff, Curve::Exponential),
        linear("level", "Level", Unit::Decibels, (-60.0, 0.0, -6.0)),
    ];
    described("test.synth", 1, ports, params)
}

pub fn registry() -> ModuleRegistry {
    let mut registry = ModuleRegistry::builtin();
    let unit =
        |id: &'static str, max: f32| vec![linear(id, id, Unit::Unitless, (0.0, max, max / 2.0))];
    let curved = |curve| {
        vec![param(
            "p",
            "P",
            Unit::Unitless,
            (20.0, 20_000.0, 1_000.0),
            curve,
        )]
    };
    let steps = |levels| {
        let curve = Curve::Stepped { levels };
        vec![param("p", "P", Unit::Unitless, (0.0, 4.0, 0.0), curve)]
    };
    let loud =
        |id: &'static str, limit: f32| vec![linear(id, id, Unit::Decibels, (-limit, limit, 0.0))];
    let modules = [
        ("test.renamed", 1, "in", loud("loud", 24.0)),
        ("test.renamed", 2, "in", loud("gain", 12.0)),
        ("test.filter", 1, "audio_in", filter_params(1)),
        ("test.filter", 2, "in", filter_params(2)),
        ("test.chain", 3, "in", unit("c", 10.0)),
        ("test.chain", 1, "in", unit("a", 1.0)),
        ("test.chain", 2, "in", unit("b", 1.0)),
        ("test.curve", 1, "in", curved(Curve::Linear)),
        ("test.curve", 2, "in", curved(Curve::Exponential)),
        ("test.steps", 1, "in", steps(3)),
        ("test.steps", 2, "in", steps(5)),
        ("test.direct", 1, "in", unit("a", 1.0)),
        ("test.direct", 2, "in", unit("b", 1.0)),
        ("test.direct", 3, "in", unit("c", 10.0)),
        ("test.gap", 1, "in", unit("a", 1.0)),
        ("test.gap", 3, "in", unit("a", 1.0)),
        ("test.mixed", 2, "in", unit("a", 1.0)),
    ];
    for (kind, version, input, params) in modules {
        let audio = |id, dir| desc_port(id, Domain::Audio, dir, 2, false);
        let ports = vec![audio(input, Dir::In), audio("out", Dir::Out)];
        registry
            .register_module(described(kind, version, ports, params))
            .unwrap();
    }
    registry.register_module(synth_module()).unwrap();
    let db = |min| vec![linear("level", "Level", Unit::Decibels, (min, 0.0, -6.0))];
    let old = [
        ("test.old", 1, db(-60.0)),
        ("test.old", 2, db(-30.0)),
        ("test.mixed", 1, unit("a", 1.0)),
    ];
    for (kind, version, params) in old {
        registry.register(legacy(kind, version, params)).unwrap();
    }
    let rows = [
        (
            "test.filter",
            1,
            2,
            migration(&[("res", "resonance")], &[("audio_in", "in")], &["legacy"]),
        ),
        ("test.chain", 1, 2, migration(&[("a", "b")], &[], &[])),
        ("test.chain", 2, 3, migration(&[("b", "c")], &[], &[])),
        ("test.direct", 1, 2, migration(&[("a", "b")], &[], &[])),
        ("test.direct", 2, 3, migration(&[("b", "c")], &[], &[])),
        ("test.direct", 1, 3, migration(&[("a", "z")], &[], &[])),
        ("test.old", 1, 2, migration(&[], &[], &[])),
        ("test.curve", 1, 2, migration(&[], &[], &[])),
        ("test.steps", 1, 2, migration(&[], &[], &[])),
        (
            "test.renamed",
            1,
            2,
            migration(&[("loud", "gain")], &[], &[]),
        ),
    ];
    for (kind, from, to, row) in rows {
        registry.register_migration(kind, from, to, row);
    }
    registry
}
