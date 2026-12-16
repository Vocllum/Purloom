use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use purloom_core::{
    Addr, ChangeSet, ClipId, Device, DeviceId, LaneId, ParamKey, Project, Target, Track, TrackId,
};
use purloom_engine::{audible, BusMix, LiveHandle, RenderPlan};

use super::source::Published;
use crate::audio::{lock, Session, SyncFn, TableKey};
use crate::device_params;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Routed {
    pub(crate) bank_writes: u64,
    pub(crate) bus_targets: u64,
    pub(crate) escalated: u64,
    pub(crate) table_edits: u64,
    pub(crate) table_fallbacks: u64,
    pub(crate) compile: bool,
}

impl Routed {
    pub(crate) fn unrouted(changes: &ChangeSet) -> Self {
        let escalated = changes.params.len() as u64;
        let table_fallbacks = entries(changes);
        Self {
            escalated,
            table_fallbacks,
            compile: escalated > 0 || table_fallbacks > 0 || structural(changes),
            ..Self::default()
        }
    }
}

fn structural(changes: &ChangeSet) -> bool {
    changes.global || !changes.tracks.is_empty()
}

fn entries(changes: &ChangeSet) -> u64 {
    (changes.notes.len() + changes.lanes.len()) as u64
}

fn find_track(project: &Project, id: TrackId) -> Option<&Track> {
    project.tracks().iter().find(|track| track.id == id)
}

pub fn stored_value(project: &Project, target: &Target) -> Option<f64> {
    match target {
        Target::Gain(id) => Some(f64::from(find_track(project, *id)?.mix.gain)),
        Target::Pan(id) => Some(f64::from(find_track(project, *id)?.mix.pan)),
        Target::Param(addr) => leaf_value(project, addr).map(|(_, value)| value),
    }
}

fn leaf_value(project: &Project, addr: &Addr) -> Option<(Addr, f64)> {
    let leaf = project.resolve(addr)?;
    let value = project
        .device(leaf.device)?
        .params
        .get(&leaf.key)
        .copied()?;
    Some((leaf, value))
}

fn live_value(project: &Project, addr: &Addr) -> Option<(Addr, f64)> {
    leaf_value(project, addr).or_else(|| device_params::resolve(project, addr))
}

fn mix_of(track: &Track, any_solo: bool) -> BusMix {
    let mix = track.mix;
    BusMix {
        gain: mix.gain,
        pan: mix.pan,
        audible: audible(any_solo, mix.solo, mix.mute),
    }
}

fn any_solo(project: &Project) -> bool {
    project.tracks().iter().any(|track| track.mix.solo)
}

#[derive(Default)]
pub(crate) struct PendingLive {
    params: BTreeMap<(u64, u64, String), f32>,
    mixes: BTreeMap<u64, BusMix>,
}

impl PendingLive {
    /// The published snapshot lags ParamBank during a live gesture. Match only
    /// values actually routed there; a same-ID preset replacement is not a gesture.
    pub(super) fn matches_params(&self, track: TrackId, old: &Device, new: &Device) -> bool {
        if self.params.is_empty() {
            return old.params == new.params;
        }

        let first = (track.0, old.id.0, String::new());
        let mut expected = None;
        for ((bus, device, key), applied) in self.params.range(first..) {
            if (*bus, *device) != (track.0, old.id.0) {
                break;
            }
            let Ok(key) = ParamKey::new(key.as_str()) else {
                return false;
            };
            let current = new.params.get(&key).copied();
            let effective = current.or_else(|| device_params::default_value(new, &key));
            if effective.map(|v| v as f32) != Some(*applied) {
                return false;
            }
            let values = expected.get_or_insert_with(|| old.params.clone());
            if let Some(value) = current {
                values.insert(key, value);
            } else {
                values.remove(&key);
            }
        }
        expected.as_ref().unwrap_or(&old.params) == &new.params
    }
}

enum Reached {
    Bank {
        bus: u64,
        device: u64,
        key: String,
        value: f32,
    },
    Bus {
        bus: u64,
        mix: BusMix,
    },
}

