mod common;
#[path = "common/open.rs"]
mod open;

use std::collections::BTreeMap;
use std::fmt::Debug;

use open::open_from_string;
use purloom_core::{
    save_to_string, AssetId, ClipId, Command, DeviceId, Error, InvariantViolation, Meter, MeterMap,
    ModuleKind, ParamKey, Project, Tempo, TempoMap, Tick, TrackId, TrackMix,
    DEFAULT_PREFERRED_SAMPLE_RATE, MAX_CHANNELS, MAX_DEVICES_PER_TRACK, MAX_GAIN,
    MAX_PARAMS_PER_DEVICE, MAX_SAMPLE_RATE, MAX_TIME, MIN_SAMPLE_RATE,
};
use serde_json::{json, Value};

fn violation<T: Debug>(result: Result<T, Error>) -> InvariantViolation {
    match result {
        Err(Error::InvariantViolation(violation)) => violation,
        other => panic!("expected an invariant violation, got {other:?}"),
    }
}

fn add_asset(
    project: &mut Project,
    name: &str,
    channels: u16,
    sample_rate: u32,
    frames: i64,
) -> Result<(), Error> {
    project
        .apply(Command::AddAsset {
            rel_path: name.into(),
            content_hash: "a".repeat(64),
            channels,
            sample_rate,
            frames,
        })
        .map(|_| ())
}

fn clip_fixture() -> (Project, AssetId, TrackId, ClipId) {
    let mut project = Project::new();
    let asset = project
        .add_asset("audio/a.wav", "a".repeat(64), 1, 48_000, 1_000)
        .unwrap();
    let track = project.add_track("Main").unwrap();
    let clip = project.add_clip(track, asset, Tick(100), 10, 50).unwrap();
    (project, asset, track, clip)
}

fn with_device(project: &mut Project, track: TrackId, position: usize) -> Result<DeviceId, Error> {
    let id = DeviceId(project.next_id());
    project
        .apply(Command::AddDevice {
            track,
            position,
            kind: ModuleKind::new("gain").unwrap(),
            module_version: 1,
            enabled: true,
            params: BTreeMap::new(),
        })
        .map(|_| id)
}

fn params(count: usize) -> BTreeMap<ParamKey, f64> {
    (0..count)
        .map(|index| (ParamKey::new(format!("p{index:04}")).unwrap(), 0.5))
        .collect()
}

#[test]
fn asset_sample_rate_accepts_8000_to_192000_and_rejects_outside() {
    assert_eq!((MIN_SAMPLE_RATE, MAX_SAMPLE_RATE), (8_000, 192_000));
    let mut project = Project::new();
    for rate in [8_000, 8_001, 44_100, 48_000, 191_999, 192_000] {
        add_asset(&mut project, &format!("r{rate}.wav"), 1, rate, 10).unwrap();
    }
    for rate in [0, 1, 7_999, 192_001, u32::MAX] {
        let before = save_to_string(&project);
        assert_eq!(
            violation(add_asset(&mut project, "bad.wav", 1, rate, 10)),
            InvariantViolation::SampleRate
        );
        assert_eq!(save_to_string(&project), before);
    }
}

#[test]
fn asset_channels_accept_1_to_128_and_reject_outside() {
    assert_eq!(MAX_CHANNELS, 128);
    let mut project = Project::new();
    for channels in [1, 2, 127, 128] {
        add_asset(
            &mut project,
            &format!("c{channels}.wav"),
            channels,
            48_000,
            10,
        )
        .unwrap();
    }
    for channels in [0, 129, 1_000, u16::MAX] {
        let before = save_to_string(&project);
        assert_eq!(
            violation(add_asset(&mut project, "bad.wav", channels, 48_000, 10)),
            InvariantViolation::AssetChannels
        );
        assert_eq!(save_to_string(&project), before);
    }
}

#[test]
fn asset_frames_accept_zero_to_max_time_and_reject_outside() {
    let mut project = Project::new();
    for frames in [0, 1, MAX_TIME - 1, MAX_TIME] {
        add_asset(&mut project, &format!("f{frames}.wav"), 1, 48_000, frames).unwrap();
    }
    for frames in [-1, MAX_TIME + 1, i64::MAX, i64::MIN] {
        let before = save_to_string(&project);
        assert_eq!(
            violation(add_asset(&mut project, "bad.wav", 1, 48_000, frames)),
            InvariantViolation::AssetFrames
        );
        assert_eq!(save_to_string(&project), before);
    }
}

