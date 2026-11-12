#[path = "common/naive.rs"]
mod naive;

use naive::{Model, MAX_TIME};
use purloom_core::{
    save_to_string, AssetId, ClipId, Command, DeviceId, Error, History, Meter, MeterMap,
    ModuleKind, ParamKey, Project, Tempo, TempoMap, Tick, TrackId, TrackMix,
};
use serde_json::Value;
use std::collections::BTreeMap;

fn fixture(track_count: usize) -> (Project, AssetId, Vec<TrackId>, Vec<ClipId>) {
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

fn move_clip(id: ClipId, track: TrackId, start: i64) -> Command {
    Command::MoveClip {
        id,
        track,
        start: Tick(start),
    }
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
fn history_restores_bytes_and_tracks_saved_positions_in_both_directions() {
    let (mut project, _, tracks, clips) = fixture(2);
    let initial = save_to_string(&project);
    let mut history = History::new();
    assert!(!history.is_dirty());
    assert!(!history.undo(&mut project).unwrap());
    assert!(!history.redo(&mut project).unwrap());
    assert_eq!((history.undo_len(), history.redo_len()), (0, 0));

    history
        .do_(&mut project, move_clip(clips[0], tracks[1], 111))
        .unwrap();
    let first = save_to_string(&project);
    assert!(history.is_dirty());
    assert_eq!((history.undo_len(), history.redo_len()), (1, 0));
    assert!(history.undo(&mut project).unwrap());
    assert_eq!(save_to_string(&project), initial);
    assert!(!history.is_dirty());
    assert!(history.redo(&mut project).unwrap());
    assert_eq!(save_to_string(&project), first);
    history.mark_saved();
    assert!(!history.is_dirty());

    history
        .do_(
            &mut project,
            Command::TrimClip {
                id: clips[1],
                start: Tick(222),
                source_offset: 333,
                source_frames: 444,
            },
        )
        .unwrap();
    let second = save_to_string(&project);
    assert!(history.is_dirty());
    assert!(history.undo(&mut project).unwrap());
    assert_eq!(save_to_string(&project), first);
    assert!(!history.is_dirty());
    assert!(history.undo(&mut project).unwrap());
    assert_eq!(save_to_string(&project), initial);
    assert!(history.is_dirty());
    assert!(history.redo(&mut project).unwrap());
    assert_eq!(save_to_string(&project), first);
    assert!(!history.is_dirty());
    assert!(history.redo(&mut project).unwrap());
    assert_eq!(save_to_string(&project), second);
    assert!(history.is_dirty());
}

#[test]
fn a_new_branch_clears_redo_and_cannot_reach_its_discarded_save_point() {
    let (mut project, _, tracks, clips) = fixture(1);
    let mut history = History::default();
    history
        .do_(&mut project, move_clip(clips[0], tracks[0], 10))
        .unwrap();
    history.mark_saved();
    history.undo(&mut project).unwrap();
    assert_eq!(history.redo_len(), 1);
    history
        .do_(&mut project, move_clip(clips[0], tracks[0], 10))
        .unwrap();
    assert!(history.is_dirty());
    assert_eq!(history.redo_len(), 0);
    assert!(!history.redo(&mut project).unwrap());
    history.undo(&mut project).unwrap();
    assert!(history.is_dirty());
    history.redo(&mut project).unwrap();
    assert!(history.is_dirty());
    history.mark_saved();
    assert!(!history.is_dirty());
}

#[test]
fn empty_groups_preserve_redo_and_record_nothing() {
    let (mut project, _, tracks, clips) = fixture(1);
    let initial = save_to_string(&project);
    let mut history = History::new();
    history.begin_group().unwrap();
    assert_eq!(history.undo_len(), 0);
    history.end_group().unwrap();
    assert_eq!((history.undo_len(), history.redo_len()), (0, 0));
    assert!(!history.is_dirty());
    history
        .do_(&mut project, move_clip(clips[0], tracks[0], 25))
        .unwrap();
    let moved = save_to_string(&project);
    history.undo(&mut project).unwrap();
    history.begin_group().unwrap();
    assert_eq!((history.undo_len(), history.redo_len()), (0, 1));
    history.end_group().unwrap();
    assert_eq!(save_to_string(&project), initial);
    assert!(!history.is_dirty());
    assert_eq!((history.undo_len(), history.redo_len()), (0, 1));
    history.redo(&mut project).unwrap();
    assert_eq!(save_to_string(&project), moved);
}

#[test]
fn drag_group_restores_first_state_and_redoes_last_state_as_one_step() {
    let (mut project, _, tracks, clips) = fixture(3);
    let initial = save_to_string(&project);
    let mut history = History::new();
    history.begin_group().unwrap();
    for start in 1..=100 {
        history
            .do_(
                &mut project,
                move_clip(clips[0], tracks[start % 3], start as i64),
            )
            .unwrap();
        assert_eq!(history.undo_len(), 1);
        assert!(history.is_dirty());
    }
    history
        .do_(
            &mut project,
            Command::TrimClip {
                id: clips[0],
                start: Tick(200),
                source_offset: 300,
                source_frames: 400,
            },
        )
        .unwrap();
    history
        .do_(&mut project, move_clip(clips[0], tracks[0], 500))
        .unwrap();
    history
        .do_(&mut project, move_clip(clips[1], tracks[2], 600))
        .unwrap();
    history
        .do_(&mut project, move_clip(clips[0], tracks[1], 700))
        .unwrap();
    let final_bytes = save_to_string(&project);
    history.end_group().unwrap();
    assert_eq!(history.undo_len(), 1);
    assert!(history.undo(&mut project).unwrap());
    assert_eq!(save_to_string(&project), initial);
    assert!(!history.is_dirty());
    assert_eq!((history.undo_len(), history.redo_len()), (0, 1));
    assert!(history.redo(&mut project).unwrap());
    assert_eq!(save_to_string(&project), final_bytes);
    assert_eq!(history.undo_len(), 1);
}

#[test]
fn save_points_inside_groups_track_the_current_position() {
    let (mut project, _, tracks, clips) = fixture(1);
    let mut history = History::new();
    history.begin_group().unwrap();
    history
        .do_(&mut project, move_clip(clips[0], tracks[0], 10))
        .unwrap();
    history.mark_saved();
    assert!(!history.is_dirty());
    history
        .do_(&mut project, move_clip(clips[0], tracks[0], 20))
        .unwrap();
    assert!(history.is_dirty());
    history.end_group().unwrap();
    history.undo(&mut project).unwrap();
    assert!(history.is_dirty());
    history.redo(&mut project).unwrap();
    assert!(history.is_dirty());

    history.begin_group().unwrap();
    history
        .do_(&mut project, move_clip(clips[0], tracks[0], 30))
        .unwrap();
    history.mark_saved();
    history.end_group().unwrap();
    assert!(!history.is_dirty());
    history.undo(&mut project).unwrap();
    assert!(history.is_dirty());
    history.redo(&mut project).unwrap();
    assert!(!history.is_dirty());
}

#[test]
fn group_lifecycle_errors_leave_project_and_history_unchanged() {
    let (mut project, _, tracks, clips) = fixture(1);
    let mut history = History::new();
    assert!(matches!(history.end_group(), Err(Error::NoOpenGroup)));
    history.begin_group().unwrap();
    assert!(matches!(
        history.begin_group(),
        Err(Error::GroupAlreadyOpen)
    ));
    let before = project.clone();
    assert!(matches!(history.undo(&mut project), Err(Error::GroupOpen)));
    assert!(matches!(history.redo(&mut project), Err(Error::GroupOpen)));
    assert_eq!(project, before);
    assert_eq!((history.undo_len(), history.redo_len()), (0, 0));
    assert!(!history.is_dirty());
    history
        .do_(&mut project, move_clip(clips[0], tracks[0], 10))
        .unwrap();
    let before = project.clone();
    assert!(matches!(history.undo(&mut project), Err(Error::GroupOpen)));
    assert!(matches!(history.redo(&mut project), Err(Error::GroupOpen)));
    assert_eq!(project, before);
    assert_eq!((history.undo_len(), history.redo_len()), (1, 0));
    assert!(history.is_dirty());
    history.end_group().unwrap();
    history.undo(&mut project).unwrap();
    assert!(!history.is_dirty());
}

#[test]
fn grouped_additions_undo_in_dependency_order_and_redo_original_ids() {
    let mut project = Project::new();
    let initial = save_to_string(&project);
    let mut history = History::new();
    history.begin_group().unwrap();
    history
        .do_(
            &mut project,
            Command::AddTrack {
                name: "Main".into(),
            },
        )
        .unwrap();
    let track = project.tracks()[0].id;
    history
        .do_(
            &mut project,
            Command::AddAsset {
                rel_path: "audio/source.wav".into(),
                content_hash: "A".repeat(64),
                channels: 2,
                sample_rate: 48_000,
                frames: 1_000,
            },
        )
        .unwrap();
    let asset = *project.assets().keys().next().unwrap();
    history
        .do_(
            &mut project,
            Command::AddClip {
                track,
                asset,
                start: Tick(100),
                source_offset: 200,
                source_frames: 300,
            },
        )
        .unwrap();
    let clip = *project.clips().keys().next().unwrap();
    let next_id = project.next_id();
    let forward = save_to_string(&project);
    history.end_group().unwrap();
    assert_eq!(history.undo_len(), 1);
    for _ in 0..3 {
        history.undo(&mut project).unwrap();
        assert_eq!(project.next_id(), next_id);
        assert_eq!(save_to_string(&project), with_next_id(&initial, next_id));
        assert!(!history.is_dirty());
        history.redo(&mut project).unwrap();
        assert_eq!(save_to_string(&project), forward);
        assert_eq!(project.tracks()[0].id, track);
        assert!(project.assets().contains_key(&asset));
        assert!(project.clips().contains_key(&clip));
        assert_eq!(project.next_id(), next_id);
    }
    history.undo(&mut project).unwrap();
    history
        .do_(
            &mut project,
            Command::AddTrack {
                name: "Later".into(),
            },
        )
        .unwrap();
    assert_eq!(project.tracks()[0].id, TrackId(next_id));
    assert_eq!(project.next_id(), next_id + 1);
    assert_eq!(history.redo_len(), 0);
}

#[test]
fn failed_commands_preserve_bytes_allocator_history_and_redo() {
    let (mut project, _, tracks, clips) = fixture(1);
    let mut history = History::new();
    history
        .do_(&mut project, move_clip(clips[0], tracks[0], 10))
        .unwrap();
    history.mark_saved();
    history.undo(&mut project).unwrap();
    let before = project.clone();
    let bytes = save_to_string(&project);
    for command in [
        move_clip(ClipId(u64::MAX), tracks[0], 10),
        move_clip(clips[0], TrackId(u64::MAX), 10),
        move_clip(clips[0], tracks[0], -1),
        Command::TrimClip {
            id: clips[0],
            start: Tick(0),
            source_offset: 9_999,
            source_frames: 2,
        },
        Command::AddAsset {
            rel_path: "../source.wav".into(),
            content_hash: "a".repeat(64),
            channels: 1,
            sample_rate: 48_000,
            frames: 100,
        },
        Command::RemoveClip {
            id: ClipId(u64::MAX),
        },
    ] {
        assert!(history.do_(&mut project, command).is_err());
        assert_eq!(project, before);
        assert_eq!(save_to_string(&project), bytes);
        assert_eq!((history.undo_len(), history.redo_len()), (0, 1));
        assert!(history.is_dirty());
    }
    history.begin_group().unwrap();
    assert!(history
        .do_(&mut project, move_clip(clips[0], tracks[0], -1))
        .is_err());
    history.end_group().unwrap();
    assert_eq!(project, before);
    assert_eq!((history.undo_len(), history.redo_len()), (0, 1));
    history.redo(&mut project).unwrap();
    assert!(!history.is_dirty());

    let saved = save_to_string(&project);
    history.begin_group().unwrap();
    history
        .do_(&mut project, move_clip(clips[0], tracks[0], 20))
        .unwrap();
    let before = project.clone();
    assert!(history
        .do_(&mut project, move_clip(clips[0], tracks[0], -1))
        .is_err());
    assert_eq!(project, before);
    assert_eq!((history.undo_len(), history.redo_len()), (2, 0));
    assert!(history.is_dirty());
    history.end_group().unwrap();
    history.undo(&mut project).unwrap();
    assert_eq!(save_to_string(&project), saved);
    assert!(!history.is_dirty());
}

#[test]
fn grouped_undo_and_redo_failures_roll_back_earlier_edits() {
    let (mut project, _, tracks, clips) = fixture(2);
    let mut history = History::new();
    history.begin_group().unwrap();
    history
        .do_(&mut project, move_clip(clips[0], tracks[1], 111))
        .unwrap();
    history
        .do_(&mut project, move_clip(clips[1], tracks[0], 222))
        .unwrap();
    history.end_group().unwrap();
    let removed = project.remove_clip(clips[0]).unwrap();
    let before = project.clone();
    assert!(history.undo(&mut project).is_err());
    assert_eq!(project, before);
    assert_eq!((history.undo_len(), history.redo_len()), (1, 0));
    assert!(history.is_dirty());

    project.restore_clip(removed).unwrap();
    history.undo(&mut project).unwrap();
    project.remove_clip(clips[1]).unwrap();
    let before = project.clone();
    assert!(history.redo(&mut project).is_err());
    assert_eq!(project, before);
    assert_eq!((history.undo_len(), history.redo_len()), (0, 1));
    assert!(!history.is_dirty());
}

#[test]
fn history_limit_keeps_save_point_clean_at_retained_boundary() {
    let (mut project, _, tracks, clips) = fixture(1);
    let mut history = History::with_limit(2);
    history
        .do_(&mut project, move_clip(clips[0], tracks[0], 10))
        .unwrap();
    let saved = save_to_string(&project);
    history.mark_saved();
    for start in [20, 30] {
        history
            .do_(&mut project, move_clip(clips[0], tracks[0], start))
            .unwrap();
    }
    assert_eq!(history.undo_len(), 2);
    history.undo(&mut project).unwrap();
    history.undo(&mut project).unwrap();
    assert_eq!(save_to_string(&project), saved);
    assert!(!history.is_dirty());
    assert!(!history.undo(&mut project).unwrap());
    history.redo(&mut project).unwrap();
    assert!(history.is_dirty());
    history.undo(&mut project).unwrap();
    assert!(!history.is_dirty());
    history.mark_saved();
    assert!(!history.is_dirty());
}

#[test]
fn zero_limit_and_single_group_limit_drop_whole_entries() {
    let (mut project, _, tracks, clips) = fixture(1);
    let mut history = History::with_limit(0);
    history
        .do_(&mut project, move_clip(clips[0], tracks[0], 10))
        .unwrap();
    assert_eq!((history.undo_len(), history.redo_len()), (0, 0));
    assert!(history.is_dirty());
    assert!(!history.undo(&mut project).unwrap());
    history.mark_saved();
    assert!(!history.is_dirty());

    let mut history = History::with_limit(1);
    history.begin_group().unwrap();
    for start in 20..=30 {
        history
            .do_(&mut project, move_clip(clips[0], tracks[0], start))
            .unwrap();
    }
    history.end_group().unwrap();
    let boundary = save_to_string(&project);
    history.begin_group().unwrap();
    for start in 40..=50 {
        history
            .do_(&mut project, move_clip(clips[1], tracks[0], start))
            .unwrap();
    }
    history.end_group().unwrap();
    assert_eq!(history.undo_len(), 1);
    history.undo(&mut project).unwrap();
    assert_eq!(save_to_string(&project), boundary);
    assert!(!history.undo(&mut project).unwrap());
}

#[test]
fn default_limit_keeps_the_latest_thousand_entries() {
    let (mut project, _, tracks, clips) = fixture(1);
    let mut history = History::default();
    history
        .do_(&mut project, move_clip(clips[0], tracks[0], 1))
        .unwrap();
    let boundary = save_to_string(&project);
    for start in 2..=1_001 {
        history
            .do_(&mut project, move_clip(clips[0], tracks[0], start))
            .unwrap();
    }
    assert_eq!(history.undo_len(), 1_000);
    for _ in 0..1_000 {
        assert!(history.undo(&mut project).unwrap());
    }
    assert_eq!(save_to_string(&project), boundary);
    assert!(history.is_dirty());
    assert!(!history.undo(&mut project).unwrap());
    assert_eq!(history.redo_len(), 1_000);
}

struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        value ^ (value >> 31)
    }

    fn choose(&mut self, count: usize) -> usize {
        (self.next() % count as u64) as usize
    }
}

