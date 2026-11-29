use std::mem::size_of;

use super::Range;
use crate::{
    Build, Caps, Curve, Dir, Domain, EventKind, Io, ModuleDef, ModuleDescription, ModuleRuntime,
    ParameterId, ParameterSet, PortDesc, ScopeCap, Unit,
};

const LOW: Range = Range::new(0.0, 127.0, 0.0);
const HIGH: Range = Range::new(0.0, 127.0, 127.0);
const EVENTS: usize = 0;
const OUT: usize = 1;
const TABLE: usize = 128;

pub(super) fn def() -> Option<ModuleDef> {
    let port = |id: &str, name: &str, dir| {
        Some(PortDesc {
            id: ParameterId::new(id).ok()?,
            name: name.into(),
            domain: Domain::Event,
            dir,
            unit: Unit::Unitless,
            channels: 1,
            fallback: false,
        })
    };
    let ports = vec![
        port("events", "Events", Dir::In)?,
        port("out", "Out", Dir::Out)?,
    ];
    let keys = |range: Range, id, name| {
        range.definition(id, name, Unit::Unitless, Curve::Stepped { levels: 128 })
    };
    let params = vec![keys(LOW, "low", "Low key"), keys(HIGH, "high", "High key")];
    let params = ParameterSet::new(params.into_iter().collect::<Result<_, _>>().ok()?).ok()?;
    let caps = Caps {
        scope: ScopeCap::Either,
        latency_frames: 0,
        cost: 1,
        state_bytes: size_of::<KeyFilter>() as u32,
    };
    Some(ModuleDef {
        description: ModuleDescription::new("purloom.keyfilter", 1, ports, params, caps).ok()?,
        build,
    })
}

fn build(_: &Build<'_>) -> Box<dyn ModuleRuntime> {
    Box::new(KeyFilter {
        passed: [0; TABLE],
        count: 0,
    })
}

#[derive(Clone, Copy)]
struct KeyFilter {
    passed: [u64; TABLE],
    count: usize,
}

impl KeyFilter {
    fn held(&self) -> &[u64] {
        self.passed.get(..self.count).unwrap_or_default()
    }

    fn remember(&mut self, note: u64) -> bool {
        if self.held().contains(&note) {
            return true;
        }
        match self.passed.get_mut(self.count) {
            Some(slot) => {
                *slot = note;
                self.count += 1;
                true
            }
            None => false,
        }
    }

    fn forget(&mut self, note: u64) -> bool {
        let Some(at) = self.held().iter().position(|&held| held == note) else {
            return false;
        };
        self.count -= 1;
        self.passed[at] = self.passed[self.count];
        true
    }
}

impl ModuleRuntime for KeyFilter {
    fn process(&mut self, io: &mut Io<'_>) {
        let low = LOW.clamp(io.param(0).to).round() as i32;
        let high = HIGH.clamp(io.param(1).to).round() as i32;
        for event in io.events_in(EVENTS) {
            let pass = match event.kind {
                EventKind::NoteOn => {
                    (low..=high).contains(&i32::from(event.key)) && self.remember(event.note)
                }
                EventKind::NoteOff => self.forget(event.note),
                EventKind::Sustain => true,
                EventKind::AllNotesOff | EventKind::AllSoundOff => {
                    self.count = 0;
                    true
                }
                EventKind::PitchBend | EventKind::Timbre | EventKind::Pressure => {
                    self.held().contains(&event.note)
                }
                EventKind::Trigger => false,
            };
            if pass {
                io.event_out(OUT, *event);
            }
        }
    }

    fn reset(&mut self) {
        self.count = 0;
    }

    fn adopt(&mut self, previous: &mut dyn ModuleRuntime) -> bool {
        let Some(previous) = previous.as_any_mut().downcast_mut::<Self>() else {
            return false;
        };
        *self = *previous;
        true
    }
}
