mod common;
#[path = "common/frozen.rs"]
mod frozen;
#[path = "common/gen.rs"]
mod gen;
#[path = "common/naive.rs"]
mod naive;

use std::time::Instant;

use common::TestDirectory;
use gen::SplitMix64;
use purloom_core::{
    open_project, save_to_string, AssetId, ClipId, Command, History, IndexStats, Project, Tempo,
    TempoMap, Tick, TrackId, MAX_TEMPO_CHANGES, MAX_TIME,
};
use serde_json::{json, Value};

const SMALL_TRACKS: usize = 100;
const SMALL_CLIPS: usize = 1_000;
const HEAVY_CLIPS: usize = 100_000;
const TICKS_PER_CLIP: i64 = 480;
const FRAMES_PER_CLIP: i64 = 12_000;

fn bits(entries: usize) -> u64 {
    u64::from(usize::BITS - entries.leading_zeros())
}

fn path_budget(entries: usize) -> u64 {
    3 * (bits(entries) + 2)
}

fn avl_height_limit(entries: usize) -> usize {
    (1.45 * ((entries + 2) as f64).log2() + 2.0) as usize
}

fn query_budget(results: usize, height: usize) -> u64 {
    2 * (results as u64 + 3 * height as u64) + 3
}

struct Edit {
    name: &'static str,
    command: Command,
    forward: (u64, u64),
    inverse: (u64, u64),
}

struct Fixture {
    project: Project,
    asset: AssetId,
    heavy: TrackId,
    small: Vec<TrackId>,
    heavy_clips: Vec<ClipId>,
}

fn shuffled(count: usize, seed: u64) -> Vec<usize> {
    let mut random = SplitMix64(seed);
    let mut order: Vec<usize> = (0..count).collect();
    for position in (1..count).rev() {
        order.swap(position, random.choose(position + 1));
    }
    order
}

fn build(small_tracks: usize, small_clips: usize, heavy_clips: usize) -> Fixture {
    let mut project = Project::new();
    let asset = project
        .add_asset("audio/long.wav", "a".repeat(64), 1, 48_000, 10_000_000_000)
        .unwrap();
    let heavy = project.add_track("Heavy").unwrap();
    let small: Vec<TrackId> = (0..small_tracks)
        .map(|index| project.add_track(format!("Track {index}")).unwrap())
        .collect();
    let mut ids = vec![ClipId(0); heavy_clips];
    for (step, position) in shuffled(heavy_clips, 0x5ca1_e000).into_iter().enumerate() {
        ids[position] = project
            .add_clip(
                heavy,
                asset,
                Tick(position as i64 * TICKS_PER_CLIP),
                0,
                FRAMES_PER_CLIP,
            )
            .unwrap();
        if step == 50 {
            assert_eq!(
                project.index_stats().rebuilds,
                0,
                "adding clips one by one never rebuilds a track index"
            );
        }
    }
    for (index, track) in small.iter().enumerate() {
        for position in 0..small_clips {
            project
                .add_clip(
                    *track,
                    asset,
                    Tick(position as i64 * TICKS_PER_CLIP + index as i64),
                    0,
                    FRAMES_PER_CLIP,
                )
                .unwrap();
        }
    }
    Fixture {
        project,
        asset,
        heavy,
        small,
        heavy_clips: ids,
    }
}

fn measure<T>(project: &mut Project, action: impl FnOnce(&mut Project) -> T) -> (T, IndexStats) {
    let before = project.index_stats();
    let result = action(project);
    let spent = project.index_stats().since(before);
    (result, spent)
}

fn assert_cost(name: &str, spent: IndexStats, inserts: u64, removes: u64, entries: usize) {
    assert_eq!(spent.rebuilds, 0, "{name}: rebuilds");
    assert_eq!(
        (spent.inserts, spent.removes),
        (inserts, removes),
        "{name}: index updates"
    );
    assert!(
        spent.steps <= path_budget(entries),
        "{name}: {} steps for {entries} entries, budget {}",
        spent.steps,
        path_budget(entries)
    );
    assert!(
        spent.rotations <= bits(entries) + 2,
        "{name}: {} rotations",
        spent.rotations
    );
    assert_eq!(spent.queries, 0, "{name}: queries");
}

fn overlapping(project: &Project, track: TrackId, t0: i64, t1: i64) -> Vec<ClipId> {
    if t0 >= t1 {
        return Vec::new();
    }
    project
        .clips_on_track(track)
        .filter(|clip| clip.start.0 < t1 && project.clip_end(clip.id).unwrap().0 > t0)
        .map(|clip| clip.id)
        .collect()
}

