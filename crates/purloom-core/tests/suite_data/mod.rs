#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use purloom_core::*;
use serde_json::{json, Value};

use crate::suite_common::*;

pub fn walk(device: &Device, track: TrackId, out: &mut BTreeMap<u64, TrackId>) {
    out.insert(device.id.0, track);
    for node in device.inner.iter().flat_map(|inner| &inner.nodes) {
        walk(node, track, out);
    }
}

pub fn nodes(project: &Project) -> BTreeMap<u64, TrackId> {
    let mut nodes = BTreeMap::new();
    for track in project.tracks() {
        for device in &track.devices {
            walk(device, track.id, &mut nodes);
        }
    }
    nodes
}

fn assert_found(project: &Project, nodes: BTreeMap<u64, TrackId>) {
    for (id, track) in nodes {
        let found = project.device(DeviceId(id)).map(|device| device.id.0);
        assert_eq!(found, Some(id), "device {id}");
        assert_eq!(
            project.owner_track(DeviceId(id)),
            Some(track),
            "owner of {id}"
        );
    }
}

pub fn assert_present(project: &Project) {
    assert_found(project, nodes(project));
}

pub fn assert_subtree(project: &Project, root: DeviceId) {
    let mut found = BTreeMap::new();
    let track = project.owner_track(root).unwrap();
    walk(project.device(root).unwrap(), track, &mut found);
    assert_found(project, found);
}

pub fn assert_gone(project: &Project, before: &Project) {
    let now = nodes(project);
    for id in nodes(before).keys().filter(|id| !now.contains_key(id)) {
        assert!(
            project.device(DeviceId(*id)).is_none(),
            "device {id} is gone"
        );
        assert_eq!(project.owner_track(DeviceId(*id)), None, "owner of {id}");
    }
}

pub fn assert_index(project: &Project) {
    assert_present(project);
    let present = nodes(project);
    for id in (1..project.next_id() + 8).filter(|id| !present.contains_key(id)) {
        assert!(project.device(DeviceId(id)).is_none(), "device {id}");
        assert_eq!(project.owner_track(DeviceId(id)), None, "owner of {id}");
    }
}

pub fn chain(levels: usize, id: u64) -> Suite {
    let node = if levels == 1 {
        leaf(id, "osc", &[])
    } else {
        suite_node(id, chain(levels - 1, id + 1))
    };
    Suite {
        nodes: vec![node],
        ..Suite::default()
    }
}

pub fn replace(
    id: u64,
    kind_name: &str,
    version: u32,
    params: &[(&str, f64)],
    inner: Option<Suite>,
) -> Command {
    Command::ReplaceInstance {
        id: DeviceId(id),
        kind: kind(kind_name),
        module_version: version,
        params: params
            .iter()
            .map(|(name, value)| (key(name), *value))
            .collect(),
        inner: inner.map(Box::new),
    }
}

pub fn replace_suite(id: u64, inner: Suite) -> Command {
    replace(id, SUITE_KIND, 2, &[], Some(inner))
}

pub fn created_ids(set: impl IntoIterator<Item = u64>) -> Vec<u64> {
    let mut ids: Vec<u64> = set.into_iter().collect();
    ids.sort_unstable();
    ids
}

pub fn flat(ids: &[u64]) -> Suite {
    Suite {
        nodes: ids.iter().map(|id| leaf(*id, "osc", &[])).collect(),
        ..Suite::default()
    }
}

pub fn blob_of_depth(depth: usize) -> serde_json::Value {
    (0..depth).fold(json!(0), |value, _| json!([value]))
}

pub const GOLDEN: &str = include_str!("../golden_suite/suite_v1.json");

