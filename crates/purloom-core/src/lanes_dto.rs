use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::dto::{items, retain_keys};
use crate::lanes::{check_lane_counts, Lane, LanePoint, Shape};
use crate::{Addr, DeviceId, LaneId, ParamKey, Project, Result, Target, Tick, TrackId};

pub(crate) const LANE_KEYS: [&str; 3] = ["id", "target", "points"];
pub(crate) const TARGET_KEYS: [&str; 3] = ["param", "gain", "pan"];
pub(crate) const PARAM_TARGET_KEYS: [&str; 2] = ["device", "key"];
pub(crate) const POINT_COLUMNS: usize = 3;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LaneDto {
    id: u64,
    target: TargetDto,
    points: Vec<PointRow>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum TargetDto {
    Param(ParamTargetDto),
    Gain(u64),
    Pan(u64),
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ParamTargetDto {
    device: u64,
    key: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct PointRow(i64, f64, u8);

pub(crate) fn target_dto(target: &Target) -> TargetDto {
    match target {
        Target::Param(addr) => TargetDto::Param(ParamTargetDto {
            device: addr.device.0,
            key: addr.key.as_str().to_owned(),
        }),
        Target::Gain(track) => TargetDto::Gain(track.0),
        Target::Pan(track) => TargetDto::Pan(track.0),
    }
}

pub(crate) fn lane_dtos(project: &Project) -> Vec<LaneDto> {
    project
        .lanes
        .values()
        .map(|lane| LaneDto {
            id: lane.id.0,
            target: target_dto(&lane.target),
            points: lane
                .points
                .iter()
                .map(|point| PointRow(point.tick.0, point.value, point.shape.code()))
                .collect(),
        })
        .collect()
}

pub(crate) fn check_lane_dto_counts(dtos: &[LaneDto]) -> Result<()> {
    let widest = dtos.iter().map(|lane| lane.points.len()).max().unwrap_or(0);
    let total = dtos.iter().map(|lane| lane.points.len()).sum();
    check_lane_counts(dtos.len(), widest, total)
}

pub(crate) fn lane_ids(dtos: &[LaneDto]) -> impl Iterator<Item = u64> + '_ {
    dtos.iter().map(|lane| lane.id)
}

pub(crate) fn build_target(dto: TargetDto) -> Result<Target> {
    Ok(match dto {
        TargetDto::Param(param) => Target::Param(Addr {
            device: DeviceId(param.device),
            key: ParamKey::new(param.key)?,
        }),
        TargetDto::Gain(track) => Target::Gain(TrackId(track)),
        TargetDto::Pan(track) => Target::Pan(TrackId(track)),
    })
}

pub(crate) fn build_lanes(dtos: Vec<LaneDto>) -> Result<BTreeMap<LaneId, Lane>> {
    let mut lanes = BTreeMap::new();
    for dto in dtos {
        let points = dto
            .points
            .into_iter()
            .map(|PointRow(tick, value, shape)| {
                Ok(LanePoint {
                    tick: Tick(tick),
                    value,
                    shape: Shape::from_code(shape)?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let lane = Lane {
            id: LaneId(dto.id),
            target: build_target(dto.target)?,
            points,
        };
        lanes.insert(lane.id, lane);
    }
    Ok(lanes)
}

pub(crate) fn prune_lanes(value: Option<&mut Value>) {
    for lane in items(value) {
        let Some(map) = retain_keys(lane, &LANE_KEYS) else {
            continue;
        };
        if let Some(target) = map
            .get_mut("target")
            .and_then(|target| retain_keys(target, &TARGET_KEYS))
        {
            if let Some(param) = target.get_mut("param") {
                retain_keys(param, &PARAM_TARGET_KEYS);
            }
        }
        for row in items(map.get_mut("points")) {
            if let Some(columns) = row.as_array_mut() {
                columns.truncate(POINT_COLUMNS);
            }
        }
    }
}
