use std::cmp::Reverse;

pub const MAX_TICK: i64 = 1 << 53;
pub const MAX_SCALE: f64 = 4.0;
pub const MIN_SCALE: f64 = 1.0e-18;
const MIN_GRID_PX: f64 = 12.0;
const MIN_LABEL_PX: f64 = 48.0;
const MIN_MARK_PX: f64 = 2.0;
const BEAT_DETAIL_PX: f64 = 24.0;
const TICK_DETAIL_PX: f64 = 96.0;
const FOLLOW_MARGIN: f64 = 0.125;
const PIXEL_LIMIT: f64 = 1.0e12;
const RULER_WIDTH_LIMIT: f64 = 65_536.0;
const DEFAULT_BEAT: i64 = 960;
const DEFAULT_BAR: i64 = 3840;
const DEFAULT_METER: MeterEntry = MeterEntry {
    start: 0,
    beats_per_bar: 4,
    beat_ticks: DEFAULT_BEAT,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MeterEntry {
    pub start: i64,
    pub beats_per_bar: u32,
    pub beat_ticks: i64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    pub left: f64,
    pub scale: f64,
}

fn pixels(value: f64) -> f64 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(0.0, PIXEL_LIMIT)
    }
}

fn extent(ticks: f64) -> f64 {
    if ticks.is_nan() {
        0.0
    } else {
        ticks.clamp(0.0, MAX_TICK as f64)
    }
}

pub fn fit_scale(content_ticks: f64, width_px: f64) -> f64 {
    if content_ticks.is_finite() && width_px.is_finite() && content_ticks > 0.0 && width_px > 0.0 {
        (width_px / content_ticks).clamp(MIN_SCALE, MAX_SCALE)
    } else {
        MAX_SCALE
    }
}

impl Viewport {
    fn sane(self) -> Self {
        Self {
            left: extent(self.left),
            scale: if self.scale.is_nan() {
                MAX_SCALE
            } else {
                self.scale.clamp(MIN_SCALE, MAX_SCALE)
            },
        }
    }

    pub fn tick_to_px(self, tick: f64) -> f32 {
        let view = self.sane();
        let px = (tick - view.left) * view.scale;
        if px.is_nan() {
            0.0
        } else {
            px.clamp(-PIXEL_LIMIT, PIXEL_LIMIT) as f32
        }
    }

    pub fn px_to_tick(self, px: f64) -> f64 {
        let view = self.sane();
        let tick = view.left + px / view.scale;
        if tick.is_nan() {
            view.left
        } else {
            extent(tick)
        }
    }

    pub fn visible_end(self, width_px: f64) -> f64 {
        let view = self.sane();
        view.left + pixels(width_px) / view.scale
    }

    pub fn clamped(self, content_ticks: f64, width_px: f64) -> Self {
        let view = self.sane();
        let width = pixels(width_px);
        let fit = if width > 0.0 {
            fit_scale(content_ticks, width)
        } else {
            MIN_SCALE
        };
        Self {
            left: view.left.min(extent(content_ticks)),
            scale: view.scale.clamp(fit, MAX_SCALE),
        }
    }

    pub fn zoom_at(self, anchor_px: f64, factor: f64, content_ticks: f64, width_px: f64) -> Self {
        let view = self.sane();
        if anchor_px.is_nan() || factor.is_nan() || factor <= 0.0 {
            return view.clamped(content_ticks, width_px);
        }
        let anchor = anchor_px.clamp(-PIXEL_LIMIT, PIXEL_LIMIT);
        let zoomed = Self {
            left: 0.0,
            scale: view.scale * factor,
        };
        let scale = zoomed.clamped(content_ticks, width_px).scale;
        Self {
            left: view.left + anchor / view.scale - anchor / scale,
            scale,
        }
        .clamped(content_ticks, width_px)
    }

    pub fn scroll_px(self, dx_px: f64, content_ticks: f64, width_px: f64) -> Self {
        let view = self.sane();
        let dx = if dx_px.is_nan() {
            0.0
        } else {
            dx_px.clamp(-PIXEL_LIMIT, PIXEL_LIMIT)
        };
        Self {
            left: view.left + dx / view.scale,
            scale: view.scale,
        }
        .clamped(content_ticks, width_px)
    }

    pub fn follow(self, playhead: f64, width_px: f64) -> Self {
        let view = self.sane();
        let width = pixels(width_px);
        let inside = playhead >= view.left && playhead < view.visible_end(width);
        if playhead.is_nan() || width == 0.0 || inside {
            return view;
        }
        Self {
            left: playhead - width * FOLLOW_MARGIN / view.scale,
            scale: view.scale,
        }
        .sane()
    }
}