struct Snapshot {
    before: Model,
    after: Model,
    before_position: u64,
    after_position: u64,
}

struct Oracle {
    model: Model,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    group: Option<Snapshot>,
    grouping: bool,
    limit: usize,
    position: u64,
    next_position: u64,
    saved: Option<u64>,
}

impl Oracle {
    fn new(model: Model, limit: usize) -> Self {
        Self {
            model,
            undo: Vec::new(),
            redo: Vec::new(),
            group: None,
            grouping: false,
            limit,
            position: 0,
            next_position: 1,
            saved: Some(0),
        }
    }

    fn do_(&mut self, command: &Command) -> bool {
        let Some(after) = self.model.apply(command) else {
            return false;
        };
        let before = std::mem::replace(&mut self.model, after);
        let before_position = self.position;
        self.position = self.next_position;
        self.next_position += 1;
        self.redo.clear();
        if let Some(group) = &mut self.group {
            group.after = self.model.clone();
            group.after_position = self.position;
        } else {
            let snapshot = Snapshot {
                before,
                after: self.model.clone(),
                before_position,
                after_position: self.position,
            };
            if self.grouping {
                self.group = Some(snapshot);
            } else {
                self.push(snapshot);
            }
        }
        true
    }

    fn push(&mut self, snapshot: Snapshot) {
        self.undo.push(snapshot);
        while self.undo.len() > self.limit {
            self.undo.remove(0);
        }
    }

