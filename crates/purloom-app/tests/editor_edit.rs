mod editor_common;
mod keys_common;
mod workbench_common;

use editor_common::{clip_at, project, scene, Rig, CTRL, NONE, SHIFT};
use keys_common::{click_track, world, Keys};
use purloom_app::{AppAction as A, Applied};
use purloom_core::{ClipId, Command, History, Meter, MeterMap, Tempo, TempoMap, Tick};
use purloom_ui::timeline::{GridMode, Viewport};
use purloom_ui::views::ClipEdge;

const MAX: i64 = purloom_core::MAX_TIME;

fn split_at(rig: &mut Rig, tick: f64) -> Applied {
    rig.editor.set_play_start(tick);
    rig.perform(A::SplitAtPlayStart)
}

fn starts(rig: &Rig, ids: &[ClipId]) -> Vec<i64> {
    ids.iter().map(|id| rig.clip(*id).start.0).collect()
}

fn fixed(rig: &mut Rig, step: i64) {
    (rig.ctx.grid.adaptive, rig.ctx.grid.step) = (false, step);
}

#[test]
fn a_split_makes_two_clips_whose_source_ranges_meet_and_selects_both() {
    let (mut rig, [c0, ..]) = scene();
    rig.click(c0, NONE);
    let (before, next) = (world(&rig.project), rig.project.next_id());
    let applied = split_at(&mut rig, 1_440.0);
    assert!(applied.changed && applied.message.is_none() && rig.undo_len() == 1);
    let (mut head, mut tail) = (before.clips[&c0], before.clips[&c0]);
    head.source_frames = 12_000;
    (tail.id, tail.start) = (ClipId(next), Tick(1_440));
    (tail.source_offset, tail.source_frames) = (12_000, 12_000);
    let mut want = before.clips.clone();
    want.extend([(c0, head), (tail.id, tail)]);
    assert_eq!(world(&rig.project).clips, want);
    assert_eq!(rig.selected_clips(), [c0, tail.id].into());
    let after = world(&rig.project);
    assert!(rig.undo().changed && world(&rig.project) == before);
    assert_eq!(rig.project.next_id(), next + 1);
    assert!(rig.redo().changed && world(&rig.project) == after);
}

#[test]
fn the_cut_stays_strictly_inside_the_clip_only_selected_clips_split_and_several_split_in_one_step()
{
    for (tick, first) in [(1_921.0, 25), (2_399.0, 11_975)] {
        let (mut rig, [_, _, c2, _]) = scene();
        rig.click(c2, NONE);
        assert!(split_at(&mut rig, tick).changed);
        assert_eq!(rig.clip(c2).source_frames, first, "{tick}");
    }
    for tick in [1_920.0, 2_400.0, 0.0, 5_000.0] {
        let (mut rig, [_, _, c2, _]) = scene();
        rig.click(c2, NONE);
        let applied = split_at(&mut rig, tick);
        assert!(
            !applied.changed && applied.message.is_some() && rig.undo_len() == 0,
            "{tick}"
        );
    }
    let (mut rig, [c0, _, c2, _]) = scene();
    rig.click(c0, NONE);
    assert!(!split_at(&mut rig, 2_000.0).changed && rig.undo_len() == 0);
    rig.click(c2, SHIFT);
    assert!(split_at(&mut rig, 2_000.0).changed && rig.selected_clips().len() == 3);
    assert_eq!(rig.project.clips().len(), 5);
    let (mut p, asset, t) = project(48_000, 480_000, 2);
    let a = clip_at(&mut p, t[0], asset, [0, 0, 48_000]);
    let b = clip_at(&mut p, t[1], asset, [960, 0, 48_000]);
    let mut rig = Rig::new(p);
    rig.perform(A::SelectAll);
    let before = world(&rig.project);
    assert!(split_at(&mut rig, 1_500.0).changed && rig.undo_len() == 1);
    assert_eq!(rig.project.clips().len(), 4);
    assert_eq!(rig.selected_clips().len(), 4);
    assert_eq!(rig.clip(a).source_frames, 37_500);
    assert_eq!(rig.clip(b).source_frames, 13_500);
    assert!(rig.undo().changed && world(&rig.project) == before);
}

