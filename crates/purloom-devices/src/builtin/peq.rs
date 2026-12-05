use std::f64::consts::TAU;
use std::mem;

use purloom_dsp::{sample_rate, BiquadCoefficients, PeakingEq};

use super::effect_module::{describe, EffectModule};
use super::Range;
use crate::{
    Build, Curve, ModuleDef, ModuleEntry, ModuleRuntime, ParamRamp, ParameterError, ParameterSet,
    Slope, StereoEffect, Unit,
};

const FREQUENCY: Range = Range {
    min: 20.0,
    max: 20_000.0,
    default: 1_000.0,
};
const Q: Range = Range {
    min: 0.1,
    max: 40.0,
    default: 0.707,
};
const GAIN_DB: Range = Range {
    min: -24.0,
    max: 24.0,
    default: 0.0,
};

const MAX_TAIL_SECONDS: f64 = 10.0;
const CLOSED_FORM_LN: f64 = 13.8155;
const SILENCE_LN: f64 = 13.815_510_557_964_274;

pub(super) fn entry() -> Result<ModuleEntry, ParameterError> {
    Ok(ModuleEntry {
        kind: "purloom.peq",
        version: 1,
        parameters: ParameterSet::new(vec![
            FREQUENCY.definition("freq", "Frequency", Unit::Hertz, Curve::Exponential)?,
            Q.definition("q", "Q", Unit::Unitless, Curve::Exponential)?,
            GAIN_DB.definition("gain_db", "Gain", Unit::Decibels, Curve::Linear)?,
        ])?,
        build,
    })
}

pub(super) fn def() -> Option<ModuleDef> {
    describe::<Peq>(entry().ok()?, module, 24)
}

fn build(values: &[f32], rate: u32) -> Box<dyn StereoEffect> {
    Box::new(Peq::new(values, rate))
}

fn module(build: &Build<'_>) -> Box<dyn ModuleRuntime> {
    let values = [
        FREQUENCY.pick(build.values, 0),
        Q.pick(build.values, 1),
        GAIN_DB.pick(build.values, 2),
    ];
    Box::new(EffectModule::new(Peq::new(&values, build.rate), &values))
}

#[derive(Clone)]
struct Peq {
    filters: [PeakingEq; 2],
    tail: u64,
    rate: f32,
}

impl Peq {
    fn new(values: &[f32], rate: u32) -> Self {
        let mut peq = Self {
            filters: [PeakingEq::new(); 2],
            tail: 0,
            rate: rate as f32,
        };
        peq.set_params(values);
        peq
    }
}

impl StereoEffect for Peq {
    fn set_params(&mut self, actual: &[f32]) {
        let frequency = FREQUENCY.pick(actual, 0);
        let q = Q.pick(actual, 1);
        let gain_db = GAIN_DB.pick(actual, 2);
        for filter in &mut self.filters {
            filter.set(frequency, q, gain_db, self.rate);
        }
        self.tail = tail_frames(frequency, q, gain_db, self.rate);
    }

    fn adopt_memory(&mut self, previous: &mut Self) {
        mem::swap(&mut self.filters, &mut previous.filters);
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        for sample in left {
            *sample = self.filters[0].process(*sample);
        }
        for sample in right {
            *sample = self.filters[1].process(*sample);
        }
    }

    fn process_ramped(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        _sidechain: Option<(&[f32], &[f32])>,
        ramp: &ParamRamp<'_>,
    ) {
        let [frequency, q, gain, ..] = ramp.slopes else {
            self.process(left, right);
            return;
        };
        if ramp.is_flat() {
            self.process(left, right);
            return;
        }
        let rate = self.rate;
        let end = |side: fn(&Slope) -> f32| {
            BiquadCoefficients::peaking(
                FREQUENCY.pick(&[side(frequency)], 0),
                Q.pick(&[side(q)], 0),
                GAIN_DB.pick(&[side(gain)], 0),
                rate,
            )
        };
        let (from, to) = (end(|slope| slope.from), end(|slope| slope.to));
        for (index, (l, r)) in left.iter_mut().zip(right.iter_mut()).enumerate() {
            let section = from.lerp(to, ramp.fraction(index));
            self.filters[0].set_coefficients(section);
            self.filters[1].set_coefficients(section);
            *l = self.filters[0].process(*l);
            *r = self.filters[1].process(*r);
        }
    }

