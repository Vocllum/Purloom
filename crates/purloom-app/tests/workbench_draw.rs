mod workbench_common;

use purloom_app::{open_workbench, Workbench};
use purloom_gfx::{Point, Rect};
use purloom_ui::timeline::{GridMode, Viewport};
use purloom_ui::SCROLL_LINE_PIXELS;
use purloom_ui::{Event, Key, Modifiers, TextSystem, Ui};
use workbench_common::{near, Scratch, FIT};

fn frame(ui: &mut Ui, workbench: &mut Workbench, events: &[Event]) -> (Viewport, GridMode) {
    ui.begin_frame(1_440, 800, 0.0, events);
    workbench.draw(ui, Rect::new(0.0, 0.0, 1_440.0, 800.0), events);
    let _ = ui.end_frame();
    let state = workbench.view_state();
    (state.viewport, state.grid)
}

fn key(key: Key) -> Event {
    let modifiers = Modifiers::default();
    Event::Key {
        key,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

fn wheel(dx: f32, dy: f32, modifiers: Modifiers) -> [Event; 2] {
    let at = Point::new(520.0, 80.0);
    let turn = Event::Wheel {
        at,
        dx,
        dy,
        modifiers,
    };
    [Event::PointerMoved(at), turn]
}

#[test]
fn a_frame_fits_the_project_and_applies_the_keys_and_the_wheel_zoom_to_the_view_state() {
    let scratch = Scratch::sample("draw");
    let mut workbench = open_workbench(scratch.path()).unwrap();
    let mut ui = Ui::new(TextSystem::bundled());
    let zoom_keys = Modifiers {
        control: true,
        alt: true,
        ..Modifiers::default()
    };
    let (fitted, grid) = frame(&mut ui, &mut workbench, &[]);
    assert_eq!(
        (fitted.left, fitted.scale, grid),
        (0.0, FIT, GridMode::DEFAULT)
    );
    let (by_key, _) = frame(&mut ui, &mut workbench, &[key(Key::Plus)]);
    assert!(near(by_key.scale, FIT * 1.2));
    assert!(near(by_key.px_to_tick(604.0), fitted.px_to_tick(604.0)));
    let (_, grid) = frame(&mut ui, &mut workbench, &[key(Key::Slash)]);
    assert!(!grid.adaptive);

    let (zoomed, _) = frame(&mut ui, &mut workbench, &wheel(0.0, 1.0, zoom_keys));
    assert!(near(zoomed.scale, FIT * 1.44));
    assert!(near(zoomed.px_to_tick(300.0), by_key.px_to_tick(300.0)));
}

#[test]
fn a_horizontal_wheel_turn_moves_the_left_edge_by_one_line_of_pixels() {
    let scratch = Scratch::sample("pan");
    let mut workbench = open_workbench(scratch.path()).unwrap();
    let mut ui = Ui::new(TextSystem::bundled());
    let (zoomed, _) = frame(&mut ui, &mut workbench, &[key(Key::Plus)]);
    let (panned, _) = frame(
        &mut ui,
        &mut workbench,
        &wheel(-1.0, 0.0, Modifiers::default()),
    );
    assert_eq!(panned.scale, zoomed.scale);
    let moved = f64::from(SCROLL_LINE_PIXELS) / zoomed.scale;
    assert!(
        near(panned.left, zoomed.left + moved),
        "{zoomed:?} {panned:?}"
    );
}

#[test]
fn the_rows_stay_scrolled_in_the_frames_after_a_wheel_turn() {
    let scratch = Scratch::sample("rows");
    let mut workbench = open_workbench(scratch.path()).unwrap();
    let mut ui = Ui::new(TextSystem::bundled());
    let area = Rect::new(0.0, 0.0, 1_440.0, 150.0);
    let mut headers = |events: &[Event]| {
        ui.begin_frame(1_440, 150, 0.0, events);
        let output = workbench.draw(&mut ui, area, events);
        let _ = ui.end_frame();
        output.headers
    };
    let top = headers(&[]);
    let turned = headers(&wheel(0.0, -1.0, Modifiers::default()));
    assert_ne!(turned, top);
    assert_eq!(headers(&[]), turned);
}