fn reach(
    (project, solo): (&Project, bool),
    target: &Target,
    session: &mut Session,
) -> Option<Reached> {
    match target {
        Target::Param(addr) => {
            let (leaf, value) = live_value(project, addr)?;
            let bus = project.owner_track(leaf.device)?;
            let value = value as f32;
            let slot = (leaf.device.0, leaf.key.as_str());
            session
                .set_param(bus.0, slot, value)
                .then(|| Reached::Bank {
                    bus: bus.0,
                    device: leaf.device.0,
                    key: leaf.key.as_str().to_owned(),
                    value,
                })
        }
        Target::Gain(id) | Target::Pan(id) => {
            let mix = mix_of(find_track(project, *id)?, solo);
            session
                .set_bus_mix(id.0, mix)
                .then_some(Reached::Bus { bus: id.0, mix })
        }
    }
}

type Models<'a> = (&'a Project, &'a Project);

fn note_ownership_changed((project, previous): Models, changes: &ChangeSet) -> bool {
    changes.notes.iter().any(|id| {
        previous
            .note_clip(*id)
            .zip(project.note_clip(*id))
            .is_some_and(|(old, new)| old.track != new.track)
    })
}

fn events_key(session: &Session, (project, previous): Models, clip: ClipId) -> Option<TableKey> {
    let track = project
        .note_clip(clip)
        .or_else(|| previous.note_clip(clip))?
        .track;
    find_track(project, track)?;
    session
        .has_graph(track.0)
        .then_some(TableKey::Events(track.0))
}

fn lane_key(session: &Session, project: &Project, id: LaneId) -> Option<Option<TableKey>> {
    let Some(leaf) = project.lane_leaf(id) else {
        return Some(None);
    };
    let key = match leaf {
        Target::Param(addr) => {
            let bus = project.owner_track(addr.device)?;
            let slot = session.param_slot(bus.0, addr.device.0, addr.key.as_str())?;
            TableKey::Param {
                bus: bus.0,
                slot,
                device: addr.device.0,
                key: addr.key.as_str().to_owned(),
            }
        }
        Target::Gain(track) => TableKey::Gain(track.0),
        Target::Pan(track) => TableKey::Pan(track.0),
    };
    let lane_bus = !matches!(key, TableKey::Param { .. });
    let reachable = session.has_graph(key.bus()) && (!lane_bus || session.has_lanes(key.bus()));
    reachable.then_some(Some(key))
}

fn lane_keys(session: &Session, (project, previous): Models, id: LaneId) -> Option<Vec<TableKey>> {
    let new = lane_key(session, project, id)?;
    let old = lane_key(session, previous, id)?;
    Some(new.into_iter().chain(old).collect())
}

fn table_keys(
    session: &Session,
    models: Models,
    changes: &ChangeSet,
) -> Option<BTreeSet<TableKey>> {
    let mut keys = BTreeSet::new();
    for clip in &changes.notes {
        keys.insert(events_key(session, models, *clip)?);
    }
    for lane in &changes.lanes {
        keys.extend(lane_keys(session, models, *lane)?);
    }
    Some(keys)
}

pub(crate) fn route_params(
    project: &Project,
    changes: &ChangeSet,
    session: &mut Session,
    mut pending: Option<&mut PendingLive>,
) -> Routed {
    let (mut routed, solo) = (Routed::default(), any_solo(project));
    for (target, _) in &changes.params {
        match reach((project, solo), target, session) {
            Some(Reached::Bank {
                bus,
                device,
                key,
                value,
            }) => {
                routed.bank_writes += 1;
                if let Some(pending) = pending.as_deref_mut() {
                    pending.params.insert((bus, device, key), value);
                }
            }
            Some(Reached::Bus { bus, mix }) => {
                routed.bus_targets += 1;
                if let Some(pending) = pending.as_deref_mut() {
                    pending.mixes.insert(bus, mix);
                }
            }
            None => routed.escalated += 1,
        }
    }
    routed.compile = routed.escalated > 0;
    routed
}

