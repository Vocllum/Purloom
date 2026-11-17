use std::sync::Arc;

use purloom_core::{Addr, ChangeSet, Device, Project, Target, Track, TrackId};
use purloom_engine::{audible, bus_target, LiveHandle, PlanBus, RenderPlan};

use super::source::{lock, Published};
use crate::audio::{Session, SyncFn};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Routed {
    pub(crate) bank_writes: u64,
    pub(crate) bus_targets: u64,
    pub(crate) escalated: u64,
    pub(crate) compile: bool,
}

impl Routed {
    pub(crate) fn unrouted(changes: &ChangeSet) -> Self {
        let escalated = changes.params.len() as u64;
        Self {
            escalated,
            compile: escalated > 0 || structural(changes),
            ..Self::default()
        }
    }
}

fn structural(changes: &ChangeSet) -> bool {
    changes.global
        || !changes.tracks.is_empty()
        || !changes.notes.is_empty()
        || !changes.lanes.is_empty()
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

fn target_of(track: &Track, any_solo: bool) -> [f32; 2] {
    let mix = track.mix;
    let heard = audible(any_solo, mix.solo, mix.mute);
    bus_target(f64::from(mix.gain), f64::from(mix.pan), heard)
}

fn any_solo(project: &Project) -> bool {
    project.tracks().iter().any(|track| track.mix.solo)
}

enum Reached {
    Bank,
    Bus,
}

fn reach(
    (project, solo): (&Project, bool),
    target: &Target,
    session: &mut Session,
) -> Option<Reached> {
    match target {
        Target::Param(addr) => {
            let (leaf, value) = leaf_value(project, addr)?;
            let bus = project.owner_track(leaf.device)?;
            let slot = (leaf.device.0, leaf.key.as_str());
            session
                .set_param(bus.0, slot, value as f32)
                .then_some(Reached::Bank)
        }
        Target::Gain(id) | Target::Pan(id) => {
            let multipliers = target_of(find_track(project, *id)?, solo);
            session
                .set_bus_target(id.0, multipliers)
                .then_some(Reached::Bus)
        }
    }
}

pub(crate) fn route(project: &Project, changes: &ChangeSet, session: &mut Session) -> Routed {
    let (mut routed, solo) = (Routed::default(), any_solo(project));
    for (target, _) in &changes.params {
        match reach((project, solo), target, session) {
            Some(Reached::Bank) => routed.bank_writes += 1,
            Some(Reached::Bus) => routed.bus_targets += 1,
            None => routed.escalated += 1,
        }
    }
    routed.compile = routed.escalated > 0 || structural(changes);
    routed
}

fn write_device(device: &Device, handle: &LiveHandle) {
    for (key, value) in &device.params {
        if let Some(slot) = handle.map.slot(device.id.0, key.as_str()) {
            handle.bank.set(slot, *value as f32);
        }
    }
    for node in device.inner.iter().flat_map(|suite| &suite.nodes) {
        write_device(node, handle);
    }
}

pub(crate) fn model_sync(published: Published) -> SyncFn {
    Box::new(move |plan: &RenderPlan| {
        let project = Arc::clone(&lock(&published));
        for bus in plan.buses() {
            let track = find_track(&project, TrackId(bus.id));
            if let (Some(track), Some(handle)) = (track, &bus.live) {
                track
                    .devices
                    .iter()
                    .for_each(|device| write_device(device, handle));
            }
        }
        let solo = any_solo(&project);
        let now = |bus: &PlanBus| {
            let track = find_track(&project, TrackId(bus.id))?;
            Some(target_of(track, solo)).filter(|target| *target != bus.target)
        };
        plan.buses()
            .iter()
            .filter_map(|bus| Some((bus.id, now(bus)?)))
            .collect()
    })
}
