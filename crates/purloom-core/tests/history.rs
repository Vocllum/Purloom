use purloom_core::{save_to_string, AssetId, ClipId, Command, Error, History, Project, TrackId};
use serde_json::Value;

fn fixture(track_count: usize) -> (Project, AssetId, Vec<TrackId>, Vec<ClipId>) {
    let mut project = Project::new();
    let asset = project
        .add_asset("audio/source.wav", "a".repeat(64), 2, 10_000)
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
                    index as i64 * 100,
                    10,
                    40,
                )
                .unwrap()
        })
        .collect();
    (project, asset, tracks, clips)
}

fn move_clip(id: ClipId, track: TrackId, start: i64) -> Command {
    Command::MoveClip { id, track, start }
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
                start: 222,
                src_offset: 333,
                length: 444,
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
                start: 200,
                src_offset: 300,
                length: 400,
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
                start: 100,
                src_offset: 200,
                length: 300,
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
            start: 0,
            src_offset: 9_999,
            length: 2,
        },
        Command::AddAsset {
            rel_path: "../source.wav".into(),
            content_hash: "a".repeat(64),
            channels: 1,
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

const BYTE_CHECK_EVERY: usize = 8;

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
    before: Project,
    after: Project,
    before_position: u64,
    after_position: u64,
}

struct Oracle {
    project: Project,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    group: Option<Snapshot>,
    grouping: bool,
    limit: usize,
    position: u64,
    next_position: u64,
    saved: Option<u64>,
    next_id_high_water: u64,
}

impl Oracle {
    fn new(project: Project, limit: usize) -> Self {
        let next_id_high_water = project.next_id();
        Self {
            project,
            undo: Vec::new(),
            redo: Vec::new(),
            group: None,
            grouping: false,
            limit,
            position: 0,
            next_position: 1,
            saved: Some(0),
            next_id_high_water,
        }
    }

    fn do_(&mut self, real_before: &Project, command: Command) {
        let before = self.project.clone();
        self.project = real_before.clone();
        if matches!(
            command,
            Command::AddTrack { .. } | Command::AddAsset { .. } | Command::AddClip { .. }
        ) {
            self.next_id_high_water += 1;
        }
        match command {
            Command::MoveClip { id, track, start } => {
                self.project.set_clip_position(id, track, start).unwrap();
            }
            Command::TrimClip {
                id,
                start,
                src_offset,
                length,
            } => self
                .project
                .set_clip_trim(id, start, src_offset, length)
                .unwrap(),
            Command::RemoveClip { id } => {
                self.project.remove_clip(id).unwrap();
            }
            Command::AddTrack { name } => {
                self.project.add_track(name).unwrap();
            }
            Command::AddAsset {
                rel_path,
                content_hash,
                channels,
                frames,
            } => {
                self.project
                    .add_asset(rel_path, content_hash, channels, frames)
                    .unwrap();
            }
            Command::AddClip {
                track,
                asset,
                start,
                src_offset,
                length,
            } => {
                self.project
                    .add_clip(track, asset, start, src_offset, length)
                    .unwrap();
            }
        }
        let before_position = self.position;
        self.position = self.next_position;
        self.next_position += 1;
        self.redo.clear();
        if let Some(group) = &mut self.group {
            group.after = self.project.clone();
            group.after_position = self.position;
        } else {
            let snapshot = Snapshot {
                before,
                after: self.project.clone(),
                before_position,
                after_position: self.position,
            };
            if self.grouping {
                self.group = Some(snapshot);
            } else {
                self.push(snapshot);
            }
        }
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
        if let Some(snapshot) = self.undo.pop() {
            self.project = snapshot.before.clone();
            self.position = snapshot.before_position;
            self.redo.push(snapshot);
            true
        } else {
            false
        }
    }

    fn redo(&mut self) -> bool {
        assert!(!self.grouping);
        if let Some(snapshot) = self.redo.pop() {
            self.project = snapshot.after.clone();
            self.position = snapshot.after_position;
            self.push(snapshot);
            true
        } else {
            false
        }
    }

    fn check(&self, project: &Project, history: &History, track_count: usize, operation: usize) {
        if operation % BYTE_CHECK_EVERY == 0 || operation >= 3_000 {
            assert_eq!(
                without_next_id(&save_to_string(project)),
                without_next_id(&save_to_string(&self.project)),
                "tracks={track_count}, operation={operation}, position={}",
                self.position
            );
        }
        assert_eq!(
            history.undo_len(),
            self.undo.len() + usize::from(self.group.is_some()),
            "tracks={track_count}, operation={operation}"
        );
        assert_eq!(history.redo_len(), self.redo.len());
        assert_eq!(
            history.is_dirty(),
            self.saved != Some(self.position),
            "tracks={track_count}, operation={operation}, position={}, saved={:?}",
            self.position,
            self.saved
        );
        assert_eq!(project.next_id(), self.next_id_high_water);
        assert_eq!(
            project.tracks(),
            self.project.tracks(),
            "operation={operation}"
        );
        assert_eq!(
            project.assets(),
            self.project.assets(),
            "operation={operation}"
        );
        for track in project.tracks() {
            assert_eq!(
                project.clips_on_track(track.id).collect::<Vec<_>>(),
                self.project.clips_on_track(track.id).collect::<Vec<_>>()
            );
        }
    }
}

