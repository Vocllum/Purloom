#![allow(dead_code)]

use std::collections::BTreeMap;

use purloom_core::{
    Command, LoopRange, Meter, MeterMap, ModuleKind, ParamKey, Project, Tempo, TempoMap, Tick,
    TrackMix,
};

fn device(
    track: purloom_core::TrackId,
    position: usize,
    kind: &str,
    module_version: u32,
    enabled: bool,
    params: &[(&str, f64)],
) -> Command {
    Command::AddDevice {
        track,
        position,
        kind: ModuleKind::new(kind).unwrap(),
        module_version,
        enabled,
        params: params
            .iter()
            .map(|(key, value)| (ParamKey::new(*key).unwrap(), *value))
            .collect::<BTreeMap<_, _>>(),
    }
}

pub fn full_project() -> Project {
    let mut project = Project::with_preferred_sample_rate(44_100).unwrap();
    let tempo_map = TempoMap::new(
        Tempo::from_bpm(128).unwrap(),
        &[
            (Tick(3_840), Tempo::from_bpm(90).unwrap()),
            (Tick(7_680), Tempo::from_milli_bpm(133_333).unwrap()),
        ],
    )
    .unwrap();
    project.apply(Command::SetTempoMap { tempo_map }).unwrap();
    let meter_map = MeterMap::new(&[
        (Tick(0), Meter::COMMON),
        (Tick(3_840), Meter::new(7, 8).unwrap()),
        (Tick(9_600), Meter::new(3, 4).unwrap()),
    ])
    .unwrap();
    project.apply(Command::SetMeterMap { meter_map }).unwrap();
    project
        .apply(Command::SetLoopRange(Some(LoopRange {
            start: Tick(1_920),
            end: Tick(7_680),
        })))
        .unwrap();

    let kick = project
        .add_asset(
            "audio/kick.wav",
            "0123456789abcdef".repeat(4),
            1,
            44_100,
            88_200,
        )
        .unwrap();
    let piano = project
        .add_asset(
            "samples/ピアノ.wav",
            "fedcba9876543210".repeat(4),
            2,
            96_000,
            192_000,
        )
        .unwrap();
    let drums = project.add_track("Drums").unwrap();
    let keys = project.add_track("Keys \"lead\"").unwrap();
    project
        .apply(Command::SetTrackMix {
            id: drums,
            mix: TrackMix {
                gain: 0.8,
                pan: -0.25,
                mute: false,
                solo: true,
            },
        })
        .unwrap();
    project
        .apply(Command::SetTrackMix {
            id: keys,
            mix: TrackMix {
                gain: 1.5,
                pan: 0.5,
                mute: true,
                solo: false,
            },
        })
        .unwrap();
    project.add_clip(drums, kick, Tick(0), 0, 44_100).unwrap();
    project
        .add_clip(drums, kick, Tick(960), 22_050, 22_050)
        .unwrap();
    project
        .add_clip(keys, piano, Tick(1_920), 4_800, 96_000)
        .unwrap();
    project
        .apply(device(drums, 0, "gain", 1, true, &[("level", 0.75)]))
        .unwrap();
    project
        .apply(device(
            drums,
            1,
            "filter",
            2,
            false,
            &[("cutoff", 0.3), ("resonance", 0.15)],
        ))
        .unwrap();
    project
        .apply(device(keys, 0, "delay", 1, true, &[]))
        .unwrap();
    let delay = project.tracks()[1].devices[0].id;
    for (key, value) in [("time", 0.125), ("feedback", 0.5)] {
        project
            .apply(Command::SetDeviceParam {
                id: delay,
                key: ParamKey::new(key).unwrap(),
                value,
            })
            .unwrap();
    }
    project
}
