use purloom_gfx::Rect;
use purloom_ui::theme::ACCENT_SELECTION;
use purloom_ui::views::ArrangementAction as A;
use purloom_ui::views::DragPhase::{Begin, Cancel, End, Update};
use purloom_ui::views::{ContextTarget, LoopGrab};
use purloom_ui::CursorIcon::{Default as Normal, Grab, Grabbing, ResizeHorizontal as Resize};
use purloom_ui::{Event, WidgetId};

mod arrangement_rig;
#[macro_use]
mod arrangement_gesture_rig;
use arrangement_gesture_rig::*;
use arrangement_rig::*;

#[test]
fn a_click_is_reported_on_release_with_the_modifiers_held_at_the_end_of_its_frame() {
    for bits in 0..16 {
        let modifiers = mods(bits);
        let mut harness = board();
        play! { harness;
            [press_with(500.0, 70.0, modifiers)] => [];
            [release(500.0, 70.0)] => [held(click(1), modifiers)];
            [press(900.0, 70.0)] => [];
            [Event::ModifiersChanged(modifiers), release(900.0, 70.0)]
                => [held(empty_click(Some(0), 680.0), modifiers)];
        }
    }
    let mut harness = board();
    harness.view.viewport.left = 1000.0;
    harness.view.viewport.scale = 0.5;
    play! { harness;
        [] => [];
        [press(900.0, 150.0), release(901.0, 150.0)] => [empty_click(Some(1), 2360.0)];
        [press(900.0, 325.0), release(900.0, 325.0)] => [empty_click(Some(3), 2360.0)];
        [press(900.0, 326.0), release(900.0, 326.0)] => [empty_click(None, 2360.0)];
        [press(900.0, 325.0), release(900.0, 327.0)] => [empty_click(Some(3), 2360.0)];
        [press(900.0, 326.0), release(900.0, 324.0)] => [empty_click(None, 2360.0)];
    }
}

#[test]
fn the_drag_threshold_is_four_pixels_of_travel_from_the_press() {
    let cases = [
        (3.99, 0.0, false),
        (2.0, 3.0, false),
        (4.0, 0.0, true),
        (0.0, -4.0, true),
        (3.0, 3.0, true),
    ];
    for (dx, dy, dragged) in cases {
        let (x, y) = (500.0 + dx, 70.0 + dy);
        let ticks = f64::from(500.0_f32 + dx) - 500.0;
        let mut harness = board();
        harness.frame(&[press(500.0, 70.0)]);
        let moving = harness.frame(&[moved(x, y)]).actions;
        let ending = harness.frame(&[release(x, y)]).actions;
        let wanted = match dragged {
            true => (vec![dr(1, Begin, ticks, 0)], vec![dr(1, End, ticks, 0)]),
            false => (vec![], vec![click(1)]),
        };
        assert_eq!((moving, ending), wanted, "{dx} {dy}");
    }
}

#[test]
fn a_clip_drag_reports_begin_updates_and_end_with_exact_deltas_at_every_scale() {
    let table = [
        (0.1, 1000, 4000, [100.0, 200.0, 250.0]),
        (1.0, 100, 400, [10.0, 20.0, 25.0]),
        (4.0, 25, 100, [2.5, 5.0, 6.25]),
    ];
    for (scale, start, end, d) in table {
        let mut harness = board();
        harness.view.viewport.scale = scale;
        harness.view.clips = vec![clip(1, 0, start, end), clip(2, 1, start, end)];
        play! { harness;
            [] => [];
            [press(450.0, 70.0)] => []; [moved(452.0, 70.0)] => [];
            [moved(460.0, 70.0)] => [dr(1, Begin, d[0], 0)];
            [moved(470.0, 90.0)] => [dr(1, Update, d[1], 0)]; [moved(470.0, 90.0)] => [];
            [moved(470.0, 130.0)] => [dr(1, Update, d[1], 1)];
            [release(475.0, 130.0)] => [dr(1, End, d[2], 1)]; [moved(500.0, 130.0)] => [];
        }
    }
}