fn configured(rate: u32, bpm: u32, clips: &[[i64; 3]]) -> (Rig, Vec<ClipId>) {
    let (mut p, asset, t) = project(rate, 4_000_000, 1);
    let tempo_map = TempoMap::constant(Tempo::from_bpm(bpm).unwrap());
    p.apply(Command::SetTempoMap { tempo_map }).unwrap();
    let ids = clips
        .iter()
        .map(|at| clip_at(&mut p, t[0], asset, *at))
        .collect();
    (Rig::new(p), ids)
}

#[test]
fn a_clip_that_would_get_a_part_of_zero_frames_is_skipped() {
    let (mut rig, ids) = configured(8_000, 999, &[[0, 0, 1]]);
    rig.click(ids[0], NONE);
    let end = rig.project.clip_end(ids[0]).unwrap().0;
    assert!(end >= 2);
    for tick in 1..end {
        let before = world(&rig.project);
        let applied = split_at(&mut rig, tick as f64);
        assert!(!applied.changed && applied.message.is_some() && world(&rig.project) == before);
    }
}

#[test]
fn a_clip_with_a_zero_frame_part_is_skipped_while_the_others_still_split() {
    let (mut rig, ids) = configured(8_000, 999, &[[10, 0, 1], [0, 0, 100]]);
    let native = rig.project.tempo_map().at_rate(8_000).unwrap();
    let head = |start| native.frame_at(Tick(11)) - native.frame_at(Tick(start));
    assert!(head(10) == 0 && head(0) > 0 && rig.project.clip_end(ids[0]).unwrap().0 > 11);
    rig.perform(A::SelectAll);
    assert!(split_at(&mut rig, 11.0).changed && rig.undo_len() == 1);
    assert_eq!(rig.project.clips().len(), 3);
    assert_eq!(rig.clip(ids[1]).source_frames, head(0));
}

#[test]
fn random_splits_keep_the_source_range_whole_at_every_rate_and_tempo() {
    let mut dice = editor_common::SplitMix64(0x5117_0001);
    let rates = [8_000, 11_025, 22_050, 44_100, 48_000, 96_000];
    let (mut split, mut skipped) = (0, 0);
    for _ in 0..300 {
        let rate = rates[dice.below(6)];
        let bpm = 20 + dice.below(280) as u32;
        let at = [
            dice.below(50_000) as i64,
            dice.below(100_000) as i64,
            1 + dice.below(300_000) as i64,
        ];
        let (mut rig, ids) = configured(rate, bpm, &[at]);
        let id = ids[0];
        let (start, end) = (rig.clip(id).start.0, rig.project.clip_end(id).unwrap().0);
        let cut = start + 1 + dice.below((end - start).max(2) as usize - 1) as i64;
        rig.click(id, NONE);
        let (before, next) = (world(&rig.project), rig.project.next_id());
        let applied = split_at(&mut rig, cut as f64);
        let native = rig.project.tempo_map().at_rate(rate).unwrap();
        let first = native.frame_at(Tick(cut)) - native.frame_at(Tick(start));
        let whole = before.clips[&id];
        let note = format!("{rate} {bpm} {at:?} {cut}");
        if !(start < cut && cut < end && first > 0 && whole.source_frames - first > 0) {
            assert!(!applied.changed && world(&rig.project) == before, "{note}");
            skipped += 1;
            continue;
        }
        split += 1;
        let (head, tail) = (rig.clip(id), rig.clip(ClipId(next)));
        let ok = |condition: bool| assert!(condition, "{note}");
        ok(rig.undo_len() == 1);
        ok((head.start, head.source_offset, head.source_frames)
            == (whole.start, whole.source_offset, first));
        ok((tail.start.0, tail.track, tail.asset) == (cut, whole.track, whole.asset));
        ok(head.source_offset + head.source_frames == tail.source_offset);
        ok(tail.source_frames == whole.source_frames - first);
        ok(tail.source_offset + tail.source_frames == whole.source_offset + whole.source_frames);
        ok(rig.project.clip_end(id).unwrap().0 <= cut
            && rig.project.clip_end(tail.id).unwrap().0 == end);
        ok(rig.undo().changed && world(&rig.project) == before);
    }
    assert!(split >= 150 && skipped < split, "{split} {skipped}");
}

