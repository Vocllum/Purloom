#[path = "common/frozen.rs"]
mod frozen;

use std::collections::BTreeSet;

use frozen::Frozen;
use purloom_core::{
    save_to_string, AssetId, Clip, ClipId, Error, InvariantViolation, Project, Tick, TrackId,
    MAX_TIME,
};

const FRAMES_PER_TICK: i64 = 25;

fn frames(ticks: i64) -> i64 {
    ticks * FRAMES_PER_TICK
}

fn fixture() -> (Project, AssetId, TrackId, TrackId) {
    let mut project = Project::new();
    let asset = project
        .add_asset("audio/source.wav", "a".repeat(64), 2, 48_000, 1_000_000)
        .unwrap();
    let first = project.add_track("First").unwrap();
    let second = project.add_track("Second").unwrap();
    (project, asset, first, second)
}

fn ids(clips: impl IntoIterator<Item = impl std::borrow::Borrow<Clip>>) -> Vec<ClipId> {
    clips.into_iter().map(|clip| clip.borrow().id).collect()
}

fn sorted_visible_ids(project: &Project, track: TrackId, t0: i64, t1: i64) -> Vec<ClipId> {
    let mut result = ids(project.visible_clips(track, Tick(t0), Tick(t1)));
    result.sort();
    result
}

fn naive_end(project: &Project, clip: &Clip) -> i128 {
    let rate = i128::from(project.assets()[&clip.asset].sample_rate);
    let milli_bpm = i128::from(project.tempo_map().tempo_at(Tick(0)).milli_bpm());
    let numerator = i128::from(clip.start.0) * 60_000 * rate;
    let denominator = milli_bpm * 960;
    let start_frame = numerator.div_euclid(denominator);
    let end_frame = start_frame + i128::from(clip.source_frames);
    let ticks = end_frame * denominator;
    let divisor = 60_000 * rate;
    ticks.div_euclid(divisor) + i128::from(ticks.rem_euclid(divisor) != 0)
}

fn brute_force_ids(project: &Project, track: TrackId, t0: i64, t1: i64) -> Vec<ClipId> {
    if t0 >= t1 {
        return Vec::new();
    }
    project
        .clips()
        .values()
        .filter(|clip| {
            clip.track == track && clip.start.0 < t1 && naive_end(project, clip) > i128::from(t0)
        })
        .map(|clip| clip.id)
        .collect()
}

#[test]
fn project_defaults_and_shared_ids_are_monotonic() {
    let mut project = Project::new();
    assert_eq!(project.preferred_sample_rate(), 48_000);
    assert_eq!(project.next_id(), 1);
    assert!(project.assets().is_empty());
    assert!(project.tracks().is_empty());
    assert!(project.clips().is_empty());
    let asset = project
        .add_asset("audio/a.wav", "0123456789abcdef".repeat(4), 1, 48_000, 100)
        .unwrap();
    let track = project.add_track("A").unwrap();
    let first = project.add_clip(track, asset, Tick(0), 0, 10).unwrap();
    assert_eq!(asset, AssetId(1));
    assert_eq!(track, TrackId(2));
    assert_eq!(first, ClipId(3));
    project.remove_clip(first).unwrap();
    let second = project.add_clip(track, asset, Tick(0), 0, 10).unwrap();
    assert_eq!(second, ClipId(4));
    assert_eq!(project.next_id(), 5);
}

#[test]
fn invalid_assets_leave_project_and_allocator_unchanged() {
    let mut project = Project::new();
    let original = Frozen::of(&project);
    for (hash, channels, frames, expected) in [
        ("a".repeat(64), 0, 100, InvariantViolation::AssetChannels),
        ("a".repeat(64), 1, -1, InvariantViolation::AssetFrames),
        ("g".repeat(64), 1, 100, InvariantViolation::ContentHash),
        ("a".repeat(63), 1, 100, InvariantViolation::ContentHash),
    ] {
        assert!(matches!(
            project.add_asset("audio/source.wav", hash, channels, 48_000, frames),
            Err(Error::InvariantViolation(actual)) if actual == expected
        ));
        original.assert_unchanged(&project);
    }
    let empty = project
        .add_asset(
            "audio/empty.wav",
            "ABCDEF0123456789".repeat(4),
            1,
            48_000,
            0,
        )
        .unwrap();
    assert_eq!(project.assets()[&empty].frames, 0);
    assert_eq!(
        project.assets()[&empty].content_hash,
        "abcdef0123456789".repeat(4)
    );
}

