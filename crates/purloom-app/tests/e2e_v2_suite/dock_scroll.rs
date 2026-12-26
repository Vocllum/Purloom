use purloom_devices::factory::TEMPLATES;
use purloom_features::{device_dock, inspector, TrackKindVm, V2Action};
use purloom_gfx::{Point, Rect};
use purloom_ui_core::{InputEvent, Key, Modifiers, PointerButton, Sense, WidgetId};

use crate::harness::SilentE2eApp;
use crate::tier4::{
    app_with_every_factory_device_on_one_track, assert_every_card_shows_its_curated_knobs,
};

const NOTCH: f32 = 24.0;
const NOTCH_PX: f32 = 36.0;
const BETWEEN_CARDS: f32 = 18.0;
const BEFORE_FIRST_CARD: f32 = 24.;
const AFTER_LAST_CARD: f32 = 24.0;

fn app_with_devices(count: usize) -> SilentE2eApp {
    let mut app = SilentE2eApp::new();
    app.dispatch(&[V2Action::AddTrack {
        kind: TrackKindVm::Midi,
        name: Some("Chain".to_owned()),
    }]);
    let track_id = app.vm().selected_track_id;
    for template in TEMPLATES.iter().take(count) {
        app.dispatch(&[V2Action::AddDevice {
            track_id,
            kind: template.kind.to_owned(),
        }]);
    }
    assert_eq!(app.vm().devices.len(), count);
    app
}

fn long_chain() -> SilentE2eApp {
    let mut app = app_with_every_factory_device_on_one_track();
    at_the_start(&mut app);
    settle(&mut app);
    app
}

fn dock(app: &SilentE2eApp) -> device_dock::DockLayout {
    device_dock::layout_dock(
        app.shell_regions().bottom.unwrap(),
        app.vm(),
        &app.workbench().workspace,
    )
}

fn scrolled_by(layout: &device_dock::DockLayout) -> f32 {
    layout.body.x + BEFORE_FIRST_CARD - layout.cards[0].rect.x
}

fn natural_content_width(app: &SilentE2eApp) -> f32 {
    let devices = &app.vm().devices;
    let cards: f32 = devices
        .iter()
        .map(|dev| device_dock::device_grid_cols(dev) as f32 * device_dock::GRID_CELL_W)
        .sum();
    BEFORE_FIRST_CARD
        + cards
        + BETWEEN_CARDS * devices.len().saturating_sub(1) as f32
        + AFTER_LAST_CARD
}

fn max_scroll(app: &SilentE2eApp) -> f32 {
    (natural_content_width(app) - dock(app).body.width).max(0.0)
}

fn card_is_inside(layout: &device_dock::DockLayout, card_rect: Rect) -> bool {
    card_rect.x >= layout.body.x - 0.01 && card_rect.right() <= layout.body.right() + 0.01
}

fn header_point(app: &SilentE2eApp) -> Point {
    let layout = dock(app);
    let card = layout
        .cards
        .iter()
        .find(|card| card.rect.x >= layout.body.x && card.rect.x + 80.0 <= layout.body.right())
        .expect("a card whose header is in view");
    Point::new(card.rect.x + 60.0, card.rect.y + 12.0)
}

fn knob_in_view(app: &SilentE2eApp) -> (u64, Rect) {
    let layout = dock(app);
    for card in &layout.cards {
        for &(param_id, rect) in &card.knob_rects {
            if rect.x >= layout.body.x + 120.0 && rect.right() <= layout.body.right() - 40.0 {
                return (param_id, rect);
            }
        }
    }
    panic!("no knob is in view");
}

fn knob_rect(app: &SilentE2eApp, param_id: u64) -> Rect {
    dock(app)
        .cards
        .iter()
        .flat_map(|card| card.knob_rects.iter())
        .find(|(id, _)| *id == param_id)
        .map(|(_, rect)| *rect)
        .expect("the knob is laid out")
}

fn param_value(app: &SilentE2eApp, param_id: u64) -> f32 {
    app.vm()
        .devices
        .iter()
        .flat_map(|dev| dev.params.iter())
        .find(|param| param.id == param_id)
        .map(|param| param.value)
        .expect("the parameter exists")
}

fn wheel_that_moves(app: &SilentE2eApp, param_id: u64) -> f32 {
    if param_value(app, param_id) < 0.5 {
        NOTCH
    } else {
        -NOTCH
    }
}

fn scroll_to_the_end(app: &mut SilentE2eApp) {
    for _ in 0..400 {
        let before = scrolled_by(&dock(app));
        let at = header_point(app);
        app.wheel_at(at, 0.0, -NOTCH);
        if scrolled_by(&dock(app)) == before {
            return;
        }
    }
}

fn at_the_start(app: &mut SilentE2eApp) {
    for _ in 0..400 {
        if scrolled_by(&dock(app)) == 0.0 {
            return;
        }
        let at = header_point(app);
        app.wheel_at(at, 0.0, NOTCH);
    }
}

fn settle(app: &mut SilentE2eApp) {
    for _ in 0..30 {
        app.tick_dt(0.1);
    }
}

fn assert_last_card_starts_out_of_view(app: &SilentE2eApp) {
    let layout = dock(app);
    assert!(
        layout.cards.last().unwrap().rect.right() > layout.body.right(),
        "the last card must start out of view, it ends at {} and the dock at {}",
        layout.cards.last().unwrap().rect.right(),
        layout.body.right()
    );
}

