use purloom_ui::theme::TEXT_13;
use purloom_ui::{TextLayout, TextSystem};
use unicode_segmentation::UnicodeSegmentation;

const LEFT_TO_RIGHT: [&str; 7] = [
    "Hello world",
    "fi ffi office",
    "\u{6df7}\u{97f3}\u{5668} mix",
    "a\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{200D}\u{1F466}b",
    "\u{1F1E9}\u{1F1EA}\u{1F1EB}\u{1F1F7}\u{1F1EF}\u{1F1F5}",
    "e\u{301}xa\u{323}\u{302}y\u{1112}\u{1161}\u{11AB}\u{D55C}",
    "\u{e9}\u{e8}e\u{300}\u{301}",
];
const RIGHT_TO_LEFT: [&str; 2] = [
    "\u{5e9}\u{5dc}\u{5d5}\u{5dd} \u{5e2}\u{5d5}\u{5dc}\u{5dd}",
    "\u{645}\u{631}\u{62d}\u{628}\u{627} \u{628}\u{627}\u{644}",
];
const MIXED: [&str; 3] = [
    "abc \u{5e9}\u{5dc}\u{5d5}\u{5dd} def",
    "\u{5e9}\u{5dc}\u{5d5}\u{5dd} abc",
    "1 \u{634}\u{643}\u{631}\u{627} 2",
];
const HOSTILE_X: [f32; 10] = [
    f32::NAN,
    f32::INFINITY,
    f32::NEG_INFINITY,
    f32::MAX,
    f32::MIN,
    -1.0e30,
    1.0e30,
    -0.0,
    -1.0,
    f32::MIN_POSITIVE,
];

fn shape(text: &str) -> TextLayout {
    TextSystem::bundled().layout(text, TEXT_13, None)
}

fn boundaries(text: &str) -> Vec<usize> {
    let mut cuts: Vec<usize> = text.grapheme_indices(true).map(|(at, _)| at).collect();
    cuts.push(text.len());
    cuts
}

fn carets(text: &str) -> (TextLayout, Vec<f32>) {
    let layout = shape(text);
    let at = |at| layout.caret_x(at);
    let xs = boundaries(text).into_iter().map(at).collect();
    (layout, xs)
}

#[test]
fn every_boundary_maps_back_to_itself_and_carets_follow_the_text_direction() {
    for (texts, rtl) in [(&LEFT_TO_RIGHT[..], false), (&RIGHT_TO_LEFT[..], true)] {
        for text in texts {
            let (layout, xs) = carets(text);
            for (at, x) in boundaries(text).into_iter().zip(&xs) {
                assert_eq!(layout.index_at(*x), at, "{text:?} {at}");
            }
            let ordered = xs.windows(2).all(|pair| (pair[0] < pair[1]) != rtl);
            assert!(ordered, "{text:?} {xs:?}");
            let ends = [xs[0], xs[xs.len() - 1]];
            let want = if rtl {
                [layout.width(), 0.0]
            } else {
                [0.0, layout.width()]
            };
            let at_ends = ends.iter().zip(want).all(|(x, w)| (x - w).abs() < 1e-3);
            assert!(at_ends, "{text:?}");
        }
    }
}

#[test]
fn mixed_direction_text_may_share_a_visual_position_between_boundaries() {
    for text in MIXED {
        let (layout, xs) = carets(text);
        for x in xs {
            let found = layout.index_at(x);
            assert!(boundaries(text).contains(&found), "{text:?}");
            assert_eq!(layout.caret_x(found), x, "{text:?}");
        }
    }
}

#[test]
fn a_pointer_picks_the_nearest_boundary_and_the_ends_clamp_by_direction() {
    let layout = shape("Hello");
    let middle = (layout.caret_x(1) + layout.caret_x(2)) / 2.0;
    assert_eq!(layout.index_at(middle - 0.01), 1);
    assert_eq!(layout.index_at(middle + 0.01), 2);
    assert_eq!(layout.caret_x(0), 0.0);
    assert_eq!(layout.index_at(layout.caret_x(1) / 2.0), 0);
    let (far, inf, hebrew) = (
        layout.width() + 50.0,
        f32::INFINITY,
        shape("\u{5e9}\u{5dc}\u{5d5}\u{5dd}"),
    );
    for (x, ltr, rtl) in [(-50.0, 0, 8), (far, 5, 0), (inf, 5, 0), (-inf, 0, 8)] {
        assert_eq!((layout.index_at(x), hebrew.index_at(x)), (ltr, rtl), "{x}");
    }
    assert_eq!(layout.index_at(f32::NAN) + hebrew.index_at(f32::NAN), 0);
}

#[test]
fn a_ligature_shares_its_width_and_an_index_inside_a_cluster_counts_as_the_start_of_its_cluster() {
    let ligature = shape("fi");
    assert_eq!(ligature.glyph_count(), 1);
    assert!((ligature.caret_x(1) - ligature.caret_x(2) / 2.0).abs() < 1e-4);
    assert_eq!(ligature.index_at(ligature.caret_x(1)), 1);
    let accented = shape("e\u{301}x");
    assert_eq!(accented.caret_x(1), accented.caret_x(0));
    assert_eq!(accented.caret_x(2), accented.caret_x(0));
    assert!(accented.caret_x(3) > 0.0);
    let family = shape("\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}");
    assert!((1..18).all(|at| family.caret_x(at) == family.caret_x(0)));
    assert!(family.caret_x(18) > family.caret_x(0));
    let chinese = shape("\u{6df7}\u{97f3}");
    assert_eq!(chinese.caret_x(4), chinese.caret_x(3));
    assert_eq!(chinese.caret_x(usize::MAX), chinese.caret_x(6));
    assert_eq!(chinese.caret_x(7), chinese.caret_x(6));
}

#[test]
fn caret_metrics_are_total_for_hostile_numbers_and_unusual_layouts() {
    let mut system = TextSystem::bundled();
    let long = "Modulators can modulate other modulators";
    let mut cases = vec![
        ("", system.layout("", TEXT_13, None)),
        ("a\nb", system.layout("a\nb", TEXT_13, None)),
        ("Hello", system.layout("Hello", TEXT_13, Some(0.0))),
        (long, system.layout(long, TEXT_13, Some(60.0))),
    ];
    for text in LEFT_TO_RIGHT.into_iter().chain(RIGHT_TO_LEFT).chain(MIXED) {
        cases.push((text, system.layout(text, TEXT_13, None)));
    }
    for (text, layout) in &cases {
        for x in HOSTILE_X {
            let found = layout.index_at(x);
            assert!(boundaries(text).contains(&found), "{text:?} {x}");
        }
        for at in [0, 1, 2, 3, 5, 7, 19, 1_000, usize::MAX - 1, usize::MAX] {
            let x = layout.caret_x(at);
            assert!(x.is_finite() && x > -0.01, "{text:?} {at} {x}");
        }
    }
    assert_eq!((cases[0].1.index_at(5.0), cases[0].1.caret_x(3)), (0, 0.0));
    assert!(cases[1].1.index_at(1.0e9) <= 1);
}
