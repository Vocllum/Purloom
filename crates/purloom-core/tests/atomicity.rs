mod common;
#[path = "common/frozen.rs"]
mod frozen;
#[path = "common/open.rs"]
mod open;

use std::collections::BTreeMap;

use frozen::Frozen;
use open::open_from_string;
use purloom_core::{
    save_to_string, AssetId, ClipId, Command, DeviceId, Error, History, InvariantViolation,
    ModuleKind, ParamKey, Project, Tempo, TempoMap, Tick, TrackId, TrackMix, MAX_TIME,
};
use serde_json::{json, Value};

enum Expect {
    Invariant(InvariantViolation),
    MissingTrack(TrackId),
    MissingAsset(AssetId),
    MissingClip(ClipId),
    MissingDevice(DeviceId),
    TrackInUse(TrackId),
    AssetInUse(AssetId),
}

impl Expect {
    fn matches(&self, error: &Error) -> bool {
        match (self, error) {
            (Self::Invariant(expected), Error::InvariantViolation(found)) => expected == found,
            (Self::MissingTrack(expected), Error::MissingTrack(found)) => expected == found,
            (Self::MissingAsset(expected), Error::MissingAsset(found)) => expected == found,
            (Self::MissingClip(expected), Error::MissingClip(found)) => expected == found,
            (Self::MissingDevice(expected), Error::MissingDevice(found)) => expected == found,
            (Self::TrackInUse(expected), Error::TrackInUse(found)) => expected == found,
            (Self::AssetInUse(expected), Error::AssetInUse(found)) => expected == found,
            _ => false,
        }
    }
}

fn invalid(violation: InvariantViolation) -> Expect {
    Expect::Invariant(violation)
}

#[derive(Clone, Copy)]
struct World {
    asset: AssetId,
    first: TrackId,
    second: TrackId,
    crowded: TrackId,
    clip: ClipId,
    edge: ClipId,
    device: DeviceId,
    heavy: DeviceId,
}

fn params(count: usize) -> BTreeMap<ParamKey, f64> {
    (0..count)
        .map(|index| (ParamKey::new(format!("p{index:04}")).unwrap(), 0.5))
        .collect()
}

fn add_device(track: TrackId, position: usize, params: BTreeMap<ParamKey, f64>) -> Command {
    Command::AddDevice {
        track,
        position,
        kind: ModuleKind::new("probe").unwrap(),
        module_version: 1,
        enabled: true,
        params,
    }
}

fn world() -> (Project, World) {
    let mut project = Project::new();
    let asset = project
        .add_asset("audio/a.wav", "a".repeat(64), 2, 48_000, 10_000)
        .unwrap();
    project
        .add_asset("audio/spare.wav", "b".repeat(64), 1, 44_100, 5_000)
        .unwrap();
    let first = project.add_track("First").unwrap();
    let second = project.add_track("Second").unwrap();
    let crowded = project.add_track("Crowded").unwrap();
    let clip = project.add_clip(first, asset, Tick(100), 10, 50).unwrap();
    let edge = project
        .add_clip(second, asset, Tick(MAX_TIME - 100), 0, 2_500)
        .unwrap();
    assert_eq!(project.clip_end(edge), Some(Tick(MAX_TIME)));
    project.apply(add_device(first, 0, params(2))).unwrap();
    let device = project.tracks()[0].devices[0].id;
    project
        .apply(add_device(crowded, 0, params(1_024)))
        .unwrap();
    let heavy = project.tracks()[2].devices[0].id;
    for position in 1..256 {
        project
            .apply(add_device(crowded, position, BTreeMap::new()))
            .unwrap();
    }
    let world = World {
        asset,
        first,
        second,
        crowded,
        clip,
        edge,
        device,
        heavy,
    };
    (project, world)
}

fn mix(gain: f32, pan: f32) -> TrackMix {
    TrackMix {
        gain,
        pan,
        mute: false,
        solo: false,
    }
}

fn add_asset(path: &str, hash: &str, channels: u16, sample_rate: u32, frames: i64) -> Command {
    Command::AddAsset {
        rel_path: path.into(),
        content_hash: hash.into(),
        channels,
        sample_rate,
        frames,
    }
}

fn add_clip(
    track: TrackId,
    asset: AssetId,
    start: i64,
    source_offset: i64,
    source_frames: i64,
) -> Command {
    Command::AddClip {
        track,
        asset,
        start: Tick(start),
        source_offset,
        source_frames,
    }
}

