mod upgrade_common;

use purloom_core::*;
use purloom_devices::factory::{Template, TEMPLATES};
use purloom_engine::{
    factory_def, plan_upgrade, plan_upgrade_to, plan_upgrade_with, template_def, Dropped,
    UpgradeError,
};
use upgrade_common::*;

const SYNTH_V2: Template = Template {
    kind: "test.synth",
    version: 2,
    json: r#"{"format":"purloom-suite","version":1,"min_reader":1,"kind":"test.synth","suite_version":2,"name":"Synth","suite":{"name":"Synth","nodes":[],"wires":[],"ports":[],"exposed":[],"panels":[],"presets":[],"origin":{"kind":"test.synth","version":2}},"renames":[]}"#,
};

const SYNTH_V3: Template = Template {
    kind: "test.synth",
    version: 3,
    json: r#"{"format":"purloom-suite","version":1,"min_reader":1,"kind":"test.synth","suite_version":3,"name":"Synth","suite":{"name":"Synth","nodes":[{"id":1,"kind":"test.osc","module_version":1,"enabled":true,"params":{"tune":0.5}},{"id":2,"kind":"test.filter","module_version":2,"enabled":true,"params":{"freq":0.5}},{"id":5,"kind":"test.amp","module_version":1,"enabled":true,"params":{"level":0.75}}],"wires":[{"id":3,"from":{"node":1,"key":"out"},"to":{"node":2,"key":"in"},"amount":1.0},{"id":6,"from":{"node":2,"key":"out"},"to":{"node":5,"key":"in"},"amount":1.0},{"id":7,"from":{"node":5,"key":"out"},"to":{"key":"audio_out"},"amount":1.0}],"ports":[{"key":"audio_out","domain":"audio","dir":"out","channels":2}],"exposed":[{"key":"cutoff","name":"Cutoff","node":2,"target":"freq"}],"panels":[],"presets":[],"origin":{"kind":"test.synth","version":3}},"renames":[]}"#,
};

const OTHER_V5: Template = Template {
    kind: "other.synth",
    version: 5,
    json: r#"{"format":"purloom-suite","version":1,"min_reader":1,"kind":"other.synth","suite_version":5,"name":"Other","suite":{"name":"Other","nodes":[],"wires":[],"ports":[],"exposed":[],"panels":[],"presets":[],"origin":{"kind":"other.synth","version":5}},"renames":[]}"#,
};

const BROKEN: Template = Template {
    kind: "test.synth",
    version: 9,
    json: "{",
};

const TABLE: [Template; 3] = [SYNTH_V2, SYNTH_V3, BROKEN];

fn instance(origin: Option<SuiteRef>) -> (Project, History, DeviceId) {
    let wires = vec![
        wire(3, end(Some(1), "out"), end(Some(2), "audio_in"), 1.0),
        wire(4, end(Some(2), "out"), end(None, "audio_out"), 1.0),
    ];
    project_with(Suite {
        nodes: vec![
            leaf(1, "test.osc", 1, &[("tune", 0.5)]),
            leaf(2, "test.filter", 1, &[("freq", 0.5), ("res", 0.25)]),
        ],
        wires,
        ports: vec![port("audio_out", PortDomain::Audio, PortDir::Out, 2)],
        origin,
        ..Suite::default()
    })
}

#[test]
fn every_entry_of_the_factory_table_parses_and_names_itself() {
    for (index, template) in TEMPLATES.iter().enumerate() {
        let (kind, version) = (template.kind, template.version);
        let def = factory_def(kind, version).unwrap().unwrap();
        assert_eq!((def.kind.as_str(), def.suite_version), (kind, version));
        let named = def.suite.0.origin.as_ref().unwrap();
        assert_eq!((named.kind.as_str(), named.version), (kind, version));
        for other in &TEMPLATES[index + 1..] {
            assert!((other.kind, other.version) != (kind, version));
        }
    }
    assert!(factory_def("absent", 1).is_none());
}

#[test]
fn templates_of_other_kinds_never_decide_even_when_they_are_newer() {
    let registry = registry();
    for table in [[OTHER_V5, SYNTH_V2], [SYNTH_V2, OTHER_V5]] {
        let (project, _, top) = instance(origin("test.synth", 1));
        let planned = plan_upgrade_with(&project, top, &registry, &table).unwrap();
        let after = applied(&project, planned.command);
        assert_eq!(suite_of(&after, top).origin, origin("test.synth", 2));
    }
}

#[test]
fn the_newest_template_of_the_kind_decides_and_nothing_newer_is_no_migration() {
    let registry = registry();
    let (mut project, mut history, top) = instance(origin("test.synth", 1));
    let planned = plan_upgrade_with(&project, top, &registry, &TABLE[..2]).unwrap();
    let v3 = template_def(&TABLE, "test.synth", 3).unwrap().unwrap();
    let shape = (v3.kind.as_str(), v3.suite_version, v3.suite.0.nodes.len());
    assert_eq!(shape, ("test.synth", 3, 3));
    assert!(template_def(&TABLE, "test.synth", 4).is_none());
    assert!(template_def(&TABLE, "test.other", 3).is_none());
    let unparsable = template_def(&TABLE, "test.synth", 9);
    assert!(matches!(unparsable, Some(Err(_))));
    let direct = plan_upgrade_to(&project, top, &v3, &registry).unwrap();
    assert_eq!(planned, direct);
    assert_eq!(planned.dropped, [Dropped::Wire(WireId(6))]);
    history.do_(&mut project, planned.command).unwrap();
    let suite = suite_of(&project, top);
    assert_eq!(suite.origin, origin("test.synth", 3));
    let ids: Vec<u64> = suite.nodes.iter().map(|node| node.id.0).collect();
    assert_eq!((ids, project.next_id()), (vec![3, 4, 7], 10));
    let again = plan_upgrade_with(&project, top, &registry, &TABLE[..2]);
    assert_eq!(label(&again), "no migration");
    let cases = [
        (None, &TABLE[..2]),
        (origin("test.other", 1), &TABLE[..2]),
        (origin("test.synth", 1), &[]),
    ];
    for (stamp, table) in cases {
        let (project, _, top) = instance(stamp);
        let with = plan_upgrade_with(&project, top, &registry, table);
        let plain = plan_upgrade(&project, top, &registry);
        assert_eq!([label(&with), label(&plain)], ["no migration"; 2]);
    }
    let (project, _, top) = instance(origin("test.synth", 1));
    let broken = plan_upgrade_with(&project, top, &registry, &TABLE);
    assert!(matches!(broken, Err(UpgradeError::Core(_))), "{broken:?}");
}
