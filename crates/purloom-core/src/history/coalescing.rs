use super::*;
use crate::{save_to_string, DeviceId, LoopRange, ModuleKind, ParamKey, Tick, TrackId, TrackMix};

struct World {
    project: Project,
    history: History,
    first: TrackId,
    second: TrackId,
    third: TrackId,
    clip: crate::ClipId,
    other_clip: crate::ClipId,
    device: DeviceId,
    other_device: DeviceId,
}

fn world() -> World {
    let mut project = Project::new();
    let asset = project
        .add_asset("audio/source.wav", "a".repeat(64), 1, 48_000, 100_000)
        .unwrap();
    let first = project.add_track("First").unwrap();
    let second = project.add_track("Second").unwrap();
    let third = project.add_track("Third").unwrap();
    let clip = project.add_clip(first, asset, Tick(10), 0, 500).unwrap();
    let other_clip = project.add_clip(first, asset, Tick(900), 0, 500).unwrap();
    let mut device = |track: TrackId| {
        let command = Command::AddDevice {
            track,
            position: 0,
            kind: ModuleKind::new("filter").unwrap(),
            module_version: 1,
            enabled: true,
            params: [(ParamKey::new("cutoff").unwrap(), 0.5)].into(),
        };
        project.apply(command).unwrap();
        project
            .tracks()
            .iter()
            .find(|entry| entry.id == track)
            .unwrap()
            .devices[0]
            .id
    };
    let (device, other_device) = (device(first), device(second));
    World {
        project,
        history: History::new(),
        first,
        second,
        third,
        clip,
        other_clip,
        device,
        other_device,
    }
}

impl World {
    fn edits(&self) -> usize {
        self.history.group.as_ref().unwrap().edits.len()
    }

    fn bytes(&self) -> String {
        save_to_string(&self.project)
    }

    fn run(&mut self, command: Command) {
        self.history.do_(&mut self.project, command).unwrap();
    }

    fn fail(&mut self, command: Command) {
        let before = self.bytes();
        assert!(self.history.do_(&mut self.project, command).is_err());
        assert_eq!(self.bytes(), before);
    }

    fn move_clip(&self, id: crate::ClipId, track: TrackId, start: i64) -> Command {
        Command::MoveClip {
            id,
            track,
            start: Tick(start),
        }
    }

    fn mix(&self, track: TrackId, gain: f32) -> Command {
        Command::SetTrackMix {
            id: track,
            mix: TrackMix {
                gain,
                ..TrackMix::default()
            },
        }
    }

    fn param(&self, device: DeviceId, key: &str, value: f64) -> Command {
        Command::SetDeviceParam {
            id: device,
            key: ParamKey::new(key).unwrap(),
            value,
        }
    }

    fn undo_and_redo_are_exact(&mut self, before: &str, after: &str) {
        self.history.end_group().unwrap();
        assert!(self.history.undo(&mut self.project).unwrap());
        assert_eq!(self.bytes(), before);
        self.project.check_index().unwrap();
        assert!(self.history.redo(&mut self.project).unwrap());
        assert_eq!(self.bytes(), after);
        self.project.check_index().unwrap();
    }
}

#[test]
fn track_mix_runs_merge_per_track_and_other_commands_end_them() {
    let mut world = world();
    let before = world.bytes();
    world.history.begin_group().unwrap();
    for (track, gain, edits) in [
        (world.first, 0.1, 1),
        (world.first, 0.2, 1),
        (world.first, 0.3, 1),
        (world.second, 0.4, 2),
        (world.second, 0.5, 2),
        (world.first, 0.6, 3),
    ] {
        world.run(world.mix(track, gain));
        assert_eq!(world.edits(), edits, "gain {gain}");
    }
    world.run(Command::RenameTrack {
        id: world.first,
        name: "Renamed".into(),
    });
    assert_eq!(world.edits(), 4);
    for gain in [0.7, 0.8] {
        world.run(world.mix(world.first, gain));
        assert_eq!(world.edits(), 5, "gain {gain}");
    }
    let after = world.bytes();
    world.undo_and_redo_are_exact(&before, &after);
}

