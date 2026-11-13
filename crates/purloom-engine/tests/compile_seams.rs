mod compile_common;

use compile_common::{bits, channel, samples, SplitMix, Synthetic};
use purloom_audio_io::{resampled_frames, Pcm};
use purloom_core::{AssetId, ClipId, Command, Tempo, TempoMap, Tick};
use purloom_engine::{DiagnosticKind, Subject, MAX_OVERLAP};

const ENGINE_RATES: [u32; 5] = [44_100, 48_000, 88_200, 96_000, 192_000];
const ASSET_RATES: [u32; 4] = [22_050, 44_100, 48_000, 96_000];
const TEMPOS: [u32; 6] = [10_000, 60_000, 120_000, 133_300, 240_000, 999_000];
const CASES: u64 = 300;
const PIECE: i64 = 32;

struct Scene {
    rate: u32,
    native: u32,
    channels: u8,
    constant: bool,
    initial: u32,
    changes: Vec<(i64, u32)>,
    frames: i64,
    start: i64,
    bounds: Vec<i64>,
    moved: usize,
}

fn scene(seed: u64) -> Scene {
    let mut random = SplitMix(seed.wrapping_mul(0x2545_F491_4F6C_DD1D) ^ 0x5EA3);
    let initial = random.pick(&TEMPOS);
    let mut tick = 0;
    let changes = (0..random.below(4))
        .map(|_| {
            tick += random.between(1, 3_000);
            (tick, random.pick(&TEMPOS))
        })
        .collect();
    let frames = random.between(400, 1_500);
    let offset = random.between(0, frames / 4);
    let length = random.between(128, frames - offset);
    let pieces = random.between(2, 4);
    let spare = length - PIECE * pieces;
    let mut marks: Vec<i64> = (1..pieces).map(|_| random.between(0, spare)).collect();
    marks.sort_unstable();
    let mut bounds = vec![offset];
    bounds.extend(
        (1..)
            .zip(&marks)
            .map(|(index, mark)| offset + PIECE * index + mark),
    );
    bounds.push(offset + length);
    Scene {
        rate: random.pick(&ENGINE_RATES),
        native: random.pick(&ASSET_RATES),
        channels: random.pick(&[1, 2]),
        constant: random.chance(1, 2),
        initial,
        changes,
        frames,
        start: random.between(0, 2_000),
        moved: 1 + random.below(pieces as u64 - 1) as usize,
        bounds,
    }
}

fn content(scene: &Scene) -> Pcm {
    let frames = resampled_frames(scene.frames as u64, scene.native, scene.rate) as usize;
    let samples: Vec<f32> = (0..frames)
        .flat_map(|frame| {
            let step = (frame % 8_191) as f32;
            let (left, right) = if scene.constant {
                (0.25, 0.25)
            } else {
                ((step + 1.0) / 16_384.0, (8_191.0 - step) / 16_384.0)
            };
            [left, right].into_iter().take(usize::from(scene.channels))
        })
        .collect();
    Pcm::new(scene.channels, samples.into_boxed_slice()).unwrap()
}

fn project(scene: &Scene, split: bool) -> (Synthetic, Vec<ClipId>) {
    let mut world = Synthetic::new(scene.rate);
    let changes: Vec<(Tick, Tempo)> = scene
        .changes
        .iter()
        .map(|&(at, milli)| (Tick(at), Tempo::from_milli_bpm(milli).unwrap()))
        .collect();
    let initial = Tempo::from_milli_bpm(scene.initial).unwrap();
    world.studio.run(Command::SetTempoMap {
        tempo_map: TempoMap::new(initial, &changes).unwrap(),
    });
    let asset = world.asset(1, scene.native, scene.frames, content(scene));
    let ends = [scene.bounds[0], scene.bounds[scene.bounds.len() - 1]];
    let bounds = if split { &scene.bounds } else { &ends[..] };
    let mut clips: Vec<ClipId> = Vec::new();
    for pair in bounds.windows(2) {
        let length = pair[1] - pair[0];
        clips.push(match clips.last() {
            Some(&previous) => world.follow(previous, pair[0], length),
            None => world.clip(asset, scene.start, pair[0], length),
        });
    }
    (world, clips)
}

fn assert_one_solid_run(heard: &[f32], value: f32, label: &str) {
    let left = channel(heard, 0);
    let first = left.iter().position(|&sample| sample != 0.0).unwrap();
    let last = left.iter().rposition(|&sample| sample != 0.0).unwrap();
    let solid = left[first..=last].iter().all(|&sample| sample == value);
    assert!(solid, "{label}: a gap or a doubled frame inside the sound");
}

