use purloom_gfx::{Color, Command, Rect};
use purloom_ui::theme::{
    ACCENT_PLAYHEAD, BORDER_STRONG, BORDER_SUBTLE, GRID_BAR_LINE, LOOP_FILL, PLAY_START_MARK,
    RULER_BACKGROUND, SHELL_BASE, SHELL_INSET, SURFACE_CANVAS, SURFACE_PANEL, TEXT_10, TEXT_11,
    TEXT_DISABLED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use purloom_ui::timeline::{ruler, Viewport};
use purloom_ui::views::{ArrangementAction, ArrangementView, ClipLook, ClipView};
use purloom_ui::{Align, Event, TextSystem, Ui};

mod arrangement_rig;
use arrangement_rig::*;

#[test]
fn a_mark_that_rounds_onto_the_scrollbar_column_is_not_drawn() {
    let mut data = view(2, Vec::new());
    data.viewport.scale = 0.2729;
    data.playhead = Some(3840);
    data.play_start = 3840;
    let (output, scene) = Harness::new(data).draw(&[]);
    let edge = output.layout.rows.right();
    for color in [
        GRID_BAR_LINE,
        TEXT_DISABLED,
        ACCENT_PLAYHEAD,
        PLAY_START_MARK,
    ] {
        let found = rects(&scene, color);
        assert!(found.iter().all(|rect| rect.right() <= edge), "{found:?}");
    }
}

#[test]
fn a_mark_is_inside_the_timeline_when_the_column_it_rounds_to_is() {
    let columns = |left: f64| {
        let mut data = view(2, Vec::new());
        data.viewport.left = left;
        data.playhead = Some(0);
        data.play_start = 0;
        let scene = Harness::new(data).draw(&[]).1;
        let lines =
            |color| -> Vec<f32> { rects(&scene, color).iter().map(|rect| rect.x).collect() };
        [lines(ACCENT_PLAYHEAD), lines(PLAY_START_MARK)]
    };
    assert_eq!(columns(0.4), [vec![ROWS_X], vec![ROWS_X]]);
    assert_eq!(columns(0.6), [vec![], vec![]]);
}

fn panned(tracks: usize) -> ArrangementView {
    let mut data = view(tracks, Vec::new());
    data.viewport.left = 1000.0;
    data.viewport.scale = 0.5;
    data.content_ticks = 100_000.0;
    data
}

#[test]
fn a_zoom_without_a_pointer_anchors_at_the_playhead_or_else_the_play_start() {
    let mut data = panned(3);
    data.playhead = Some(1600);
    data.play_start = 2000;
    let mut harness = Harness::new(data);
    let anchor = |harness: &mut Harness| {
        let events = [wheel(500.0, 300.0, 0.0, 2.0, ZOOM), Event::PointerLeft];
        let output = harness.frame(&events);
        let Some(ArrangementAction::Zoom { anchor_px, .. }) = output.actions.first().copied()
        else {
            panic!("{:?}", output.actions);
        };
        anchor_px
    };
    assert_eq!(anchor(&mut harness), 300.0);
    harness.view.playhead = None;
    assert_eq!(anchor(&mut harness), 500.0);
}

#[test]
fn rows_scrolled_by_a_fraction_of_a_pixel_are_drawn_on_whole_pixels() {
    let mut harness = Harness::new(view(12, spread_clips(12)));
    let rows = harness.frame(&[]).layout.rows;
    let (output, scene) = harness.draw(&[scroll(rows, -0.33)]);
    assert_eq!(output.headers[0].1.y, rows.y - 13.0);
    assert!(!output.clips.is_empty());
    let clips = output.clips.iter().map(|clip| clip.1.y);
    let lines = rects(&scene, BORDER_SUBTLE).into_iter().map(|line| line.y);
    assert!(clips.chain(lines).all(|y| y.fract() == 0.0));
}

fn names(look: ClipLook, clip_name: &str, track_name: &str) -> Vec<(i32, i32, i32, Color)> {
    let named = ClipView {
        name: clip_name.to_owned(),
        look,
        ..clip(1, 0, 100, 1100)
    };
    let mut data = view(1, vec![named]);
    data.tracks[0].name = track_name.to_owned();
    glyphs_in(&Harness::new(data).draw(&[]).1, AREA)
}

#[test]
fn names_with_line_breaks_are_drawn_on_one_line() {
    for look in [ClipLook::Normal, ClipLook::Missing] {
        let flat = names(look, "a b c", "d e f");
        assert!(!flat.is_empty());
        assert_eq!(names(look, "a\nb\rc", "d\ne\rf"), flat);
        let mixed = names(look, "a \u{5d0}", "a \u{5d0}");
        assert_eq!(names(look, "a\u{2029}\u{5d0}", "a\u{2029}\u{5d0}"), mixed);
    }
}

#[test]
fn a_name_is_cut_to_its_first_256_characters_before_it_is_shaped() {
    let long = "i".repeat(5000);
    for look in [ClipLook::Normal, ClipLook::Missing] {
        let kept = names(look, &long[..256], "d");
        assert_eq!(names(look, &long, "d"), kept);
        assert_ne!(names(look, &long[..255], "d"), kept);
    }
}

#[test]
fn only_control_and_alt_together_turn_the_wheel_into_a_zoom() {
    let turn = |modifiers| {
        let event = wheel(500.0, 300.0, 0.0, -1.0, modifiers);
        Harness::new(panned(20)).frame(&[event]).actions
    };
    let rows = [ArrangementAction::ScrollRows { top_px: 40.0 }];
    let timeline = [ArrangementAction::ScrollTimeline { left_ticks: 1080.0 }];
    assert_eq!(turn(keys(false, true, false)), rows);
    assert_eq!(turn(keys(false, false, true)), rows);
    assert_eq!(turn(keys(true, true, false)), timeline);
    assert_eq!(turn(keys(true, false, true)), timeline);
}

#[test]
fn the_wheel_turns_of_one_frame_add_up_and_use_the_modifiers_the_frame_ends_with() {
    let turn = |modifiers| wheel(500.0, 300.0, 0.0, -1.0, modifiers);
    let events = [turn(PLAIN), turn(PLAIN), turn(SHIFT)];
    let actions = Harness::new(panned(20)).frame(&events).actions;
    assert_eq!(
        actions,
        [ArrangementAction::ScrollTimeline { left_ticks: 1240.0 }]
    );
}

fn name_shown(start: i64, end: i64, left: f64) -> bool {
    let mut data = view(1, vec![clip(1, 0, start, end)]);
    data.viewport.left = left;
    let scene = Harness::new(data).draw(&[]).1;
    !glyphs_in(&scene, Rect::new(ROWS_X, ROWS_Y, 300.0, 20.0)).is_empty()
}

#[test]
fn a_clip_shows_its_name_from_28_pixels_of_visible_width() {
    assert!(!name_shown(100, 127, 0.0) && name_shown(100, 128, 0.0));
    assert!(!name_shown(0, 500, 473.0) && name_shown(0, 500, 472.0));
}

#[test]
fn a_clip_name_starts_four_pixels_in_and_is_cut_four_pixels_before_the_visible_edge() {
    let name = "A very long clip name that cannot possibly fit";
    let named = ClipView {
        name: name.to_owned(),
        ..clip(1, 0, 100, 300)
    };
    let mut harness = Harness::new(view(1, vec![named]));
    let mut reference = Ui::new(TextSystem::bundled());
    for (left, from) in [(0.0, 100), (150.0, 150)] {
        for width in 20..=250 {
            harness.view.viewport.left = left;
            harness.view.clips[0].end = from + width;
            let (output, scene) = harness.draw(&[]);
            let rect = output.clips[0].1;
            let visible = rect.intersect(output.layout.rows);
            let got = glyphs_in(&scene, Rect::new(visible.x, rect.y, visible.width, 16.0));
            reference.begin_frame(1280, 720, 0.0, &[]);
            let inner = Rect::new(visible.x + 4.0, rect.y + 1.0, visible.width - 8.0, 15.0);
            reference.label(inner, name, TEXT_11, TEXT_PRIMARY, Align::Start);
            let want = glyphs_in(&reference.end_frame(), AREA);
            let want = if visible.width < 28.0 {
                Vec::new()
            } else {
                want
            };
            assert_eq!(got, want, "{left} {width}");
        }
    }
}

#[test]
fn a_ruler_label_is_drawn_only_when_it_ends_a_pixel_before_the_right_edge_of_the_timeline() {
    let data = view(1, Vec::new());
    let marks = ruler(
        Viewport {
            left: 3000.0,
            scale: 1.0,
        },
        1048.0,
        &data.meters,
    );
    let label = marks
        .iter()
        .find(|mark| mark.tick == 3840)
        .and_then(|mark| mark.label.clone());
    let width = TextSystem::bundled()
        .layout(&label.unwrap(), TEXT_10, None)
        .width();
    let mut harness = Harness::new(data);
    let right = harness.frame(&[]).layout.rows.right();
    for step in 1..=80 {
        let left = 2792.0 + f64::from(step) * 0.25;
        harness.view.viewport.left = left;
        let scene = harness.draw(&[]).1;
        let column = (ROWS_X + (3840.0 - left) as f32).round();
        let fits = column + 1.0 <= right && column + 4.0 + width <= right;
        let text = glyphs_in(&scene, Rect::new(column, 0.0, width + 8.0, 28.0));
        assert_eq!(
            text.iter().any(|glyph| glyph.3 == TEXT_SECONDARY),
            fits,
            "{left}"
        );
    }
}

fn header(gain: f32, pan: f32) -> Harness {
    let mut data = view(1, Vec::new());
    (data.tracks[0].gain, data.tracks[0].pan) = (gain, pan);
    Harness::new(data)
}

fn sliders(harness: &mut Harness, events: &[Event]) -> [Rect; 2] {
    let scene = harness.draw(events).1;
    let lower = rects(&scene, PALETTE[0]).into_iter();
    let mut fills: Vec<Rect> = lower.filter(|fill| fill.y > ROWS_Y + 30.0).collect();
    fills.sort_by(|p, q| p.x.total_cmp(&q.x));
    [fills[0], fills[1]]
}

#[test]
fn a_pan_fills_the_header_slider_from_its_centre_towards_the_side_of_the_pan() {
    let pan_fill = |pan: f32| sliders(&mut header(1.0, pan), &[])[1];
    let centre = pan_fill(0.0);
    let (left, right) = (pan_fill(-1.0), pan_fill(1.0));
    assert_eq!(centre.width, 0.0);
    assert!(left.width > 0.0 && left.right() == centre.x);
    assert!(right.width > 0.0 && right.x == centre.x);
}

#[test]
fn the_gain_slider_spans_zero_to_four_and_a_double_click_resets_gain_and_pan() {
    let gain = |value: f32| sliders(&mut header(value, 0.0), &[])[0].width;
    assert!(gain(4.0) > 0.0 && gain(4.0) == gain(1000.0));
    let mut harness = header(3.0, 0.8);
    let [loud, right] = sliders(&mut harness, &[]);
    let double = |fill: Rect| {
        let (x, y) = (fill.x + 2.0, fill.y + 2.0);
        [press(x, y), release(x, y), press(x, y), release(x, y)]
    };
    assert_eq!(sliders(&mut harness, &double(loud))[0].width, gain(1.0));
    assert_eq!(sliders(&mut harness, &double(right))[1].width, 0.0);
}

#[test]
fn the_layers_run_from_the_grid_up_to_the_playhead() {
    let mut data = view(2, vec![clip(1, 0, 100, 600), clip(2, 0, 400, 900)]);
    data.viewport.scale = 0.05;
    data.loop_range = Some((200, 500));
    (data.playhead, data.play_start) = (Some(450), 50);
    let scene = Harness::new(data).draw(&[]).1;
    let first = |found: &dyn Fn(&Command) -> bool| scene.commands().iter().position(found).unwrap();
    let rect = |wanted: Color| {
        first(&|command| matches!(command, Command::Rect { color, .. } if *color == wanted))
    };
    let body = SHELL_BASE.mix(PALETTE[0], 0.3);
    let hatch = first(&|command| matches!(command, Command::Line { .. }));
    let order = [
        rect(GRID_BAR_LINE),
        rect(body),
        hatch,
        rect(LOOP_FILL),
        rect(PLAY_START_MARK),
        rect(ACCENT_PLAYHEAD),
    ];
    assert!(order.windows(2).all(|pair| pair[0] < pair[1]), "{order:?}");
    assert!(rect(TEXT_DISABLED) < rect(ACCENT_PLAYHEAD));
}

#[test]
fn the_surfaces_and_the_separators_are_painted_region_by_region() {
    let (output, scene) = Harness::new(view(2, Vec::new())).draw(&[]);
    let layout = output.layout;
    let on = |color| rects(&scene, color);
    assert!(on(SURFACE_CANVAS).contains(&layout.rows) && on(SHELL_BASE).contains(&layout.corner));
    assert!(on(SURFACE_PANEL).contains(&layout.headers));
    assert!(on(RULER_BACKGROUND).contains(&layout.ruler));
    assert!(on(SHELL_INSET).contains(&layout.loop_bar));
    let below = |rect: Rect| Rect::new(rect.x, rect.bottom() - 1.0, rect.width, 1.0);
    assert!(on(BORDER_SUBTLE).contains(&Rect::new(219.0, 0.0, 1.0, 720.0)));
    assert!(on(BORDER_SUBTLE).contains(&below(layout.ruler)));
    assert!(on(BORDER_STRONG).contains(&below(layout.loop_bar)));
    for index in 1..=2 {
        let row = |x: f32, width: f32| {
            Rect::new(x, layout.rows.y + 72.0 * index as f32 - 1.0, width, 1.0)
        };
        assert!(on(BORDER_SUBTLE).contains(&row(layout.rows.x, layout.rows.width)));
        assert!(on(BORDER_SUBTLE).contains(&row(layout.headers.x, layout.headers.width)));
    }
}

#[test]
fn a_rectangle_far_from_the_origin_or_not_a_number_draws_without_the_text_engine_panicking() {
    for (x, y) in [(-1.0e13, 1.0e13), (3.0e9, 3.0e9), (f32::NAN, f32::INFINITY)] {
        for tracks in [0, 3] {
            let mut harness = Harness::new(view(tracks, spread_clips(tracks)));
            harness.area = Rect::new(x, y, 4000.0, 2000.0);
            let output = harness.frame(&[]);
            let drawn = output
                .clips
                .iter()
                .map(|c| c.1)
                .chain(output.headers.iter().map(|h| h.1));
            assert!(drawn.into_iter().all(finite));
        }
    }
}
