use crate::command::{owned_step, Edit, Step};
use crate::lanes::{check_lane_counts, Lane, LanePoint};
use crate::suite::{IdMap, IdMode};
use crate::suite_index::Place;
use crate::{Addr, Device, DeviceId, Error, LaneId, Project, Result, Target, TrackId};

impl Project {
    pub(crate) fn duplicate_device(
        &mut self,
        id: DeviceId,
        track: TrackId,
        position: usize,
        with_lanes: bool,
    ) -> Result<Vec<Step>> {
        let next_id = self.next_id;
        let steps = self.copy_device(id, track, position, with_lanes);
        if steps.is_err() {
            self.next_id = next_id;
        }
        steps
    }

    fn copy_device(
        &mut self,
        id: DeviceId,
        track: TrackId,
        position: usize,
        with_lanes: bool,
    ) -> Result<Vec<Step>> {
        if !matches!(self.ids.place(id), Some(Place::Track(_))) {
            return Err(Error::MissingDevice(id));
        }
        if !self.index.contains_key(&track) {
            return Err(Error::MissingTrack(track));
        }
        let source = self.device(id).ok_or(Error::MissingDevice(id))?.clone();
        let copy_id = DeviceId(self.allocate_id()?);
        let (inner, mut map) = match source.inner.as_deref() {
            Some(inner) => {
                let mut alloc = || self.allocate_id();
                let (suite, map) = inner.instantiate(&mut alloc, IdMode::Copy)?;
                (Some(Box::new(suite)), map)
            }
            None => (None, IdMap::default()),
        };
        map.0.insert(id.0, copy_id.0);
        let lanes = if with_lanes {
            self.copy_lanes(&map)?
        } else {
            Vec::new()
        };
        let device = Device {
            id: copy_id,
            inner,
            ..source
        };
        let forward = Edit::RestoreDevice {
            track,
            position,
            device,
        };
        let inverse = forward.apply(self)?;
        let mut steps = vec![owned_step(track, forward, inverse)];
        for lane in lanes {
            let forward = Edit::RestoreLane { lane };
            let inverse = self.apply_lane_edit(&forward, true)?;
            steps.push(Step {
                forward,
                inverse,
                track: None,
            });
        }
        Ok(steps)
    }

    fn copy_lanes(&mut self, copied: &IdMap) -> Result<Vec<Lane>> {
        let rows: Vec<(Target, Vec<LanePoint>)> = self
            .lanes
            .values()
            .filter_map(|lane| {
                let Target::Param(addr) = &lane.target else {
                    return None;
                };
                self.ids.place(addr.device)?;
                let device = DeviceId(*copied.0.get(&addr.device.0)?);
                let key = addr.key.clone();
                Some((Target::Param(Addr { device, key }), lane.points.clone()))
            })
            .collect();
        let added: usize = rows.iter().map(|(_, points)| points.len()).sum();
        let total = self.lane_point_count().saturating_add(added);
        check_lane_counts(self.lanes.len() + rows.len(), 0, total)?;
        rows.into_iter()
            .map(|(target, points)| {
                let id = LaneId(self.allocate_id()?);
                Ok(Lane { id, target, points })
            })
            .collect()
    }
}