#[test]
fn vertical_moves_count_rows_and_stop_at_the_first_and_last_row() {
    let mut harness = board();
    play! { harness;
        [press(500.0, 150.0)] => []; [moved(500.0, 40.0)] => [dr(2, Begin, 0.0, -1)];
        [moved(500.0, 1000.0)] => [dr(2, Update, 0.0, 2)];
        [moved(500.0, 20.0)] => [dr(2, Update, 0.0, -1)];
        [release(500.0, 20.0)] => [dr(2, End, 0.0, -1)];
    }
    let mut harness = Harness::new(view(4, vec![clip(1, 0, 100, 500), clip(2, 3, 100, 500)]));
    play! { harness;
        [press(500.0, 270.0)] => []; [moved(510.0, 3000.0)] => [dr(2, Begin, 10.0, 0)];
        [moved(510.0, -3000.0)] => [dr(2, Update, 10.0, -3)];
    }
}

#[test]
fn modifiers_and_their_changes_are_passed_through_and_shift_refines_nothing() {
    let (off, both) = (plain(), mods(3));
    let with = |phase, modifiers| held(dr(1, phase, 20.0, 0), modifiers);
    let mut harness = board();
    play! { harness;
        [press_with(500.0, 70.0, both)] => [];
        [moved(520.0, 70.0)] => [with(Begin, both)];
        [Event::ModifiersChanged(off)] => [with(Update, off)];
        [Event::ModifiersChanged(off)] => [];
        [Event::ModifiersChanged(both)] => [with(Update, both)];
        [release(520.0, 70.0)] => [with(End, both)];
    }
}

#[test]
fn drags_return_to_the_origin_ignore_bad_pointers_and_fit_in_one_frame() {
    let mut harness = board();
    play! { harness;
        [press(500.0, 70.0)] => []; [moved(520.0, 70.0)] => [dr(1, Begin, 20.0, 0)];
        [moved(500.0, 70.0)] => [dr(1, Update, 0.0, 0)]; [moved(500.0, 72.0)] => [];
        [moved(540.0, 70.0)] => [dr(1, Update, 40.0, 0)];
        [moved(f32::NAN, 70.0)] => []; [moved(500.0, f32::INFINITY)] => [];
        [release(f32::NAN, f32::NAN)] => [dr(1, End, 40.0, 0)];
        [press(500.0, 70.0), moved(530.0, 70.0), release(530.0, 70.0)]
            => [dr(1, Begin, 30.0, 0), dr(1, End, 30.0, 0)];
        [press(500.0, 70.0), moved(503.0, 70.0), release(503.0, 70.0)] => [click(1)];
        [press(500.0, 70.0), moved(f32::NAN, 70.0)] => []; [release(500.0, 70.0)] => [click(1)];
    }
}

#[test]
fn a_gesture_that_began_ends_as_one_when_released_back_at_its_press() {
    let mut harness = board();
    play! { harness;
        [press(500.0, 70.0), moved(530.0, 70.0)] => [dr(1, Begin, 30.0, 0)];
        [release(502.0, 70.0)] => [dr(1, End, 2.0, 0)];
        [press(322.0, 70.0), moved(340.0, 70.0)] => [tr(1, START, Begin, 120.0)];
        [release(323.0, 70.0)] => [tr(1, START, End, 103.0)];
        [press(900.0, 70.0), moved(940.0, 70.0)] => [];
        [release(901.0, 70.0)] => [marquee(680.0, 681.0, 0, 0)];
    }
}