#[test]
fn device_parameters_merge_only_for_the_same_device_and_the_same_key() {
    let mut world = world();
    let before = world.bytes();
    world.history.begin_group().unwrap();
    let steps = [
        (world.device, "cutoff", 0.1, 1),
        (world.device, "cutoff", 0.2, 1),
        (world.device, "resonance", 0.3, 2),
        (world.device, "resonance", 0.4, 2),
        (world.other_device, "resonance", 0.5, 3),
        (world.other_device, "resonance", 0.6, 3),
        (world.device, "resonance", 0.7, 4),
        (world.device, "cutoff", 0.8, 5),
        (world.device, "cutoff", 0.9, 5),
    ];
    for (device, key, value, edits) in steps {
        world.run(world.param(device, key, value));
        assert_eq!(world.edits(), edits, "{key} {value}");
    }
    world.run(Command::SetDeviceEnabled {
        id: world.device,
        enabled: false,
    });
    world.run(world.param(world.device, "cutoff", 0.25));
    assert_eq!(world.edits(), 7);
    let after = world.bytes();
    world.undo_and_redo_are_exact(&before, &after);
}

#[test]
fn a_merged_parameter_run_that_created_the_key_removes_it_again_on_undo() {
    let mut world = world();
    let before = world.bytes();
    assert!(!before.contains("gain-trim"));
    world.history.begin_group().unwrap();
    for value in [0.1, 0.2, 0.3] {
        world.run(world.param(world.device, "gain-trim", value));
        assert_eq!(world.edits(), 1);
    }
    let after = world.bytes();
    assert!(after.contains("\"gain-trim\": 0.3"));
    world.undo_and_redo_are_exact(&before, &after);
}

#[test]
fn clip_moves_merge_only_for_the_same_clip() {
    let mut world = world();
    let before = world.bytes();
    world.history.begin_group().unwrap();
    for (clip, track, start, edits) in [
        (world.clip, world.second, 20, 1),
        (world.clip, world.third, 30, 1),
        (world.other_clip, world.first, 40, 2),
        (world.clip, world.first, 50, 3),
        (world.clip, world.first, 60, 3),
    ] {
        world.run(world.move_clip(clip, track, start));
        assert_eq!(world.edits(), edits, "{clip:?} to {start}");
    }
    let after = world.bytes();
    world.undo_and_redo_are_exact(&before, &after);
}

#[test]
fn different_command_kinds_never_merge_with_each_other() {
    let mut world = world();
    world.history.begin_group().unwrap();
    world.run(world.move_clip(world.clip, world.first, 20));
    world.run(world.mix(world.first, 0.5));
    world.run(world.param(world.device, "cutoff", 0.5));
    world.run(world.move_clip(world.clip, world.first, 30));
    world.run(world.mix(world.first, 0.6));
    world.run(world.param(world.device, "cutoff", 0.6));
    assert_eq!(world.edits(), 6);
}

#[test]
fn loop_range_edits_never_merge_and_end_a_clip_move_run() {
    let mut world = world();
    let before = world.bytes();
    world.history.begin_group().unwrap();
    world.run(world.move_clip(world.clip, world.first, 20));
    for (end, edits) in [(100, 2), (200, 3), (300, 4)] {
        world.run(Command::SetLoopRange(Some(LoopRange {
            start: Tick(0),
            end: Tick(end),
        })));
        assert_eq!(world.edits(), edits, "end {end}");
    }
    world.run(world.move_clip(world.clip, world.first, 30));
    assert_eq!(world.edits(), 5);
    let after = world.bytes();
    world.undo_and_redo_are_exact(&before, &after);
}

#[test]
fn a_batch_never_merges_even_with_one_member_and_ends_the_run() {
    let mut world = world();
    let before = world.bytes();
    world.history.begin_group().unwrap();
    world.run(world.move_clip(world.clip, world.first, 20));
    world.run(Command::Batch(vec![world.move_clip(
        world.clip,
        world.first,
        30,
    )]));
    assert_eq!(world.edits(), 2);
    world.run(world.move_clip(world.clip, world.first, 40));
    assert_eq!(world.edits(), 3);
    world.run(world.move_clip(world.clip, world.first, 50));
    assert_eq!(world.edits(), 3);
    world.run(Command::Batch(vec![
        world.move_clip(world.clip, world.first, 60),
        world.move_clip(world.clip, world.first, 70),
    ]));
    assert_eq!(world.edits(), 4);
    world.run(world.move_clip(world.clip, world.first, 80));
    assert_eq!(world.edits(), 5);
    world.run(Command::Batch(vec![world.mix(world.first, 0.5)]));
    world.run(world.mix(world.first, 0.6));
    assert_eq!(world.edits(), 7);
    let after = world.bytes();
    world.undo_and_redo_are_exact(&before, &after);
}

