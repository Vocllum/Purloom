#![allow(dead_code)]

use std::collections::BTreeMap;

use purloom_core::{
    AssetId, ClipCopyMode, ClipId, Command, DeviceId, LauncherSlot, LoopRange, Meter, MeterMap,
    ModuleKind, ParamKey, Project, Tempo, TempoMap, Tick, TrackId, TrackMix,
};

use crate::naive::MAX_TIME;

pub struct SplitMix64(pub u64);

impl SplitMix64 {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        value ^ (value >> 31)
    }

    pub fn choose(&mut self, count: usize) -> usize {
        (self.next() % count as u64) as usize
    }
}

pub fn fixture(track_count: usize) -> (Project, AssetId, Vec<TrackId>, Vec<ClipId>) {
    let mut project = Project::new();
    let asset = project
        .add_asset("audio/source.wav", "a".repeat(64), 2, 48_000, 10_000)
        .unwrap();
    let tracks: Vec<_> = (0..track_count)
        .map(|index| project.add_track(format!("Track {index}")).unwrap())
        .collect();
    let clips = (0..8)
        .map(|index| {
            project
                .add_clip(
                    tracks[index % track_count],
                    asset,
                    Tick(index as i64 * 100),
                    10,
                    40,
                )
                .unwrap()
        })
        .collect();
    (project, asset, tracks, clips)
}

pub const KIND_NAMES: [&str; 20] = [
    "AddTrack",
    "RemoveTrack",
    "RenameTrack",
    "MoveTrack",
    "SetTrackMix",
    "AddAsset",
    "RemoveAsset",
    "AddClip",
    "RemoveClip",
    "MoveClip",
    "TrimClip",
    "SetTempoMap",
    "SetMeterMap",
    "AddDevice",
    "RemoveDevice",
    "MoveDevice",
    "SetDeviceEnabled",
    "SetDeviceParam",
    "Batch",
    "SetLoopRange",
];

pub const CLIP_POOL_KIND_NAMES: [&str; 26] = [
    "AddTrack",
    "RemoveTrack",
    "RenameTrack",
    "MoveTrack",
    "SetTrackMix",
    "AddAsset",
    "RemoveAsset",
    "AddClip",
    "RemoveClip",
    "MoveClip",
    "TrimClip",
    "SetTempoMap",
    "SetMeterMap",
    "AddDevice",
    "RemoveDevice",
    "MoveDevice",
    "SetDeviceEnabled",
    "SetDeviceParam",
    "Batch",
    "SetLoopRange",
    "DuplicateClipLinked",
    "LinkClips",
    "MakeClipUnique",
    "CopyToLauncherMode",
    "CopyToArrangerMode",
    "ClearLauncherSlot",
];

