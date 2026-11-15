use purloom_gfx::{Point, Rect};
use purloom_ui::{
    offset_at, thumb_span, wheel_offset, Axis, Event, Modifiers, Response, Scroll, WidgetId,
    SCROLL_LINE_PIXELS as LINE,
};

mod common;
mod widget_rig;
use common::SplitMix64;
use widget_rig::{scroll_at, Rig};

const NAN: f32 = f32::NAN;
const INF: f32 = f32::INFINITY;
const BIG: f32 = f32::MAX;
const WILD: [f32; 13] = [
    0.0, 0.5, 24.0, 143.0, 4096.0, -1.0, -143.5, 1.0e13, BIG, -BIG, NAN, INF, -INF,
];
const AXES: [Axis; 2] = [Axis::Horizontal, Axis::Vertical];
const ID: WidgetId = WidgetId::new("bar");
const DRAGS: [(&str, &[f32]); 5] = [
    ("down100 | move124 | move148 up148", &[288.0, 384.0, 480.0]),
    (
        "down100 move516 | move416 | move196 | up196",
        &[768.0, 768.0, 672.0, 672.0],
    ),
    (
        "down100 move124 | lose | move150 up150 | down100 move124",
        &[384.0, 288.0, 288.0, 384.0],
    ),
    ("down100 move124 lose", &[288.0]),
    ("down100 | nan | up100 | wheel100/NaN/NaN", &[288.0; 4]),
];
const SAME_FRAME: [(&str, &[f32]); 5] = [
    (
        "down100 move124 | up124 down124 | move148",
        &[384.0, 384.0, 480.0],
    ),
    ("down100 up100 down100 | move124", &[288.0, 384.0]),
    ("down100 move124 | move130 up130 down240", &[384.0, 664.0]),
    ("down100 move124 | down240", &[384.0, 544.0]),
    ("down100 move124 | lose wheel10/0/-1", &[384.0, 328.0]),
];
const SPLITS: [(&str, &[f32]); 4] = [
    ("down100 | move124 | up124", &[288.0, 384.0, 384.0]),
    ("down100 | move124 up124", &[288.0, 384.0]),
    ("down100 move124 | up124", &[384.0, 384.0]),
    ("down100 move124 up124", &[384.0]),
];
const PAGES: &str =
    "down100 up100 | down240 up240 | down20 up20 | down240 up240 | down250 up250 | down20 lose";
const WHEELS: &str = "wheel100/0/-2 | wheel10/0/1 | wheel10/0/100 | wheel10/0/-100 | wheel300/0/1";

fn naive(content: f64, viewport: f64, offset: f64, track: f64) -> (f64, f64) {
    if content <= viewport {
        return (0.0, track);
    }
    let length = (track * viewport / content).clamp(24.0_f64.min(track), track);
    let range = content - viewport;
    ((track - length) * offset.clamp(0.0, range) / range, length)
}

#[test]
fn the_thumb_matches_a_naive_oracle_and_the_drag_mapping_round_trips() {
    let mut random = SplitMix64(0x5C01);
    let mut draw = |scale: f64, shift: f64| {
        ((random.word() >> 11) as f64 / (1u64 << 53) as f64 * scale + shift) as f32
    };
    let near = |a: f32, b: f64| (f64::from(a) - b).abs() <= 1.0e-3;
    for case in 0..4000 {
        let (c, v, o) = (draw(4000.0, 1.0), draw(5000.0, 0.0), draw(5000.0, -500.0));
        let t = draw(600.0, 0.0) * f32::from(case % 50 != 0);
        let (s, l) = thumb_span(c, v, o, t);
        let (ws, wl) = naive(c.into(), v.into(), o.into(), t.into());
        let r = (c - v).max(0.0);
        let end = thumb_span(c, v, r, t).0 + l;
        assert!(near(s, ws) && near(l, wl), "{case}");
        assert!(s >= 0.0 && s + l <= t + 1.0e-3, "{case}");
        assert!(
            l >= 24.0_f32.min(t) - 1.0e-3 && near(end, t.into()),
            "{case}"
        );
        assert_eq!(thumb_span(c, v, 0.0, t).0, 0.0, "{case}");
        if t - l >= 1.0 {
            let d = (t - l) * draw(1.0, 0.0);
            let err = (offset_at(c, v, t, s) - o.clamp(0.0, r)).abs();
            let at = offset_at(c, v, t, d);
            assert!(err <= 1.0e-5 * r + 1.0e-3, "{case}");
            assert!(near(thumb_span(c, v, at, t).0, d.into()), "{case}");
        }
    }
}

