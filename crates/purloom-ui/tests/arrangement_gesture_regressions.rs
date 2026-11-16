use purloom_ui::views::ArrangementAction as A;
use purloom_ui::views::DragPhase::{Begin, End, Update};

mod arrangement_rig;
#[macro_use]
mod arrangement_gesture_rig;
use arrangement_gesture_rig::*;
use arrangement_rig::*;

#[test]
fn a_drag_goes_on_when_its_clip_scrolls_out_of_view_and_follows_the_content() {
    let mut harness = Harness::new(view(12, vec![clip(1, 0, 100, 500)]));
    play! { harness;
        [press(500.0, 70.0)] => [];
        [moved(530.0, 70.0)] => [dr(1, Begin, 30.0, 0)];
        [wheel(530.0, 70.0, 0.0, -2.0, plain())]
            => [A::ScrollRows { top_px: 80.0 }, dr(1, Update, 30.0, 1)];
    }
    harness.view.viewport.left = 10_000.0;
    play! { harness;
        [] => [dr(1, Update, 10_030.0, 1)];
        [release(530.0, 70.0)] => [dr(1, End, 10_030.0, 1)];
    }
}

#[test]
fn the_drag_distance_is_measured_on_the_content_under_a_pan_or_a_zoom() {
    let mut harness = board();
    play! { harness;
        [press(500.0, 70.0)] => [];
        [moved(600.0, 70.0)] => [dr(1, Begin, 100.0, 0)];
    }
    harness.view.viewport.left = 285.0;
    harness.view.viewport.scale = 4.0;
    play! { harness; [] => []; }
    harness.view.viewport.left = 50.0;
    harness.view.viewport.scale = 1.0;
    play! { harness;
        [release(600.0, 70.0)] => [dr(1, End, 150.0, 0)];
        [press(272.0, 70.0)] => [];
        [moved(300.0, 70.0)] => [tr(1, START, Begin, 130.0)];
    }
    harness.view.viewport.left = 80.0;
    harness.view.viewport.scale = 2.0;
    play! { harness; [] => [tr(1, START, Update, 120.0)]; }
}

#[test]
fn folded_frames_pair_each_release_with_its_own_press_and_skip_presses_elsewhere() {
    let mut harness = dragging();
    play! { harness;
        [release(530.0, 70.0), press(900.0, 70.0), release(900.0, 70.0)]
            => [dr(1, End, 30.0, 0), empty_click(Some(0), 680.0)];
    }
    let mut harness = dragging();
    play! { harness;
        [release(530.0, 70.0), press(900.0, 70.0)] => [dr(1, End, 30.0, 0)];
        [release(900.0, 70.0)] => [empty_click(Some(0), 680.0)];
    }
    for elsewhere in [press(500.0, 20.0), press(100.0, 70.0)] {
        let mut harness = board();
        play! { harness; [press(500.0, 70.0), release(500.0, 70.0), elsewhere] => [click(1)]; }
    }
    let mut harness = board();
    play! { harness;
        [press(500.0, 70.0), release(500.0, 70.0), press(900.0, 70.0)] => [click(1)];
        [release(900.0, 70.0)] => [empty_click(Some(0), 680.0)];
        [press(500.0, 20.0), release(500.0, 20.0), press(500.0, 70.0), release(500.0, 70.0)]
            => [A::SetPlayStart { tick: 280.0 }, click(1)];
    }
}

#[test]
fn a_marquee_wholly_below_the_last_track_reports_nothing() {
    let mut harness = board();
    play! { harness;
        [press(900.0, 330.0)] => [];
        [release(1000.0, 400.0)] => [];
        [press(900.0, 330.0)] => [];
        [release(1000.0, 300.0)] => [marquee(680.0, 780.0, 3, 3)];
    }
}
