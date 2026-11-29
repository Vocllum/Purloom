use purloom_core::{
    Command, Lane, LaneId, LanePoint, Project, Shape, Target, Tick, TrackId, MAX_TIME,
};
use purloom_ui::timeline::{fit_scale, snap, GridMode, SnapSettings, Viewport, MAX_SCALE};
use purloom_ui::views::{gain_text, pan_text, AutomationAction, DragPhase, PointView, TargetView};

use super::devices::value_text;
use crate::editor::Applied;
use crate::lifecycle::Generation;
use crate::studio::{AutomationTarget, Studio};

const MIN_CONTENT: f64 = 15_360.0;
const TAIL: f64 = 7_680.0;
const MAX_GAIN: f64 = 4.0;

pub(super) struct Env {
    pub snap: SnapSettings,
    pub grid: GridMode,
    pub width: f64,
    pub content: f64,
}

pub(super) struct Drag {
    lane: LaneId,
    pub(super) origin: i64,
    index: usize,
    generation: Generation,
    tick: i64,
    unit: f32,
}

pub(super) struct Automation {
    target: Option<Target>,
    pub(super) point: Option<i64>,
    pub(super) viewport: Viewport,
    fitted: bool,
    pub(super) drag: Option<Drag>,
}

pub(super) struct Shown {
    pub(super) targets: Vec<TargetView>,
    pub(super) points: Vec<PointView>,
    pub(super) lane: bool,
    pub(super) base_unit: f32,
    pub(super) base_text: String,
    pub(super) top: String,
    pub(super) bottom: String,
}

fn to_unit(target: &Target, value: f64) -> f32 {
    let unit = match target {
        Target::Param(_) => value,
        Target::Gain(_) => value / MAX_GAIN,
        Target::Pan(_) => (value + 1.0) / 2.0,
    };
    if unit.is_nan() {
        0.0
    } else {
        unit.clamp(0.0, 1.0) as f32
    }
}

fn from_unit(target: &Target, unit: f32) -> f64 {
    let unit = f64::from(unit).clamp(0.0, 1.0);
    match target {
        Target::Param(_) => unit,
        Target::Gain(_) => unit * MAX_GAIN,
        Target::Pan(_) => unit * 2.0 - 1.0,
    }
}

fn text(studio: &Studio, target: &Target, value: f64) -> String {
    match target {
        Target::Param(addr) => value_text(studio, addr, value),
        Target::Gain(_) => gain_text(value as f32),
        Target::Pan(_) => pan_text(value as f32),
    }
}

impl Automation {
    pub(super) fn new() -> Self {
        Self {
            target: None,
            point: None,
            viewport: Viewport {
                left: 0.0,
                scale: MAX_SCALE,
            },
            fitted: false,
            drag: None,
        }
    }

    pub(super) fn reset(&mut self) {
        *self = Self::new();
    }

    pub(super) fn release(&mut self) {
        self.drag = None;
    }

    pub(super) fn holding(&self) -> bool {
        self.drag.is_some()
    }

    pub(super) fn far_tick(studio: &Studio, track: Option<TrackId>) -> i64 {
        let Some(track) = track else {
            return 0;
        };
        studio
            .automation_targets(track)
            .iter()
            .flat_map(|entry| entry.lanes.iter())
            .filter_map(|id| studio.project().lane(*id))
            .filter_map(|lane| lane.points().last().map(|point| point.tick.0))
            .max()
            .unwrap_or(0)
    }

    pub(super) fn content(project: &Project, far: i64) -> f64 {
        let end = super::view::content_of(project);
        end.max(MIN_CONTENT).max(far as f64) + TAIL
    }

