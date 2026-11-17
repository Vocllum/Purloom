mod common;
#[path = "common/naive.rs"]
mod naive;
#[path = "common/open.rs"]
mod open;

use naive::{visible, Model, MAX_TIME};
use open::open_from_string;
use purloom_core::{
    save_to_string, AssetId, ClipId, Command, Error, History, InvariantViolation, Project, Tempo,
    TempoMap, Tick, TrackId,
};
use serde_json::{json, Value};

const RATES: [u32; 5] = [44_100, 48_000, 88_200, 96_000, 192_000];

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

fn closed_form_end(rate: u32, milli_bpm: u32, start: i64, source_frames: i64) -> i64 {
    let rate = i128::from(rate);
    let denominator = i128::from(milli_bpm) * 960;
    let start_frame = (i128::from(start) * 60_000 * rate).div_euclid(denominator);
    let numerator = (start_frame + i128::from(source_frames)) * denominator;
    let divisor = 60_000 * rate;
    let rounded_up = numerator.div_euclid(divisor) + i128::from(numerator.rem_euclid(divisor) != 0);
    i64::try_from(rounded_up).unwrap()
}

fn constant(milli_bpm: u32) -> TempoMap {
    TempoMap::constant(Tempo::from_milli_bpm(milli_bpm).unwrap())
}

fn set_tempo(project: &mut Project, tempo_map: TempoMap) -> Result<(), Error> {
    project
        .apply(Command::SetTempoMap { tempo_map })
        .map(|_| ())
}

fn project_with(milli_bpm: u32, rate: u32, frames: i64) -> (Project, AssetId, TrackId) {
    let mut project = Project::new();
    set_tempo(&mut project, constant(milli_bpm)).unwrap();
    let asset = project
        .add_asset(
            format!("audio/r{rate}.wav"),
            "a".repeat(64),
            2,
            rate,
            frames,
        )
        .unwrap();
    let track = project.add_track("Main").unwrap();
    (project, asset, track)
}

#[test]
fn one_second_of_audio_spans_the_same_ticks_at_every_native_rate() {
    for rate in RATES {
        let seconds = i64::from(rate);
        let (mut project, asset, track) = project_with(120_000, rate, 100 * seconds);
        for (source_frames, ticks) in [
            (seconds, 1_920),
            (seconds / 2, 960),
            (seconds / 100, 20),
            (2 * seconds, 3_840),
            (1, 1),
        ] {
            let clip = project
                .add_clip(track, asset, Tick(960), 0, source_frames)
                .unwrap();
            assert_eq!(
                project.clip_end(clip),
                Some(Tick(960 + ticks)),
                "rate {rate}, frames {source_frames}"
            );
        }
    }
}

#[test]
fn hand_computed_44100_hz_examples() {
    let (mut project, asset, track) = project_with(120_000, 44_100, 1_000_000);
    for (start, source_frames, end) in [
        (0, 22_050, 960),
        (0, 22_051, 961),
        (0, 1, 1),
        (960, 44_100, 2_880),
        (1, 44_100, 1_921),
    ] {
        let clip = project
            .add_clip(track, asset, Tick(start), 0, source_frames)
            .unwrap();
        assert_eq!(
            project.clip_end(clip),
            Some(Tick(end)),
            "{start}, {source_frames}"
        );
    }
}

#[test]
fn end_ticks_equal_the_closed_form_for_constant_tempos_at_every_rate() {
    let mut random = SplitMix64(0x4a7e_5eed_0001);
    for rate in RATES {
        for milli_bpm in [10_000, 60_000, 90_000, 120_000, 133_333, 174_000, 999_000] {
            let (mut project, asset, track) = project_with(milli_bpm, rate, 1_000_000_000);
            for _ in 0..40 {
                let start = (random.next() % 5_000_000) as i64;
                let offset = (random.next() % 1_000_000) as i64;
                let frames = (random.next() % 5_000_000) as i64 + 1;
                let clip = project
                    .add_clip(track, asset, Tick(start), offset, frames)
                    .unwrap();
                assert_eq!(
                    project.clip_end(clip),
                    Some(Tick(closed_form_end(rate, milli_bpm, start, frames))),
                    "rate {rate}, {milli_bpm} mBPM, start {start}, frames {frames}"
                );
            }
        }
    }
}