#[test]
fn hand_computed_thumbs_wheel_steps_and_hostile_numbers() {
    assert_eq!(thumb_span(1024.0, 256.0, 384.0, 256.0), (96.0, 64.0));
    assert_eq!(offset_at(1024.0, 256.0, 256.0, 96.0), 384.0);
    assert_eq!(thumb_span(100.0, 256.0, 40.0, 200.0), (0.0, 200.0));
    assert_eq!(thumb_span(1.0e5, 100.0, 1.0e5, 200.0).1, 24.0);
    let step = |lines: f32| wheel_offset(1024.0, 256.0, 300.0, lines);
    let steps = [step(-2.0), step(1.0), step(10.0), step(-20.0)];
    assert_eq!(steps, [300.0 + 2.0 * LINE, 300.0 - LINE, 0.0, 768.0]);
    let n = WILD.len();
    for i in 0..n.pow(4) {
        let [c, v, o, t] = [1, n, n * n, n.pow(3)].map(|step| WILD[i / step % n]);
        let (s, l) = thumb_span(c, v, o, t);
        let all = [s, l, offset_at(c, v, t, o), wheel_offset(c, v, o, t)];
        assert!(
            all.iter().all(|x| (0.0..=1.0e12 * 1.000_001).contains(x)),
            "{i}"
        );
    }
}

struct Bar {
    rig: Rig,
    axis: Axis,
    scroll: Scroll,
    content: f32,
}

impl Bar {
    fn unplayed(axis: Axis, offset: f32) -> Self {
        Self {
            rig: Rig::new(along(axis)),
            axis,
            scroll: scroll_at(offset),
            content: 1024.0,
        }
    }

    fn new(axis: Axis, offset: f32) -> Self {
        let mut bar = Self::unplayed(axis, offset);
        bar.play("");
        bar
    }

    fn play(&mut self, script: &str) -> Response {
        let Self {
            rig,
            axis,
            scroll,
            content,
        } = self;
        rig.play(script, |ui| show(ui, *axis, *content, scroll))
    }

    fn play_events(&mut self, input: &[Event]) -> Response {
        let Self {
            rig,
            axis,
            scroll,
            content,
        } = self;
        rig.play_events(input, |ui| show(ui, *axis, *content, scroll))
    }
}

fn along(axis: Axis) -> fn(f32) -> Point {
    match axis {
        Axis::Horizontal => |x| Point::new(x, 6.0),
        Axis::Vertical => |x| Point::new(6.0, x),
    }
}

fn show(ui: &mut purloom_ui::Ui, axis: Axis, content: f32, scroll: &mut Scroll) -> Response {
    let bars = [
        Rect::new(0.0, 0.0, 256.0, 12.0),
        Rect::new(0.0, 0.0, 12.0, 256.0),
    ];
    ui.scrollbar(ID, bars[axis as usize], axis, content, 256.0, scroll)
}

fn walk(axis: Axis, script: &str) -> (Bar, Vec<f32>) {
    let mut bar = Bar::new(axis, 288.0);
    let offsets = script
        .split('|')
        .map(|frame| {
            bar.play(frame);
            bar.scroll.offset
        })
        .collect();
    (bar, offsets)
}

fn walks(script: &str, want: &[f32]) {
    for axis in AXES {
        assert_eq!(walk(axis, script).1, want, "{axis:?}: {script}");
    }
}

