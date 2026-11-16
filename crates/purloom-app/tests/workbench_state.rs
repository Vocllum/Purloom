mod workbench_common;

use purloom_app::{key_actions, resolve, AppAction as K, ViewState};
use purloom_core::Meter;
use purloom_ui::theme::TRACK_ROW_HEIGHT;
use purloom_ui::timeline::{Viewport, MAX_SCALE};
use purloom_ui::views::{ArrangementAction as Act, ZOOM_STEP};
use purloom_ui::{Event, Key, Modifiers};
use workbench_common::{near, CONTENT, FIT, WIDTH};

fn state_at(left: f64, scale: f64) -> ViewState {
    let viewport = Viewport { left, scale };
    ViewState {
        viewport,
        ..ViewState::default()
    }
}

fn apply(state: &mut ViewState, action: Act) {
    state.apply(action, CONTENT, WIDTH);
}

fn view(state: &ViewState) -> (f64, f64) {
    (state.viewport.left, state.viewport.scale)
}

#[test]
fn the_first_frame_with_a_width_fits_the_project_and_a_resize_does_not_refit() {
    let mut state = ViewState::default();
    for width in [0.0, -5.0, f64::NAN] {
        state.fit(CONTENT, width);
        assert!(!state.fitted, "{width}");
    }
    state.fit(CONTENT, WIDTH);
    assert!(state.fitted);
    assert_eq!(view(&state), (0.0, FIT));
    state.viewport.left = 500.0;
    state.fit(CONTENT, 600.0);
    assert_eq!(view(&state), (500.0, FIT));
    for (content, width) in [(0.0, WIDTH), (f64::NAN, WIDTH), (CONTENT, f64::INFINITY)] {
        let mut state = ViewState::default();
        state.fit(content, width);
        assert_eq!((view(&state).1, state.fitted), (MAX_SCALE, true));
    }
}

#[test]
fn zoom_keeps_the_anchor_tick_and_stays_between_the_fitted_and_the_largest_scale() {
    let zoom = |anchor_px, factor| Act::Zoom { anchor_px, factor };
    let mut state = state_at(1_000.0, 0.5);
    apply(&mut state, zoom(300.0, ZOOM_STEP));
    assert!(near(view(&state).1, 0.6) && near(view(&state).0, 1_100.0));
    assert!(near(state.viewport.px_to_tick(300.0), 1_600.0));
    for (factor, scale) in [(1.0e-6, FIT), (1.0e9, MAX_SCALE)] {
        apply(&mut state, zoom(100.0, factor));
        assert_eq!(view(&state).1, scale);
    }
    let before = view(&state);
    apply(&mut state, zoom(100.0, f64::NAN));
    assert_eq!(view(&state), before);
}

#[test]
fn scrolling_clamps_the_timeline_and_leaves_the_rows_to_the_view_that_reports_them() {
    let mut state = state_at(0.0, 0.5);
    for left_ticks in [1_234.5, 1.0e9, -3.0, f64::INFINITY] {
        apply(&mut state, Act::ScrollTimeline { left_ticks });
        assert_eq!(
            view(&state),
            (left_ticks.clamp(0.0, CONTENT), 0.5),
            "{left_ticks}"
        );
    }
    let left_ticks = f64::NAN;
    apply(&mut state, Act::ScrollTimeline { left_ticks });
    assert_eq!(view(&state), (0.0, 0.5));
    let before = state.clone();
    for top_px in [123.5, 0.0, -4.0, f32::NAN, f32::INFINITY, 72.0] {
        apply(&mut state, Act::ScrollRows { top_px });
        assert_eq!(state, before, "{top_px}");
    }
}

