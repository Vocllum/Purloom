use std::mem::size_of;

use purloom_dsp::sample_rate::validated;

use super::{audio_port, same};
use crate::builtin::Range;
use crate::modulator::CONTROL_FRAMES;
use crate::Dir::{In, Out};
use crate::ScopeCap::Either;
use crate::{
    Build, Caps, Curve, Io, ModuleDef, ModuleDescription, ModuleRuntime, ParameterSet, Unit,
};

const MODE: Range = Range::new(0.0, 1.0, 1.0);
const DELAY_MAX: f32 = 1.0;
const DELAY: Range = Range::new(0.0, DELAY_MAX, 0.0);
const GAIN: Range = Range::new(-1.0, 1.0, 1.0);
const DRY_WET: Range = Range::new(0.0, 1.0, 1.0);

const DEFAULT_RING_CAP: usize = 65_536;
const SUBNORMAL_FLOOR: f32 = 1e-30;

const INPUT: usize = 0;
const OUT: usize = 1;
const MODE_PARAM: usize = 0;
const DELAY_PARAM: usize = 1;
const GAIN_PARAM: usize = 2;
const DRY_WET_PARAM: usize = 3;

pub(super) fn def() -> Option<ModuleDef> {
    let ports = vec![
        audio_port("in", "Input", In)?,
        audio_port("out", "Output", Out)?,
    ];
    let params = vec![
        MODE.definition("mode", "Mode", Unit::Unitless, Curve::Stepped { levels: 2 }),
        DELAY.definition("delay", "Delay", Unit::Seconds, Curve::Linear),
        GAIN.definition("gain", "Gain", Unit::Ratio, Curve::Linear),
        DRY_WET.definition("dry_wet", "Dry/Wet", Unit::Ratio, Curve::Linear),
    ];
    let params = ParameterSet::new(params.into_iter().collect::<Result<_, _>>().ok()?).ok()?;
    let caps = Caps {
        scope: Either,
        latency_frames: 0,
        cost: 2,
        state_bytes: (size_of::<FeedbackDelay>() + DEFAULT_RING_CAP * size_of::<f32>()) as u32,
    };
    Some(ModuleDef {
        description: ModuleDescription::new("purloom.feedback_delay", 1, ports, params, caps)
            .ok()?,
        build,
    })
}

fn build(build: &Build<'_>) -> Box<dyn ModuleRuntime> {
    let rate = f64::from(validated(build.rate as f32)).clamp(8_000.0, 384_000.0);
    let cap = ((rate * f64::from(DELAY_MAX)).ceil() as usize + 1).next_power_of_two();
    let mask = cap - 1;
    let mode_val = MODE.pick(build.values, MODE_PARAM);
    let delay_sec = DELAY.pick(build.values, DELAY_PARAM);
    let delay_frames = compute_delay_frames(rate, mask, mode_val, delay_sec);
    Box::new(FeedbackDelay {
        rate,
        mode_val,
        delay_sec,
        delay_frames,
        write_pos: 0,
        mask,
        buffer: vec![0.0; cap].into_boxed_slice(),
    })
}

/// Explicit cycle-cut unit/block delay node (`D6`).
pub struct FeedbackDelay {
    rate: f64,
    mode_val: f32,
    delay_sec: f32,
    delay_frames: usize,
    write_pos: usize,
    mask: usize,
    buffer: Box<[f32]>,
}

fn clean(value: f32) -> f32 {
    if !value.is_finite() || value.abs() < SUBNORMAL_FLOOR {
        0.0
    } else {
        value
    }
}

fn compute_delay_frames(rate: f64, max_delay: usize, mode_val: f32, delay_sec: f32) -> usize {
    let min_cut = if MODE.clamp(mode_val).round() as u8 == 0 {
        1
    } else {
        CONTROL_FRAMES as usize
    };
    let extra = (f64::from(DELAY.clamp(delay_sec)) * rate).round() as usize;
    extra.clamp(min_cut, max_delay)
}

impl ModuleRuntime for FeedbackDelay {
    fn process(&mut self, io: &mut Io<'_>) {
        if io.tick().is_some() {
            let mode_val = MODE.clamp(io.param(MODE_PARAM).to);
            let delay_sec = DELAY.clamp(io.param(DELAY_PARAM).to);
            if mode_val.to_bits() != self.mode_val.to_bits()
                || delay_sec.to_bits() != self.delay_sec.to_bits()
            {
                self.mode_val = mode_val;
                self.delay_sec = delay_sec;
                self.delay_frames = compute_delay_frames(self.rate, self.mask, mode_val, delay_sec);
            }
        }
        let input = io.audio_in(INPUT, 0);
        let gain_slope = io.param(GAIN_PARAM);
        let dry_wet_slope = io.param(DRY_WET_PARAM);
        let len = self.buffer.len();
        let mask = self.mask;
        for i in 0..io.frames() {
            let x = clean(input.get(i).copied().unwrap_or(0.0));
            let read_pos = (self.write_pos + len - self.delay_frames) & mask;
            let delayed = clean(self.buffer[read_pos]);
            let gain = GAIN.clamp(io.ramp(gain_slope, i));
            let wet = DRY_WET.clamp(io.ramp(dry_wet_slope, i));
            let out = clean(x * (1.0 - wet) + delayed * gain * wet);
            if let Some(slot) = io.audio_out(OUT, 0).get_mut(i) {
                *slot = out;
            }
            self.buffer[self.write_pos] = x;
            self.write_pos = (self.write_pos + 1) & mask;
        }
    }

    fn reset(&mut self) {
        self.buffer.fill(0.0);
        self.write_pos = 0;
    }

    fn tail_frames(&self) -> u64 {
        self.delay_frames as u64
    }

    fn adopt(&mut self, previous: &mut dyn ModuleRuntime) -> bool {
        let Some(previous) = same::<Self>(previous) else {
            return false;
        };
        if (self.rate - previous.rate).abs() > f64::EPSILON
            || self.buffer.len() != previous.buffer.len()
        {
            return false;
        }
        self.buffer.copy_from_slice(&previous.buffer);
        self.write_pos = previous.write_pos;
        true
    }
}
