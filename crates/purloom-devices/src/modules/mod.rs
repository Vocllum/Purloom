mod adsr;
mod audio_math;
mod drum_pad_bank;
mod feedback_delay;
mod fm_voice;
mod lowpass;
mod math;
mod note;
mod osc;
mod range;
mod sampler;
mod tap;
mod vca;
mod voice_sum;
mod wavetable_osc;
pub(crate) mod wrappers;

use std::any::Any;
use std::mem::size_of;

use crate::{
    Build, Caps, Dir, Domain, ModuleDef, ModuleDescription, ModuleRuntime, ParameterDefinition,
    ParameterError, ParameterId, ParameterSet, PortDesc, ScopeCap, Unit,
};

pub use sampler::{SAMPLER_KIND, SAMPLE_SLOT};
pub use tap::{tap_def, tap_reader, Tap, TapReader, TapSample, TAP_CAPACITY};

pub(crate) fn defs() -> Vec<ModuleDef> {
    let all = [
        note::def,
        osc::def,
        lowpass::def,
        vca::def,
        adsr::def,
        math::def,
        audio_math::def,
        feedback_delay::def,
        range::def,
        voice_sum::def,
        voice_sum::stereo_def,
        sampler::def,
        wavetable_osc::def,
        fm_voice::def,
        drum_pad_bank::def,
    ];
    all.iter().filter_map(|def| def()).collect()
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

fn audio_port(id: &str, name: &str, dir: Dir) -> Option<PortDesc> {
    port(id, name, Domain::Audio, dir, Unit::Unitless)
}

fn control_port(id: &str, name: &str, dir: Dir, unit: Unit) -> Option<PortDesc> {
    port(id, name, Domain::Control, dir, unit)
}

fn fallback(port: PortDesc) -> PortDesc {
    PortDesc {
        fallback: true,
        ..port
    }
}

fn describe<T>(
    kind: &'static str,
    scope: ScopeCap,
    cost: u32,
    ports: Vec<PortDesc>,
    params: Vec<Result<ParameterDefinition, ParameterError>>,
    build: fn(&Build<'_>) -> Box<dyn ModuleRuntime>,
) -> Option<ModuleDef> {
    let caps = Caps {
        scope,
        latency_frames: 0,
        cost,
        state_bytes: size_of::<T>() as u32,
    };
    let params = ParameterSet::new(params.into_iter().collect::<Result<_, _>>().ok()?).ok()?;
    Some(ModuleDef {
        description: ModuleDescription::new(kind, 1, ports, params, caps).ok()?,
        build,
    })
}

fn same<T: Any>(previous: &mut dyn ModuleRuntime) -> Option<&mut T> {
    previous.as_any_mut().downcast_mut::<T>()
}
