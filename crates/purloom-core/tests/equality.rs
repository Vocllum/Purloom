mod common;
#[path = "common/open.rs"]
mod open;

use open::open_from_string;
use purloom_core::{
    save_to_string, AssetId, ClipId, Command, LoopRange, Meter, MeterMap, ModuleKind, Project,
    Tempo, TempoMap, Tick, TrackId, TrackMix,
};

type Change = fn(&mut Project);

fn build() -> Project {
    let mut project = Project::new();
    let asset = project
        .add_asset("audio/a.wav", "a".repeat(64), 1, 48_000, 100_000)
        .unwrap();
    let first = project.add_track("First").unwrap();
    project.add_track("Second").unwrap();
    project.add_clip(first, asset, Tick(10), 0, 500).unwrap();
    project
        .add_asset("audio/spare.wav", "c".repeat(64), 1, 48_000, 10)
        .unwrap();
    project
}

#[test]
fn equality_sees_every_logical_field() {
    assert!(build() == build());
    let changes: [(&str, Change); 15] = [
        ("an unused asset removed", |project| {
            project
                .apply(Command::RemoveAsset { id: AssetId(5) })
                .unwrap();
        }),
        ("next_id alone", |project| {
            let applied = project
                .apply(Command::AddTrack {
                    name: "Gone".into(),
                })
                .unwrap();
            applied.undo(project).unwrap();
        }),
        ("an asset", |project| {
            project
                .add_asset("audio/b.wav", "b".repeat(64), 1, 48_000, 10)
                .unwrap();
        }),
        ("a track", |project| {
            project.add_track("Third").unwrap();
        }),
        ("a clip", |project| {
            project
                .add_clip(TrackId(3), AssetId(1), Tick(900), 0, 10)
                .unwrap();
        }),
        ("a clip position", |project| {
            project
                .set_clip_position(ClipId(4), TrackId(2), Tick(11))
                .unwrap();
        }),
        ("a clip trim", |project| {
            project.set_clip_trim(ClipId(4), Tick(10), 0, 501).unwrap();
        }),
        ("a removed clip", |project| {
            project.remove_clip(ClipId(4)).unwrap();
        }),
        ("a track name", |project| {
            project
                .apply(Command::RenameTrack {
                    id: TrackId(2),
                    name: "Other".into(),
                })
                .unwrap();
        }),
        ("a track mix", |project| {
            project
                .apply(Command::SetTrackMix {
                    id: TrackId(2),
                    mix: TrackMix {
                        gain: 0.5,
                        ..TrackMix::default()
                    },
                })
                .unwrap();
        }),
        ("a device", |project| {
            project
                .apply(Command::AddDevice {
                    track: TrackId(2),
                    position: 0,
                    kind: ModuleKind::new("filter").unwrap(),
                    module_version: 1,
                    enabled: true,
                    params: Default::default(),
                })
                .unwrap();
        }),
        ("the tempo map", |project| {
            project
                .apply(Command::SetTempoMap {
                    tempo_map: TempoMap::new(Tempo::from_bpm(100).unwrap(), &[]).unwrap(),
                })
                .unwrap();
        }),
        ("the meter map", |project| {
            project
                .apply(Command::SetMeterMap {
                    meter_map: MeterMap::new(&[(Tick(0), Meter::new(3, 4).unwrap())]).unwrap(),
                })
                .unwrap();
        }),
        ("the loop range", |project| {
            project
                .apply(Command::SetLoopRange(Some(LoopRange {
                    start: Tick(0),
                    end: Tick(960),
                })))
                .unwrap();
        }),
        ("the clip's source range", |project| {
            project
                .apply(Command::TrimClip {
                    id: ClipId(4),
                    start: Tick(10),
                    source_offset: 1,
                    source_frames: 500,
                })
                .unwrap();
        }),
    ];
    for (name, change) in changes {
        let mut changed = build();
        change(&mut changed);
        assert!(changed != build(), "{name}");
        assert!(build() != changed, "{name}");
    }
    assert!(Project::with_preferred_sample_rate(44_100).unwrap() != Project::new());
}

#[test]
fn equality_ignores_how_the_index_was_built_and_what_it_counted() {
    let mut grown = Project::new();
    let asset = grown
        .add_asset("audio/a.wav", "a".repeat(64), 1, 48_000, 1_000_000)
        .unwrap();
    let track = grown.add_track("Grown").unwrap();
    let mut ids = Vec::new();
    for position in (0..300_i64).rev() {
        ids.push(
            grown
                .add_clip(track, asset, Tick(position * 40 + position % 7), 0, 500)
                .unwrap(),
        );
    }
    for id in ids.iter().step_by(3) {
        grown.remove_clip(*id).unwrap();
    }
    let loaded = open_from_string(&save_to_string(&grown)).unwrap();
    assert!(grown == loaded);
    assert!(loaded == grown);
    assert_ne!(grown.index_stats(), loaded.index_stats());
    assert!(grown.index_height(track).is_some());
    grown.check_index().unwrap();
    loaded.check_index().unwrap();
}

#[test]
fn equality_sees_a_note_clip_when_next_id_is_the_same() {
    let add = Command::AddNoteClip {
        track: TrackId(2),
        start: Tick(0),
        length: Tick(10),
    };
    let (mut kept, mut undone) = (build(), build());
    kept.apply(add.clone()).unwrap();
    let applied = undone.apply(add).unwrap();
    applied.undo(&mut undone).unwrap();
    assert_eq!(kept.next_id(), undone.next_id());
    assert!(kept != undone);
    assert!(undone != kept);
}
