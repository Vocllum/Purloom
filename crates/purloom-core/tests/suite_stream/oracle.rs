use std::collections::{BTreeMap, BTreeSet};

use purloom_core::*;

use super::suite_common::*;

fn flat(project: &Project) -> BTreeMap<u64, (TrackId, &Device)> {
    fn walk<'a>(
        device: &'a Device,
        track: TrackId,
        out: &mut BTreeMap<u64, (TrackId, &'a Device)>,
    ) {
        out.insert(device.id.0, (track, device));
        for node in device.inner.iter().flat_map(|inner| &inner.nodes) {
            walk(node, track, out);
        }
    }
    let mut out = BTreeMap::new();
    for track in project.tracks() {
        track
            .devices
            .iter()
            .for_each(|device| walk(device, track.id, &mut out));
    }
    out
}

fn structure(suite: &Suite) -> Suite {
    let nodes = suite.nodes.iter().map(|node| leaf(node.id.0, "x", &[]));
    Suite {
        nodes: nodes.collect(),
        panels: Vec::new(),
        ..suite.clone()
    }
}

fn expected(before: &Project, after: &Project, created: Vec<u64>) -> ChangeSet {
    let mut set = ChangeSet {
        created,
        ..ChangeSet::default()
    };
    let order = |project: &Project| {
        let ids = project.tracks().iter().map(|track| track.id);
        ids.collect::<Vec<_>>()
    };
    let list = |track: &Track| {
        let ids = track.devices.iter().map(|device| device.id);
        ids.collect::<Vec<_>>()
    };
    set.global |= order(before) != order(after);
    for track in after.tracks() {
        let Some(old) = before.tracks().iter().find(|known| known.id == track.id) else {
            continue;
        };
        set.presentation |= old.name != track.name;
        if old.mix.gain != track.mix.gain {
            let gain = f64::from(track.mix.gain);
            set.params.push((Target::Gain(track.id), gain));
        }
        if old.mix.pan != track.mix.pan {
            let pan = f64::from(track.mix.pan);
            set.params.push((Target::Pan(track.id), pan));
        }
        set.global |= old.mix.mute != track.mix.mute || old.mix.solo != track.mix.solo;
        if list(old) != list(track) {
            set.tracks.insert(track.id);
        }
    }
    let (old_devices, new_devices) = (flat(before), flat(after));
    for (id, (track, device)) in &new_devices {
        let Some((_, old)) = old_devices.get(id) else {
            continue;
        };
        if old.enabled != device.enabled
            || old
                .params
                .keys()
                .any(|name| !device.params.contains_key(name))
        {
            set.tracks.insert(*track);
        }
        for (name, value) in &device.params {
            if old.params.get(name) != Some(value) {
                let key = name.clone();
                let target = Target::Param(Addr {
                    device: device.id,
                    key,
                });
                set.params.push((target, *value));
            }
        }
        if let (Some(was), Some(is)) = (old.inner.as_deref(), device.inner.as_deref()) {
            if structure(was) != structure(is) {
                set.tracks.insert(*track);
            }
            set.presentation |= was.panels != is.panels;
        }
    }
    set.global |= before.assets() != after.assets()
        || before.tempo_map() != after.tempo_map()
        || before.meter_map() != after.meter_map();
    set.transport |= before.loop_range() != after.loop_range();
    for (id, new) in after.clips() {
        match before.clips().get(id) {
            Some(old) if old == new => {}
            Some(old) => set.tracks.extend([old.track, new.track]),
            None => {
                set.tracks.insert(new.track);
            }
        }
    }
    for (id, old) in before.clips() {
        if !after.clips().contains_key(id) {
            set.tracks.insert(old.track);
        }
    }
    set
}

fn param_map(set: &ChangeSet) -> BTreeMap<Target, f64> {
    set.params.iter().cloned().collect()
}

pub fn check(
    label: &str,
    before: &Project,
    after: &Project,
    got: &ChangeSet,
    created: Vec<u64>,
    exact: bool,
) {
    let want = expected(before, after, created);
    if exact {
        assert_eq!(got.tracks, want.tracks, "{label} tracks");
        let flags = |set: &ChangeSet| (set.global, set.presentation, set.transport);
        assert_eq!(flags(got), flags(&want), "{label} flags");
        assert_eq!(param_map(got), param_map(&want), "{label} params");
        assert_eq!(got.created, want.created, "{label} created");
    } else {
        assert!(want.tracks.is_subset(&got.tracks), "{label} tracks");
        let covers = got.global >= want.global
            && got.presentation >= want.presentation
            && got.transport >= want.transport;
        assert!(covers, "{label} flags");
        let reported = param_map(got);
        let settled = |target: &Target, value: &f64| match target {
            Target::Param(addr) => flat(after)
                .get(&addr.device.0)
                .is_some_and(|(_, device)| device.params.get(&addr.key) == Some(value)),
            _ => true,
        };
        let params = want
            .params
            .iter()
            .all(|(target, value)| reported.get(target) == Some(value) || settled(target, value));
        assert!(params, "{label} params");
        assert!(
            want.created.iter().all(|id| got.created.contains(id)),
            "{label} created"
        );
    }
    assert!(got.lanes.is_empty() && got.notes.is_empty(), "{label}");
}

pub fn new_ids(before: &Project, after: &Project) -> Vec<u64> {
    let known: BTreeSet<u64> = all_ids(before).into_iter().collect();
    let mut fresh: Vec<u64> = all_ids(after)
        .into_iter()
        .filter(|id| !known.contains(id))
        .collect();
    fresh.sort_unstable();
    fresh
}
