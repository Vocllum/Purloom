use super::{audio_port, describe, same};
use crate::Dir::{In, Out};
use crate::ScopeCap::Reduce;
use crate::{Build, Io, ModuleDef, ModuleRuntime};

pub(super) fn def() -> Option<ModuleDef> {
    describe_sum("purloom.voice-sum", 1)
}

pub(super) fn stereo_def() -> Option<ModuleDef> {
    describe_sum("purloom.stereo-voice-sum", 2)
}

fn describe_sum(kind: &'static str, channels: u8) -> Option<ModuleDef> {
    let mut ports = vec![
        audio_port("in", "Input", In)?,
        audio_port("out", "Output", Out)?,
    ];
    for port in &mut ports {
        port.channels = channels;
    }
    describe::<VoiceSum>(kind, Reduce, 1, ports, vec![], build)
}

fn build(_: &Build<'_>) -> Box<dyn ModuleRuntime> {
    Box::new(VoiceSum)
}

struct VoiceSum;

impl ModuleRuntime for VoiceSum {
    fn process(&mut self, io: &mut Io<'_>) {
        for channel in 0..2 {
            let input = io.audio_in(0, channel);
            for (i, slot) in io.audio_out(1, channel).iter_mut().enumerate() {
                *slot = input.get(i).copied().unwrap_or(0.0);
            }
        }
    }

    fn reset(&mut self) {}

    fn adopt(&mut self, previous: &mut dyn ModuleRuntime) -> bool {
        same::<Self>(previous).is_some()
    }
}