    fn begin_group(&mut self) {
        assert!(!self.grouping);
        self.grouping = true;
    }

    fn end_group(&mut self) {
        assert!(self.grouping);
        self.grouping = false;
        if let Some(snapshot) = self.group.take() {
            self.push(snapshot);
        }
    }

    fn undo(&mut self) -> bool {
        assert!(!self.grouping);
        let Some(snapshot) = self.undo.pop() else {
            return false;
        };
        let next_id = self.model.next_id();
        self.model = snapshot.before.clone();
        self.model.set_next_id(next_id);
        self.position = snapshot.before_position;
        self.redo.push(snapshot);
        true
    }

    fn redo(&mut self) -> bool {
        assert!(!self.grouping);
        let Some(snapshot) = self.redo.pop() else {
            return false;
        };
        let next_id = self.model.next_id();
        self.model = snapshot.after.clone();
        self.model.set_next_id(next_id);
        self.position = snapshot.after_position;
        self.push(snapshot);
        true
    }

    fn check(&self, project: &Project, history: &History, context: &str) {
        assert_eq!(
            save_to_string(project),
            self.model.render(),
            "{context}: bytes differ"
        );
        assert_eq!(
            history.undo_len(),
            self.undo.len() + usize::from(self.group.is_some()),
            "{context}: undo length"
        );
        assert_eq!(
            history.redo_len(),
            self.redo.len(),
            "{context}: redo length"
        );
        assert_eq!(
            history.is_dirty(),
            self.saved != Some(self.position),
            "{context}: dirty flag at position {} saved {:?}",
            self.position,
            self.saved
        );
        let placements = self.model.placements();
        for placement in &placements {
            assert_eq!(
                project.clip_end(ClipId(placement.id)),
                Some(Tick(placement.end)),
                "{context}: end tick of clip {}",
                placement.id
            );
        }
        let mut random = SplitMix64(self.position ^ project.next_id().rotate_left(32));
        for _ in 0..4 {
            let Some(track) = project
                .tracks()
                .get(random.choose(project.tracks().len().max(1)))
            else {
                break;
            };
            for _ in 0..2 {
                let t0 = random.choose(30_000) as i64 - 2_000;
                let t1 = t0 + random.choose(4_000) as i64 - 500;
                let mut actual: Vec<u64> = project
                    .visible_clips(track.id, Tick(t0), Tick(t1))
                    .iter()
                    .map(|clip| clip.id.0)
                    .collect();
                actual.sort_unstable();
                assert_eq!(
                    actual,
                    naive::visible(&placements, track.id.0, t0, t1),
                    "{context}: visible clips on {:?} in {t0}..{t1}",
                    track.id
                );
            }
        }
    }
}

