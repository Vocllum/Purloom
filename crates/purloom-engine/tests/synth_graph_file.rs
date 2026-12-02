mod compile_common;
mod instrument_common;
mod synth_graph_common;

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use compile_common::{bits, build_with, samples, SplitMix, Studio, BUDGET};
use instrument_common::{add_notes, compiled, note_clip, registry, set_tempo, ADSR};
use purloom_core::{
    load_suite_from_str, open_project, save_suite, save_to_string, Device, DeviceId, End,
    ModuleKind, PortDir, PortDomain, Project, SuiteRef, Wire, WireId, SUITE_KIND,
};
use purloom_devices::factory::{Template, TEMPLATES};
use purloom_devices::{
    ModuleDef, ModuleDescription, ModuleMigration, ModuleRegistry, ParameterDefinition,
    ParameterId, ParameterSet,
};
use purloom_engine::{
    compile_with_edge_fade, factory_def, plan_upgrade, plan_upgrade_with, render_blocks, Dropped,
    EngineConfig, UpgradeError,
};
use synth_graph_common::*;

const NODES: [(u32, &str); 9] = [
    (1, "purloom.note"),
    (2, "purloom.osc"),
    (3, "purloom.lowpass"),
    (4, "purloom.vca"),
    (5, "purloom.adsr"),
    (6, "purloom.lfo"),
    (7, "purloom.math"),
    (8, "purloom.vca"),
    (9, "purloom.voice-sum"),
];

type Row<'a> = (u32, &'a str, u32, &'a str, f64);

const WIRES: [Row<'static>; 12] = [
    (0, "notes", 1, "events", 1.0),
    (1, "pitch", 2, "pitch", 1.0),
    (1, "gate", 5, "gate", 1.0),
    (2, "out", 3, "in", 1.0),
    (3, "out", 4, "in", 1.0),
    (5, "env", 4, "gain", 1.0),
    (6, "out", 7, "a", 1.0),
    (7, "out", 3, "cutoff", 0.4),
    (4, "out", 8, "in", 1.0),
    (1, "velocity", 8, "gain", 1.0),
    (8, "out", 9, "in", 1.0),
    (9, "out", 0, "audio_out", 1.0),
];

fn row(wire: &Wire) -> Row<'_> {
    let number = |end: &End| end.node.map_or(0, |node| node.0 as u32);
    let (from, to) = (&wire.from, &wire.to);
    (
        number(from),
        from.key.as_str(),
        number(to),
        to.key.as_str(),
        wire.amount,
    )
}