    pub(super) fn sync(&mut self, studio: &Studio, track: Option<TrackId>) {
        let Some(drag) = &self.drag else {
            return;
        };
        let targets = track.map_or_else(Vec::new, |id| studio.automation_targets(id));
        let lane = self
            .current(&targets)
            .and_then(|chosen| chosen.lanes.first().copied());
        let same_point = lane
            .and_then(|id| studio.project().lane(id))
            .and_then(|found| found.points().get(drag.index))
            .is_some_and(|point| point.tick.0 == drag.origin);
        if lane != Some(drag.lane) || studio.generation() != drag.generation || !same_point {
            self.drag = None;
        }
    }

    pub(super) fn fit(&mut self, content: f64, width: f64) {
        if self.fitted || width <= 0.0 {
            return;
        }
        self.viewport = Viewport {
            left: 0.0,
            scale: fit_scale(content, width),
        };
        self.fitted = true;
    }

    pub(super) fn active_target(&self, studio: &Studio, track: TrackId) -> Option<Target> {
        let targets = studio.automation_targets(track);
        self.current(&targets).map(|entry| entry.target.clone())
    }

    fn current<'a>(&self, targets: &'a [AutomationTarget]) -> Option<&'a AutomationTarget> {
        let chosen = self
            .target
            .as_ref()
            .and_then(|wanted| targets.iter().find(|found| &found.target == wanted));
        chosen.or_else(|| targets.first())
    }

    fn lane<'a>(project: &'a Project, target: &AutomationTarget) -> Option<&'a Lane> {
        let id = *target.lanes.first()?;
        project.lane(id)
    }

    pub(super) fn shown(&self, studio: &Studio, track: Option<TrackId>) -> Shown {
        let targets = track.map_or_else(Vec::new, |id| studio.automation_targets(id));
        let current = self.current(&targets);
        let list = targets
            .iter()
            .map(|entry| TargetView {
                name: entry.name.clone(),
                automated: !entry.lanes.is_empty(),
                selected: current.is_some_and(|chosen| chosen.target == entry.target),
            })
            .collect();
        let Some(chosen) = current else {
            return Shown {
                targets: list,
                points: Vec::new(),
                lane: false,
                base_unit: 0.0,
                base_text: String::new(),
                top: String::new(),
                bottom: String::new(),
            };
        };
        let target = &chosen.target;
        let mut points: Vec<PointView> = Self::lane(studio.project(), chosen)
            .map(|lane| {
                lane.points()
                    .iter()
                    .map(|point| PointView {
                        tick: point.tick.0,
                        unit: to_unit(target, point.value),
                        hold: point.shape == Shape::Hold,
                        selected: self.point == Some(point.tick.0),
                        text: text(studio, target, point.value),
                    })
                    .collect()
            })
            .unwrap_or_default();
        if let Some(drag) = &self.drag {
            let live =
                chosen.lanes.first() == Some(&drag.lane) && drag.generation == studio.generation();
            if let Some(point) = points
                .get_mut(drag.index)
                .filter(|point| live && point.tick == drag.origin)
            {
                point.tick = drag.tick;
                point.unit = drag.unit;
                point.text = text(studio, target, from_unit(target, drag.unit));
            }
        }
        Shown {
            targets: list,
            points,
            lane: true,
            base_unit: to_unit(target, chosen.base),
            base_text: format!("{}: {}", chosen.name, text(studio, target, chosen.base)),
            top: text(studio, target, from_unit(target, 1.0)),
            bottom: text(studio, target, from_unit(target, 0.0)),
        }
    }

    fn step(&self, project: &Project, env: &Env, at: i64) -> i64 {
        let meter = project.meter_map().meter_at(Tick(at.clamp(0, MAX_TIME)));
        env.grid
            .effective(meter.beat().0, meter.bar().0, self.viewport.scale)
    }

    pub(super) fn act(
        &mut self,
        studio: &mut Studio,
        track: Option<TrackId>,
        action: AutomationAction,
        env: &Env,
    ) -> Applied {
        let Some(track) = track else {
            return Applied::default();
        };
        let targets = studio.automation_targets(track);
        match action {
            AutomationAction::Target(index) => {
                self.target = targets.get(index).map(|entry| entry.target.clone());
                self.point = None;
                self.drag = None;
                return Applied::default();
            }
            AutomationAction::Zoom { anchor_px, factor } => {
                self.viewport =
                    self.viewport
                        .zoom_at(f64::from(anchor_px), factor, env.content, env.width);
                return Applied::default();
            }
            AutomationAction::ScrollTimeline { left_ticks } => {
                self.viewport = Viewport {
                    left: left_ticks,
                    scale: self.viewport.scale,
                }
                .clamped(env.content, env.width);
                return Applied::default();
            }
            _ => {}
        }
        let Some(chosen) = self.current(&targets).cloned() else {
            return Applied::default();
        };
        let target = chosen.target.clone();
        let points: Vec<LanePoint> = Self::lane(studio.project(), &chosen)
            .map(|lane| lane.points().to_vec())
            .unwrap_or_default();
        match action {
            AutomationAction::Select(index) => {
                self.point = index
                    .and_then(|index| points.get(index))
                    .map(|point| point.tick.0);
                Applied::default()
            }
            AutomationAction::Add { tick, unit } => {
                let at = self
                    .snapped(studio.project(), env, tick, false)
                    .clamp(0, MAX_TIME);
                let point = LanePoint {
                    tick: Tick(at),
                    value: from_unit(&target, unit),
                    shape: Shape::Linear,
                };
                let applied = studio.set_automation_point(target.clone(), point);
                if applied.changed {
                    self.point = Some(at);
                }
                applied
            }
            AutomationAction::Move {
                point,
                origin,
                phase,
                tick,
                unit,
            } => self.drag_point(
                studio,
                (&chosen, &points),
                (point, origin, phase, tick, unit),
                env,
            ),
            AutomationAction::Remove { point, origin } => {
                let id = chosen.lanes.first().copied();
                let found = points.get(point).filter(|found| found.tick.0 == origin);
                let (Some(id), Some(found)) = (id, found) else {
                    return Applied::default();
                };
                self.point = None;
                studio.remove_automation_point(id, found.tick)
            }
            AutomationAction::ToggleHold { point, origin } => {
                let id = chosen.lanes.first().copied();
                let found = points
                    .get(point)
                    .filter(|found| found.tick.0 == origin && self.point == Some(origin))
                    .filter(|_| point + 1 < points.len());
                let (Some(id), Some(found)) = (id, found) else {
                    return Applied::default();
                };
                let shape = match found.shape {
                    Shape::Linear => Shape::Hold,
                    Shape::Hold => Shape::Linear,
                };
                studio.commit(Command::EditLane {
                    id,
                    remove: point..point + 1,
                    insert: vec![LanePoint { shape, ..*found }],
                })
            }
            AutomationAction::Clear => {
                let Some(id) = chosen.lanes.first().copied() else {
                    return Applied::default();
                };
                self.point = None;
                studio.commit(Command::RemoveLane { id })
            }
            AutomationAction::Target(_)
            | AutomationAction::Zoom { .. }
            | AutomationAction::ScrollTimeline { .. } => Applied::default(),
        }
    }

    fn snapped(&self, project: &Project, env: &Env, tick: f64, invert: bool) -> i64 {
        let raw = if tick.is_nan() {
            0
        } else {
            tick.round().clamp(0.0, MAX_TIME as f64) as i64
        };
        let step = self.step(project, env, raw);
        snap(raw, step, &[], env.snap, invert)
    }

    fn drag_point(
        &mut self,
        studio: &mut Studio,
        (chosen, points): (&AutomationTarget, &[LanePoint]),
        (index, origin, phase, tick, unit): (usize, i64, DragPhase, f64, f32),
        env: &Env,
    ) -> Applied {
        let lane = chosen.lanes.first().copied();
        let live = points.get(index).filter(|point| point.tick.0 == origin);
        let (Some(lane), Some(old)) = (lane, live) else {
            self.drag = None;
            return Applied::default();
        };
        let generation = studio.generation();
        let held = self.drag.as_ref().is_some_and(|drag| {
            drag.lane == lane
                && drag.origin == origin
                && drag.index == index
                && drag.generation == generation
        });
        if phase != DragPhase::Begin && !held {
            self.drag = None;
            return Applied::default();
        }
        let low = index
            .checked_sub(1)
            .map_or(0, |prev| points[prev].tick.0 + 1);
        let high = points
            .get(index + 1)
            .map_or(MAX_TIME, |next| next.tick.0 - 1);
        let at = self
            .snapped(studio.project(), env, tick, false)
            .clamp(low, high.max(low));
        match phase {
            DragPhase::Begin | DragPhase::Update => {
                self.point = Some(origin);
                self.drag = Some(Drag {
                    lane,
                    origin,
                    index,
                    generation,
                    tick: at,
                    unit,
                });
                Applied::default()
            }
            DragPhase::Cancel => {
                self.drag = None;
                Applied::default()
            }
            DragPhase::End => {
                self.drag = None;
                let moved = LanePoint {
                    tick: Tick(at),
                    value: from_unit(&chosen.target, unit),
                    shape: old.shape,
                };
                if moved.tick == old.tick && moved.value == old.value {
                    return Applied::default();
                }
                self.point = Some(at);
                studio.commit(Command::EditLane {
                    id: lane,
                    remove: index..index + 1,
                    insert: vec![moved],
                })
            }
        }
    }

    pub(super) fn key_delete(
        &mut self,
        studio: &mut Studio,
        track: Option<TrackId>,
    ) -> Option<Applied> {
        let tick = self.point?;
        let track = track?;
        let targets = studio.automation_targets(track);
        let chosen = self.current(&targets)?.clone();
        let found = Self::lane(studio.project(), &chosen)?
            .points()
            .iter()
            .find(|point| point.tick.0 == tick)?
            .tick;
        let id = chosen.lanes.first().copied()?;
        self.point = None;
        Some(studio.remove_automation_point(id, found))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use purloom_ui::timeline::{GridMode, SnapSettings};

    use super::*;
    use crate::studio::Services;

    const ENV: Env = Env {
        snap: SnapSettings {
            enabled: false,
            to_edges: false,
        },
        grid: GridMode::DEFAULT,
        width: 800.0,
        content: 20_000.0,
    };

    fn song(ticks: &[i64]) -> (Studio, Automation, TrackId, LaneId) {
        let services = Services::headless();
        let project = Project::new();
        let mut studio =
            Studio::from_project(project, BTreeMap::new(), PathBuf::from("hold"), services);
        let add = Command::AddTrack {
            name: "Track".to_owned(),
        };
        let track = TrackId(studio.commit(add).changes.created[0]);
        let points = ticks
            .iter()
            .map(|tick| LanePoint {
                tick: Tick(*tick),
                value: 1.0,
                shape: Shape::Linear,
            })
            .collect();
        let target = Target::Gain(track);
        assert!(studio.commit(Command::AddLane { target, points }).changed);
        let lane = *studio.project().lanes().keys().next().expect("a lane");
        let mut automation = Automation::new();
        let row = studio
            .automation_targets(track)
            .iter()
            .position(|entry| entry.target == Target::Gain(track))
            .expect("a volume row");
        automation.act(
            &mut studio,
            Some(track),
            AutomationAction::Target(row),
            &ENV,
        );
        (studio, automation, track, lane)
    }

    fn shapes(studio: &Studio, lane: LaneId) -> Vec<Shape> {
        let found = studio.project().lane(lane).expect("the lane");
        found.points().iter().map(|point| point.shape).collect()
    }

    fn toggle(
        (studio, automation, track): (&mut Studio, &mut Automation, TrackId),
        point: usize,
        origin: i64,
    ) -> Applied {
        let action = AutomationAction::ToggleHold { point, origin };
        automation.act(studio, Some(track), action, &ENV)
    }

    #[test]
    fn toggling_the_selected_point_flips_its_shape_both_ways_and_keeps_it_selected() {
        let (mut studio, mut automation, track, lane) = song(&[100, 200, 300]);
        automation.point = Some(200);
        let applied = toggle((&mut studio, &mut automation, track), 1, 200);
        assert!(applied.changed, "{applied:?}");
        assert_eq!(
            shapes(&studio, lane),
            [Shape::Linear, Shape::Hold, Shape::Linear]
        );
        assert_eq!(automation.point, Some(200));
        assert!(toggle((&mut studio, &mut automation, track), 1, 200).changed);
        assert_eq!(shapes(&studio, lane), [Shape::Linear; 3]);
    }

    #[test]
    fn an_index_that_names_another_point_or_none_turns_nothing() {
        let (mut studio, mut automation, track, lane) = song(&[100, 200, 300]);
        automation.point = Some(200);
        let steps = studio.history().undo_len();
        for (point, origin) in [
            (2, 200),
            (0, 200),
            (1, 300),
            (3, 200),
            (usize::MAX - 1, 200),
        ] {
            let applied = toggle((&mut studio, &mut automation, track), point, origin);
            assert_eq!(applied, Applied::default(), "{point} {origin}");
        }
        assert_eq!(shapes(&studio, lane), [Shape::Linear; 3]);
        assert_eq!(studio.history().undo_len(), steps);
    }

    #[test]
    fn toggling_the_last_point_turns_nothing_because_no_segment_follows_it() {
        let (mut studio, mut automation, track, lane) = song(&[100, 200, 300]);
        automation.point = Some(300);
        let steps = studio.history().undo_len();
        let applied = toggle((&mut studio, &mut automation, track), 2, 300);
        assert_eq!(applied, Applied::default());
        assert_eq!(shapes(&studio, lane), [Shape::Linear; 3]);
        assert_eq!(studio.history().undo_len(), steps);
    }

    #[test]
    fn a_last_point_that_is_already_a_step_is_left_alone() {
        let (mut studio, mut automation, track, lane) = song(&[100, 200, 300]);
        let last = LanePoint {
            tick: Tick(300),
            value: 1.0,
            shape: Shape::Hold,
        };
        let edit = Command::EditLane {
            id: lane,
            remove: 2..3,
            insert: vec![last],
        };
        assert!(studio.commit(edit).changed);
        automation.point = Some(300);
        let steps = studio.history().undo_len();
        let applied = toggle((&mut studio, &mut automation, track), 2, 300);
        assert_eq!(applied, Applied::default());
        assert_eq!(
            shapes(&studio, lane),
            [Shape::Linear, Shape::Linear, Shape::Hold]
        );
        assert_eq!(studio.history().undo_len(), steps);
    }

    #[test]
    fn the_first_of_two_points_turns_because_a_segment_follows_it() {
        let (mut studio, mut automation, track, lane) = song(&[100, 200]);
        automation.point = Some(100);
        let steps = studio.history().undo_len();
        let applied = toggle((&mut studio, &mut automation, track), 0, 100);
        assert!(applied.changed, "{applied:?}");
        assert_eq!(shapes(&studio, lane), [Shape::Hold, Shape::Linear]);
        assert_eq!(studio.history().undo_len(), steps + 1);
    }

    #[test]
    fn a_point_that_is_not_the_selected_one_turns_nothing() {
        let (mut studio, mut automation, track, lane) = song(&[100, 200, 300]);
        for selected in [None, Some(100), Some(300)] {
            automation.point = selected;
            let applied = toggle((&mut studio, &mut automation, track), 1, 200);
            assert_eq!(applied, Applied::default(), "{selected:?}");
        }
        assert_eq!(shapes(&studio, lane), [Shape::Linear; 3]);
    }
}