#[test]
fn a_nudge_moves_one_grid_step_and_fine_a_sixteenth_and_the_selection_shares_one_delta() {
    for (step, fine) in [(15, 1), (16, 1), (480, 30), (960, 60), (3_840, 240)] {
        let (mut rig, [c0, ..]) = scene();
        fixed(&mut rig, step);
        rig.click(c0, NONE);
        let before = rig.project.snapshot();
        let applied = rig.perform(A::NudgeRight { fine: false });
        assert!(applied.changed && applied.message.is_none() && rig.undo_len() == 1);
        assert_eq!(rig.clip(c0).start.0, 960 + step);
        rig.perform(A::NudgeLeft { fine: false });
        rig.perform(A::NudgeRight { fine: true });
        assert_eq!(rig.clip(c0).start.0, 960 + fine, "{step}");
        rig.perform(A::NudgeLeft { fine: true });
        assert_eq!((rig.clip(c0).start.0, rig.undo_len()), (960, 4));
        for _ in 0..4 {
            rig.undo();
        }
        assert!(rig.project == before);
    }
    let (mut rig, [c0, _, c2, c3]) = scene();
    rig.perform(A::SelectAll);
    rig.click(c0, NONE);
    rig.click(c2, SHIFT);
    rig.click(c3, SHIFT);
    rig.perform(A::NudgeLeft { fine: false });
    assert_eq!(starts(&rig, &[c0, c2, c3]), [945, 1_905, 3_986]);
    assert_eq!(rig.undo_len(), 1);
}

#[test]
fn the_delta_comes_from_the_step_at_the_clip_nearest_the_edge_that_leads() {
    let (mut p, asset, t) = project(48_000, 480_000, 3);
    let a = clip_at(&mut p, t[0], asset, [960, 0, 12_000]);
    let b = clip_at(&mut p, t[1], asset, [2_400, 0, 12_000]);
    let long = clip_at(&mut p, t[2], asset, [1_000, 0, 62_500]);
    let meters = [
        (Tick::ZERO, Meter::COMMON),
        (Tick(1_920), Meter::new(7, 8).unwrap()),
    ];
    let meter_map = MeterMap::new(&meters).unwrap();
    History::new()
        .do_(&mut p, Command::SetMeterMap { meter_map })
        .unwrap();
    let mut rig = Rig::new(p);
    rig.ctx.viewport = Viewport {
        left: 0.0,
        scale: 0.02,
    };
    rig.ctx.grid = GridMode {
        adaptive: true,
        step: 0,
    };
    let step_at = |tick: i64| {
        let meter = rig.project.meter_map().meter_at(Tick(tick));
        rig.ctx.grid.effective(meter.beat().0, meter.bar().0, 0.02)
    };
    let (left, right) = (step_at(960), step_at(2_400));
    assert_ne!(left, right);
    rig.perform(A::SelectAll);
    rig.perform(A::NudgeLeft { fine: false });
    assert_eq!(
        starts(&rig, &[a, b, long]),
        [960 - left, 2_400 - left, 1_000 - left]
    );
    rig.undo();
    rig.perform(A::NudgeRight { fine: false });
    assert_eq!(
        starts(&rig, &[a, b, long]),
        [960 + right, 2_400 + right, 1_000 + right]
    );
}

#[test]
fn a_grid_step_of_any_size_gives_a_bounded_nudge() {
    for (step, right, left) in [
        (i64::MAX, MAX - 960, 0),
        (i64::MIN, 961, 959),
        (0, 961, 959),
    ] {
        let (mut rig, [c0, ..]) = scene();
        fixed(&mut rig, step);
        rig.click(c0, NONE);
        assert!(rig.perform(A::NudgeRight { fine: false }).changed);
        assert_eq!(rig.clip(c0).start.0, right, "{step}");
        rig.undo();
        assert!(rig.perform(A::NudgeLeft { fine: false }).changed);
        assert_eq!(rig.clip(c0).start.0, left, "{step}");
    }
}

