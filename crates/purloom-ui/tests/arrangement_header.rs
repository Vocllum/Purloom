use purloom_ui::views::ArrangementAction::{self as A, ClickTrack};
use purloom_ui::views::ContextTarget;
use purloom_ui::views::ControlPhase as C;
use purloom_ui::views::DragPhase as D;
use purloom_ui::views::LoopGrab as G;
use purloom_ui::{Event, Modifiers};

mod arrangement_rig;
#[macro_use]
mod arrangement_header_rig;
use arrangement_header_rig::*;
use arrangement_rig::*;

#[rustfmt::skip]
#[test]
fn a_press_and_release_on_a_header_outside_its_controls_clicks_the_track() {
    let mut harness = headed(3);
    play! { harness;
        [down(BACK), up(BACK)] => [click_track(0)];
        [down(row(NAME, 1)), up(row(NAME, 1))] => [click_track(1)];
        [press_with(row(BACK, 2), SHIFT), release(6.0, 201.0)] => [ClickTrack { track: 2, modifiers: SHIFT }];
        [down(BACK)] => [];
        [go((6.0, 60.99))] => [];
        [up((6.0, 60.99))] => [click_track(0)];
        [down(BACK), go((6.0, 61.0)), up((6.0, 61.0))] => [];
        [down((6.0, 300.0)), up((6.0, 300.0))] => [];
        [down(BACK)] => [];
        [Event::Focus(false)] => [];
        [up(BACK)] => [];
        [down(row(BACK, 1))] => [];
    }
    harness.view.tracks.remove(1);
    play! { harness; [up(row(BACK, 1))] => []; }
    harness.view.tracks.swap(0, 1);
    play! { harness; [down(BACK), up(BACK)] => []; [down(BACK), up(BACK)] => [click_track(0)]; }
}

#[rustfmt::skip]
#[test]
fn a_double_click_on_the_name_asks_for_a_rename_and_one_elsewhere_does_not() {
    let mut harness = headed(2);
    let (name_1, back_1) = (row(NAME, 1), row(BACK, 1));
    at!(harness, 10.1; [down(NAME), up(NAME)] => [click_track(0)]);
    at!(harness, 10.2; [down(NAME)] => [A::RenameTrack { track: 0 }]);
    at!(harness, 10.3; [up(NAME)] => []);
    at!(harness, 10.4; [down(back_1), up(back_1)] => [click_track(1)]);
    at!(harness, 10.5; [down(back_1)] => []);
    at!(harness, 10.6; [up(back_1)] => [click_track(1)]);
    at!(harness, 12.0; [down(name_1), up(name_1)] => [click_track(1)]);
    at!(harness, 14.0; [down(name_1)] => []);
    at!(harness, 14.1; [up(name_1)] => [click_track(1)]);
    let spots = [(11.9, 57.0, false), (12.0, 57.0, true), (123.9, 57.0, true), (124.0, 57.0, false), (60.0, 44.9, false), (60.0, 45.0, true), (60.0, 68.9, true), (60.0, 69.0, false)];
    for (index, (x, y, named)) in spots.into_iter().enumerate() {
        let now = 20.0 + index as f64;
        frame_at(&mut harness, now, &[down((x, y)), up((x, y))]);
        let found = frame_at(&mut harness, now + 0.1, &[down((x, y))]);
        assert_eq!(found == [A::RenameTrack { track: 0 }], named, "{x} {y}: {found:?}");
        frame_at(&mut harness, now + 0.2, &[up((x, y))]);
    }
}

#[rustfmt::skip]
#[test]
fn the_mute_and_solo_toggles_report_their_clicks_and_swallow_the_press() {
    let mut harness = headed(2);
    play! { harness;
        [down(MUTE), up(MUTE)] => [A::ToggleMute { track: 0 }];
        [down(row(MUTE, 1)), up(row(MUTE, 1))] => [A::ToggleMute { track: 1 }];
        [down(SOLO), up(SOLO)] => [A::ToggleSolo { track: 0, modifiers: PLAIN }];
        [press_with(SOLO, SHIFT), up(SOLO)] => [A::ToggleSolo { track: 0, modifiers: SHIFT }];
        [down(MUTE)] => [];
        [go((148.0, 200.0)), up((148.0, 200.0))] => [];
        [down(MUTE)] => [];
        [Event::Focus(false)] => [];
        [up(MUTE)] => [];
        [down(SOLO), go(side(SOLO, 100.0)), up(side(SOLO, 100.0))] => [];
    }
}

