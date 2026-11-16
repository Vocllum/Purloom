use std::mem::{size_of, size_of_val};

use crate::command::{Edit, Step};
use crate::{Device, ParamKey, Tempo, Tick, Track};

const MAP_ENTRY_OVERHEAD: usize = 32;

fn device_bytes(device: &Device) -> usize {
    let entry = size_of::<(ParamKey, f64)>() + MAP_ENTRY_OVERHEAD;
    let keys: usize = device
        .params
        .keys()
        .map(|key| key.as_str().len() + entry)
        .sum();
    device.kind.as_str().len() + keys
}

fn track_bytes(track: &Track) -> usize {
    let devices: usize = track.devices.iter().map(device_bytes).sum();
    track.name.len() + track.devices.capacity() * size_of::<Device>() + devices
}

impl Edit {
    fn heap_bytes(&self) -> usize {
        match self {
            Self::RestoreTrack { track, .. } => track_bytes(track),
            Self::RenameTrack { name, .. } => name.len(),
            Self::RestoreAsset { asset } => asset.rel_path.len() + asset.content_hash.len(),
            Self::SetTempoMap { tempo_map } => {
                tempo_map.changes().count() * size_of::<(Tick, Tempo)>()
            }
            Self::SetMeterMap { meter_map } => size_of_val(meter_map.entries()),
            Self::RestoreDevice { device, .. } => device_bytes(device),
            Self::SetDeviceParam { key, .. } => key.as_str().len(),
            Self::RemoveTrack { .. }
            | Self::MoveTrack { .. }
            | Self::SetTrackMix { .. }
            | Self::RemoveAsset { .. }
            | Self::RestoreClip { .. }
            | Self::RemoveClip { .. }
            | Self::MoveClip { .. }
            | Self::TrimClip { .. }
            | Self::SetLoopRange(_)
            | Self::RemoveDevice { .. }
            | Self::MoveDevice { .. }
            | Self::SetDeviceEnabled { .. } => 0,
        }
    }
}

impl Step {
    pub(crate) fn approx_bytes(&self) -> usize {
        size_of::<Self>() + self.forward.heap_bytes() + self.inverse.heap_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Applied, Command, Meter, MeterMap, ModuleKind, Project, TempoMap};

    #[test]
    fn every_command_counts_exactly_the_payload_its_edits_hold() {
        let key = |name: &str| ParamKey::new(name).unwrap();
        let entry = size_of::<(ParamKey, f64)>() + 32;
        let mut project = Project::new();
        let track = project.add_track("abc").unwrap();
        let params = [(key("a"), 0.5), (key("bcd"), 0.5)];
        let kind = ModuleKind::new("filter").unwrap();
        let add = |project: &mut Project| {
            let params = params.clone().into();
            project
                .add_device(track, 0, kind.clone(), 1, true, params)
                .unwrap()
        };
        let device = add(&mut project);
        let asset = project.add_asset("audio/a.wav", "c".repeat(64), 1, 48_000, 10);
        let old_meters = project.meter_map().entries().len();
        let tempos = [(Tick(960), Tempo::DEFAULT), (Tick(1_920), Tempo::DEFAULT)];
        let meters = [0, 960, 1_920].map(|tick| (Tick(tick), Meter::COMMON));
        let set = |name: &str| Command::SetDeviceParam {
            id: device,
            key: key(name),
            value: 0.7,
        };
        #[rustfmt::skip]
        let cases = [
            (Command::RenameTrack { id: track, name: "xyz12".into() }, 5 + 3),
            (set("a"), 3),
            (set("long_key"), 3 * 8),
            (Command::RemoveAsset { id: asset.unwrap() }, 11 + 64),
            (Command::SetTempoMap { tempo_map: TempoMap::new(Tempo::DEFAULT, &tempos).unwrap() }, 4 * size_of::<(Tick, Tempo)>()),
            (Command::SetMeterMap { meter_map: MeterMap::new(&meters).unwrap() }, (3 + old_meters) * size_of::<(Tick, Meter)>()),
            (Command::RemoveDevice { id: device }, 6 + (1 + entry) + (3 + entry) + (8 + entry)),
        ];
        let heap = |project: &mut Project, command: Command| {
            let applied: Applied = project.apply(command).unwrap();
            applied.approx_bytes() - size_of::<Applied>() - size_of::<Step>()
        };
        for (command, expected) in cases {
            assert_eq!(heap(&mut project, command.clone()), expected, "{command:?}");
        }
        add(&mut project);
        let slots = project.tracks()[0].devices.capacity() * size_of::<Device>();
        let removed = heap(&mut project, Command::RemoveTrack { id: track });
        assert_eq!(removed, 5 + slots + 6 + (1 + entry) + (3 + entry));
    }
}
