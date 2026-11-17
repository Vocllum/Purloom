use std::iter;
use std::mem;

use crate::modulator::{Polarity, Rate};
use crate::{
    Build, Caps, Curve, Dir, Domain, Io, ModuleDef, ModuleDescription, ModuleRuntime,
    ParameterDefinition, ParameterId, ParameterSet, ParameterSpec, PortDesc, ScopeCap, Unit,
};

mod follower;
mod lfo;
mod macro_;
mod random;
mod step;

const RATE: usize = 0;
const SYNC: usize = 1;
const BEATS: usize = 2;

pub(crate) fn defs() -> Vec<ModuleDef> {
    [
        lfo::def(),
        random::def(),
        step::def(),
        macro_::def(),
        follower::def(),
    ]
    .into_iter()
    .flatten()
    .collect()
}

trait Source: Copy + Send + 'static {
    const COUNT: usize;
    const OUT: usize = 0;

    fn create(build: &Build<'_>) -> Self;
    fn configure(&mut self, values: &[f32]);
    fn drive(&mut self, io: &Io<'_>);
    fn output(&self) -> f32;
    fn restart(&mut self);

    fn adopt(&mut self, previous: &mut Self) {
        mem::swap(self, previous);
    }
}

struct Wrapper<S> {
    source: S,
    rate: u32,
    values: Box<[f32]>,
}

impl<S: Source> Wrapper<S> {
    fn build(build: &Build<'_>) -> Box<dyn ModuleRuntime> {
        let values: Box<[f32]> = build
            .values
            .iter()
            .copied()
            .chain(iter::repeat(0.0))
            .take(S::COUNT)
            .collect();
        let mut source = S::create(build);
        source.configure(&values);
        Box::new(Self {
            source,
            rate: build.rate,
            values,
        })
    }

    // Real-time: copies and compares at most `S::COUNT` values and never allocates.
    fn follow(&mut self, io: &Io<'_>) {
        let mut changed = false;
        for (index, slot) in self.values.iter_mut().enumerate() {
            let to = io.param(index).to;
            changed |= to.to_bits() != slot.to_bits();
            *slot = to;
        }
        if changed {
            self.source.configure(&self.values);
        }
    }
}

impl<S: Source> ModuleRuntime for Wrapper<S> {
    fn process(&mut self, io: &mut Io<'_>) {
        if io.tick().is_some() {
            self.follow(io);
        }
        self.source.drive(io);
        io.control_out(S::OUT, self.source.output());
    }

    fn reset(&mut self) {
        self.source.restart();
    }

    fn adopt(&mut self, previous: &mut dyn ModuleRuntime) -> bool {
        let Some(previous) = previous.as_any_mut().downcast_mut::<Self>() else {
            return false;
        };
        if previous.rate != self.rate {
            return false;
        }
        self.source.adopt(&mut previous.source);
        self.source.configure(&self.values);
        true
    }
}

fn at(values: &[f32], index: usize) -> f32 {
    values.get(index).copied().unwrap_or(0.0)
}

fn level(value: f32, top: usize) -> usize {
    (value.round() as i64).clamp(0, top as i64) as usize
}

fn polarity(value: f32) -> Polarity {
    if level(value, 1) == 1 {
        Polarity::Bipolar
    } else {
        Polarity::Unipolar
    }
}

fn rate(values: &[f32]) -> Rate {
    if level(at(values, SYNC), 1) == 1 {
        Rate::Beats(at(values, BEATS))
    } else {
        Rate::Hz(at(values, RATE))
    }
}

fn param(
    id: &str,
    name: &str,
    unit: Unit,
    (min, max, default): (f32, f32, f32),
    curve: Curve,
) -> Option<ParameterDefinition> {
    let spec = ParameterSpec::new(min, max, default, curve, true).ok()?;
    ParameterDefinition::new(ParameterId::new(id).ok()?, name, unit, spec).ok()
}

fn switch(id: &str, name: &str, default: f32) -> Option<ParameterDefinition> {
    let levels = Curve::Stepped { levels: 2 };
    param(id, name, Unit::Unitless, (0.0, 1.0, default), levels)
}

fn timing() -> Option<Vec<ParameterDefinition>> {
    Some(vec![
        param(
            "rate",
            "Rate",
            Unit::Hertz,
            (0.01, 50.0, 1.0),
            Curve::Exponential,
        )?,
        switch("sync", "Tempo sync", 0.0)?,
        param(
            "beats",
            "Cycle length",
            Unit::Beats,
            (0.0625, 64.0, 1.0),
            Curve::Exponential,
        )?,
    ])
}

fn port(id: &str, name: &str, domain: Domain, dir: Dir, unit: Unit) -> Option<PortDesc> {
    Some(PortDesc {
        id: ParameterId::new(id).ok()?,
        name: name.into(),
        domain,
        dir,
        unit,
        channels: 1,
        fallback: false,
    })
}

fn describe<S: Source>(
    kind: &'static str,
    ports: Vec<PortDesc>,
    params: Vec<ParameterDefinition>,
    scope: ScopeCap,
    cost: u32,
) -> Option<ModuleDef> {
    let caps = Caps {
        scope,
        latency_frames: 0,
        cost,
        state_bytes: (mem::size_of::<Wrapper<S>>() + S::COUNT * mem::size_of::<f32>()) as u32,
    };
    let description =
        ModuleDescription::new(kind, 1, ports, ParameterSet::new(params).ok()?, caps).ok()?;
    Some(ModuleDef {
        description,
        build: Wrapper::<S>::build,
    })
}