pub fn command_kind(command: &Command) -> usize {
    match command {
        Command::AddTrack { .. } => 0,
        Command::RemoveTrack { .. } => 1,
        Command::RenameTrack { .. } => 2,
        Command::MoveTrack { .. } => 3,
        Command::SetTrackMix { .. } => 4,
        Command::AddAsset { .. } => 5,
        Command::RemoveAsset { .. } => 6,
        Command::AddClip { .. } => 7,
        Command::RemoveClip { .. } => 8,
        Command::MoveClip { .. } => 9,
        Command::TrimClip { .. } => 10,
        Command::SetTempoMap { .. } => 11,
        Command::SetMeterMap { .. } => 12,
        Command::AddDevice { .. } => 13,
        Command::RemoveDevice { .. } => 14,
        Command::MoveDevice { .. } => 15,
        Command::SetDeviceEnabled { .. } => 16,
        Command::SetDeviceParam { .. } => 17,
        Command::Batch(_) => 18,
        Command::SetLoopRange(_) => 19,
        Command::DuplicateClipLinked { .. } => 20,
        Command::LinkClips { .. } => 21,
        Command::MakeClipUnique { .. } => 22,
        Command::CopyToLauncherMode { .. } => 23,
        Command::CopyToArrangerMode { .. } => 24,
        Command::ClearLauncherSlot { .. } => 25,
        Command::SetEdgeFades(_)
        | Command::CopyToLauncher { .. }
        | Command::CopyToArranger { .. }
        | Command::SetDeviceAsset { .. }
        | Command::AddSuiteDevice { .. }
        | Command::AddNode { .. }
        | Command::RemoveNode { .. }
        | Command::SetNodePosition { .. }
        | Command::DuplicateAudioClip { .. }
        | Command::SetClipStretch { .. }
        | Command::CropStretchedClip { .. }
        | Command::SplitStretchedClip { .. }
        | Command::Connect { .. }
        | Command::Disconnect { .. }
        | Command::SetWireAmount { .. }
        | Command::SetSuitePorts { .. }
        | Command::SetExposed { .. }
        | Command::SetPresets { .. }
        | Command::SetPanel { .. }
        | Command::AddNoteClip { .. }
        | Command::DuplicateNoteClip { .. }
        | Command::MoveNoteClip { .. }
        | Command::MoveNoteClipTo { .. }
        | Command::ResizeNoteClip { .. }
        | Command::SplitNoteClip { .. }
        | Command::RemoveNoteClip { .. }
        | Command::AddNotes { .. }
        | Command::RemoveNotes { .. }
        | Command::SetNotes { .. }
        | Command::EditNotes { .. }
        | Command::DuplicateDevice { .. }
        | Command::ReplaceInstance { .. }
        | Command::AddLane { .. }
        | Command::RemoveLane { .. }
        | Command::RetargetLane { .. }
        | Command::EditLane { .. }
        | Command::RemovePanel { .. }
        | Command::NestClipsToContainer { .. }
        | Command::AddContainerChild { .. }
        | Command::RemoveContainerChild { .. }
        | Command::MoveContainer { .. }
        | Command::ResizeContainer { .. }
        | Command::UnpackContainer { .. }
        | Command::AddTakeLane { .. }
        | Command::SetTakeLaneSourceClip { .. }
        | Command::SetCompRegion { .. }
        | Command::RemoveTakeLane { .. }
        | Command::AddTrackWithKind { .. }
        | Command::SetTrackKind { .. }
        | Command::SetTrackParent { .. }
        | Command::SetTrackSends { .. }
        | Command::SetCueRouting { .. }
        | Command::SetClipMixProps { .. }
        | Command::SetNoteExpression { .. }
        | Command::SetSegmentCurve { .. }
        | Command::SetCurveLane { .. }
        | Command::SetClipWarpSpec { .. }
        | Command::SetDeviceSurface { .. }
        | Command::SetPanelSurface { .. }
        | Command::SetProjectStudioFlags { .. }
        | Command::SetTrackUiMeta { .. }
        | Command::SetSavedInsert { .. }
        | Command::SetTrackIo { .. }
        | Command::SetClipColor { .. } => {
            unreachable!("the legacy generator does not produce this command")
        }
    }
}

pub const KINDS_THAT_CANNOT_FAIL: [usize; 2] = [0, 12];
pub const RATES: [u32; 7] = [8_000, 22_050, 44_100, 48_000, 88_200, 96_000, 192_000];
pub const BPMS: [u32; 8] = [10, 60, 90, 120, 128, 174, 480, 999];

pub fn track_id(project: &Project, random: &mut SplitMix64) -> TrackId {
    let ids: Vec<_> = project.tracks().iter().map(|track| track.id).collect();
    if ids.is_empty() || random.choose(12) == 0 {
        TrackId(9_000_000 + random.next() % 100)
    } else {
        ids[random.choose(ids.len())]
    }
}

pub fn removable_track_id(project: &Project, random: &mut SplitMix64) -> TrackId {
    let empty: Vec<_> = project
        .tracks()
        .iter()
        .map(|track| track.id)
        .filter(|id| project.clips_on_track(*id).next().is_none())
        .collect();
    if empty.is_empty() || random.choose(10) < 3 {
        track_id(project, random)
    } else {
        empty[random.choose(empty.len())]
    }
}

pub fn asset_id(project: &Project, random: &mut SplitMix64) -> AssetId {
    let ids: Vec<_> = project.assets().keys().copied().collect();
    if ids.is_empty() || random.choose(12) == 0 {
        AssetId(9_000_000 + random.next() % 100)
    } else {
        ids[random.choose(ids.len())]
    }
}