#[test]
fn the_offset_follows_drags_pages_and_wheel_lines() {
    for (script, want) in DRAGS {
        walks(script, want);
    }
    walks(PAGES, &[288.0, 544.0, 288.0, 544.0, 768.0, 768.0]);
    walks(
        WHEELS,
        &[288.0 + 2.0 * LINE, 288.0 + LINE, 0.0, 768.0, 768.0],
    );
    let sideways = |axis| Bar::new(axis, 288.0).play("wheel10/-1/0").changed;
    assert_eq!(
        (sideways(Axis::Horizontal), sideways(Axis::Vertical)),
        (Some(288.0 + LINE), None)
    );
}

#[test]
fn the_response_reports_the_gesture_and_the_new_offset() {
    let mut bar = Bar::new(Axis::Vertical, 288.0);
    assert!(bar.play("move100").hovered && !bar.play("move300").hovered);
    let begun = bar.play("down100");
    assert!(begun.active && begun.drag_started && begun.changed.is_none());
    let dragged = bar.play("move124");
    assert!(dragged.active && !dragged.drag_started && dragged.changed == Some(384.0));
    let ended = bar.play("up124");
    assert!(ended.drag_ended && !ended.active && ended.changed.is_none());
    bar.play("down100 move110");
    let lost = bar.play("lose");
    assert!(lost.drag_cancelled && !lost.drag_ended && !lost.active);
    assert_eq!(lost.changed, Some(384.0));
    let page = bar.play("down240");
    assert!(page.active && !page.drag_started && page.changed == Some(640.0));
}

#[test]
fn the_thumb_is_drawn_where_the_geometry_puts_it_and_a_bar_that_fits_is_inert() {
    let thumbs = [
        Rect::new(72.0, 2.0, 64.0, 8.0),
        Rect::new(2.0, 72.0, 8.0, 64.0),
    ];
    for axis in AXES {
        let mut bar = Bar::new(axis, 288.0);
        let rest = bar.rig.drawn[1].1;
        assert_eq!(bar.rig.drawn[1].0, thumbs[axis as usize]);
        bar.play("move100");
        bar.play("");
        let hover = bar.rig.drawn[1].1;
        bar.play("down100");
        assert!(rest != hover && hover != bar.rig.drawn[1].1 && rest != bar.rig.drawn[1].1);
        let mut bar = Bar::new(axis, 40.0);
        bar.content = 256.0;
        for frame in ["move100", "down100", "wheel100/0/-3"] {
            assert_eq!(bar.play(frame), Response::default());
        }
        assert_eq!(
            (
                bar.scroll.offset,
                bar.rig.ui.is_dragging(),
                bar.rig.drawn.len()
            ),
            (0.0, false, 1)
        );
    }
    for (given, want) in [(5000.0, 768.0), (-3.0, 0.0), (NAN, 0.0), (INF, 768.0)] {
        let mut bar = Bar::unplayed(Axis::Vertical, given);
        let first = bar.play("");
        assert_eq!((bar.scroll.offset, first.changed), (want, None));
    }
}

#[test]
fn the_thumb_is_drawn_at_the_new_offset_in_the_frame_that_moves_it() {
    let thumb = |axis: Axis, start: f32| match axis {
        Axis::Horizontal => Rect::new(start, 2.0, 64.0, 8.0),
        Axis::Vertical => Rect::new(2.0, start, 8.0, 64.0),
    };
    for axis in AXES {
        let mut bar = Bar::new(axis, 288.0);
        bar.play("down100 move124");
        assert_eq!(bar.rig.drawn[1].0, thumb(axis, 96.0), "{axis:?}");
        bar.play("up124");
        bar.play("wheel100/0/-1");
        assert_eq!(bar.rig.drawn[1].0, thumb(axis, 106.0), "{axis:?}");
        bar.play("down10");
        assert_eq!(bar.rig.drawn[1].0, thumb(axis, 42.0), "{axis:?}");
    }
}

#[test]
fn a_wheel_line_is_forty_pixels_over_the_track_on_either_side_of_the_thumb_too() {
    for axis in AXES {
        for at in [10.0, 100.0, 240.0] {
            let mut bar = Bar::new(axis, 288.0);
            let response = bar.play(&format!("wheel{at}/0/-1"));
            let seen = (bar.scroll.offset, response.changed);
            assert_eq!(seen, (328.0, Some(328.0)), "{axis:?} {at}");
        }
    }
    assert_eq!(wheel_offset(1024.0, 256.0, 300.0, 1.0), 260.0);
}