#[test]
fn trimming_either_edge_reports_the_pointer_tick_and_a_click_on_an_edge_does_nothing() {
    let mut harness = board();
    play! { harness;
        [press(322.0, 70.0)] => []; [moved(340.0, 70.0)] => [tr(1, START, Begin, 120.0)];
        [moved(350.0, 80.0)] => [tr(1, START, Update, 130.0)];
        [release(350.0, 80.0)] => [tr(1, START, End, 130.0)];
        [press(718.0, 70.0)] => []; [moved(700.0, 70.0)] => [tr(1, FINISH, Begin, 480.0)];
        [moved(1000.0, 70.0)] => [tr(1, FINISH, Update, 780.0)];
        [moved(100.0, 70.0)] => [tr(1, FINISH, Update, 0.0)];
        [release(100.0, 70.0)] => [tr(1, FINISH, End, 0.0)];
        [press(322.0, 70.0)] => []; [moved(325.0, 70.0), release(325.0, 70.0)] => [];
        [press(718.0, 70.0), release(718.0, 70.0)] => [];
    }
    let shift = mods(1);
    let with = |phase, tick| held(tr(1, START, phase, tick), shift);
    harness.view.viewport.left = 100.0;
    harness.view.viewport.scale = 0.5;
    play! { harness;
        [] => [];
        [press_with(222.0, 70.0, shift)] => []; [moved(240.0, 70.0)] => [with(Begin, 140.0)];
        [moved(300.0, 70.0)] => [with(Update, 260.0)];
        [release(300.0, 70.0)] => [with(End, 260.0)];
    }
}

fn on_edge(width: i64, left: f64, offset: f32) -> bool {
    let mut data = view(1, vec![clip(1, 0, 100, 100 + width)]);
    data.viewport.left = left;
    let mut harness = Harness::new(data);
    harness.frame(&[moved(320.0 - left as f32 + offset, 70.0)]);
    harness.ui.cursor() == Resize
}

#[test]
fn edge_handles_are_six_pixels_of_the_whole_clip_shrink_to_keep_a_gap_and_vanish_below_twelve() {
    let table: [(i64, &[(f32, bool)]); 5] = [
        (100, &[(5.9, true), (6.0, false), (94.0, true)]),
        (14, &[(5.9, true), (6.0, false), (7.9, false), (8.0, true)]),
        (13, &[(4.9, true), (5.0, false), (7.9, false), (8.0, true)]),
        (12, &[(4.9, true), (5.0, false), (6.9, false), (7.0, true)]),
        (11, &[(0.0, false), (5.5, false), (10.9, false)]),
    ];
    for (width, probes) in table {
        for &(offset, wanted) in probes {
            assert_eq!(on_edge(width, 0.0, offset), wanted, "{width} {offset}");
        }
    }
    let scrolled = |offset| on_edge(208, 300.0, offset);
    assert_eq!([201.9, 202.0, 207.9].map(scrolled), [false, true, true]);
    assert!(!on_edge(2000, 0.0, 945.0));
}

#[test]
fn a_drag_on_empty_space_reports_one_ordered_marquee_on_release() {
    let keep = mods(1);
    let (a, b) = ((900.0, 60.0), (740.0, 160.0));
    for (from, to) in [(a, b), (b, a)] {
        let mut harness = board();
        play! { harness;
            [press_with(from.0, from.1, keep)] => [];
            [moved(to.0, to.1)] => []; [moved(to.0, to.1)] => [];
            [release(to.0, to.1)] => [held(marquee(520.0, 680.0, 0, 1), keep)];
            [moved(500.0, 500.0)] => [];
        }
    }
    let mut harness = board();
    play! { harness;
        [press(900.0, 150.0)] => [];
        [release(1000.0, 5000.0)] => [marquee(680.0, 780.0, 1, 3)];
        [press(900.0, 150.0)] => [];
        [release(1000.0, -500.0)] => [marquee(680.0, 780.0, 0, 1)];
    }
    let mut harness = Harness::new(view(0, Vec::new()));
    play! { harness;
        [press(900.0, 70.0)] => [];
        [moved(700.0, 160.0)] => [];
        [release(700.0, 20.0)] => [];
        [press(900.0, 70.0), release(900.0, 70.0)] => [empty_click(None, 680.0)];
    }
}