pub(crate) fn route(
    models: Models,
    changes: &ChangeSet,
    session: &mut Session,
    compile_pending: bool,
) -> Routed {
    let (project, _) = models;
    let mut routed = route_params(project, changes, session, None);
    let moved_between_tracks = note_ownership_changed(models, changes);
    let whole =
        moved_between_tracks || routed.escalated > 0 || structural(changes) || compile_pending;
    if moved_between_tracks {
        session.invalidate_tables();
    } else if whole {
        session.discard_tables();
    }
    let wanted = entries(changes);
    let keys = (!whole && wanted > 0 && session.tables_open())
        .then(|| table_keys(session, models, changes))
        .flatten()
        .filter(|keys| keys.len() <= session.swap_limit());
    match keys {
        Some(keys) => {
            routed.table_edits = wanted;
            session.want_tables(keys.into_iter().collect());
        }
        None => routed.table_fallbacks = wanted,
    }
    routed.compile = whole || routed.table_fallbacks > 0;
    routed
}

pub(crate) fn settle(published: &Published, session: &mut Session) -> bool {
    let landed = session.take_landed();
    if !landed.is_empty() {
        let project = lock(published);
        for (bus, device, key) in landed {
            let Ok(name) = ParamKey::new(&key) else {
                continue;
            };
            let addr = Addr {
                device: DeviceId(device),
                key: name,
            };
            if let Some((_, value)) = live_value(&project, &addr) {
                session.set_param(bus, (device, &key), value as f32);
            }
        }
    }
    session.take_recompile()
}

fn write_device(device: &Device, compiled: &Project, handle: &LiveHandle) {
    let stored = device.params.iter().map(|(key, &value)| (key, value));
    let removed = compiled
        .device(device.id)
        .into_iter()
        .flat_map(|old| old.params.keys())
        .filter(|&key| !device.params.contains_key(key))
        .filter_map(|key| Some((key, device_params::default_value(device, key)?)));
    for (key, value) in stored.chain(removed) {
        if let Some(slot) = handle.map.slot(device.id.0, key.as_str()) {
            handle.bank.set(slot, value as f32);
        }
    }
    for node in device.inner.iter().flat_map(|suite| &suite.nodes) {
        write_device(node, compiled, handle);
    }
}

pub(crate) fn model_sync(published: Published, compiled: Arc<Project>) -> SyncFn {
    Box::new(move |plan: &RenderPlan| {
        let project = Arc::clone(&lock(&published));
        for bus in plan.buses() {
            let track = find_track(&project, TrackId(bus.id));
            if let (Some(track), Some(handle)) = (track, &bus.live) {
                track
                    .devices
                    .iter()
                    .for_each(|device| write_device(device, &compiled, handle));
            }
        }
        let solo = any_solo(&project);
        plan.buses()
            .iter()
            .filter_map(|bus| {
                let mix = mix_of(find_track(&project, TrackId(bus.id))?, solo);
                let differs = match &bus.lanes {
                    Some(lanes) => {
                        lanes.base != [mix.gain, mix.pan] || lanes.audible != mix.audible
                    }
                    None => bus.target != mix.multipliers(),
                };
                differs.then_some((bus.id, mix))
            })
            .collect()
    })
}

pub(crate) fn apply_pending_live(
    plan: &RenderPlan,
    pending: &PendingLive,
    fixes: &mut Vec<(u64, BusMix)>,
) {
    if pending.params.is_empty() && pending.mixes.is_empty() {
        return;
    }
    for bus in plan.buses() {
        if let Some(handle) = &bus.live {
            for (&(_, device, ref key), &value) in pending
                .params
                .range((bus.id, 0, String::new())..)
                .take_while(|((p_bus, _, _), _)| *p_bus == bus.id)
            {
                if let Some(slot) = handle.map.slot(device, key) {
                    handle.bank.set(slot, value);
                }
            }
        }
        if let Some(&mix) = pending.mixes.get(&bus.id) {
            if let Some(entry) = fixes.iter_mut().find(|(id, _)| *id == bus.id) {
                entry.1 = mix;
            } else {
                let differs = match &bus.lanes {
                    Some(lanes) => {
                        lanes.base != [mix.gain, mix.pan] || lanes.audible != mix.audible
                    }
                    None => bus.target != mix.multipliers(),
                };
                if differs {
                    fixes.push((bus.id, mix));
                }
            }
        }
    }
}