#[rustfmt::skip]
#[test]
fn a_slider_drag_reports_begin_update_end_with_the_values_of_its_scale() {
    let mut harness = headed(2);
    let pan_1 = row(PAN, 1);
    play! { harness;
        [down(GAIN)] => [gain(0, 1.0, C::Begin)];
        [go(side(GAIN, 21.0))] => [gain(0, 2.0, C::Update)];
        [go(side(GAIN, 21.0))] => [];
        [go(side(GAIN, 42.0))] => [gain(0, 3.0, C::Update)];
        [go(side(GAIN, 500.0))] => [gain(0, 4.0, C::Update)];
        [go(side(GAIN, -500.0))] => [gain(0, 0.0, C::Update)];
        [up(side(GAIN, -500.0))] => [gain(0, 0.0, C::End)];
        [down(pan_1)] => [pan(1, 0.0, C::Begin)];
        [go(side(pan_1, 42.0))] => [pan(1, 1.0, C::Update)];
        [go(side(pan_1, -42.0))] => [pan(1, -1.0, C::Update)];
        [go(side(pan_1, -21.0)), up(side(pan_1, -21.0))] => [pan(1, -0.5, C::End)];
    }
    at!(harness, 100.0; [down(GAIN), up(GAIN)] => [gain(0, 0.0, C::Begin), gain(0, 0.0, C::End)]);
    at!(harness, 102.0; [down(GAIN), go(side(GAIN, 21.0)), up(side(GAIN, 21.0))] => [gain(0, 0.0, C::Begin), gain(0, 1.0, C::End)]);
}

#[rustfmt::skip]
#[test]
fn losing_focus_or_capture_cancels_a_slider_drag_with_its_last_value() {
    let mut harness = headed(2);
    play! { harness;
        [down(GAIN), go(side(GAIN, 21.0))] => [gain(0, 1.0, C::Begin), gain(0, 2.0, C::Update)];
        [Event::Focus(false)] => [gain(0, 2.0, C::Cancel)];
        [up(side(GAIN, 21.0))] => [];
        [down(PAN)] => [pan(0, 0.0, C::Begin)];
    }
    harness.ui.capture_lost();
    play! { harness;
        [] => [pan(0, 0.0, C::Cancel)];
        [down(PAN), Event::Focus(false)] => [pan(0, 0.0, C::Begin), pan(0, 0.0, C::Cancel)];
        [up(PAN)] => [];
        [down(PAN), go(side(PAN, 21.0))] => [pan(0, 0.0, C::Begin), pan(0, 0.5, C::Update)];
    }
}

#[rustfmt::skip]
#[test]
fn a_wheel_turn_and_a_double_click_reset_report_instant_values() {
    let mut harness = headed(2);
    let turn = |spot: Spot, lines: f32, keys: Modifiers| wheel(spot.0, spot.1, 0.0, lines, keys);
    let (far, held) = (side(GAIN, 30.0), side(GAIN, 21.0));
    play! { harness;
        [turn(GAIN, 1.0, PLAIN)] => [gain(0, 1.04, C::Instant)];
        [turn(PAN, -2.0, PLAIN)] => [pan(0, -0.04, C::Instant)];
        [turn(GAIN, 1.0, SHIFT)] => [gain(0, 1.044, C::Instant)];
    }
    harness.view.tracks[0].gain = 2.0;
    harness.view.tracks[0].pan = 0.5;
    at!(harness, 10.0; [down(GAIN)] => [gain(0, 2.0, C::Begin)]);
    at!(harness, 10.1; [up(GAIN)] => [gain(0, 2.0, C::End)]);
    at!(harness, 10.2; [down(GAIN)] => [gain(0, 1.0, C::Instant)]);
    at!(harness, 10.3; [go(far)] => []);
    at!(harness, 10.4; [up(far)] => []);
    at!(harness, 11.5; [down(PAN), up(PAN)] => [pan(0, 0.5, C::Begin), pan(0, 0.5, C::End)]);
    at!(harness, 11.6; [down(PAN)] => [pan(0, 0.0, C::Instant)]);
    at!(harness, 11.7; [up(PAN)] => []);
    at!(harness, 13.0; [down(GAIN), up(GAIN)] => [gain(0, 1.0, C::Begin), gain(0, 1.0, C::End)]);
    at!(harness, 13.1; [down(GAIN)] => []);
    at!(harness, 13.2; [up(GAIN)] => []);
    at!(harness, 15.0; [down(GAIN)] => [gain(0, 1.0, C::Begin)]);
    at!(harness, 15.1; [go(held), turn(held, 1.0, PLAIN)] => [gain(0, 2.04, C::Update)]);
    at!(harness, 15.2; [up(held)] => [gain(0, 2.04, C::End)]);
}

