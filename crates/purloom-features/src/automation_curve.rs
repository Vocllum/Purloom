use purloom_gfx::{Point, Rect};
use purloom_ui_core::{CanvasViewport, PPQ};

use crate::piano_roll::PianoRollLayout;
use crate::snapshot::{AutoPointVm, AutoScale, StudioViewModel, TrackVm, V2Action};

#[derive(Clone, Copy, Debug)]
pub(crate) struct AutomationPlot {
    rect: Rect,
    start: f64,
    span: f64,
    scale: AutoScale,
    pad: f32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Sample {
    pub point: Point,
    pub index: Option<usize>,
}

impl AutomationPlot {
    pub(crate) fn piano(layout: &PianoRollLayout, vm: &StudioViewModel) -> Self {
        let rect = layout.auto_plot;
        let start = vm.selected_clip().map_or_else(
            || (f64::from(layout.clip_start_beat) * PPQ).round(),
            |c| c.start_tick,
        );
        Self {
            rect,
            start,
            span: (f64::from(layout.clip_beats) * PPQ).round().max(1.),
            scale: vm
                .piano_roll_track()
                .map_or(AutoScale::Gain, |t| t.auto_scale()),
            pad: 4.5_f32.min(rect.height * 0.18),
        }
    }
    pub(crate) fn arranger(rect: Rect, start: f64, end: f64, scale: AutoScale) -> Self {
        Self {
            rect,
            start,
            span: (end - start).max(1e-6),
            scale,
            pad: 8.,
        }
    }
    pub(crate) fn track(rect: Rect, vp: &CanvasViewport, track: &TrackVm) -> Self {
        Self::arranger(
            rect,
            vp.x_to_tick(rect.x),
            vp.x_to_tick(rect.right()),
            track.auto_scale(),
        )
    }

    pub(crate) fn value_at(self, points: &[AutoPointVm], tick: f64) -> Option<f32> {
        if points.is_empty() {
            return None;
        }
        let right = points.partition_point(|p| p.tick <= tick);
        Some(at_boundary(points, tick, right).0)
    }

