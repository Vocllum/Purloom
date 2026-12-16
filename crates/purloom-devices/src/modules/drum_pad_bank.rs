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

impl DrumPadBank {
    fn pad_tail(&self, decay: f32) -> u64 {
        let seconds = 2.0 * f64::from(DrumMachine::FACTORY_MAX_T60_SECONDS) * f64::from(decay);
        (seconds * f64::from(self.rate)).ceil() as u64
    }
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

        let p_tune = io.param(TUNE_PARAM);
        let events = io.events_in(NOTES_PORT);
        if !events.is_empty() {
            self.machine
                .set_global_tuning(TUNE.clamp(io.ramp(p_tune, 0)));
        }
        for event in events {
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
        let p_drive = io.param(DRIVE_PARAM);

        let segment = io.segment();
        let frames = segment.frames as usize;
        let [out_l, out_r] = io.stereo_out(OUT_PORT);
        let update = |machine: &mut DrumMachine, i| {
            machine.set_master_gain(GAIN.clamp(segment.ramp(p_gain, i)));
            machine.set_global_tuning(TUNE.clamp(segment.ramp(p_tune, i)));
            machine.set_drive(DRIVE.clamp(segment.ramp(p_drive, i)));
        };
        if frames > 1
            && out_l.len() == frames
            && out_r.len() == frames
            && [p_gain, p_tune, p_drive]
                .iter()
                .all(|s| s.from.to_bits() == s.to.to_bits())
        {
            update(&mut self.machine, 0);
            self.machine.process(out_l, out_r);
            return;
        }

        for i in 0..frames {
            update(&mut self.machine, i);
            let [l, r] = self.machine.next_frame();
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
        self.pad_tail(self.decay)
    }

    fn tail_frames_with_controls(&self, maximum: &dyn Fn(usize) -> Option<f32>) -> u64 {
        self.pad_tail(maximum(DECAY_PARAM).map_or(self.decay, |peak| DECAY.clamp(peak)))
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

#[cfg(test)]
#[test]
fn drum_segments_match_single_frames_at_notes_and_ramps() {
    use crate::{Event, Rig};

    let def = def().unwrap();
    let render = |step| {
        let mut rig = Rig::new(&def.description, 48_000);
        rig.set_param(GAIN_PARAM, &[1.0, 0.42, 0.42, 1.0, 1.0]);
        rig.set_param(TUNE_PARAM, &[-0.0, 7.2, 7.2, -3.1, -3.1]);
        rig.set_param(DRIVE_PARAM, &[-0.0, 0.9, 0.9, f32::NAN, f32::NAN]);
        for (frame, key) in [(17, 36), (41, 46), (71, 42), (105, 37), (149, 46)] {
            rig.push_event(
                NOTES_PORT,
                Event {
                    frame,
                    kind: EventKind::NoteOn,
                    note: frame as u64,
                    key,
                    value: 0.83,
                },
            );
        }
        let mut module = rig.build(def.build);
        for _ in 0..320 / step {
            rig.run(module.as_mut(), step);
        }
        rig
    };
    let block = render(320);
    let scalar = render(1);
    for ch in 0..2 {
        let got = block.audio_out(OUT_PORT, ch);
        assert!(got[..17].iter().all(|x| x.to_bits() == 0));
        assert_ne!(got[17], 0.0);
        for (&a, &b) in got.iter().zip(scalar.audio_out(OUT_PORT, ch)) {
            assert_eq!(a.to_bits(), b.to_bits());
        }
    }
}