#[rustfmt::skip]
#[test]
fn a_track_that_vanishes_mid_drag_cancels_the_drag_once() {
    let mut harness = headed(2);
    let gain_1 = row(GAIN, 1);
    play! { harness; [down(gain_1), go(side(gain_1, 21.0))] => [gain(1, 1.0, C::Begin), gain(1, 2.0, C::Update)]; }
    harness.view.tracks.truncate(1);
    play! { harness; [] => [gain(1, 2.0, C::Cancel)]; [] => []; [up(side(gain_1, 21.0))] => []; }
    play! { harness; [down(PAN), go(side(PAN, 21.0))] => [pan(0, 0.0, C::Begin), pan(0, 0.5, C::Update)]; }
    harness.view.tracks.clear();
    play! { harness; [] => [pan(0, 0.5, C::Cancel)]; [] => []; }
}

#[rustfmt::skip]
#[test]
fn a_release_the_view_never_saw_cancels_the_gesture_at_the_next_draw() {
    let mut harness = headed(2);
    let far = side(GAIN, 21.0);
    at!(harness, 10.1; [press(300.0, BAR), moved(340.0, BAR)] => [lp(G::New, D::Begin, 80.0, 120.0)]);
    unseen(&mut harness, 10.2, &[release(340.0, BAR)]);
    at!(harness, 10.3; [] => [lp(G::New, D::Cancel, 80.0, 120.0)]);
    at!(harness, 10.4; [down(GAIN), go(far)] => [gain(0, 1.0, C::Begin), gain(0, 2.0, C::Update)]);
    unseen(&mut harness, 10.5, &[up(far)]);
    at!(harness, 10.6; [] => [gain(0, 2.0, C::Cancel)]);
    at!(harness, 10.7; [] => []);
}

#[rustfmt::skip]
#[test]
fn a_secondary_press_on_a_header_opens_the_track_menu_but_not_over_controls_or_beside_tracks() {
    let mut harness = headed(2);
    let menu = |spot: Spot, track: usize| A::ContextMenu { target: ContextTarget::Track(track), at: at(spot.0, spot.1) };
    play! { harness;
        [menu_down(BACK), menu_up(BACK)] => [menu(BACK, 0)];
        [menu_down(row(NAME, 1)), menu_up(row(NAME, 1))] => [menu(row(NAME, 1), 1)];
        [menu_down(MUTE), menu_up(MUTE)] => [];
        [menu_down(GAIN), menu_up(GAIN)] => [];
        [menu_down((6.0, 20.0)), menu_up((6.0, 20.0))] => [];
        [menu_down((6.0, 300.0)), menu_up((6.0, 300.0))] => [];
        [down(BACK), menu_down(BACK)] => [];
        [up(BACK)] => [click_track(0)];
    }
}

#[rustfmt::skip]
#[test]
fn clips_and_empty_rows_are_unaffected_and_a_header_under_the_ruler_cannot_be_pressed_through_it() {
    let mut harness = Harness::new(view(12, vec![clip(1, 0, 100, 500)]));
    play! { harness;
        [down((500.0, 57.0)), up((500.0, 57.0))] => [A::ClickClip { clip: 1, modifiers: PLAIN }];
        [down((500.0, 200.0)), up((500.0, 200.0))] => [A::ClickEmpty { track: Some(2), tick: 280.0, modifiers: PLAIN }];
        [wheel(900.0, 400.0, 0.0, -0.75, PLAIN)] => [A::ScrollRows { top_px: 30.0 }];
        [wheel(6.0, 300.0, 0.0, 0.75, PLAIN)] => [A::ScrollRows { top_px: 0.0 }];
        [wheel(900.0, 400.0, 0.0, -0.75, PLAIN)] => [A::ScrollRows { top_px: 30.0 }];
        [down((148.0, 20.0)), up((148.0, 20.0))] => [];
        [down((6.0, 37.5)), up((6.0, 37.5))] => [];
        [down((148.0, 38.5)), up((148.0, 38.5))] => [A::ToggleMute { track: 0 }];
        [down((6.0, 38.5)), up((6.0, 38.5))] => [click_track(0)];
    }
}

