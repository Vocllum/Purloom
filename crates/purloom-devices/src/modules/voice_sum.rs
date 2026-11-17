use super::{audio_port, describe, same};
use crate::Dir::{In, Out};
use crate::ScopeCap::Reduce;
use crate::{Build, Io, ModuleDef, ModuleRuntime};

pub(super) fn def() -> Option<ModuleDef> {
    let ports = vec![
        audio_port("in", "Input", In)?,
        audio_port("out", "Output", Out)?,
    ];
    describe::<VoiceSum>("purloom.voice-sum", Reduce, 1, ports, vec![], build)
}

fn build(_: &Build<'_>) -> Box<dyn ModuleRuntime> {
    Box::new(VoiceSum)
}

struct VoiceSum;

impl ModuleRuntime for VoiceSum {
    fn process(&mut self, io: &mut Io<'_>) {
        let input = io.audio_in(0, 0);
        for (i, slot) in io.audio_out(1, 0).iter_mut().enumerate() {
            *slot = input.get(i).copied().unwrap_or(0.0);
        }
    }

    fn reset(&mut self) {}

    fn adopt(&mut self, previous: &mut dyn ModuleRuntime) -> bool {
        same::<Self>(previous).is_some()
    }
}