#[test]
fn the_key_table_has_five_keys_that_yield_to_control_alt_and_meta() {
    let held = |name| {
        let mut held = Modifiers::default();
        match name {
            "shift" => held.shift = true,
            "control" => held.control = true,
            "alt" => held.alt = true,
            _ => held.meta = true,
        }
        held
    };
    let keys = [Key::Plus, Key::Minus, Key::Comma, Key::Period, Key::Slash];
    let actions = [
        K::ZoomIn,
        K::ZoomOut,
        K::GridFiner,
        K::GridCoarser,
        K::ToggleAdaptiveGrid,
    ];
    for (key, action) in keys.into_iter().zip(actions) {
        assert_eq!(resolve(key, Modifiers::default(), false), Some(action));
        assert_eq!(resolve(key, held("shift"), false), Some(action));
        for name in ["control", "alt", "meta"] {
            assert_eq!(resolve(key, held(name), false), None, "{key:?} {name}");
        }
    }
    assert_eq!(resolve(Key::A, Modifiers::default(), false), None);
    assert_eq!(resolve(Key::Other(5), Modifiers::default(), false), None);
}

#[test]
fn only_presses_count_and_only_the_zoom_keys_repeat() {
    let key = |key, pressed, repeat| Event::Key {
        key,
        pressed,
        repeat,
        modifiers: Modifiers::default(),
    };
    let events = [
        key(Key::Plus, true, false),
        key(Key::Plus, false, false),
        key(Key::Plus, true, true),
        key(Key::Slash, true, true),
        key(Key::Slash, true, false),
        key(Key::Comma, true, true),
        Event::Text("+".to_owned()),
    ];
    let taken: Vec<K> = key_actions(&events, false).collect();
    assert_eq!(taken, [K::ZoomIn, K::ZoomIn, K::ToggleAdaptiveGrid]);
}

#[test]
fn the_zoom_keys_zoom_about_the_middle_and_the_grid_keys_move_one_rung() {
    let mut state = state_at(1_000.0, 0.5);
    let middle = state.viewport.px_to_tick(WIDTH / 2.0);
    state.apply_key(K::ZoomIn, Meter::COMMON, CONTENT, WIDTH);
    assert!(near(view(&state).1, 0.5 * ZOOM_STEP));
    assert!(near(state.viewport.px_to_tick(WIDTH / 2.0), middle));
    state.apply_key(K::ZoomOut, Meter::COMMON, CONTENT, WIDTH);
    assert!(near(view(&state).1, 0.5) && near(view(&state).0, 1_000.0));

    let mut state = state_at(0.0, FIT);
    let mut press = |action, meter| {
        state.apply_key(action, meter, CONTENT, WIDTH);
        state.grid
    };
    let presses = [K::GridFiner, K::GridFiner, K::GridCoarser, K::GridCoarser];
    let grids = presses.map(|action| press(action, Meter::COMMON));
    assert_eq!(grids.map(|grid| grid.step), [240, 120, 240, 480]);
    assert!(grids.iter().all(|grid| !grid.adaptive));
    let toggled = press(K::ToggleAdaptiveGrid, Meter::COMMON);
    assert_eq!((toggled.adaptive, toggled.step), (true, 480));
    assert_eq!(press(K::ToggleAdaptiveGrid, Meter::COMMON).step, 480);
    assert_eq!(press(K::GridCoarser, Meter::COMMON).step, 960);
    let mut state = state_at(0.0, FIT);
    state.apply_key(K::GridCoarser, Meter::new(7, 8).unwrap(), CONTENT, WIDTH);
    assert_eq!(state.grid.step, 3_360);
}

#[test]
fn revealing_a_row_scrolls_by_the_least_and_any_height_leaves_a_finite_offset() {
    let (row, mut state) = (TRACK_ROW_HEIGHT, ViewState::default());
    for (at, height, want) in [(3, 2.0, 2.0), (1, 2.0, 1.0), (2, 2.0, 1.0), (0, 2.0, 0.0)] {
        state.reveal_row(at, height * row);
        assert_eq!(state.state.scroll_rows(), want * row, "{at}");
    }
    for height in [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        0.0,
        -1.0,
        1.0e30,
    ] {
        state.reveal_row(usize::MAX, height);
        let offset = state.state.scroll_rows();
        assert!(offset.is_finite() && offset >= 0.0, "{height}");
    }
}
