use std::ops::Range;

use crate::command::{Command, Edit, Step};
use crate::lanes::{check_lane_counts, check_points, normalize_points, Lane, LanePoint};
use crate::{Error, InvariantViolation, LaneId, Project, Result, Target};

fn disordered(first: Option<&LanePoint>, second: Option<&LanePoint>) -> bool {
    first
        .zip(second)
        .is_some_and(|(first, second)| first.tick >= second.tick)
}

impl Project {
    pub(crate) fn apply_lane_command(&mut self, command: Command) -> Result<Step> {
        let next_id = self.next_id;
        let result = self.plan_lane(command).and_then(|forward| {
            let inverse = self.apply_lane_edit(&forward, true)?;
            Ok(Step {
                forward,
                inverse,
                track: None,
            })
        });
        if result.is_err() {
            self.next_id = next_id;
        }
        result
    }

    fn plan_lane(&mut self, command: Command) -> Result<Edit> {
        Ok(match command {
            Command::AddLane { target, points } => {
                self.check_resolves(&target)?;
                let in_project = self.lane_point_count().saturating_add(points.len());
                check_lane_counts(self.lanes.len() + 1, points.len(), in_project)?;
                let points = normalize_points(&target, points)?;
                check_points(&target, &points)?;
                let id = LaneId(self.allocate_id()?);
                Edit::RestoreLane {
                    lane: Lane { id, target, points },
                }
            }
            Command::RemoveLane { id } => Edit::RemoveLane { id },
            Command::RetargetLane { id, target } => {
                self.lane_ref(id)?;
                self.check_resolves(&target)?;
                Edit::RetargetLane { id, target }
            }
            Command::EditLane { id, remove, insert } => {
                let target = &self.lane_ref(id)?.target;
                check_lane_counts(0, insert.len(), 0)?;
                let insert = normalize_points(target, insert)?;
                Edit::SpliceLane { id, remove, insert }
            }
            _ => unreachable!("only lane commands are planned here"),
        })
    }

    fn lane_ref(&self, id: LaneId) -> Result<&Lane> {
        self.lanes.get(&id).ok_or(Error::MissingLane(id))
    }

    fn lane_mut(&mut self, id: LaneId) -> Result<&mut Lane> {
        self.lanes.get_mut(&id).ok_or(Error::MissingLane(id))
    }

    fn check_resolves(&self, target: &Target) -> Result<()> {
        match target {
            Target::Param(addr) => {
                self.device(addr.device)
                    .ok_or(Error::MissingDevice(addr.device))?;
                self.resolve(addr)
                    .map(drop)
                    .ok_or(Error::InvariantViolation(InvariantViolation::ParamMissing))
            }
            Target::Gain(track) | Target::Pan(track) => {
                if self.index.contains_key(track) {
                    Ok(())
                } else {
                    Err(Error::MissingTrack(*track))
                }
            }
        }
    }

    pub(crate) fn apply_lane_edit(&mut self, edit: &Edit, fresh: bool) -> Result<Edit> {
        Ok(match edit {
            Edit::RestoreLane { lane } => {
                self.restore_lane(lane.clone(), fresh)?;
                Edit::RemoveLane { id: lane.id }
            }
            Edit::RemoveLane { id } => Edit::RestoreLane {
                lane: self.lanes.remove(id).ok_or(Error::MissingLane(*id))?,
            },
            Edit::RetargetLane { id, target } => {
                check_points(target, &self.lane_ref(*id)?.points)?;
                Edit::RetargetLane {
                    id: *id,
                    target: std::mem::replace(&mut self.lane_mut(*id)?.target, target.clone()),
                }
            }
            Edit::SpliceLane { id, remove, insert } => self.edit_lane(*id, remove, insert)?,
            _ => unreachable!("only lane edits are applied here"),
        })
    }

    fn restore_lane(&mut self, lane: Lane, fresh: bool) -> Result<()> {
        self.validate_restore_id(lane.id.0)?;
        let id = lane.id.0;
        if !fresh
            && self
                .note_clips
                .values()
                .any(|clip| clip.notes.iter().any(|note| note.id.0 == id))
        {
            return Err(Error::DuplicateId { id });
        }
        let in_project = self.lane_point_count().saturating_add(lane.points.len());
        check_lane_counts(self.lanes.len() + 1, lane.points.len(), in_project)?;
        check_points(&lane.target, &lane.points)?;
        self.lanes.insert(lane.id, lane);
        Ok(())
    }

    fn edit_lane(
        &mut self,
        id: LaneId,
        remove: &Range<usize>,
        insert: &[LanePoint],
    ) -> Result<Edit> {
        let others = self.lane_point_count() - self.lane_ref(id)?.points.len();
        let lane = self.lane_mut(id)?;
        let len = lane.points.len();
        if remove.start > remove.end || remove.end > len {
            return Err(Error::LimitExceeded("lane point range"));
        }
        let new_len = len - remove.len() + insert.len();
        check_lane_counts(0, new_len, others.saturating_add(new_len))?;
        check_points(&lane.target, insert)?;
        let before = remove
            .start
            .checked_sub(1)
            .and_then(|index| lane.points.get(index));
        let after = lane.points.get(remove.end);
        if disordered(before, insert.first()) || disordered(insert.last(), after) {
            return Err(Error::InvariantViolation(InvariantViolation::LaneOrder));
        }
        let removed = lane
            .points
            .splice(remove.clone(), insert.iter().copied())
            .collect();
        Ok(Edit::SpliceLane {
            id,
            remove: remove.start..remove.start + insert.len(),
            insert: removed,
        })
    }
}