fn build_with_preferred_rate(preferred: u32) -> Project {
    let mut project = Project::with_preferred_sample_rate(preferred).unwrap();
    let tempo_map = TempoMap::new(
        Tempo::from_bpm(100).unwrap(),
        &[
            (Tick(1_000), Tempo::from_bpm(140).unwrap()),
            (Tick(9_000), Tempo::from_milli_bpm(77_777).unwrap()),
        ],
    )
    .unwrap();
    set_tempo(&mut project, tempo_map).unwrap();
    let low = project
        .add_asset("audio/low.wav", "a".repeat(64), 1, 44_100, 400_000)
        .unwrap();
    let high = project
        .add_asset("audio/high.wav", "b".repeat(64), 2, 96_000, 900_000)
        .unwrap();
    let first = project.add_track("First").unwrap();
    let second = project.add_track("Second").unwrap();
    for (track, asset, start, offset, frames) in [
        (first, low, 0, 0, 44_100),
        (first, high, 480, 100, 96_000),
        (second, low, 5_000, 7, 3_333),
        (second, high, 12_345, 0, 899_999),
        (first, low, 8_999, 1, 1),
    ] {
        project
            .add_clip(track, asset, Tick(start), offset, frames)
            .unwrap();
    }
    project
}

#[test]
fn the_preferred_sample_rate_changes_no_position_and_no_derived_end() {
    let reference = build_with_preferred_rate(48_000);
    let reference_bytes = save_to_string(&reference);
    for preferred in [8_000, 44_100, 88_200, 96_000, 192_000] {
        let project = build_with_preferred_rate(preferred);
        assert_eq!(project.preferred_sample_rate(), preferred);
        assert_eq!(project.clips(), reference.clips());
        assert_eq!(project.assets(), reference.assets());
        for clip in reference.clips().keys() {
            assert_eq!(project.clip_end(*clip), reference.clip_end(*clip));
        }
        let normalised = save_to_string(&project).replace(
            &format!("\"preferred_sample_rate\": {preferred}"),
            "\"preferred_sample_rate\": 48000",
        );
        assert_eq!(normalised, reference_bytes);

        let mut value: Value = serde_json::from_str(&reference_bytes).unwrap();
        value["preferred_sample_rate"] = json!(preferred);
        let reloaded = open_from_string(&value.to_string()).unwrap();
        assert_eq!(reloaded, project);
        for clip in reference.clips().keys() {
            assert_eq!(reloaded.clip_end(*clip), reference.clip_end(*clip));
        }
    }
}

#[test]
fn the_end_follows_the_asset_rate_and_not_the_preferred_rate() {
    let mut project = Project::with_preferred_sample_rate(192_000).unwrap();
    let low = project
        .add_asset("audio/low.wav", "a".repeat(64), 1, 44_100, 1_000_000)
        .unwrap();
    let high = project
        .add_asset("audio/high.wav", "b".repeat(64), 1, 96_000, 1_000_000)
        .unwrap();
    let track = project.add_track("Main").unwrap();
    let from_low = project.add_clip(track, low, Tick(0), 0, 44_100).unwrap();
    let from_high = project.add_clip(track, high, Tick(0), 0, 96_000).unwrap();
    assert_eq!(project.clip_end(from_low), Some(Tick(1_920)));
    assert_eq!(project.clip_end(from_high), Some(Tick(1_920)));
}

