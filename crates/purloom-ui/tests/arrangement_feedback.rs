use purloom_gfx::{Color, Command, Rect};
use purloom_ui::theme::{
    ACCENT_PLAYHEAD, ACCENT_SELECTION, MISSING_FILL, SHELL_BASE, TEXT_PRIMARY,
};
use purloom_ui::views::{ClipLook, Ghost, WaveLook};
use purloom_ui::Modifiers;

mod arrangement_gesture_rig;
mod arrangement_rig;
use arrangement_gesture_rig::board;
use arrangement_rig::*;

fn ghost(track: usize, start: i64, end: i64, copy: bool) -> Ghost {
    Ghost {
        track,
        start,
        end,
        copy,
    }
}

fn r(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect::new(x, y, width, height)
}

fn edges(rect: Rect) -> [Rect; 4] {
    [
        r(rect.x, rect.y, rect.width, 1.0),
        r(rect.x, rect.bottom() - 1.0, rect.width, 1.0),
        r(rect.x, rect.y, 1.0, rect.height),
        r(rect.right() - 1.0, rect.y, 1.0, rect.height),
    ]
}

#[test]
fn a_ghost_is_the_previewed_clip_with_a_translucent_fill_and_a_half_alpha_border() {
    let mut harness = board();
    harness.view.ghosts = vec![ghost(2, 100, 300, false), ghost(3, 100, 300, true)];
    let (_, scene) = harness.draw(&[]);
    let (plain, copy) = (r(320.0, 185.0, 200.0, 66.0), r(320.0, 257.0, 200.0, 66.0));
    for (track, rect) in [(2, plain), (3, copy)] {
        assert_eq!(rects(&scene, PALETTE[track].with_alpha(0.3)), [rect]);
        assert_eq!(rects(&scene, PALETTE[track].with_alpha(0.5)), edges(rect));
    }
    let marks = rects(&scene, TEXT_PRIMARY);
    assert!(marks.contains(&r(328.0, 268.0, 8.0, 2.0)));
    assert!(marks.contains(&r(331.0, 265.0, 2.0, 8.0)));
    assert!(!marks.contains(&r(328.0, 196.0, 8.0, 2.0)));
}

#[test]
fn a_ghost_and_its_plus_mark_are_cut_at_the_rows_like_a_clip() {
    let mut harness = Harness::new(view(12, vec![clip(1, 0, 100, 500)]));
    harness.view.ghosts = vec![ghost(0, 100, 300, true)];
    harness.view.viewport.left = 112.0;
    harness.frame(&[wheel(900.0, 400.0, 0.0, -0.375, Modifiers::default())]);
    let (_, scene) = harness.draw(&[]);
    let visible = r(220.0, 38.0, 188.0, 54.0);
    assert_eq!(rects(&scene, PALETTE[0].with_alpha(0.3)), [visible]);
    let border = [r(220.0, 91.0, 188.0, 1.0), r(407.0, 38.0, 1.0, 54.0)];
    assert_eq!(rects(&scene, PALETTE[0].with_alpha(0.5)), border);
    let marks = rects(&scene, TEXT_PRIMARY);
    assert!(marks.contains(&r(220.0, 38.0, 4.0, 1.0)));
    assert!(marks.contains(&r(220.0, 38.0, 1.0, 4.0)));
}

#[test]
fn ghosts_that_are_reversed_empty_unknown_hidden_or_far_away_draw_nothing() {
    let (_, plain) = Harness::new(view(12, vec![clip(1, 0, 100, 500)])).draw(&[]);
    let mut data = view(12, vec![clip(1, 0, 100, 500)]);
    data.ghosts = vec![
        ghost(0, 300, 100, false),
        ghost(0, 100, 100, true),
        ghost(12, 100, 300, false),
        ghost(11, 100, 300, false),
        ghost(0, 9_000_000, 9_000_900, false),
        ghost(0, i64::MIN, i64::MIN + 1, true),
        ghost(1, i64::MAX - 1, i64::MAX, true),
    ];
    let (_, found) = Harness::new(data).draw(&[]);
    assert_eq!(found.commands(), plain.commands());
}

#[test]
fn a_million_ghosts_draw_exactly_the_visible_ones_wherever_they_stand_in_the_list() {
    let near = [ghost(0, 100, 300, false), ghost(1, 200, 400, true)];
    let mut data = view(4, vec![clip(1, 0, 100, 500)]);
    data.ghosts = near.to_vec();
    let (_, few) = Harness::new(data.clone()).draw(&[]);
    data.ghosts = vec![ghost(2, 5_000_000, 5_000_100, false); 1_000_000];
    data.ghosts.insert(500_000, near[0]);
    data.ghosts.push(near[1]);
    let (_, many) = Harness::new(data).draw(&[]);
    assert_eq!(many.commands(), few.commands());
}