#[derive(Clone, Copy)]
struct Span {
    start: i64,
    end: i64,
    beat: i64,
    bar: i64,
    beats: i64,
    first_bar: i128,
}

fn spans(meters: &[MeterEntry]) -> Vec<Span> {
    let mut valid: Vec<MeterEntry> = Vec::with_capacity(meters.len() + 1);
    for meter in meters
        .iter()
        .filter(|meter| meter.beats_per_bar > 0 && meter.beat_ticks > 0)
    {
        let start = meter.start.clamp(0, MAX_TICK);
        if valid.last().is_none_or(|last| start > last.start) {
            valid.push(MeterEntry { start, ..*meter });
        }
    }
    if valid.first().is_none_or(|first| first.start > 0) {
        valid.insert(0, DEFAULT_METER);
    }
    let mut first_bar = 1_i128;
    let mut out = Vec::with_capacity(valid.len());
    for (index, meter) in valid.iter().enumerate() {
        let beats = i64::from(meter.beats_per_bar);
        let bar = beats.saturating_mul(meter.beat_ticks);
        let end = valid.get(index + 1).map_or(i64::MAX, |next| next.start);
        out.push(Span {
            start: meter.start,
            end,
            beat: meter.beat_ticks,
            bar,
            beats,
            first_bar,
        });
        first_bar += (i128::from(end - meter.start) + i128::from(bar) - 1) / i128::from(bar);
    }
    out
}

pub fn position_text(tick: i64, meters: &[MeterEntry]) -> String {
    let tick = tick.clamp(0, MAX_TICK);
    let spans = spans(meters);
    let span = &spans[spans.partition_point(|span| span.start <= tick) - 1];
    let into = tick - span.start;
    let within = into % span.bar;
    format!(
        "{}.{}.{}",
        span.first_bar + i128::from(into / span.bar),
        within / span.beat + 1,
        within % span.beat + 1
    )
}