#[test]
fn tempo_changes_rewrite_derived_ends_by_hand_computed_amounts() {
    let (mut project, asset, track) = project_with(120_000, 48_000, 1_000_000);
    let whole = project.add_clip(track, asset, Tick(0), 0, 48_000).unwrap();
    let late = project
        .add_clip(track, asset, Tick(1_920), 0, 12_000)
        .unwrap();
    let ends = |project: &Project| (project.clip_end(whole), project.clip_end(late));
    assert_eq!(ends(&project), (Some(Tick(1_920)), Some(Tick(2_400))));
    let start = save_to_string(&project);

    let mut history = History::new();
    history
        .do_(
            &mut project,
            Command::SetTempoMap {
                tempo_map: constant(60_000),
            },
        )
        .unwrap();
    assert_eq!(ends(&project), (Some(Tick(960)), Some(Tick(2_160))));
    let slow = save_to_string(&project);

    let jump = TempoMap::new(
        Tempo::from_bpm(120).unwrap(),
        &[(Tick(960), Tempo::from_bpm(240).unwrap())],
    )
    .unwrap();
    history
        .do_(&mut project, Command::SetTempoMap { tempo_map: jump })
        .unwrap();
    assert_eq!(ends(&project), (Some(Tick(2_880)), Some(Tick(2_880))));

    assert!(history.undo(&mut project).unwrap());
    assert_eq!(save_to_string(&project), slow);
    assert_eq!(ends(&project), (Some(Tick(960)), Some(Tick(2_160))));
    assert!(history.undo(&mut project).unwrap());
    assert_eq!(save_to_string(&project), start);
    assert_eq!(ends(&project), (Some(Tick(1_920)), Some(Tick(2_400))));
    assert!(history.redo(&mut project).unwrap());
    assert!(history.redo(&mut project).unwrap());
    assert_eq!(ends(&project), (Some(Tick(2_880)), Some(Tick(2_880))));
}

#[test]
fn a_tempo_map_is_accepted_when_a_clip_ends_exactly_on_the_time_bound_and_rejected_one_beyond() {
    let (mut project, asset, track) = project_with(120_000, 48_000, 10_000);
    let edge = project
        .add_clip(track, asset, Tick(MAX_TIME - 100), 0, 2_500)
        .unwrap();
    assert_eq!(project.clip_end(edge), Some(Tick(MAX_TIME)));

    let before = save_to_string(&project);
    assert!(matches!(
        project.apply(Command::SetTempoMap {
            tempo_map: constant(120_026),
        }),
        Err(Error::InvariantViolation(InvariantViolation::ClipEnd))
    ));
    assert_eq!(save_to_string(&project), before);
    assert_eq!(project.clip_end(edge), Some(Tick(MAX_TIME)));

    set_tempo(&mut project, constant(120_025)).unwrap();
    assert_eq!(project.clip_end(edge), Some(Tick(MAX_TIME)));
    set_tempo(&mut project, constant(60_000)).unwrap();
    assert_eq!(project.clip_end(edge), Some(Tick(MAX_TIME - 50)));
    assert!(matches!(
        project.apply(Command::SetTempoMap {
            tempo_map: constant(240_000),
        }),
        Err(Error::InvariantViolation(InvariantViolation::ClipEnd))
    ));
}

#[test]
fn a_clip_filling_the_time_bound_exactly_is_accepted_at_every_integer_tempo_and_one_frame_more_is_not(
) {
    for rate in [44_100, 48_000] {
        for bpm in 10..=999 {
            let milli_bpm = bpm * 1_000;
            let (mut project, asset, track) = project_with(milli_bpm, rate, 1 << 20);
            let frame_of = |tick: i64| {
                (i128::from(tick) * 125 * i128::from(rate)).div_euclid(2 * i128::from(milli_bpm))
            };
            for start in [MAX_TIME - 294, MAX_TIME - 1] {
                let fit = i64::try_from(frame_of(MAX_TIME) - frame_of(start)).unwrap();
                let clip = project.add_clip(track, asset, Tick(start), 0, fit).unwrap();
                assert_eq!(
                    project.clip_end(clip),
                    Some(Tick(closed_form_end(rate, milli_bpm, start, fit))),
                    "{milli_bpm} mBPM, {rate} Hz, start {start}"
                );
                assert!(matches!(
                    project.add_clip(track, asset, Tick(start), 0, fit + 1),
                    Err(Error::InvariantViolation(InvariantViolation::ClipEnd))
                ));
            }
        }
    }
}

