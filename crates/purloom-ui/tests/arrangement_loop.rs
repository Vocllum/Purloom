use purloom_gfx::{Rect, Scene};
use purloom_ui::theme::{LOOP_EDGE, LOOP_EDGE_OFF, LOOP_FILL, LOOP_FILL_OFF};
use purloom_ui::views::ArrangementAction as A;
use purloom_ui::views::ContextTarget;
use purloom_ui::views::DragPhase as D;
use purloom_ui::views::LoopGrab as G;
use purloom_ui::{CursorIcon, Event};

mod arrangement_rig;
#[macro_use]
mod arrangement_header_rig;
use arrangement_header_rig::*;
use arrangement_rig::*;

type Case = ((i64, i64), f64, &'static [(f32, G)]);

#[rustfmt::skip]
#[test]
fn a_click_on_the_ruler_sets_the_play_start_at_the_tick_under_the_pointer() {
    let table = [(1.0, 0.0, 520.0, 300.0), (0.1, 0.0, 520.0, 3000.0), (4.0, 0.0, 520.0, 75.0), (4.0, 1000.25, 520.5, 1075.375), (0.1, 123.4, 232.0, 243.4)];
    for (scale, left, x, tick) in table {
        let mut harness = ruled(scale, left);
        assert!(harness.frame(&[press(x, RULER)]).actions.is_empty());
        let found = play_start(&harness.frame(&[release(x, RULER)]).actions);
        assert!(near(found, tick), "{scale} {left} {x}: {found}");
    }
}

#[rustfmt::skip]
#[test]
fn a_ruler_press_pans_and_zooms_only_after_four_pixels_and_then_with_the_whole_travel() {
    let mut harness = ruled(1.0, 1000.0);
    play! { harness;
        [press(500.0, RULER)] => [];
        [moved(502.0, RULER)] => [];
        [moved(503.0, RULER)] => [];
        [moved(505.0, RULER)] => [A::ScrollTimeline { left_ticks: 995.0 }];
        [moved(505.0, RULER)] => [];
        [moved(509.0, RULER)] => [A::ScrollTimeline { left_ticks: 996.0 }];
        [release(509.0, RULER)] => [];
        [press(500.0, RULER)] => [];
        [moved(504.0, RULER)] => [A::ScrollTimeline { left_ticks: 996.0 }];
        [release(504.0, RULER)] => [];
        [press(500.0, RULER), moved(503.0, RULER + 2.0)] => [];
    }
    let found = harness.frame(&[moved(500.0, RULER + 4.0)]).actions;
    let [A::Zoom { anchor_px, factor }] = found[..] else { panic!("{found:?}") };
    assert!(anchor_px == 280.0 && near(factor, (-0.04_f64).exp()), "{found:?}");
    play! { harness; [release(500.0, RULER + 4.0)] => []; }
    let found = harness.frame(&[press(500.0, RULER), moved(503.99, RULER), release(503.99, RULER)]);
    let tick = play_start(&found.actions);
    assert!(near(tick, 1000.0 + f64::from(503.99_f32) - 220.0), "{tick}");
}

#[rustfmt::skip]
#[test]
fn the_middle_button_pans_the_ruler_at_once_and_losing_the_capture_ends_a_ruler_press_quietly() {
    let mut harness = ruled(1.0, 1000.0);
    play! { harness;
        [middle_press(500.0, RULER), moved(498.0, RULER)] => [A::ScrollTimeline { left_ticks: 1002.0 }];
        [middle_release(498.0, RULER)] => [];
        [press(500.0, RULER), moved(520.0, RULER)] => [A::ScrollTimeline { left_ticks: 980.0 }];
    }
    harness.ui.capture_lost();
    play! { harness; [] => []; [release(520.0, RULER)] => []; [press(500.0, RULER)] => []; }
    harness.ui.capture_lost();
    play! { harness; [] => []; [release(500.0, RULER)] => []; }
}

#[rustfmt::skip]
#[test]
fn dragging_on_the_empty_strip_makes_a_new_loop_through_begin_update_end() {
    let mut harness = looped(None, 1.0);
    let shifted = |phase| A::Loop { grab: G::New, phase, from_tick: 80.0, to_tick: 160.0, modifiers: SHIFT };
    play! { harness;
        [press(300.0, BAR)] => [];
        [moved(302.0, BAR)] => [];
        [moved(340.0, BAR)] => [lp(G::New, D::Begin, 80.0, 120.0)];
        [moved(340.0, BAR)] => [];
        [moved(380.0, BAR)] => [lp(G::New, D::Update, 80.0, 160.0)];
        [Event::ModifiersChanged(SHIFT)] => [shifted(D::Update)];
        [release(380.0, BAR)] => [shifted(D::End)];
        [press(300.0, BAR), moved(304.0, BAR), release(250.0, BAR)] => [lp(G::New, D::Begin, 80.0, 30.0), lp(G::New, D::End, 80.0, 30.0)];
    }
}

#[rustfmt::skip]
#[test]
fn a_loop_press_below_four_pixels_reports_nothing_and_a_cancel_reports_the_last_value() {
    let mut harness = looped(None, 1.0);
    play! { harness;
        [press(300.0, BAR), moved(303.0, BAR), release(303.0, BAR)] => [];
        [press(300.0, BAR + 4.0)] => [];
        [moved(300.0, BAR)] => [lp(G::New, D::Begin, 80.0, 80.0)];
        [release(300.0, BAR)] => [lp(G::New, D::End, 80.0, 80.0)];
        [press(300.0, BAR)] => [];
        [moved(304.0, BAR)] => [lp(G::New, D::Begin, 80.0, 84.0)];
        [Event::Focus(false)] => [lp(G::New, D::Cancel, 80.0, 84.0)];
        [release(304.0, BAR)] => [];
        [press(300.0, BAR)] => [];
        [Event::Focus(false)] => [];
        [press(300.0, BAR), moved(340.0, BAR)] => [lp(G::New, D::Begin, 80.0, 120.0)];
    }
    harness.ui.capture_lost();
    play! { harness; [] => [lp(G::New, D::Cancel, 80.0, 120.0)]; [moved(400.0, BAR), release(400.0, BAR)] => []; }
}

#[rustfmt::skip]
#[test]
fn a_loop_press_picks_the_new_start_move_or_end_grab_from_the_handles() {
    let cases: [Case; 6] = [
        ((100, 500), 1.0, &[(319.0, G::New), (320.0, G::Start), (325.5, G::Start), (326.0, G::Move), (713.5, G::Move), (714.0, G::End), (719.5, G::End), (720.0, G::New)]),
        ((500, 100), 1.0, &[(319.0, G::New), (320.0, G::Start), (500.0, G::Move), (719.5, G::End)]),
        ((100, 112), 1.0, &[(324.5, G::Start), (325.0, G::Move), (326.5, G::Move), (327.0, G::End), (331.5, G::End), (332.0, G::New)]),
        ((100, 111), 1.0, &[(320.0, G::Move), (325.5, G::Move), (330.5, G::Move), (331.0, G::New)]),
        ((1000, 1120), 0.1, &[(324.5, G::Start), (325.0, G::Move), (327.0, G::End)]),
        ((1000, 1119), 0.1, &[(320.0, G::Move), (325.0, G::Move), (331.5, G::Move), (332.0, G::New)]),
    ];
    for (range, scale, grabs) in cases {
        for &(x, grab) in grabs {
            let mut harness = looped(Some(range), scale);
            harness.frame(&[press(x, BAR)]);
            let found = harness.frame(&[moved(x + 40.0, BAR)]).actions;
            let (found, phase, from, to) = the_loop(&found);
            let (wanted_from, wanted_to) = (f64::from(x - 220.0) / scale, f64::from(x - 180.0) / scale);
            assert!(found == grab && phase == D::Begin, "{range:?} {x}: {found:?}");
            assert!(near(from, wanted_from) && near(to, wanted_to), "{range:?} {x}: {from} {to}");
        }
    }
    let mut harness = looped(Some((100, 100)), 1.0);
    harness.frame(&[press(320.0, BAR)]);
    assert_eq!(harness.frame(&[moved(360.0, BAR)]).actions, [lp(G::New, D::Begin, 100.0, 140.0)]);
}

#[rustfmt::skip]
#[test]
fn a_loop_move_and_both_handles_report_the_press_and_the_current_tick() {
    let mut harness = looped(Some((100, 500)), 1.0);
    play! { harness;
        [press(500.0, BAR), moved(540.0, BAR)] => [lp(G::Move, D::Begin, 280.0, 320.0)];
        [moved(200.0, BAR)] => [lp(G::Move, D::Update, 280.0, 0.0)];
        [release(560.0, BAR)] => [lp(G::Move, D::End, 280.0, 340.0)];
        [press(322.0, BAR), moved(330.0, BAR)] => [lp(G::Start, D::Begin, 102.0, 110.0)];
        [release(330.0, BAR)] => [lp(G::Start, D::End, 102.0, 110.0)];
        [press(718.0, BAR), moved(700.0, BAR)] => [lp(G::End, D::Begin, 498.0, 480.0)];
        [Event::Focus(false)] => [lp(G::End, D::Cancel, 498.0, 480.0)];
    }
}

#[rustfmt::skip]
#[test]
fn the_loop_bar_cursor_follows_the_handles_the_body_and_the_drag() {
    let mut harness = looped(Some((100, 500)), 1.0);
    let hover = [(300.0, CursorIcon::Default), (321.0, CursorIcon::ResizeHorizontal), (500.0, CursorIcon::Grab), (718.0, CursorIcon::ResizeHorizontal), (730.0, CursorIcon::Default)];
    for (x, icon) in hover {
        harness.frame(&[moved(x, BAR)]);
        assert_eq!(harness.ui.cursor(), icon, "{x}");
    }
    let held = [(500.0, CursorIcon::Grabbing), (321.0, CursorIcon::ResizeHorizontal), (300.0, CursorIcon::Default)];
    for (x, icon) in held {
        harness.frame(&[moved(x, BAR)]);
        harness.frame(&[press(x, BAR), moved(x + 50.0, BAR)]);
        assert_eq!(harness.ui.cursor(), icon, "{x}");
        harness.frame(&[release(x + 50.0, BAR), moved(900.0, 300.0)]);
        assert_eq!(harness.ui.cursor(), CursorIcon::Default, "{x}");
    }
}

#[rustfmt::skip]
#[test]
fn the_loop_preview_is_drawn_like_the_loop_with_a_stronger_edge_and_never_from_the_pointer() {
    let mut data = view(0, Vec::new());
    data.loop_preview = Some((300, 200));
    let mut harness = Harness::new(data);
    let fill = [Rect::new(420.0, 28.0, 100.0, 10.0)];
    let edges = [Rect::new(420.0, 28.0, 2.0, 10.0), Rect::new(518.0, 28.0, 2.0, 10.0)];
    let strip = |scene: &Scene, color| rects(scene, color).into_iter().filter(|rect| rect.y == 28.0).collect::<Vec<_>>();
    let (_, scene) = harness.draw(&[]);
    assert_eq!((strip(&scene, LOOP_FILL), strip(&scene, LOOP_EDGE)), (fill.to_vec(), edges.to_vec()));
    harness.view.loop_enabled = false;
    let (_, scene) = harness.draw(&[]);
    assert_eq!((strip(&scene, LOOP_FILL_OFF), strip(&scene, LOOP_EDGE_OFF)), (fill.to_vec(), edges.to_vec()));
    harness.view.loop_enabled = true;
    harness.view.loop_range = Some((100, 500));
    let (_, scene) = harness.draw(&[]);
    let (start, end) = (Rect::new(320.0, 28.0, 1.0, 10.0), Rect::new(719.0, 28.0, 1.0, 10.0));
    assert_eq!(strip(&scene, LOOP_EDGE), [start, end, edges[0], edges[1]]);
    harness.view.loop_preview = None;
    harness.view.loop_range = None;
    harness.frame(&[press(300.0, BAR), moved(500.0, BAR)]);
    let (_, scene) = harness.draw(&[moved(520.0, BAR)]);
    assert!(strip(&scene, LOOP_FILL).is_empty() && strip(&scene, LOOP_EDGE).is_empty());
}

#[rustfmt::skip]
#[test]
fn the_loop_strip_over_the_vertical_bar_is_empty_strip_even_under_a_range() {
    for (x, grab) in [(1267.5, G::Move), (1268.0, G::New)] {
        let mut harness = looped(Some((100, 2000)), 1.0);
        harness.frame(&[press(x, BAR)]);
        let found = harness.frame(&[moved(x - 40.0, BAR)]).actions;
        let (found, phase, from, to) = the_loop(&found);
        assert!(found == grab && phase == D::Begin && near(from, f64::from(x - 220.0)) && near(to, f64::from(x - 260.0)), "{x}: {found:?} {from} {to}");
    }
}

#[rustfmt::skip]
#[test]
fn a_release_is_reported_where_it_happened_and_not_where_the_pointer_went_after_it() {
    let mut harness = looped(None, 1.0);
    play! { harness;
        [press(300.0, BAR), moved(340.0, BAR)] => [lp(G::New, D::Begin, 80.0, 120.0)];
        [release(380.0, BAR), moved(900.0, BAR)] => [lp(G::New, D::End, 80.0, 160.0)];
        [press(500.0, RULER)] => [];
        [release(503.0, RULER), moved(900.0, RULER)] => [A::SetPlayStart { tick: 283.0 }];
        [down(BACK)] => [];
        [up(BACK), go((6.0, 300.0))] => [click_track(0)];
    }
}

#[rustfmt::skip]
#[test]
fn a_press_that_passed_four_pixels_stays_a_drag_when_the_pointer_comes_back() {
    let mut harness = ruled(1.0, 1000.0);
    play! { harness;
        [press(500.0, RULER)] => [];
        [moved(505.0, RULER)] => [A::ScrollTimeline { left_ticks: 995.0 }];
        [moved(500.0, RULER)] => [A::ScrollTimeline { left_ticks: 1005.0 }];
        [release(500.0, RULER)] => [];
    }
    let mut harness = looped(None, 1.0);
    play! { harness;
        [press(300.0, BAR)] => [];
        [moved(304.0, BAR)] => [lp(G::New, D::Begin, 80.0, 84.0)];
        [moved(300.0, BAR)] => [lp(G::New, D::Update, 80.0, 80.0)];
        [release(300.0, BAR)] => [lp(G::New, D::End, 80.0, 80.0)];
        [down(BACK)] => [];
        [go((6.0, 61.0))] => [];
        [go(BACK)] => [];
        [up(BACK)] => [];
    }
}

#[rustfmt::skip]
#[test]
fn a_shifted_ruler_press_pans_with_the_scaled_travel_of_every_frame_since_the_press() {
    let mut harness = ruled(1.0, 1000.0);
    play! { harness; [press_with((500.0, RULER), SHIFT)] => []; [moved(502.0, RULER)] => []; }
    let found = harness.frame(&[moved(520.0, RULER)]).actions;
    let [A::ScrollTimeline { left_ticks }] = found[..] else { panic!("{found:?}") };
    assert!(near(left_ticks, 998.0), "{left_ticks}");
}

#[rustfmt::skip]
#[test]
fn a_press_on_another_region_cancels_a_loop_gesture_and_a_header_press_without_a_click() {
    let mut harness = headed(2);
    play! { harness;
        [press(300.0, BAR), moved(340.0, BAR)] => [lp(G::New, D::Begin, 80.0, 120.0)];
        [down(BACK)] => [lp(G::New, D::Cancel, 80.0, 120.0)];
        [press(500.0, RULER)] => [];
        [release(500.0, RULER)] => [A::SetPlayStart { tick: 280.0 }];
        [up(BACK)] => [];
    }
}

#[rustfmt::skip]
#[test]
fn a_loop_press_picks_the_grab_from_the_edges_as_they_are_drawn_on_whole_pixels() {
    let rounded_up = [(319.5, G::New), (319.7, G::New), (319.99, G::New), (320.0, G::Start), (325.9, G::Start), (326.0, G::Move), (713.9, G::Move), (714.0, G::End), (719.8, G::End), (719.99, G::End), (720.0, G::New)];
    let rounded_down = [(318.9, G::New), (319.0, G::Start), (324.9, G::Start), (325.0, G::Move), (712.9, G::Move), (713.0, G::End), (718.9, G::End), (719.0, G::New)];
    for (left, table) in [(0.4, &rounded_up[..]), (0.6, &rounded_down[..])] {
        for &(x, grab) in table {
            let mut harness = looped(Some((100, 500)), 1.0);
            harness.view.viewport.left = left;
            harness.frame(&[]);
            harness.frame(&[press(x, BAR)]);
            let found = harness.frame(&[moved(x + 40.0, BAR)]).actions;
            let (found, phase, ..) = the_loop(&found);
            assert!(found == grab && phase == D::Begin, "{left} {x}: {found:?}");
        }
    }
}

#[rustfmt::skip]
#[test]
fn a_frame_with_two_clicks_reports_each_gesture_at_its_own_positions() {
    let elsewhere = (900.0, 400.0);
    let empty = A::ClickEmpty { track: None, tick: 680.0, modifiers: PLAIN };
    let mut harness = ruled(1.0, 0.0);
    play! { harness;
        [down((300.0, RULER)), up((300.0, RULER)), down(elsewhere), up(elsewhere)] => [A::SetPlayStart { tick: 80.0 }, empty];
        [press(500.0, RULER)] => [];
        [up((503.0, RULER)), down(elsewhere), up(elsewhere)] => [A::SetPlayStart { tick: 283.0 }, empty];
    }
    let mut harness = looped(None, 1.0);
    play! { harness;
        [press(300.0, BAR), moved(340.0, BAR)] => [lp(G::New, D::Begin, 80.0, 120.0)];
        [moved(500.0, BAR), release(500.0, BAR), down(elsewhere), up(elsewhere)] => [empty, lp(G::New, D::End, 80.0, 280.0)];
    }
    let mut harness = headed(2);
    let menu = |spot: Spot, track: usize| A::ContextMenu { target: ContextTarget::Track(track), at: at(spot.0, spot.1) };
    let beyond = A::ContextMenu { target: ContextTarget::Empty { track: None, tick: 680.0 }, at: at(elsewhere.0, elsewhere.1) };
    play! { harness;
        [down(BACK), up(BACK), down(elsewhere), up(elsewhere)] => [click_track(0), empty];
        [down(row(BACK, 1))] => [];
        [up(row(BACK, 1)), down(elsewhere), up(elsewhere)] => [click_track(1), empty];
        [menu_down(NAME), menu_up(NAME), menu_down(elsewhere), menu_up(elsewhere)] => [menu(NAME, 0), beyond];
    }
}

#[rustfmt::skip]
#[test]
fn folded_clicks_of_one_region_take_their_positions_from_their_own_events() {
    let mut harness = ruled(1.0, 0.0);
    play! { harness;
        [down((300.0, RULER)), up((300.0, RULER)), down((400.0, RULER)), up((402.0, RULER))] => [A::SetPlayStart { tick: 182.0 }];
        [press(500.0, RULER)] => [];
        [up((502.0, RULER)), down((600.0, RULER))] => [A::SetPlayStart { tick: 282.0 }];
        [up((602.0, RULER))] => [A::SetPlayStart { tick: 382.0 }];
    }
    let mut harness = looped(None, 1.0);
    play! { harness;
        [press(300.0, BAR), moved(340.0, BAR)] => [lp(G::New, D::Begin, 80.0, 120.0)];
        [up((342.0, BAR)), down((500.0, BAR))] => [lp(G::New, D::End, 80.0, 122.0)];
        [moved(540.0, BAR)] => [lp(G::New, D::Begin, 280.0, 320.0)];
        [up((544.0, BAR)), down((400.0, BAR)), up((404.0, BAR))] => [lp(G::New, D::End, 280.0, 324.0), lp(G::New, D::Begin, 180.0, 184.0), lp(G::New, D::End, 180.0, 184.0)];
        [down((300.0, BAR)), up((300.0, BAR)), down((400.0, BAR)), up((404.0, BAR))] => [lp(G::New, D::Begin, 180.0, 184.0), lp(G::New, D::End, 180.0, 184.0)];
    }
    let mut harness = headed(3);
    play! { harness;
        [down(BACK), up(BACK), down(row(BACK, 2)), up(row(BACK, 2))] => [click_track(2)];
        [down(BACK)] => [];
        [up(BACK), down(row(BACK, 1))] => [click_track(0)];
        [up(row(BACK, 1)), down(row(BACK, 2)), up(row(BACK, 2))] => [click_track(1), click_track(2)];
    }
}

const BODY: Spot = (500.0, 70.0);

#[rustfmt::skip]
fn clipped() -> Harness {
    Harness::new(view(2, vec![clip(1, 0, 100, 500), clip(2, 1, 100, 500)]))
}

#[rustfmt::skip]
#[test]
fn a_clip_click_keeps_its_own_positions_when_a_click_on_another_region_follows_in_the_frame() {
    let (clicked, start, ruler) = (A::ClickClip { clip: 1, modifiers: PLAIN }, A::SetPlayStart { tick: 80.0 }, (300.0, RULER));
    let mut harness = clipped();
    play! { harness;
        [down(BODY), up(BODY), down(ruler), up(ruler)] => [start, clicked];
        [down(BODY)] => [];
        [up(BODY), down(ruler), up(ruler)] => [start, clicked];
    }
}

#[rustfmt::skip]
#[test]
fn folded_clicks_inside_the_rows_each_report_their_own_click() {
    let (clicked, below) = (|clip| A::ClickClip { clip, modifiers: PLAIN }, row(BODY, 1));
    let mut harness = clipped();
    play! { harness;
        [down(BODY), up(BODY), down(below), up(below)] => [clicked(1), clicked(2)];
        [down(BODY)] => [];
        [up(BODY), down(below), up(below)] => [clicked(1), clicked(2)];
    }
}

#[rustfmt::skip]
#[test]
fn a_clip_context_menu_keeps_its_position_when_a_menu_on_a_header_follows_in_the_frame() {
    let menu = |target, spot: Spot| A::ContextMenu { target, at: at(spot.0, spot.1) };
    let mut harness = clipped();
    play! { harness;
        [menu_down(BODY), menu_up(BODY), menu_down(NAME), menu_up(NAME)] => [menu(ContextTarget::Track(0), NAME), menu(ContextTarget::Clip(1), BODY)];
    }
}

#[rustfmt::skip]
#[test]
fn a_pointer_that_is_not_a_number_leaves_a_ruler_click_and_a_loop_gesture_at_their_last_position() {
    let mut harness = ruled(1.0, 0.0);
    play! { harness;
        [press(500.0, RULER), moved(503.0, RULER)] => [];
        [moved(f32::NAN, RULER)] => [];
        [release(f32::NAN, f32::NAN)] => [A::SetPlayStart { tick: 283.0 }];
    }
    let mut harness = looped(None, 1.0);
    play! { harness;
        [press(300.0, BAR), moved(340.0, BAR)] => [lp(G::New, D::Begin, 80.0, 120.0)];
        [moved(f32::NAN, BAR)] => [];
        [release(f32::NAN, f32::NAN)] => [lp(G::New, D::End, 80.0, 120.0)];
    }
}

#[rustfmt::skip]
#[test]
fn a_ruler_release_that_carries_travel_pans_with_it_and_is_no_click() {
    let mut harness = ruled(1.0, 1000.0);
    play! { harness;
        [press(500.0, RULER)] => [];
        [release(520.0, RULER)] => [A::ScrollTimeline { left_ticks: 980.0 }];
        [press(500.0, RULER)] => [];
        [moved(502.0, RULER)] => [];
        [release(505.0, RULER)] => [A::ScrollTimeline { left_ticks: 995.0 }];
        [press(500.0, RULER), release(520.0, RULER)] => [A::ScrollTimeline { left_ticks: 980.0 }];
        [press(500.0, RULER), moved(503.0, RULER), release(503.0, RULER)] => [A::SetPlayStart { tick: 1283.0 }];
    }
}

#[rustfmt::skip]
#[test]
fn the_wheel_still_scrolls_the_rows_over_the_loop_range_its_body_and_both_handles() {
    for x in [321.0, 500.0, 718.0, 719.9, 900.0] {
        let mut data = view(12, Vec::new());
        data.loop_range = Some((100, 500));
        let mut harness = Harness::new(data);
        play! { harness; [wheel(x, BAR, 0.0, -1.0, PLAIN)] => [A::ScrollRows { top_px: 40.0 }]; }
    }
}

#[rustfmt::skip]
#[test]
fn every_modifier_reaches_the_updates_and_the_end_of_a_loop_gesture() {
    let new = |phase, modifiers| A::Loop { grab: G::New, phase, from_tick: 80.0, to_tick: 120.0, modifiers };
    for held in KEYS {
        let mut harness = looped(None, 1.0);
        play! { harness;
            [press(300.0, BAR), moved(340.0, BAR)] => [new(D::Begin, PLAIN)];
            [Event::ModifiersChanged(held)] => [new(D::Update, held)];
            [release(340.0, BAR)] => [new(D::End, held)];
        }
    }
}

#[rustfmt::skip]
#[test]
fn ruler_loop_and_header_actions_hold_at_every_window_size_and_scale() {
    for (width, height) in WINDOWS {
        for scale in SCALES {
            let mut data = view(3, Vec::new());
            data.loop_range = Some((10, 60));
            let mut harness = Harness::sized(data, width, height, scale);
            let layout = harness.frame(&[]).layout;
            let (ruler, bar, left) = (layout.ruler.y + 4.0, layout.loop_bar.y + 5.0, layout.rows.x);
            let tick = |x: f32| f64::from(x) - f64::from(left);
            let grab = |x: f32, grab| lp(grab, D::Begin, tick(x), tick(x + 30.0));
            let (back_1, mute_1) = ((layout.headers.x + 6.0, layout.rows.y + 91.0), (layout.headers.right() - 72.0, layout.rows.y + 91.0));
            assert!(left + 90.0 < layout.rows.right(), "{width} {scale}");
            play! { harness;
                [press(left + 25.5, ruler)] => [];
                [release(left + 25.5, ruler)] => [A::SetPlayStart { tick: tick(left + 25.5) }];
                [press(left + 12.5, bar), moved(left + 42.5, bar)] => [grab(left + 12.5, G::Start)];
                [release(left + 42.5, bar)] => [lp(G::Start, D::End, tick(left + 12.5), tick(left + 42.5))];
                [press(left + 35.5, bar), moved(left + 65.5, bar)] => [grab(left + 35.5, G::Move)];
                [release(left + 65.5, bar)] => [lp(G::Move, D::End, tick(left + 35.5), tick(left + 65.5))];
                [press(left + 57.5, bar), moved(left + 87.5, bar)] => [grab(left + 57.5, G::End)];
                [release(left + 87.5, bar)] => [lp(G::End, D::End, tick(left + 57.5), tick(left + 87.5))];
                [press(left + 70.5, bar), moved(left + 40.5, bar)] => [lp(G::New, D::Begin, tick(left + 70.5), tick(left + 40.5))];
                [release(left + 40.5, bar)] => [lp(G::New, D::End, tick(left + 70.5), tick(left + 40.5))];
                [down(back_1), up(back_1)] => [click_track(1)];
                [down(mute_1), up(mute_1)] => [A::ToggleMute { track: 1 }];
            }
        }
    }
}
