use std::collections::BTreeMap;

use purloom_core::{Lane, Project, RateMap, SegmentCurve, Shape, Target, TrackId};

use super::{Diagnostic, DiagnosticKind, Subject};
use crate::graph::{LaneTable, LiveHandle, PlanCurve, PlanPoint};

#[derive(Debug, Default)]
pub struct LanePlan {
    pub params: Vec<(u32, LaneTable)>,
    pub bus: [Option<LaneTable>; 2],
    pub diagnostics: Vec<Diagnostic>,
}

pub(super) type Owned<'a> = (&'a Lane, Target);

pub(super) fn by_owner(project: &Project) -> BTreeMap<TrackId, Vec<Owned<'_>>> {
    let mut owned: BTreeMap<TrackId, Vec<Owned<'_>>> = BTreeMap::new();
    for (&id, lane) in project.lanes() {
        let Some(leaf) = project.lane_leaf(id) else {
            continue;
        };
        let owner = match &leaf {
            Target::Param(addr) => project.owner_track(addr.device),
            Target::Gain(owner) | Target::Pan(owner) => Some(*owner),
        };
        if let Some(owner) = owner {
            owned.entry(owner).or_default().push((lane, leaf));
        }
    }
    owned
}

pub fn compile_lanes(
    project: &Project,
    rates: &RateMap,
    track: TrackId,
    live: &LiveHandle,
) -> LanePlan {
    let mut owned = by_owner(project);
    let lanes = owned.remove(&track).unwrap_or_default();
    compile_owned(project, rates, track, &lanes, live)
}

pub(super) fn compile_owned(
    project: &Project,
    rates: &RateMap,
    track: TrackId,
    lanes: &[Owned<'_>],
    live: &LiveHandle,
) -> LanePlan {
    let mut params: BTreeMap<u32, LaneTable> = BTreeMap::new();
    let mut plan = LanePlan::default();
    for &(lane, ref leaf) in lanes {
        match leaf {
            Target::Param(addr) => {
                let subject = Subject::Device(addr.device);
                let kind = match live.map.slot(addr.device.0, addr.key.as_str()) {
                    None => DiagnosticKind::LaneNotLive,
                    Some(slot) if params.contains_key(&slot) => DiagnosticKind::LaneConflict,
                    Some(slot) => {
                        params.insert(slot, table(project, lane, rates));
                        continue;
                    }
                };
                plan.diagnostics.push(Diagnostic::new(subject, kind));
            }
            Target::Gain(_) | Target::Pan(_) => {
                let at = usize::from(matches!(lane.target, Target::Pan(_)));
                if plan.bus[at].is_some() {
                    let conflict =
                        Diagnostic::new(Subject::Track(track), DiagnosticKind::LaneConflict);
                    plan.diagnostics.push(conflict);
                } else {
                    plan.bus[at] = Some(table(project, lane, rates));
                }
            }
        }
    }
    plan.params = params.into_iter().collect();
    plan
}

fn plan_curve(curve: SegmentCurve) -> PlanCurve {
    match curve {
        SegmentCurve::Linear => PlanCurve::Linear,
        SegmentCurve::Hold => PlanCurve::Hold,
        SegmentCurve::Curve { tension } => PlanCurve::Curve { tension },
        SegmentCurve::SCurve { tension } => PlanCurve::SCurve { tension },
    }
}

fn table(project: &Project, lane: &Lane, rates: &RateMap) -> LaneTable {
    let points = lane.points().iter().map(|point| {
        let curve = project
            .segment_curve(&lane.target, point.tick)
            .unwrap_or(match point.shape {
                Shape::Linear => SegmentCurve::Linear,
                Shape::Hold => SegmentCurve::Hold,
            });
        PlanPoint {
            frame: rates.frame_at(point.tick),
            value: point.value as f32,
            hold: curve == SegmentCurve::Hold || point.shape == Shape::Hold,
            curve: plan_curve(curve),
        }
    });
    LaneTable {
        points: points.collect(),
    }
}