#[test]
fn invalid_clip_fields_leave_project_and_allocator_unchanged() {
    let (mut project, asset, track, _) = fixture();
    let original = Frozen::of(&project);
    for (start, offset, length, expected) in [
        (-1, 0, 10, InvariantViolation::ClipStart),
        (MAX_TIME + 1, 0, 10, InvariantViolation::ClipStart),
        (MAX_TIME, 0, 100, InvariantViolation::ClipEnd),
        (MAX_TIME - 5, 0, frames(5) + 1, InvariantViolation::ClipEnd),
        (0, -1, 10, InvariantViolation::SourceOffset),
        (0, 0, 0, InvariantViolation::ClipLength),
        (0, 0, -1, InvariantViolation::ClipLength),
        (0, 999_999, 2, InvariantViolation::SourceRange),
        (0, i64::MAX, 1, InvariantViolation::SourceRange),
    ] {
        assert!(matches!(
            project.add_clip(track, asset, Tick(start), offset, length),
            Err(Error::InvariantViolation(actual)) if actual == expected
        ));
        original.assert_unchanged(&project);
    }
}

#[test]
fn missing_clip_references_are_typed_errors_and_do_not_mutate() {
    let (mut project, asset, track, _) = fixture();
    let original = Frozen::of(&project);
    let missing_track = TrackId(500);
    let missing_asset = AssetId(600);
    let missing_clip = ClipId(700);
    assert!(matches!(
        project.add_clip(missing_track, asset, Tick(0), 0, 1),
        Err(Error::MissingTrack(id)) if id == missing_track
    ));
    assert!(matches!(
        project.add_clip(track, missing_asset, Tick(0), 0, 1),
        Err(Error::MissingAsset(id)) if id == missing_asset
    ));
    assert!(matches!(
        project.set_clip_position(missing_clip, track, Tick(0)),
        Err(Error::MissingClip(id)) if id == missing_clip
    ));
    assert!(matches!(
        project.set_clip_trim(missing_clip, Tick(0), 0, 1),
        Err(Error::MissingClip(id)) if id == missing_clip
    ));
    assert!(matches!(
        project.remove_clip(missing_clip),
        Err(Error::MissingClip(id)) if id == missing_clip
    ));
    original.assert_unchanged(&project);
    assert!(project.clips_on_track(missing_track).next().is_none());
    assert!(project
        .visible_clips(missing_track, Tick(0), Tick(1))
        .is_empty());
}

#[test]
fn invalid_position_and_trim_are_atomic() {
    let (mut project, asset, track, _) = fixture();
    let clip = project.add_clip(track, asset, Tick(30), 10, 100).unwrap();
    let original = Frozen::of(&project);
    assert!(matches!(
        project.set_clip_position(clip, TrackId(400), Tick(0)),
        Err(Error::MissingTrack(TrackId(400)))
    ));
    original.assert_unchanged(&project);
    assert!(matches!(
        project.set_clip_position(clip, track, Tick(-1)),
        Err(Error::InvariantViolation(InvariantViolation::ClipStart))
    ));
    original.assert_unchanged(&project);
    for (start, offset, length) in [(-1, 0, 1), (0, -1, 1), (0, 0, 0), (0, 999_999, 2)] {
        assert!(matches!(
            project.set_clip_trim(clip, Tick(start), offset, length),
            Err(Error::InvariantViolation(_))
        ));
        original.assert_unchanged(&project);
    }
    assert_eq!(ids(project.clips_on_track(track)), vec![clip]);
    assert_eq!(
        ids(project.visible_clips(track, Tick(30), Tick(31))),
        vec![clip]
    );
}

#[test]
fn indexes_follow_add_move_trim_and_remove() {
    let (mut project, asset, first_track, second_track) = fixture();
    let last = project
        .add_clip(first_track, asset, Tick(50), 0, 10)
        .unwrap();
    let tie_first = project
        .add_clip(first_track, asset, Tick(10), 0, 10)
        .unwrap();
    let tie_second = project
        .add_clip(first_track, asset, Tick(10), 0, 10)
        .unwrap();
    assert_eq!(
        ids(project.clips_on_track(first_track)),
        vec![tie_first, tie_second, last]
    );
    let next_id = project.next_id();
    project
        .set_clip_position(last, second_track, Tick(5))
        .unwrap();
    assert_eq!(
        ids(project.clips_on_track(first_track)),
        vec![tie_first, tie_second]
    );
    assert_eq!(ids(project.clips_on_track(second_track)), vec![last]);
    assert!(project
        .visible_clips(first_track, Tick(50), Tick(60))
        .is_empty());
    assert_eq!(
        ids(project.visible_clips(second_track, Tick(5), Tick(6))),
        vec![last]
    );
    project.set_clip_trim(tie_second, Tick(0), 20, 5).unwrap();
    assert_eq!(
        ids(project.clips_on_track(first_track)),
        vec![tie_second, tie_first]
    );
    assert_eq!(
        ids(project.visible_clips(first_track, Tick(0), Tick(5))),
        vec![tie_second]
    );
    assert_eq!(
        ids(project.visible_clips(first_track, Tick(10), Tick(20))),
        vec![tie_first]
    );
    let before_remove = project.clips()[&tie_second];
    assert_eq!(project.remove_clip(tie_second).unwrap(), before_remove);
    assert_eq!(ids(project.clips_on_track(first_track)), vec![tie_first]);
    assert!(project
        .visible_clips(first_track, Tick(0), Tick(5))
        .is_empty());
    assert_eq!(project.next_id(), next_id);
}