#[test]
fn preferred_sample_rate_shares_the_asset_range_and_defaults_to_48000() {
    assert_eq!(DEFAULT_PREFERRED_SAMPLE_RATE, 48_000);
    assert_eq!(
        Project::new().preferred_sample_rate(),
        DEFAULT_PREFERRED_SAMPLE_RATE
    );
    for rate in [8_000, 44_100, 192_000] {
        let project = Project::with_preferred_sample_rate(rate).unwrap();
        assert_eq!(project.preferred_sample_rate(), rate);
    }
    for rate in [0, 7_999, 192_001, u32::MAX] {
        assert_eq!(
            violation(Project::with_preferred_sample_rate(rate)),
            InvariantViolation::SampleRate
        );
    }
}

#[test]
fn clip_fields_accept_their_boundaries_and_reject_one_step_beyond() {
    use InvariantViolation::{ClipEnd, ClipLength, ClipStart, SourceOffset, SourceRange};
    let cases: [(i64, i64, i64, Option<InvariantViolation>); 17] = [
        (0, 0, 1, None),
        (0, 0, 1_000, None),
        (0, 999, 1, None),
        (0, 1_000, 1, Some(SourceRange)),
        (0, 0, 1_001, Some(SourceRange)),
        (0, 1, 1_000, Some(SourceRange)),
        (-1, 0, 1, Some(ClipStart)),
        (MAX_TIME - 1, 0, 25, None),
        (MAX_TIME - 1, 0, 26, Some(ClipEnd)),
        (MAX_TIME, 0, 1, Some(ClipEnd)),
        (MAX_TIME + 1, 0, 1, Some(ClipStart)),
        (i64::MAX, 0, 1, Some(ClipStart)),
        (0, -1, 1, Some(SourceOffset)),
        (0, 0, 0, Some(ClipLength)),
        (0, 0, -1, Some(ClipLength)),
        (0, i64::MAX, 1, Some(SourceRange)),
        (0, 1, i64::MAX, Some(SourceRange)),
    ];
    for (start, source_offset, source_frames, expected) in cases {
        let commands = |track, asset, clip| {
            [
                Command::AddClip {
                    track,
                    asset,
                    start: Tick(start),
                    source_offset,
                    source_frames,
                },
                Command::TrimClip {
                    id: clip,
                    start: Tick(start),
                    source_offset,
                    source_frames,
                },
            ]
        };
        let (mut project, asset, track, clip) = clip_fixture();
        for command in commands(track, asset, clip) {
            let before = save_to_string(&project);
            let result = project.apply(command);
            match expected {
                None => {
                    assert!(result.is_ok(), "{start}, {source_offset}, {source_frames}");
                    result.unwrap().undo(&mut project).unwrap();
                }
                Some(expected) => {
                    assert_eq!(
                        violation(result),
                        expected,
                        "{start}, {source_offset}, {source_frames}"
                    );
                    assert_eq!(save_to_string(&project), before);
                }
            }
        }
    }
}

#[test]
fn moving_a_clip_accepts_the_last_start_that_fits_and_rejects_the_next() {
    let (mut project, asset, track, _) = clip_fixture();
    let clip = project.add_clip(track, asset, Tick(0), 0, 50).unwrap();
    let last_fitting = MAX_TIME - 2;
    project
        .apply(Command::MoveClip {
            id: clip,
            track,
            start: Tick(last_fitting),
        })
        .unwrap();
    assert_eq!(project.clip_end(clip), Some(Tick(MAX_TIME)));
    let before = save_to_string(&project);
    assert_eq!(
        violation(project.apply(Command::MoveClip {
            id: clip,
            track,
            start: Tick(last_fitting + 1),
        })),
        InvariantViolation::ClipEnd
    );
    assert_eq!(save_to_string(&project), before);
}