#[test]
fn the_track_on_either_side_of_the_thumb_answers_for_the_bar() {
    for axis in AXES {
        for (at, paged) in [(10.0, 32.0), (240.0, 544.0)] {
            let mut bar = Bar::new(axis, 288.0);
            let over = bar.play(&format!("move{at}"));
            assert!(over.hovered && !over.active, "{axis:?} {at}");
            let down = bar.play(&format!("down{at}"));
            assert!(down.active && !down.drag_started, "{axis:?} {at}");
            assert_eq!(down.changed, Some(paged), "{axis:?} {at}");
            let up = bar.play(&format!("up{at}"));
            assert!(up.clicked && up.hovered && !up.active, "{axis:?} {at}");
            assert!(!up.drag_ended && up.changed.is_none(), "{axis:?} {at}");
        }
    }
}

#[test]
fn shift_refines_the_drag_the_wheel_waits_for_the_release_and_the_full_thickness_grabs() {
    for axis in AXES {
        let mut bar = Bar::new(axis, 288.0);
        bar.play("shiftdown100");
        bar.play("move124");
        assert!((bar.scroll.offset - 297.6).abs() < 1.0e-3, "{axis:?}");
        let mut bar = Bar::new(axis, 288.0);
        for across in [0.0, 0.5, 11.5] {
            let at = match axis {
                Axis::Horizontal => Point::new(100.0, across),
                Axis::Vertical => Point::new(across, 100.0),
            };
            let down = bar.play_events(&[Event::PointerPressed {
                at,
                modifiers: Modifiers::default(),
            }]);
            assert!(down.drag_started && down.active, "{axis:?} {across}");
            bar.play_events(&[Event::PointerReleased { at }]);
        }
    }
    walks(
        "down100 | wheel100/0/-3 | move124 up124",
        &[288.0, 288.0, 384.0],
    );
}

#[test]
fn the_grab_follows_the_state_at_the_end_of_the_frame_and_no_track_gesture_is_skipped() {
    for (script, want) in SAME_FRAME {
        walks(script, want);
    }
}

#[test]
fn a_press_drag_and_release_end_alike_however_the_frames_split_them() {
    for (script, want) in SPLITS {
        for axis in AXES {
            let (bar, offsets) = walk(axis, script);
            assert_eq!(offsets, want, "{axis:?}: {script}");
            assert_eq!(bar.scroll, scroll_at(384.0), "{axis:?}: {script}");
        }
    }
    let whole = Bar::new(Axis::Vertical, 288.0).play("down100 move124 up124");
    assert!(whole.drag_started && whole.drag_ended && !whole.active);
    assert_eq!(whole.changed, Some(384.0));
}

#[test]
fn a_drag_goes_on_after_a_frame_in_which_the_bar_was_inert() {
    for axis in AXES {
        let mut bar = Bar::new(axis, 288.0);
        bar.play("down100");
        bar.content = 256.0;
        assert_eq!(bar.play("move110"), Response::default(), "{axis:?}");
        bar.content = 1024.0;
        bar.play("move124");
        assert_eq!(bar.scroll.offset, 56.0, "{axis:?}");
    }
}

#[test]
fn a_cancel_puts_back_the_offset_clamped_to_the_range_the_content_has_now() {
    for axis in AXES {
        let mut bar = Bar::new(axis, 700.0);
        bar.play("down200");
        bar.content = 356.0;
        let lost = bar.play("lose");
        assert!(lost.drag_cancelled, "{axis:?}");
        assert_eq!((bar.scroll.offset, lost.changed), (100.0, None), "{axis:?}");
    }
}

#[test]
fn a_cancel_puts_back_the_offset_of_the_latest_press_not_of_the_first() {
    walks(
        "down100 move124 | up124 down124 | move148 | lose",
        &[384.0, 384.0, 480.0, 384.0],
    );
}

#[test]
fn a_cancel_after_a_release_and_a_press_in_one_frame_puts_back_the_offset_the_frame_began_with() {
    walks(
        "down100 move124 | move130 up130 down130 move140 | lose",
        &[384.0, 448.0, 384.0],
    );
}