#[test]
fn a_nudge_stops_at_tick_zero_and_at_the_last_representable_end() {
    let (mut rig, [c0, _, c2, _]) = scene();
    fixed(&mut rig, 400);
    rig.click(c0, NONE);
    rig.click(c2, SHIFT);
    for want in [[560, 1_520], [160, 1_120], [0, 960]] {
        assert!(rig.perform(A::NudgeLeft { fine: false }).changed);
        assert_eq!(starts(&rig, &[c0, c2]), want);
    }
    let stuck = rig.perform(A::NudgeLeft { fine: false });
    assert!(!stuck.changed && stuck.message.is_some() && rig.undo_len() == 3);
    let (mut p, asset, t) = project(48_000, 480_000, 1);
    let late = p.add_clip(t[0], asset, Tick(MAX - 140), 0, 2_500).unwrap();
    let mut rig = Rig::new(p);
    rig.click(late, NONE);
    for want in [MAX - 125, MAX - 110, MAX - 100] {
        assert!(rig.perform(A::NudgeRight { fine: false }).changed);
        assert_eq!(rig.clip(late).start.0, want);
    }
    assert!(!rig.perform(A::NudgeRight { fine: false }).changed && rig.undo_len() == 3);
    assert_eq!(rig.project.clip_end(late).unwrap().0, MAX);
}

#[test]
fn nudging_nothing_or_tracks_is_refused_and_overlaps_are_named_only_when_new() {
    let (mut rig, _) = scene();
    for action in [A::NudgeLeft { fine: false }, A::NudgeRight { fine: true }] {
        let applied = rig.perform(action);
        assert!(!applied.changed && applied.message.is_some());
    }
    rig.act(click_track(0, NONE));
    assert!(rig.perform(A::NudgeRight { fine: false }).message.is_some() && rig.undo_len() == 0);
    let (mut p, asset, t) = project(48_000, 480_000, 3);
    let a = clip_at(&mut p, t[0], asset, [0, 0, 24_000]);
    clip_at(&mut p, t[0], asset, [960, 0, 24_000]);
    let c = clip_at(&mut p, t[1], asset, [0, 0, 24_000]);
    clip_at(&mut p, t[1], asset, [960, 0, 24_000]);
    clip_at(&mut p, t[2], asset, [0, 0, 24_000]);
    clip_at(&mut p, t[2], asset, [0, 0, 24_000]);
    let mut rig = Rig::new(p);
    fixed(&mut rig, 960);
    rig.click(a, NONE);
    let one = rig.perform(A::NudgeRight { fine: false });
    assert_eq!(
        one.message.as_deref(),
        Some("Clips overlap on T0: the engine plays both")
    );
    assert!(rig.perform(A::NudgeRight { fine: false }).message.is_none());
    rig.perform(A::NudgeLeft { fine: false });
    rig.perform(A::NudgeLeft { fine: false });
    rig.click(a, NONE);
    rig.click(c, SHIFT);
    let both = rig.perform(A::NudgeRight { fine: false });
    assert_eq!(
        both.message.as_deref(),
        Some("Clips overlap on T0, T1: the engine plays both")
    );
    let (mut rig, [c0, ..]) = scene();
    let trimmed = rig.whole_trim(c0, ClipEdge::End, 4_000.0);
    assert_eq!(
        trimmed.message.as_deref(),
        Some("Clips overlap on T0: the engine plays both")
    );
}

#[test]
fn a_move_to_another_row_and_a_copy_name_the_track_they_now_overlap_on() {
    let overlap = Some("Clips overlap on T0: the engine plays both");
    let (mut rig, [c0, ..]) = scene();
    assert!(rig.whole_drag(c0, (0.0, 1), NONE).message.is_none());
    let (mut rig, [_, _, c2, _]) = scene();
    assert_eq!(
        rig.whole_drag(c2, (-240.0, -1), NONE).message.as_deref(),
        overlap
    );
    let (mut rig, [_, _, _, c3]) = scene();
    assert_eq!(
        rig.whole_drag(c3, (0.0, -2), CTRL).message.as_deref(),
        overlap
    );
    assert_eq!(rig.undo_len(), 1);
}