#[test]
fn a_failed_command_leaves_the_run_in_place() {
    let mut world = world();
    let before = world.bytes();
    world.history.begin_group().unwrap();
    world.run(world.move_clip(world.clip, world.first, 20));
    world.fail(world.move_clip(world.clip, world.first, -1));
    world.fail(world.move_clip(world.clip, TrackId(9_999), 25));
    world.fail(Command::RemoveClip {
        id: crate::ClipId(9_999),
    });
    assert_eq!(world.edits(), 1);
    world.run(world.move_clip(world.clip, world.second, 30));
    assert_eq!(world.edits(), 1);
    world.run(world.mix(world.first, 0.5));
    world.fail(world.mix(world.first, f32::NAN));
    world.run(world.mix(world.first, 0.6));
    assert_eq!(world.edits(), 2);
    let after = world.bytes();
    world.undo_and_redo_are_exact(&before, &after);
}

#[test]
fn runs_never_cross_group_boundaries_or_form_outside_groups() {
    let mut world = world();
    let start = world.bytes();
    world.run(world.move_clip(world.clip, world.first, 20));
    world.run(world.move_clip(world.clip, world.first, 30));
    assert_eq!((world.history.undo_len(), world.history.redo_len()), (2, 0));

    world.history.begin_group().unwrap();
    world.run(world.move_clip(world.clip, world.first, 40));
    world.history.end_group().unwrap();
    world.history.begin_group().unwrap();
    world.run(world.move_clip(world.clip, world.first, 50));
    assert_eq!(world.edits(), 1);
    world.history.end_group().unwrap();
    assert_eq!((world.history.undo_len(), world.history.redo_len()), (4, 0));
    for _ in 0..4 {
        assert!(world.history.undo(&mut world.project).unwrap());
    }
    assert_eq!(world.bytes(), start);
}

#[test]
fn a_merge_after_a_mid_group_save_makes_the_save_point_unreachable() {
    let mut world = world();
    world.history.begin_group().unwrap();
    world.run(world.move_clip(world.clip, world.first, 20));
    world.history.mark_saved();
    assert!(!world.history.is_dirty());
    world.run(world.move_clip(world.clip, world.first, 30));
    assert_eq!(world.edits(), 1);
    assert!(world.history.is_dirty());
    world.history.end_group().unwrap();
    assert!(world.history.is_dirty());
    world.history.undo(&mut world.project).unwrap();
    assert!(world.history.is_dirty());
    world.history.redo(&mut world.project).unwrap();
    assert!(world.history.is_dirty());
    world.history.mark_saved();
    assert!(!world.history.is_dirty());
}

#[test]
fn saving_between_groups_keeps_merged_groups_clean_on_undo() {
    let mut world = world();
    world.history.begin_group().unwrap();
    for start in [20, 30, 40] {
        world.run(world.move_clip(world.clip, world.first, start));
    }
    world.history.end_group().unwrap();
    world.history.mark_saved();
    let saved = world.bytes();
    world.history.begin_group().unwrap();
    for gain in [0.2, 0.3, 0.4] {
        world.run(world.mix(world.first, gain));
    }
    world.history.end_group().unwrap();
    assert!(world.history.is_dirty());
    world.history.undo(&mut world.project).unwrap();
    assert!(!world.history.is_dirty());
    assert_eq!(world.bytes(), saved);
    world.history.redo(&mut world.project).unwrap();
    assert!(world.history.is_dirty());
}

