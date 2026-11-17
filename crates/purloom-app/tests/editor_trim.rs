mod editor_common;
mod workbench_common;

use editor_common::{clip_at, scene, trim, Rig, SplitMix64, NONE, SHIFT};
use purloom_core::{ClipId, Command, Project, Tempo, TempoMap, Tick, MAX_TIME};
use purloom_ui::views::ClipEdge::{self, End as Right, Start as Left};
use purloom_ui::views::DragPhase;

fn gcd(a: i128, b: i128) -> i128 {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

struct Exact {
    rate: i128,
    segments: Vec<[i128; 2]>,
    scale: i128,
}

impl Exact {
    fn new(rate: u32, changes: &[(i64, u32)]) -> Self {
        let mut segments: Vec<[i128; 2]> = vec![[0, 120_000]];
        segments.extend(
            changes
                .iter()
                .map(|&(tick, milli)| [tick.into(), milli.into()]),
        );
        let scale = segments.iter().fold(1, |scale, &[_, milli]| {
            scale / gcd(scale, 2 * milli) * 2 * milli
        });
        Self {
            rate: rate.into(),
            segments,
            scale,
        }
    }

    fn frame_at(&self, tick: i128) -> i128 {
        let mut scaled = 0_i128;
        for (index, &[from, milli]) in self.segments.iter().enumerate() {
            let to = self
                .segments
                .get(index + 1)
                .map_or(tick, |next| next[0].min(tick));
            let ticks = if index == 0 {
                to - from
            } else {
                (to - from).max(0)
            };
            let per_tick = 125 * self.rate * (self.scale / (2 * milli));
            scaled = ticks
                .checked_mul(per_tick)
                .and_then(|term| scaled.checked_add(term))
                .expect("the exact position leaves i128");
        }
        let (frame, rest) = (scaled.div_euclid(self.scale), scaled.rem_euclid(self.scale));
        assert!(
            rest == 0 || (self.scale - rest) * (1 << 31) >= self.scale,
            "tick {tick} lies within 2^-31 frame below the next frame"
        );
        frame
    }

    fn first_tick_at(&self, frame: i128) -> i128 {
        let ok = |tick| self.frame_at(tick) >= frame;
        let (mut bad, mut good) = (-10_000_000_i128, 1_i128 << 60);
        while good - bad > 1 {
            let mid = (good + bad) / 2;
            (good, bad) = if ok(mid) { (mid, bad) } else { (good, mid) };
        }
        good
    }
}

#[derive(Clone, Copy)]
struct Spec(u32, u16, i64, &'static [(i64, u32)], [i64; 3]);

const MONO_44: Spec = Spec(44_100, 1, 441_000, &[], [960, 10_000, 44_100]);
const STEREO_48: Spec = Spec(48_000, 2, 480_000, &[], [1_920, 5_000, 48_000]);
const SLOWER: &[(i64, u32)] = &[(3_840, 60_000)];
const RATE_96: Spec = Spec(96_000, 1, 300_000, SLOWER, [2_880, 1_000, 108_000]);
const DENSE_8: Spec = Spec(8_000, 1, 6_000, &[(100, 999_000)], [700, 200, 2_000]);
const MARKERS: &[(i64, u32)] = &[(1, 999_000), (4, 999_000), (7, 999_000), (10, 999_000)];
const MARKED_8: Spec = Spec(8_000, 1, 6_000, MARKERS, [3, 0, 2]);
const T: i64 = MAX_TIME;
const SLOW: &[(i64, u32)] = &[(1, 10_000)];
const LATE: Spec = Spec(192_000, 1, 240_000, SLOW, [T - 200, 60_000, 120_000]);
const EARLY: Spec = Spec(192_000, 1, 240_000, SLOW, [0, 60_000, 120_000]);

fn trim_rig(spec: &Spec) -> (Rig, ClipId) {
    let &Spec(rate, channels, frames, tempo, clip) = spec;
    let mut p = Project::new();
    let asset = p.add_asset("media/a.wav", "0".repeat(64), channels, rate, frames);
    let change = |&(tick, milli): &(i64, u32)| (Tick(tick), Tempo::from_milli_bpm(milli).unwrap());
    let changes: Vec<_> = tempo.iter().map(change).collect();
    let tempo_map = TempoMap::new(Tempo::DEFAULT, &changes).unwrap();
    p.apply(Command::SetTempoMap { tempo_map }).unwrap();
    let track = p.add_track("T").unwrap();
    let clip = clip_at(&mut p, track, asset.unwrap(), clip);
    let mut rig = Rig::new(p);
    rig.editor.snap.enabled = false;
    (rig, clip)
}

fn committed(rig: &Rig, id: ClipId) -> [i64; 4] {
    let (clip, end) = (rig.clip(id), rig.place(id).2);
    [clip.start.0, clip.source_offset, clip.source_frames, end]
}

#[test]
fn trimming_either_edge_matches_hand_computed_clips_and_stops_at_every_limit() {
    let cases = [
        (&RATE_96, Left, -500.0, [2_860, 0, 109_000, 4_440]),
        (&MONO_44, Left, 0.0, [525, 8, 54_092, 2_880]),
        (&MONO_44, Left, 50_000.0, [2_879, 54_077, 23, 2_880]),
        (&RATE_96, Right, 1.0e6, [2_880, 1_000, 299_000, 6_350]),
        (&MONO_44, Right, 100_000.0, [960, 10_000, 431_000, 19_725]),
        (&MONO_44, Right, -3.0, [960, 10_000, 1, 961]),
        (&STEREO_48, Right, f64::NAN, [1_920, 5_000, 1, 1_921]),
        (
            &STEREO_48,
            Right,
            f64::INFINITY,
            [1_920, 5_000, 475_000, 20_920],
        ),
        (&MONO_44, Left, 1_440.0, [1_440, 21_025, 33_075, 2_880]),
        (&MONO_44, Right, 2_400.0, [960, 10_000, 33_075, 2_400]),
        (&MONO_44, Right, 2_401.0, [960, 10_000, 33_097, 2_401]),
        (&MONO_44, Right, 2_400.5, [960, 10_000, 33_097, 2_401]),
        (&MONO_44, Right, 2_400.4, [960, 10_000, 33_075, 2_400]),
        (&MONO_44, Left, 1_439.5, [1_440, 21_025, 33_075, 2_880]),
        (&MONO_44, Left, 960.0, [960, 10_000, 44_100, 2_880]),
        (&STEREO_48, Left, 2_400.0, [2_400, 17_000, 36_000, 3_840]),
        (&STEREO_48, Right, 3_000.0, [1_920, 5_000, 27_000, 3_000]),
        (&RATE_96, Left, 3_000.0, [3_000, 7_000, 102_000, 4_440]),
        (&RATE_96, Left, 4_000.0, [4_000, 65_000, 44_000, 4_440]),
        (&RATE_96, Right, 4_000.0, [2_880, 1_000, 64_000, 4_000]),
        (&RATE_96, Right, 3_000.0, [2_880, 1_000, 6_000, 3_000]),
        (&RATE_96, Right, 4_440.0, [2_880, 1_000, 108_000, 4_440]),
        (&MARKED_8, Left, 0.0, [3, 0, 2, 7]),
        (&MARKED_8, Left, 12.0, [6, 1, 1, 7]),
        (&MARKED_8, Right, 6.0, [3, 0, 1, 5]),
    ];
    let late = [
        (&LATE, Right, T - 150, [T - 200, 60_000, 60_000, T - 150]),
        (&LATE, Right, T, [T - 200, 60_000, 180_000, T - 50]),
        (&LATE, Left, T - 150, [T - 150, 120_000, 60_000, T - 100]),
        (&LATE, Left, T - 300, [T - 250, 0, 180_000, T - 100]),
        (&EARLY, Right, T, [0, 60_000, 180_000, 151]),
    ]
    .map(|(spec, edge, pointer, expected)| (spec, edge, pointer as f64, expected));
    for (spec, edge, tick, expected) in cases.into_iter().chain(late) {
        let (mut rig, id) = trim_rig(spec);
        let Spec(.., clip) = *spec;
        let before = rig.project.snapshot();
        let applied = rig.whole_trim(id, edge, tick);
        assert_eq!(committed(&rig, id), expected, "{edge:?} {tick}");
        let steps = usize::from(expected[..3] != clip);
        assert_eq!((applied.changed, rig.undo_len()), (steps == 1, steps));
        assert!(rig.undo().changed == (steps == 1) && rig.project == before);
    }
}

fn naive_trim(spec: &Spec, edge: ClipEdge, pointer: i64) -> [i64; 3] {
    let &Spec(rate, _, asset_frames, tempo, [start, offset, frames]) = spec;
    let exact = Exact::new(rate, tempo);
    let pointer = i128::from(pointer.clamp(0, 1 << 53));
    let base = exact.frame_at(start.into());
    if edge == Right {
        let wanted = (exact.frame_at(pointer) - base).clamp(1, i128::from(asset_frames - offset));
        return [start, offset, wanted as i64];
    }
    let lowest = exact.first_tick_at(base - i128::from(offset)).max(0);
    let highest = exact.first_tick_at(base + i128::from(frames)) - 1;
    let new = pointer.clamp(lowest, highest);
    let moved = exact.frame_at(new) - base;
    [
        new as i64,
        (i128::from(offset) + moved) as i64,
        (i128::from(frames) - moved) as i64,
    ]
}

fn boundaries(spec: &Spec) -> Vec<i64> {
    let &Spec(rate, _, asset_frames, tempo, [start, offset, frames]) = spec;
    let exact = Exact::new(rate, tempo);
    let base = exact.frame_at(start.into());
    let room = i128::from(asset_frames - offset);
    let marks = [
        base - i128::from(offset),
        base + i128::from(frames),
        base + 1,
        base + room,
    ];
    let around = |mark: &i128| {
        (-2..=2)
            .map(|d| (exact.first_tick_at(*mark) + d) as i64)
            .collect::<Vec<_>>()
    };
    marks.iter().flat_map(around).collect()
}

#[test]
fn seeded_pointer_ticks_commit_what_a_naive_recomputation_of_the_spec_gives() {
    let mut random = SplitMix64(0x7121_0C0D_E5EE_D001);
    for (n, spec) in [&MONO_44, &STEREO_48, &RATE_96, &DENSE_8, &MARKED_8, &LATE]
        .into_iter()
        .enumerate()
    {
        let (mut rig, id) = trim_rig(spec);
        let (original, &Spec(rate, _, asset_frames, _, clip)) = (rig.project.snapshot(), spec);
        let wild = (0..150).map(|_| random.below(30_000) as i64 - 2_000);
        for pointer in wild.chain(boundaries(spec)) {
            for edge in [Left, Right] {
                let expected = naive_trim(spec, edge, pointer);
                rig.trim(id, edge, DragPhase::Begin, pointer as f64);
                rig.trim(id, edge, DragPhase::Update, pointer as f64);
                let view = rig.view();
                let (ghost, guide) = (view.ghosts[0], view.guide);
                let applied = rig.trim(id, edge, DragPhase::End, pointer as f64);
                let [start, offset, frames, end] = committed(&rig, id);
                let (note, steps) = (
                    format!("case {n} {edge:?} {pointer}"),
                    usize::from(expected != clip),
                );
                assert_eq!([start, offset, frames], expected, "{note}");
                assert_eq!(
                    (ghost.start, ghost.end, ghost.copy),
                    (start, end, false),
                    "{note}"
                );
                assert_eq!(
                    (applied.changed, rig.undo_len()),
                    (steps == 1, steps),
                    "{note}"
                );
                let room = asset_frames - clip[1];
                if edge == Right && 1 < frames && frames < room {
                    let gap = pointer.max(0) - end;
                    assert!(gap <= 1 && (gap >= 0 || rate < 16_000), "{note}");
                    assert_eq!(guide, Some(pointer.max(0)), "{note}");
                }
                if edge == Left {
                    assert_eq!(guide, Some(start), "{note}");
                }
                assert!(
                    rig.undo().changed == (steps == 1) && rig.project == original,
                    "{note}"
                );
            }
        }
    }
}

#[test]
fn the_preview_shows_one_ghost_and_a_guide_and_cancel_or_a_stale_end_changes_nothing() {
    let (mut rig, id) = trim_rig(&MONO_44);
    let before = rig.project.snapshot();
    assert!(rig.view().ghosts.is_empty() && rig.view().guide.is_none());
    rig.trim(id, Right, DragPhase::Begin, 2_401.0);
    let view = rig.view();
    assert_eq!(
        (view.guide, view.ghosts.len(), view.ghosts[0].end),
        (Some(2_401), 1, 2_401)
    );
    assert!(view.clips.iter().all(|clip| !clip.dimmed));
    rig.trim(id, Right, DragPhase::Update, 100_000.0);
    assert_eq!(
        (rig.view().ghosts[0].end, rig.view().guide),
        (19_725, Some(19_725))
    );
    rig.trim(id, Right, DragPhase::Update, -3.0);
    assert_eq!(
        (rig.view().ghosts[0].end, rig.view().guide),
        (961, Some(961))
    );
    rig.trim(id, Right, DragPhase::Cancel, 100_000.0);
    assert!(rig.view().ghosts.is_empty() && rig.view().guide.is_none());
    rig.trim(id, Left, DragPhase::Begin, 1_440.0);
    assert_eq!(
        (rig.view().guide, rig.view().ghosts[0].start),
        (Some(1_440), 1_440)
    );
    assert!(!rig.trim(id, Right, DragPhase::End, 3_000.0).changed);
    assert!(rig.project == before && rig.undo_len() == 0 && !rig.undo().changed);
}

#[test]
fn trimming_snaps_the_pointer_to_the_grid_and_leaves_the_selection_alone() {
    let (mut rig, id) = trim_rig(&STEREO_48);
    rig.editor.snap.enabled = true;
    rig.editor.set_play_start(77.0);
    rig.whole_trim(id, Left, 2_407.0);
    assert_eq!(committed(&rig, id), [2_400, 17_000, 36_000, 3_840]);
    assert!(rig.selected().is_empty());
    assert_eq!(rig.editor.play_start(), Tick(77));
    rig.click(id, NONE);
    let (selected, play) = (rig.selected(), rig.editor.play_start());
    rig.whole_trim(id, Right, 3_003.0);
    assert_eq!(
        (committed(&rig, id)[3], rig.selected(), rig.undo_len()),
        (3_000, selected, 2)
    );
    assert_eq!(rig.editor.play_start(), play);
    assert!(rig.undo().changed && rig.undo().changed && rig.undo_len() == 0);
    for phase in [DragPhase::Begin, DragPhase::Update, DragPhase::End] {
        rig.act(trim(id, Left, phase, 2_407.0, SHIFT));
    }
    assert_eq!(committed(&rig, id), [2_407, 17_175, 35_825, 3_840]);
}

#[test]
fn trimming_snaps_to_the_edges_of_other_clips_and_never_to_its_own() {
    let (mut rig, [_, c2, ..]) = scene();
    (rig.editor.snap.to_edges, rig.ctx.grid.step) = (true, 7_680);
    assert!(rig.whole_trim(c2, Left, 3_850.0).changed);
    assert_eq!(committed(&rig, c2), [4_001, 28_025, 19_975, 4_800]);
}
