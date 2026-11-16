mod editor_common;
mod workbench_common;

use editor_common::{click, clip_at, empty, project, scene, Rig, ALT, CTRL, NONE, SHIFT};
use purloom_app::Applied;
use purloom_core::{ClipId, Command, Meter, MeterMap, Tempo, TempoMap, Tick, MAX_TIME};
use purloom_gfx::Point;
use purloom_ui::timeline::{GridMode, Viewport};
use purloom_ui::views::DragPhase::{Begin, Cancel, End, Update};
use purloom_ui::views::{ArrangementAction as Act, ContextTarget};

fn dragged(picks: &[usize], who: usize, at: (f64, i32), snap: bool) -> (Rig, [ClipId; 4]) {
    let (mut rig, clips) = scene();
    rig.editor.snap.enabled = snap;
    for pick in picks {
        rig.click(clips[*pick], SHIFT);
    }
    rig.whole_drag(clips[who], at, NONE);
    (rig, clips)
}

#[test]
fn a_move_snaps_to_the_grid_at_three_scales_and_shift_or_the_switch_inverts_it() {
    for (scale, start) in [(4.0, 1_065), (0.25, 1_080), (0.01, 0)] {
        let (mut rig, [c1, ..]) = scene();
        rig.ctx.viewport.scale = scale;
        rig.ctx.grid = GridMode::DEFAULT;
        let applied = rig.whole_drag(c1, (100.0, 0), NONE);
        assert!(applied.changed && applied.message.is_none());
        assert_eq!(
            (rig.place(c1), rig.undo_len()),
            ((0, start, start + 960), 1),
            "{scale}"
        );
    }
    for (enabled, held) in [(true, NONE), (true, SHIFT), (false, NONE), (false, SHIFT)] {
        let (mut rig, [c1, ..]) = scene();
        rig.editor.snap.enabled = enabled;
        rig.whole_drag(c1, (100.0, 0), held);
        let snapped = enabled != held.shift;
        assert_eq!(
            rig.place(c1).1,
            if snapped { 1_065 } else { 1_060 },
            "{enabled} {held:?}"
        );
    }
}

#[test]
fn the_adaptive_grid_step_is_that_of_the_meter_at_the_target() {
    let (mut rig, [c1, ..]) = scene();
    let changes = [
        (Tick(0), Meter::COMMON),
        (Tick(2_000), Meter::new(3, 4).unwrap()),
    ];
    let meter_map = MeterMap::new(&changes).unwrap();
    rig.project
        .apply(Command::SetMeterMap { meter_map })
        .unwrap();
    rig.ctx.grid = GridMode::DEFAULT;
    rig.ctx.viewport.scale = 0.004;
    rig.whole_drag(c1, (5_040.0, 0), NONE);
    assert_eq!(rig.place(c1).1, 5_760);
}

fn edge_scene() -> (Rig, [ClipId; 4]) {
    let (mut rig, clips) = scene();
    rig.editor.snap.to_edges = true;
    rig.ctx.grid.step = 7_680;
    (rig.ctx.viewport.scale, rig.ctx.width_px) = (1.0, 50.0);
    (rig, clips)
}

#[test]
fn snapping_to_clip_edges_is_a_switch_that_skips_what_moves_and_looks_one_viewport_around() {
    let start_after = |who: usize, edges: bool, delta: f64| {
        let (mut rig, clips) = scene();
        rig.editor.snap.to_edges = edges;
        rig.whole_drag(clips[who], (delta, 0), NONE);
        rig.place(clips[who]).1
    };
    assert_eq!(start_after(0, false, 3_042.0), 4_005);
    assert_eq!(start_after(0, true, 3_042.0), 4_001);
    assert_eq!(start_after(3, true, 1.0), 4_005);
    for (left, scale) in [(0.0, 1.0), (5_000.0, 1.0), (0.0, 2.0), (0.0, 0.5)] {
        for (target, start) in [(3_951, 4_001), (4_151, 4_101), (4_152, 7_680)] {
            let (mut rig, [c1, ..]) = edge_scene();
            rig.ctx.viewport = Viewport { left, scale };
            rig.ctx.width_px = 50.0 * scale;
            rig.whole_drag(c1, ((target - 960) as f64, 0), NONE);
            assert_eq!(rig.place(c1).1, start, "{left} {scale} {target}");
        }
    }
    let (mut rig, [c1, c2, ..]) = edge_scene();
    rig.click(c1, NONE);
    rig.click(c2, SHIFT);
    rig.whole_drag(c1, (2_882.0, 0), NONE);
    assert_eq!((rig.place(c1).1, rig.place(c2).1), (7_680, 10_560));
    for (mac, held, copies) in [
        (false, CTRL, true),
        (true, ALT, true),
        (false, ALT, false),
        (true, CTRL, false),
    ] {
        let (mut rig, [_, c2, ..]) = edge_scene();
        rig.ctx.mac = mac;
        let free = rig.project.next_id();
        rig.whole_drag(c2, (950.0, 0), held);
        let (start, snapped) = if copies {
            (rig.clip(ClipId(free)).start.0, 4_800)
        } else {
            (rig.place(c2).1, 7_680)
        };
        assert_eq!(start, snapped, "{mac} {held:?}");
    }
    for (on, held) in [(true, SHIFT), (false, NONE), (false, SHIFT)] {
        let (mut rig, [c1, ..]) = scene();
        (rig.editor.snap.enabled, rig.editor.snap.to_edges) = (on, true);
        rig.whole_drag(c1, (3_042.0, 0), held);
        let at = if on == held.shift { 4_002 } else { 4_001 };
        assert_eq!(rig.place(c1).1, at, "{on} {held:?}");
    }
}