pub fn clip_id(project: &Project, random: &mut SplitMix64) -> ClipId {
    let ids: Vec<_> = project.clips().keys().copied().collect();
    if ids.is_empty() || random.choose(12) == 0 {
        ClipId(9_000_000 + random.next() % 100)
    } else {
        ids[random.choose(ids.len())]
    }
}

pub fn device_id(project: &Project, random: &mut SplitMix64) -> DeviceId {
    let ids: Vec<_> = project
        .tracks()
        .iter()
        .flat_map(|track| track.devices.iter().map(|device| device.id))
        .collect();
    if ids.is_empty() || random.choose(12) == 0 {
        DeviceId(9_000_000 + random.next() % 100)
    } else {
        ids[random.choose(ids.len())]
    }
}

pub fn random_start(random: &mut SplitMix64) -> Tick {
    match random.choose(40) {
        0 => Tick(MAX_TIME - random.choose(200) as i64),
        1 => Tick(-1 - random.choose(5) as i64),
        2 => Tick(MAX_TIME + 1 + random.choose(3) as i64),
        _ => Tick(random.choose(20_000) as i64),
    }
}

pub fn random_source_range(random: &mut SplitMix64) -> (i64, i64) {
    match random.choose(40) {
        0 => (-1, 10),
        1 => (0, 0),
        2 => (0, -5),
        3 => (9_999_999, 10),
        4 => (i64::MAX, 1),
        5 => (1, i64::MAX),
        _ => (random.choose(4_000) as i64, random.choose(5_000) as i64 + 1),
    }
}

pub fn random_param_value(random: &mut SplitMix64) -> f64 {
    match random.choose(24) {
        0 => 1.5,
        1 => -0.25,
        2 => f64::NAN,
        3 => -0.0,
        4 => 0.0,
        5 => 1.0,
        6 => f64::INFINITY,
        _ => (random.next() >> 11) as f64 / (1_u64 << 53) as f64,
    }
}

pub fn random_key(random: &mut SplitMix64) -> ParamKey {
    ParamKey::new(format!("p{}", random.choose(12))).unwrap()
}

pub fn random_kind(random: &mut SplitMix64) -> ModuleKind {
    ModuleKind::new(["gain", "filter", "delay", "comp"][random.choose(4)]).unwrap()
}

pub fn random_mix(random: &mut SplitMix64) -> TrackMix {
    let gain = match random.choose(20) {
        0 => 4.0001,
        1 => -0.0,
        2 => f32::NAN,
        3 => 4.0,
        4 => 0.0,
        _ => (random.next() % 4_001) as f32 / 1_000.0,
    };
    let pan = match random.choose(20) {
        0 => 1.0001,
        1 => -0.0,
        2 => f32::INFINITY,
        3 => -1.0,
        _ => (random.next() % 2_001) as f32 / 1_000.0 - 1.0,
    };
    TrackMix {
        gain,
        pan,
        mute: random.choose(2) == 0,
        solo: random.choose(3) == 0,
    }
}

pub fn random_tempo_map(random: &mut SplitMix64) -> TempoMap {
    let initial = Tempo::from_bpm(BPMS[random.choose(BPMS.len())]).unwrap();
    let mut tick = 0;
    let mut changes = Vec::new();
    for _ in 0..random.choose(4) {
        tick += 1 + random.choose(6_000) as i64;
        let milli_bpm = 10_000 + (random.next() % 989_001) as u32;
        changes.push((Tick(tick), Tempo::from_milli_bpm(milli_bpm).unwrap()));
    }
    TempoMap::new(initial, &changes).unwrap()
}

pub fn random_meter(random: &mut SplitMix64) -> Meter {
    let denominator = [1, 2, 4, 8, 16, 32][random.choose(6)];
    Meter::new(1 + random.choose(12) as u8, denominator).unwrap()
}

pub fn random_meter_map(random: &mut SplitMix64) -> MeterMap {
    let mut entries = vec![(Tick(0), random_meter(random))];
    let mut tick = 0;
    for _ in 0..random.choose(3) {
        tick += 1 + random.choose(5_000) as i64;
        entries.push((Tick(tick), random_meter(random)));
    }
    MeterMap::new(&entries).unwrap()
}

