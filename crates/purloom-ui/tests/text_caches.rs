use std::sync::Arc;

use purloom_gfx::{Color, Command, Mask, Point, Scene};
use purloom_ui::theme::{TEXT_12, TEXT_13};
use purloom_ui::{TextLayout, TextStyle, TextSystem, Ui};

const CAP: u64 = 4096;

fn sized(size: f32) -> TextStyle {
    TextStyle { size, ..TEXT_13 }
}

fn tall(line_height: f32) -> TextStyle {
    TextStyle {
        line_height,
        ..TEXT_13
    }
}

fn counts(system: &TextSystem) -> (u64, u64) {
    (system.stats().shaped, system.stats().layout_hits)
}

fn fill(system: &mut TextSystem, text: &str, count: u64) {
    for index in 0..count {
        system.layout(text, sized(8.0 + index as f32 * 0.01), None);
    }
}

fn commands(system: &mut TextSystem, text: &str, style: TextStyle) -> Vec<Command> {
    let layout = system.layout(text, style, None);
    let mut scene = Scene::new(300, 40, Color::rgb(0, 0, 0));
    let (at, ink) = (Point::new(3.0, 3.0), Color::rgb(255, 255, 255));
    system.draw(&mut scene, &layout, at, ink);
    scene.commands().to_vec()
}

fn image(system: &mut TextSystem, size: f32) -> Arc<Mask> {
    match commands(system, "g", sized(size)).remove(0) {
        Command::Mask { mask, .. } => mask,
        other => panic!("a glyph is drawn as a mask, not {other:?}"),
    }
}

fn shape(layout: &TextLayout) -> (f32, usize) {
    (layout.width(), layout.glyph_count())
}

#[test]
fn a_label_asked_for_twice_in_one_frame_is_shaped_once_and_every_key_part_matters() {
    let mut system = TextSystem::bundled();
    system.begin_frame();
    system.layout("Bass", TEXT_13, None);
    system.layout("Bass", TEXT_13, None);
    assert_eq!(counts(&system), (1, 1));
    let variants = [
        ("Bass!", TEXT_13, None),
        ("Bass", TEXT_13.medium(), None),
        ("Bass", TEXT_13.mono(), None),
        ("Bass", TEXT_13.tabular(), None),
        ("Bass", sized(14.0), None),
        ("Bass", tall(20.0), None),
        ("Bass", TEXT_13, Some(30.0)),
        ("Bass", TEXT_13, Some(31.0)),
    ];
    for (count, (text, style, width)) in variants.into_iter().enumerate() {
        system.layout(text, style, width);
        assert_eq!(system.stats().shaped, 2 + count as u64, "{text} {style:?}");
        system.layout(text, style, width);
    }
    assert_eq!(system.stats().layout_hits, 9);
}

#[test]
fn layouts_live_through_three_idle_frames_and_every_use_renews_them_in_ui_frames_too() {
    for gap in 1..=5u64 {
        let mut system = TextSystem::bundled();
        system.begin_frame();
        system.layout("Bass", TEXT_13, None);
        (0..gap).for_each(|_| system.begin_frame());
        system.layout("Bass", TEXT_13, None);
        let hit = u64::from(gap <= 3);
        assert_eq!(counts(&system), (2 - hit, hit), "gap {gap}");
    }
    let mut system = TextSystem::bundled();
    system.begin_frame();
    system.layout("kept", TEXT_13, None);
    system.layout("idle", TEXT_13, None);
    for _ in 0..6 {
        system.begin_frame();
        system.layout("kept", TEXT_13, None);
    }
    system.layout("idle", TEXT_13, None);
    assert_eq!(counts(&system), (3, 6));
    for (idle, want) in [(2, (1, 1)), (3, (2, 0))] {
        let mut ui = Ui::new(TextSystem::bundled());
        for step in 0..idle + 2 {
            ui.begin_frame(64, 32, 0.0, &[]);
            if step == 0 || step == idle + 1 {
                ui.text().layout("Bass", TEXT_13, None);
            }
            ui.end_frame();
        }
        assert_eq!(counts(ui.text()), want, "{idle} idle Ui frames");
    }
}

