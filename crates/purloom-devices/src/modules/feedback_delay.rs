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
const TAP_FADE_SECONDS: f64 = 0.005;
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
        MODE.structural_definition("mode", "Mode", Unit::Unitless, Curve::Stepped { levels: 2 }),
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
        fade_frames: (rate * TAP_FADE_SECONDS).round() as u32,
        taps: None,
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
    fade_frames: u32,
    taps: Option<ReadHeads>,
    write_pos: usize,
    mask: usize,
    buffer: Box<[f32]>,
}

struct ReadHeads {
    from: usize,
    to: usize,
    elapsed: u32,
}

fn clean(value: f32) -> f32 {
    if !value.is_finite() || value.abs() < SUBNORMAL_FLOOR {
        0.0
    } else {
        value
    }
}

fn min_cut(mode_val: f32) -> usize {
    if MODE.clamp(mode_val) < 0.5 {
        1
    } else {
        CONTROL_FRAMES as usize
    }
}

fn compute_delay_frames(rate: f64, max_delay: usize, mode_val: f32, delay_sec: f32) -> usize {
    let extra = (f64::from(DELAY.clamp(delay_sec)) * rate).round() as usize;
    extra.clamp(min_cut(mode_val), max_delay)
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
        if io.frames() == 0 {
            return;
        }
        let taps = self.taps.get_or_insert(ReadHeads {
            from: self.delay_frames,
            to: self.delay_frames,
            elapsed: 0,
        });
        // The cycle cut must hold even when adopting a shorter sample-mode tap.
        let minimum = min_cut(self.mode_val);
        taps.from = taps.from.max(minimum);
        taps.to = taps.to.max(minimum);
        if taps.elapsed == 0 || taps.from == taps.to {
            taps.to = self.delay_frames;
            taps.elapsed = 0;
        }
        let input = io.audio_in(INPUT, 0);
        let gain_slope = io.param(GAIN_PARAM);
        let dry_wet_slope = io.param(DRY_WET_PARAM);
        let len = self.buffer.len();
        let mask = self.mask;
        for i in 0..io.frames() {
            let x = clean(input.get(i).copied().unwrap_or(0.0));
            let read = |offset: usize| self.buffer[(self.write_pos + len - offset) & mask];
            let mut delayed = read(taps.from);
            if taps.from != taps.to {
                // Crossfade two stationary taps, coalescing edits until the current
                // fade finishes. Complementary weights never boost a feedback path.
                let other = read(taps.to);
                taps.elapsed += 1;
                if taps.elapsed == self.fade_frames {
                    taps.from = taps.to;
                    taps.to = self.delay_frames;
                    taps.elapsed = 0;
                    delayed = other;
                } else {
                    let t = f64::from(taps.elapsed) / f64::from(self.fade_frames);
                    let mix = t * t * (3.0 - 2.0 * t);
                    delayed = (f64::from(delayed) * (1.0 - mix) + f64::from(other) * mix) as f32;
                }
            }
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
        self.taps = None;
        self.buffer.fill(0.0);
        self.write_pos = 0;
    }

    fn tail_frames(&self) -> u64 {
        self.taps.as_ref().map_or(self.delay_frames, |taps| {
            self.delay_frames.max(taps.from).max(taps.to)
        }) as u64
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
        std::mem::swap(&mut self.buffer, &mut previous.buffer);
        self.taps = previous.taps.take();
        self.write_pos = previous.write_pos;
        previous.write_pos = 0;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feedback_delay_adopt_swaps_buffers_without_discontinuity() {
        let mut reg = crate::ModuleRegistry::new();
        reg.register_module(def().unwrap()).unwrap();
        let module_def = reg.module("purloom.feedback_delay", 1).unwrap();
        let build_args = Build {
            rate: 48_000,
            values: &[1.0, 0.001, 1.0, 1.0],
            instance: 1,
            voice: 0,
            assets: &[],
        };
        let mut prev = (module_def.build)(&build_args);
        let mut next = (module_def.build)(&build_args);

        let prev_ptr = prev
            .as_any_mut()
            .downcast_mut::<FeedbackDelay>()
            .unwrap()
            .buffer
            .as_ptr();

        let in_data = [0.75_f32; 64];
        let mut out_a = [0.0_f32; 64];
        {
            let mut out_b = [0.0_f32; 64];
            let ins = [crate::PortIn {
                audio: [&in_data, &[]],
                control: crate::Slope::default(),
                events: &[],
            }];
            let mut outs = [
                crate::PortOut {
                    audio: [&mut out_b, &mut []],
                    control: 0.0,
                    events: &mut crate::EventBuf::new(0),
                },
                crate::PortOut {
                    audio: [&mut out_a, &mut []],
                    control: 0.0,
                    events: &mut crate::EventBuf::new(0),
                },
            ];
            let frame = crate::Frame {
                frames: 64,
                offset: 0,
                length: 64,
                tick: None,
                grid: 0,
            };
            let params = [crate::Slope::default(); 4];
            let mut io = Io::new(frame, &ins, &mut outs, &params);
            prev.process(&mut io);
        }

        assert!(next.adopt(&mut *prev));
        let next_ptr = next
            .as_any_mut()
            .downcast_mut::<FeedbackDelay>()
            .unwrap()
            .buffer
            .as_ptr();
        assert_eq!(
            next_ptr, prev_ptr,
            "adopt must swap ring buffers without memcpy"
        );

        let mut out_after = [0.0_f32; 32];
        {
            let in_cont = [0.75_f32; 32];
            let mut out_dummy = [0.0_f32; 32];
            let ins = [crate::PortIn {
                audio: [&in_cont, &[]],
                control: crate::Slope::default(),
                events: &[],
            }];
            let mut outs = [
                crate::PortOut {
                    audio: [&mut out_dummy, &mut []],
                    control: 0.0,
                    events: &mut crate::EventBuf::new(0),
                },
                crate::PortOut {
                    audio: [&mut out_after, &mut []],
                    control: 0.0,
                    events: &mut crate::EventBuf::new(0),
                },
            ];
            let frame = crate::Frame {
                frames: 32,
                offset: 0,
                length: 32,
                tick: None,
                grid: 64,
            };
            let params = [crate::Slope::default(); 4];
            let mut io = Io::new(frame, &ins, &mut outs, &params);
            next.process(&mut io);
        }
        assert!(
            out_after.iter().all(|&s| (s - 0.75).abs() < 1e-6),
            "expected continuous delayed output after swap: {out_after:?}"
        );
    }
}