    fn height(self) -> f32 {
        (self.rect.height - 2. * self.pad).max(1.)
    }
    fn bottom(self) -> f32 {
        self.rect.bottom() - self.pad
    }
    fn ticks_per_px(self) -> f64 {
        self.span / f64::from(self.rect.width.max(1.))
    }
    fn x(self, tick: f64) -> f32 {
        self.rect.x + ((tick - self.start) / self.ticks_per_px()) as f32
    }
    fn y(self, value: f32) -> f32 {
        self.bottom() - self.scale.norm(value) * self.height()
    }
    pub(crate) fn read(self, pos: Point) -> (f64, f32) {
        let offset = (pos.x - self.rect.x).clamp(0., self.rect.width.max(0.));
        let tick = self.start + f64::from(offset) * self.ticks_per_px();
        (
            tick,
            self.scale.value((self.bottom() - pos.y) / self.height()),
        )
    }
    fn handle(self, point: &AutoPointVm) -> Point {
        self.ring(Sample {
            point: Point::new(self.x(point.tick), self.y(point.value)),
            index: None,
        })
    }
    pub(crate) fn nearest(self, points: &[AutoPointVm], pos: Point) -> Option<usize> {
        const R: f32 = 6.;
        let (a, _) = self.read(Point::new(pos.x - R - 4.5, pos.y));
        let (b, _) = self.read(Point::new(pos.x + R + 4.5, pos.y));
        let first = points.partition_point(|p| p.tick < a);
        let last = points.partition_point(|p| p.tick <= b);
        (first..last)
            .filter_map(|i| {
                let center = self.handle(&points[i]);
                let d = (pos.x - center.x).powi(2) + (pos.y - center.y).powi(2);
                (d <= R * R).then_some((i, d))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|pair| pair.0)
    }
    pub(crate) fn ring(self, sample: Sample) -> Point {
        let pad = 4.5_f32.min(self.rect.width * 0.12);
        Point::new(
            sample
                .point
                .x
                .clamp(self.rect.x + pad, self.rect.right() - pad),
            sample.point.y,
        )
    }
    pub(crate) fn preview_samples(
        self,
        points: &[AutoPointVm],
        preview: Option<(usize, AutoPointVm)>,
    ) -> Vec<Sample> {
        let Some((index, point)) = preview else {
            return self.samples(points);
        };
        let first = points
            .partition_point(|p| p.tick < self.start)
            .saturating_sub(1);
        let last =
            (points.partition_point(|p| p.tick <= self.start + self.span) + 1).min(points.len());
        if !(first..last).contains(&index) {
            return self.samples(points);
        }
        let mut visible = points[first..last].to_vec();
        visible[index - first] = point;
        let mut samples = self.samples(&visible);
        for sample in &mut samples {
            sample.index = sample.index.map(|i| i + first);
        }
        samples
    }

    /// The model stores strictly ascending ticks; only the visible part and its two neighbours matter.
    pub(crate) fn samples(self, points: &[AutoPointVm]) -> Vec<Sample> {
        if points.is_empty() || self.rect.width <= 0. || self.rect.height <= 0. {
            return Vec::new();
        }
        let end = self.start + self.span;
        let first = points.partition_point(|p| p.tick < self.start);
        let last = points.partition_point(|p| p.tick <= end);
        let mut samples = Vec::with_capacity(last - first + 2);
        let mut previous = None;
        let mut push = |tick: f64, value: f32, index: Option<usize>, hold: bool| {
            let point = Point::new(self.x(tick), self.y(value));
            if let Some((p, prev_value, prev_hold)) = previous {
                self.join(&mut samples, p, prev_value, prev_hold, point, value);
            }
            samples.push(Sample { point, index });
            previous = Some((point, value, hold));
        };
        if points.get(first).is_none_or(|p| p.tick > self.start) {
            let (value, hold) = at_boundary(points, self.start, first);
            push(self.start, value, None, hold);
        }
        for (i, p) in points[first..last].iter().enumerate() {
            push(p.tick, p.value, Some(first + i), p.hold);
        }
        if last == 0 || points[last - 1].tick < end {
            let (value, hold) = at_boundary(points, end, last);
            push(end, value, None, hold);
        }
        samples
    }
    /// A linear amplitude ramp is curved on this scale. Subdivide in screen space.
    fn join(self, line: &mut Vec<Sample>, a: Point, av: f32, hold: bool, b: Point, bv: f32) {
        if hold {
            if av != bv {
                line.push(Sample {
                    point: Point::new(b.x, a.y),
                    index: None,
                });
            }
        } else if self.scale == AutoScale::Gain && (b.x - a.x) > 1. && (a.y - b.y).abs() > 2. {
            let steps = (((a.y - b.y).abs() / 2.).ceil() as usize).min(96);
            for j in 1..steps {
                let y = a.y + (b.y - a.y) * (j as f32 / steps as f32);
                let v = self.scale.value((self.bottom() - y) / self.height());
                let t = ((v - av) / (bv - av)).clamp(0., 1.);
                line.push(Sample {
                    point: Point::new(a.x + (b.x - a.x) * t, y),
                    index: None,
                });
            }
        }
    }
}

fn at_boundary(points: &[AutoPointVm], tick: f64, right: usize) -> (f32, bool) {
    if right == 0 {
        return (points[0].value, false);
    }
    let left = points[right - 1];
    if let Some(next) = points.get(right).filter(|_| !left.hold) {
        let t = ((tick - left.tick) / (next.tick - left.tick)) as f32;
        return (left.value + (next.value - left.value) * t, false);
    }
    (left.value, left.hold)
}

#[derive(Clone, Debug)]
pub(crate) struct AutomationHandle {
    clip: Option<u64>,
    track: u64,
    target: purloom_core::Target,
    plot: AutomationPlot,
    index: usize,
    from: AutoPointVm,
    lo: f64,
    hi: f64,
}

impl AutomationHandle {
    pub(crate) fn begin(plot: AutomationPlot, vm: &StudioViewModel, pos: Point) -> Option<Self> {
        let clip = vm.selected_clip()?;
        Self::pick(
            plot,
            vm.piano_roll_track()?,
            pos,
            Some(clip.id),
            clip.start_tick,
            clip.start_tick + clip.length_ticks,
        )
    }