#[test]
fn track_mix_gain_runs_from_zero_to_four_and_pan_from_minus_one_to_one() {
    assert_eq!(MAX_GAIN, 4.0);
    let (mut project, _, track, _) = clip_fixture();
    let mix = |gain, pan| TrackMix {
        gain,
        pan,
        mute: false,
        solo: false,
    };
    let above = |limit: f32| f32::from_bits(limit.to_bits() + 1);
    let below = |limit: f32| f32::from_bits(limit.to_bits() - 1);
    for (gain, pan) in [
        (0.0, 0.0),
        (4.0, 1.0),
        (below(4.0), -1.0),
        (f32::MIN_POSITIVE, below(1.0)),
        (1.0, -below(1.0)),
    ] {
        project
            .apply(Command::SetTrackMix {
                id: track,
                mix: mix(gain, pan),
            })
            .unwrap();
        assert_eq!(
            (project.tracks()[0].mix.gain, project.tracks()[0].mix.pan),
            (gain, pan)
        );
    }
    let before = save_to_string(&project);
    for gain in [
        above(4.0),
        -f32::from_bits(1),
        -1.0,
        f32::MAX,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
    ] {
        assert_eq!(
            violation(project.apply(Command::SetTrackMix {
                id: track,
                mix: mix(gain, 0.0),
            })),
            InvariantViolation::MixGain
        );
    }
    for pan in [
        above(1.0),
        -above(1.0),
        2.0,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
    ] {
        assert_eq!(
            violation(project.apply(Command::SetTrackMix {
                id: track,
                mix: mix(1.0, pan),
            })),
            InvariantViolation::MixPan
        );
    }
    assert_eq!(save_to_string(&project), before);
}

#[test]
fn negative_zero_is_normalised_in_mix_params_and_loaded_files() {
    let (mut project, _, track, _) = clip_fixture();
    project
        .apply(Command::SetTrackMix {
            id: track,
            mix: TrackMix {
                gain: -0.0,
                pan: -0.0,
                mute: true,
                solo: false,
            },
        })
        .unwrap();
    let device = with_device(&mut project, track, 0).unwrap();
    for value in [-0.0, 0.0, 0.5] {
        project
            .apply(Command::SetDeviceParam {
                id: device,
                key: ParamKey::new("level").unwrap(),
                value,
            })
            .unwrap();
        let stored = project
            .device(device)
            .unwrap()
            .params
            .values()
            .next()
            .copied()
            .unwrap();
        assert_eq!(stored.to_bits(), (value + 0.0).to_bits());
    }
    project
        .apply(Command::AddDevice {
            track,
            position: 1,
            kind: ModuleKind::new("filter").unwrap(),
            module_version: 1,
            enabled: true,
            params: BTreeMap::from([(ParamKey::new("cutoff").unwrap(), -0.0)]),
        })
        .unwrap();
    let mix = project.tracks()[0].mix;
    assert_eq!((mix.gain.to_bits(), mix.pan.to_bits()), (0, 0));
    let added = project.tracks()[0].devices[1]
        .params
        .values()
        .next()
        .copied()
        .unwrap();
    assert_eq!(added.to_bits(), 0);
    assert!(!save_to_string(&project).contains("-0.0"));

    let mut value: Value = serde_json::from_str(&save_to_string(&project)).unwrap();
    value["tracks"][0]["mix"]["gain"] = json!(-0.0);
    value["tracks"][0]["mix"]["pan"] = json!(-0.0);
    value["tracks"][0]["devices"][1]["params"]["cutoff"] = json!(-0.0);
    let text = serde_json::to_string(&value).unwrap();
    assert!(text.contains("-0.0"));
    let loaded = open_from_string(&text).unwrap();
    assert_eq!(loaded, project);
    assert!(!save_to_string(&loaded).contains("-0.0"));
}