#[rustfmt::skip]
pub fn def() -> SuiteDef {
    let bank = Suite {
        name: "Bank".to_owned(),
        nodes: vec![leaf(20, "lowpass", &[("cutoff", 0.5)])],
        wires: vec![wire(21, end(None, "in"), end(Some(20), "in"), 1.0)],
        ports: vec![port("in", PortDomain::Audio, PortDir::In, 2)],
        exposed: vec![exposed("cutoff", 20, "cutoff")],
        ..Suite::default()
    };
    let rename = |def, from: &str, to: &str| Rename {
        from_version: 1,
        def,
        from: from.to_owned(),
        to: to.to_owned(),
    };
    SuiteDef {
        kind: "purloom.basic-synth".to_owned(),
        suite_version: 2,
        name: "Basic Synth".to_owned(),
        suite: SuiteInit(Suite {
            name: "Voice".to_owned(),
            nodes: vec![Device { def: 7, ..leaf(1, "osc", &[("tune", 0.5)]) }, suite_node(2, bank)],
            wires: vec![
                wire(3, end(Some(1), "out"), end(Some(2), "in"), 0.5),
                wire(4, end(None, "notes"), end(Some(1), "notes"), 1.0),
            ],
            ports: vec![port("notes", PortDomain::Event, PortDir::In, 1)],
            exposed: vec![exposed("cutoff", 2, "cutoff")],
            panels: vec![panel(5, "Main", &[("knob", "cutoff")], json!({ "layout": [[1, 2.5], "x", null, true] }))],
            presets: vec![preset(6, "Init", &[("cutoff", 0.25)])],
            origin: Some(SuiteRef { kind: kind("purloom.basic-synth"), version: 1 }),
            ..Suite::default()
        }),
        renames: vec![rename(7, "pitch", "tune"), rename(2, "freq", "cutoff")],
    }
}

pub fn suite_golden() -> Value {
    serde_json::from_str(GOLDEN).unwrap()
}

pub fn load(value: &Value) -> Result<SuiteDef> {
    load_suite_from_str(&value.to_string())
}

pub fn failure(result: Result<SuiteDef>) -> String {
    match result {
        Ok(_) => "loaded".to_owned(),
        Err(error) => format!("{error:?}"),
    }
}

#[rustfmt::skip]
pub fn entries(directory: &Path) -> Vec<std::ffi::OsString> {
    let mut names: Vec<_> = fs::read_dir(directory).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    names.sort();
    names
}

pub fn order(device: &Device, out: &mut Vec<u64>) {
    out.push(device.id.0);
    if let Some(inner) = device.inner.as_deref() {
        inner.nodes.iter().for_each(|node| order(node, out));
        out.extend(inner.wires.iter().map(|wire| wire.id.0));
        out.extend(inner.panels.iter().map(|panel| panel.id.0));
        out.extend(inner.presets.iter().map(|preset| preset.id.0));
    }
}

#[rustfmt::skip]
pub fn renumbered(device: &Device, map: &BTreeMap<u64, u64>) -> Device {
    let to = |id: u64| map.get(&id).copied().unwrap_or(id);
    let node = |end: &End| End { node: end.node.map(|node| DeviceId(to(node.0))), key: end.key.clone() };
    let inner = device.inner.as_deref().map(|suite| Suite {
        nodes: suite.nodes.iter().map(|node| renumbered(node, map)).collect(),
        node_positions: suite.node_positions.iter().map(|(id, position)| (DeviceId(to(id.0)), *position)).collect(),
        wires: suite
            .wires
            .iter()
            .map(|w| Wire { id: WireId(to(w.id.0)), from: node(&w.from), to: node(&w.to), amount: w.amount })
            .collect(),
        exposed: suite
            .exposed
            .iter()
            .map(|e| Exposed { node: DeviceId(to(e.node.0)), ..e.clone() })
            .collect(),
        panels: suite.panels.iter().map(|p| Panel { id: PanelId(to(p.id.0)), ..p.clone() }).collect(),
        presets: suite.presets.iter().map(|p| Preset { id: PresetId(to(p.id.0)), ..p.clone() }).collect(),
        ..suite.clone()
    });
    Device { id: DeviceId(to(device.id.0)), inner: inner.map(Box::new), ..device.clone() }
}

pub fn expected_copy(source: &Device, next_id: u64) -> (Device, Vec<u64>) {
    let mut old = Vec::new();
    order(source, &mut old);
    let map: BTreeMap<u64, u64> = old
        .iter()
        .zip(next_id..)
        .map(|(old, new)| (*old, new))
        .collect();
    (
        renumbered(source, &map),
        (next_id..next_id + old.len() as u64).collect(),
    )
}