fn trim(id: ClipId, start: i64, source_offset: i64, source_frames: i64) -> Command {
    Command::TrimClip {
        id,
        start: Tick(start),
        source_offset,
        source_frames,
    }
}

fn failing_cases(world: World) -> Vec<(&'static str, Command, Expect)> {
    use InvariantViolation::{
        AssetChannels, AssetFrames, AssetPath, AssetPathDuplicate, ClipEnd, ClipLength, ClipStart,
        ContentHash, DeviceCount, DevicePosition, EmptyBatch, MixGain, MixPan, ParamCount,
        ParamValue, SampleRate, SourceOffset, SourceRange, TrackOrder,
    };
    let World {
        asset,
        first,
        second,
        crowded,
        clip,
        edge,
        device,
        heavy,
    } = world;
    let no_track = TrackId(9_999);
    let no_asset = AssetId(9_999);
    let no_clip = ClipId(9_999);
    let no_device = DeviceId(9_999);
    let good_hash = "d".repeat(64);
    let level = ParamKey::new("level").unwrap();
    vec![
        (
            "RemoveTrack missing",
            Command::RemoveTrack { id: no_track },
            Expect::MissingTrack(no_track),
        ),
        (
            "RemoveTrack referenced by a clip",
            Command::RemoveTrack { id: first },
            Expect::TrackInUse(first),
        ),
        (
            "RenameTrack missing",
            Command::RenameTrack {
                id: no_track,
                name: "x".into(),
            },
            Expect::MissingTrack(no_track),
        ),
        (
            "MoveTrack missing",
            Command::MoveTrack {
                id: no_track,
                position: 0,
            },
            Expect::MissingTrack(no_track),
        ),
        (
            "MoveTrack position beyond the last slot",
            Command::MoveTrack {
                id: first,
                position: 3,
            },
            invalid(TrackOrder),
        ),
        (
            "SetTrackMix missing track",
            Command::SetTrackMix {
                id: no_track,
                mix: mix(1.0, 0.0),
            },
            Expect::MissingTrack(no_track),
        ),
        (
            "SetTrackMix NaN gain",
            Command::SetTrackMix {
                id: first,
                mix: mix(f32::NAN, 0.0),
            },
            invalid(MixGain),
        ),
        (
            "SetTrackMix gain above four",
            Command::SetTrackMix {
                id: first,
                mix: mix(4.5, 0.0),
            },
            invalid(MixGain),
        ),
        (
            "SetTrackMix negative gain",
            Command::SetTrackMix {
                id: first,
                mix: mix(-0.5, 0.0),
            },
            invalid(MixGain),
        ),
        (
            "SetTrackMix NaN pan",
            Command::SetTrackMix {
                id: first,
                mix: mix(1.0, f32::NAN),
            },
            invalid(MixPan),
        ),
        (
            "SetTrackMix pan above one",
            Command::SetTrackMix {
                id: first,
                mix: mix(1.0, 1.5),
            },
            invalid(MixPan),
        ),
        (
            "AddAsset parent directory path",
            add_asset("../x.wav", &good_hash, 1, 48_000, 10),
            invalid(AssetPath),
        ),
        (
            "AddAsset reserved device name",
            add_asset("audio/CON.wav", &good_hash, 1, 48_000, 10),
            invalid(AssetPath),
        ),
        (
            "AddAsset colon in path",
            add_asset("audio/a:b.wav", &good_hash, 1, 48_000, 10),
            invalid(AssetPath),
        ),
        (
            "AddAsset case-insensitive duplicate path",
            add_asset("Audio/A.WAV", &good_hash, 1, 48_000, 10),
            invalid(AssetPathDuplicate),
        ),
        (
            "AddAsset short hash",
            add_asset("audio/new.wav", &"d".repeat(63), 1, 48_000, 10),
            invalid(ContentHash),
        ),
        (
            "AddAsset non-hex hash",
            add_asset("audio/new.wav", &"g".repeat(64), 1, 48_000, 10),
            invalid(ContentHash),
        ),
        (
            "AddAsset zero channels",
            add_asset("audio/new.wav", &good_hash, 0, 48_000, 10),
            invalid(AssetChannels),
        ),
        (
            "AddAsset too many channels",
            add_asset("audio/new.wav", &good_hash, 129, 48_000, 10),
            invalid(AssetChannels),
        ),
        (
            "AddAsset zero sample rate",
            add_asset("audio/new.wav", &good_hash, 1, 0, 10),
            invalid(SampleRate),
        ),
        (
            "AddAsset sample rate above the maximum",
            add_asset("audio/new.wav", &good_hash, 1, 192_001, 10),
            invalid(SampleRate),
        ),
        (
            "AddAsset negative frames",
            add_asset("audio/new.wav", &good_hash, 1, 48_000, -1),
            invalid(AssetFrames),
        ),
        (
            "AddAsset frames above the time bound",
            add_asset("audio/new.wav", &good_hash, 1, 48_000, MAX_TIME + 1),
            invalid(AssetFrames),
        ),
        (
            "RemoveAsset missing",
            Command::RemoveAsset { id: no_asset },
            Expect::MissingAsset(no_asset),
        ),
        (
            "RemoveAsset referenced by a clip",
            Command::RemoveAsset { id: asset },
            Expect::AssetInUse(asset),
        ),
        (
            "AddClip missing track",
            add_clip(no_track, asset, 0, 0, 10),
            Expect::MissingTrack(no_track),
        ),
        (
            "AddClip missing asset",
            add_clip(first, no_asset, 0, 0, 10),
            Expect::MissingAsset(no_asset),
        ),
        (
            "AddClip negative start",
            add_clip(first, asset, -1, 0, 10),
            invalid(ClipStart),
        ),
        (
            "AddClip start above the time bound",
            add_clip(first, asset, MAX_TIME + 1, 0, 10),
            invalid(ClipStart),
        ),
        (
            "AddClip zero length",
            add_clip(first, asset, 0, 0, 0),
            invalid(ClipLength),
        ),
        (
            "AddClip negative length",
            add_clip(first, asset, 0, 0, -1),
            invalid(ClipLength),
        ),
        (
            "AddClip negative source offset",
            add_clip(first, asset, 0, -1, 10),
            invalid(SourceOffset),
        ),
        (
            "AddClip source range beyond the asset",
            add_clip(first, asset, 0, 9_990, 20),
            invalid(SourceRange),
        ),
        (
            "AddClip derived end beyond the time bound",
            add_clip(first, asset, MAX_TIME - 1, 0, 100),
            invalid(ClipEnd),
        ),
        (
            "RemoveClip missing",
            Command::RemoveClip { id: no_clip },
            Expect::MissingClip(no_clip),
        ),
        (
            "MoveClip missing clip",
            Command::MoveClip {
                id: no_clip,
                track: first,
                start: Tick(0),
            },
            Expect::MissingClip(no_clip),
        ),
        (
            "MoveClip missing track",
            Command::MoveClip {
                id: clip,
                track: no_track,
                start: Tick(0),
            },
            Expect::MissingTrack(no_track),
        ),
        (
            "MoveClip negative start",
            Command::MoveClip {
                id: clip,
                track: first,
                start: Tick(-1),
            },
            invalid(ClipStart),
        ),
        (
            "MoveClip start above the time bound",
            Command::MoveClip {
                id: clip,
                track: first,
                start: Tick(MAX_TIME + 1),
            },
            invalid(ClipStart),
        ),
        (
            "MoveClip derived end beyond the time bound",
            Command::MoveClip {
                id: edge,
                track: second,
                start: Tick(MAX_TIME - 99),
            },
            invalid(ClipEnd),
        ),
        (
            "TrimClip missing clip",
            trim(no_clip, 0, 0, 10),
            Expect::MissingClip(no_clip),
        ),
        (
            "TrimClip negative start",
            trim(clip, -1, 0, 10),
            invalid(ClipStart),
        ),
        (
            "TrimClip zero length",
            trim(clip, 0, 0, 0),
            invalid(ClipLength),
        ),
        (
            "TrimClip negative source offset",
            trim(clip, 0, -1, 10),
            invalid(SourceOffset),
        ),
        (
            "TrimClip source range beyond the asset",
            trim(clip, 0, 9_990, 20),
            invalid(SourceRange),
        ),
        (
            "TrimClip derived end beyond the time bound",
            trim(edge, MAX_TIME - 100, 0, 2_501),
            invalid(ClipEnd),
        ),
        (
            "SetTempoMap that pushes a clip end beyond the time bound",
            Command::SetTempoMap {
                tempo_map: TempoMap::constant(Tempo::from_bpm(240).unwrap()),
            },
            invalid(ClipEnd),
        ),
        (
            "AddDevice missing track",
            add_device(no_track, 0, BTreeMap::new()),
            Expect::MissingTrack(no_track),
        ),
        (
            "AddDevice position beyond the end",
            add_device(first, 2, BTreeMap::new()),
            invalid(DevicePosition),
        ),
        (
            "AddDevice on a full track",
            add_device(crowded, 0, BTreeMap::new()),
            invalid(DeviceCount),
        ),
        (
            "AddDevice with too many parameters",
            add_device(first, 0, params(1_025)),
            invalid(ParamCount),
        ),
        (
            "AddDevice with a NaN parameter",
            add_device(first, 0, BTreeMap::from([(level.clone(), f64::NAN)])),
            invalid(ParamValue),
        ),
        (
            "AddDevice with a parameter above one",
            add_device(first, 0, BTreeMap::from([(level.clone(), 1.5)])),
            invalid(ParamValue),
        ),
        (
            "RemoveDevice missing",
            Command::RemoveDevice { id: no_device },
            Expect::MissingDevice(no_device),
        ),
        (
            "MoveDevice missing device",
            Command::MoveDevice {
                id: no_device,
                track: first,
                position: 0,
            },
            Expect::MissingDevice(no_device),
        ),
        (
            "MoveDevice missing track",
            Command::MoveDevice {
                id: device,
                track: no_track,
                position: 0,
            },
            Expect::MissingTrack(no_track),
        ),
        (
            "MoveDevice position beyond the end",
            Command::MoveDevice {
                id: device,
                track: second,
                position: 1,
            },
            invalid(DevicePosition),
        ),
        (
            "MoveDevice into a full track",
            Command::MoveDevice {
                id: device,
                track: crowded,
                position: 0,
            },
            invalid(DeviceCount),
        ),
        (
            "SetDeviceEnabled missing device",
            Command::SetDeviceEnabled {
                id: no_device,
                enabled: false,
            },
            Expect::MissingDevice(no_device),
        ),
        (
            "SetDeviceParam missing device",
            Command::SetDeviceParam {
                id: no_device,
                key: level.clone(),
                value: 0.5,
            },
            Expect::MissingDevice(no_device),
        ),
        (
            "SetDeviceParam NaN value",
            Command::SetDeviceParam {
                id: device,
                key: level.clone(),
                value: f64::NAN,
            },
            invalid(ParamValue),
        ),
        (
            "SetDeviceParam value above one",
            Command::SetDeviceParam {
                id: device,
                key: level.clone(),
                value: 2.0,
            },
            invalid(ParamValue),
        ),
        (
            "SetDeviceParam new key on a device with 1024 parameters",
            Command::SetDeviceParam {
                id: heavy,
                key: level,
                value: 0.5,
            },
            invalid(ParamCount),
        ),
        (
            "Batch empty",
            Command::Batch(Vec::new()),
            invalid(EmptyBatch),
        ),
    ]
}