#[test]
fn a_cancel_in_the_frame_of_a_new_press_keeps_what_an_earlier_release_ended() {
    for script in [
        "down100 move124 | up124 down124 lose",
        "down100 move124 | move130 up130 down130 lose",
        "down100 move124 | up124 down124 move140 lose",
    ] {
        walks(script, &[384.0, 384.0]);
    }
}

#[test]
fn a_scroll_rebuilt_every_frame_still_applies_the_travel_of_the_release_frame() {
    for axis in AXES {
        let mut bar = Bar::new(axis, 288.0);
        let offsets = ["down100", "move124", "move130 up130"].map(|frame| {
            bar.scroll = scroll_at(bar.scroll.offset);
            bar.play(frame);
            bar.scroll.offset
        });
        assert_eq!(offsets, [288.0, 384.0, 408.0], "{axis:?}");
    }
    walks("down100 | move124 | move130 up130", &[288.0, 384.0, 408.0]);
}

#[test]
fn a_frame_folds_two_gestures_into_one_so_some_pages_and_steps_are_lost() {
    walks("down240 up240 down240 up240", &[544.0]);
    walks("down240 up240 | down240 up240", &[544.0, 768.0]);
    walks("down240 up240 down100", &[288.0]);
    walks("wheel100/0/-1 down100", &[288.0]);
}

#[test]
fn a_page_that_cancels_the_grab_starts_from_the_offset_clamped_to_the_current_range() {
    for axis in AXES {
        let mut bar = Bar::new(axis, 700.0);
        bar.play("down200");
        bar.content = 356.0;
        let paged = bar.play("down10");
        let seen = (paged.drag_cancelled, bar.scroll.offset, paged.changed);
        assert_eq!(seen, (true, 0.0, Some(0.0)), "{axis:?}");
    }
}

#[test]
fn a_pointer_that_leaves_to_infinity_and_returns_does_not_freeze_the_drag() {
    walks(
        "down100 | move+inf | move124 | move148",
        &[288.0, 288.0, 288.0, 384.0],
    );
    walks(
        "down100 | move-inf | move124 | move148",
        &[288.0, 288.0, 288.0, 384.0],
    );
}

#[test]
fn a_scroll_rebuilt_from_its_offset_every_frame_still_follows_a_drag() {
    for axis in AXES {
        let mut bar = Bar::new(axis, 288.0);
        let offsets = ["down100", "move124", "move148", "up148"].map(|frame| {
            bar.scroll = scroll_at(bar.scroll.offset);
            bar.play(frame);
            bar.scroll.offset
        });
        assert_eq!(offsets, [288.0, 384.0, 480.0, 480.0], "{axis:?}");
    }
}

#[test]
fn the_ids_a_caller_derives_from_the_bar_id_are_not_the_track() {
    let beside = |index: usize| Rect::new(100.0, 100.0 + 40.0 * index as f32, 30.0, 30.0);
    let press = |at: Point| Event::PointerPressed {
        at,
        modifiers: Modifiers::default(),
    };
    for axis in AXES {
        let mut bar = Bar::new(axis, 288.0);
        let mut frame = |input: &[Event]| {
            let Bar {
                rig,
                axis,
                scroll,
                content,
            } = &mut bar;
            rig.play_events(input, |ui| {
                let response = show(ui, *axis, *content, scroll);
                let own = [0, 1].map(|index| ui.interact(ID.child(index), beside(index as usize)));
                (response, own)
            })
        };
        frame(&[]);
        for index in 0..2 {
            let at = beside(index).center();
            let (response, own) = frame(&[press(at)]);
            assert!(own[index].pressed, "{axis:?} {index}");
            assert_eq!(response.changed, None, "{axis:?} {index}");
            frame(&[Event::PointerReleased { at }]);
        }
        let (response, own) = frame(&[press(along(axis)(10.0))]);
        assert_eq!(response.changed, Some(32.0), "{axis:?}");
        assert!(!own[0].pressed && !own[1].pressed, "{axis:?}");
    }
}