#[test]
fn device_param_values_accept_zero_to_one_and_reject_outside() {
    let (mut project, _, track, _) = clip_fixture();
    let device = with_device(&mut project, track, 0).unwrap();
    let key = ParamKey::new("level").unwrap();
    for value in [0.0, 1.0, 0.5, f64::MIN_POSITIVE, 1.0 - f64::EPSILON / 2.0] {
        project
            .apply(Command::SetDeviceParam {
                id: device,
                key: key.clone(),
                value,
            })
            .unwrap();
    }
    let before = save_to_string(&project);
    let beyond = f64::from_bits(1.0_f64.to_bits() + 1);
    for value in [
        beyond,
        -f64::MIN_POSITIVE,
        -1.0,
        2.0,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ] {
        assert_eq!(
            violation(project.apply(Command::SetDeviceParam {
                id: device,
                key: key.clone(),
                value,
            })),
            InvariantViolation::ParamValue
        );
        assert_eq!(
            violation(project.apply(Command::AddDevice {
                track,
                position: 0,
                kind: ModuleKind::new("gain").unwrap(),
                module_version: 1,
                enabled: true,
                params: BTreeMap::from([(key.clone(), value)]),
            })),
            InvariantViolation::ParamValue
        );
    }
    assert_eq!(save_to_string(&project), before);
}

#[test]
fn module_kind_and_param_key_use_the_parameter_id_character_set_up_to_128_bytes() {
    let longest = "x".repeat(128);
    let too_long = "x".repeat(129);
    let wide = "é".repeat(64);
    let accepted = [
        "a",
        "Z",
        "0",
        ".",
        "_",
        "-",
        "gain",
        "a.b_c-D9",
        "x.y.z",
        longest.as_str(),
    ];
    let rejected = [
        "",
        " ",
        "a b",
        "a/b",
        "a\\b",
        "a:b",
        "a*",
        "a,b",
        "é",
        "音",
        "a\0",
        "a\n",
        "a\u{200b}",
        too_long.as_str(),
        wide.as_str(),
    ];
    for text in accepted {
        assert_eq!(ModuleKind::new(text).unwrap().as_str(), text);
        assert_eq!(ParamKey::new(text).unwrap().to_string(), text);
    }
    for text in rejected {
        assert_eq!(
            violation(ModuleKind::new(text)),
            InvariantViolation::ModuleKind
        );
        assert_eq!(violation(ParamKey::new(text)), InvariantViolation::ParamKey);
    }
}

#[test]
fn files_with_invalid_module_kinds_and_param_keys_are_rejected_on_load() {
    let (mut project, _, track, _) = clip_fixture();
    let device = with_device(&mut project, track, 0).unwrap();
    project
        .apply(Command::SetDeviceParam {
            id: device,
            key: ParamKey::new("level").unwrap(),
            value: 0.25,
        })
        .unwrap();
    let saved: Value = serde_json::from_str(&save_to_string(&project)).unwrap();
    let mut longest = saved.clone();
    longest["tracks"][0]["devices"][0]["kind"] = json!("x".repeat(128));
    assert!(open_from_string(&longest.to_string()).is_ok());
    for kind in ["", "a b", "é", &"x".repeat(129)] {
        let mut value = saved.clone();
        value["tracks"][0]["devices"][0]["kind"] = json!(kind);
        assert_eq!(
            violation(open_from_string(&value.to_string())),
            InvariantViolation::ModuleKind
        );
    }
    for key in ["", "a b", "é", &"k".repeat(129)] {
        let mut value = saved.clone();
        value["tracks"][0]["devices"][0]["params"] = json!({ key: 0.5 });
        assert_eq!(
            violation(open_from_string(&value.to_string())),
            InvariantViolation::ParamKey
        );
    }
    for number in [json!(1.5), json!(-0.1)] {
        let mut value = saved.clone();
        value["tracks"][0]["devices"][0]["params"]["level"] = number;
        assert_eq!(
            violation(open_from_string(&value.to_string())),
            InvariantViolation::ParamValue
        );
    }
    for (gain, pan, expected) in [
        (json!(4.5), json!(0.0), InvariantViolation::MixGain),
        (json!(-0.5), json!(0.0), InvariantViolation::MixGain),
        (json!(1.0), json!(1.5), InvariantViolation::MixPan),
        (json!(1.0), json!(-1.5), InvariantViolation::MixPan),
    ] {
        let mut value = saved.clone();
        value["tracks"][0]["mix"]["gain"] = gain;
        value["tracks"][0]["mix"]["pan"] = pan;
        assert_eq!(violation(open_from_string(&value.to_string())), expected);
    }
}