fn dock_widget_ids(app: &SilentE2eApp) -> Vec<WidgetId> {
    let mut ids = Vec::new();
    for dev in &app.vm().devices {
        for base in [
            device_dock::ID_DEV_CARD_BASE,
            device_dock::ID_DEV_BYPASS_BASE,
            device_dock::ID_DEV_PRESET_BASE,
            device_dock::ID_DEV_MOD_TOGGLE_BASE,
            device_dock::ID_DEV_GRAPH_TOGGLE_BASE,
            device_dock::ID_DEV_ALL_PARAMS_BASE,
            device_dock::ID_DEV_WRAP_CONTAINER_BASE,
        ] {
            ids.push(base.child(dev.id));
        }
        for param in &dev.params {
            ids.push(device_dock::ID_DEV_PARAM_BASE.child(param.id));
        }
    }
    for position in 0..=app.vm().devices.len() {
        ids.push(device_dock::ID_DEV_CHAIN_INSERT_BASE.child(position as u64));
    }
    ids
}

#[test]
fn every_card_keeps_its_natural_width_and_all_its_knobs() {
    for (width, height) in [(1920, 1080), (1440, 900), (1280, 720), (960, 600)] {
        let mut app = app_with_every_factory_device_on_one_track();
        app.set_viewport(width, height, 1.0);
        let layout = dock(&app);
        for (dev, card) in app.vm().devices.iter().zip(layout.cards.iter()) {
            let natural = device_dock::device_grid_cols(dev) as f32 * device_dock::GRID_CELL_W;
            assert!(
                card.rect.width >= natural - 0.01,
                "{} card is {}px wide in a {width}x{height} window, its natural width is {natural}px",
                dev.name,
                card.rect.width
            );
        }
        for pair in layout.cards.windows(2) {
            assert!(
                pair[1].rect.x >= pair[0].rect.right(),
                "cards overlap in a {width}x{height} window"
            );
        }
        assert_every_card_shows_its_curated_knobs(&app, &layout);
    }
}

#[test]
fn wheel_over_the_card_header_scrolls_the_dock_sideways() {
    let mut app = long_chain();
    assert_eq!(scrolled_by(&dock(&app)), 0.0);
    let max = max_scroll(&app);
    assert!(
        max > 4.0 * NOTCH_PX,
        "the 14 factory devices must overflow the dock, they leave {max}px to scroll"
    );
    for notch in 1..=3 {
        let at = header_point(&app);
        app.wheel_at(at, 0.0, -NOTCH);
        assert_eq!(
            scrolled_by(&dock(&app)),
            NOTCH_PX * notch as f32,
            "after {notch} notches"
        );
    }

    scroll_to_the_end(&mut app);
    let end = dock(&app);
    assert!(
        (scrolled_by(&end) - max).abs() < 0.01,
        "the scroll stops at {} not at {max}",
        scrolled_by(&end)
    );
    let last = end.cards.last().unwrap();
    assert!(
        (end.body.right() - last.rect.right() - AFTER_LAST_CARD).abs() < 0.01,
        "the last card ends {}px before the dock does",
        end.body.right() - last.rect.right()
    );

    for _ in 0..400 {
        let at = header_point(&app);
        app.wheel_at(at, 0.0, NOTCH);
        assert!(scrolled_by(&dock(&app)) >= 0.0);
    }
    assert_eq!(scrolled_by(&dock(&app)), 0.0);
}

#[test]
fn horizontal_swipe_over_a_knob_scrolls_without_changing_it() {
    let mut app = long_chain();
    let (param_id, rect) = knob_in_view(&app);
    let before = param_value(&app, param_id);

    app.wheel_at(rect.center(), -40.0, 0.0);

    assert_eq!(scrolled_by(&dock(&app)), 40.0);
    assert_eq!(param_value(&app, param_id), before);
}

#[test]
fn scrolling_does_not_adjust_a_knob_passing_under_the_pointer() {
    let mut app = long_chain();
    let (param_id, _) = knob_in_view(&app);
    let before = param_value(&app, param_id);
    let toward = wheel_that_moves(&app, param_id);

    let at = header_point(&app);
    app.wheel_at(at, 0.0, -NOTCH);
    assert_eq!(scrolled_by(&dock(&app)), NOTCH_PX, "the header scrolls");

    for _ in 0..15 {
        app.tick();
    }
    let rect = knob_rect(&app, param_id);
    app.wheel_at(rect.center(), 0.0, -NOTCH);
    assert_eq!(
        scrolled_by(&dock(&app)),
        2.0 * NOTCH_PX,
        "the wheel keeps scrolling a quarter of a second after a scroll"
    );
    assert_eq!(param_value(&app, param_id), before);

    for _ in 0..4 {
        app.tick_dt(0.1);
    }
    let rect = knob_rect(&app, param_id);
    app.wheel_at(rect.center(), 0.0, toward);
    assert_eq!(scrolled_by(&dock(&app)), 2.0 * NOTCH_PX);
    assert_ne!(
        param_value(&app, param_id),
        before,
        "the knob takes the wheel again after the pause"
    );
}