#[rustfmt::skip]
#[test]
fn a_control_drag_follows_its_track_when_rows_move_above_it() {
    let mut harness = headed(2);
    let gain_1 = row(GAIN, 1);
    play! { harness; [down(gain_1), go(side(gain_1, 21.0))] => [gain(1, 1.0, C::Begin), gain(1, 2.0, C::Update)]; }
    harness.view.tracks.insert(0, track(7));
    play! { harness; [go(side(gain_1, 42.0))] => [gain(2, 3.0, C::Update)]; [up(side(gain_1, 42.0))] => [gain(2, 3.0, C::End)]; }
}

#[rustfmt::skip]
#[test]
fn a_gain_or_pan_that_is_not_a_number_begins_at_zero_and_an_infinite_one_at_its_limit() {
    let mut harness = headed(2);
    for (index, (gain, pan)) in [(f32::NAN, f32::NAN), (f32::INFINITY, f32::NEG_INFINITY)].into_iter().enumerate() {
        (harness.view.tracks[index].gain, harness.view.tracks[index].pan) = (gain, pan);
    }
    let (gain_1, pan_1) = (row(GAIN, 1), row(PAN, 1));
    play! { harness;
        [down(GAIN), up(GAIN)] => [gain(0, 0.0, C::Begin), gain(0, 0.0, C::End)];
        [down(PAN), up(PAN)] => [pan(0, 0.0, C::Begin), pan(0, 0.0, C::End)];
        [down(gain_1), up(gain_1)] => [gain(1, 4.0, C::Begin), gain(1, 4.0, C::End)];
        [down(pan_1), up(pan_1)] => [pan(1, -1.0, C::Begin), pan(1, -1.0, C::End)];
    }
}

#[rustfmt::skip]
#[test]
fn a_second_press_on_another_control_cancels_the_open_drag_before_its_own_begin() {
    let mut harness = headed(2);
    play! { harness;
        [down(GAIN), go(side(GAIN, 21.0))] => [gain(0, 1.0, C::Begin), gain(0, 2.0, C::Update)];
        [down(PAN)] => [gain(0, 2.0, C::Cancel), pan(0, 0.0, C::Begin)];
        [up(PAN)] => [pan(0, 0.0, C::End)];
    }
    let spot = |track: usize, is_gain: bool| row(if is_gain { GAIN } else { PAN }, track);
    let said = |track: usize, is_gain: bool, phase: C| if is_gain { gain(track, 1.0, phase) } else { pan(track, 0.0, phase) };
    let pairs = [((0, true), (0, false)), ((0, false), (0, true)), ((0, true), (1, true)), ((1, true), (0, true)), ((0, false), (1, false)), ((1, false), (0, false)), ((0, true), (1, false)), ((1, false), (0, true))];
    for ((first, first_gain), (second, second_gain)) in pairs {
        let mut harness = headed(2);
        play! { harness;
            [down(spot(first, first_gain))] => [said(first, first_gain, C::Begin)];
            [down(spot(second, second_gain))] => [said(first, first_gain, C::Cancel), said(second, second_gain, C::Begin)];
            [up(spot(second, second_gain))] => [said(second, second_gain, C::End)];
        }
    }
}

#[rustfmt::skip]
#[test]
fn a_press_that_is_released_and_pressed_again_within_one_frame_stays_the_open_drag() {
    let mut harness = headed(2);
    let (second, far) = (side(GAIN, 21.0), side(GAIN, 42.0));
    play! { harness;
        [down(GAIN), up(GAIN), down(second)] => [gain(0, 1.0, C::Begin)];
        [go(far)] => [gain(0, 2.0, C::Update)];
        [up(far)] => [gain(0, 2.0, C::End)];
    }
}