#[test]
fn eviction_counts_a_merged_group_as_one_entry() {
    let mut world = world();
    world.history = History::with_limit(2);
    let mut boundaries = Vec::new();
    for round in 0..4_i64 {
        world.history.begin_group().unwrap();
        for step in 0..5 {
            world.run(world.move_clip(world.clip, world.first, 20 + round * 100 + step));
        }
        world.history.end_group().unwrap();
        boundaries.push(world.bytes());
        if round == 1 {
            world.history.mark_saved();
        }
    }
    assert_eq!(world.history.undo_len(), 2);
    assert!(world.history.is_dirty());
    assert!(world.history.undo(&mut world.project).unwrap());
    assert_eq!(world.bytes(), boundaries[2]);
    assert!(world.history.undo(&mut world.project).unwrap());
    assert_eq!(world.bytes(), boundaries[1]);
    assert!(!world.history.is_dirty());
    assert!(!world.history.undo(&mut world.project).unwrap());
    assert_eq!(world.bytes(), boundaries[1]);
}

#[test]
fn undoing_a_merged_move_run_skips_the_intermediate_tracks_a_split_run_cannot() {
    let mut merged = world();
    let before = merged.bytes();
    merged.history.begin_group().unwrap();
    merged.run(merged.move_clip(merged.clip, merged.second, 20));
    merged.run(merged.move_clip(merged.clip, merged.third, 30));
    merged.history.end_group().unwrap();
    let after = merged.bytes();
    merged
        .project
        .apply(Command::RemoveTrack { id: merged.second })
        .unwrap();
    assert!(merged.history.undo(&mut merged.project).unwrap());
    assert_eq!(
        merged.project.clips()[&merged.clip].track,
        merged.first,
        "the merged inverse goes straight back to the first track"
    );
    assert_eq!(merged.project.clips()[&merged.clip].start, Tick(10));
    merged.project.check_index().unwrap();
    assert!(merged.history.redo(&mut merged.project).unwrap());
    assert_eq!(merged.project.clips()[&merged.clip].track, merged.third);
    assert_ne!(merged.bytes(), after);
    assert_ne!(merged.bytes(), before);

    let mut split = world();
    split.history.begin_group().unwrap();
    split.run(split.move_clip(split.clip, split.second, 20));
    split.run(Command::RenameTrack {
        id: split.first,
        name: "Between".into(),
    });
    split.run(split.move_clip(split.clip, split.third, 30));
    split.history.end_group().unwrap();
    split
        .project
        .apply(Command::RemoveTrack { id: split.second })
        .unwrap();
    let frozen = save_to_string(&split.project);
    assert!(split.history.undo(&mut split.project).is_err());
    assert_eq!(save_to_string(&split.project), frozen);
    assert_eq!((split.history.undo_len(), split.history.redo_len()), (1, 0));
    assert!(split.history.is_dirty());
    split.project.check_index().unwrap();
}

#[test]
fn a_merged_forward_that_no_longer_applies_fails_and_keeps_the_entry_for_later() {
    let mut world = world();
    world.history.begin_group().unwrap();
    world.run(world.move_clip(world.clip, world.second, 20));
    world.run(world.move_clip(world.clip, world.third, 30));
    world.history.end_group().unwrap();
    assert!(world.history.undo(&mut world.project).unwrap());
    let undone = world.bytes();
    world
        .project
        .apply(Command::RemoveTrack { id: world.third })
        .unwrap();
    let blocked = world.bytes();
    assert!(world.history.redo(&mut world.project).is_err());
    assert_eq!(world.bytes(), blocked);
    assert_eq!((world.history.undo_len(), world.history.redo_len()), (0, 1));
    assert!(!world.history.is_dirty());
    world.project.check_index().unwrap();
    assert_ne!(blocked, undone);
}

#[test]
fn a_failing_undo_rolls_back_a_merged_edit_it_had_already_undone() {
    let mut world = world();
    world.history.begin_group().unwrap();
    world.run(Command::RenameTrack {
        id: world.second,
        name: "Between".into(),
    });
    world.run(world.move_clip(world.clip, world.third, 20));
    world.run(world.move_clip(world.clip, world.third, 30));
    world.history.end_group().unwrap();
    world
        .project
        .apply(Command::RemoveTrack { id: world.second })
        .unwrap();
    let blocked = world.bytes();
    assert!(world.history.undo(&mut world.project).is_err());
    assert_eq!(world.bytes(), blocked);
    assert_eq!(world.project.clips()[&world.clip].track, world.third);
    assert_eq!((world.history.undo_len(), world.history.redo_len()), (1, 0));
    assert!(world.history.is_dirty());
    world.project.check_index().unwrap();
}