#[test]
fn the_first_wheel_event_after_an_idle_gap_adjusts_the_knob() {
    let mut app = long_chain();
    let (param_id, _) = knob_in_view(&app);
    let before = param_value(&app, param_id);
    let toward = wheel_that_moves(&app, param_id);
    let header = header_point(&app);
    app.wheel_at(header, 0.0, -NOTCH);
    assert_eq!(scrolled_by(&dock(&app)), NOTCH_PX);
    let wheel = InputEvent::Wheel {
        pos: knob_rect(&app, param_id).center(),
        delta: Point::new(0.0, toward),
        mods: Modifiers::default(),
    };
    let (w, h, scale) = (app.width, app.height, app.scale);
    app.app_mut().tick(w, h, scale, 0.4, &[wheel], 5.0);
    assert_eq!(scrolled_by(&dock(&app)), NOTCH_PX);
    assert_ne!(param_value(&app, param_id), before);
}

#[test]
fn an_overflowing_dock_shows_a_draggable_scrollbar() {
    let mut app = long_chain();
    let layout = dock(&app);
    let max = max_scroll(&app);
    let track_width = layout.body.width;
    let thumb_width = (track_width * track_width / natural_content_width(&app)).max(18.0);
    let from = Point::new(layout.body.x + 8.0, layout.body.bottom() + 4.0);

    app.drag_from_to(
        from,
        Point::new(from.x + 100.0, from.y),
        Modifiers::default(),
    );

    let expected = 100.0 * max / (track_width - thumb_width);
    let got = scrolled_by(&dock(&app));
    assert!(
        (got - expected).abs() <= 1.0,
        "dragging the thumb 100px scrolls {got}px, expected {expected}px"
    );
}

#[test]
fn clicking_the_scrollbar_track_centres_the_thumb_there() {
    let mut app = long_chain();
    let layout = dock(&app);
    let max = max_scroll(&app);
    let track_width = layout.body.width;
    let thumb_width = (track_width * track_width / natural_content_width(&app)).max(18.0);
    let click = Point::new(
        layout.body.x + track_width * 0.75,
        layout.body.bottom() + 3.0,
    );

    app.click_point(click);

    let along = ((click.x - thumb_width * 0.5 - layout.body.x) / (track_width - thumb_width))
        .clamp(0.0, 1.0);
    let got = scrolled_by(&dock(&app));
    assert!(
        (got - along * max).abs() <= 1.0,
        "clicking the track at 75% scrolls {got}px, expected {}px",
        along * max
    );
}

#[test]
fn lost_capture_ends_the_middle_button_pan() {
    let mut app = long_chain();
    let at = header_point(&app);
    app.tick_events(&[
        InputEvent::PointerDown {
            pos: at,
            button: PointerButton::Middle,
            mods: Modifiers::default(),
            time: 100.01,
        },
        InputEvent::PointerMove {
            pos: Point::new(at.x - 50., at.y),
            time: 100.03,
        },
    ]);
    assert_eq!(scrolled_by(&dock(&app)), 50.);
    app.tick_events(&[InputEvent::PointerCancel]);
    app.tick_events(&[InputEvent::PointerMove {
        pos: Point::new(at.x - 150., at.y),
        time: 100.06,
    }]);
    assert_eq!(scrolled_by(&dock(&app)), 50.);
}

#[test]
fn the_middle_button_pans_the_dock() {
    let mut app = long_chain();
    let at = header_point(&app);
    let to = Point::new(at.x - 50.0, at.y);

    app.tick_events(&[
        InputEvent::PointerMove {
            pos: at,
            time: 100.0,
        },
        InputEvent::PointerDown {
            pos: at,
            button: PointerButton::Middle,
            mods: Modifiers::default(),
            time: 100.01,
        },
        InputEvent::PointerMove {
            pos: to,
            time: 100.03,
        },
        InputEvent::PointerUp {
            pos: to,
            button: PointerButton::Middle,
            time: 100.05,
        },
    ]);

    assert_eq!(scrolled_by(&dock(&app)), 50.0);
}

#[test]
fn tab_into_an_offscreen_card_scrolls_it_into_view() {
    let mut app = long_chain();
    let layout = dock(&app);
    let last = layout.cards.last().unwrap();
    assert!(
        last.rect.right() > layout.body.right(),
        "the last card must start out of view, it ends at {} and the dock at {}",
        last.rect.right(),
        layout.body.right()
    );
    let target = device_dock::ID_DEV_PARAM_BASE.child(last.knob_rects[0].0);

    let mut reached = false;
    for _ in 0..600 {
        app.press_key(Key::Tab, Modifiers::default());
        if app.workbench().focused_widget() == Some(target) {
            reached = true;
            break;
        }
    }
    assert!(reached, "Tab never reached the first knob of the last card");
    settle(&mut app);

    let layout = dock(&app);
    assert!(
        card_is_inside(&layout, layout.cards.last().unwrap().rect),
        "the focused card is still out of view"
    );
}