fn query(project: &Project, track: TrackId, t0: i64, t1: i64) -> (Vec<ClipId>, IndexStats) {
    let before = project.index_stats();
    let found: Vec<ClipId> = project
        .visible_clips(track, Tick(t0), Tick(t1))
        .iter()
        .map(|clip| clip.id)
        .collect();
    (found, project.index_stats().since(before))
}

#[test]
fn a_hundred_thousand_clips_load_with_one_build_per_track_and_every_edit_costs_one_path() {
    let started = Instant::now();
    let Fixture {
        project,
        asset,
        heavy,
        small,
        heavy_clips,
    } = build(SMALL_TRACKS, SMALL_CLIPS, HEAVY_CLIPS);
    let total = SMALL_TRACKS * SMALL_CLIPS + HEAVY_CLIPS;
    let built = project.index_stats();
    assert_eq!(built.inserts, total as u64);
    assert_eq!((built.removes, built.rebuilds, built.queries), (0, 0, 0));
    assert!(built.steps <= total as u64 * bits(HEAVY_CLIPS) * 3 / 2);
    assert!(project.index_height(heavy).unwrap() <= avl_height_limit(HEAVY_CLIPS));
    for track in &small {
        assert!(project.index_height(*track).unwrap() <= avl_height_limit(SMALL_CLIPS));
    }
    project.check_index().unwrap();
    eprintln!("built and checked {total} clips in {:?}", started.elapsed());

    let directory = TestDirectory::new();
    let path = directory.path().join("scale.purloom");
    let saved = save_to_string(&project);
    std::fs::write(&path, &saved).unwrap();
    let mut loaded = open_project(&path).unwrap().project;
    let opened = loaded.index_stats();
    assert_eq!(
        opened,
        IndexStats {
            rebuilds: SMALL_TRACKS as u64 + 1,
            ..IndexStats::default()
        },
        "loading builds every track index once and never inserts clip by clip"
    );
    assert_eq!(loaded.index_height(heavy), Some(bits(HEAVY_CLIPS) as usize));
    assert_eq!(
        loaded.index_height(small[0]),
        Some(bits(SMALL_CLIPS) as usize)
    );
    assert_eq!(save_to_string(&loaded), saved);
    assert!(loaded == project);
    loaded.check_index().unwrap();
    drop(project);
    eprintln!("saved, reloaded and compared in {:?}", started.elapsed());

    let mut history = History::new();
    let moved = heavy_clips[30_000];
    let crossing = heavy_clips[70_001];
    let trimmed = heavy_clips[50_000];
    let removed = heavy_clips[10_000];
    let edits = vec![
        Edit {
            name: "add",
            command: Command::AddClip {
                track: heavy,
                asset,
                start: Tick(77_777 * TICKS_PER_CLIP + 240),
                source_offset: 100,
                source_frames: 9_000,
            },
            forward: (1, 0),
            inverse: (0, 1),
        },
        Edit {
            name: "move within a track",
            command: Command::MoveClip {
                id: moved,
                track: heavy,
                start: Tick(1_000_003),
            },
            forward: (1, 1),
            inverse: (1, 1),
        },
        Edit {
            name: "move across tracks",
            command: Command::MoveClip {
                id: crossing,
                track: small[5],
                start: Tick(12_345),
            },
            forward: (1, 1),
            inverse: (1, 1),
        },
        Edit {
            name: "trim",
            command: Command::TrimClip {
                id: trimmed,
                start: Tick(50_000 * TICKS_PER_CLIP + 100),
                source_offset: 50,
                source_frames: 6_000,
            },
            forward: (1, 1),
            inverse: (1, 1),
        },
        Edit {
            name: "remove",
            command: Command::RemoveClip { id: removed },
            forward: (0, 1),
            inverse: (1, 0),
        },
    ];
    let entries = HEAVY_CLIPS + 1;
    for edit in &edits {
        let (_, spent) = measure(&mut loaded, |project| {
            history.do_(project, edit.command.clone()).unwrap()
        });
        assert_cost(edit.name, spent, edit.forward.0, edit.forward.1, entries);
    }
    for edit in edits.iter().rev() {
        let (undone, spent) = measure(&mut loaded, |project| history.undo(project).unwrap());
        assert!(undone);
        assert_cost(
            &format!("undo {}", edit.name),
            spent,
            edit.inverse.0,
            edit.inverse.1,
            entries,
        );
    }
    for edit in &edits {
        let (redone, spent) = measure(&mut loaded, |project| history.redo(project).unwrap());
        assert!(redone);
        assert_cost(
            &format!("redo {}", edit.name),
            spent,
            edit.forward.0,
            edit.forward.1,
            entries,
        );
    }
    loaded.check_index().unwrap();
    eprintln!(
        "single edits, undo and redo done in {:?}",
        started.elapsed()
    );

    let dragged = heavy_clips[40_000];
    history.begin_group().unwrap();
    let (_, spent) = measure(&mut loaded, |project| {
        for step in 0..200 {
            history
                .do_(
                    project,
                    Command::MoveClip {
                        id: dragged,
                        track: heavy,
                        start: Tick(40_000 * TICKS_PER_CLIP + step),
                    },
                )
                .unwrap();
        }
    });
    assert_eq!(
        (spent.inserts, spent.removes, spent.rebuilds),
        (200, 200, 0)
    );
    assert!(spent.steps <= 200 * path_budget(entries));
    history.end_group().unwrap();
    let (_, spent) = measure(&mut loaded, |project| history.undo(project).unwrap());
    assert_cost("undo of a coalesced drag", spent, 1, 1, entries);
    let (_, spent) = measure(&mut loaded, |project| history.redo(project).unwrap());
    assert_cost("redo of a coalesced drag", spent, 1, 1, entries);

    let batch = Command::Batch(
        (0..20)
            .map(|index| Command::MoveClip {
                id: heavy_clips[1_000 + index * 100],
                track: small[index % 7],
                start: Tick(500_000 + index as i64),
            })
            .collect(),
    );
    let (_, spent) = measure(&mut loaded, |project| history.do_(project, batch).unwrap());
    assert_eq!((spent.inserts, spent.removes, spent.rebuilds), (20, 20, 0));
    assert!(spent.steps <= 20 * path_budget(entries));
    let (_, spent) = measure(&mut loaded, |project| history.undo(project).unwrap());
    assert_eq!((spent.inserts, spent.removes, spent.rebuilds), (20, 20, 0));
    loaded.check_index().unwrap();
    eprintln!("drag and batch done in {:?}", started.elapsed());

    let height = loaded.index_height(heavy).unwrap();
    assert!(height <= avl_height_limit(HEAVY_CLIPS));
    let middle = 60_000 * TICKS_PER_CLIP;
    for (t0, t1) in [
        (middle, middle + 10 * TICKS_PER_CLIP),
        (middle + 5, middle + 6),
        (0, 1),
        (99_999 * TICKS_PER_CLIP, 99_999 * TICKS_PER_CLIP + 10_000),
        (middle, middle + 250 * TICKS_PER_CLIP),
    ] {
        let (found, spent) = query(&loaded, heavy, t0, t1);
        assert_eq!(found, overlapping(&loaded, heavy, t0, t1), "{t0}..{t1}");
        assert_eq!(spent.queries, 1);
        assert!(
            spent.visits <= query_budget(found.len(), height),
            "{t0}..{t1}: {} visits for {} results at height {height}",
            spent.visits,
            found.len()
        );
    }
    let (found, spent) = query(&loaded, heavy, MAX_TIME, i64::MAX);
    assert!(found.is_empty());
    assert_eq!(
        spent.visits, 1,
        "a window past every clip stops at the root"
    );
    let (found, spent) = query(&loaded, heavy, 10, 10);
    assert!(found.is_empty());
    assert_eq!(spent.visits, 0);
    let (found, spent) = query(&loaded, heavy, i64::MIN, i64::MAX);
    assert_eq!(found.len(), loaded.clips_on_track(heavy).count());
    assert!(spent.visits as usize <= 2 * found.len() + 1);

    let tracks = SMALL_TRACKS as u64 + 1;
    let tempo_map = TempoMap::new(
        Tempo::from_bpm(90).unwrap(),
        &[(Tick(4_800_000), Tempo::from_bpm(150).unwrap())],
    )
    .unwrap();
    let rebuilt = IndexStats {
        rebuilds: tracks,
        ..IndexStats::default()
    };
    let (_, spent) = measure(&mut loaded, |project| {
        history
            .do_(project, Command::SetTempoMap { tempo_map })
            .unwrap()
    });
    assert_eq!(spent, rebuilt, "a tempo change rebuilds every track once");
    loaded.check_index().unwrap();
    let (_, spent) = measure(&mut loaded, |project| history.undo(project).unwrap());
    assert_eq!(
        spent, rebuilt,
        "undoing a tempo change rebuilds every track once"
    );
    let (_, spent) = measure(&mut loaded, |project| history.redo(project).unwrap());
    assert_eq!(
        spent, rebuilt,
        "redoing a tempo change rebuilds every track once"
    );
    assert_eq!(
        loaded.index_height(heavy),
        Some(bits(loaded.clips_on_track(heavy).count()) as usize)
    );
    loaded.check_index().unwrap();
    eprintln!("everything done in {:?}", started.elapsed());
    assert_eq!(small.len(), SMALL_TRACKS);
}