    pub(crate) fn arranger(plot: AutomationPlot, tr: &TrackVm, pos: Point) -> Option<Self> {
        Self::pick(plot, tr, pos, None, 0., (purloom_core::MAX_TIME - 1) as f64)
    }

    fn pick(
        plot: AutomationPlot,
        tr: &TrackVm,
        pos: Point,
        clip: Option<u64>,
        start: f64,
        end: f64,
    ) -> Option<Self> {
        let points = &tr.auto_points;
        let target = tr.auto_target.clone()?;
        let index = plot.nearest(points, pos)?;
        let from = points[index];
        let lo = index
            .checked_sub(1)
            .map_or(start, |i| (points[i].tick + 1.).max(start));
        let hi = points
            .get(index + 1)
            .map_or(end, |p| (p.tick - 1.).min(end));
        if !(lo..=hi).contains(&from.tick) {
            return None;
        }
        Some(Self {
            clip,
            track: tr.id,
            target,
            plot,
            index,
            from,
            lo,
            hi,
        })
    }

    fn is_current(&self, vm: &StudioViewModel) -> bool {
        let track = if let Some(clip) = self.clip {
            if clip != vm.selected_clip_id {
                return false;
            }
            vm.piano_roll_track()
        } else {
            vm.tracks
                .iter()
                .find(|tr| tr.id == self.track && tr.auto_open)
        };
        track.is_some_and(|tr| {
            tr.id == self.track
                && tr.auto_target.as_ref() == Some(&self.target)
                && tr.auto_points.get(self.index) == Some(&self.from)
        })
    }

    pub(crate) fn preview(
        &self,
        vm: &mut StudioViewModel,
        delta: Point,
        fine: bool,
    ) -> Option<String> {
        if !self.is_current(vm) {
            vm.arranger_auto_preview = None;
            return None;
        }
        let mut point = self.from;
        let dt = if delta.x.abs() < 2. {
            0.
        } else {
            f64::from(delta.x) * self.plot.ticks_per_px()
        };
        point.tick = (self.from.tick + dt).round().clamp(self.lo, self.hi);
        let dy = delta.y * if fine { 0.1 } else { 1. };
        let scale = self.plot.scale;
        if dy != 0. {
            point.value = scale.value(scale.norm(self.from.value) - dy / self.plot.height());
        }
        if self.clip.is_some() {
            *vm.piano_roll_auto.get_mut(self.index)? = point;
            vm.pr_auto_drag_index = Some(self.index);
        } else {
            vm.arranger_auto_preview = Some((self.track, self.index, point));
        }
        Some(format!(
            "控制点  {} · Shift 精调 / Esc 取消",
            scale.reading(point.value)
        ))
    }