#[test]
fn selecting_an_offscreen_device_scrolls_to_it() {
    let mut app = long_chain();
    let layout = dock(&app);
    assert!(
        layout.cards.last().unwrap().rect.right() > layout.body.right(),
        "the last card must start out of view"
    );
    let last_id = app.vm().devices.last().unwrap().id;

    app.dispatch(&[V2Action::SelectDevice(last_id)]);
    settle(&mut app);

    let layout = dock(&app);
    assert!(
        card_is_inside(&layout, layout.cards.last().unwrap().rect),
        "the selected card is still out of view, the dock is scrolled by {}",
        scrolled_by(&layout)
    );

    let offset = scrolled_by(&layout);
    let visible = app
        .vm()
        .devices
        .iter()
        .zip(layout.cards.iter())
        .find(|(_, card)| card_is_inside(&layout, card.rect))
        .map(|(dev, _)| dev.id)
        .expect("a card is fully in view");
    app.click_widget(device_dock::ID_DEV_CARD_BASE.child(visible));
    settle(&mut app);
    assert_eq!(scrolled_by(&dock(&app)), offset);
}

#[test]
fn a_selected_card_is_fully_in_view_within_200_milliseconds() {
    let mut app = long_chain();
    assert_last_card_starts_out_of_view(&app);
    let last_id = app.vm().devices.last().unwrap().id;

    app.dispatch(&[V2Action::SelectDevice(last_id)]);
    for _ in 0..12 {
        app.tick();
    }

    let layout = dock(&app);
    assert!(
        card_is_inside(&layout, layout.cards.last().unwrap().rect),
        "after 12 frames of 1/60 s the dock is scrolled by {}, the card is still out of view",
        scrolled_by(&layout)
    );
}

#[test]
fn with_reduced_motion_the_dock_jumps_to_the_selected_card() {
    let mut app = long_chain();
    assert_last_card_starts_out_of_view(&app);
    app.workbench_mut().workspace.reduced_motion = true;
    let last_id = app.vm().devices.last().unwrap().id;

    app.dispatch(&[V2Action::SelectDevice(last_id)]);
    app.tick();

    let layout = dock(&app);
    assert!(
        card_is_inside(&layout, layout.cards.last().unwrap().rect),
        "the card is still out of view, the dock is scrolled by {}",
        scrolled_by(&layout)
    );
}

#[test]
fn a_new_device_is_selected_and_scrolled_into_view() {
    let mut app = long_chain();
    let at = header_point(&app);
    app.wheel_at(at, 0.0, -NOTCH * 5.0);
    let before = scrolled_by(&dock(&app));
    assert!(before > 0.0, "the dock scrolls before a device is added");
    let count = app.vm().devices.len();

    app.click_widget(inspector::ID_ADD_DEVICE);
    app.click_widget(WidgetId::named("shell.popover.item").child(4));
    settle(&mut app);

    assert_eq!(app.vm().devices.len(), count + 1);
    let new_id = app.vm().devices.last().unwrap().id;
    assert_eq!(app.vm().selected_device_id, new_id);
    let layout = dock(&app);
    assert!(
        card_is_inside(&layout, layout.cards.last().unwrap().rect),
        "the new card is out of view, the dock is scrolled by {}",
        scrolled_by(&layout)
    );
    let slot = layout
        .chain_insert_slots
        .last()
        .expect("a slot after the last card")
        .1;
    assert!(
        card_is_inside(&layout, slot),
        "the plus slot after the new card is out of view: {slot:?} against {:?}",
        layout.body
    );
}

#[test]
fn shrinking_content_clamps_the_offset() {
    let mut app = long_chain();
    let first_id = app.vm().devices[0].id;
    app.dispatch(&[V2Action::SelectDevice(first_id)]);
    settle(&mut app);
    scroll_to_the_end(&mut app);
    let max = max_scroll(&app);
    assert!(
        (scrolled_by(&dock(&app)) - max).abs() < 0.01,
        "the dock starts at its end, {max}px in"
    );

    app.dispatch(&[V2Action::Undo]);
    settle(&mut app);

    assert_eq!(app.vm().devices.len(), 13);
    let layout = dock(&app);
    let new_max = max_scroll(&app);
    assert!(
        scrolled_by(&layout) <= new_max + 0.01,
        "the dock stays {}px in, its new end is {new_max}px",
        scrolled_by(&layout)
    );
    assert!(
        (layout.body.right() - layout.cards.last().unwrap().rect.right() - AFTER_LAST_CARD).abs()
            < 0.01,
        "the last card ends {}px before the dock does, the offset was not clamped to the end",
        layout.body.right() - layout.cards.last().unwrap().rect.right()
    );
}

#[test]
fn switching_track_resets_the_scroll() {
    let mut app = long_chain();
    let long_track = app.vm().selected_track_id;
    app.dispatch(&[V2Action::AddTrack {
        kind: TrackKindVm::Midi,
        name: Some("Second".to_owned()),
    }]);
    let second_track = app.vm().selected_track_id;
    for template in TEMPLATES.iter().take(6) {
        app.dispatch(&[V2Action::AddDevice {
            track_id: second_track,
            kind: template.kind.to_owned(),
        }]);
    }
    app.dispatch(&[V2Action::SelectTrack(long_track)]);
    settle(&mut app);
    at_the_start(&mut app);
    let at = header_point(&app);
    app.wheel_at(at, 0.0, -NOTCH * 5.0);
    assert!(scrolled_by(&dock(&app)) > 0.0, "the long chain scrolls");

    app.dispatch(&[V2Action::SelectTrack(second_track)]);
    assert!(
        max_scroll(&app) > 5.0 * NOTCH_PX,
        "the second chain must overflow as well"
    );
    assert_eq!(
        scrolled_by(&dock(&app)),
        0.0,
        "the second chain does not start where the first one was left"
    );

    settle(&mut app);
    app.dispatch(&[V2Action::SelectTrack(long_track)]);
    assert_eq!(
        scrolled_by(&dock(&app)),
        0.0,
        "the offset of the long chain is not remembered"
    );
}

