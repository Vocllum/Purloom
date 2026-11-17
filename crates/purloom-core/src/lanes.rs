use std::collections::BTreeMap;

use crate::model::{validate_gain_value, validate_pan_value, validate_param_value};
use crate::{
    Error, InvariantViolation, LaneId, Project, Result, Target, Tick, MAX_LANES,
    MAX_POINTS_PER_LANE, MAX_POINTS_PER_PROJECT, MAX_TIME,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Linear,
    Hold,
}

impl Shape {
    pub(crate) fn code(self) -> u8 {
        match self {
            Self::Linear => 0,
            Self::Hold => 1,
        }
    }

    pub(crate) fn from_code(code: u8) -> Result<Self> {
        match code {
            0 => Ok(Self::Linear),
            1 => Ok(Self::Hold),
            _ => Err(Error::InvariantViolation(InvariantViolation::LaneShape)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LanePoint {
    pub tick: Tick,
    pub value: f64,
    pub shape: Shape,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Lane {
    pub id: LaneId,
    pub target: Target,
    pub(crate) points: Vec<LanePoint>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DanglingLane {
    pub lane: LaneId,
    pub target: Target,
}

impl Lane {
    /// Points in strictly ascending tick order.
    pub fn points(&self) -> &[LanePoint] {
        &self.points
    }

    /// Reference evaluation: linear or hold after a point, the end values outside the points, none when empty.
    pub fn value_at(&self, tick: Tick) -> Option<f64> {
        let next = self.points.partition_point(|point| point.tick <= tick);
        let Some(left) = next.checked_sub(1).and_then(|index| self.points.get(index)) else {
            return self.points.first().map(|point| point.value);
        };
        let Some(right) = self.points.get(next) else {
            return Some(left.value);
        };
        Some(match left.shape {
            Shape::Hold => left.value,
            Shape::Linear => {
                let fraction = (tick.0 - left.tick.0) as f64 / (right.tick.0 - left.tick.0) as f64;
                let value = left.value + (right.value - left.value) * fraction;
                value.clamp(left.value.min(right.value), left.value.max(right.value))
            }
        })
    }
}

pub(crate) fn normalized_value(target: &Target, value: f64) -> Result<f64> {
    match target {
        Target::Param(_) => validate_param_value(value),
        Target::Gain(_) => validate_gain_value(value),
        Target::Pan(_) => validate_pan_value(value),
    }
}

fn value_error(target: &Target) -> Error {
    Error::InvariantViolation(match target {
        Target::Param(_) => InvariantViolation::ParamValue,
        Target::Gain(_) => InvariantViolation::MixGain,
        Target::Pan(_) => InvariantViolation::MixPan,
    })
}

pub(crate) fn normalize_points(
    target: &Target,
    mut points: Vec<LanePoint>,
) -> Result<Vec<LanePoint>> {
    for point in &mut points {
        point.value = normalized_value(target, point.value)?;
    }
    Ok(points)
}

pub(crate) fn check_points(target: &Target, points: &[LanePoint]) -> Result<()> {
    let mut previous: Option<Tick> = None;
    for point in points {
        if !(0..=MAX_TIME).contains(&point.tick.0) {
            return Err(Error::InvariantViolation(InvariantViolation::LaneTick));
        }
        if normalized_value(target, point.value)?.to_bits() != point.value.to_bits() {
            return Err(value_error(target));
        }
        if previous.is_some_and(|tick| tick >= point.tick) {
            return Err(Error::InvariantViolation(InvariantViolation::LaneOrder));
        }
        previous = Some(point.tick);
    }
    Ok(())
}

pub(crate) fn check_lane_counts(lanes: usize, per_lane: usize, project: usize) -> Result<()> {
    if lanes > MAX_LANES {
        return Err(Error::LimitExceeded("lanes"));
    }
    if per_lane > MAX_POINTS_PER_LANE {
        return Err(Error::LimitExceeded("points per lane"));
    }
    if project > MAX_POINTS_PER_PROJECT {
        return Err(Error::LimitExceeded("points per project"));
    }
    Ok(())
}

impl Project {
    pub fn lanes(&self) -> &BTreeMap<LaneId, Lane> {
        &self.lanes
    }

    pub fn lane(&self, id: LaneId) -> Option<&Lane> {
        self.lanes.get(&id)
    }

    /// Lanes naming exactly this target in id order.
    pub fn lanes_of_target<'a>(
        &'a self,
        target: &'a Target,
    ) -> impl Iterator<Item = &'a Lane> + 'a {
        self.lanes
            .values()
            .filter(move |lane| lane.target == *target)
    }

    /// The lane target with an exposed key resolved to its leaf now; none when the lane is missing or dangling.
    pub fn lane_leaf(&self, id: LaneId) -> Option<Target> {
        self.leaf_of(self.lanes.get(&id)?)
    }

    pub fn dangling_lanes(&self) -> Vec<DanglingLane> {
        self.lanes
            .values()
            .filter(|lane| self.leaf_of(lane).is_none())
            .map(|lane| DanglingLane {
                lane: lane.id,
                target: lane.target.clone(),
            })
            .collect()
    }

    fn leaf_of(&self, lane: &Lane) -> Option<Target> {
        match &lane.target {
            Target::Param(addr) => self.resolve(addr).map(Target::Param),
            Target::Gain(track) | Target::Pan(track) => {
                self.index.contains_key(track).then(|| lane.target.clone())
            }
        }
    }

    pub(crate) fn lane_point_count(&self) -> usize {
        self.lanes.values().map(|lane| lane.points.len()).sum()
    }
}

pub(crate) fn check_project_lane_counts(project: &Project) -> Result<()> {
    let widest = project
        .lanes
        .values()
        .map(|lane| lane.points.len())
        .max()
        .unwrap_or(0);
    check_lane_counts(project.lanes.len(), widest, project.lane_point_count())
}

pub(crate) fn validate_lanes(project: &Project) -> Result<()> {
    for lane in project.lanes.values() {
        check_points(&lane.target, &lane.points)?;
    }
    Ok(())
}