#[test]
fn the_guide_is_a_one_pixel_line_over_the_rows_at_its_tick() {
    let guide = ACCENT_SELECTION.with_alpha(0.5);
    let mut harness = board();
    for (tick, x) in [(0, 220.0), (400, 620.0), (1047, 1267.0)] {
        harness.view.guide = Some(tick);
        let (_, scene) = harness.draw(&[]);
        assert_eq!(rects(&scene, guide), [r(x, 38.0, 1.0, 670.0)], "{tick}");
    }
    for tick in [-1, 1048, i64::MIN, i64::MAX] {
        harness.view.guide = Some(tick);
        assert!(rects(&harness.draw(&[]).1, guide).is_empty(), "{tick}");
    }
    harness.view.viewport.left = 200.0;
    harness.view.viewport.scale = 0.5;
    harness.view.guide = Some(1001);
    let (_, scene) = harness.draw(&[]);
    assert_eq!(rects(&scene, guide), [r(621.0, 38.0, 1.0, 670.0)]);
}

#[test]
fn feedback_is_drawn_above_the_clips_and_below_the_playhead() {
    let mut data = view(4, vec![clip(1, 0, 100, 500)]);
    data.ghosts = vec![ghost(0, 150, 350, false)];
    (data.guide, data.playhead) = (Some(400), Some(300));
    let mut harness = Harness::new(data);
    harness.draw(&[press(900.0, 150.0)]);
    let (_, scene) = harness.draw(&[moved(740.0, 160.0)]);
    let index = |wanted: Color| {
        let drawn =
            |command: &Command| matches!(command, Command::Rect { color, .. } if *color == wanted);
        scene.commands().iter().position(drawn).unwrap()
    };
    let colors = [
        SHELL_BASE.mix(PALETTE[0], 0.3),
        PALETTE[0].with_alpha(0.3),
        ACCENT_SELECTION.with_alpha(0.5),
        ACCENT_SELECTION.with_alpha(0.15),
        ACCENT_PLAYHEAD,
    ];
    let order = colors.map(index);
    assert!(order.windows(2).all(|pair| pair[0] < pair[1]), "{order:?}");
}

#[test]
fn nothing_of_the_feedback_is_drawn_without_tracks() {
    let mut data = view(0, Vec::new());
    data.ghosts = vec![ghost(0, 100, 300, true)];
    data.guide = Some(400);
    let mut harness = Harness::new(data);
    harness.draw(&[press(900.0, 60.0)]);
    let (_, scene) = harness.draw(&[moved(700.0, 160.0)]);
    let (_, empty) = Harness::new(view(0, Vec::new())).draw(&[]);
    assert_eq!(scene.commands(), empty.commands());
}

#[test]
fn a_dimmed_clip_is_drawn_at_forty_percent_alpha_in_every_part() {
    let body = SHELL_BASE.mix(PALETTE[0], 0.3);
    let rect = r(320.0, 41.0, 400.0, 66.0);
    let (_, plain) = board().draw(&[]);
    assert_eq!(rects(&plain, body), [rect]);
    assert!(glyphs_in(&plain, rect)
        .iter()
        .all(|glyph| glyph.3 == TEXT_PRIMARY));
    let mut harness = board();
    harness.view.clips[0].dimmed = true;
    let (_, dim) = harness.draw(&[]);
    assert_eq!(rects(&dim, body.with_alpha(0.4)), [rect]);
    assert!(rects(&dim, body).is_empty());
    assert_eq!(rects(&dim, PALETTE[0].with_alpha(0.4)), edges(rect));
    let (faded, glyphs) = (TEXT_PRIMARY.with_alpha(0.4), glyphs_in(&dim, rect));
    assert!(!glyphs.is_empty() && glyphs.iter().all(|glyph| glyph.3 == faded));
    harness.view.clips[0].selected = true;
    let outline = ACCENT_SELECTION.with_alpha(0.4);
    assert_eq!(rects(&harness.draw(&[]).1, outline).len(), 4);
    harness.view.clips[0].wave = WaveLook::Loading;
    let baseline = PALETTE[0].mix(TEXT_PRIMARY, 0.45).with_alpha(0.2);
    assert_eq!(rects(&harness.draw(&[]).1, baseline).len(), 1);
    harness.view.clips[0].look = ClipLook::Missing;
    let missing = MISSING_FILL.with_alpha(MISSING_FILL.a * 0.4);
    assert_eq!(rects(&harness.draw(&[]).1, missing), [rect]);
}
