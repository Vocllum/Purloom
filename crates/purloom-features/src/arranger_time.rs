use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui_core::{CanvasViewport, PPQ};
use purloom_widgets::PaintCtx;

use crate::snapshot::StudioViewModel;

#[derive(Clone, Copy, Debug)]
pub(crate) struct SelectedTime {
    pub track: u64,
    pub start: f64,
    pub end: f64,
}

impl SelectedTime {
    pub fn in_arrangement(vm: &StudioViewModel, range: Option<(u64, f64, f64)>) -> Option<Self> {
        let (track, a, b) = range?;
        if vm.view_mode != crate::ViewMode::Arrange
            || !a.is_finite()
            || !b.is_finite()
            || (a - b).abs() <= 1.
        {
            return None;
        }
        Some(Self {
            track,
            start: a.min(b),
            end: a.max(b),
        })
    }

    pub fn clips(self, vm: &StudioViewModel) -> impl Iterator<Item = &crate::snapshot::ClipVm> {
        vm.clips
            .iter()
            .filter(move |clip| clip.overlaps(self.track, self.start, self.end))
    }

    pub fn highlight(self, layout: &super::ArrangerLayout) -> Option<Rect> {
        let lane = layout
            .rows
            .iter()
            .find(|row| !row.is_auto_lane && row.track_id == self.track)?
            .lane
            .intersect(layout.timeline_rect);
        if lane.is_empty() {
            return None;
        }
        let x = layout
            .viewport
            .tick_to_x(self.start)
            .clamp(lane.x, lane.right());
        let end = layout
            .viewport
            .tick_to_x(self.end)
            .clamp(lane.x, lane.right());
        (end > x).then(|| {
            Rect::new(
                x.min(lane.right() - 1.),
                lane.y,
                (end - x).max(1.),
                lane.height,
            )
            .intersect(lane)
        })
    }
}

const MIN_MARK_PITCH: f32 = 6.0;
const MIN_MEASURE_PITCH: f32 = 4.0;

#[derive(Clone, Debug)]
pub(crate) struct BarGuide {
    pub index: u64,
    pub signature: (u8, u8),
    pub tick: f64,
    pub x: f32,
    pub right: f32,
    step: f32,
    beat: f32,
}

impl BarGuide {
    pub fn pitch(&self) -> f32 {
        self.right - self.x
    }
    pub fn strong(&self) -> bool {
        self.index % 4 == 0
    }

    pub fn pulses(&self, bounds: Rect) -> impl Iterator<Item = (f32, bool)> + '_ {
        let from = ((bounds.x - self.x) / self.step).ceil().max(1.0) as u32;
        let until = ((bounds.right().min(self.right) - self.x) / self.step)
            .ceil()
            .max(0.0) as u32;
        (from..until).filter_map(move |i| {
            let dx = i as f32 * self.step;
            let x = self.x + dx;
            let ratio = dx / self.beat;
            (x >= bounds.x && x < bounds.right() && self.right - x >= MIN_MARK_PITCH - 0.01)
                .then_some((x, (ratio - ratio.round()).abs() < 1e-4))
        })
    }
}

pub(super) fn metric_guides(vm: &StudioViewModel, vp: CanvasViewport) -> Vec<BarGuide> {
    guides_for_grid(vm, vp, &vm.grid_label)
}

pub(crate) fn guides_for_grid(
    vm: &StudioViewModel,
    vp: CanvasViewport,
    grid: &str,
) -> Vec<BarGuide> {
    let mut guides = Vec::with_capacity(vm.visible_bars.min(128) as usize + 2);
    let mut tick = vp.origin_tick.max(0.0);
    let end = vp.x_to_tick(vp.bounds.right());
    let px = vp.px_per_tick as f32;
    if !px.is_finite() || px <= 0.0 {
        return guides;
    }
    let grid = grid.trim();
    let adaptive = grid == "自适应" || grid.eq_ignore_ascii_case("adaptive");
    let single = crate::piano_roll::is_bar_snap(grid);
    let chosen =
        crate::piano_roll::snap_label_to_beats(grid, 4.0, PPQ as f32 * px) * PPQ as f32 * px;
    let min_ticks = f64::from(MIN_MEASURE_PITCH / px);
    while tick < end && guides.len() < (vp.bounds.width.max(0.0) / MIN_MEASURE_PITCH) as usize + 3 {
        let bar = vm.measure_at(tick);
        let x = vp.tick_to_x(bar.start);
        let right = vp.tick_to_x(bar.end);
        let beat = bar.beat as f32 * px;
        let mut step = if single || chosen <= 0.0 {
            right - x
        } else if adaptive {
            let mut step = beat;
            while step.is_finite() && step >= 30.0 {
                step *= 0.5;
            }
            if step < 10.0 {
                right - x
            } else {
                step
            }
        } else {
            chosen
        };
        if step > 0.0 && step.is_finite() {
            while step < MIN_MARK_PITCH {
                step *= 2.0;
            }
            guides.push(BarGuide {
                index: bar.index,
                signature: bar.signature,
                tick: bar.start,
                x,
                right,
                step,
                beat,
            });
        }
        let next = bar.end.max(bar.start + min_ticks);
        if next <= tick {
            break;
        }
        tick = next;
    }
    guides
}

pub(crate) fn paint_grid(ctx: &mut PaintCtx<'_>, bounds: Rect, bars: &[BarGuide], scenic: bool) {
    let pal = ctx.palette;
    let ink = if scenic {
        Color::rgb(0xCC, 0xF2, 0xF7)
    } else {
        pal.line_strong
    };
    let band = if scenic {
        ink.with_alpha(0.035)
    } else {
        pal.ink
            .with_alpha(if ctx.is_dark() { 0.021 } else { 0.025 })
    };
    let weights = if scenic {
        [0.24, 0.14, 0.077, 0.05]
    } else if ctx.is_dark() {
        [0.95, 0.63, 0.34, 0.23]
    } else {
        [0.77, 0.43, 0.19, 0.115]
    };
    for bar in bars {
        if bar.index % 8 >= 4 && bar.pitch() >= MIN_MEASURE_PITCH {
            let left = bar.x.max(bounds.x);
            let w = bar.right.min(bounds.right()) - left;
            if w > 0.0 {
                ctx.cmds.push(Command::Rect {
                    rect: Rect::new(left, bounds.y, w, bounds.height),
                    radius: 0.0,
                    color: band,
                });
            }
        }
    }
    let mut rule = |x: f32, level: usize| {
        ctx.cmds.push(Command::Line {
            from: Point::new(x, bounds.y),
            to: Point::new(x, bounds.bottom()),
            width: 1.0,
            color: ink.with_alpha(weights[level]),
        });
    };
    for bar in bars {
        if bar.x >= bounds.x && bar.x < bounds.right() {
            rule(bar.x, usize::from(!bar.strong()));
        }
        for (x, beat) in bar.pulses(bounds) {
            rule(x, if beat { 2 } else { 3 });
        }
    }
}