#[test]
fn the_last_card_stays_usable_after_scrolling_to_the_end() {
    let mut app = long_chain();
    scroll_to_the_end(&mut app);
    let layout = dock(&app);
    let last = layout.cards.last().unwrap();
    let (param_id, rect) = *last
        .knob_rects
        .first()
        .expect("the last card has a knob to turn");
    let before = param_value(&app, param_id);

    app.drag_from_to(
        rect.center(),
        Point::new(rect.center().x, rect.center().y - 30.0),
        Modifiers::default(),
    );
    if param_value(&app, param_id) == before {
        app.drag_from_to(
            rect.center(),
            Point::new(rect.center().x, rect.center().y + 30.0),
            Modifiers::default(),
        );
    }

    assert_ne!(param_value(&app, param_id), before);
}

#[test]
fn a_chain_that_fits_has_no_scroll_and_no_scrollbar() {
    let mut app = app_with_devices(2);
    let layout = dock(&app);
    assert_eq!(layout.cards[0].rect.x, layout.body.x + BEFORE_FIRST_CARD);
    assert_eq!(max_scroll(&app), 0.0);
    let at = header_point(&app);
    app.wheel_at(at, 0.0, -NOTCH);
    app.wheel_at(at, -40.0, 0.0);
    assert_eq!(scrolled_by(&dock(&app)), 0.0);
    let bar_spot = Point::new(layout.body.x + 8.0, layout.body.bottom() + 4.0);
    app.drag_from_to(
        bar_spot,
        Point::new(bar_spot.x + 100.0, bar_spot.y),
        Modifiers::default(),
    );
    assert_eq!(scrolled_by(&dock(&app)), 0.0);
}

#[test]
fn a_chain_that_fits_still_lets_the_wheel_adjust_a_knob() {
    let mut app = app_with_devices(2);
    let (param_id, rect) = knob_in_view(&app);
    let before = param_value(&app, param_id);
    let toward = wheel_that_moves(&app, param_id);

    app.wheel_at(rect.center(), 0.0, toward);

    assert_ne!(param_value(&app, param_id), before);
    assert_eq!(scrolled_by(&dock(&app)), 0.0);
}

#[test]
fn a_scrolled_dock_registers_hits_only_inside_its_body() {
    let mut app = long_chain();
    let at = header_point(&app);
    app.wheel_at(at, 0.0, -NOTCH * 7.0);
    let layout = dock(&app);
    assert_eq!(scrolled_by(&layout), 7.0 * NOTCH_PX);
    let ids = dock_widget_ids(&app);
    let hits = app.hit_stack();

    for region in hits.regions() {
        if ids.contains(&region.id) {
            let rect = region.rect;
            let inside = rect.x >= layout.body.x - 0.01
                && rect.right() <= layout.body.right() + 0.01
                && rect.y >= layout.body.y - 0.01
                && rect.bottom() <= layout.body.bottom() + 0.01;
            assert!(
                inside,
                "{:?} reaches out of the dock body: {rect:?} against {:?}",
                region.id, layout.body
            );
        }
    }
    let mut probed = 0;
    for card in &layout.cards {
        let y = card.rect.y + 40.0;
        let crosses_left = card.rect.x < layout.body.x && card.rect.right() > layout.body.x;
        let crosses_right =
            card.rect.x < layout.body.right() && card.rect.right() > layout.body.right();
        let mut probes = Vec::new();
        if crosses_left {
            probes.push(Point::new(layout.body.x - 4.0, y));
        }
        if crosses_right {
            probes.push(Point::new(layout.body.right() + 4.0, y));
        }
        for probe in probes {
            probed += 1;
            for sense in [Sense::CLICK, Sense::SCROLL] {
                if let Some(region) = hits.hit(probe, sense) {
                    assert!(
                        !ids.contains(&region.id),
                        "a card hangs out of the dock and still answers at {probe:?}: {:?}",
                        region.id
                    );
                }
            }
        }
    }
    assert!(probed >= 2, "no card hangs over the edge of the dock");
}

#[test]
fn clicking_a_half_visible_card_brings_it_fully_into_view() {
    let mut app = long_chain();
    let mut target = None;
    for _ in 0..120 {
        let layout = dock(&app);
        target = app
            .vm()
            .devices
            .iter()
            .zip(layout.cards.iter())
            .find(|(_, card)| {
                let shown = card.rect.intersect(layout.body);
                card.rect.right() > layout.body.right()
                    && shown.width >= 80.0
                    && shown.width < card.rect.width - 40.0
            })
            .map(|(dev, _)| dev.id);
        if target.is_some() {
            break;
        }
        let at = header_point(&app);
        app.wheel_at(at, 0.0, -NOTCH);
    }
    let id = target.expect("no card hangs over the right edge at any scroll position");
    settle(&mut app);

    app.click_widget(device_dock::ID_DEV_CARD_BASE.child(id));
    settle(&mut app);

    let layout = dock(&app);
    let card = layout.cards.iter().find(|c| c.device_id == id).unwrap();
    assert!(
        card_is_inside(&layout, card.rect),
        "the clicked card is still cut off, the dock is scrolled by {}",
        scrolled_by(&layout)
    );
}

