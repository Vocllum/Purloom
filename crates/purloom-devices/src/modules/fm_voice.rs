use purloom_dsp::sample_rate::validated;
use purloom_dsp::{FmAlgorithm, FmOperatorParams, FmVoice};

use super::{audio_port, control_port, describe, fallback, same};
use crate::builtin::Range;
use crate::Dir::{In, Out};
use crate::ScopeCap::Either;
use crate::{Build, Curve, Io, ModuleDef, ModuleRuntime, Unit};

const ALGORITHM: Range = Range::new(0.0, 5.0, 2.0);
const MOD_INDEX: Range = Range::new(0.0, 1.0, 0.45);
const FEEDBACK: Range = Range::new(0.0, 1.0, 0.15);
const RATIO2: Range = Range::new(0.5, 8.0, 2.0);
const RATIO3: Range = Range::new(0.5, 8.0, 3.0);
const RATIO4: Range = Range::new(0.5, 8.0, 4.0);
const ATTACK: Range = Range::new(0.001, 5.0, 0.005);
const DECAY: Range = Range::new(0.005, 5.0, 0.35);
const RELEASE: Range = Range::new(0.005, 5.0, 0.3);
const VELOCITY: Range = Range::new(0.0, 1.0, 0.85);

const PITCH_PORT: usize = 0;
const GATE_PORT: usize = 1;
const VELOCITY_PORT: usize = 2;
const OUT_PORT: usize = 3;

const ALG_PARAM: usize = 0;
const MOD_INDEX_PARAM: usize = 1;
const FEEDBACK_PARAM: usize = 2;
const RATIO2_PARAM: usize = 3;
const RATIO3_PARAM: usize = 4;
const RATIO4_PARAM: usize = 5;
const ATTACK_PARAM: usize = 6;
const DECAY_PARAM: usize = 7;
const RELEASE_PARAM: usize = 8;
const VELOCITY_PARAM: usize = 9;

const GATE_THRESHOLD: f32 = 0.5;
const SEMITONES: (f64, f64) = (-200.0, 400.0);

pub(super) fn def() -> Option<ModuleDef> {
    let mut out = audio_port("out", "Output", Out)?;
    out.channels = 2;
    let ports = vec![
        control_port("pitch", "Pitch", In, Unit::Semitones)?,
        audio_port("gate", "Gate", In)?,
        fallback(audio_port("velocity", "Velocity", In)?),
        out,
    ];
    let params = vec![
        ALGORITHM.definition(
            "algorithm",
            "Algorithm",
            Unit::Unitless,
            Curve::Stepped { levels: 6 },
        ),
        MOD_INDEX.definition("mod_index", "FM Index", Unit::Unitless, Curve::Linear),
        FEEDBACK.definition("feedback", "Feedback", Unit::Unitless, Curve::Linear),
        RATIO2.definition("ratio2", "Op 2 Ratio", Unit::Unitless, Curve::Linear),
        RATIO3.definition("ratio3", "Op 3 Ratio", Unit::Unitless, Curve::Linear),
        RATIO4.definition("ratio4", "Op 4 Ratio", Unit::Unitless, Curve::Linear),
        ATTACK.definition("attack", "Attack", Unit::Seconds, Curve::Exponential),
        DECAY.definition("decay", "Decay", Unit::Seconds, Curve::Exponential),
        RELEASE.definition("release", "Release", Unit::Seconds, Curve::Exponential),
        VELOCITY.definition("velocity", "Velocity", Unit::Unitless, Curve::Linear),
    ];
    describe::<FmVoiceModule>("purloom.fm-voice", Either, 64, ports, params, build)
}

fn build(build: &Build<'_>) -> Box<dyn ModuleRuntime> {
    let sr = validated(build.rate as f32);
    let mut module = FmVoiceModule {
        voice: FmVoice::new(sr),
        rate: sr,
        gate: false,
        algorithm: ALGORITHM.pick(build.values, ALG_PARAM).round() as usize,
        mod_index: MOD_INDEX.pick(build.values, MOD_INDEX_PARAM),
        ratios: [
            RATIO2.pick(build.values, RATIO2_PARAM),
            RATIO3.pick(build.values, RATIO3_PARAM),
            RATIO4.pick(build.values, RATIO4_PARAM),
        ],
        env: [
            ATTACK.pick(build.values, ATTACK_PARAM),
            DECAY.pick(build.values, DECAY_PARAM),
            RELEASE.pick(build.values, RELEASE_PARAM),
        ],
    };
    module
        .voice
        .set_feedback(FEEDBACK.pick(build.values, FEEDBACK_PARAM));
    module.apply_operators();
    Box::new(module)
}

struct FmVoiceModule {
    voice: FmVoice,
    rate: f32,
    gate: bool,
    algorithm: usize,
    mod_index: f32,
    ratios: [f32; 3],
    env: [f32; 3],
}

fn semitones_to_hz(semitones: f64) -> f32 {
    let clamped = if semitones.is_finite() {
        semitones.clamp(SEMITONES.0, SEMITONES.1)
    } else {
        0.0
    };
    (440.0 * ((clamped - 69.0) / 12.0).exp2()) as f32
}

