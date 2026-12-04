use crate::legacy_domain::views::{DragPhase, LoopGrab};
use purloom_core::{Command, History, LoopRange, Project, Tick, MAX_TIME};

use super::geometry::{snapped, step_at, whole};
use super::{Applied, Editor, Scene, ViewContext};

#[derive(Clone, Copy)]
pub(super) struct Pull {
    pub(super) grab: LoopGrab,
    pub(super) from: f64,
    pub(super) to: f64,
    pub(super) invert: bool,
}

pub(super) struct LoopDrag {
    grab: LoopGrab,
    preview: Option<(i64, i64)>,
}

impl LoopDrag {
    #[allow(dead_code)]
    pub(super) fn preview(&self) -> Option<(i64, i64)> {
        self.preview
    }
}

fn candidate(scene: &Scene, pull: Pull) -> Option<(i64, i64)> {
    let current = scene.project.loop_range();
    let current = current.map(|range| (range.start.0, range.end.0));
    let at = |tick: f64| snapped(scene, whole(tick), pull.invert, &|_| false).clamp(0, MAX_TIME);
    let pointer = at(pull.to);
    let (start, end) = match pull.grab {
        LoopGrab::New => {
            let press = at(pull.from);
            let (low, high) = (press.min(pointer), press.max(pointer));
            let step = step_at(scene, low).max(1);
            let high = high.max(low.saturating_add(step));
            if high > MAX_TIME {
                (MAX_TIME - step, MAX_TIME)
            } else {
                (low, high)
            }
        }
        LoopGrab::Move => {
            let (start, end) = current?;
            let travel = whole(pull.to) - whole(pull.from);
            let wanted = snapped(scene, start.saturating_add(travel), pull.invert, &|_| false);
            let first = wanted.clamp(0, MAX_TIME - (end - start));
            (first, first + (end - start))
        }
        LoopGrab::Start => {
            let (_, end) = current?;
            let step = step_at(scene, end).max(1);
            (pointer.min(end.saturating_sub(step)).max(0), end)
        }
        LoopGrab::End => {
            let (start, _) = current?;
            let step = step_at(scene, start).max(1);
            let end = pointer.max(start.saturating_add(step)).min(MAX_TIME);
            (start, end)
        }
    };
    (0 <= start && start < end && end <= MAX_TIME).then_some((start, end))
}

impl Editor {
    pub(super) fn loop_gesture(
        &mut self,
        project: &mut Project,
        history: &mut History,
        ctx: &ViewContext,
        (pull, phase): (Pull, DragPhase),
    ) -> Applied {
        let scene = Scene {
            project,
            ctx,
            snap: self.snap,
        };
        let range = candidate(&scene, pull);
        let current = project.loop_range();
        let open = |drag: &&mut LoopDrag| drag.grab == pull.grab;
        match phase {
            DragPhase::Begin => {
                let usable = pull.grab == LoopGrab::New || current.is_some();
                self.looping = usable.then_some(LoopDrag {
                    grab: pull.grab,
                    preview: range,
                });
            }
            DragPhase::Update => {
                if let Some(drag) = self.looping.as_mut().filter(open) {
                    drag.preview = range;
                }
            }
            DragPhase::Cancel => {
                if self.looping.as_mut().filter(open).is_some() {
                    self.looping = None;
                }
            }
            DragPhase::End => {
                if self.looping.as_mut().filter(open).is_none() {
                    return Applied::default();
                }
                self.looping = None;
                let range = range.map(|(start, end)| LoopRange {
                    start: Tick(start),
                    end: Tick(end),
                });
                if let Some(range) = range.filter(|range| Some(*range) != current) {
                    let command = Command::SetLoopRange(Some(range));
                    return self.run(project, history, vec![command]);
                }
            }
        }
        Applied::default()
    }
}