#[test]
fn narrowing_the_window_keeps_the_selected_card_in_view() {
    let mut app = long_chain();
    assert_last_card_starts_out_of_view(&app);
    app.set_viewport(1920, 1080, 1.0);
    let last_id = app.vm().devices.last().unwrap().id;
    app.dispatch(&[V2Action::SelectDevice(last_id)]);
    settle(&mut app);
    let wide = dock(&app);
    assert!(
        card_is_inside(&wide, wide.cards.last().unwrap().rect),
        "the selected card is out of view in the wide window"
    );

    app.set_viewport(1280, 720, 1.0);
    settle(&mut app);

    let narrow = dock(&app);
    assert!(
        narrow.body.width < wide.body.width,
        "the dock did not get narrower"
    );
    assert!(
        card_is_inside(&narrow, narrow.cards.last().unwrap().rect),
        "the selected card is out of view after the window got narrower, the dock is scrolled by {}",
        scrolled_by(&narrow)
    );
}

#[test]
fn hovering_the_scrollbar_tells_how_to_scroll() {
    let mut app = long_chain();
    let layout = dock(&app);

    app.hover_point(Point::new(layout.body.x + 8.0, layout.body.bottom() + 4.0));

    let hint = app
        .workbench()
        .workspace
        .hover_hint
        .clone()
        .unwrap_or_default();
    for part in ["设备栏", "14 个设备", "拖动滚动条"] {
        assert!(hint.contains(part), "the hint {hint:?} lacks {part:?}");
    }
}

#[test]
fn the_modulation_ring_of_a_half_visible_knob_stays_inside_the_dock() {
    let mut app = long_chain();
    let mut found = None;
    for _ in 0..200 {
        let layout = dock(&app);
        found = layout
            .cards
            .iter()
            .flat_map(|card| card.knob_rects.iter())
            .map(|&(_, rect)| rect)
            .find(|rect| {
                let shown = rect.intersect(layout.body);
                shown.width >= 10.0 && shown.height >= 10.0 && rect.width - shown.width >= 4.0
            });
        if found.is_some() {
            break;
        }
        let at = header_point(&app);
        app.wheel_at(at, 0.0, -NOTCH);
    }
    let rect = found.expect("no knob is cut by an edge of the dock at any scroll position");
    let layout = dock(&app);
    let shown = rect.intersect(layout.body);
    let alt = Modifiers {
        alt: true,
        ..Modifiers::default()
    };

    let step = app.drag_from_to(
        shown.center(),
        Point::new(shown.center().x, shown.center().y - 30.0),
        alt,
    );

    let ghosts = &step.frame.frame.overlay.drag_ghosts;
    assert!(!ghosts.is_empty(), "the Alt-drag drew no ring");
    for command in ghosts {
        if let Some(bounds) = command.bounds(1.0) {
            assert!(
                bounds.x >= layout.body.x - 1.0 && bounds.right() <= layout.body.right() + 1.0,
                "{command:?} reaches out of the dock body {:?}",
                layout.body
            );
        }
    }
}

#[test]
fn a_crowded_chain_lets_a_wide_card_open_its_modulation_strip() {
    let mut app = long_chain();
    let layout = dock(&app);
    let device_id = app
        .vm()
        .devices
        .iter()
        .zip(layout.cards.iter())
        .find(|(_, card)| card.mod_toggle_rect.width > 0.0 && card_is_inside(&layout, card.rect))
        .map(|(dev, _)| dev.id)
        .expect("a card in view offers the modulation toggle");

    app.click_widget(device_dock::ID_DEV_MOD_TOGGLE_BASE.child(device_id));

    assert!(
        app.hit_rect(device_dock::ID_MOD_ADD_BTN_BASE.child(device_id))
            .is_some(),
        "the modulation strip did not open"
    );
}

