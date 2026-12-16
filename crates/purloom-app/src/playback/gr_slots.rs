use std::collections::{BTreeMap, BTreeSet};

use purloom_core::{ChangeSet, Device, Project, Track, TrackId};

use super::route::PendingLive;

/// Record changes when they are published, not just when the UI happens to poll:
/// bypass and re-enable can share a single UI frame.
#[derive(Default)]
pub(super) struct GrSlots {
    revisions: BTreeMap<(u64, u16), u64>,
}

impl GrSlots {
    pub(super) fn revision(&self, track: u64, slot: u16) -> u64 {
        self.revisions.get(&(track, slot)).copied().unwrap_or(0)
    }

    pub(super) fn publish(
        &mut self,
        before: &Project,
        project: &Project,
        changes: &ChangeSet,
        serial: u64,
        pending: &PendingLive,
    ) {
        if changes.global {
            if !self.revisions.is_empty() {
                let live: BTreeSet<_> = project.tracks().iter().map(|track| track.id.0).collect();
                self.revisions
                    .retain(|&(track, _), _| live.contains(&track));
            }
            for (index, track) in project.tracks().iter().enumerate() {
                let old = before
                    .tracks()
                    .get(index)
                    .filter(|old| old.id == track.id)
                    .or_else(|| before.track(track.id));
                self.mark_track(track.id, old, Some(track), serial, pending);
            }
            return;
        }

        for &track in &changes.tracks {
            self.mark_track(
                track,
                before.track(track),
                project.track(track),
                serial,
                pending,
            );
        }
    }

    fn mark_track(
        &mut self,
        id: TrackId,
        before: Option<&Track>,
        after: Option<&Track>,
        serial: u64,
        pending: &PendingLive,
    ) {
        fn has_compressor(device: &Device) -> bool {
            device.inner.as_deref().map_or_else(
                || device.kind.as_str() == "purloom.compressor",
                |suite| suite.nodes.iter().any(has_compressor),
            )
        }

        fn same_gr_rack(track: TrackId, old: &Device, new: &Device, pending: &PendingLive) -> bool {
            if old.id != new.id
                || old.kind != new.kind
                || old.module_version != new.module_version
                || old.enabled != new.enabled
                || old.assets != new.assets
            {
                return false;
            }
            match (old.inner.as_deref(), new.inner.as_deref()) {
                (None, None) => pending.matches_params(track, old, new),
                (Some(old), Some(new)) => {
                    old.origin == new.origin
                        && old.ports == new.ports
                        && old.wires == new.wires
                        && old.exposed == new.exposed
                        && old.nodes.len() == new.nodes.len()
                        && old
                            .nodes
                            .iter()
                            .zip(&new.nodes)
                            .all(|(old, new)| same_gr_rack(track, old, new, pending))
                }
                _ => false,
            }
        }

        let old = before.map_or(&[][..], |track| track.devices.as_slice());
        let new = after.map_or(&[][..], |track| track.devices.as_slice());
        for i in 0..old.len().max(new.len()) {
            if old
                .get(i)
                .zip(new.get(i))
                .is_some_and(|(old, new)| same_gr_rack(id, old, new, pending))
            {
                continue;
            }
            let Ok(index) = u16::try_from(i) else {
                break;
            };
            let slot = (id.0, index);
            if new.get(i).is_some_and(has_compressor) {
                self.revisions.insert(slot, serial);
            } else {
                self.revisions.remove(&slot);
            }
        }
    }
}
