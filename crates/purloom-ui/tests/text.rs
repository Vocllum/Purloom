use purloom_gfx::{rasterize, Color, Command, Point, Scene};
use purloom_ui::theme::{TEXT_10, TEXT_12, TEXT_13, TEXT_18};
use purloom_ui::{TextLayout, TextStyle, TextSystem};

const BACKGROUND: Color = Color::rgb(0, 0, 0);
const INK: Color = Color::rgb(255, 255, 255);

fn png(text: &str, style: TextStyle) -> Vec<u8> {
    let mut system = TextSystem::bundled();
    let layout = system.layout(text, style, None);
    let mut scene = Scene::new(240, 40, BACKGROUND);
    system.draw(&mut scene, &layout, Point::new(4.0, 4.0), INK);
    rasterize(&scene).unwrap().encode_png().unwrap()
}

#[test]
fn single_lines_take_one_line_box_and_grow_with_content() {
    let mut system = TextSystem::bundled();
    let short = system.layout("Bass", TEXT_13, None);
    let long = system.layout("Bass Wavetable", TEXT_13, None);
    assert_eq!(short.line_count(), 1);
    assert_eq!(short.height(), TEXT_13.line_height);
    assert_eq!(short.missing_glyphs(), 0);
    assert_eq!(short.glyph_count(), 4);
    assert!(
        short.width() > 15.0 && short.width() < 40.0,
        "{}",
        short.width()
    );
    assert!(long.width() > short.width() * 2.0);
    assert!(
        system.layout("Bass", TEXT_18, None).width() > system.layout("Bass", TEXT_10, None).width()
    );
    let empty = system.layout("", TEXT_13, None);
    assert_eq!(empty.glyph_count(), 0);
    assert_eq!(empty.width(), 0.0);
}

#[test]
fn layout_and_pixels_are_identical_across_text_systems() {
    let mut first = TextSystem::bundled();
    let mut second = TextSystem::bundled();
    let a = first.layout("Cutoff 1.20 kHz", TEXT_12, None);
    let b = second.layout("Cutoff 1.20 kHz", TEXT_12, None);
    assert_eq!((a.width(), a.height()), (b.width(), b.height()));
    assert_eq!(
        png("Cutoff 1.20 kHz", TEXT_12),
        png("Cutoff 1.20 kHz", TEXT_12)
    );
}

#[test]
fn text_wraps_at_word_boundaries_within_the_width() {
    let mut system = TextSystem::bundled();
    let layout = system.layout(
        "Modulators can modulate other modulators",
        TEXT_13,
        Some(110.0),
    );
    assert!(layout.line_count() >= 3, "{}", layout.line_count());
    assert!(layout.width() <= 110.0, "{}", layout.width());
    assert_eq!(
        layout.height(),
        TEXT_13.line_height * layout.line_count() as f32
    );
    let explicit = system.layout("one\ntwo", TEXT_13, None);
    assert_eq!(explicit.line_count(), 2);
}

#[test]
fn tabular_figures_give_every_digit_the_same_advance() {
    let mut system = TextSystem::bundled();
    let proportional = (
        system.layout("1111", TEXT_13, None).width(),
        system.layout("0000", TEXT_13, None).width(),
    );
    assert_ne!(proportional.0, proportional.1);
    let tabular = TEXT_13.tabular();
    assert_eq!(
        system.layout("1111", tabular, None).width(),
        system.layout("0000", tabular, None).width()
    );
    let mono = TEXT_13.mono();
    assert_eq!(
        system.layout("-6.0 dB", mono, None).width(),
        system.layout("+9.5 dB", mono, None).width()
    );
}

#[test]
fn medium_weight_renders_differently_from_regular() {
    assert_ne!(png("Mixer", TEXT_13), png("Mixer", TEXT_13.medium()));
    assert_ne!(png("Mixer", TEXT_13), png("Mixer", TEXT_13.mono()));
}

#[test]
fn characters_without_a_bundled_face_are_counted_as_missing() {
    let mut system = TextSystem::bundled();
    let layout = system.layout("Mix 混音", TEXT_13, None);
    assert_eq!(layout.missing_glyphs(), 2);
}

#[test]
fn drawn_glyphs_stay_inside_the_layout_box() {
    let mut system = TextSystem::bundled();
    let layout = system.layout("Wavetable Ag", TEXT_18, None);
    let origin = Point::new(10.0, 6.0);
    let mut scene = Scene::new(200, 40, BACKGROUND);
    system.draw(&mut scene, &layout, origin, INK);
    assert_eq!(scene.commands().len(), layout.glyph_count() - 1);
    let image = rasterize(&scene).unwrap();
    let (mut inked, mut min_x, mut max_x) = (0, u32::MAX, 0);
    for y in 0..40 {
        for x in 0..200 {
            if image.pixel(x, y).unwrap()[0] > 0 {
                inked += 1;
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                assert!(
                    y as f32 >= origin.y && (y as f32) < origin.y + layout.height(),
                    "ink at row {y}"
                );
            }
        }
    }
    assert!(inked > 200, "{inked}");
    assert!(min_x as f32 >= origin.x - 1.0, "{min_x}");
    assert!((max_x as f32) <= origin.x + layout.width() + 1.0, "{max_x}");
    assert!((max_x as f32) >= origin.x + layout.width() - 4.0, "{max_x}");
}