fn assert_unchanged(project: &Project, before: &Frozen, bytes: &str, title: &str) {
    assert_eq!(project.next_id(), before.next_id(), "{title}: next_id");
    assert_eq!(save_to_string(project), bytes, "{title}: bytes");
    assert_eq!(bytes, before.bytes(), "{title}: frozen bytes");
    before.assert_unchanged(project);
}

fn with_next_id(serialized: &str, next_id: u64) -> String {
    let value: Value = serde_json::from_str(serialized).unwrap();
    let previous = value["next_id"].as_u64().unwrap();
    serialized.replacen(
        &format!("\"next_id\": {previous}"),
        &format!("\"next_id\": {next_id}"),
        1,
    )
}

#[test]
fn every_failing_branch_of_every_command_leaves_the_project_and_history_untouched() {
    let (mut project, world) = world();
    let before = Frozen::of(&project);
    let bytes = save_to_string(&project);
    let cases = failing_cases(world);
    assert!(cases.len() >= 60);
    for (title, command, expect) in cases {
        match project.apply(command.clone()) {
            Err(error) => assert!(expect.matches(&error), "{title}: got {error:?}"),
            Ok(_) => panic!("{title}: accepted"),
        }
        assert_unchanged(&project, &before, &bytes, title);
        let mut history = History::new();
        assert!(history.do_(&mut project, command).is_err(), "{title}");
        assert_eq!(
            (history.undo_len(), history.redo_len(), history.is_dirty()),
            (0, 0, false),
            "{title}: history recorded a failure"
        );
        assert_unchanged(&project, &before, &bytes, title);
    }
}

