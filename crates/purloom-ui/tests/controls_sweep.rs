use purloom_gfx::{rasterize, Command, Point, Rect};
use purloom_ui::theme::TRACK_DRUMS;
use purloom_ui::Icon::{self, *};
use purloom_ui::{Axis, Event, Modifiers, Scroll, Slider, TextSystem, Ui, WidgetId};

mod widget_rig;
use widget_rig::scroll_at;

const NAN: f32 = f32::NAN;
const INF: f32 = f32::INFINITY;
const BIG: f32 = f32::MAX;
const ORIGINS: [f32; 6] = [0.0, 10.5, -300.0, 1.0e12, NAN, -INF];
const SIZES: [f32; 14] = [
    0.0, 0.5, 1.0, 3.0, 11.0, 24.0, 143.0, 4096.0, -1.0, 1.0e13, BIG, NAN, INF, -INF,
];
const GLYPH_SIZES: [f32; 8] = [0.0, 1.0, 11.0, 24.0, 4096.0, 1.0e13, NAN, INF];
const SCALES: [f32; 4] = [1.0, 1.25, 1.5, 2.0];
const METRICS: [[f32; 3]; 8] = [
    [1000.0, 100.0, 0.0],
    [1000.0, 100.0, 450.0],
    [1000.0, 100.0, 5000.0],
    [50.0, 100.0, -3.0],
    [NAN, 10.0, 3.0],
    [INF, 1.0, 1.0],
    [1.0e13, 1.0e13, 1.0e12],
    [BIG, NAN, -INF],
];
const VALUES: [f32; 5] = [0.5, NAN, 2.0, -INF, 1.0e-38];
const SHAPES: [Icon; 4] = [Stop, Plus, Minus, Close];
const GLYPHS: [Icon; 5] = [Play, ArrowUp, ArrowDown, ArrowLeft, ArrowRight];
const BASE: WidgetId = WidgetId::new("sweep");

fn slider(value: f32, default: f32, bipolar: bool) -> Slider {
    Slider {
        value,
        default,
        bipolar,
        color: TRACK_DRUMS,
    }
}

fn rects(sizes: &[f32]) -> Vec<Rect> {
    let mut all = Vec::new();
    for (&x, &y) in ORIGINS
        .iter()
        .flat_map(|x| ORIGINS.iter().map(move |y| (x, y)))
    {
        all.extend(
            sizes
                .iter()
                .flat_map(|&w| sizes.iter().map(move |&h| Rect::new(x, y, w, h))),
        );
    }
    all
}

fn finite(command: &Command) -> bool {
    let all = |values: &[f32]| values.iter().all(|value| value.is_finite());
    match command {
        Command::Rect { rect, radius, .. } | Command::Gradient { rect, radius, .. } => {
            all(&[rect.x, rect.y, rect.width, rect.height, *radius])
        }
        Command::Line { from, to, .. } => all(&[from.x, from.y, to.x, to.y]),
        Command::PushClip(rect) => all(&[rect.x, rect.y, rect.width, rect.height]),
        other => {
            let text = format!("{other:?}");
            !text.contains("NaN") && !text.contains("inf")
        }
    }
}

fn gestures(rect: Rect) -> [Vec<Event>; 8] {
    let tame = |value: f32| {
        if value.is_nan() {
            0.0
        } else {
            value.clamp(-1.0e12, 1.0e12)
        }
    };
    let at = Point::new(
        tame(rect.x) + tame(rect.width).max(0.0) / 2.0,
        tame(rect.y) + tame(rect.height).max(0.0) / 2.0,
    );
    let away = Point::new(at.x + 7.0, at.y + 7.0);
    let plain = Modifiers::default();
    let shift = Modifiers {
        shift: true,
        ..plain
    };
    let press = |modifiers| Event::PointerPressed { at, modifiers };
    let wheel = |lines: f32, modifiers| Event::Wheel {
        at,
        dx: lines,
        dy: lines,
        modifiers,
    };
    [
        vec![],
        vec![press(plain)],
        vec![Event::PointerMoved(away), wheel(1.0, shift)],
        vec![Event::PointerReleased { at: away }],
        vec![press(shift), Event::PointerReleased { at }, press(shift)],
        vec![Event::PointerMoved(away), Event::Focus(false)],
        vec![wheel(-3.0, plain)],
        vec![
            press(plain),
            Event::PointerMoved(Point::new(NAN, 0.0)),
            Event::PointerMoved(Point::new(INF, -INF)),
            Event::PointerMoved(away),
            Event::PointerReleased { at },
        ],
    ]
}