#[test]
fn click_or_arrows_locate_a_device_without_editing_the_chain() {
    let mut app = SilentE2eApp::new();
    app.dispatch(&[V2Action::AddTrack {
        kind: TrackKindVm::Audio,
        name: Some("Chain".to_owned()),
    }]);
    let track_id = app.vm().selected_track_id;
    for _ in 0..8 {
        app.dispatch(&[V2Action::AddDevice {
            track_id,
            kind: "purloom.gain".into(),
        }]);
    }
    let order: Vec<_> = app.vm().devices.iter().map(|d| d.id).collect();
    let undo = app.studio().history().undo_len();
    app.set_viewport(1440, 900, 1.0);
    settle(&mut app);
    assert_eq!(order.len(), 8);
    app.click_widget(device_dock::ID_RACK_JUMP_BASE.child(order[0]));
    settle(&mut app);
    assert_eq!(app.vm().selected_device_id, order[0]);
    assert!(card_is_inside(&dock(&app), dock(&app).cards[0].rect));
    assert!(app.hit_rect(device_dock::ID_RACK_PREV).is_none());
    assert_eq!(
        app.workbench().focused_widget(),
        Some(device_dock::ID_RACK_POSITION)
    );
    app.set_viewport(960, 600, 1.0);
    settle(&mut app);
    assert!(app
        .hit_rect(device_dock::ID_RACK_JUMP_BASE.child(order[0]))
        .is_none());
    app.click_widget(device_dock::ID_RACK_NEXT);
    settle(&mut app);
    assert_eq!(app.vm().selected_device_id, order[1]);
    assert_eq!(
        app.workbench().focused_widget(),
        Some(device_dock::ID_RACK_POSITION)
    );
    let right = InputEvent::Key {
        key: Key::Right,
        mods: Modifiers::default(),
    };
    app.tick_events(&[right; 8]);
    settle(&mut app);
    assert_eq!(app.vm().selected_device_id, order[7]);
    assert!(app.hit_rect(device_dock::ID_RACK_NEXT).is_none());
    assert!(card_is_inside(&dock(&app), dock(&app).cards[7].rect));
    app.press_key(Key::Delete, Modifiers::default());
    app.press_key(Key::Left, Modifiers::default());
    settle(&mut app);
    assert_eq!(app.vm().selected_device_id, order[6]);
    assert_eq!(app.vm().selected_track_id, track_id);
    assert_eq!(
        app.vm().devices.iter().map(|d| d.id).collect::<Vec<_>>(),
        order
    );
    assert_eq!(app.studio().history().undo_len(), undo);
}

#[test]
fn unsupported_and_bypassed_devices_have_no_active_conversion_control() {
    let mut app = SilentE2eApp::new();
    app.set_viewport(1440, 900, 1.0);
    app.dispatch(&[V2Action::AddTrack {
        kind: TrackKindVm::Midi,
        name: Some("Layer".to_owned()),
    }]);
    let track_id = app.vm().selected_track_id;
    app.dispatch(&[V2Action::AddDevice {
        track_id,
        kind: "purloom.wavetable-synth".into(),
    }]);
    app.click_widget(device_dock::ID_DOCK_LANES_TOGGLE);
    app.tick();
    let can_convert = |app: &SilentE2eApp| {
        app.hit_stack()
            .get(device_dock::ID_DOCK_ADD_PARALLEL_LANE)
            .unwrap()
            .sense
            .contains(Sense::CLICK)
    };
    assert!(!can_convert(&app));
    let undo = app.studio().history().undo_len();
    app.click_point(dock(&app).parallel_add_btn.center());
    assert_eq!(app.studio().history().undo_len(), undo);
    app.dispatch(&[V2Action::AddDevice {
        track_id,
        kind: "purloom.gain".into(),
    }]);
    let gain = app.vm().devices.last().unwrap().id;
    app.dispatch(&[V2Action::SelectDevice(gain)]);
    settle(&mut app);
    assert!(can_convert(&app));
    app.click_widget(device_dock::ID_DEV_BYPASS_BASE.child(gain));
    app.tick();
    assert!(!can_convert(&app));
    app.click_point(dock(&app).parallel_add_btn.center());
    app.tick();
    assert_eq!(app.vm().devices.len(), 2);
    assert!(app.vm().devices.iter().all(|d| d.container.is_none()));
    assert_eq!(app.studio().history().undo_len(), undo + 2);
}

#[test]
fn a_two_column_card_still_has_a_readable_name_and_a_preset_menu() {
    let mut app = SilentE2eApp::new();
    app.set_viewport(960, 600, 1.0);
    app.dispatch(&[V2Action::AddTrack {
        kind: TrackKindVm::Audio,
        name: Some("Side".to_owned()),
    }]);
    let track_id = app.vm().selected_track_id;
    app.dispatch(&[V2Action::AddDevice {
        track_id,
        kind: "purloom.compressor".into(),
    }]);
    app.tick();
    let layout = dock(&app);
    let card = &layout.cards[0];
    let did = card.device_id;
    for base in [
        device_dock::ID_DEV_PRESET_BASE,
        device_dock::ID_DEV_ALL_PARAMS_BASE,
        device_dock::ID_DEV_GRAPH_TOGGLE_BASE,
        device_dock::ID_DEV_MOD_TOGGLE_BASE,
    ] {
        assert!(
            app.hit_rect(base.child(did)).is_some(),
            "missing {base:?} in compact card"
        );
    }
    let label_width = card.preset_rect.x - card.bypass_dot.right() - 8.0;
    assert!(
        label_width >= 80.0,
        "not enough room to label Compressor: {label_width}"
    );
    assert!(!card.preset_rect.intersects(card.all_params_rect));
    assert!(!card.all_params_rect.intersects(card.graph_toggle_rect));
    assert!(!card.graph_toggle_rect.intersects(card.mod_toggle_rect));
}