#[test]
fn truncation_fits_the_width_and_leaves_short_text_alone() {
    let mut system = TextSystem::bundled();
    let full = system.layout("Granular Texture Return", TEXT_13, None);
    let cut = system.truncated("Granular Texture Return", TEXT_13, 80.0);
    assert!(cut.width() <= 80.0, "{}", cut.width());
    assert!(cut.width() > 50.0, "{}", cut.width());
    assert_eq!(cut.line_count(), 1);
    let kept = system.truncated("Granular Texture Return", TEXT_13, full.width());
    assert_eq!(kept.width(), full.width());
    assert_eq!(kept.glyph_count(), full.glyph_count());
    let mixed = system.truncated("混音 Bass Line Long", TEXT_13, 40.0);
    assert!(mixed.width() <= 40.0);
}

const LONG: &str = "Could not save the project because the disk is full, so nothing was written. Free some space or choose another folder and try Save As again; your changes are still open and nothing in memory was lost, but the window should stay open until the file has been written.";

fn drawn(system: &mut TextSystem, layout: &TextLayout) -> Vec<Command> {
    let mut scene = Scene::new(400, 300, BACKGROUND);
    system.draw(&mut scene, layout, Point::new(4.0, 4.0), INK);
    scene.commands().to_vec()
}

fn longest_fit(system: &mut TextSystem, text: &str, width: f32, cap: usize) -> TextLayout {
    let whole = system.layout(text, TEXT_13, Some(width));
    if whole.line_count() <= cap {
        return whole;
    }
    let ends: Vec<usize> = text.char_indices().map(|(at, _)| at).collect();
    ends.iter()
        .rev()
        .map(|&end| format!("{}\u{2026}", text[..end].trim_end()))
        .map(|cut| system.layout(&cut, TEXT_13, Some(width)))
        .find(|layout| layout.line_count() <= cap)
        .expect("an ellipsis alone is one line")
}

fn of_lines(system: &mut TextSystem, base: &str, width: f32, lines: usize) -> String {
    let ends: Vec<usize> = base.char_indices().map(|(at, _)| at).collect();
    let (mut fits, mut too_long) = (0, ends.len());
    while too_long - fits > 1 {
        let middle = (fits + too_long) / 2;
        let text = base[..ends[middle]].trim_end();
        if system.layout(text, TEXT_13, Some(width)).line_count() <= lines {
            fits = middle;
        } else {
            too_long = middle;
        }
    }
    let text = base[..ends[fits]].trim_end().to_owned();
    assert_eq!(
        system.layout(&text, TEXT_13, Some(width)).line_count(),
        lines
    );
    text
}

#[test]
fn clamped_wraps_within_the_width_and_the_line_cap_and_ends_with_an_ellipsis() {
    let (mut system, mut scan) = (TextSystem::bundled(), TextSystem::bundled());
    let mut cut_cases = 0;
    for text in [LONG, MIXED] {
        for width in [100.0, 200.0, 396.0] {
            let plain = system.layout(text, TEXT_13, Some(width));
            for cap in 1..=3 {
                let got = system.clamped(text, TEXT_13, width, cap);
                let want = longest_fit(&mut scan, text, width, cap);
                let case = format!("{width} px, {cap} lines, {} chars", text.chars().count());
                assert!(got.line_count() <= cap && got.width() <= width, "{case}");
                assert_eq!(drawn(&mut system, &got), drawn(&mut scan, &want), "{case}");
                if plain.line_count() > cap {
                    cut_cases += 1;
                    let whole = drawn(&mut system, &plain);
                    assert_ne!(drawn(&mut system, &got), whole, "{case}");
                }
            }
        }
    }
    assert!(cut_cases >= 9, "{cut_cases}");
}

#[test]
fn clamped_returns_the_plain_wrapped_layout_when_the_text_fits() {
    let mut system = TextSystem::bundled();
    let three = of_lines(&mut system, LONG, 200.0, 3);
    for (text, cap) in [
        ("", 1),
        ("Saved", 1),
        (three.as_str(), 3),
        (three.as_str(), 8),
    ] {
        let plain = system.layout(text, TEXT_13, Some(200.0));
        let got = system.clamped(text, TEXT_13, 200.0, cap);
        let case = format!("{text:?} in {cap} lines");
        assert_eq!(got.line_count(), plain.line_count(), "{case}");
        let measures =
            |layout: &TextLayout| (layout.width(), layout.height(), layout.glyph_count());
        assert_eq!(measures(&got), measures(&plain), "{case}");
        assert_eq!(
            drawn(&mut system, &got),
            drawn(&mut system, &plain),
            "{case}"
        );
    }
    let cut = system.clamped(&three, TEXT_13, 200.0, 2);
    let plain = system.layout(&three, TEXT_13, Some(200.0));
    assert!(cut.line_count() <= 2 && cut.glyph_count() < plain.glyph_count());
}