#[test]
fn splitting_a_clip_at_its_end_tick_never_changes_what_is_heard() {
    for seed in 0..CASES {
        let scene = scene(seed);
        let ((mut whole, _), (mut split, pieces)) = (project(&scene, false), project(&scene, true));
        for faded in [false, true] {
            let label = format!("seed {seed} faded {faded}");
            let (one, many) = (whole.compile(faded), split.compile(faded));
            assert_eq!(many.plan.buses()[0].clips.len(), 1, "{label}");
            assert_eq!(one.content_end, many.content_end, "{label}");
            let begin = one.plan.buses()[0].clips[0].start;
            let frames = (one.content_end - begin) as u64 + 16;
            let heard_whole = samples(one, scene.rate, begin, frames, 480);
            let heard_split = samples(many, scene.rate, begin, frames, 480);
            assert_eq!(bits(&heard_whole), bits(&heard_split), "{label}");
            if !faded && scene.constant {
                assert_one_solid_run(&heard_split, 0.25, &label);
            }
        }
        let (id, track) = (pieces[scene.moved], split.track);
        let at = split.studio.project.clips()[&id].start;
        for (start, merged) in [(Tick(at.0 + 1), false), (at, true)] {
            split.studio.run(Command::MoveClip { id, track, start });
            let compiled = split.compile(false);
            let one_clip = compiled.plan.buses()[0].clips.len() == 1;
            assert_eq!(one_clip, merged, "seed {seed} moved to {start:?}");
        }
    }
}

fn audit(rate: u32) -> (Synthetic, AssetId) {
    let mut world = Synthetic::new(rate);
    let asset = world.constant(7, 48_000, 8_000, 0.25);
    (world, asset)
}

#[test]
fn the_audits_split_at_44100_over_48000_has_neither_an_overlap_nor_a_gap() {
    let (mut whole, asset) = audit(44_100);
    whole.clip(asset, 0, 4_000, 100);
    let (mut split, asset) = audit(44_100);
    let first = split.clip(asset, 0, 4_000, 50);
    assert_eq!(split.studio.project.clip_end(first), Some(Tick(2)));
    split.follow(first, 4_050, 50);
    assert_eq!(whole.placements(), [(0, 3_675, 92)]);
    assert_eq!(split.placements(), [(0, 3_675, 92)]);
    let heard = split.heard(100, false);
    assert_eq!(heard[..92], [0.25; 92]);
    assert!(heard[92..].iter().all(|&sample| sample == 0.0));
}

#[test]
fn clips_a_tick_apart_on_another_asset_or_after_a_source_jump_keep_their_own_placement() {
    let (mut world, asset) = audit(44_100);
    let other = world.constant(8, 48_000, 8_000, 0.25);
    let first = world.clip(asset, 0, 4_000, 50);
    let end = world.studio.project.clip_end(first).unwrap().0;
    world.clip(asset, end + 1, 4_050, 50);
    world.clip(other, end, 4_050, 50);
    world.clip(asset, end, 4_051, 50);
    assert_eq!(
        world.placements(),
        [
            (0, 3_675, 46),
            (45, 3_721, 46),
            (45, 3_722, 46),
            (68, 3_721, 46)
        ]
    );
}

#[test]
fn a_run_of_contiguous_clips_counts_once_against_the_overlap_limit() {
    let (mut world, asset) = audit(44_100);
    for _ in 0..MAX_OVERLAP - 1 {
        world.clip(asset, 0, 4_000, 100);
    }
    let first = world.clip(asset, 0, 4_000, 50);
    world.follow(first, 4_050, 50);
    let compiled = world.compile(false);
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );
    assert_eq!(compiled.plan.buses()[0].clips.len(), MAX_OVERLAP);
}

#[test]
fn a_run_is_kept_or_dropped_whole_and_its_diagnostic_names_its_first_clip() {
    let mut world = Synthetic::new(48_000);
    let pcm = Pcm::new(1, vec![0.25; 600].into_boxed_slice()).unwrap();
    let short = world.asset(9, 48_000, 1_000, pcm);
    let first = world.clip(short, 0, 0, 400);
    world.follow(first, 400, 400);
    let compiled = world.compile(false);
    let reported: Vec<_> = compiled
        .diagnostics
        .iter()
        .map(|d| (d.subject, d.kind.clone()))
        .collect();
    assert_eq!(
        reported,
        [(Subject::Clip(first), DiagnosticKind::ClipOutOfRange)]
    );
    assert!(compiled.plan.buses()[0].clips.is_empty());
}

#[test]
fn each_clip_joins_at_most_one_neighbour_on_either_side() {
    let (mut ahead, asset) = audit(48_000);
    let first = ahead.clip(asset, 0, 0, 100);
    ahead.clip(asset, 0, 0, 100);
    ahead.follow(first, 100, 100);
    assert_eq!(ahead.placements(), [(0, 0, 200), (0, 0, 100)]);
    let (mut behind, asset) = audit(48_000);
    let first = behind.clip(asset, 0, 0, 100);
    behind.follow(first, 100, 100);
    behind.follow(first, 100, 100);
    assert_eq!(behind.placements(), [(0, 0, 200), (100, 100, 100)]);
}