fn hostile_starts(pattern: usize, count: usize) -> Vec<i64> {
    (0..count as i64)
        .map(|index| match pattern {
            0 => index * TICKS_PER_CLIP,
            1 => (count as i64 - index) * TICKS_PER_CLIP,
            2 => 5_000,
            3 => {
                if index % 2 == 0 {
                    index
                } else {
                    MAX_TIME - 100_000 - index
                }
            }
            4 => (index % 64) * 100_000 + index / 64,
            _ => (index * 7_919) % 104_729 * TICKS_PER_CLIP,
        })
        .collect()
}

#[test]
fn adversarial_start_and_id_patterns_cannot_degrade_the_index() {
    let count = 12_000;
    for pattern in 0..6 {
        let mut project = Project::new();
        let asset = project
            .add_asset("audio/long.wav", "a".repeat(64), 1, 48_000, 10_000_000_000)
            .unwrap();
        let track = project.add_track("Hostile").unwrap();
        let mut ids = Vec::new();
        let starts = hostile_starts(pattern, count);
        let before = project.index_stats();
        for (position, start) in starts.iter().enumerate() {
            let (id, spent) = measure(&mut project, |project| {
                project
                    .add_clip(track, asset, Tick(*start), 0, FRAMES_PER_CLIP)
                    .unwrap()
            });
            assert_cost("hostile add", spent, 1, 0, position + 1);
            ids.push(id);
        }
        let height = project.index_height(track).unwrap();
        assert!(
            height <= avl_height_limit(count),
            "pattern {pattern}: height {height}"
        );
        project.check_index().unwrap();
        let spent = project.index_stats().since(before);
        assert_eq!(spent.rebuilds, 0, "pattern {pattern}");

        let mut random = SplitMix64(0xbad0_0000 + pattern as u64);
        for round in 0..3_000 {
            let id = ids[random.choose(count)];
            let start = starts[random.choose(count)];
            let (_, spent) = measure(&mut project, |project| {
                project.set_clip_position(id, track, Tick(start)).unwrap()
            });
            assert_cost("hostile move", spent, 1, 1, count);
            if round % 1_000 == 999 {
                project.check_index().unwrap();
            }
        }
        let height = project.index_height(track).unwrap();
        assert!(
            height <= avl_height_limit(count),
            "pattern {pattern}: height {height}"
        );

        let mut doomed = ids.clone();
        if pattern % 2 == 1 {
            doomed.reverse();
        }
        for (position, id) in doomed.iter().enumerate() {
            let (_, spent) = measure(&mut project, |project| project.remove_clip(*id).unwrap());
            assert_cost("hostile remove", spent, 0, 1, count - position);
        }
        assert_eq!(project.index_height(track), Some(0));
        project.check_index().unwrap();
    }
}