#[test]
fn clamped_breaks_a_token_wider_than_the_line_and_still_ends_with_an_ellipsis() {
    let token = "abcdefghij".repeat(8);
    let (mut system, mut scan) = (TextSystem::bundled(), TextSystem::bundled());
    let plain = system.layout(&token, TEXT_13, Some(100.0));
    assert!(plain.line_count() > 3);
    let got = system.clamped(&token, TEXT_13, 100.0, 3);
    let want = longest_fit(&mut scan, &token, 100.0, 3);
    assert_eq!(got.line_count(), 3);
    assert!(got.width() <= 100.0 && got.glyph_count() < plain.glyph_count());
    assert_eq!(drawn(&mut system, &got), drawn(&mut scan, &want));
}

#[test]
fn clamped_accepts_any_width_and_any_line_cap() {
    let mut system = TextSystem::bundled();
    let widths = [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        -1.0,
        0.0,
        1.0e12,
        3.4e38,
    ];
    for text in ["", "Saved", LONG] {
        for width in widths {
            for cap in [0, 1, usize::MAX] {
                let got = system.clamped(text, TEXT_13, width, cap);
                let case = format!("{} chars, {width} px, {cap} lines", text.len());
                assert!(
                    got.width().is_finite() && got.height().is_finite(),
                    "{case}"
                );
                if cap == 0 {
                    let one = system.clamped(text, TEXT_13, width, 1);
                    assert!(got.line_count() <= 1, "{case}");
                    assert_eq!(drawn(&mut system, &got), drawn(&mut system, &one), "{case}");
                }
            }
        }
    }
}

fn ink_extent(scale: f32) -> (u32, u32) {
    let mut system = TextSystem::bundled();
    let layout = system.layout("Wavetable", TEXT_13, None);
    let mut scene = Scene::with_scale(
        (120.0 * scale) as u32,
        (30.0 * scale) as u32,
        scale,
        BACKGROUND,
    );
    system.draw(&mut scene, &layout, Point::new(4.0, 4.0), INK);
    let image = rasterize(&scene).unwrap();
    let (mut min, mut max) = ((u32::MAX, u32::MAX), (0, 0));
    for y in 0..image.height() {
        for x in 0..image.width() {
            if image.pixel(x, y).unwrap()[0] > 64 {
                min = (min.0.min(x), min.1.min(y));
                max = (max.0.max(x), max.1.max(y));
            }
        }
    }
    (max.0 - min.0 + 1, max.1 - min.1 + 1)
}

#[test]
fn text_is_rasterized_at_the_scene_scale() {
    let single = ink_extent(1.0);
    let double = ink_extent(2.0);
    let ratio = (
        double.0 as f32 / single.0 as f32,
        double.1 as f32 / single.1 as f32,
    );
    assert!((1.85..=2.15).contains(&ratio.0), "{single:?} {double:?}");
    assert!((1.7..=2.3).contains(&ratio.1), "{single:?} {double:?}");
}

const SENTENCE: &str = "Could not save the project because the disk is full, so nothing was written. Free some space or choose another folder and try Save As again; your changes are still open and nothing in memory was lost.";
const MIXED: &str = "保存失败：磁盘已满 (disk full)，文件没有写入。请释放空间后再试 Save As，或者选择另一个文件夹 and try again。你的更改仍然保留在内存中，没有丢失，请放心 Retry 之后即可继续编辑 the project。";
const PATH: &str =
    "/Users/example/Music/Projects/Night-Session-2026-11-28/audio/take-03_final-mix.v2.wav";

#[test]
fn prefix_line_counts_never_decrease_as_the_text_grows() {
    let unbroken = "abcdefghijklmnopqrstuvwxyz".repeat(5);
    let mut system = TextSystem::bundled();
    for text in [SENTENCE, MIXED, PATH, unbroken.as_str()] {
        for width in [60.0, 100.0, 328.0, 396.0] {
            let mut shorter = 0;
            let ends = text.char_indices().map(|(at, _)| at).chain([text.len()]);
            for end in ends {
                let cut = format!("{}\u{2026}", text[..end].trim_end());
                let lines = system.layout(&cut, TEXT_13, Some(width)).line_count();
                assert!(
                    lines >= shorter,
                    "{width} px: {lines} lines for {cut:?} after {shorter}"
                );
                shorter = lines;
            }
        }
    }
}