fn random_tempo_map(random: &mut SplitMix64) -> TempoMap {
    const BPMS: [u32; 10] = [10, 30, 60, 90, 120, 128, 174, 240, 480, 999];
    let initial = Tempo::from_bpm(BPMS[random.choose(BPMS.len())]).unwrap();
    let mut ticks: Vec<i64> = (0..random.choose(4))
        .map(|_| {
            if random.choose(5) == 0 {
                MAX_TIME - random.choose(2_000) as i64
            } else {
                1 + random.choose(40_000) as i64
            }
        })
        .collect();
    ticks.sort_unstable();
    ticks.dedup();
    let changes: Vec<_> = ticks
        .into_iter()
        .map(|tick| {
            let milli_bpm = 10_000 + (random.next() % 989_001) as u32;
            (Tick(tick), Tempo::from_milli_bpm(milli_bpm).unwrap())
        })
        .collect();
    TempoMap::new(initial, &changes).unwrap()
}

fn assert_matches_brute_force(project: &Project, model: &Model, random: &mut SplitMix64) {
    let placements = model.placements();
    assert_eq!(placements.len(), project.clips().len());
    for placement in &placements {
        assert_eq!(
            project.clip_end(ClipId(placement.id)),
            Some(Tick(placement.end)),
            "clip {}",
            placement.id
        );
    }
    for track in project.tracks() {
        let mut ranges = vec![
            (0, 100),
            (-5, 1),
            (0, i64::MAX),
            (i64::MIN, i64::MAX),
            (MAX_TIME - 500, MAX_TIME + 5),
            (MAX_TIME - 3_000, i64::MAX),
            (MAX_TIME, MAX_TIME + 1),
            (MAX_TIME - 1, MAX_TIME),
            (5, 5),
            (9, 3),
        ];
        for _ in 0..6 {
            let t0 = random.choose(45_000) as i64 - 100;
            ranges.push((t0, t0 + random.choose(5_000) as i64));
        }
        for (t0, t1) in ranges {
            let actual: Vec<u64> = project
                .visible_clips(track.id, Tick(t0), Tick(t1))
                .iter()
                .map(|clip| clip.id.0)
                .collect();
            assert_eq!(
                actual,
                visible(&placements, track.id.0, t0, t1),
                "track {:?}, range {t0}..{t1}",
                track.id
            );
        }
    }
}

#[test]
fn set_tempo_map_recomputes_every_end_and_visible_clips_match_a_brute_force_scan() {
    let mut random = SplitMix64(0x7e6f_0a11_2025);
    let mut project = Project::new();
    let assets: Vec<AssetId> = [44_100, 48_000, 96_000]
        .into_iter()
        .map(|rate| {
            project
                .add_asset(
                    format!("audio/r{rate}.wav"),
                    "a".repeat(64),
                    2,
                    rate,
                    2_000_000,
                )
                .unwrap()
        })
        .collect();
    let tracks: Vec<TrackId> = (0..3)
        .map(|index| project.add_track(format!("Track {index}")).unwrap())
        .collect();
    for _ in 0..150 {
        let start = random.choose(30_000) as i64;
        let offset = random.choose(500_000) as i64;
        let frames = random.choose(120_000) as i64 + 1;
        project
            .add_clip(
                tracks[random.choose(3)],
                assets[random.choose(3)],
                Tick(start),
                offset,
                frames,
            )
            .unwrap();
    }
    for _ in 0..24 {
        let start = MAX_TIME - 400 + random.choose(300) as i64;
        let frames = 100 + random.choose(1_200) as i64;
        project
            .add_clip(
                tracks[random.choose(3)],
                assets[random.choose(3)],
                Tick(start),
                0,
                frames,
            )
            .unwrap();
    }
    let initial = Model::from_project(&project);
    assert_matches_brute_force(&project, &initial, &mut random);

    let (mut accepted, mut rejected) = (0, 0);
    for round in 0..80 {
        let command = Command::SetTempoMap {
            tempo_map: random_tempo_map(&mut random),
        };
        let before = save_to_string(&project);
        let expected = Model::from_project(&project).apply(&command);
        match project.apply(command) {
            Ok(applied) => {
                let model =
                    expected.unwrap_or_else(|| panic!("round {round}: naive model rejects"));
                assert_matches_brute_force(&project, &model, &mut random);
                let after = save_to_string(&project);
                applied.undo(&mut project).unwrap();
                assert_eq!(save_to_string(&project), before, "round {round}: undo");
                assert_matches_brute_force(&project, &Model::from_project(&project), &mut random);
                applied.redo(&mut project).unwrap();
                assert_eq!(save_to_string(&project), after, "round {round}: redo");
                assert_matches_brute_force(&project, &model, &mut random);
                accepted += 1;
            }
            Err(error) => {
                assert!(
                    matches!(
                        error,
                        Error::InvariantViolation(InvariantViolation::ClipEnd)
                    ),
                    "round {round}: {error:?}"
                );
                assert!(expected.is_none(), "round {round}: naive model accepts");
                assert_eq!(save_to_string(&project), before);
                rejected += 1;
            }
        }
    }
    assert!(
        accepted >= 15 && rejected >= 10,
        "{accepted} accepted, {rejected} rejected"
    );
}