#[test]
fn a_multi_selection_keeps_its_relative_offsets_and_moves_to_the_same_rows() {
    let (rig, [c1, c2, c3, _]) = dragged(&[0, 1], 0, (1_000.0, 1), false);
    assert_eq!(rig.place(c1), (1, 1_960, 2_920));
    assert_eq!(rig.place(c2), (1, 4_840, 5_800));
    assert_eq!((rig.place(c3), rig.undo_len()), ((1, 1_920, 2_400), 1));
    let (rig, [c1, c2, ..]) = dragged(&[0, 1], 1, (100.0, 0), true);
    assert_eq!((rig.place(c2).1, rig.place(c1).1), (3_945, 1_065));
}

#[test]
fn deltas_are_clamped_at_tick_zero_the_first_and_last_row_and_the_largest_tick() {
    for snap in [true, false] {
        let (rig, [c1, ..]) = dragged(&[], 0, (-5_000.0, 0), snap);
        assert_eq!(rig.place(c1).1, 0, "{snap}");
        for who in [0, 1] {
            let (rig, [c1, c2, ..]) = dragged(&[0, 1], who, (-5_000.0, 0), snap);
            assert_eq!((rig.place(c1).1, rig.place(c2).1), (0, 2_880), "{who}");
            let (rig, [c1, c2, ..]) = dragged(&[0, 1], who, (1.0e30, 0), snap);
            let ends = (rig.place(c1).2, rig.place(c2).2);
            assert_eq!(ends, (MAX_TIME - 2_880, MAX_TIME), "{who}");
        }
        let (mut rig, [c1, c2, ..]) = dragged(&[], 0, (1.0e30, 0), snap);
        assert_eq!(rig.place(c1), (0, MAX_TIME - 960, MAX_TIME), "{snap}");
        rig.whole_drag(c2, (f64::INFINITY, 0), NONE);
        assert_eq!(rig.place(c2).1, MAX_TIME - 960);
    }
    let (mut rig, [.., c3, _]) = dragged(&[], 2, (0.0, -5), true);
    assert_eq!(rig.place(c3).0, 0);
    rig.whole_drag(c3, (0.0, 5), NONE);
    assert_eq!(rig.place(c3).0, 2);
    for who in [0, 2] {
        let (mut rig, clips) = dragged(&[0, 2], who, (0.0, -1), true);
        let rows = |rig: &Rig| (rig.place(clips[0]).0, rig.place(clips[2]).0);
        assert_eq!((rig.undo_len(), rows(&rig)), (0, (0, 1)), "{who}");
        rig.whole_drag(clips[who], (0.0, 5), NONE);
        assert_eq!(rows(&rig), (1, 2), "{who}");
    }
}

#[test]
fn a_copy_adds_fresh_selected_clips_leaves_the_originals_and_is_one_undo_step() {
    let (mut rig, [c1, _, c3, _]) = scene();
    rig.editor.snap.enabled = false;
    rig.click(c1, NONE);
    rig.click(c3, SHIFT);
    let (before, free) = (rig.project.snapshot(), rig.project.next_id());
    assert!(rig.whole_drag(c1, (500.0, 1), CTRL).changed);
    assert_eq!((rig.undo_len(), rig.place(c1)), (1, (0, 960, 1_920)));
    assert_eq!(rig.selected(), [free, free + 1]);
    let (first, second) = (ClipId(free), ClipId(free + 1));
    assert_eq!((rig.place(first).0, rig.place(second).0), (1, 2));
    assert_eq!(
        (rig.clip(first).start.0, rig.clip(second).start.0),
        (1_460, 2_420)
    );
    let (copy, copy_of_other) = (rig.clip(first), rig.clip(second));
    assert_eq!(copy.asset, rig.clip(c1).asset);
    assert_eq!((copy.source_offset, copy.source_frames), (0, 24_000));
    assert_eq!(
        (copy_of_other.source_offset, copy_of_other.source_frames),
        (100, 12_000)
    );

    let after = rig.project.snapshot();
    assert!(rig.undo().changed && rig.selected().is_empty());
    assert_eq!(rig.project.next_id(), free + 2);
    assert!(rig.project.clips() == before.clips() && rig.project.tracks() == before.tracks());
    assert!(rig.redo().changed && rig.project == after);
}