pub fn parse_position(text: &str, meters: &[MeterEntry]) -> Option<i64> {
    let mut parts = text.split('.').map(|part| {
        let digits = part.bytes().all(|byte| byte.is_ascii_digit());
        part.parse::<u64>()
            .ok()
            .filter(|&number| digits && number > 0)
            .map(i128::from)
    });
    let (bar, beat, tick) = (parts.next()??, parts.next()??, parts.next()??);
    if parts.next().is_some() || bar > i128::from(MAX_TICK) + 1 {
        return None;
    }
    let spans = spans(meters);
    let span = spans.iter().rev().find(|span| span.first_bar <= bar)?;
    if beat > i128::from(span.beats) || tick > i128::from(span.beat) {
        return None;
    }
    let at = i128::from(span.start)
        + (bar - span.first_bar) * i128::from(span.bar)
        + (beat - 1) * i128::from(span.beat)
        + (tick - 1);
    (at <= i128::from(MAX_TICK) && at < i128::from(span.end)).then_some(at as i64)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RulerLevel {
    Bar,
    Beat,
    Tick,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RulerMark {
    pub tick: i64,
    pub level: RulerLevel,
    pub label: Option<String>,
}

pub fn ruler(view: Viewport, width_px: f64, meters: &[MeterEntry]) -> Vec<RulerMark> {
    let view = view.sane();
    let lo = view.left.ceil() as i64;
    let end = view.visible_end(pixels(width_px).min(RULER_WIDTH_LIMIT));
    let hi = end.min(MAX_TICK as f64).floor() as i64;
    if lo > hi {
        return Vec::new();
    }
    let spans = spans(meters);
    let from = spans.partition_point(|span| span.end <= lo);
    let to = spans.partition_point(|span| span.start <= hi);
    let visible = spans.get(from..to).unwrap_or_default();
    let beat = visible.iter().map(|span| span.beat).min();
    let beat_px = beat.unwrap_or(DEFAULT_BEAT) as f64 * view.scale;
    let bars_only = beat_px < BEAT_DETAIL_PX;
    let mut marks = Vec::new();
    if bars_only {
        bar_marks(&mut marks, visible, (lo, hi), view.scale);
    } else {
        beat_marks(
            &mut marks,
            visible,
            (lo, hi),
            view.scale,
            beat_px >= TICK_DETAIL_PX,
        );
    }
    let gap = if bars_only { MIN_LABEL_PX } else { MIN_MARK_PX };
    let items: Vec<(RulerLevel, i64)> = marks.iter().map(|mark| (mark.level, mark.tick)).collect();
    let mut kept = keep_apart(&items, view.scale, gap).into_iter();
    marks.retain(|_| kept.next().unwrap_or(false));
    if !bars_only {
        thin_labels(&mut marks, view.scale);
    }
    marks
}

fn keep_apart(items: &[(RulerLevel, i64)], scale: f64, gap: f64) -> Vec<bool> {
    let mut kept = vec![false; items.len()];
    let mut placed: Vec<i64> = Vec::new();
    for level in [RulerLevel::Bar, RulerLevel::Beat, RulerLevel::Tick] {
        let mut added: Vec<i64> = Vec::new();
        for (index, &(_, tick)) in items.iter().enumerate().filter(|(_, item)| item.0 == level) {
            let split = placed.partition_point(|&other| other < tick);
            let near = [
                split.checked_sub(1).map(|before| placed[before]),
                placed.get(split).copied(),
                added.last().copied(),
            ];
            let crowded = near
                .into_iter()
                .flatten()
                .any(|other| (tick - other).abs() as f64 * scale < gap);
            if !crowded {
                kept[index] = true;
                added.push(tick);
            }
        }
        placed.extend(added);
        placed.sort_unstable();
    }
    kept
}

fn thin_labels(marks: &mut [RulerMark], scale: f64) {
    let labelled: Vec<usize> = (0..marks.len())
        .filter(|&index| marks[index].label.is_some())
        .collect();
    let items: Vec<(RulerLevel, i64)> = labelled
        .iter()
        .map(|&index| (marks[index].level, marks[index].tick))
        .collect();
    for (&index, keep) in labelled.iter().zip(keep_apart(&items, scale, MIN_LABEL_PX)) {
        if !keep {
            marks[index].label = None;
        }
    }
}

fn bar_stride(bar_ticks: i64, scale: f64) -> i128 {
    let mut stride = 1_i128;
    while bar_ticks as f64 * scale * (stride as f64) < MIN_LABEL_PX && stride < 1 << 62 {
        stride *= 2;
    }
    stride
}

fn bar_marks(marks: &mut Vec<RulerMark>, visible: &[Span], (lo, hi): (i64, i64), scale: f64) {
    let shortest = visible.iter().map(|span| span.bar).min().unwrap_or(1);
    let stride = bar_stride(shortest, scale);
    for span in visible {
        let bar = i128::from(span.bar);
        let first = (i128::from(lo.max(span.start) - span.start) + bar - 1) / bar;
        let phase = (span.first_bar + first - 1).rem_euclid(stride);
        let mut index = first + (stride - phase) % stride;
        let last = i128::from(hi.min(span.end - 1));
        while i128::from(span.start) + index * bar <= last {
            marks.push(RulerMark {
                tick: (i128::from(span.start) + index * bar) as i64,
                level: RulerLevel::Bar,
                label: Some((span.first_bar + index).to_string()),
            });
            index += stride;
        }
    }
}

fn beat_marks(
    marks: &mut Vec<RulerMark>,
    visible: &[Span],
    (lo, hi): (i64, i64),
    scale: f64,
    ticks: bool,
) {
    for span in visible {
        let (beat, beats) = (i128::from(span.beat), i128::from(span.beats));
        let step = i128::from(adaptive_step(span.beat, span.bar, scale));
        let wide = label_step(span.beat, span.bar, scale).map(i128::from);
        let stride = bar_stride(span.bar, scale);
        let last = i128::from(hi.min(span.end - 1));
        let mut index = i128::from(lo.max(span.start) - span.start) / beat;
        while i128::from(span.start) + index * beat <= last {
            let at = i128::from(span.start) + index * beat;
            let (bar, in_bar) = (span.first_bar + index / beats, index % beats + 1);
            if at >= i128::from(lo) {
                let (level, label) = if in_bar == 1 {
                    let numbered = (bar - 1).rem_euclid(stride) == 0;
                    (RulerLevel::Bar, numbered.then(|| bar.to_string()))
                } else {
                    let named = span.beat as f64 * scale >= MIN_LABEL_PX;
                    (RulerLevel::Beat, named.then(|| format!("{bar}.{in_bar}")))
                };
                marks.push(RulerMark {
                    tick: at as i64,
                    level,
                    label,
                });
            }
            let next = (at + beat).min(i128::from(span.end));
            let mut tick = (at / step + 1) * step;
            while ticks && tick < next && tick <= last {
                if tick >= i128::from(lo) {
                    let named = wide.is_some_and(|wide| tick % wide == 0);
                    marks.push(RulerMark {
                        tick: tick as i64,
                        level: RulerLevel::Tick,
                        label: named.then(|| format!("{bar}.{in_bar}.{}", tick - at + 1)),
                    });
                }
                tick += step;
            }
            index += 1;
        }
    }
}

fn scale_or_max(scale: f64) -> f64 {
    if scale.is_nan() {
        MAX_SCALE
    } else {
        scale
    }
}

pub fn grid_ladder(beat_ticks: i64, bar_ticks: i64, scale: f64) -> Vec<i64> {
    let (beat, bar) = if beat_ticks > 0 && bar_ticks >= beat_ticks {
        (beat_ticks, bar_ticks)
    } else {
        (DEFAULT_BEAT, DEFAULT_BAR)
    };
    let scale = scale_or_max(scale);
    let mut ladder: Vec<i64> = (0..=6)
        .rev()
        .map(|power| 1_i64 << power)
        .filter(|divisor| beat % divisor == 0)
        .map(|divisor| beat / divisor)
        .collect();
    let mut step = bar;
    while step <= MAX_TICK {
        if ladder.last() != Some(&step) {
            ladder.push(step);
        }
        if step as f64 * scale >= MIN_GRID_PX {
            break;
        }
        step *= 2;
    }
    ladder
}

pub fn adaptive_step(beat_ticks: i64, bar_ticks: i64, scale: f64) -> i64 {
    let ladder = grid_ladder(beat_ticks, bar_ticks, scale);
    let scale = scale_or_max(scale);
    ladder
        .iter()
        .copied()
        .find(|step| *step as f64 * scale >= MIN_GRID_PX)
        .or(ladder.last().copied())
        .unwrap_or(DEFAULT_BEAT)
}

fn label_step(beat_ticks: i64, bar_ticks: i64, scale: f64) -> Option<i64> {
    grid_ladder(beat_ticks, bar_ticks, scale)
        .into_iter()
        .take_while(|rung| *rung < beat_ticks)
        .find(|rung| *rung as f64 * scale >= MIN_LABEL_PX)
}

pub fn finer(step: i64, beat_ticks: i64, bar_ticks: i64) -> i64 {
    let ladder = grid_ladder(beat_ticks, bar_ticks, 0.0);
    ladder
        .into_iter()
        .rev()
        .find(|rung| *rung < step)
        .unwrap_or(step)
}

pub fn coarser(step: i64, beat_ticks: i64, bar_ticks: i64) -> i64 {
    let ladder = grid_ladder(beat_ticks, bar_ticks, 0.0);
    ladder.into_iter().find(|rung| *rung > step).unwrap_or(step)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridMode {
    pub adaptive: bool,
    pub step: i64,
}

impl GridMode {
    pub const DEFAULT: Self = Self {
        adaptive: true,
        step: DEFAULT_BEAT,
    };

    pub fn effective(self, beat_ticks: i64, bar_ticks: i64, scale: f64) -> i64 {
        if self.adaptive {
            adaptive_step(beat_ticks, bar_ticks, scale)
        } else {
            self.step
        }
    }

    pub fn toggled(self, beat_ticks: i64, bar_ticks: i64, scale: f64) -> Self {
        Self {
            adaptive: !self.adaptive,
            step: self.effective(beat_ticks, bar_ticks, scale),
        }
    }

    pub fn finer(self, beat_ticks: i64, bar_ticks: i64, scale: f64) -> Self {
        let current = self.effective(beat_ticks, bar_ticks, scale);
        Self {
            adaptive: false,
            step: finer(current, beat_ticks, bar_ticks),
        }
    }

    pub fn coarser(self, beat_ticks: i64, bar_ticks: i64, scale: f64) -> Self {
        let current = self.effective(beat_ticks, bar_ticks, scale);
        Self {
            adaptive: false,
            step: coarser(current, beat_ticks, bar_ticks),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SnapSettings {
    pub enabled: bool,
    pub to_edges: bool,
}

pub fn snap(tick: i64, step: i64, edges: &[i64], settings: SnapSettings, invert: bool) -> i64 {
    if settings.enabled == invert {
        return tick;
    }
    let grid = (step > 0).then(|| {
        let step = i128::from(step);
        let nearest = (i128::from(tick) + step / 2).div_euclid(step) * step;
        nearest.clamp(0, i128::from(MAX_TICK) / step * step) as i64
    });
    let edge = if settings.to_edges {
        edges
            .iter()
            .copied()
            .filter(|edge| (0..=MAX_TICK).contains(edge))
            .min_by_key(|edge| (edge.abs_diff(tick), Reverse(*edge)))
    } else {
        None
    };
    grid.into_iter()
        .chain(edge)
        .min_by_key(|candidate| (candidate.abs_diff(tick), Reverse(*candidate)))
        .unwrap_or(tick)
}