impl FmVoiceModule {
    fn apply_operators(&mut self) {
        let alg = FmAlgorithm::from_index(self.algorithm);
        self.voice.set_algorithm(alg);
        let [attack, decay, release] = self.env;
        let mod_decay = (decay * 0.7).max(0.005);
        let mod_release = (release * 0.7).max(0.005);
        let idx = self.mod_index;

        let carrier_mask = match alg {
            FmAlgorithm::SerialStack => [true, false, false, false],
            FmAlgorithm::ParallelCarriers => [true, true, true, true],
            FmAlgorithm::DualPairs => [true, false, true, false],
            FmAlgorithm::BranchModulators => [true, false, false, false],
            FmAlgorithm::StackPlusCarrier => [true, true, false, false],
            FmAlgorithm::ModulatorFan => [true, true, true, false],
        };

        let ratios = [1.0, self.ratios[0], self.ratios[1], self.ratios[2]];
        let detunes = [0.0, 0.0, 0.35, -0.35];
        for i in 0..4 {
            let is_carrier = carrier_mask[i];
            let params = FmOperatorParams {
                ratio: ratios[i],
                detune_hz: detunes[i],
                level: if is_carrier { 1.0 } else { idx },
                attack: if is_carrier {
                    attack
                } else {
                    (attack * 0.5).max(0.001)
                },
                decay: if is_carrier { decay } else { mod_decay },
                sustain: if is_carrier { 0.65 } else { 0.25 },
                release: if is_carrier { release } else { mod_release },
            };
            self.voice.set_operator(i, params);
        }
    }
}

impl ModuleRuntime for FmVoiceModule {
    fn process(&mut self, io: &mut Io<'_>) {
        if io.tick().is_some() {
            let alg = ALGORITHM.clamp(io.param(ALG_PARAM).to).round() as usize;
            let mod_index = MOD_INDEX.clamp(io.param(MOD_INDEX_PARAM).to);
            let ratios = [
                RATIO2.clamp(io.param(RATIO2_PARAM).to),
                RATIO3.clamp(io.param(RATIO3_PARAM).to),
                RATIO4.clamp(io.param(RATIO4_PARAM).to),
            ];
            let env = [
                ATTACK.clamp(io.param(ATTACK_PARAM).to),
                DECAY.clamp(io.param(DECAY_PARAM).to),
                RELEASE.clamp(io.param(RELEASE_PARAM).to),
            ];
            if alg != self.algorithm
                || mod_index != self.mod_index
                || ratios != self.ratios
                || env != self.env
            {
                self.algorithm = alg;
                self.mod_index = mod_index;
                self.ratios = ratios;
                self.env = env;
                self.apply_operators();
            }
        }

        let pitch = io.control_in(PITCH_PORT);
        let gate_in = io.audio_in(GATE_PORT, 0);
        let vel_in = io.audio_in(VELOCITY_PORT, 0);
        let p_fb = io.param(FEEDBACK_PARAM);
        let p_vel = io.param(VELOCITY_PARAM);

        for i in 0..io.frames() {
            let hz = semitones_to_hz(f64::from(io.ramp(pitch, i)));
            let fb = FEEDBACK.clamp(io.ramp(p_fb, i));
            let vel = vel_in
                .get(i)
                .copied()
                .map(|v| VELOCITY.clamp(v))
                .unwrap_or_else(|| VELOCITY.clamp(io.ramp(p_vel, i)));
            let high = gate_in.get(i).is_some_and(|&g| g >= GATE_THRESHOLD);

            self.voice.set_feedback(fb);
            self.voice.set_frequency(hz);
            self.voice.set_velocity(vel);

            if high != self.gate {
                if high {
                    self.voice.note_on(hz, vel);
                } else {
                    self.voice.note_off();
                }
                self.gate = high;
            }

            let [l, r] = self.voice.next_frame();
            let [out_l, out_r] = io.stereo_out(OUT_PORT);
            if let Some(slot) = out_l.get_mut(i) {
                *slot = l;
            }
            if let Some(slot) = out_r.get_mut(i) {
                *slot = r;
            }
        }
    }

    fn reset(&mut self) {
        self.voice.reset();
        self.gate = false;
    }

    fn tail_frames(&self) -> u64 {
        (2.0 * f64::from(self.env[2]) * f64::from(self.rate)).ceil() as u64
    }

    fn active(&self) -> bool {
        self.gate || self.voice.is_active()
    }

    fn adopt(&mut self, previous: &mut dyn ModuleRuntime) -> bool {
        let Some(previous) = same::<Self>(previous) else {
            return false;
        };
        let sr = self.rate;
        self.voice = previous.voice;
        self.voice.set_sample_rate(sr);
        self.gate = previous.gate;
        self.algorithm = previous.algorithm;
        self.mod_index = previous.mod_index;
        self.ratios = previous.ratios;
        self.env = previous.env;
        self.apply_operators();
        true
    }
}