#[test]
fn chain_gap_inserts_exactly_once_and_cancel_preserves_identity() {
    for (count, at) in [(2, 1), (2, 0), (2, 2), (0, 0)] {
        let mut app = app_with_devices(count);
        if count == 0 && app.hit_stack().get(inspector::ID_ADD_DEVICE).is_some() {
            app.click_widget(purloom_features::footer::ID_TOGGLE_LEFT);
        }
        let devices = |app: &SilentE2eApp| {
            app.vm()
                .devices
                .iter()
                .map(|dev| dev.id)
                .collect::<Vec<_>>()
        };
        let before = devices(&app);
        let gap = device_dock::ID_DEV_CHAIN_INSERT_BASE.child(at as u64);
        let choice = WidgetId::named("shell.popover.item").child(4);
        app.click_widget(gap);
        assert!(app.hit_stack().get(choice).is_some());
        app.press_key(Key::Escape, Modifiers::default());
        assert!(app.hit_stack().get(choice).is_none());
        assert_eq!(devices(&app), before);
        app.click_widget(gap);
        app.click_widget(choice);
        let mut expected = before.clone();
        expected.insert(at, app.vm().selected_device_id);
        assert_eq!(devices(&app), expected);
        assert!(app.vm().devices[at].name.contains("EQ"));
        app.dispatch(&[V2Action::Undo]);
        assert_eq!(devices(&app), before);
    }
}

#[test]
fn browser_drop_obeys_the_chain_gap_and_rejects_a_stale_target() {
    use purloom_features::{footer, sidebar};
    let mut app = app_with_devices(2);
    let original = app.vm().devices.iter().map(|d| d.id).collect::<Vec<_>>();
    app.click_widget(sidebar::ID_SEARCH);
    app.type_text("Chorus");
    let id = app
        .vm()
        .browser_items
        .iter()
        .find(|item| item.entry_key == "fx:purloom.chorus:1")
        .unwrap()
        .id;
    app.click_widget(footer::ID_TOGGLE_RIGHT);
    assert!(app.hit_rect(sidebar::ID_SEARCH).is_none());
    app.click_widget(footer::ID_TOGGLE_RIGHT);
    assert_eq!(app.vm().browser_query, "Chorus");
    let from = app.require_hit(sidebar::ID_ITEM_BASE.child(id)).center();
    let to = app
        .require_hit(device_dock::ID_DEV_CHAIN_INSERT_BASE.child(1))
        .center();
    let history = app.studio().history().undo_len();
    let actions = app
        .drag_from_to(from, to, Modifiers::default())
        .frame
        .actions;
    assert_eq!(app.vm().devices.len(), 3);
    assert_eq!(app.vm().devices[2].id, original[1]);
    assert!(app.vm().devices[1].name.contains("Chorus"));
    assert_eq!(app.studio().history().undo_len(), history + 1);
    app.dispatch(&actions);
    assert_eq!(app.studio().history().undo_len(), history + 1);
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(
        app.vm().devices.iter().map(|d| d.id).collect::<Vec<_>>(),
        original
    );
    let track = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.id != app.vm().selected_track_id)
        .unwrap()
        .id;
    app.dispatch(&[V2Action::SelectTrack(track)]);
    let other = app.vm().devices.clone();
    app.dispatch(&actions);
    assert_eq!(app.vm().devices, other);
    assert_eq!(app.studio().history().undo_len(), history);
}

#[test]
fn gain_readouts_edit_the_same_track_and_undo_one_change_at_a_time() {
    use purloom_features::{arranger, footer, mixer};
    let mut app = SilentE2eApp::new();
    let tid = app
        .vm()
        .tracks
        .iter()
        .find(|tr| app.hit_rect(arranger::ID_GAIN_BASE.child(tr.id)).is_some())
        .unwrap()
        .id;
    let gain = |app: &SilentE2eApp| {
        app.vm()
            .tracks
            .iter()
            .find(|t| t.id == tid)
            .unwrap()
            .gain_db
    };
    let before = gain(&app);
    app.click_widget(arranger::ID_TRACK_BASE.child(tid));
    app.click_widget(inspector::ID_TAB_TRACK);
    let field = inspector::ID_INSP_GAIN_BASE.child(tid);
    app.click_widget(field);
    app.type_text("-12.3");
    app.press_key(Key::Enter, Modifiers::default());
    app.tick();
    assert!(
        (gain(&app) + 12.3).abs() < 0.01,
        "inspector gain {}",
        gain(&app)
    );
    assert_eq!(app.workbench().focused_widget(), Some(field));
    let stored = app
        .studio()
        .project()
        .track(purloom_core::TrackId(tid))
        .unwrap()
        .mix
        .gain;
    assert!((stored as f64 - 10f64.powf(-12.3 / 20.)).abs() < 0.0001);
    app.click_widget(footer::ID_VIEW_MIX);
    let value = mixer::ID_MIX_GAIN_BASE.child(tid);
    app.click_widget(value);
    app.type_text("-31.6");
    app.press_key(Key::Escape, Modifiers::default());
    assert_eq!(app.workbench().focused_widget(), Some(value));
    assert!((gain(&app) + 12.3).abs() < 0.01);
    app.press_key(
        Key::Up,
        Modifiers {
            shift: true,
            ..Default::default()
        },
    );
    assert!((gain(&app) + 12.2).abs() < 0.01);
    let p = app.require_hit(value).center();
    app.wheel_at(p, 0., -NOTCH);
    assert!(
        (gain(&app) + 13.2).abs() < 0.01,
        "wheel gain {}",
        gain(&app)
    );
    for expected in [-12.2, -12.3, before] {
        app.dispatch(&[V2Action::Undo]);
        assert!(
            (gain(&app) - expected).abs() < 0.01,
            "undo gain {} expected {expected}",
            gain(&app)
        );
    }
}