fn without_next_id(bytes: &str) -> Value {
    let mut value: Value = serde_json::from_str(bytes).unwrap();
    assert!(value.as_object_mut().unwrap().remove("next_id").is_some());
    value
}

fn command_kind(command: &Command) -> usize {
    match command {
        Command::AddTrack { .. } => 0,
        Command::AddAsset { .. } => 1,
        Command::AddClip { .. } => 2,
        Command::RemoveClip { .. } => 3,
        Command::MoveClip { .. } => 4,
        Command::TrimClip { .. } => 5,
    }
}

fn random_command(project: &Project, random: &mut SplitMix64) -> Option<Command> {
    let tracks: Vec<_> = project.tracks().iter().map(|track| track.id).collect();
    let assets: Vec<_> = project.assets().keys().copied().collect();
    let clips: Vec<_> = project.clips().keys().copied().collect();
    let pick = random.choose(16);
    if pick == 0 {
        return Some(Command::AddTrack {
            name: format!("Generated {}", random.next() % 1_000),
        });
    }
    if pick == 1 {
        return Some(Command::AddAsset {
            rel_path: format!("audio/generated-{}.wav", random.next()),
            content_hash: "b".repeat(64),
            channels: 1,
            frames: 20_000,
        });
    }
    if pick <= 3 && !tracks.is_empty() && !assets.is_empty() {
        return Some(Command::AddClip {
            track: tracks[random.choose(tracks.len())],
            asset: assets[random.choose(assets.len())],
            start: random.choose(10_000) as i64,
            src_offset: random.choose(5_000) as i64,
            length: random.choose(5_000) as i64 + 1,
        });
    }
    if clips.is_empty() {
        return None;
    }
    let id = clips[random.choose(clips.len())];
    Some(match pick {
        4 if clips.len() > 2 => Command::RemoveClip { id },
        5..=8 => Command::TrimClip {
            id,
            start: random.choose(10_000) as i64,
            src_offset: random.choose(5_000) as i64,
            length: random.choose(5_000) as i64 + 1,
        },
        _ => move_clip(
            id,
            tracks[random.choose(tracks.len())],
            random.choose(10_000) as i64,
        ),
    })
}

#[test]
fn splitmix64_history_matches_independent_snapshots_for_three_thousand_ops_per_track_count() {
    for track_count in 1..=3 {
        let (mut project, _, _, _) = fixture(track_count);
        let mut history = History::with_limit(17);
        let mut oracle = Oracle::new(project.clone(), 17);
        let mut random = SplitMix64(0x092a_e8d3_045b_71c6 ^ track_count as u64);
        let mut counts = [0_usize; 6];
        let mut kinds = [0_usize; 6];
        for operation in 0..3_000 {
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
                    if let Some(command) = random_command(&project, &mut random) {
                        kinds[command_kind(&command)] += 1;
                        let before = project.clone();
                        history.do_(&mut project, command.clone()).unwrap();
                        oracle.do_(&before, command);
                        counts[0] += 1;
                    } else if oracle.grouping {
                        history.end_group().unwrap();
                        oracle.end_group();
                        counts[4] += 1;
                    } else {
                        assert_eq!(history.undo(&mut project).unwrap(), oracle.undo());
                        counts[1] += 1;
                    }
                }
            }
            oracle.check(&project, &history, track_count, operation);
        }
        assert!(
            counts.into_iter().all(|count| count > 0),
            "counts={counts:?}"
        );
        assert!(
            kinds.into_iter().all(|count| count > 0),
            "tracks={track_count}, command kinds={kinds:?}"
        );
        if oracle.grouping {
            history.end_group().unwrap();
            oracle.end_group();
            oracle.check(&project, &history, track_count, 3_000);
        }
        while !oracle.undo.is_empty() {
            assert_eq!(history.undo(&mut project).unwrap(), oracle.undo());
            oracle.check(&project, &history, track_count, 3_001);
        }
        while !oracle.redo.is_empty() {
            assert_eq!(history.redo(&mut project).unwrap(), oracle.redo());
            oracle.check(&project, &history, track_count, 3_002);
        }
    }
}