#[test]
fn the_marquee_rectangle_is_drawn_inside_the_rows_while_the_drag_lasts() {
    let (fill, border) = (ACCENT_SELECTION.with_alpha(0.15), ACCENT_SELECTION);
    let rect = |(x, y, width, height)| Rect::new(x, y, width, height);
    let edges = [
        (700.0, 60.0, 200.0, 1.0),
        (700.0, 159.0, 200.0, 1.0),
        (700.0, 60.0, 1.0, 100.0),
        (899.0, 60.0, 1.0, 100.0),
    ];
    let (mut harness, inside) = (board(), rect((700.0, 60.0, 200.0, 100.0)));
    for (y0, y1) in [(60.0, 160.0), (160.0, 60.0)] {
        harness.draw(&[press(900.0, y0)]);
        let (_, scene) = harness.draw(&[moved(700.0, y1)]);
        assert_eq!(rects(&scene, fill), [inside], "{y0}");
        assert_eq!(rects(&scene, border), edges.map(rect), "{y0}");
        let (output, scene) = harness.draw(&[release(700.0, y1)]);
        assert_eq!(output.actions.len(), 1);
        assert!(rects(&scene, fill).is_empty() && rects(&scene, border).is_empty());
    }
    harness.draw(&[press(900.0, 60.0)]);
    let (_, scene) = harness.draw(&[moved(2000.0, 800.0)]);
    assert_eq!(rects(&scene, fill), [rect((900.0, 60.0, 368.0, 648.0))]);
    let cut = [(900.0, 60.0, 368.0, 1.0), (900.0, 60.0, 1.0, 648.0)];
    assert_eq!(rects(&scene, border), cut.map(rect));
    harness.draw(&[release(2000.0, 800.0)]);
    for x in [500.0, 322.0] {
        harness.draw(&[press(x, 70.0)]);
        let (_, scene) = harness.draw(&[moved(x + 30.0, 160.0)]);
        assert!(rects(&scene, fill).is_empty() && rects(&scene, border).is_empty());
        harness.draw(&[release(x + 30.0, 160.0)]);
    }
    harness.draw(&[press(900.0, 60.0)]);
    assert!(rects(&harness.draw(&[moved(902.0, 60.0)]).1, fill).is_empty());
}

#[test]
fn a_scroll_during_a_marquee_keeps_its_corner_on_the_content() {
    let fill = ACCENT_SELECTION.with_alpha(0.15);
    let mut harness = Harness::new(view(12, vec![clip(1, 0, 100, 500)]));
    harness.draw(&[press(900.0, 60.0), moved(700.0, 160.0)]);
    let (_, scene) = harness.draw(&[wheel(700.0, 160.0, 0.0, -1.0, plain())]);
    assert_eq!(rects(&scene, fill), [Rect::new(700.0, 38.0, 200.0, 122.0)]);
    harness.view.viewport.left = 100.0;
    let (_, scene) = harness.draw(&[]);
    assert_eq!(rects(&scene, fill), [Rect::new(700.0, 38.0, 100.0, 122.0)]);
    play! { harness; [release(700.0, 160.0)] => [marquee(580.0, 680.0, 0, 2)]; }
}

#[test]
fn focus_loss_capture_loss_and_a_second_press_each_cancel_once_and_never_end() {
    let mut harness = dragging();
    play! { harness; [Event::Focus(false)] => [dr(1, Cancel, 30.0, 0)]; }
    settled(harness);
    let mut harness = dragging();
    harness.ui.capture_lost();
    play! { harness; [] => [dr(1, Cancel, 30.0, 0)]; }
    settled(harness);
    let mut harness = dragging();
    play! { harness; [press(600.0, 70.0)] => [dr(1, Cancel, 30.0, 0)]; }
    settled(harness);
    let mut harness = dragging();
    play! { harness; [moved(540.0, 70.0), Event::Focus(false)] => [dr(1, Cancel, 30.0, 0)]; }
    settled(harness);
}