#[test]
fn restore_clip_reinstates_original_state_allocator_queries_and_saved_bytes() {
    let (mut project, asset, first, second) = fixture();
    for (track, start, offset, length) in [
        (first, 50, 30, 100),
        (first, 10, 20, 10),
        (first, 10, 40, 20),
        (first, 0, 0, 200),
        (second, MAX_TIME - 5, 50, 10),
    ] {
        project
            .add_clip(track, asset, Tick(start), offset, length)
            .unwrap();
    }
    let original = Frozen::of(&project);
    let saved = original.bytes().to_owned();
    for clip in original.clips().values() {
        let removed = project.remove_clip(clip.id).unwrap();
        assert_eq!(removed, *clip);
        assert_eq!(project.next_id(), original.next_id());
        assert!(!project.clips().contains_key(&clip.id));
        assert!(!ids(project.clips_on_track(clip.track)).contains(&clip.id));
        assert!(
            !ids(project.visible_clips(clip.track, Tick(0), Tick(i64::MAX))).contains(&clip.id)
        );

        project.restore_clip(removed).unwrap();

        assert_eq!(project.clips(), original.clips());
        assert_eq!(project.next_id(), original.next_id());
        for track in [first, second, TrackId(999)] {
            assert_eq!(
                project.clips_on_track(track).copied().collect::<Vec<_>>(),
                original.clips_on_track(track)
            );
            for (t0, t1) in [
                (-100, 0),
                (0, 10),
                (10, 20),
                (20, 50),
                (50, 150),
                (150, 200),
                (0, i64::MAX),
                (MAX_TIME - 5, MAX_TIME),
                (i64::MAX - 5, i64::MAX),
                (10, 10),
                (20, 10),
            ] {
                assert_eq!(
                    project
                        .visible_clips(track, Tick(t0), Tick(t1))
                        .into_iter()
                        .copied()
                        .collect::<Vec<_>>(),
                    original.overlapping(track, t0, t1),
                    "track={track:?}, range={t0}..{t1}"
                );
            }
        }
        assert_eq!(save_to_string(&project).as_bytes(), saved.as_bytes());
        original.assert_unchanged(&project);
    }
}

#[test]
fn restore_clip_rejects_live_ids_without_mutation() {
    let (mut project, asset, first, second) = fixture();
    let id = project.add_clip(first, asset, Tick(10), 20, 30).unwrap();
    let clip = project.clips()[&id];
    let original = Frozen::of(&project);
    let saved = original.bytes().to_owned();
    for id in [id, ClipId(asset.0), ClipId(first.0), ClipId(second.0)] {
        assert!(matches!(
            project.restore_clip(Clip { id, ..clip }),
            Err(Error::DuplicateId { id: actual }) if actual == id.0
        ));
        original.assert_unchanged(&project);
        assert_eq!(save_to_string(&project).as_bytes(), saved.as_bytes());
    }
}

#[test]
fn restore_clip_rejects_unissued_ids_without_mutation() {
    let (mut project, asset, first, second) = fixture();
    let id = project.add_clip(first, asset, Tick(10), 20, 30).unwrap();
    project.add_clip(second, asset, Tick(40), 50, 60).unwrap();
    let removed = project.remove_clip(id).unwrap();
    let original = Frozen::of(&project);
    let saved = original.bytes().to_owned();
    let next_id = project.next_id();
    for id in [ClipId(next_id), ClipId(next_id + 1), ClipId(u64::MAX)] {
        assert!(matches!(
            project.restore_clip(Clip { id, ..removed }),
            Err(Error::IdNotBelowNextId { id: actual, next_id: actual_next })
                if actual == id.0 && actual_next == next_id
        ));
        original.assert_unchanged(&project);
        assert_eq!(save_to_string(&project).as_bytes(), saved.as_bytes());
    }
}