pub fn random_loop_range(random: &mut SplitMix64) -> Option<LoopRange> {
    let (start, end) = match random.choose(12) {
        0 => return None,
        1 => (5, 5),
        2 => (9, 3),
        3 => (-1, 100),
        4 => (0, MAX_TIME + 1),
        5 => (0, MAX_TIME),
        6 => (MAX_TIME - 1, MAX_TIME),
        _ => {
            let start = random.choose(20_000) as i64;
            (start, start + 1 + random.choose(20_000) as i64)
        }
    };
    Some(LoopRange {
        start: Tick(start),
        end: Tick(end),
    })
}

pub fn random_asset(random: &mut SplitMix64) -> Command {
    let mut rel_path = format!("audio/generated-{}.wav", random.choose(40));
    match random.choose(24) {
        0 => rel_path = rel_path.to_uppercase(),
        1 => {
            rel_path = [
                "../x.wav",
                "CON.wav",
                "a:b.wav",
                "trail.",
                "audio/NUL.txt",
                "x\\y.wav",
                "",
                "audio//a.wav",
                "LPT1",
                "aux ",
                "a<b.wav",
                "what?.wav",
                "tab\t.wav",
                "pipe|.wav",
            ][random.choose(14)]
            .to_owned();
        }
        _ => {}
    }
    let content_hash = match random.choose(20) {
        0 => "c".repeat(63),
        1 => "B".repeat(64),
        _ => "b".repeat(64),
    };
    let channels = match random.choose(30) {
        0 => 0,
        1 => 129,
        2 => 128,
        _ => 1 + random.choose(2) as u16,
    };
    let sample_rate = match random.choose(30) {
        0 => 7_999,
        1 => 192_001,
        _ => RATES[random.choose(RATES.len())],
    };
    let frames = [20_000, 100_000, 20_000, 0, MAX_TIME, 50_000, -1][random.choose(7)];
    Command::AddAsset {
        rel_path,
        content_hash,
        channels,
        sample_rate,
        frames,
    }
}

pub fn random_batch(project: &Project, random: &mut SplitMix64, depth: u32) -> Command {
    let next = project.next_id();
    let (offset, frames) = random_source_range(random);
    match random.choose(6) {
        0 => Command::Batch(vec![
            Command::AddTrack {
                name: "Batch track".into(),
            },
            Command::AddClip {
                track: TrackId(next),
                asset: asset_id(project, random),
                start: random_start(random),
                source_offset: offset,
                source_frames: frames,
            },
        ]),
        1 => Command::Batch(vec![
            Command::AddAsset {
                rel_path: format!("audio/batch-{}.wav", random.next()),
                content_hash: "d".repeat(64),
                channels: 2,
                sample_rate: RATES[random.choose(RATES.len())],
                frames: 30_000,
            },
            Command::AddClip {
                track: track_id(project, random),
                asset: AssetId(next),
                start: random_start(random),
                source_offset: offset,
                source_frames: frames,
            },
        ]),
        2 => Command::Batch(vec![
            Command::AddTrack {
                name: "Chain".into(),
            },
            Command::AddDevice {
                track: TrackId(next),
                position: 0,
                kind: random_kind(random),
                module_version: 1,
                enabled: true,
                params: BTreeMap::new(),
            },
            Command::SetDeviceParam {
                id: DeviceId(next + 1),
                key: random_key(random),
                value: random_param_value(random),
            },
        ]),
        _ => Command::Batch(
            (0..random.choose(5))
                .map(|_| random_command(project, random, depth + 1))
                .collect(),
        ),
    }
}

