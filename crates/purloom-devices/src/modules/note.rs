use super::{audio_port, control_port, describe, port, same};
use crate::Dir::{In, Out};
use crate::ScopeCap::Voice;
use crate::{
    Build, Curve, Domain, EventKind, Io, ModuleDef, ModuleRuntime, ParameterDefinition,
    ParameterError, ParameterId, ParameterSpec, Unit,
};

const EVENTS: usize = 0;
const PITCH: usize = 1;
const VELOCITY: usize = 2;
const GATE: usize = 3;
const MAX_PITCH_BEND_SEMITONES: f32 = 48.0;

pub(super) fn def() -> Option<ModuleDef> {
    let ports = vec![
        port("events", "Events", Domain::Event, In, Unit::Unitless)?,
        control_port("pitch", "Pitch", Out, Unit::Semitones)?,
        control_port("velocity", "Velocity", Out, Unit::Unitless)?,
        audio_port("gate", "Gate", Out)?,
    ];
    describe::<Note>("purloom.note", Voice, 2, ports, vec![voices()], build)
}

fn voices() -> Result<ParameterDefinition, ParameterError> {
    let spec = ParameterSpec::new(1.0, 64.0, 8.0, Curve::Stepped { levels: 64 }, false)?;
    let id = ParameterId::new("voices")?;
    Ok(ParameterDefinition::new(id, "Voices", Unit::Unitless, spec)?.rebuilds())
}

fn build(_: &Build<'_>) -> Box<dyn ModuleRuntime> {
    Box::new(Note::default())
}

fn sanitize_unit(value: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(0.0, 1.0)
    }
}

