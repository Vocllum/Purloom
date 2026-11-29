use purloom_dsp::sample_rate::validated;
use purloom_dsp::{WavetableBank, WavetableOsc};

use super::{audio_port, control_port, describe, fallback, same};
use crate::builtin::Range;
use crate::Dir::{In, Out};
use crate::ScopeCap::Either;
use crate::{Build, Curve, Io, ModuleDef, ModuleRuntime, Unit};

const BANK: Range = Range::new(0.0, 3.0, 0.0);
const MORPH: Range = Range::new(0.0, 1.0, 0.25);
const TUNE: Range = Range::new(-24.0, 24.0, 0.0);
const UNISON: Range = Range::new(1.0, 7.0, 3.0);
const DETUNE: Range = Range::new(0.0, 100.0, 14.0);
const SPREAD: Range = Range::new(0.0, 1.0, 0.65);
const GAIN: Range = Range::new(0.0, 1.0, 1.0);

const PITCH_PORT: usize = 0;
const GAIN_PORT: usize = 1;
const OUT_PORT: usize = 2;

const BANK_PARAM: usize = 0;
const MORPH_PARAM: usize = 1;
const TUNE_PARAM: usize = 2;
const UNISON_PARAM: usize = 3;
const DETUNE_PARAM: usize = 4;
const SPREAD_PARAM: usize = 5;
const GAIN_PARAM: usize = 6;

const SEMITONES: (f64, f64) = (-200.0, 400.0);

pub(super) fn def() -> Option<ModuleDef> {
    let mut out = audio_port("out", "Output", Out)?;
    out.channels = 2;
    let ports = vec![
        control_port("pitch", "Pitch", In, Unit::Semitones)?,
        fallback(audio_port("gain", "Gain", In)?),
        out,
    ];
    let params = vec![
        BANK.definition("bank", "Bank", Unit::Unitless, Curve::Stepped { levels: 4 }),
        MORPH.definition("morph", "Morph", Unit::Unitless, Curve::Linear),
        TUNE.definition("tune", "Tune", Unit::Semitones, Curve::Linear),
        UNISON.definition(
            "unison",
            "Unison",
            Unit::Unitless,
            Curve::Stepped { levels: 7 },
        ),
        DETUNE.definition("detune", "Detune", Unit::Unitless, Curve::Linear),
        SPREAD.definition("spread", "Spread", Unit::Unitless, Curve::Linear),
        GAIN.definition("gain", "Gain", Unit::Unitless, Curve::Linear),
    ];
    describe::<WavetableOscModule>("purloom.wavetable-osc", Either, 56, ports, params, build)
}

fn build(build: &Build<'_>) -> Box<dyn ModuleRuntime> {
    let sr = validated(build.rate as f32);
    let mut osc = WavetableOsc::new(sr);
    let bank = BANK.pick(build.values, BANK_PARAM).round() as usize;
    let unison = UNISON.pick(build.values, UNISON_PARAM).round() as usize;
    let detune = DETUNE.pick(build.values, DETUNE_PARAM);
    let spread = SPREAD.pick(build.values, SPREAD_PARAM);
    osc.set_bank(WavetableBank::from_index(bank));
    osc.set_morph(MORPH.pick(build.values, MORPH_PARAM));
    osc.set_unison(unison, detune, spread);
    Box::new(WavetableOscModule { osc, bank, unison })
}

struct WavetableOscModule {
    osc: WavetableOsc,
    bank: usize,
    unison: usize,
}

fn semitones_to_hz(semitones: f64) -> f32 {
    let clamped = if semitones.is_finite() {
        semitones.clamp(SEMITONES.0, SEMITONES.1)
    } else {
        0.0
    };
    (440.0 * ((clamped - 69.0) / 12.0).exp2()) as f32
}

impl ModuleRuntime for WavetableOscModule {
    fn process(&mut self, io: &mut Io<'_>) {
        if io.tick().is_some() {
            self.bank = BANK.clamp(io.param(BANK_PARAM).to).round() as usize;
            self.unison = UNISON.clamp(io.param(UNISON_PARAM).to).round() as usize;
            self.osc.set_bank(WavetableBank::from_index(self.bank));
        }

        let pitch = io.control_in(PITCH_PORT);
        let gain_in = io.audio_in(GAIN_PORT, 0);
        let p_morph = io.param(MORPH_PARAM);
        let p_tune = io.param(TUNE_PARAM);
        let p_detune = io.param(DETUNE_PARAM);
        let p_spread = io.param(SPREAD_PARAM);
        let p_gain = io.param(GAIN_PARAM);

        for i in 0..io.frames() {
            let tune = f64::from(TUNE.clamp(io.ramp(p_tune, i)));
            let hz = semitones_to_hz(f64::from(io.ramp(pitch, i)) + tune);
            let morph = MORPH.clamp(io.ramp(p_morph, i));
            let detune = DETUNE.clamp(io.ramp(p_detune, i));
            let spread = SPREAD.clamp(io.ramp(p_spread, i));
            let raw_gain = gain_in
                .get(i)
                .copied()
                .unwrap_or_else(|| GAIN.clamp(io.ramp(p_gain, i)));
            let g = if raw_gain.is_finite() {
                raw_gain.clamp(-4.0, 4.0)
            } else {
                0.0
            };

            self.osc.set_frequency(hz);
            self.osc.set_morph(morph);
            self.osc.set_unison(self.unison, detune, spread);
            let [l, r] = self.osc.next_frame();
            let [out_l, out_r] = io.stereo_out(OUT_PORT);
            if let Some(slot) = out_l.get_mut(i) {
                *slot = l * g;
            }
            if let Some(slot) = out_r.get_mut(i) {
                *slot = r * g;
            }
        }
    }

    fn reset(&mut self) {
        self.osc.reset();
    }

    fn adopt(&mut self, previous: &mut dyn ModuleRuntime) -> bool {
        let Some(previous) = same::<Self>(previous) else {
            return false;
        };
        let sr = self.osc.sample_rate();
        self.osc = previous.osc;
        self.osc.set_sample_rate(sr);
        self.bank = previous.bank;
        self.unison = previous.unison;
        true
    }
}