    pub(crate) fn finish(self, vm: &mut StudioViewModel, commit: bool) -> Option<V2Action> {
        vm.pr_auto_drag_index = None;
        let preview = vm.arranger_auto_preview.take();
        if !self.is_current(vm) {
            return None;
        }
        if let Some(clip_id) = self.clip {
            let point = vm.piano_roll_auto.get_mut(self.index)?;
            let to = std::mem::replace(point, self.from);
            (commit && to != self.from).then_some(V2Action::MovePianoRollAutoPoint {
                clip_id,
                target: self.target,
                from: self.from,
                to,
            })
        } else {
            let (track_id, index, to) = preview?;
            (commit && self.track == track_id && self.index == index && to != self.from).then_some(
                V2Action::MoveTrackAutoPoint {
                    track_id,
                    target: self.target,
                    from: self.from,
                    to,
                },
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(tick: f64, value: f32, hold: bool) -> AutoPointVm {
        AutoPointVm { tick, value, hold }
    }
    fn plot(start: f64, end: f64, scale: AutoScale) -> AutomationPlot {
        AutomationPlot::arranger(Rect::new(20., 10., 400., 116.), start, end, scale)
    }
    #[test]
    fn previous_hold_reaches_first_visible_point_without_a_phantom_ring() {
        let view = plot(200., 600., AutoScale::Pan);
        let source = [
            point(0., -1., true),
            point(400., 1., false),
            point(800., -1., true),
        ];
        let samples = view.samples(&source);
        let coords: Vec<_> = samples
            .iter()
            .map(|p| (p.point.x, p.point.y, p.index))
            .collect();
        assert_eq!(
            coords,
            vec![
                (20., 118., None),
                (220., 118., None),
                (220., 18., Some(1)),
                (420., 68., None)
            ]
        );
        let middle = plot(50., 300., AutoScale::Pan).samples(&source);
        assert_eq!(middle.len(), 2);
        assert!(middle
            .iter()
            .all(|s| s.index.is_none() && s.point.y == 118.));
    }
    #[test]
    fn only_real_breakpoints_are_clickable_and_edge_handles_stay_inside() {
        let view = plot(300., 700., AutoScale::Pan);
        let data = [
            point(299., -0.3, true),
            point(300., 1., true),
            point(700., -1., true),
            point(701., 0., true),
        ];
        assert_eq!(view.nearest(&data, Point::new(24.5, 18.)), Some(1));
        assert_eq!(view.nearest(&data, Point::new(415.5, 118.)), Some(2));
        assert_eq!(view.nearest(&data, Point::new(415.5, 18.)), None);
        assert_eq!(view.nearest(&data, Point::new(20., 83.)), None);
    }
    #[test]
    fn a_gain_ramp_crosses_unity_at_quarter_time_without_adding_handles() {
        let view = plot(0., 400., AutoScale::Gain);
        let samples = view.samples(&[point(0., 0., false), point(400., 4., false)]);
        let handles = samples.iter().filter(|s| s.index.is_some()).count();
        assert_eq!(handles, 2);
        let unity = samples
            .iter()
            .find(|s| (s.point.y - 68.).abs() < 0.001)
            .unwrap();
        assert_eq!(unity.point.x, 120.);
        assert_eq!(view.read(unity.point), (100., 1.));
    }
    #[test]
    fn single_breakpoint_extends_across_the_visible_lane_with_one_handle() {
        let view = plot(0., 400., AutoScale::Param);
        let samples = view.samples(&[point(100., 0.5, false)]);
        assert_eq!(samples.len(), 3);
        assert_eq!(samples[1].index, Some(0));
        assert!(samples.iter().all(|s| s.point.y == 68.));
    }

    #[test]
    fn readout_tracks_core_values_at_steps_slopes_and_boundaries() {
        let view = plot(200., 600., AutoScale::Pan);
        let points = [
            point(100., -0.7, true),
            point(300., 0.2, false),
            point(500., 1., true),
        ];
        assert_eq!(view.value_at(&[], 200.), None);
        for (tick, expected) in [
            (0., -0.7),
            (299., -0.7),
            (300., 0.2),
            (400., 0.6),
            (500., 1.),
            (900., 1.),
        ] {
            assert!((view.value_at(&points, tick).unwrap() - expected).abs() < 1e-6);
        }
    }

    #[test]
    fn moving_with_a_scrolled_view_keeps_real_indices_and_samples_only_visible_neighbors() {
        let view = plot(2225., 2575., AutoScale::Pan);
        let mut original: Vec<_> = (0..50)
            .map(|i| point(i as f64 * 100., 0.2, i % 2 == 0))
            .collect();
        let replacement = point(2470., -0.9, true);
        let before = original.clone();
        let mut changed = view.preview_samples(&original, Some((24, replacement)));
        assert_eq!(original, before);
        original[24] = replacement;
        let expected = view.samples(&original);
        assert_eq!(changed.len(), expected.len());
        for (a, b) in changed.drain(..).zip(expected) {
            assert_eq!((a.point, a.index), (b.point, b.index));
        }
    }
}