#[test]
fn a_track_holds_at_most_256_devices() {
    assert_eq!(MAX_DEVICES_PER_TRACK, 256);
    let (mut project, _, track, _) = clip_fixture();
    for index in 0..256 {
        with_device(&mut project, track, index).unwrap();
    }
    assert_eq!(project.tracks()[0].devices.len(), 256);
    let full = save_to_string(&project);
    for position in [0, 128, 256] {
        assert_eq!(
            violation(with_device(&mut project, track, position)),
            InvariantViolation::DeviceCount
        );
    }
    assert_eq!(save_to_string(&project), full);

    let other = project.add_track("Other").unwrap();
    let outsider = with_device(&mut project, other, 0).unwrap();
    assert_eq!(
        violation(project.apply(Command::MoveDevice {
            id: outsider,
            track,
            position: 0,
        })),
        InvariantViolation::DeviceCount
    );
    let last = project.tracks()[0].devices[255].id;
    project
        .apply(Command::MoveDevice {
            id: last,
            track,
            position: 0,
        })
        .unwrap();
    assert_eq!(project.tracks()[0].devices[0].id, last);
    project.apply(Command::RemoveDevice { id: last }).unwrap();
    with_device(&mut project, track, 255).unwrap();

    let saved = save_to_string(&project);
    assert_eq!(open_from_string(&saved).unwrap(), project);
    let mut value: Value = serde_json::from_str(&saved).unwrap();
    let mut extra = value["tracks"][0]["devices"][0].clone();
    extra["id"] = json!(99_999);
    value["next_id"] = json!(100_000);
    value["tracks"][0]["devices"]
        .as_array_mut()
        .unwrap()
        .push(extra);
    assert_eq!(
        violation(open_from_string(&value.to_string())),
        InvariantViolation::DeviceCount
    );
}

#[test]
fn a_device_holds_at_most_1024_parameters() {
    assert_eq!(MAX_PARAMS_PER_DEVICE, 1_024);
    let (mut project, _, track, _) = clip_fixture();
    let add = |count| Command::AddDevice {
        track,
        position: 0,
        kind: ModuleKind::new("probe").unwrap(),
        module_version: 1,
        enabled: true,
        params: params(count),
    };
    assert_eq!(
        violation(project.apply(add(1_025))),
        InvariantViolation::ParamCount
    );
    project.apply(add(1_024)).unwrap();
    let device = project.tracks()[0].devices[0].id;
    let full = save_to_string(&project);
    project
        .apply(Command::SetDeviceParam {
            id: device,
            key: ParamKey::new("p0000").unwrap(),
            value: 0.75,
        })
        .unwrap();
    let applied = project
        .apply(Command::SetDeviceParam {
            id: device,
            key: ParamKey::new("p0000").unwrap(),
            value: 0.5,
        })
        .unwrap();
    assert_eq!(save_to_string(&project), full);
    applied.undo(&mut project).unwrap();
    assert_eq!(
        violation(project.apply(Command::SetDeviceParam {
            id: device,
            key: ParamKey::new("extra").unwrap(),
            value: 0.5,
        })),
        InvariantViolation::ParamCount
    );
    assert_eq!(project.device(device).unwrap().params.len(), 1_024);

    let saved = save_to_string(&project);
    assert_eq!(open_from_string(&saved).unwrap(), project);
    let mut value: Value = serde_json::from_str(&saved).unwrap();
    value["tracks"][0]["devices"][0]["params"]["extra"] = json!(0.5);
    assert_eq!(
        violation(open_from_string(&value.to_string())),
        InvariantViolation::ParamCount
    );
}

#[test]
fn a_new_parameter_key_can_be_added_below_the_limit_and_undo_removes_it() {
    let (mut project, _, track, _) = clip_fixture();
    let device = with_device(&mut project, track, 0).unwrap();
    let before = save_to_string(&project);
    let applied = project
        .apply(Command::SetDeviceParam {
            id: device,
            key: ParamKey::new("fresh").unwrap(),
            value: 0.125,
        })
        .unwrap();
    assert_eq!(project.device(device).unwrap().params.len(), 1);
    applied.undo(&mut project).unwrap();
    assert!(project.device(device).unwrap().params.is_empty());
    assert_eq!(save_to_string(&project), before);
    applied.redo(&mut project).unwrap();
    assert_eq!(project.device(device).unwrap().params.len(), 1);
}

