use purloom_gfx::{rasterize, Color, Point, Scene};
use purloom_ui::theme::{TEXT_10, TEXT_12, TEXT_13, TEXT_18};
use purloom_ui::{TextStyle, TextSystem};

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