#[test]
fn an_exhausted_allocator_fails_every_add_command_and_every_batch_holding_one() {
    let (project, world) = world();
    let mut value: Value = serde_json::from_str(&save_to_string(&project)).unwrap();
    value["next_id"] = json!(u64::MAX);
    let mut project = open_from_string(&value.to_string()).unwrap();
    let before = Frozen::of(&project);
    let bytes = save_to_string(&project);
    let adds = [
        Command::AddTrack { name: "New".into() },
        add_asset("audio/new.wav", &"e".repeat(64), 1, 48_000, 10),
        add_clip(world.first, world.asset, 0, 0, 10),
        add_device(world.first, 0, BTreeMap::new()),
    ];
    for command in adds.iter().cloned() {
        assert!(matches!(project.apply(command), Err(Error::IdExhausted)));
        assert_unchanged(&project, &before, &bytes, "single add");
    }
    for command in adds {
        let batch = Command::Batch(vec![
            Command::RenameTrack {
                id: world.first,
                name: "Renamed first".into(),
            },
            Command::RemoveClip { id: world.clip },
            command,
        ]);
        assert!(matches!(project.apply(batch), Err(Error::IdExhausted)));
        assert_unchanged(&project, &before, &bytes, "batch with an add");
    }
    project
        .apply(Command::RemoveClip { id: world.clip })
        .unwrap();
}