#[test]
fn a_copy_without_any_travel_still_adds_the_copy_over_the_original() {
    let (mut rig, [c1, ..]) = scene();
    let free = rig.project.next_id();
    rig.drag(c1, Begin, (0.0, 0), CTRL);
    let ghost = rig.view().ghosts[0];
    assert_eq!((ghost.track, ghost.start, ghost.end), (0, 960, 1_920));
    assert!(ghost.copy && rig.drag(c1, End, (0.0, 0), CTRL).changed);
    let (copy, original) = (rig.place(ClipId(free)), rig.place(c1));
    assert_eq!([copy, original], [(0, 960, 1_920); 2]);
    assert_eq!((rig.selected(), rig.undo_len()), (vec![free], 1));
}

#[test]
fn the_copy_key_is_alt_on_a_mac_and_control_elsewhere_and_toggling_it_switches_mode() {
    for (mac, held) in [(false, CTRL), (false, ALT), (true, ALT), (true, CTRL)] {
        let (mut rig, [c1, ..]) = scene();
        rig.ctx.mac = mac;
        rig.editor.snap.enabled = false;
        rig.whole_drag(c1, (400.0, 0), held);
        let copies = if mac { held.alt } else { held.control };
        assert_eq!(
            rig.project.clips().len(),
            if copies { 5 } else { 4 },
            "{mac}"
        );
        assert_eq!(rig.place(c1).1, if copies { 960 } else { 1_360 });
    }
    let (mut rig, [c1, ..]) = scene();
    rig.editor.snap.enabled = false;
    rig.drag(c1, Begin, (300.0, 0), NONE);
    rig.drag(c1, Update, (300.0, 0), CTRL);
    rig.drag(c1, Update, (300.0, 0), NONE);
    assert!(rig.drag(c1, End, (300.0, 0), NONE).changed);
    assert_eq!((rig.project.clips().len(), rig.place(c1).1), (4, 1_260));
    rig.drag(c1, Begin, (300.0, 0), NONE);
    rig.drag(c1, Update, (300.0, 0), NONE);
    assert!(rig.drag(c1, End, (300.0, 0), CTRL).changed);
    assert_eq!((rig.project.clips().len(), rig.place(c1).1), (5, 1_260));
    assert_eq!(rig.place(ClipId(rig.project.next_id() - 1)).1, 1_560);
}

#[test]
fn a_gesture_that_changes_nothing_adds_no_command_and_no_undo_step() {
    let (mut rig, [c1, ..]) = scene();
    let before = rig.project.snapshot();
    for at in [(0.0, 0), (3.0, 0)] {
        assert!(!rig.whole_drag(c1, at, NONE).changed);
    }
    rig.drag(c1, Begin, (500.0, 1), NONE);
    rig.drag(c1, Update, (0.0, 0), NONE);
    let applied = rig.drag(c1, End, (0.0, 0), NONE);
    assert!(!applied.changed && applied.message.is_none());
    assert!(rig.undo_len() == 0 && rig.project == before);
}

#[test]
fn cancel_and_a_second_begin_leave_the_project_and_the_history_untouched() {
    let (mut rig, [c1, c2, ..]) = scene();
    let before = rig.project.snapshot();
    rig.drag(c1, Begin, (300.0, 1), NONE);
    rig.drag(c1, Update, (400.0, 1), CTRL);
    rig.drag(c1, Cancel, (400.0, 1), CTRL);
    assert!(!rig.drag(c1, End, (400.0, 1), NONE).changed);
    rig.drag(c1, Begin, (300.0, 1), NONE);
    rig.drag(c2, Begin, (300.0, 0), NONE);
    assert_eq!((rig.selected(), rig.editor.play_start().0), (vec![c2.0], 0));
    assert!(!rig.drag(c1, End, (400.0, 0), NONE).changed);
    assert_eq!(rig.view().ghosts.len(), 1);
    assert!(!rig.drag(c2, End, (0.0, 0), NONE).changed);
    assert!(rig.view().ghosts.is_empty());
    for action in [click(c2, NONE), empty(NONE)] {
        rig.drag(c1, Begin, (300.0, 1), NONE);
        rig.act(action);
        assert!(rig.view().ghosts.is_empty() && !rig.drag(c1, End, (300.0, 1), NONE).changed);
    }
    rig.drag(c1, Begin, (300.0, 1), NONE);
    rig.editor.select_track(rig.project.tracks()[2].id);
    assert!(rig.view().ghosts.is_empty() && !rig.drag(c1, End, (300.0, 1), NONE).changed);
    rig.click(c1, NONE);
    rig.drag(ClipId(9_999), Begin, (5.0, 0), NONE);
    assert!(rig.selected() == [c1.0] && rig.view().ghosts.is_empty());
    assert!(rig.undo_len() == 0 && rig.project == before);
}