#[test]
fn the_layout_cache_keeps_at_most_4096_entries_and_old_frames_make_room_on_overflow() {
    let mut system = TextSystem::bundled();
    system.begin_frame();
    fill(&mut system, "Hi", 10_000);
    assert_eq!(counts(&system), (10_000, 0));
    fill(&mut system, "Hi", 5_000);
    assert_eq!(system.stats().layout_hits, CAP);
    system.begin_frame();
    fill(&mut system, "Ho", CAP);
    let shaped = system.stats().shaped;
    fill(&mut system, "Ho", CAP);
    assert_eq!(counts(&system), (shaped, CAP + CAP));
    fill(&mut system, "Hi", 1);
    assert_eq!(system.stats().shaped, shaped + 1);
}

#[test]
fn hostile_styles_and_widths_are_limited_before_they_are_keyed_and_never_grow_the_cache() {
    let mut system = TextSystem::bundled();
    system.begin_frame();
    for payload in 0..1000u32 {
        let nan = f32::from_bits(0x7FC0_0000 | payload);
        system.layout("Hi", sized(nan), None);
        system.layout("Hi", tall(nan), None);
        system.layout("Hi", TEXT_13, Some(nan));
    }
    assert_eq!(counts(&system), (3, 2_997));
    let (nan, inf, max) = (f32::NAN, f32::INFINITY, f32::MAX);
    let rows = [
        (sized(1.0), None, true),
        (sized(0.5), None, true),
        (sized(nan), None, true),
        (sized(-inf), None, true),
        (sized(f32::MIN), None, true),
        (sized(2.0), None, false),
        (sized(1000.0), None, false),
        (sized(1.0e6), None, true),
        (sized(inf), None, true),
        (sized(max), None, true),
        (sized(999.0), None, false),
        (tall(1.0), None, true),
        (tall(nan), None, true),
        (tall(1.0e30), None, false),
        (tall(2.0), None, false),
        (TEXT_13, None, true),
        (TEXT_13, Some(nan), true),
        (TEXT_13, Some(1.0e6), true),
        (TEXT_13, Some(max), true),
        (TEXT_13, Some(inf), true),
        (TEXT_13, Some(999_999.0), false),
        (TEXT_13, Some(-1.0), false),
        (TEXT_13, Some(0.0), true),
        (TEXT_13, Some(-inf), true),
        (TEXT_13, Some(-0.0), true),
        (TEXT_13, Some(1.0e-30), false),
    ];
    for (style, width, hit) in rows {
        let before = system.stats().shaped;
        system.layout("Hi", style, width);
        assert_eq!(system.stats().shaped == before, hit, "{style:?} {width:?}");
    }
    system.layout("", sized(nan), Some(-inf));
    assert_eq!(counts(&system), (12, 3_015));
}

#[test]
fn paragraph_separators_are_shaped_as_blanks_of_the_same_length_and_share_their_entry() {
    let mut system = TextSystem::bundled();
    system.begin_frame();
    let blanks = [
        ('\u{1c}', ' '),
        ('\u{1d}', ' '),
        ('\u{1e}', ' '),
        ('\u{85}', '\u{a0}'),
        ('\u{2029}', '\u{2003}'),
    ];
    let pairs = [
        ("\u{5e9}", "abc"),
        ("abc", "\u{5e9}"),
        ("\u{627}\u{644}", "x1"),
    ];
    for (separator, blank) in blanks {
        for (head, tail) in pairs {
            let raw = format!("{head}{separator}{tail}");
            let layout = system.layout(&raw, TEXT_13, None);
            let (shaped, plain) = (system.stats().shaped, format!("{head}{blank}{tail}"));
            assert_eq!(shape(&system.layout(&plain, TEXT_13, None)), shape(&layout));
            assert_eq!((system.stats().shaped, layout.line_count()), (shaped, 1));
            system.truncated(&raw, TEXT_13, 12.0);
        }
    }
}