#[test]
fn track_and_device_positions_accept_the_last_slot_and_reject_one_beyond() {
    let (mut project, _, first, _) = clip_fixture();
    let second = project.add_track("Second").unwrap();
    let before = save_to_string(&project);
    assert_eq!(
        violation(project.apply(Command::MoveTrack {
            id: first,
            position: 2
        })),
        InvariantViolation::TrackOrder
    );
    assert_eq!(save_to_string(&project), before);
    project
        .apply(Command::MoveTrack {
            id: first,
            position: 1,
        })
        .unwrap();
    assert_eq!(project.tracks()[1].id, first);

    let a = with_device(&mut project, first, 0).unwrap();
    let b = with_device(&mut project, first, 1).unwrap();
    let before = save_to_string(&project);
    assert_eq!(
        violation(with_device(&mut project, first, 3)),
        InvariantViolation::DevicePosition
    );
    for (id, track, position) in [(a, first, 2), (a, second, 1), (b, second, 5)] {
        assert_eq!(
            violation(project.apply(Command::MoveDevice {
                id,
                track,
                position
            })),
            InvariantViolation::DevicePosition
        );
    }
    assert_eq!(save_to_string(&project), before);
    project
        .apply(Command::MoveDevice {
            id: a,
            track: first,
            position: 1,
        })
        .unwrap();
    project
        .apply(Command::MoveDevice {
            id: b,
            track: second,
            position: 0,
        })
        .unwrap();
    with_device(&mut project, first, 1).unwrap();
}

#[test]
fn an_empty_batch_is_rejected_and_nested_empty_batches_fail_the_whole_batch() {
    let (mut project, _, _, _) = clip_fixture();
    let before = save_to_string(&project);
    assert_eq!(
        violation(project.apply(Command::Batch(Vec::new()))),
        InvariantViolation::EmptyBatch
    );
    assert_eq!(
        violation(project.apply(Command::Batch(vec![
            Command::AddTrack {
                name: "Kept?".into()
            },
            Command::Batch(Vec::new()),
        ]))),
        InvariantViolation::EmptyBatch
    );
    assert_eq!(save_to_string(&project), before);
    let single = project
        .apply(Command::Batch(vec![Command::AddTrack {
            name: "One".into(),
        }]))
        .unwrap();
    assert_eq!(project.tracks().len(), 2);
    single.undo(&mut project).unwrap();
    assert_eq!(project.tracks().len(), 1);
}

#[test]
fn tempo_and_meter_changes_may_sit_exactly_on_max_time() {
    let (mut project, _, _, _) = clip_fixture();
    let tempo = Tempo::from_bpm(90).unwrap();
    let tempo_map = TempoMap::new(Tempo::DEFAULT, &[(Tick(MAX_TIME), tempo)]).unwrap();
    project.apply(Command::SetTempoMap { tempo_map }).unwrap();
    let meter_map = MeterMap::new(&[
        (Tick(0), Meter::COMMON),
        (Tick(MAX_TIME), Meter::new(7, 8).unwrap()),
    ])
    .unwrap();
    project.apply(Command::SetMeterMap { meter_map }).unwrap();
    assert_eq!(project.tempo_map().changes().count(), 2);
    assert_eq!(project.meter_map().entries().len(), 2);
    assert_eq!(
        open_from_string(&save_to_string(&project)).unwrap(),
        project
    );

    let mut value: Value = serde_json::from_str(&save_to_string(&project)).unwrap();
    value["tempo_map"]["changes"][0]["tick"] = json!(MAX_TIME + 1);
    assert_eq!(
        violation(open_from_string(&value.to_string())),
        InvariantViolation::TempoMap
    );
    let mut value: Value = serde_json::from_str(&save_to_string(&project)).unwrap();
    value["meter_map"][1]["tick"] = json!(MAX_TIME + 1);
    assert_eq!(
        violation(open_from_string(&value.to_string())),
        InvariantViolation::MeterMap
    );
}