#[test]
fn zooming_scrolling_and_opening_a_menu_mid_drag_leave_the_gesture_alone() {
    let (mut rig, [c1, ..]) = scene();
    rig.drag(c1, Begin, (300.0, 0), NONE);
    let (anchor_px, factor, target) = (10.0, 2.0, ContextTarget::Clip(c1.0));
    for action in [
        Act::Zoom { anchor_px, factor },
        Act::ScrollTimeline { left_ticks: 5.0 },
        Act::ScrollRows { top_px: 5.0 },
        Act::ContextMenu {
            target,
            at: Point::new(1.0, 1.0),
        },
    ] {
        assert_eq!(rig.act(action), Applied::default());
        assert_eq!(rig.view().ghosts.len(), 1);
    }
    assert!(rig.drag(c1, End, (300.0, 0), NONE).changed);
}

#[test]
fn the_pointer_travel_rounds_half_away_from_zero() {
    for (travel, start) in [(100.5, 1_061), (-100.5, 859), (100.4, 1_060), (-100.4, 860)] {
        let (mut rig, [c1, ..]) = scene();
        rig.editor.snap.enabled = false;
        rig.whole_drag(c1, (travel, 0), NONE);
        assert_eq!(rig.place(c1).1, start, "{travel}");
    }
}

#[test]
fn a_clip_near_the_last_tick_moves_as_core_allows_when_frames_exceed_sixty_four_bits() {
    let (mut p, asset, tracks) = project(192_000, 1_000, 1);
    let tempo_map = TempoMap::constant(Tempo::from_milli_bpm(10_000).unwrap());
    p.apply(Command::SetTempoMap { tempo_map }).unwrap();
    let clip = clip_at(&mut p, tracks[0], asset, [MAX_TIME - 100, 0, 1]);
    let mut rig = Rig::new(p);
    rig.editor.snap.enabled = false;
    assert!(!rig.whole_drag(clip, (0.4, 0), NONE).changed);
    assert_eq!(rig.place(clip), (0, MAX_TIME - 100, MAX_TIME - 99));
    assert!(rig.whole_drag(clip, (1.0e30, 0), NONE).changed);
    assert_eq!(rig.place(clip), (0, MAX_TIME - 1, MAX_TIME));
}

#[test]
fn undo_and_redo_restore_a_move_exactly_and_are_refused_during_a_drag() {
    let (mut rig, [c1, ..]) = scene();
    let before = rig.project.snapshot();
    rig.whole_drag(c1, (700.0, 1), NONE);
    let after = rig.project.snapshot();
    assert!(rig.undo().changed && rig.project == before);
    assert!(rig.redo().changed && rig.project == after);
    rig.drag(c1, Begin, (10.0, 0), NONE);
    let refused = rig.undo();
    assert!(!refused.changed && refused.message.is_some());
    assert!(!rig.redo().changed && rig.project == after);
    rig.drag(c1, Cancel, (10.0, 0), NONE);
    assert!(rig.undo().changed && rig.project == before);
    rig.drag(c1, Begin, (10.0, 0), NONE);
    let refused = rig.redo();
    assert_eq!(rig.editor.message(), refused.message.as_deref());
    rig.editor.select_track(rig.project.tracks()[0].id);
    assert!(rig.editor.message().is_some());
    assert!(rig.redo().changed && rig.project == after);
    assert!(rig.editor.message().is_none());
}

#[test]
fn a_commit_the_core_refuses_changes_nothing_and_leaves_a_one_line_message() {
    let (mut rig, [c1, c2, ..]) = scene();
    rig.click(c1, NONE);
    rig.click(c2, SHIFT);
    rig.drag(c1, Begin, (400.0, 1), NONE);
    rig.project.remove_clip(c2).unwrap();
    let before = rig.project.snapshot();
    let applied = rig.drag(c1, End, (400.0, 1), NONE);
    let message = applied.message.unwrap();
    assert!(!applied.changed && !message.is_empty() && !message.contains('\n'));
    assert_eq!(rig.editor.message(), Some(message.as_str()));
    assert!(rig.view().ghosts.is_empty());
    assert!(rig.drag(c1, End, (400.0, 1), NONE).message.is_none());
    assert!(rig.project == before && rig.undo_len() == 0);
    rig.click(c1, NONE);
    assert!(rig.editor.message().is_none());
}