const KIND_NAMES: [&str; 19] = [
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
];

fn command_kind(command: &Command) -> usize {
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
    }
}

const KINDS_THAT_CANNOT_FAIL: [usize; 2] = [0, 12];
const RATES: [u32; 7] = [8_000, 22_050, 44_100, 48_000, 88_200, 96_000, 192_000];
const BPMS: [u32; 8] = [10, 60, 90, 120, 128, 174, 480, 999];

fn track_id(project: &Project, random: &mut SplitMix64) -> TrackId {
    let ids: Vec<_> = project.tracks().iter().map(|track| track.id).collect();
    if ids.is_empty() || random.choose(12) == 0 {
        TrackId(9_000_000 + random.next() % 100)
    } else {
        ids[random.choose(ids.len())]
    }
}

fn removable_track_id(project: &Project, random: &mut SplitMix64) -> TrackId {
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

fn asset_id(project: &Project, random: &mut SplitMix64) -> AssetId {
    let ids: Vec<_> = project.assets().keys().copied().collect();
    if ids.is_empty() || random.choose(12) == 0 {
        AssetId(9_000_000 + random.next() % 100)
    } else {
        ids[random.choose(ids.len())]
    }
}

fn clip_id(project: &Project, random: &mut SplitMix64) -> ClipId {
    let ids: Vec<_> = project.clips().keys().copied().collect();
    if ids.is_empty() || random.choose(12) == 0 {
        ClipId(9_000_000 + random.next() % 100)
    } else {
        ids[random.choose(ids.len())]
    }
}

fn device_id(project: &Project, random: &mut SplitMix64) -> DeviceId {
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

fn random_start(random: &mut SplitMix64) -> Tick {
    match random.choose(40) {
        0 => Tick(MAX_TIME - random.choose(200) as i64),
        1 => Tick(-1 - random.choose(5) as i64),
        2 => Tick(MAX_TIME + 1 + random.choose(3) as i64),
        _ => Tick(random.choose(20_000) as i64),
    }
}

fn random_source_range(random: &mut SplitMix64) -> (i64, i64) {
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

fn random_param_value(random: &mut SplitMix64) -> f64 {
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

fn random_key(random: &mut SplitMix64) -> ParamKey {
    ParamKey::new(format!("p{}", random.choose(12))).unwrap()
}

fn random_kind(random: &mut SplitMix64) -> ModuleKind {
    ModuleKind::new(["gain", "filter", "delay", "comp"][random.choose(4)]).unwrap()
}

fn random_mix(random: &mut SplitMix64) -> TrackMix {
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

fn random_tempo_map(random: &mut SplitMix64) -> TempoMap {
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

fn random_meter(random: &mut SplitMix64) -> Meter {
    let denominator = [1, 2, 4, 8, 16, 32][random.choose(6)];
    Meter::new(1 + random.choose(12) as u8, denominator).unwrap()
}

fn random_meter_map(random: &mut SplitMix64) -> MeterMap {
    let mut entries = vec![(Tick(0), random_meter(random))];
    let mut tick = 0;
    for _ in 0..random.choose(3) {
        tick += 1 + random.choose(5_000) as i64;
        entries.push((Tick(tick), random_meter(random)));
    }
    MeterMap::new(&entries).unwrap()
}

fn random_asset(random: &mut SplitMix64) -> Command {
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

fn random_batch(project: &Project, random: &mut SplitMix64, depth: u32) -> Command {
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

fn random_command(project: &Project, random: &mut SplitMix64, depth: u32) -> Command {
    let (offset, frames) = random_source_range(random);
    match random.choose(106) {
        0..=1 => Command::AddTrack {
            name: ["Track", "Quote \"d\"", "tab\there", "音轨", "back\\slash"][random.choose(5)]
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
        _ if depth < 2 => random_batch(project, random, depth),
        _ => Command::AddTrack {
            name: "Nested".into(),
        },
    }
}

fn differential_run(track_count: usize) {
    {
        let (mut project, _, _, _) = fixture(track_count);
        let mut history = History::with_limit(17);
        let mut oracle = Oracle::new(Model::from_project(&project), 17);
        let mut random = SplitMix64(0x092a_e8d3_045b_71c6 ^ track_count as u64);
        let mut counts = [0_usize; 6];
        let mut outcomes = [[0_usize; 2]; 19];
        for operation in 0..3_000 {
            let mut context = format!("tracks={track_count}, operation={operation}");
            match random.choose(12) {
                0 if !oracle.grouping => {
                    history.begin_group().unwrap();
                    oracle.begin_group();
                    counts[3] += 1;
                }
                1 if oracle.grouping => {
                    history.end_group().unwrap();
                    oracle.end_group();
                    counts[4] += 1;
                }
                2..=3 if !oracle.grouping => {
                    assert_eq!(history.undo(&mut project).unwrap(), oracle.undo());
                    counts[1] += 1;
                }
                4..=5 if !oracle.grouping => {
                    assert_eq!(history.redo(&mut project).unwrap(), oracle.redo());
                    counts[2] += 1;
                }
                6 => {
                    history.mark_saved();
                    oracle.saved = Some(oracle.position);
                    counts[5] += 1;
                }
                _ => {
                    let command = random_command(&project, &mut random, 0);
                    context.push_str(&format!(", command={command:?}"));
                    let applied = history.do_(&mut project, command.clone()).is_ok();
                    assert_eq!(applied, oracle.do_(&command), "{context}");
                    outcomes[command_kind(&command)][usize::from(!applied)] += 1;
                    counts[0] += 1;
                }
            }
            oracle.check(&project, &history, &context);
        }
        assert!(
            counts.into_iter().all(|count| count > 0),
            "counts={counts:?}"
        );
        for (kind, [applied, rejected]) in outcomes.into_iter().enumerate() {
            assert!(
                applied > 0,
                "tracks={track_count}: {} never applied",
                KIND_NAMES[kind]
            );
            assert!(
                rejected > 0 || KINDS_THAT_CANNOT_FAIL.contains(&kind),
                "tracks={track_count}: {} never rejected",
                KIND_NAMES[kind]
            );
        }
        if oracle.grouping {
            history.end_group().unwrap();
            oracle.end_group();
            oracle.check(&project, &history, "closing the last group");
        }
        while !oracle.undo.is_empty() {
            assert_eq!(history.undo(&mut project).unwrap(), oracle.undo());
            oracle.check(&project, &history, "unwinding all undo entries");
        }
        while !oracle.redo.is_empty() {
            assert_eq!(history.redo(&mut project).unwrap(), oracle.redo());
            oracle.check(&project, &history, "replaying all redo entries");
        }
    }
}

#[test]
fn naive_model_matches_history_byte_for_byte_over_3000_splitmix64_ops_from_one_track() {
    differential_run(1);
}

#[test]
fn naive_model_matches_history_byte_for_byte_over_3000_splitmix64_ops_from_two_tracks() {
    differential_run(2);
}

#[test]
fn naive_model_matches_history_byte_for_byte_over_3000_splitmix64_ops_from_three_tracks() {
    differential_run(3);
}