#[test]
fn ten_thousand_glyph_images_stay_under_the_cap() {
    let mut system = TextSystem::bundled();
    let (mut drawn, text) = (0, (0x20u8..0x7F).map(char::from).collect::<String>());
    for step in 0..120 {
        drawn += commands(&mut system, &text, sized(20.0 + step as f32 * 0.5)).len() + 1;
        assert!(system.stats().glyph_images <= 4096);
    }
    let stats = system.stats();
    let inserted = stats.glyph_images as u64 + stats.glyph_evictions;
    assert!(stats.glyph_evictions > 0 && inserted == drawn as u64);
}

#[test]
fn an_overflowing_glyph_cache_evicts_its_least_recently_used_quarter_and_redraws_it_identically() {
    let mut system = TextSystem::bundled();
    let size = |step: u32| 8.0 + step as f32 * 0.01;
    let (old, young) = (image(&mut system, size(0)), image(&mut system, size(1)));
    for step in 2..4096 {
        commands(&mut system, "g", sized(size(step)));
    }
    let glyphs =
        |system: &TextSystem| (system.stats().glyph_images, system.stats().glyph_evictions);
    assert_eq!(glyphs(&system), (4096, 0));
    assert!(Arc::ptr_eq(&old, &image(&mut system, size(0))));
    assert_eq!(glyphs(&system), (4096, 0));
    commands(&mut system, "g", sized(size(4096)));
    assert_eq!(glyphs(&system), (3073, 1024));
    assert!(Arc::ptr_eq(&old, &image(&mut system, size(0))));
    let again = image(&mut system, size(1));
    assert!(!Arc::ptr_eq(&young, &again) && young == again);
}

#[test]
fn a_cached_layout_draws_what_a_fresh_one_draws_and_truncation_runs_on_the_cache() {
    let mut cached = TextSystem::bundled();
    cached.begin_frame();
    let fresh = commands(&mut TextSystem::bundled(), "Cutoff 1.20 kHz", TEXT_12);
    assert_eq!(commands(&mut cached, "Cutoff 1.20 kHz", TEXT_12), fresh);
    assert_eq!(commands(&mut cached, "Cutoff 1.20 kHz", TEXT_12), fresh);
    let name = "Granular Texture Return";
    let first = cached.truncated(name, TEXT_13, 80.0);
    let shaped = cached.stats().shaped;
    let second = cached.truncated(name, TEXT_13, 80.0);
    assert_eq!(cached.stats().shaped, shaped);
    let plain = TextSystem::bundled().truncated(name, TEXT_13, 80.0);
    assert_eq!(shape(&first), shape(&second));
    assert_eq!(shape(&first), shape(&plain));
}

#[test]
fn clamped_runs_on_the_layout_cache() {
    let text = "Could not save the project because the disk is full, so nothing was written. Free some space or choose another folder and try Save As again.";
    let ink = |system: &mut TextSystem, layout: &TextLayout| {
        let mut scene = Scene::new(300, 80, Color::rgb(0, 0, 0));
        let at = Point::new(3.0, 3.0);
        system.draw(&mut scene, layout, at, Color::rgb(255, 255, 255));
        scene.commands().to_vec()
    };
    let mut cached = TextSystem::bundled();
    cached.begin_frame();
    let first = cached.clamped(text, TEXT_13, 120.0, 3);
    let shaped = cached.stats().shaped;
    let second = cached.clamped(text, TEXT_13, 120.0, 3);
    assert_eq!(cached.stats().shaped, shaped);
    let mut fresh = TextSystem::bundled();
    let plain = fresh.clamped(text, TEXT_13, 120.0, 3);
    assert_eq!(shape(&first), shape(&second));
    assert_eq!(shape(&first), shape(&plain));
    assert_eq!(ink(&mut cached, &second), ink(&mut fresh, &plain));
    let whole = cached.layout(text, TEXT_13, Some(120.0));
    assert!(first.line_count() <= 3 && whole.line_count() > 3);
}