    fn tail_frames(&self) -> u64 {
        self.tail
    }
}

fn tail_frames(frequency: f32, q: f32, gain_db: f32, rate: f32) -> u64 {
    if gain_db == 0.0 {
        return 0;
    }
    let rate = f64::from(sample_rate::validated(rate));
    let cap = (MAX_TAIL_SECONDS * rate) as u64;
    let frequency = f64::from(frequency).clamp(10f64.min(0.49 * rate), 0.49 * rate);
    let amplitude = 10f64.powf(f64::from(gain_db) / 40.0);
    let (sin, cos) = (TAU * frequency / rate).sin_cos();
    let alpha = sin / (2.0 * f64::from(q));
    let closed_form = CLOSED_FORM_LN * amplitude / alpha;
    let bound = Decay::new(sin, cos, alpha, amplitude).silent_after(cap);
    closed_form.max(bound as f64).ceil().min(cap as f64) as u64
}

// Envelope bound of the impulse response of the RBJ Audio EQ Cookbook peaking section,
// H(z) = 1 + d (1 - z^-2) / D(z); derivation in docs/decisions.md.
struct Decay {
    ln_residue: f64,
    ln_geometric: f64,
    lambda: f64,
    spread: f64,
}

impl Decay {
    fn new(sin: f64, cos: f64, alpha: f64, amplitude: f64) -> Self {
        let ratio = alpha / amplitude;
        let ln_residue = (alpha * (amplitude - 1.0 / amplitude) / (1.0 + ratio))
            .abs()
            .ln();
        let discriminant = ratio * ratio - sin * sin;
        if discriminant < 0.0 {
            let radius_squared = (1.0 - ratio) / (1.0 + ratio);
            let gain = 2.0 * sin / (1.0 + ratio)
                * ((1.0 - ratio * ratio) / (sin * sin - ratio * ratio)).sqrt();
            return Self {
                ln_residue,
                ln_geometric: gain.ln(),
                lambda: ratio.atanh(),
                spread: 1.0 - radius_squared,
            };
        }
        let root = discriminant.sqrt();
        let first = (cos + root) / (1.0 + ratio);
        let second = (cos - root) / (1.0 + ratio);
        let radius = first.abs().max(second.abs());
        let gain =
            radius * ((1.0 - first * first) + (1.0 - second * second)) / (first - second).abs();
        let smaller = if first * second > 0.0 {
            first.abs().min(second.abs())
        } else {
            0.0
        };
        Self {
            ln_residue,
            ln_geometric: gain.ln(),
            lambda: -radius.ln(),
            spread: 1.0 - smaller * smaller,
        }
    }

    fn ln_bound(&self, frames: u64) -> f64 {
        let frames = frames as f64;
        let polynomial = (2.0 + frames * self.spread).ln();
        self.ln_residue + self.ln_geometric.min(polynomial) - self.lambda * (frames - 2.0)
    }

    fn silent_after(&self, cap: u64) -> u64 {
        let (mut low, mut high) = (2, cap);
        while low < high {
            let middle = low + (high - low) / 2;
            if self.ln_bound(middle + 1) > self.ln_bound(middle) {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        if self.ln_bound(low) < -SILENCE_LN {
            return 2;
        }
        if self.ln_bound(cap) >= -SILENCE_LN {
            return cap;
        }
        let mut high = cap;
        while low + 1 < high {
            let middle = low + (high - low) / 2;
            if self.ln_bound(middle) < -SILENCE_LN {
                high = middle;
            } else {
                low = middle;
            }
        }
        high
    }
}