fn sweep<S>(
    rects: Vec<Rect>,
    fresh: impl Fn() -> S,
    mut draw: impl FnMut(&mut Ui, Rect, &mut S, usize),
) {
    let mut ui = Ui::new(TextSystem::bundled());
    let (mut run, mut frame) = (0, 0);
    for rect in rects {
        for scale in SCALES {
            ui.set_scale(scale);
            let mut state = fresh();
            for events in gestures(rect) {
                ui.begin_frame(64, 64, frame as f64, &events);
                draw(&mut ui, rect, &mut state, run);
                let scene = ui.end_frame();
                frame += 1;
                let ok = scene.scale() == scale && scene.commands().iter().all(finite);
                assert!(ok, "{rect:?} at {scale}");
                if frame % 1500 == 0 {
                    assert!(rasterize(&scene).is_ok(), "{rect:?} at {scale}");
                }
            }
            run += 1;
        }
    }
}

#[derive(Clone, Copy)]
enum Part {
    Bar { metric: usize, axis: Axis },
    Slide { value: usize, bipolar: bool },
    Icon(Icon),
}

#[test]
fn controls_are_total_on_hostile_rectangles_values_gestures_and_scales() {
    let bars = (0..METRICS.len()).flat_map(|metric| {
        [Axis::Horizontal, Axis::Vertical].map(|axis| Part::Bar { metric, axis })
    });
    let slides = (0..VALUES.len())
        .flat_map(|value| [false, true].map(|bipolar| Part::Slide { value, bipolar }));
    let parts: Vec<Part> = bars.chain(slides).chain(SHAPES.map(Part::Icon)).collect();
    let fresh = || -> Vec<Scroll> {
        let start = |part: &Part| match part {
            Part::Bar { metric, .. } => scroll_at(METRICS[*metric][2]),
            _ => Scroll::default(),
        };
        parts.iter().map(start).collect()
    };
    sweep(rects(&SIZES), fresh, |ui, rect, scrolls, run| {
        for turn in 0..parts.len() {
            let index = (run + turn) % parts.len();
            let id = BASE.child(index as u64);
            match parts[index] {
                Part::Bar { metric, axis } => {
                    let [content, viewport, _] = METRICS[metric];
                    let scroll = &mut scrolls[index];
                    let seen = ui.scrollbar(id, rect, axis, content, viewport, scroll);
                    let sound = scroll.offset.is_finite() && scroll.offset >= 0.0;
                    assert!(sound && seen.changed.is_none_or(f32::is_finite), "{rect:?}");
                }
                Part::Slide { value, bipolar } => {
                    let default = VALUES[(value + 1) % VALUES.len()];
                    let seen = ui.slider(id, rect, &slider(VALUES[value], default, bipolar));
                    assert!(seen.changed.is_none_or(f32::is_finite), "{rect:?}");
                }
                Part::Icon(icon) => {
                    ui.icon_button(id, rect, icon);
                }
            }
        }
    });
}

#[test]
fn glyph_icons_are_total_on_hostile_rectangles_gestures_and_scales() {
    sweep(
        rects(&GLYPH_SIZES),
        || (),
        |ui, rect, (), run| {
            ui.icon_button(BASE, rect, GLYPHS[run % GLYPHS.len()]);
        },
    );
}

#[test]
fn a_button_keeps_returning_on_nan_rectangles_with_huge_extents() {
    let huge = 1.0e12;
    let rects = [
        Rect::new(NAN, NAN, huge, huge),
        Rect::new(NAN, 0.0, huge, 28.0),
        Rect::new(0.0, NAN, 28.0, huge),
    ];
    let mut ui = Ui::new(TextSystem::bundled());
    for (index, rect) in rects.into_iter().enumerate() {
        ui.begin_frame(64, 64, index as f64, &[]);
        ui.button(BASE.child(index as u64), rect, "Play");
        ui.end_frame();
    }
}

#[test]
fn the_hit_regions_of_every_control_are_cut_by_the_clip() {
    let (bar, track, button) = (
        Rect::new(0.0, 0.0, 100.0, 12.0),
        Rect::new(0.0, 20.0, 100.0, 20.0),
        Rect::new(0.0, 50.0, 100.0, 28.0),
    );
    let mut ui = Ui::new(TextSystem::bundled());
    let mut draw = |events: &[Event]| {
        ui.begin_frame(200, 100, 0.0, events);
        ui.push_clip(Rect::new(0.0, 0.0, 50.0, 100.0));
        let mut scroll = scroll_at(0.0);
        let first = ui.scrollbar(BASE, bar, Axis::Horizontal, 400.0, 100.0, &mut scroll);
        let second = ui.slider(BASE.child(10), track, &slider(0.5, 0.5, false));
        let third = ui.icon_button(BASE.child(11), button, Stop);
        ui.pop_clip();
        ui.end_frame();
        [first.active, second.active, third.active]
    };
    draw(&[]);
    for (index, y) in [6.0, 30.0, 64.0].into_iter().enumerate() {
        let press = |x: f32| Event::PointerPressed {
            at: Point::new(x, y),
            modifiers: Modifiers::default(),
        };
        assert_eq!(draw(&[press(75.0)]), [false; 3]);
        assert_eq!(draw(&[press(25.0)]), [0, 1, 2].map(|slot| slot == index));
        draw(&[Event::PointerReleased {
            at: Point::new(25.0, y),
        }]);
    }
}
