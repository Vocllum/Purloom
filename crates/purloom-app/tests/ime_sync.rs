use purloom_app::{ImeCall, ImeSync};
use purloom_gfx::{Point, Rect};
use purloom_ui::{Event, ImeRequest, Modifiers, TextField, TextSystem, Ui, WidgetId};

type Area = (f32, f32, f32, f32);

fn request_by(name: &str, area: Area) -> Option<ImeRequest> {
    let area = Rect::new(area.0, area.1, area.2, area.3);
    Some(ImeRequest {
        area,
        field: WidgetId::new(name),
    })
}

fn request(area: Area) -> Option<ImeRequest> {
    request_by("field", area)
}

fn area(x: i32, y: i32, w: u32, h: u32) -> ImeCall {
    ImeCall::Area { x, y, w, h }
}

fn placed(area: Area, scale: f64) -> Vec<ImeCall> {
    let mut sync = ImeSync::default();
    let calls = sync.step(request(area), scale);
    let repeat = sync.step(request(area), scale);
    assert_eq!(repeat, [], "a repeat changes nothing");
    calls
}

#[test]
fn the_first_request_allows_the_input_method_and_then_places_it_in_physical_pixels() {
    let at = (10.3, 20.6, 1.0, 18.0);
    let table = [
        (1.0, area(10, 21, 1, 18)),
        (1.25, area(13, 26, 1, 23)),
        (1.5, area(15, 31, 2, 27)),
        (2.0, area(21, 41, 2, 36)),
    ];
    for (scale, call) in table {
        let calls = placed(at, scale);
        assert_eq!(calls, [ImeCall::Allow(true), call], "scale {scale}");
    }
}

#[test]
fn a_moved_or_rescaled_request_places_again_and_losing_it_disallows_once() {
    let mut sync = ImeSync::default();
    let (first, moved) = ((10.0, 10.0, 1.0, 18.0), (40.0, 12.0, 1.0, 20.0));
    assert_eq!(sync.step(None, 1.0), []);
    sync.step(request(first), 1.0);
    assert_eq!(sync.step(request(moved), 1.0), [area(40, 12, 1, 20)]);
    assert_eq!(sync.step(None, 1.0), [ImeCall::Allow(false)]);
    assert_eq!(sync.step(None, 1.0), []);
    let again = [ImeCall::Allow(true), area(10, 10, 1, 18)];
    assert_eq!(sync.step(request(first), 1.0), again);
    assert_eq!(sync.step(request(first), 2.0), [area(20, 20, 2, 36)]);
    assert_eq!(sync.step(request((10.1, 10.2, 1.1, 18.1)), 2.0), []);
    let restart = [
        ImeCall::Allow(false),
        ImeCall::Allow(true),
        area(20, 20, 2, 36),
    ];
    assert_eq!(sync.step(request_by("other", first), 2.0), restart);
}

#[test]
fn hostile_numbers_never_panic_and_stay_far_enough_from_the_i32_limits_to_add_up() {
    let (big, sane) = (f32::MAX, (10.0, 20.0, 1.0, 18.0));
    let (nan, inf, ninf) = (f32::NAN, f32::INFINITY, f32::NEG_INFINITY);
    let (low, high) = (-(1 << 29), 1 << 29);
    let (max, ok) = (1 << 29, area(10, 20, 1, 18));
    let table = [
        ((nan, nan, nan, nan), 1.0, area(0, 0, 0, 0)),
        ((inf, ninf, inf, -1.0), 1.0, area(high, low, max, 0)),
        ((big, -big, big, big), 2.0, area(high, low, max, max)),
        ((-0.4, 0.4, -5.0, 18.0), 1.0, area(0, 0, 0, 18)),
        (sane, f64::NAN, ok),
        (sane, 0.0, ok),
        (sane, -2.0, ok),
        (sane, f64::INFINITY, ok),
        (sane, f64::MAX, area(high, high, max, max)),
    ];
    for (rect, scale, call) in table {
        let calls = placed(rect, scale);
        assert_eq!(calls, [ImeCall::Allow(true), call], "{rect:?} at {scale}");
        let ImeCall::Area { x, y, w, h } = call else {
            panic!("an area");
        };
        assert!(x.checked_add(w as i32).is_some() && y.checked_add(h as i32).is_some());
    }
}

#[test]
fn a_field_that_takes_the_focus_from_another_restarts_the_input_method() {
    let ids = [WidgetId::new("above"), WidgetId::new("below")];
    let rects = [
        Rect::new(10.0, 10.0, 160.0, 28.0),
        Rect::new(10.0, 50.0, 160.0, 28.0),
    ];
    let mut fields = [TextField::new("a"), TextField::new("b")];
    let (mut ui, mut sync) = (Ui::new(TextSystem::bundled()), ImeSync::default());
    let mut frame = |events: &[Event]| {
        ui.begin_frame(200, 90, 0.0, events);
        for ((id, rect), field) in ids.iter().zip(rects).zip(fields.iter_mut()) {
            ui.text_field(*id, rect, field);
        }
        ui.end_frame();
        sync.step(ui.ime_request(), 1.0)
    };
    let press = |y: f32| Event::PointerPressed {
        at: Point::new(20.0, y),
        modifiers: Modifiers::default(),
    };
    assert_eq!(frame(&[]), []);
    let first = [ImeCall::Allow(true), area(18, 15, 1, 18)];
    assert_eq!(frame(&[press(24.0)]), first);
    let restart = [
        ImeCall::Allow(false),
        ImeCall::Allow(true),
        area(18, 55, 1, 18),
    ];
    assert_eq!(frame(&[press(64.0)]), restart);
    assert_eq!(frame(&[press(64.0)]), []);
}
