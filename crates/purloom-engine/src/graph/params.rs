use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;

use purloom_devices::{Curve, Modulation, Normalized, Param};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum PlanCurve {
    #[default]
    Linear,
    Hold,
    Curve {
        tension: f32,
    },
    SCurve {
        tension: f32,
    },
}

#[inline]
fn eval_curve_segment(t: f64, y0: f64, y1: f64, curve: PlanCurve) -> f64 {
    if !t.is_finite() || t <= 0.0 {
        return y0;
    }
    if t >= 1.0 {
        return y1;
    }
    let u = match curve {
        PlanCurve::Linear => t,
        PlanCurve::Hold => return y0,
        PlanCurve::Curve { tension } => {
            let k = if tension.is_finite() {
                f64::from(tension.clamp(-1.0, 1.0))
            } else {
                0.0
            };
            if k.abs() <= 1.0e-6 {
                t
            } else {
                t.powf(2.0_f64.powf(-3.0 * k)).clamp(0.0, 1.0)
            }
        }
        PlanCurve::SCurve { tension } => {
            let k = if tension.is_finite() {
                f64::from(tension.clamp(-1.0, 1.0))
            } else {
                0.0
            };
            if k.abs() <= 1.0e-6 {
                t
            } else {
                let p = 2.0_f64.powf(3.0 * k);
                if t <= 0.5 {
                    (0.5 * (2.0 * t).powf(p)).clamp(0.0, 1.0)
                } else {
                    (1.0 - 0.5 * (2.0 * (1.0 - t)).powf(p)).clamp(0.0, 1.0)
                }
            }
        }
    };
    let value = y0 + (y1 - y0) * u;
    value.clamp(y0.min(y1), y0.max(y1))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlanPoint {
    pub frame: i64,
    pub value: f32,
    pub hold: bool,
    pub curve: PlanCurve,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LaneTable {
    pub points: Box<[PlanPoint]>,
}

impl LaneTable {
    pub(crate) fn value_at(&self, frame: i64) -> Option<f32> {
        let index = self.points.partition_point(|point| point.frame <= frame);
        let value = match (index.checked_sub(1), self.points.get(index)) {
            (None, _) => self.points.first()?.value,
            (Some(before), None) => self.points.get(before)?.value,
            (Some(before), Some(after)) => {
                let before = self.points.get(before)?;
                let span = after.frame as f64 - before.frame as f64;
                if before.hold || before.curve == PlanCurve::Hold || span <= 0.0 {
                    before.value
                } else if !before.value.is_finite() || !after.value.is_finite() {
                    return None;
                } else {
                    let along = (frame as f64 - before.frame as f64) / span;
                    eval_curve_segment(
                        along,
                        f64::from(before.value),
                        f64::from(after.value),
                        before.curve,
                    ) as f32
                }
            }
        };
        value.is_finite().then_some(value)
    }
}

#[derive(Debug)]
pub struct ParamBank {
    values: Box<[AtomicU32]>,
    dirty: Box<[AtomicU64]>,
}

impl ParamBank {
    pub(super) fn new(slots: usize) -> Self {
        Self {
            values: (0..slots).map(|_| AtomicU32::new(0)).collect(),
            dirty: (0..slots.div_ceil(64)).map(|_| AtomicU64::new(0)).collect(),
        }
    }

    /// Wait-free and latest wins; a slot out of range or a value that is not finite is ignored, others clamp to 0..=1.
    pub fn set(&self, slot: u32, normalized: f32) {
        let slot = slot as usize;
        let (Some(cell), Some(word)) = (self.values.get(slot), self.dirty.get(slot / 64)) else {
            return;
        };
        if normalized.is_finite() {
            cell.store(normalized.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
            word.fetch_or(1 << (slot % 64), Ordering::Release);
        }
    }

    pub(super) fn drain(&self, mut apply: impl FnMut(usize, f32)) {
        for (index, word) in self.dirty.iter().enumerate() {
            let mut bits = word.swap(0, Ordering::Acquire);
            while bits != 0 {
                let slot = index * 64 + bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if let Some(cell) = self.values.get(slot) {
                    apply(slot, f32::from_bits(cell.load(Ordering::Relaxed)));
                }
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct ParamMap(Box<[(u64, Box<str>, u32)]>);

impl LiveHandle {
    pub(crate) fn empty() -> Self {
        Self {
            map: ParamMap::new(Vec::new()),
            bank: Arc::new(ParamBank::new(0)),
        }
    }
}

impl ParamMap {
    pub(super) fn new(mut entries: Vec<(u64, Box<str>, u32)>) -> Self {
        entries.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        entries.dedup_by(|later, first| later.0 == first.0 && later.1 == first.1);
        Self(entries.into_boxed_slice())
    }

    /// Leaf keys and exposed aliases of live parameters.
    pub fn slot(&self, device: u64, key: &str) -> Option<u32> {
        let found = self
            .0
            .binary_search_by(|(id, name, _)| id.cmp(&device).then_with(|| (**name).cmp(key)));
        self.0.get(found.ok()?).map(|entry| entry.2)
    }
}

#[derive(Clone, Debug)]
pub struct LiveHandle {
    pub map: ParamMap,
    pub bank: Arc<ParamBank>,
}

const SLEW_SECONDS: f64 = 0.01;

pub(super) struct Slot {
    param: Param,
    prev_base: f32,
    target: f32,
    lane: Option<Box<LaneTable>>,
    pub(super) changed: bool,
}

impl Slot {
    pub(super) fn new(param: Param) -> Self {
        let base = param.normalized().value();
        Self {
            prev_base: base,
            target: base,
            param,
            lane: None,
            changed: false,
        }
    }

    pub(super) fn current(&self) -> f32 {
        self.param.normalized().value()
    }

    pub(super) fn jump_to(&mut self, normalized: f32) {
        if let Ok(value) = Normalized::new(normalized) {
            self.param.set_normalized(value);
            self.prev_base = self.param.normalized().value();
        }
    }

    pub(super) fn set_target(&mut self, normalized: f32) {
        if let Some(value) = self.quantized(normalized) {
            self.target = value;
        }
    }

    pub(super) fn compiled_maximum(&self, modulated: bool) -> Option<f32> {
        if modulated {
            return Some(self.param.spec().max());
        }
        let points = &self.lane.as_ref()?.points;
        let peak = points.iter().map(|p| p.value).reduce(f32::max)?;
        let normalized = Normalized::new(peak.max(self.current())).ok()?;
        Some(self.param.spec().denormalize(normalized))
    }

    pub(super) fn swap_lane(&mut self, lane: Option<Box<LaneTable>>) -> Option<Box<LaneTable>> {
        std::mem::replace(&mut self.lane, lane)
    }

    pub(super) fn advance(&mut self, timeline: i64, frames: u32, rate: u32) {
        let before = self.current();
        let lane = self
            .lane
            .as_ref()
            .and_then(|lane| lane.value_at(timeline))
            .and_then(|value| self.quantized(value));
        if let Some(value) = lane {
            self.target = value;
            if let Ok(norm) = Normalized::new(value) {
                self.param.set_normalized(norm);
            }
        } else {
            let step = f64::from(frames) / (f64::from(rate.max(1)) * SLEW_SECONDS);
            let (current, target) = (f64::from(before), f64::from(self.target));
            let stepped = matches!(self.param.spec().curve(), Curve::Stepped { .. });
            let next = if stepped || (target - current).abs() <= step {
                target
            } else {
                current + step.copysign(target - current)
            };
            if let Ok(norm) = Normalized::new(next as f32) {
                self.param.set_normalized(norm);
            }
        }
        self.prev_base = before;
        self.changed = self.current() != before;
    }

    pub(super) fn actual(&self, routes: &[Modulation]) -> f32 {
        self.param
            .spec()
            .denormalize(self.param.effective_normalized(routes))
    }

    pub(super) fn actual_at_sample(&self, offset: u32, length: u32, routes: &[Modulation]) -> f32 {
        let length = u64::from(length.max(1));
        let step = (u64::from(offset) + 1).min(length);
        let (from, to) = (f64::from(self.prev_base), f64::from(self.current()));
        let base_norm = (from + (to - from) * step as f64 / length as f64) as f32;
        let mut param = self.param;
        if let Ok(norm) = Normalized::new(base_norm) {
            param.set_normalized(norm);
        }
        param.spec().denormalize(param.effective_normalized(routes))
    }

    fn quantized(&self, normalized: f32) -> Option<f32> {
        let mut param = self.param;
        param.set_normalized(Normalized::new(normalized).ok()?);
        Some(param.normalized().value())
    }
}
