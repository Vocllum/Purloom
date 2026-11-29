use purloom_dsp::sample_rate::validated;
use purloom_dsp::DrumMachine;

use super::{audio_port, describe, port, same};
use crate::builtin::Range;
use crate::Dir::{In, Out};
use crate::ScopeCap::Global;
use crate::{Build, Curve, Domain, EventKind, Io, ModuleDef, ModuleRuntime, Unit};

const GAIN: Range = Range::new(0.0, 2.0, 1.0);
const TUNE: Range = Range::new(-12.0, 12.0, 0.0);
const DECAY: Range = Range::new(0.25, 2.0, 1.0);
const TONE: Range = Range::new(0.0, 1.0, 0.5);
const DRIVE: Range = Range::new(0.0, 1.0, 0.15);

const NOTES_PORT: usize = 0;
const OUT_PORT: usize = 1;

const GAIN_PARAM: usize = 0;
const TUNE_PARAM: usize = 1;
const DECAY_PARAM: usize = 2;
const TONE_PARAM: usize = 3;
const DRIVE_PARAM: usize = 4;

pub(super) fn def() -> Option<ModuleDef> {
    let mut out = audio_port("out", "Output", Out)?;
    out.channels = 2;
    let ports = vec![
        port("notes", "Notes", Domain::Event, In, Unit::Unitless)?,
        out,
    ];
    let params = vec![
        GAIN.definition("gain", "Gain", Unit::Unitless, Curve::Linear),
        TUNE.definition("tune", "Tune", Unit::Semitones, Curve::Linear),
        DECAY.definition("decay", "Decay", Unit::Unitless, Curve::Exponential),
        TONE.definition("tone", "Tone", Unit::Unitless, Curve::Linear),
        DRIVE.definition("drive", "Drive", Unit::Unitless, Curve::Linear),
    ];
    describe::<DrumPadBank>("purloom.drum-pad-bank", Global, 80, ports, params, build)
}

fn build(build: &Build<'_>) -> Box<dyn ModuleRuntime> {
    let sr = validated(build.rate as f32);
    let mut machine = DrumMachine::new(sr);
    let decay = DECAY.pick(build.values, DECAY_PARAM);
    machine.set_master_gain(GAIN.pick(build.values, GAIN_PARAM));
    machine.set_global_tuning(TUNE.pick(build.values, TUNE_PARAM));
    machine.set_global_decay(decay);
    machine.set_global_tone(TONE.pick(build.values, TONE_PARAM));
    machine.set_drive(DRIVE.pick(build.values, DRIVE_PARAM));
    Box::new(DrumPadBank {
        machine,
        rate: sr,
        decay,
    })
}

struct DrumPadBank {
    machine: DrumMachine,
    rate: f32,
    decay: f32,
}

impl ModuleRuntime for DrumPadBank {
    fn process(&mut self, io: &mut Io<'_>) {
        if io.tick().is_some() {
            let decay = DECAY.clamp(io.param(DECAY_PARAM).to);
            let tone = TONE.clamp(io.param(TONE_PARAM).to);
            self.decay = decay;
            self.machine.set_global_decay(decay);
            self.machine.set_global_tone(tone);
        }

        for event in io.events_in(NOTES_PORT) {
            match event.kind {
                EventKind::NoteOn => {
                    let vel = if event.value.is_finite() {
                        event.value.clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    self.machine.trigger_note(event.key, vel);
                }
                EventKind::Trigger => {
                    self.machine.trigger_pad(0, 1.0);
                }
                EventKind::AllSoundOff => {
                    self.machine.all_sound_off();
                }
                _ => {}
            }
        }

        let p_gain = io.param(GAIN_PARAM);
        let p_tune = io.param(TUNE_PARAM);
        let p_drive = io.param(DRIVE_PARAM);

        for i in 0..io.frames() {
            self.machine.set_master_gain(GAIN.clamp(io.ramp(p_gain, i)));
            self.machine
                .set_global_tuning(TUNE.clamp(io.ramp(p_tune, i)));
            self.machine.set_drive(DRIVE.clamp(io.ramp(p_drive, i)));

            let [l, r] = self.machine.next_frame();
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
        self.machine.reset();
    }

    fn tail_frames(&self) -> u64 {
        (1.5 * f64::from(self.decay) * f64::from(self.rate)).ceil() as u64
    }

    fn active(&self) -> bool {
        self.machine.is_active()
    }

    fn adopt(&mut self, previous: &mut dyn ModuleRuntime) -> bool {
        let Some(previous) = same::<Self>(previous) else {
            return false;
        };
        let sr = self.rate;
        self.machine = previous.machine;
        self.machine.set_sample_rate(sr);
        self.decay = previous.decay;
        true
    }
}