fn valid_batch(world: World, next_id: u64) -> Vec<Command> {
    vec![
        Command::AddTrack {
            name: "Batch".into(),
        },
        add_asset("audio/batch.wav", &"c".repeat(64), 1, 96_000, 50_000),
        Command::AddClip {
            track: TrackId(next_id),
            asset: AssetId(next_id + 1),
            start: Tick(2_000),
            source_offset: 0,
            source_frames: 500,
        },
        Command::SetTempoMap {
            tempo_map: TempoMap::constant(Tempo::from_bpm(60).unwrap()),
        },
        add_device(world.first, 1, BTreeMap::new()),
        Command::SetDeviceParam {
            id: world.device,
            key: ParamKey::new("p0000").unwrap(),
            value: 0.75,
        },
        Command::MoveClip {
            id: world.clip,
            track: TrackId(next_id),
            start: Tick(7),
        },
        Command::SetTrackMix {
            id: world.first,
            mix: mix(2.0, -0.5),
        },
    ]
}

#[test]
fn a_batch_with_dependent_ids_applies_and_undoes_as_one_unit() {
    let (mut project, world) = world();
    let bytes = save_to_string(&project);
    let high_water = project.next_id() + 4;
    let commands = valid_batch(world, project.next_id());
    let applied = project.apply(Command::Batch(commands)).unwrap();
    assert_eq!(project.next_id(), high_water);
    assert_eq!(project.tracks().len(), 4);
    assert_eq!(project.clips().len(), 3);
    assert_eq!(project.clips()[&world.clip].start, Tick(7));
    let after = save_to_string(&project);

    applied.undo(&mut project).unwrap();
    assert_eq!(save_to_string(&project), with_next_id(&bytes, high_water));
    applied.redo(&mut project).unwrap();
    assert_eq!(save_to_string(&project), after);
    assert_eq!(open_from_string(&after).unwrap(), project);
}

#[test]
fn a_failing_batch_rolls_back_every_earlier_command_wherever_the_failure_sits() {
    let (mut project, world) = world();
    let before = Frozen::of(&project);
    let bytes = save_to_string(&project);
    let commands = valid_batch(world, project.next_id());
    let failing = Command::RemoveClip { id: ClipId(9_999) };
    for position in 0..=commands.len() {
        let mut batch = commands.clone();
        batch.insert(position, failing.clone());
        let error = project.apply(Command::Batch(batch)).unwrap_err();
        assert!(
            matches!(error, Error::MissingClip(ClipId(9_999))),
            "failure at {position}: {error:?}"
        );
        assert_unchanged(&project, &before, &bytes, &format!("failure at {position}"));
    }
    for position in 0..commands.len() {
        let mut batch = commands.clone();
        batch[position] = failing.clone();
        assert!(project.apply(Command::Batch(batch)).is_err());
        assert_unchanged(&project, &before, &bytes, &format!("replaced {position}"));
    }
}