#[test]
fn the_template_documents_its_nodes_wires_ports_exposed_keys_panel_and_preset() {
    let def = factory_def(KIND, 1).unwrap().unwrap();
    let name = (def.kind.as_str(), def.suite_version, def.name.as_str());
    assert_eq!(name, (KIND, 1, "Basic Synth"));
    assert!(def.renames.is_empty());
    let suite = &def.suite.0;
    let origin = suite.origin.as_ref().unwrap();
    assert_eq!((origin.kind.as_str(), origin.version), (KIND, 1));
    let nodes: Vec<(u32, &str)> = suite
        .nodes
        .iter()
        .map(|n| (n.def, n.kind.as_str()))
        .collect();
    assert_eq!(nodes, NODES);
    assert!(suite.nodes.iter().all(|node| {
        node.module_version == 1 && node.enabled && node.id.0 == u64::from(node.def)
    }));
    let wires: Vec<Row<'_>> = suite.wires.iter().map(row).collect();
    assert_eq!(wires, WIRES);
    let ids: Vec<u64> = suite.wires.iter().map(|wire| wire.id.0).collect();
    assert_eq!(ids, (10..=21).collect::<Vec<u64>>());

    let ports: Vec<_> = suite
        .ports
        .iter()
        .map(|p| (p.key.as_str(), p.domain, p.dir, p.channels))
        .collect();
    let wanted = [
        ("notes", PortDomain::Event, PortDir::In, 1),
        ("audio_out", PortDomain::Audio, PortDir::Out, 2),
    ];
    assert_eq!(ports, wanted);
    let exposed: Vec<_> = suite
        .exposed
        .iter()
        .map(|e| (e.key.as_str(), e.name.as_str(), e.node.0, e.target.as_str()))
        .collect();
    let wanted = [
        ("cutoff", "Cutoff", 3, "cutoff"),
        ("attack", "Attack", 5, "attack"),
        ("release", "Release", 5, "release"),
    ];
    assert_eq!(exposed, wanted);

    let stored = |def: u32, name: &str| {
        suite.nodes[def as usize - 1]
            .params
            .get(&key(name))
            .copied()
    };
    let near = |kind: &str, def: u32, name: &str, wanted: f32| {
        let found = actual(kind, name, stored(def, name).unwrap());
        assert!(
            (found - wanted).abs() <= wanted.abs() * 1e-5,
            "{name}: {found} vs {wanted}"
        );
    };
    near("purloom.note", 1, "voices", 8.0);
    near("purloom.osc", 2, "wave", 1.0);
    near("purloom.lowpass", 3, "cutoff", 1_000.0);
    for (name, wanted) in ["attack", "decay", "sustain", "release"]
        .into_iter()
        .zip(ADSR)
    {
        near("purloom.adsr", 5, name, wanted);
    }
    near("purloom.lfo", 6, "rate", 2.0);
    for (name, wanted) in [("op", 2.0), ("b", 1.0), ("scale", 0.5)] {
        near("purloom.math", 7, name, wanted);
    }
    let counts: Vec<usize> = suite.nodes.iter().map(|node| node.params.len()).collect();
    assert_eq!(counts, [1, 1, 1, 0, 4, 1, 3, 0, 0]);

    let panel = &suite.panels[0];
    assert_eq!(suite.panels.len(), 1);
    assert_eq!(
        (panel.id.0, panel.name.as_str(), panel.schema),
        (22, "Synth", 1)
    );
    let bindings: Vec<_> = panel
        .bindings
        .iter()
        .map(|b| (b.control.as_str(), b.exposed.as_str()))
        .collect();
    assert_eq!(
        bindings,
        [
            ("cutoff", "cutoff"),
            ("attack", "attack"),
            ("release", "release")
        ]
    );
    assert_eq!(panel.blob.to_string(), r#"{"layout":"row"}"#);
    let preset = &suite.presets[0];
    assert_eq!(suite.presets.len(), 4);
    assert_eq!((preset.id.0, preset.name.as_str()), (23, "Init"));
    let values: Vec<_> = preset
        .values
        .iter()
        .map(|(name, value)| (name.as_str(), *value))
        .collect();
    let wanted = [
        ("attack", stored(5, "attack").unwrap()),
        ("cutoff", stored(3, "cutoff").unwrap()),
        ("release", stored(5, "release").unwrap()),
    ];
    assert_eq!(values, wanted);
}

#[test]
fn every_template_loads_and_the_synth_instance_has_preorder_ids_and_no_diagnostics() {
    for template in TEMPLATES {
        let def = load_suite_from_str(template.json).unwrap();
        assert_eq!(
            (def.kind.as_str(), def.suite_version),
            (template.kind, template.version)
        );
    }
    let synth = basic_synth_project();
    let project = &synth.studio.project;
    let device = project.device(synth.suite).unwrap();
    assert_eq!(
        (device.kind.as_str(), device.module_version),
        (SUITE_KIND, 1)
    );
    let inner = device.inner.as_ref().unwrap();
    let base = synth.suite.0;
    let nodes: Vec<u64> = inner.nodes.iter().map(|node| node.id.0).collect();
    assert_eq!(nodes, (base + 1..=base + 9).collect::<Vec<u64>>());
    let wires: Vec<u64> = inner.wires.iter().map(|wire| wire.id.0).collect();
    assert_eq!(wires, (base + 10..=base + 21).collect::<Vec<u64>>());
    assert_eq!(
        (inner.panels[0].id.0, inner.presets[0].id.0),
        (base + 22, base + 23)
    );
    assert_eq!(inner.name, "Basic Synth");
    assert_eq!(inner.origin.as_ref().unwrap().version, 1);
    assert!(project.dangling().is_empty());
    let voices = stored(project, synth.node(NOTE), "voices");
    assert_eq!(actual("purloom.note", "voices", voices), 4.0);
    for rate in RATES {
        let built = compiled(&synth.studio, rate);
        assert!(built.diagnostics.is_empty(), "{:?}", built.diagnostics);
        let handle = &built.live[&synth.track.0];
        let slot = handle.map.slot(synth.node(LOWPASS).0, "cutoff");
        assert!(slot.is_some());
        assert_eq!(handle.map.slot(synth.suite.0, "cutoff"), slot);
    }
}

fn open(studio: &Studio, name: &str, bytes: &[u8]) -> Option<Project> {
    let path = studio.dir.path().join(name);
    fs::write(&path, bytes).unwrap();
    open_project(&path).ok().map(|opened| opened.project)
}

#[test]
fn save_and_load_keep_the_project_the_second_save_and_the_render() {
    let synth = basic_synth_project();
    let text = save_to_string(&synth.studio.project);
    let loaded = open(&synth.studio, "first.purloom", text.as_bytes()).unwrap();
    assert!(same_modulo_next_id(&loaded, &synth.studio.project));
    assert_eq!(save_to_string(&loaded), text);
    for rate in RATES {
        let mut store = synth.studio.store(BUDGET);
        let built = build_with(&loaded, &mut store, &registry(), rate);
        let frames = u64::from(rate) * SECONDS as u64;
        let heard = samples(built, rate, 0, frames, 512);
        assert!(heard.iter().any(|value| *value != 0.0));
        assert_eq!(bits(&heard), bits(&synth.render(rate, 512)), "{rate}");
    }
}

fn mutate(text: &[u8], random: &mut SplitMix) -> Vec<u8> {
    let mut bytes = text.to_vec();
    for _ in 0..=random.below(3) {
        let at = random.below(bytes.len() as u64) as usize;
        match random.below(4) {
            0 => bytes[at] ^= 1 << random.below(8),
            1 => bytes[at] = random.below(128) as u8,
            2 => {
                bytes.remove(at);
            }
            _ => {
                let digits: Vec<usize> = (0..bytes.len())
                    .filter(|index| bytes[*index].is_ascii_digit())
                    .collect();
                let pick = digits[random.below(digits.len() as u64) as usize];
                bytes[pick] = b'0' + random.below(10) as u8;
            }
        }
    }
    bytes
}

fn hear(studio: &Studio, project: &Project, frames: u64) {
    let store = studio.store(BUDGET);
    if let Ok(built) = compile_with_edge_fade(project, &store, &registry(), 48_000, 0.0) {
        let sink = |_: &[f32]| -> Result<(), Infallible> { Ok(()) };
        let _ = render_blocks(EngineConfig::new(48_000), built.plan, 0, frames, 480, sink);
    }
}

#[test]
fn seeded_byte_mutations_of_the_saved_project_never_panic() {
    let synth = basic_synth_project();
    let text = save_to_string(&synth.studio.project);
    let mut random = SplitMix(0x6d36_6204);
    let (mut loaded, mut refused) = (0, 0);
    for _ in 0..250 {
        let bytes = mutate(text.as_bytes(), &mut random);
        match open(&synth.studio, "hostile.purloom", &bytes) {
            Some(project) => {
                loaded += 1;
                hear(&synth.studio, &project, 4_800);
            }
            None => refused += 1,
        }
    }
    assert!(loaded > 10 && refused > 10, "{loaded} {refused}");
}

#[test]
fn seeded_byte_mutations_of_the_template_never_panic_and_the_added_ones_play_the_notes() {
    let mut random = SplitMix(0x6d36_6205);
    let (mut loaded, mut played) = (0, 0);
    for _ in 0..400 {
        let bytes = mutate(TEMPLATES[0].json.as_bytes(), &mut random);
        let Ok(def) = load_suite_from_str(&String::from_utf8_lossy(&bytes)) else {
            continue;
        };
        loaded += 1;
        let mut studio = Studio::new();
        let track = studio.track();
        set_tempo(&mut studio, 120_000, &[]);
        let clip = note_clip(&mut studio, track, START, 5_760);
        add_notes(&mut studio, clip, &GATES);
        if studio.try_run(add_suite(track, def)) {
            played += 1;
            hear(&studio, &studio.project, 72_000);
        }
    }
    assert!(loaded > 10 && played > 10, "{loaded} {played}");
}

fn lowpass_v2() -> ModuleDef {
    let registry = ModuleRegistry::builtin();
    let v1 = registry.module("purloom.lowpass", 1).unwrap();
    let rename = |definition: &ParameterDefinition| match definition.id().as_str() {
        "cutoff" => {
            let id = ParameterId::new("freq").unwrap();
            let (name, unit) = (definition.name(), definition.unit());
            ParameterDefinition::new(id, name, unit, definition.spec()).unwrap()
        }
        _ => definition.clone(),
    };
    let params = v1
        .description
        .params
        .definitions()
        .iter()
        .map(rename)
        .collect();
    let description = ModuleDescription::new(
        v1.description.kind,
        2,
        v1.description.ports.to_vec(),
        ParameterSet::new(params).unwrap(),
        v1.description.caps,
    )
    .unwrap();
    ModuleDef {
        description,
        build: v1.build,
    }
}

fn v2_registry() -> ModuleRegistry {
    let mut registry = registry();
    registry.register_module(lowpass_v2()).unwrap();
    let rename = ModuleMigration {
        renames: vec![("cutoff", "freq")],
        ..ModuleMigration::default()
    };
    registry.register_migration("purloom.lowpass", 1, 2, rename);
    registry
}

static V2_JSON: OnceLock<String> = OnceLock::new();

fn v2_json(directory: &Path) -> String {
    let mut def = factory_def(KIND, 1).unwrap().unwrap();
    def.suite_version = 2;
    let suite = &mut def.suite.0;
    let kind = ModuleKind::new(KIND).unwrap();
    suite.origin = Some(SuiteRef { kind, version: 2 });
    let lowpass = suite
        .nodes
        .iter_mut()
        .find(|node| node.def == LOWPASS)
        .unwrap();
    lowpass.module_version = 2;
    let cutoff = lowpass.params.remove(&key("cutoff")).unwrap();
    lowpass.params.insert(key("freq"), cutoff);
    let exposed = suite
        .exposed
        .iter_mut()
        .find(|e| e.key == key("cutoff"))
        .unwrap();
    exposed.target = key("freq");
    suite.nodes.push(Device {
        id: DeviceId(30),
        kind: ModuleKind::new("purloom.vca").unwrap(),
        module_version: 1,
        enabled: true,
        params: BTreeMap::from([(key("gain"), 0.5)]),
        assets: Default::default(),
        def: 30,
        inner: None,
    });
    suite.wires.retain(|wire| wire.to.node.is_some());
    for wire in &mut suite.wires {
        if wire.to.node == Some(DeviceId(3)) && wire.to.key == key("cutoff") {
            wire.to.key = key("freq");
        }
    }
    let end = |node: Option<u64>, name: &str| End {
        node: node.map(DeviceId),
        key: key(name),
    };
    let (from, to) = (end(Some(9), "out"), end(Some(30), "in"));
    suite.wires.push(Wire {
        id: WireId(31),
        from,
        to,
        amount: 1.0,
    });
    let (from, to) = (end(Some(30), "out"), end(None, "audio_out"));
    suite.wires.push(Wire {
        id: WireId(32),
        from,
        to,
        amount: 1.0,
    });
    let path = directory.join("basic-synth-2.json");
    save_suite(&def, &path).unwrap();
    fs::read_to_string(path).unwrap()
}

fn v2_template(directory: &Path) -> Template {
    let json = V2_JSON.get_or_init(|| v2_json(directory));
    Template {
        kind: KIND,
        version: 2,
        json: json.as_str(),
    }
}

#[test]
fn a_v2_template_upgrades_the_instance_in_one_undo_step_and_only_the_new_node_changes_the_sound() {
    let mut synth = basic_synth_project();
    let suite = synth.suite;
    synth.set(LOWPASS, "cutoff", 0.7);
    let rate = 48_000;
    let before = synth.render(rate, 512);
    let project_before = synth.studio.project.snapshot();
    let registry = v2_registry();
    let template = v2_template(synth.studio.dir.path());
    assert!(matches!(
        plan_upgrade(&synth.studio.project, suite, &registry),
        Err(UpgradeError::NoMigration)
    ));
    let old_wire = wire_of(&synth.studio.project, suite, (SUM, "out"), (0, "audio_out"));
    let planned = plan_upgrade_with(&synth.studio.project, suite, &registry, &[template]).unwrap();
    assert_eq!(planned.dropped, [Dropped::Wire(old_wire)]);
    let steps = synth.studio.history.undo_len();
    synth.studio.run(planned.command);
    assert_eq!(synth.studio.history.undo_len(), steps + 1);

    let project = &synth.studio.project;
    let base = suite.0;
    let inner = project.device(suite).unwrap().inner.as_ref().unwrap();
    let kept: Vec<(u32, u64)> = inner
        .nodes
        .iter()
        .map(|node| (node.def, node.id.0))
        .collect();
    let fresh = project_before.next_id();
    let wanted: Vec<(u32, u64)> = (1..=9)
        .map(|def| (def, base + u64::from(def)))
        .chain([(30, fresh)])
        .collect();
    assert_eq!(kept, wanted);
    let lowpass = inner.nodes.iter().find(|node| node.def == LOWPASS).unwrap();
    assert_eq!(lowpass.module_version, 2);
    let params: Vec<(&str, f64)> = lowpass
        .params
        .iter()
        .map(|(k, v)| (k.as_str(), *v))
        .collect();
    assert_eq!(params, [("freq", 0.7)]);
    let target = inner
        .exposed
        .iter()
        .find(|e| e.key == key("cutoff"))
        .unwrap()
        .target
        .as_str();
    assert_eq!(target, "freq");
    assert_eq!(inner.origin.as_ref().unwrap().version, 2);
    assert_eq!(
        (inner.panels[0].id.0, inner.presets[0].id.0),
        (base + 22, base + 23)
    );
    let wires: Vec<u64> = inner.wires.iter().map(|wire| wire.id.0).collect();
    let wanted: Vec<u64> = (base + 10..=base + 20)
        .chain([fresh + 1, fresh + 2])
        .collect();
    assert_eq!(wires, wanted);
    assert_eq!(project.lanes().len(), 1);
    assert!(project.dangling().is_empty());

    let after = render_with(&synth.studio, &registry, rate, 512);
    assert!(after.iter().any(|value| *value != 0.0));
    assert_ne!(bits(&after), bits(&before));
    for (heard, wanted) in after.iter().zip(&before) {
        assert_eq!(heard.to_bits(), (wanted * 0.5).to_bits());
    }

    let upgraded = synth.studio.project.snapshot();
    assert!(synth
        .studio
        .history
        .undo(&mut synth.studio.project)
        .unwrap());
    assert!(same_modulo_next_id(&synth.studio.project, &project_before));
    assert_eq!(bits(&synth.render(rate, 512)), bits(&before));
    assert!(synth
        .studio
        .history
        .redo(&mut synth.studio.project)
        .unwrap());
    assert_eq!(synth.studio.project, upgraded);
}
