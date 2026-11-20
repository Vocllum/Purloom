use std::sync::Arc;

use purloom_audio_io::Pcm;

use super::{audio_port, describe, port, same};
use crate::builtin::Range;
use crate::{
    Build, Curve, Dir, Domain, EventKind, Io, ModuleDef, ModuleRuntime, ParameterDefinition,
    ParameterError, ParameterId, ParameterSpec, ScopeCap, Unit,
};

pub const SAMPLER_KIND: &str = "purloom.sampler";
pub const SAMPLE_SLOT: &str = "sample";

const NOTES: usize = 0;
const OUT: usize = 1;
const GAIN: usize = 0;
const START: usize = 1;
const LOOP: usize = 2;
const ROOT: usize = 3;
const KEYTRACK: usize = 4;
const LOW: usize = 6;
const HIGH: usize = 7;
const LEVEL: Range = Range::new(0.0, 2.0, 1.0);
const FRACTION: Range = Range::new(0.0, 1.0, 0.0);
const KEYS: Range = Range::new(0.0, 127.0, 60.0);
const TOGGLE: Curve = Curve::Stepped { levels: 2 };

pub(super) fn def() -> Option<ModuleDef> {
    let mut out = audio_port("audio_out", "Audio out", Dir::Out)?;
    out.channels = 2;
    let ports = vec![
        port("notes", "Notes", Domain::Event, Dir::In, Unit::Unitless)?,
        out,
    ];
    let params = vec![
        LEVEL.definition("gain", "Gain", Unit::Unitless, Curve::Linear),
        FRACTION.definition("start", "Start", Unit::Unitless, Curve::Linear),
        FRACTION.definition("loop", "Loop", Unit::Unitless, TOGGLE),
        fixed("root", "Root key", 127.0, 60.0, 128),
        fixed("keytrack", "Key tracking", 1.0, 1.0, 2),
        fixed("voices", "Voices", 64.0, 8.0, 64),
        fixed("low", "Low key", 127.0, 0.0, 128),
        fixed("high", "High key", 127.0, 127.0, 128),
    ];
    let mut def = describe::<Sampler>(SAMPLER_KIND, ScopeCap::Voice, 4, ports, params, build)?;
    def.description.asset_slots = &[SAMPLE_SLOT];
    def.description.note_range = Some(["low", "high"]);
    Some(def)
}

fn fixed(
    id: &str,
    name: &str,
    max: f32,
    default: f32,
    levels: u16,
) -> Result<ParameterDefinition, ParameterError> {
    let min = max + 1.0 - levels as f32;
    let spec = ParameterSpec::new(min, max, default, Curve::Stepped { levels }, false)?;
    Ok(ParameterDefinition::new(ParameterId::new(id)?, name, Unit::Unitless, spec)?.rebuilds())
}

fn build(build: &Build<'_>) -> Box<dyn ModuleRuntime> {
    let pcm = build.asset(SAMPLE_SLOT).cloned();
    let frames = pcm.as_deref().map_or(0, Pcm::available_frames) as usize;
    Box::new(Sampler {
        pcm,
        frames,
        root: KEYS.pick(build.values, ROOT),
        keytrack: build.values.get(KEYTRACK).copied().unwrap_or(1.0) >= 0.5,
        notes: [key_at(build, LOW, 0), key_at(build, HIGH, 127)],
        voice: None,
    })
}

fn key_at(build: &Build<'_>, index: usize, default: u8) -> u8 {
    build
        .values
        .get(index)
        .copied()
        .unwrap_or(f32::from(default))
        .clamp(0.0, 127.0) as u8
}

#[derive(Clone, Copy)]
struct Voice {
    cursor: f64,
    start: usize,
    step: f64,
    velocity: f32,
    wraps: bool,
}

struct Sampler {
    pcm: Option<Arc<Pcm>>,
    frames: usize,
    root: f32,
    keytrack: bool,
    notes: [u8; 2],
    voice: Option<Voice>,
}

impl Sampler {
    fn pitch(&self, key: u8) -> f64 {
        if self.keytrack {
            ((f64::from(key.min(127)) - f64::from(self.root)) / 12.0).exp2()
        } else {
            1.0
        }
    }

    fn next(&mut self, gain: f32) -> [f32; 2] {
        let (Some(pcm), Some(voice)) = (&self.pcm, &mut self.voice) else {
            return [0.0; 2];
        };
        let index = voice.cursor as usize;
        let next = if index + 1 < self.frames {
            index + 1
        } else if voice.wraps {
            voice.start
        } else {
            index
        };
        let fraction = (voice.cursor - index as f64) as f32;
        let channels = usize::from(pcm.channels);
        let level = LEVEL.clamp(gain) * voice.velocity;
        let stereo = std::array::from_fn(|channel| {
            let channel = channel.min(channels - 1);
            let a = pcm.samples[index * channels + channel];
            let b = pcm.samples[next * channels + channel];
            ((1.0 - fraction) * a + fraction * b) * level
        });
        voice.cursor += voice.step;
        if voice.cursor >= self.frames as f64 {
            if voice.wraps {
                let start = voice.start as f64;
                let length = (self.frames - voice.start) as f64;
                voice.cursor = start + (voice.cursor - start) % length;
            } else {
                self.voice = None;
            }
        }
        stereo
    }
}

impl ModuleRuntime for Sampler {
    fn process(&mut self, io: &mut Io<'_>) {
        for event in io.events_in(NOTES) {
            match event.kind {
                EventKind::NoteOn
                    if self.frames > 0 && (self.notes[0]..=self.notes[1]).contains(&event.key) =>
                {
                    let start = (f64::from(FRACTION.clamp(io.param(START).to))
                        * (self.frames - 1) as f64) as usize;
                    self.voice = Some(Voice {
                        cursor: start as f64,
                        start,
                        step: self.pitch(event.key),
                        velocity: FRACTION.clamp(event.value),
                        wraps: io.param(LOOP).to >= 0.5,
                    });
                }
                EventKind::NoteOff => {
                    if let Some(voice) = &mut self.voice {
                        voice.wraps = false;
                    }
                }
                EventKind::AllSoundOff | EventKind::Trigger => self.reset(),
                _ => {}
            }
        }
        let gain = io.param(GAIN);
        for i in 0..io.frames() {
            let frame = self.next(io.ramp(gain, i));
            for (channel, sample) in io.stereo_out(OUT).into_iter().zip(frame) {
                if let Some(output) = channel.get_mut(i) {
                    *output = sample;
                }
            }
        }
    }

    fn reset(&mut self) {
        self.voice = None;
    }

    fn tail_frames(&self) -> u64 {
        (self.frames as f64 / self.pitch(0)).ceil() as u64
    }

    fn active(&self) -> bool {
        self.voice.is_some()
    }

    fn adopt(&mut self, previous: &mut dyn ModuleRuntime) -> bool {
        let Some(previous) = same::<Self>(previous) else {
            return false;
        };
        if self
            .pcm
            .as_ref()
            .zip(previous.pcm.as_ref())
            .is_some_and(|(new, old)| Arc::ptr_eq(new, old))
        {
            self.voice = previous.voice;
            true
        } else {
            false
        }
    }
}