#[test]
fn a_clip_that_leaves_the_view_cancels_the_drag_once_and_is_never_pressed() {
    let edits: [fn(&mut Harness); 3] = [
        |harness| drop(harness.view.clips.remove(0)),
        |harness| harness.view.tracks.clear(),
        |harness| harness.view.clips[0].end = harness.view.clips[0].start,
    ];
    for edit in edits {
        let mut harness = dragging();
        edit(&mut harness);
        play! { harness;
            [] => [dr(1, Cancel, 30.0, 0)];
            [moved(560.0, 90.0), release(560.0, 90.0)] => [];
        }
    }
    let mut harness = dragging();
    harness.view.clips.remove(0);
    play! { harness; [release(530.0, 70.0)] => [dr(1, Cancel, 30.0, 0)]; }
    let mut harness = board();
    harness.view.clips.remove(0);
    play! { harness; [press(500.0, 70.0), moved(530.0, 70.0)] => []; }
    let mut harness = board();
    harness.view.clips.remove(0);
    play! { harness; [press(500.0, 70.0), release(500.0, 70.0)] => []; }
    let mut harness = dragging();
    harness
        .ui
        .begin_frame(1280, 720, 100.0, &[release(530.0, 70.0)]);
    harness.ui.end_frame();
    play! { harness; [] => [dr(1, Cancel, 30.0, 0)]; [] => []; }
}

#[test]
fn presses_that_never_began_and_cancelled_marquees_report_nothing() {
    let mut harness = board();
    play! { harness;
        [press(322.0, 70.0)] => []; [Event::Focus(false)] => []; [release(322.0, 70.0)] => [];
        [press(500.0, 70.0), Event::Focus(false), release(500.0, 70.0)] => [];
        [press(500.0, 70.0), moved(530.0, 70.0), Event::Focus(false)] => [];
        [press(900.0, 60.0)] => []; [moved(740.0, 160.0)] => [];
        [Event::Focus(false)] => []; [release(740.0, 160.0)] => [];
    }
    assert!(rects(&harness.draw(&[]).1, ACCENT_SELECTION.with_alpha(0.15)).is_empty());
}

#[test]
fn a_secondary_press_reports_a_context_menu_at_the_press_and_starts_no_gesture() {
    let menu = |target, x, y| A::ContextMenu {
        target,
        at: at(x, y),
    };
    let empty = |track| ContextTarget::Empty { track, tick: 680.0 };
    let cases = [
        (500.0, 70.0, ContextTarget::Clip(1)),
        (322.0, 70.0, ContextTarget::Clip(1)),
        (900.0, 70.0, empty(Some(0))),
        (900.0, 500.0, empty(None)),
    ];
    for (x, y, target) in cases {
        let mut harness = board();
        play! { harness;
            [secondary(x, y), moved(x + 30.0, y)] => [menu(target, x, y)];
        }
    }
    let mut harness = board();
    play! { harness;
        [secondary(900.0, 70.0), secondary(500.0, 70.0), secondary(f32::NAN, 1.0)]
            => [menu(ContextTarget::Clip(1), 500.0, 70.0)];
        [press(500.0, 70.0)] => [];
        [secondary(900.0, 70.0)] => [dr(1, Begin, 400.0, 0)];
    }
}

#[test]
fn the_cursor_follows_the_part_under_the_pointer_and_the_gesture_in_progress() {
    let hovered = [
        (322.0, 70.0, Resize),
        (718.0, 70.0, Resize),
        (500.0, 70.0, Grab),
        (900.0, 70.0, Normal),
    ];
    let mut harness = board();
    for (x, y, icon) in hovered {
        harness.frame(&[moved(x, y)]);
        assert_eq!(harness.ui.cursor(), icon, "{x} {y}");
    }
    for (x, icon) in [(500.0, Grabbing), (322.0, Resize), (900.0, Normal)] {
        for event in [press(x, 70.0), moved(1000.0, 400.0)] {
            harness.frame(&[event]);
            assert_eq!(harness.ui.cursor(), icon, "{x}");
        }
        harness.frame(&[release(1000.0, 400.0)]);
        assert_eq!(harness.ui.cursor(), Normal, "{x}");
    }
    harness.frame(&[middle_press(500.0, 70.0), moved(500.0, 60.0)]);
    assert_eq!(harness.ui.cursor(), Grabbing);
    harness.frame(&[middle_release(500.0, 60.0)]);
    for now in [1000.0, 1001.0] {
        let ui = &mut harness.ui;
        ui.begin_frame(1280, 720, now, &[moved(500.0, 70.0)]);
        ui.arrangement(harness.area, &harness.view, &mut harness.state);
        ui.begin_overlay();
        ui.interact(WidgetId::new("menu"), Rect::new(400.0, 50.0, 200.0, 100.0));
        ui.end_overlay();
        ui.end_frame();
    }
    assert_eq!(harness.ui.cursor(), Normal);
}