#[rustfmt::skip]
#[test]
fn a_track_menu_opens_at_the_press_and_not_where_the_pointer_went_after_it() {
    let mut harness = headed(2);
    let menu = |spot: Spot, track: usize| A::ContextMenu { target: ContextTarget::Track(track), at: at(spot.0, spot.1) };
    play! { harness; [menu_down(NAME), go((6.0, 300.0))] => [menu(NAME, 0)]; [menu_up((6.0, 300.0))] => []; }
}

#[rustfmt::skip]
#[test]
fn header_actions_name_the_row_of_the_whole_view_when_the_rows_are_scrolled() {
    let mut harness = Harness::new(view(12, Vec::new()));
    play! { harness;
        [wheel(900.0, 400.0, 0.0, -4.0, PLAIN)] => [A::ScrollRows { top_px: 160.0 }];
        [down((6.0, 66.0)), up((6.0, 66.0))] => [click_track(2)];
        [down((6.0, 120.0)), up((6.0, 120.0))] => [click_track(3)];
        [down((148.0, 110.0)), up((148.0, 110.0))] => [A::ToggleMute { track: 3 }];
        [down((40.0, 145.0))] => [gain(3, 1.0, C::Begin)];
        [up((40.0, 145.0))] => [gain(3, 1.0, C::End)];
    }
}

#[rustfmt::skip]
#[test]
fn a_pan_that_is_not_a_number_is_dragged_from_the_centre_it_begins_at() {
    let mut harness = headed(1);
    (harness.view.tracks[0].gain, harness.view.tracks[0].pan) = (f32::NAN, f32::NAN);
    play! { harness;
        [down(PAN), go(side(PAN, 21.0))] => [pan(0, 0.0, C::Begin), pan(0, 0.5, C::Update)];
        [up(side(PAN, 21.0))] => [pan(0, 0.5, C::End)];
        [down(GAIN), go(side(GAIN, 21.0))] => [gain(0, 0.0, C::Begin), gain(0, 1.0, C::Update)];
    }
}

#[rustfmt::skip]
#[test]
fn every_modifier_of_the_release_frame_reaches_the_track_click_of_any_row() {
    let back_2 = row(BACK, 2);
    for held in KEYS {
        let mut harness = headed(3);
        play! { harness; [down(back_2)] => []; [Event::ModifiersChanged(held), up(back_2)] => [ClickTrack { track: 2, modifiers: held }]; }
    }
}

#[rustfmt::skip]
#[test]
fn every_modifier_of_the_release_frame_reaches_the_solo_toggle_of_any_row() {
    let solo_1 = row(SOLO, 1);
    for held in KEYS {
        let mut harness = headed(3);
        play! { harness; [down(solo_1)] => []; [Event::ModifiersChanged(held), up(solo_1)] => [A::ToggleSolo { track: 1, modifiers: held }]; }
    }
}

#[rustfmt::skip]
#[test]
fn a_double_click_on_the_name_of_a_later_row_asks_for_its_rename() {
    let (mut harness, name_2) = (headed(3), row(NAME, 2));
    at!(harness, 30.0; [down(name_2), up(name_2)] => [click_track(2)]);
    at!(harness, 30.1; [down(name_2)] => [A::RenameTrack { track: 2 }]);
    at!(harness, 30.2; [up(name_2)] => []);
}

#[rustfmt::skip]
#[test]
fn a_header_row_cut_at_the_bottom_of_the_rows_cannot_be_pressed_below_the_cut() {
    let mut harness = Harness::new(view(12, Vec::new()));
    let bottom = harness.frame(&[]).layout.rows.bottom();
    assert_eq!(bottom, 708.0);
    let (inside, edge, below) = ((6.0, bottom - 0.5), (6.0, bottom), (6.0, bottom + 4.0));
    let menu = A::ContextMenu { target: ContextTarget::Track(9), at: at(inside.0, inside.1) };
    play! { harness;
        [down(inside), up(inside)] => [click_track(9)];
        [down(edge), up(edge)] => [];
        [down(below), up(below)] => [];
        [menu_down(inside), menu_up(inside)] => [menu];
        [menu_down(below), menu_up(below)] => [];
    }
}