#[test]
fn nested_batches_roll_back_as_a_whole_and_inner_failures_surface() {
    let (mut project, world) = world();
    let before = Frozen::of(&project);
    let bytes = save_to_string(&project);
    let commands = valid_batch(world, project.next_id());
    let inner_failure = Command::Batch(vec![
        Command::RenameTrack {
            id: world.second,
            name: "Inner".into(),
        },
        Command::RemoveClip { id: ClipId(9_999) },
    ]);
    let mut outer = commands.clone();
    outer.push(inner_failure);
    assert!(matches!(
        project.apply(Command::Batch(outer)),
        Err(Error::MissingClip(ClipId(9_999)))
    ));
    assert_unchanged(&project, &before, &bytes, "inner failure");

    let outer = vec![
        Command::Batch(commands[..4].to_vec()),
        Command::Batch(commands[4..].to_vec()),
        Command::RemoveDevice {
            id: DeviceId(9_999),
        },
    ];
    assert!(matches!(
        project.apply(Command::Batch(outer)),
        Err(Error::MissingDevice(DeviceId(9_999)))
    ));
    assert_unchanged(&project, &before, &bytes, "failure after two inner batches");

    let outer = vec![
        Command::Batch(commands[..4].to_vec()),
        Command::Batch(commands[4..].to_vec()),
    ];
    let applied = project.apply(Command::Batch(outer)).unwrap();
    applied.undo(&mut project).unwrap();
    assert_eq!(
        save_to_string(&project),
        with_next_id(&bytes, project.next_id())
    );
}

#[test]
fn the_same_command_twice_fails_on_the_second_and_restores_the_first() {
    let (mut project, world) = world();
    let before = Frozen::of(&project);
    let bytes = save_to_string(&project);
    for (command, expected) in [
        (
            Command::RemoveClip { id: world.clip },
            Expect::MissingClip(world.clip),
        ),
        (
            Command::RemoveDevice { id: world.device },
            Expect::MissingDevice(world.device),
        ),
        (
            Command::RemoveTrack { id: world.crowded },
            Expect::MissingTrack(world.crowded),
        ),
    ] {
        let error = project
            .apply(Command::Batch(vec![command.clone(), command]))
            .unwrap_err();
        assert!(expected.matches(&error), "{error:?}");
        assert_unchanged(&project, &before, &bytes, "doubled command");
    }
}

#[test]
fn an_undo_that_fails_part_way_restores_every_step_it_had_already_undone() {
    let (mut project, world) = world();
    let temp = TrackId(project.next_id());
    let applied = project
        .apply(Command::Batch(vec![
            Command::AddTrack {
                name: "Temp".into(),
            },
            add_clip(temp, world.asset, 5, 0, 100),
        ]))
        .unwrap();
    project
        .add_clip(temp, world.asset, Tick(50), 0, 10)
        .unwrap();
    let before = Frozen::of(&project);
    let bytes = save_to_string(&project);

    assert!(matches!(
        applied.undo(&mut project),
        Err(Error::TrackInUse(found)) if found == temp
    ));
    assert_unchanged(&project, &before, &bytes, "partial undo");
}

#[test]
fn a_redo_that_fails_part_way_restores_every_step_it_had_already_redone() {
    let (mut project, _) = world();
    let applied = project
        .apply(Command::Batch(vec![
            Command::AddTrack {
                name: "Temp".into(),
            },
            add_asset("audio/redo.wav", &"f".repeat(64), 1, 48_000, 100),
        ]))
        .unwrap();
    applied.undo(&mut project).unwrap();
    project
        .add_asset("AUDIO/REDO.WAV", "0".repeat(64), 1, 48_000, 100)
        .unwrap();
    let before = Frozen::of(&project);
    let bytes = save_to_string(&project);

    assert!(matches!(
        applied.redo(&mut project),
        Err(Error::InvariantViolation(
            InvariantViolation::AssetPathDuplicate
        ))
    ));
    assert_unchanged(&project, &before, &bytes, "partial redo");
}

#[test]
fn a_failed_undo_restores_what_the_project_held_not_what_the_entry_recorded() {
    let (mut project, world) = world();
    let temp = TrackId(project.next_id());
    let applied = project
        .apply(Command::Batch(vec![
            Command::AddTrack {
                name: "Temp".into(),
            },
            Command::RenameTrack {
                id: world.first,
                name: "Y".into(),
            },
        ]))
        .unwrap();
    project
        .apply(Command::RenameTrack {
            id: world.first,
            name: "Z".into(),
        })
        .unwrap();
    project
        .add_clip(temp, world.asset, Tick(50), 0, 10)
        .unwrap();
    let before = Frozen::of(&project);
    let bytes = save_to_string(&project);

    assert!(matches!(
        applied.undo(&mut project),
        Err(Error::TrackInUse(found)) if found == temp
    ));
    assert_unchanged(&project, &before, &bytes, "undo after outside edits");
    assert_eq!(project.tracks()[0].name, "Z");
}