#[test]
fn a_hostile_file_loads_into_balanced_trees_whatever_its_ids_and_starts() {
    let count = 50_000_usize;
    let base = Project::new();
    let mut value: Value = serde_json::from_str(&save_to_string(&base)).unwrap();
    value["assets"] = json!([{
        "id": 1,
        "rel_path": "audio/long.wav",
        "content_hash": "a".repeat(64),
        "channels": 1,
        "sample_rate": 48_000,
        "frames": 10_000_000_000_i64,
    }]);
    value["tracks"] = json!([
        { "id": 2, "name": "A", "mix": { "gain": 1.0, "pan": 0.0, "mute": false, "solo": false }, "devices": [] },
        { "id": 3, "name": "B", "mix": { "gain": 1.0, "pan": 0.0, "mute": false, "solo": false }, "devices": [] },
    ]);
    value["next_id"] = json!(count as u64 + 100);
    for pattern in 0..6 {
        let starts = hostile_starts(pattern, count);
        let mut clips: Vec<Value> = starts
            .iter()
            .enumerate()
            .map(|(index, start)| {
                json!({
                    "id": 10 + index as u64,
                    "track": 2 + (index % 5 == 0) as u64,
                    "asset": 1,
                    "start": start,
                    "source_offset": 0,
                    "source_frames": FRAMES_PER_CLIP,
                })
            })
            .collect();
        if pattern % 2 == 0 {
            clips.reverse();
        }
        value["clips"] = Value::Array(clips);
        let directory = TestDirectory::new();
        let path = directory.path().join("hostile.purloom");
        std::fs::write(&path, serde_json::to_string(&value).unwrap()).unwrap();
        let project = open_project(&path).unwrap().project;
        assert_eq!(
            project.index_stats(),
            IndexStats {
                rebuilds: 2,
                ..IndexStats::default()
            },
            "pattern {pattern}"
        );
        let heavy = project.tracks()[0].id;
        let light = project.tracks()[1].id;
        let heavy_count = project.clips_on_track(heavy).count();
        let light_count = project.clips_on_track(light).count();
        assert_eq!(heavy_count + light_count, count);
        assert_eq!(
            project.index_height(heavy),
            Some(bits(heavy_count) as usize),
            "pattern {pattern}"
        );
        assert_eq!(
            project.index_height(light),
            Some(bits(light_count) as usize),
            "pattern {pattern}"
        );
        project.check_index().unwrap();
    }
}

