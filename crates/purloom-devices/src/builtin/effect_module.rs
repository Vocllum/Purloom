use std::mem;

use crate::modulator::CONTROL_FRAMES;
use crate::{
    Build, Caps, Dir, Domain, Io, ModuleDef, ModuleDescription, ModuleEntry, ModuleRuntime,
    ParamRamp, ParameterId, PortDesc, ScopeCap, Slope, StereoEffect, Unit,
};

const CHUNK: usize = CONTROL_FRAMES as usize;
const INPUT: usize = 0;
const OUTPUT: usize = 1;

/// Runs a `StereoEffect` as a module with Audio x2 ports `in` and `out`; `set_params` follows the parameters at ticks.
pub struct EffectModule<E: StereoEffect> {
    effect: E,
    fresh: E,
    actual: Box<[f32]>,
    ramp: Box<[Slope]>,
    scratch: [[f32; CHUNK]; 2],
}

impl<E: StereoEffect + Clone> EffectModule<E> {
    /// `values` are the actual parameter values the effect was built from.
    pub fn new(effect: E, values: &[f32]) -> Self {
        Self {
            fresh: effect.clone(),
            effect,
            actual: values.into(),
            ramp: values
                .iter()
                .map(|&value| Slope {
                    from: value,
                    to: value,
                })
                .collect(),
            scratch: [[0.0; CHUNK]; 2],
        }
    }

    fn follow_params(&mut self, io: &Io<'_>) {
        let mut changed = false;
        for (slot, slope) in self.actual.iter_mut().zip(io.slopes()) {
            changed |= slope.to.to_bits() != slot.to_bits();
            *slot = slope.to;
        }
        if changed {
            self.effect.set_params(&self.actual);
        }
    }
}

impl<E: StereoEffect + Clone + 'static> ModuleRuntime for EffectModule<E> {
    fn process(&mut self, io: &mut Io<'_>) {
        if io.tick().is_some() {
            self.follow_params(io);
        }
        let slopes = io.slopes();
        for (index, (slot, &actual)) in self.ramp.iter_mut().zip(self.actual.iter()).enumerate() {
            *slot = slopes.get(index).copied().unwrap_or(Slope {
                from: actual,
                to: actual,
            });
        }
        let (offset, length) = io.period_position();
        let frames = (0..2)
            .flat_map(|ch| [io.audio_in(INPUT, ch).len(), io.audio_out(OUTPUT, ch).len()])
            .max()
            .unwrap_or(0);
        let mut start = 0;
        while start < frames {
            let end = start + (frames - start).min(CHUNK);
            let len = end - start;
            for (ch, buffer) in self.scratch.iter_mut().enumerate() {
                match io.audio_in(INPUT, ch).get(start..end) {
                    Some(input) => buffer[..len].copy_from_slice(input),
                    None => buffer[..len].fill(0.0),
                }
            }
            let [left, right] = &mut self.scratch;
            let sc_chunk = io
                .sidechain_in()
                .and_then(|(sl, sr)| Some((sl.get(start..end)?, sr.get(start..end)?)));
            let ramp = ParamRamp {
                slopes: &self.ramp,
                offset: offset.saturating_add(start as u32),
                length,
            };
            self.effect
                .process_ramped(&mut left[..len], &mut right[..len], sc_chunk, &ramp);
            for (ch, buffer) in self.scratch.iter().enumerate() {
                if let Some(output) = io.audio_out(OUTPUT, ch).get_mut(start..end) {
                    output.copy_from_slice(&buffer[..len]);
                }
            }
            start = end;
        }
    }

    fn reset(&mut self) {
        self.effect.clone_from(&self.fresh);
        self.effect.set_params(&self.actual);
    }

    fn tail_frames(&self) -> u64 {
        self.effect.tail_frames()
    }

    fn latency_samples(&self) -> u32 {
        self.effect.latency_samples()
    }

    fn gain_reduction_db(&self) -> Option<f32> {
        self.effect.gain_reduction_db()
    }

    fn adopt(&mut self, previous: &mut dyn ModuleRuntime) -> bool {
        let Some(previous) = previous.as_any_mut().downcast_mut::<Self>() else {
            return false;
        };
        self.effect.adopt_memory(&mut previous.effect);
        for (to, from) in self.actual.iter_mut().zip(previous.actual.iter()) {
            *to = *from;
        }
        self.effect.set_params(&self.actual);
        true
    }
}

fn audio_port(id: &str, name: &str, dir: Dir) -> Option<PortDesc> {
    Some(PortDesc {
        id: ParameterId::new(id).ok()?,
        name: name.into(),
        domain: Domain::Audio,
        dir,
        unit: Unit::Unitless,
        channels: 2,
        fallback: false,
    })
}

pub(super) fn describe<E: StereoEffect + Clone + 'static>(
    entry: ModuleEntry,
    build: fn(&Build<'_>) -> Box<dyn ModuleRuntime>,
    cost: u32,
) -> Option<ModuleDef> {
    let ports = vec![
        audio_port("in", "Input", Dir::In)?,
        audio_port("out", "Output", Dir::Out)?,
    ];
    let caps = Caps {
        scope: ScopeCap::Either,
        latency_frames: 0,
        cost,
        state_bytes: mem::size_of::<EffectModule<E>>() as u32,
    };
    let description =
        ModuleDescription::new(entry.kind, entry.version, ports, entry.parameters, caps).ok()?;
    Some(ModuleDef { description, build })
}