fn sanitize_pitch_bend_semitones(cents: f32) -> f32 {
    if !cents.is_finite() {
        return 0.0;
    }
    let semitones = (cents / 100.0).clamp(-MAX_PITCH_BEND_SEMITONES, MAX_PITCH_BEND_SEMITONES);
    if semitones == 0.0 {
        0.0
    } else {
        semitones
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct NoteMpeState {
    pub(crate) pitch_bend_semitones: f32,
    pub(crate) timbre: f32,
    pub(crate) pressure: f32,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Note {
    key: u8,
    velocity: f32,
    mpe: NoteMpeState,
    gate: bool,
}

#[allow(dead_code)]
impl Note {
    pub(crate) fn mpe_state(&self) -> NoteMpeState {
        self.mpe
    }

    pub(crate) fn pitch_bend_semitones(&self) -> f32 {
        self.mpe.pitch_bend_semitones
    }

    pub(crate) fn timbre(&self) -> f32 {
        self.mpe.timbre
    }

    pub(crate) fn pressure(&self) -> f32 {
        self.mpe.pressure
    }
}

impl ModuleRuntime for Note {
    fn process(&mut self, io: &mut Io<'_>) {
        let was_high = self.gate;
        let mut retrigger = false;
        for event in io.events_in(EVENTS) {
            match event.kind {
                EventKind::NoteOn => {
                    self.key = event.key;
                    self.velocity = sanitize_unit(event.value);
                    self.mpe = NoteMpeState::default();
                    self.gate = true;
                    retrigger = was_high;
                }
                EventKind::NoteOff => self.gate = false,
                EventKind::PitchBend => {
                    self.mpe.pitch_bend_semitones = sanitize_pitch_bend_semitones(event.value);
                }
                EventKind::Timbre => {
                    self.mpe.timbre = sanitize_unit(event.value);
                }
                EventKind::Pressure => {
                    self.mpe.pressure = sanitize_unit(event.value);
                }
                EventKind::Sustain
                | EventKind::AllNotesOff
                | EventKind::AllSoundOff
                | EventKind::Trigger => {}
            }
        }
        io.control_out(PITCH, f32::from(self.key) + self.mpe.pitch_bend_semitones);
        io.control_out(VELOCITY, self.velocity);
        let gate = io.audio_out(GATE, 0);
        gate.fill(if self.gate { 1.0 } else { 0.0 });
        if let (true, Some(first)) = (retrigger, gate.first_mut()) {
            *first = 0.0;
        }
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn active(&self) -> bool {
        self.gate
    }

    fn adopt(&mut self, previous: &mut dyn ModuleRuntime) -> bool {
        let Some(previous) = same::<Self>(previous) else {
            return false;
        };
        *self = *previous;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Event, EventBuf, Frame, PortIn, PortOut, Slope};

    fn make_note() -> Box<dyn ModuleRuntime> {
        let def = def().expect("purloom.note def");
        (def.build)(&Build {
            rate: 48_000,
            values: &[8.0],
            instance: 0,
            voice: 0,
            assets: &[],
        })
    }

    fn ev(kind: EventKind, key: u8, value: f32) -> Event {
        Event {
            frame: 0,
            kind,
            note: u64::from(key),
            key,
            value,
        }
    }

    fn run_block(module: &mut dyn ModuleRuntime, events: &[Event]) -> (f32, f32, Vec<f32>) {
        const FRAMES: usize = 32;
        let silent = PortIn {
            audio: [&[], &[]],
            control: Slope::default(),
            events: &[],
        };
        let ins = [PortIn { events, ..silent }, silent, silent, silent];
        let mut audio = vec![[vec![0.0; FRAMES], vec![0.0; FRAMES]]; 4];
        let mut out_events = [
            EventBuf::new(4),
            EventBuf::new(4),
            EventBuf::new(4),
            EventBuf::new(4),
        ];
        let (pitch, velocity) = {
            let mut outs: Vec<PortOut<'_>> = audio
                .iter_mut()
                .zip(out_events.iter_mut())
                .map(|([l, r], ev)| PortOut {
                    audio: [l, r],
                    control: 0.0,
                    events: ev,
                })
                .collect();
            let frame = Frame {
                frames: FRAMES as u32,
                offset: 0,
                length: FRAMES as u32,
                tick: None,
                grid: 0,
            };
            let params = [Slope::default()];
            let mut io = Io::new(frame, &ins, &mut outs, &params);
            module.process(&mut io);
            (io.control_written(PITCH), io.control_written(VELOCITY))
        };
        (pitch, velocity, audio[GATE][0].clone())
    }

    #[test]
    fn pitch_bend_shifts_pitch_in_semitones_and_sanitizes_bounds() {
        let mut module = make_note();
        let (pitch, vel, gate) = run_block(module.as_mut(), &[ev(EventKind::NoteOn, 60, 0.8)]);
        assert_eq!(pitch, 60.0);
        assert_eq!(vel, 0.8);
        assert_eq!(gate[0], 1.0);

        let (pitch, _, _) = run_block(module.as_mut(), &[ev(EventKind::PitchBend, 60, 200.0)]);
        assert!((pitch - 62.0).abs() < 1e-6);

        let (pitch, _, _) = run_block(module.as_mut(), &[ev(EventKind::PitchBend, 60, -150.0)]);
        assert!((pitch - 58.5).abs() < 1e-6);

        let (pitch, _, _) = run_block(module.as_mut(), &[ev(EventKind::PitchBend, 60, 10_000.0)]);
        assert!((pitch - 108.0).abs() < 1e-6);

        let (pitch, _, _) = run_block(module.as_mut(), &[ev(EventKind::PitchBend, 60, -10_000.0)]);
        assert!((pitch - 12.0).abs() < 1e-6);

        let (pitch, _, _) = run_block(module.as_mut(), &[ev(EventKind::PitchBend, 60, f32::NAN)]);
        assert_eq!(pitch, 60.0);

        let (pitch, _, _) = run_block(
            module.as_mut(),
            &[ev(EventKind::PitchBend, 60, f32::INFINITY)],
        );
        assert_eq!(pitch, 60.0);
    }

    #[test]
    fn timbre_and_pressure_store_clamped_state_hold_on_note_off_and_reset_on_new_note() {
        let mut module = make_note();
        let (pitch, _, _) = run_block(
            module.as_mut(),
            &[
                ev(EventKind::NoteOn, 64, 0.5),
                ev(EventKind::PitchBend, 64, 100.0),
                ev(EventKind::Timbre, 64, 0.4),
                ev(EventKind::Pressure, 64, 0.75),
            ],
        );
        assert!((pitch - 65.0).abs() < 1e-6);
        let note = module.as_mut().as_any_mut().downcast_mut::<Note>().unwrap();
        assert!((note.pitch_bend_semitones() - 1.0).abs() < 1e-6);
        assert!((note.timbre() - 0.4).abs() < 1e-6);
        assert!((note.pressure() - 0.75).abs() < 1e-6);

        run_block(
            module.as_mut(),
            &[
                ev(EventKind::Timbre, 64, 2.5),
                ev(EventKind::Pressure, 64, -0.5),
            ],
        );
        let note = module.as_mut().as_any_mut().downcast_mut::<Note>().unwrap();
        assert_eq!(note.timbre(), 1.0);
        assert_eq!(note.pressure(), 0.0);

        run_block(
            module.as_mut(),
            &[
                ev(EventKind::Timbre, 64, 0.6),
                ev(EventKind::Pressure, 64, 0.85),
                ev(EventKind::NoteOff, 64, 0.0),
            ],
        );
        let (pitch, _, gate) = run_block(module.as_mut(), &[]);
        assert_eq!(gate[0], 0.0);
        assert!((pitch - 65.0).abs() < 1e-6);
        let note = module.as_mut().as_any_mut().downcast_mut::<Note>().unwrap();
        assert!((note.timbre() - 0.6).abs() < 1e-6);
        assert!((note.pressure() - 0.85).abs() < 1e-6);

        // Fresh NoteOn clears previous voice MPE state cleanly.
        let (pitch, _, gate) = run_block(module.as_mut(), &[ev(EventKind::NoteOn, 67, 0.9)]);
        assert_eq!(gate[0], 1.0);
        assert_eq!(pitch, 67.0);
        let note = module.as_mut().as_any_mut().downcast_mut::<Note>().unwrap();
        assert_eq!(note.mpe_state(), NoteMpeState::default());
    }

    #[test]
    fn mpe_state_survives_adopt_and_clears_on_reset() {
        let mut prev = make_note();
        run_block(
            prev.as_mut(),
            &[
                ev(EventKind::NoteOn, 60, 0.7),
                ev(EventKind::PitchBend, 60, 300.0),
                ev(EventKind::Timbre, 60, 0.65),
                ev(EventKind::Pressure, 60, 0.9),
            ],
        );

        let mut next = make_note();
        assert!(next.adopt(&mut *prev));
        let (pitch, _, gate) = run_block(next.as_mut(), &[]);
        assert_eq!(gate[0], 1.0);
        assert!((pitch - 63.0).abs() < 1e-6);
        let note = next.as_mut().as_any_mut().downcast_mut::<Note>().unwrap();
        assert!((note.pitch_bend_semitones() - 3.0).abs() < 1e-6);
        assert!((note.timbre() - 0.65).abs() < 1e-6);
        assert!((note.pressure() - 0.9).abs() < 1e-6);

        next.reset();
        let note = next.as_mut().as_any_mut().downcast_mut::<Note>().unwrap();
        assert_eq!(note.mpe_state(), NoteMpeState::default());
        assert!(!next.active());
    }
}