#[test]
#[ignore = "timing in release mode: cargo test --release -p purloom-core --test scale -- --ignored --nocapture"]
fn release_timing_of_edits_undo_and_queries_with_a_hundred_thousand_clips() {
    let started = Instant::now();
    let Fixture {
        mut project,
        asset,
        heavy,
        small,
        heavy_clips,
    } = build(10, 1_000, HEAVY_CLIPS);
    eprintln!(
        "build of {} clips: {:?}",
        HEAVY_CLIPS + 10_000,
        started.elapsed()
    );
    let mut random = SplitMix64(0x71_7e57);
    let edits = 2_000;
    let mut history = History::with_limit(edits as usize);

    let started = Instant::now();
    for _ in 0..edits {
        let id = heavy_clips[random.choose(HEAVY_CLIPS)];
        history
            .do_(
                &mut project,
                Command::MoveClip {
                    id,
                    track: if random.choose(4) == 0 {
                        small[random.choose(small.len())]
                    } else {
                        heavy
                    },
                    start: Tick(random.choose(48_000_000) as i64),
                },
            )
            .unwrap();
    }
    let edit_time = started.elapsed() / edits;
    eprintln!("single edit (move, command + history): {edit_time:?} average over {edits}");

    let started = Instant::now();
    for _ in 0..edits {
        assert!(history.undo(&mut project).unwrap());
    }
    let undo_time = started.elapsed() / edits;
    eprintln!("undo of a single edit: {undo_time:?} average over {edits}");

    let started = Instant::now();
    for _ in 0..edits {
        assert!(history.redo(&mut project).unwrap());
    }
    let redo_time = started.elapsed() / edits;
    eprintln!("redo of a single edit: {redo_time:?} average over {edits}");

    let queries = 20_000_u32;
    let started = Instant::now();
    let mut found = 0;
    for _ in 0..queries {
        let t0 = random.choose(47_000_000) as i64;
        found += project
            .visible_clips(heavy, Tick(t0), Tick(t0 + 10 * TICKS_PER_CLIP))
            .len();
    }
    let query_time = started.elapsed() / queries;
    eprintln!(
        "visible query (about ten results): {query_time:?} average over {queries}, {} results in total",
        found
    );

    let started = Instant::now();
    history
        .do_(
            &mut project,
            Command::SetTempoMap {
                tempo_map: TempoMap::new(
                    Tempo::from_bpm(90).unwrap(),
                    &[(Tick(4_800_000), Tempo::from_bpm(150).unwrap())],
                )
                .unwrap(),
            },
        )
        .unwrap();
    eprintln!(
        "tempo change over {} tracks: {:?}",
        small.len() + 1,
        started.elapsed()
    );

    let changes: Vec<(Tick, Tempo)> = (1..=MAX_TEMPO_CHANGES as i64)
        .map(|index| {
            (
                Tick(index * 4_800),
                Tempo::from_milli_bpm(60_000 + (index as u32 % 90) * 1_000).unwrap(),
            )
        })
        .collect();
    project
        .apply(Command::SetTempoMap {
            tempo_map: TempoMap::new(Tempo::from_bpm(120).unwrap(), &changes).unwrap(),
        })
        .unwrap();
    let started = Instant::now();
    for step in 0..edits {
        project
            .add_clip(
                heavy,
                asset,
                Tick(i64::from(step) * 100),
                0,
                FRAMES_PER_CLIP,
            )
            .unwrap();
    }
    let long_map_time = started.elapsed() / edits;
    eprintln!("add_clip with a {MAX_TEMPO_CHANGES}-change tempo map: {long_map_time:?} average over {edits}");

    for limit in [edit_time, undo_time, redo_time, query_time] {
        assert!(limit.as_micros() < 250, "{limit:?}");
    }
}