pub fn random_command(project: &Project, random: &mut SplitMix64, depth: u32) -> Command {
    let (offset, frames) = random_source_range(random);
    match random.choose(109) {
        0..=1 => Command::AddTrack {
            name: ["Track", "Quote \"d\"", "emoji 🎵", "音轨", "back\\slash"][random.choose(5)]
                .into(),
        },
        2..=7 => Command::RemoveTrack {
            id: removable_track_id(project, random),
        },
        8..=9 => Command::RenameTrack {
            id: track_id(project, random),
            name: format!("Renamed {}", random.choose(100)),
        },
        10..=11 => Command::MoveTrack {
            id: track_id(project, random),
            position: random.choose(project.tracks().len() + 1),
        },
        12..=15 => Command::SetTrackMix {
            id: track_id(project, random),
            mix: random_mix(random),
        },
        16..=19 => random_asset(random),
        20..=23 => Command::RemoveAsset {
            id: asset_id(project, random),
        },
        24..=34 => Command::AddClip {
            track: track_id(project, random),
            asset: asset_id(project, random),
            start: random_start(random),
            source_offset: offset,
            source_frames: frames,
        },
        35..=43 => Command::RemoveClip {
            id: clip_id(project, random),
        },
        44..=53 => Command::MoveClip {
            id: clip_id(project, random),
            track: track_id(project, random),
            start: random_start(random),
        },
        54..=61 => Command::TrimClip {
            id: clip_id(project, random),
            start: random_start(random),
            source_offset: offset,
            source_frames: frames,
        },
        62..=65 => Command::SetTempoMap {
            tempo_map: random_tempo_map(random),
        },
        66..=67 => Command::SetMeterMap {
            meter_map: random_meter_map(random),
        },
        68..=73 => {
            let track = track_id(project, random);
            let length = project
                .tracks()
                .iter()
                .find(|entry| entry.id == track)
                .map_or(0, |entry| entry.devices.len());
            Command::AddDevice {
                track,
                position: random.choose(length + 2),
                kind: random_kind(random),
                module_version: 1 + random.choose(3) as u32,
                enabled: random.choose(2) == 0,
                params: (0..random.choose(4))
                    .map(|_| (random_key(random), random_param_value(random)))
                    .collect(),
            }
        }
        74..=77 => Command::RemoveDevice {
            id: device_id(project, random),
        },
        78..=81 => Command::MoveDevice {
            id: device_id(project, random),
            track: track_id(project, random),
            position: random.choose(4),
        },
        82..=84 => Command::SetDeviceEnabled {
            id: device_id(project, random),
            enabled: random.choose(2) == 0,
        },
        85..=92 => Command::SetDeviceParam {
            id: device_id(project, random),
            key: random_key(random),
            value: random_param_value(random),
        },
        93..=95 => Command::SetLoopRange(random_loop_range(random)),
        _ if depth < 2 => random_batch(project, random, depth),
        _ => Command::AddTrack {
            name: "Nested".into(),
        },
    }
}

pub fn any_clip_id(project: &Project, random: &mut SplitMix64) -> ClipId {
    let mut ids: Vec<ClipId> = project.clips().keys().copied().collect();
    ids.extend(project.launcher_slots().values().map(|clip| clip.id()));
    if ids.is_empty() || random.choose(10) == 0 {
        ClipId(9_000_000 + random.next() % 100)
    } else {
        ids[random.choose(ids.len())]
    }
}

pub fn launcher_slot(project: &Project, random: &mut SplitMix64) -> LauncherSlot {
    let existing: Vec<LauncherSlot> = project.launcher_slots().keys().copied().collect();
    if !existing.is_empty() && random.choose(2) == 0 {
        return existing[random.choose(existing.len())];
    }
    LauncherSlot {
        track: track_id(project, random),
        scene: random.choose(4) as u32,
    }
}

pub fn random_command_with_clip_pools(
    project: &Project,
    random: &mut SplitMix64,
    depth: u32,
) -> Command {
    match random.choose(139) {
        109..=114 => Command::DuplicateClipLinked {
            id: any_clip_id(project, random),
            track: track_id(project, random),
            start: random_start(random),
        },
        115..=120 => Command::LinkClips {
            source: any_clip_id(project, random),
            target: any_clip_id(project, random),
        },
        121..=125 => Command::MakeClipUnique {
            id: any_clip_id(project, random),
        },
        126..=130 => Command::CopyToLauncherMode {
            clip: clip_id(project, random),
            slot: launcher_slot(project, random),
            mode: if random.choose(2) == 0 {
                ClipCopyMode::Link
            } else {
                ClipCopyMode::Copy
            },
        },
        131..=135 => Command::CopyToArrangerMode {
            slot: launcher_slot(project, random),
            track: track_id(project, random),
            start: random_start(random),
            mode: if random.choose(2) == 0 {
                ClipCopyMode::Link
            } else {
                ClipCopyMode::Copy
            },
        },
        136..=138 => Command::ClearLauncherSlot {
            slot: launcher_slot(project, random),
        },
        _ => random_command(project, random, depth),
    }
}