#[test]
fn restore_clip_rejects_invalid_fields_without_mutation() {
    let (mut project, asset, first, second) = fixture();
    let id = project.add_clip(first, asset, Tick(10), 20, 30).unwrap();
    project.add_clip(second, asset, Tick(40), 50, 60).unwrap();
    let removed = project.remove_clip(id).unwrap();
    let original = Frozen::of(&project);
    let saved = original.bytes().to_owned();
    assert!(matches!(
        project.restore_clip(Clip {
            track: TrackId(500),
            ..removed
        }),
        Err(Error::MissingTrack(TrackId(500)))
    ));
    original.assert_unchanged(&project);
    assert_eq!(save_to_string(&project).as_bytes(), saved.as_bytes());
    assert!(matches!(
        project.restore_clip(Clip {
            asset: AssetId(600),
            ..removed
        }),
        Err(Error::MissingAsset(AssetId(600)))
    ));
    original.assert_unchanged(&project);
    assert_eq!(save_to_string(&project).as_bytes(), saved.as_bytes());
    for (start, source_offset, source_frames, expected) in [
        (-1, 0, 10, InvariantViolation::ClipStart),
        (MAX_TIME + 1, 0, 10, InvariantViolation::ClipStart),
        (MAX_TIME, 0, 100, InvariantViolation::ClipEnd),
        (0, -1, 10, InvariantViolation::SourceOffset),
        (0, 0, 0, InvariantViolation::ClipLength),
        (0, 0, -1, InvariantViolation::ClipLength),
        (0, 999_999, 2, InvariantViolation::SourceRange),
        (0, i64::MAX, 1, InvariantViolation::SourceRange),
        (0, 1, i64::MAX, InvariantViolation::SourceRange),
    ] {
        assert!(matches!(
            project.restore_clip(Clip {
                start: Tick(start),
                source_offset,
                source_frames,
                ..removed
            }),
            Err(Error::InvariantViolation(actual)) if actual == expected
        ));
        original.assert_unchanged(&project);
        assert_eq!(save_to_string(&project).as_bytes(), saved.as_bytes());
    }
}

#[test]
fn position_and_trim_updates_are_exact_and_symmetric() {
    let (mut project, asset, first, second) = fixture();
    let id = project.add_clip(first, asset, Tick(10), 20, 30).unwrap();
    let original = Frozen::of(&project);
    project.set_clip_position(id, second, Tick(40)).unwrap();
    let moved = &project.clips()[&id];
    assert_eq!(
        (
            moved.id,
            moved.asset,
            moved.source_offset,
            moved.source_frames
        ),
        (id, asset, 20, 30)
    );
    assert_eq!((moved.track, moved.start), (second, Tick(40)));
    project.set_clip_position(id, first, Tick(10)).unwrap();
    original.assert_unchanged(&project);
    project.set_clip_trim(id, Tick(50), 60, 70).unwrap();
    let trimmed = &project.clips()[&id];
    assert_eq!(
        (trimmed.id, trimmed.track, trimmed.asset),
        (id, first, asset)
    );
    assert_eq!(
        (trimmed.start, trimmed.source_offset, trimmed.source_frames),
        (Tick(50), 60, 70)
    );
    project.set_clip_trim(id, Tick(10), 20, 30).unwrap();
    original.assert_unchanged(&project);
}

#[test]
fn visible_clips_use_half_open_intervals_and_handle_empty_ranges() {
    let (mut project, asset, track, _) = fixture();
    let ending = project
        .add_clip(track, asset, Tick(0), 0, frames(10))
        .unwrap();
    let middle = project
        .add_clip(track, asset, Tick(10), 0, frames(10))
        .unwrap();
    let starting = project
        .add_clip(track, asset, Tick(20), 0, frames(10))
        .unwrap();
    let enclosing = project
        .add_clip(track, asset, Tick(0), 0, frames(40))
        .unwrap();
    let mut expected = vec![middle, enclosing];
    expected.sort();
    assert_eq!(sorted_visible_ids(&project, track, 10, 20), expected);
    assert!(!ids(project.visible_clips(track, Tick(10), Tick(20))).contains(&ending));
    assert!(!ids(project.visible_clips(track, Tick(10), Tick(20))).contains(&starting));
    assert!(project.visible_clips(track, Tick(10), Tick(10)).is_empty());
    assert!(project.visible_clips(track, Tick(20), Tick(10)).is_empty());
    assert!(project.visible_clips(track, Tick(-20), Tick(-1)).is_empty());
    assert_eq!(
        sorted_visible_ids(&project, track, -1, 1),
        vec![ending, enclosing]
    );
}

