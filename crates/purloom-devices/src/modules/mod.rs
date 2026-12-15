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

const TUNE: crate::builtin::Range = crate::builtin::Range::new(-24.0, 24.0, 0.0);

fn pitch_hz(frame: crate::Frame, pitch: crate::Slope, tune: crate::Slope) -> impl Fn(usize) -> f64 {
    let at = move |i| {
        let note = f64::from(frame.ramp(pitch, i)) + f64::from(TUNE.clamp(frame.ramp(tune, i)));
        let semitones = if note.is_finite() {
            note.clamp(-200.0, 400.0)
        } else {
            0.0
        };
        440.0 * ((semitones - 69.0) / 12.0).exp2()
    };
    let held = (pitch.from.to_bits() == pitch.to.to_bits()
        && tune.from.to_bits() == tune.to.to_bits())
    .then(|| at(0));
    move |i| held.unwrap_or_else(|| at(i))
}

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

#[cfg(test)]
mod pitch_tests {
    use super::*;
    use crate::{Frame, Io, Slope};

    #[test]
    fn pitch_cuts_preserve_held_notes_glides_and_hostile_values() {
        let steps = [
            (69.0, 69.0),
            (39.0, 82.0),
            (65.0, f32::from_bits(65.0_f32.to_bits() + 1)),
            (0.0, -0.0),
            (f32::NAN, 1.0),
            (f32::NEG_INFINITY, 70.0),
            (-200.0, 400.0),
        ];
        for (start, end) in steps {
            for (a, b) in [
                (0.0, 0.0),
                (2.25, 2.25),
                (4.0, -3.0),
                (f32::NAN, 1.0),
                (-40.0, 40.0),
            ] {
                for (off, len) in [(0, 32), (0, 11), (11, 20), (31, 1)] {
                    let io = Io::new(
                        Frame {
                            frames: len,
                            offset: off,
                            length: 32,
                            tick: None,
                            grid: 0,
                        },
                        &[],
                        &mut [],
                        &[],
                    );
                    let pitch = Slope {
                        from: start,
                        to: end,
                    };
                    let tune = Slope { from: a, to: b };
                    let hz = pitch_hz(io.segment(), pitch, tune);
                    for i in 0..io.frames() {
                        let value =
                            f64::from(io.ramp(pitch, i)) + f64::from(TUNE.clamp(io.ramp(tune, i)));
                        let clamped = if value.is_finite() {
                            value.clamp(-200.0, 400.0)
                        } else {
                            0.0
                        };
                        let scalar = 440.0 * ((clamped - 69.0) / 12.0).exp2();
                        assert_eq!(hz(i).to_bits(), scalar.to_bits());
                    }
                }
            }
        }
    }
}
