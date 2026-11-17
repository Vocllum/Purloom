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

#[derive(Clone, Copy, Default)]
struct Note {
    key: u8,
    velocity: f32,
    gate: bool,
}

impl ModuleRuntime for Note {
    fn process(&mut self, io: &mut Io<'_>) {
        let was_high = self.gate;
        let mut retrigger = false;
        for event in io.events_in(EVENTS) {
            match event.kind {
                EventKind::NoteOn => {
                    let velocity = if event.value.is_nan() {
                        0.0
                    } else {
                        event.value
                    };
                    (self.key, self.velocity, self.gate) =
                        (event.key, velocity.clamp(0.0, 1.0), true);
                    retrigger = was_high;
                }
                EventKind::NoteOff => self.gate = false,
                _ => {}
            }
        }
        io.control_out(PITCH, f32::from(self.key));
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