#[test]
fn derived_ends_near_the_time_bound_match_the_exact_model_for_every_seed() {
    for seed in 0..40 {
        let mut random = SplitMix64(0x7e6f_0b00 + seed);
        let mut project = Project::new();
        let assets: Vec<AssetId> = [44_100, 48_000, 96_000]
            .into_iter()
            .map(|rate| {
                project
                    .add_asset(
                        format!("audio/r{rate}.wav"),
                        "a".repeat(64),
                        2,
                        rate,
                        2_000_000,
                    )
                    .unwrap()
            })
            .collect();
        let track = project.add_track("Main").unwrap();
        for _ in 0..24 {
            let start = MAX_TIME - 400 + random.choose(300) as i64;
            let frames = 100 + random.choose(1_200) as i64;
            project
                .add_clip(track, assets[random.choose(3)], Tick(start), 0, frames)
                .unwrap();
        }
        for round in 0..40 {
            let command = Command::SetTempoMap {
                tempo_map: random_tempo_map(&mut random),
            };
            let expected = Model::from_project(&project).apply(&command);
            let applied = project.apply(command).is_ok();
            assert_eq!(applied, expected.is_some(), "seed {seed}, round {round}");
            for placement in expected.iter().flat_map(Model::placements) {
                assert_eq!(
                    project.clip_end(ClipId(placement.id)),
                    Some(Tick(placement.end)),
                    "seed {seed}, round {round}, clip {}",
                    placement.id
                );
            }
        }
    }
}

#[test]
fn a_redundant_tempo_marker_does_not_move_a_derived_end() {
    let hundred = Tempo::from_bpm(100).unwrap();
    let marked = TempoMap::new(hundred, &[(Tick(1), hundred)]).unwrap();
    for tempo_map in [constant(100_000), marked] {
        let (mut project, asset, track) = project_with(100_000, 44_100, 1_000_000);
        set_tempo(&mut project, tempo_map).unwrap();
        for (start, frames, end) in [(0, 441, 16), (0, 442, 17), (16, 441, 32), (3, 4_410, 163)] {
            let clip = project
                .add_clip(track, asset, Tick(start), 0, frames)
                .unwrap();
            assert_eq!(project.clip_end(clip), Some(Tick(end)), "{start} {frames}");
        }
    }
}

#[test]
fn a_derived_end_stays_exact_where_the_frame_of_its_start_leaves_the_i64_range() {
    let (mut project, asset, track) = project_with(10_000, 192_000, 1 << 40);
    let start = 8_000_000_000_000_000;
    for ticks in [1, 2, 1_000, 1_000_000] {
        let clip = project
            .add_clip(track, asset, Tick(start), 0, 1_200 * ticks)
            .unwrap();
        assert_eq!(project.clip_end(clip), Some(Tick(start + ticks)), "{ticks}");
    }
}