#[test]
fn the_topmost_clip_wins_and_its_body_hides_the_edge_handles_beneath() {
    let (lower, upper) = (clip(1, 0, 0, 400), clip(2, 0, 200, 600));
    let mut harness = Harness::new(view(2, vec![lower.clone(), upper.clone()]));
    for (x, wanted) in [(300.0, 1), (500.0, 2), (700.0, 2), (616.0, 2)] {
        play! { harness; [press(x, 70.0), release(x, 70.0)] => [click(wanted)]; }
    }
    harness.view.clips = vec![upper, lower];
    play! { harness; [] => []; }
    for (x, wanted) in [(500.0, 1), (700.0, 2)] {
        play! { harness; [press(x, 70.0), release(x, 70.0)] => [click(wanted)]; }
    }
    play! { harness;
        [press(616.0, 70.0)] => [];
        [moved(640.0, 70.0)] => [tr(1, FINISH, Begin, 420.0)];
    }
}

#[test]
fn a_clip_hidden_under_the_loop_bar_or_the_headers_cannot_be_pressed_there() {
    let mut harness = Harness::new(view(12, vec![clip(1, 0, 100, 500)]));
    play! { harness;
        [wheel(900.0, 400.0, 0.0, -0.75, plain())] => [A::ScrollRows { top_px: 30.0 }];
        [press(500.0, 37.5)] => [];
        [moved(540.0, 37.5), release(540.0, 37.5)] => [
            A::Loop { grab: LoopGrab::New, phase: Begin, from_tick: 280.0, to_tick: 320.0, modifiers: PLAIN },
            A::Loop { grab: LoopGrab::New, phase: End, from_tick: 280.0, to_tick: 320.0, modifiers: PLAIN }
        ];
        [press(500.0, 38.0), release(500.0, 38.0)] => [click(1)];
    }
    harness.view.viewport.left = 150.0;
    play! { harness;
        [] => [];
        [press(219.5, 70.0)] => [];
        [moved(260.0, 70.0), release(260.0, 70.0)] => [];
        [press(220.0, 70.0), release(220.0, 70.0)] => [click(1)];
    }
}

#[test]
fn the_wheel_and_the_middle_button_still_work_over_clips_and_regions_follow_the_scroll() {
    let clips = vec![clip(1, 0, 100, 500), clip(2, 1, 100, 500)];
    let mut harness = Harness::new(view(12, clips));
    play! { harness;
        [middle_press(500.0, 70.0), moved(500.0, 50.0)] => [A::ScrollRows { top_px: 20.0 }];
        [middle_release(500.0, 50.0)] => [];
        [wheel(500.0, 70.0, 0.0, 1.0, plain())] => [A::ScrollRows { top_px: 0.0 }];
        [wheel(500.0, 70.0, 0.0, -1.0, plain())] => [A::ScrollRows { top_px: 40.0 }];
        [press(500.0, 100.0), release(500.0, 100.0)] => [click(2)];
    }
}

#[test]
fn clicks_find_their_clip_and_row_in_every_window_and_scale() {
    for (width, height) in WINDOWS {
        for scale in SCALES {
            let mut harness = Harness::sized(view(3, spread_clips(3)), width, height, scale);
            let output = harness.frame(&[]);
            let rows = output.layout.rows;
            for (id, rect) in output.clips {
                let at = rect.intersect(rows).center();
                let found = harness.frame(&[press(at.x, at.y), release(at.x, at.y)]);
                assert_eq!(found.actions, [click(id)], "{width}x{height} {scale}");
            }
            let (x, y) = (rows.x + 20.0, rows.y + 36.0);
            let found = harness.frame(&[press(x, y), release(x, y)]);
            let wanted = [empty_click(Some(0), 20.0)];
            assert_eq!(found.actions, wanted, "{width}x{height} {scale}");
        }
    }
}
