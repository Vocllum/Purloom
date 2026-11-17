use crate::command::{owned_step, Edit, Step};
use crate::suite::{IdMap, IdMode};
use crate::suite_index::Place;
use crate::{Device, DeviceId, Error, Project, Result, TrackId};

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
        if with_lanes {
            steps.extend(self.copy_lanes(&map));
        }
        Ok(steps)
    }

    fn copy_lanes(&mut self, _copied: &IdMap) -> Vec<Step> {
        Vec::new()
    }
}
