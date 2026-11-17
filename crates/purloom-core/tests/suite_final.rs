mod common;
#[path = "common/open.rs"]
mod open;
mod suite_common;

use open::open_from_string;
use purloom_core::*;
use serde_json::{json, Value};
use suite_common::*;

fn nested_blob(levels: usize, blob: Value) -> Suite {
    let mut suite = Suite {
        panels: vec![panel(2, "p", &[], blob)],
        ..Suite::default()
    };
    for level in 0..levels {
        suite = Suite {
            nodes: vec![suite_node(10 + level as u64, suite)],
            ..Suite::default()
        };
    }
    suite
}

#[test]
fn an_audio_port_has_one_or_two_channels_and_zero_is_refused_in_commands_and_files() {
    for channels in [0, 3] {
        let ports = vec![port("x", PortDomain::Audio, PortDir::In, channels)];
        let error = fails(set_ports(TOP, ports));
        assert_eq!(
            debug(error),
            "InvariantViolation(PortChannels)",
            "{channels}"
        );
    }
    let mut template = synth();
    template.ports[0].channels = 0;
    let error = fails(add_suite(TRACK, 0, template));
    assert_eq!(debug(error), "InvariantViolation(PortChannels)");

    let mut value: Value = serde_json::from_str(V2_GRAPH).unwrap();
    let channels = "/tracks/0/devices/0/inner/ports/0/channels";
    *value.pointer_mut(channels).unwrap() = json!(0);
    let error = open_from_string(&serde_json::to_string(&value).unwrap()).unwrap_err();
    assert_eq!(debug(error), "InvariantViolation(PortChannels)");
}

#[test]
fn panel_blobs_inside_nested_suites_obey_the_depth_and_size_limits() {
    let text = |len: usize| json!("a".repeat(len));
    for levels in [1, 2] {
        let over = [
            (deep(33), "panel blob depth"),
            (text(262_143), "panel blob bytes"),
        ];
        for (blob, what) in over {
            let expected = format!("LimitExceeded({what:?})");
            let device = add_suite(TRACK, 0, nested_blob(levels, blob.clone()));
            assert_eq!(debug(fails(device)), expected, "{levels} device");
            let node = add_node(SUITE_KIND, &[], Some(nested_blob(levels, blob)));
            assert_eq!(debug(fails(node)), expected, "{levels} node");
        }
        for blob in [deep(32), text(262_142)] {
            let (mut project, _, _, _) = project_with_synth();
            let device = add_suite(TRACK, 0, nested_blob(levels, blob.clone()));
            project.apply(device).unwrap();
            let node = add_node(SUITE_KIND, &[], Some(nested_blob(levels, blob)));
            project.apply(node).unwrap();
            validate_project(&project).unwrap();
            let loaded = open_from_string(&save_to_string(&project)).unwrap();
            assert!(loaded == project, "{levels}");
        }
    }
}

#[test]
fn a_suite_takes_exactly_the_maximum_number_of_presets_through_one_command() {
    let (mut project, mut history, _, top) = project_with_synth();
    let before = project.snapshot();
    let list = |count: usize| {
        (0..count)
            .map(|index| preset(0, &format!("p{index}"), &[("cutoff", 0.5)]))
            .collect::<Vec<_>>()
    };
    let set = |count| set_presets(top, list(count));
    let changes = history.do_changes(&mut project, set(64)).unwrap();
    let held = &suite_of(&project, top).presets;
    assert_eq!(held.len(), 64);
    let ids: Vec<u64> = held.iter().map(|preset| preset.id.0).collect();
    assert_eq!(ids, (12..76).collect::<Vec<u64>>());
    assert_eq!(changes.created, ids);
    validate_project(&project).unwrap();
    let after = project.snapshot();
    history.undo(&mut project).unwrap();
    assert!(same_modulo_next_id(&project, &before));
    history.redo(&mut project).unwrap();
    assert!(project == after);
    let error = fails(set_presets(TOP, list(65)));
    assert_eq!(debug(error), "LimitExceeded(\"suite presets\")");
}

#[test]
fn every_port_domain_and_direction_survives_saving_and_loading() {
    let ports = vec![
        port("audio_in", PortDomain::Audio, PortDir::In, 1),
        port("audio_out", PortDomain::Audio, PortDir::Out, 2),
        port("control_in", PortDomain::Control, PortDir::In, 1),
        port("control_out", PortDomain::Control, PortDir::Out, 1),
        port("event_in", PortDomain::Event, PortDir::In, 1),
        port("event_out", PortDomain::Event, PortDir::Out, 1),
    ];
    let init = Suite {
        ports: ports.clone(),
        ..Suite::default()
    };
    let mut project = Project::new();
    let track = project.add_track("T").unwrap();
    project.apply(add_suite(track, 0, init)).unwrap();
    let text = save_to_string(&project);
    let counts = [
        ("\"domain\": \"audio\"", 2),
        ("\"domain\": \"control\"", 2),
        ("\"domain\": \"event\"", 2),
        ("\"dir\": \"in\"", 3),
        ("\"dir\": \"out\"", 3),
    ];
    for (needle, count) in counts {
        assert_eq!(text.matches(needle).count(), count, "{needle}");
    }
    let loaded = open_from_string(&text).unwrap();
    let device = loaded.tracks()[0].devices[0].id;
    assert_eq!(suite_of(&loaded, device).ports, ports);
    assert_eq!(save_to_string(&loaded), text);
}