#[test]
fn visible_clips_do_not_overflow_at_the_time_bound_or_near_i64_max() {
    let (mut project, asset, track, _) = fixture();
    let crossing = project
        .add_clip(track, asset, Tick(MAX_TIME - 5), 0, frames(5))
        .unwrap();
    let ending = project
        .add_clip(track, asset, Tick(MAX_TIME - 10), 0, frames(5))
        .unwrap();
    assert_eq!(project.clip_end(crossing), Some(Tick(MAX_TIME)));
    assert_eq!(project.clip_end(ending), Some(Tick(MAX_TIME - 5)));
    assert_eq!(
        ids(project.visible_clips(track, Tick(MAX_TIME - 5), Tick(i64::MAX))),
        vec![crossing]
    );
    assert_eq!(
        sorted_visible_ids(&project, track, MAX_TIME - 10, i64::MAX),
        vec![crossing, ending]
    );
    assert_eq!(
        sorted_visible_ids(&project, track, i64::MIN, i64::MAX),
        vec![crossing, ending]
    );
    assert!(project
        .visible_clips(track, Tick(MAX_TIME), Tick(i64::MAX))
        .is_empty());
    project
        .set_clip_trim(crossing, Tick(MAX_TIME - 1), 1, frames(1))
        .unwrap();
    assert_eq!(
        ids(project.visible_clips(track, Tick(MAX_TIME - 1), Tick(i64::MAX))),
        vec![crossing]
    );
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

    fn frame(&mut self, bound: u64) -> i64 {
        (self.next() % bound) as i64
    }
}

fn check_random_queries(project: &Project, tracks: [TrackId; 2], random: &mut SplitMix64) {
    for track in tracks {
        for _ in 0..250 {
            let t0 = random.frame(300_000) - 50_000;
            let t1 = t0 + random.frame(50_000);
            assert_eq!(
                sorted_visible_ids(project, track, t0, t1),
                brute_force_ids(project, track, t0, t1),
                "track={track:?}, range={t0}..{t1}"
            );
        }
        let ordered = project.clips_on_track(track).collect::<Vec<_>>();
        assert!(ordered
            .windows(2)
            .all(|pair| { (pair[0].start, pair[0].id) < (pair[1].start, pair[1].id) }));
        let actual: BTreeSet<_> = ordered.iter().map(|clip| clip.id).collect();
        let expected: BTreeSet<_> = project
            .clips()
            .values()
            .filter(|clip| clip.track == track)
            .map(|clip| clip.id)
            .collect();
        assert_eq!(actual, expected, "incomplete clip index for {track:?}");
        for cached in ordered {
            assert_eq!(cached, &project.clips()[&cached.id]);
        }
    }
}

#[test]
fn visible_clips_match_brute_force_for_1000_splitmix64_clips_after_mutations() {
    let (mut project, asset, first, second) = fixture();
    let tracks = [first, second];
    let mut random = SplitMix64(0x751a_32b8_ee92_014d);
    let mut clip_ids = Vec::new();
    for _ in 0..1000 {
        let track = tracks[((random.next() >> 32) % 2) as usize];
        let start = random.frame(200_000);
        let offset = random.frame(100_000);
        let length = random.frame(100_000) + 1;
        clip_ids.push(
            project
                .add_clip(track, asset, Tick(start), offset, length)
                .unwrap(),
        );
    }
    assert_eq!(project.clips().len(), 1000);
    let residues: BTreeSet<_> = project
        .clips()
        .values()
        .map(|clip| clip.start.0 % 4)
        .collect();
    assert_eq!(residues, BTreeSet::from([0, 1, 2, 3]));
    check_random_queries(&project, tracks, &mut random);
    for id in clip_ids.iter().take(200) {
        let track = tracks[((random.next() >> 32) % 2) as usize];
        let start = random.frame(200_000);
        project.set_clip_position(*id, track, Tick(start)).unwrap();
    }
    for id in clip_ids.iter().skip(200).take(200) {
        let start = random.frame(200_000);
        let offset = random.frame(100_000);
        let length = random.frame(100_000) + 1;
        project
            .set_clip_trim(*id, Tick(start), offset, length)
            .unwrap();
    }
    for id in clip_ids.iter().skip(400).take(200) {
        project.remove_clip(*id).unwrap();
    }
    assert_eq!(project.clips().len(), 800);
    check_random_queries(&project, tracks, &mut random);
}
