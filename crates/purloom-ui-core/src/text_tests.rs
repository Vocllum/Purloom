//! TextEngine tests: CJK coverage, serif/mono shaping, rasterisation, truncation.

use std::sync::{Mutex, MutexGuard, OnceLock};

use super::*;
use crate::tokens::type_scale;

pub(crate) fn engine() -> MutexGuard<'static, TextEngine> {
    static ENGINE: OnceLock<Mutex<TextEngine>> = OnceLock::new();
    ENGINE
        .get_or_init(|| Mutex::new(TextEngine::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

const CJK: [&str; 14] = [
    "检查器",
    "片段",
    "轨道",
    "设备",
    "发送",
    "自动化",
    "导出",
    "浏览器",
    "助手",
    "项目",
    "律动",
    "跟随",
    "混音台",
    "鼓组",
];

#[test]
fn chinese_ui_strings_have_no_missing_glyphs() {
    let mut e = engine();
    for s in CJK {
        let shaped = e.shape_line(s, &type_scale::LABEL_12, None);
        assert_eq!(shaped.missing_glyphs, 0, "tofu in {s}");
        assert!(shaped.width > 10.0, "{s} has no advance");
    }
    for &ui in crate::i18n::UiStr::ALL {
        let zh = ui.zh();
        let shaped = e.shape_line(zh, &type_scale::LABEL_12, None);
        assert_eq!(shaped.missing_glyphs, 0, "tofu in UiStr::{ui:?} ({zh})");
    }
    let mixed = e.shape_line("Ladder 24 › 截止 2.40 kHz", &type_scale::BODY_12, None);
    assert_eq!(mixed.missing_glyphs, 0);
}

#[test]
fn serif_and_mono_shape_and_rasterise() {
    let mut e = engine();
    let title = e.shape_line("Reference Session", &type_scale::TITLE_15, None);
    assert_eq!(title.missing_glyphs, 0);
    let mut out = Vec::new();
    e.set_scale(2.0);
    e.draw(
        &title,
        Point::new(10.0, 10.0),
        Color::rgb(0, 0, 0),
        &mut out,
    );
    assert!(out.len() >= 9, "expected glyph masks, got {}", out.len());
    assert!(out.iter().all(|c| matches!(c, Command::Mask { .. })));
    let a = e.measure("88.888", &type_scale::READOUT_11).0;
    let b = e.measure("11.111", &type_scale::READOUT_11).0;
    assert!(
        (a - b).abs() < 0.01,
        "mono readouts must be tabular: {a} vs {b}"
    );
}

#[test]
fn truncation_inserts_ellipsis_within_width() {
    let mut e = engine();
    let s = e.shape_line(
        "Chorus chords 和弦 · Keys · 25–33 小节",
        &type_scale::LABEL_12,
        Some(80.0),
    );
    assert!(s.truncated);
    assert!(s.width <= 80.01, "width {}", s.width);
    assert!(s.text.ends_with(ELLIPSIS));
    let fits = e.shape_line("Kick", &type_scale::LABEL_12, Some(200.0));
    assert!(!fits.truncated);
    assert_eq!(&*fits.text, "Kick");

    let empty_neg = e.shape_line("", &type_scale::LABEL_12, Some(-10.0));
    assert!(!empty_neg.truncated);
    assert_eq!(&*empty_neg.text, "");
}

#[test]
fn shape_cache_returns_same_arc_and_evicts_lru_without_cliff() {
    let mut e = TextEngine::bundled_only();
    let a1 = e.shape_line("Hot entry", &type_scale::LABEL_12, None);
    let a2 = e.shape_line("Hot entry", &type_scale::LABEL_12, None);
    assert!(Arc::ptr_eq(&a1, &a2), "cache hit must share Arc");

    // Fill past SHAPE_CACHE_LIMIT while periodically touching "Hot entry".
    for i in 0..(SHAPE_CACHE_LIMIT + 128) {
        if i % 64 == 0 {
            let hot = e.shape_line("Hot entry", &type_scale::LABEL_12, None);
            assert!(Arc::ptr_eq(&a1, &hot));
        }
        let s = format!("Cold_{i}");
        e.shape_line(&s, &type_scale::LABEL_12, None);
    }
    assert_eq!(e.shaped.len(), SHAPE_CACHE_LIMIT);
    let hot_after = e.shape_line("Hot entry", &type_scale::LABEL_12, None);
    assert!(
        Arc::ptr_eq(&a1, &hot_after),
        "recently used hot entry must survive LRU eviction"
    );
}

#[test]
fn positioned_label_reuses_the_run_under_glyph_cache_pressure() {
    fn draw(e: &mut TextEngine, x: f32, color: Color) -> Vec<u64> {
        let mut out = Vec::new();
        e.draw_label(
            "Mix 207",
            &type_scale::LABEL_12,
            Rect::new(x, 5.25, 112.0, 22.0),
            TextAlign::Center,
            color,
            &mut out,
        );
        out.into_iter()
            .map(|cmd| match cmd {
                Command::Mask { mask, color: c, .. } => {
                    assert_eq!(c, color);
                    mask.id()
                }
                _ => panic!("unexpected label command"),
            })
            .collect()
    }
    let mut e = TextEngine::bundled_only();
    e.raster = LruCache::with_capacity(1);
    let (ink, hover) = (Color::rgb(4, 8, 16), Color::rgb(90, 80, 70));
    let first = draw(&mut e, 9.25, ink);
    assert!(first.len() >= 5);
    assert_eq!(
        first,
        draw(&mut e, 9.25, hover),
        "repainting a label rerasterized its glyphs"
    );
    e.clear_raster_cache();
    let cold = draw(&mut e, 9.25, hover);
    assert_ne!(first, cold);
    for i in 0..512 {
        draw(&mut e, 20.0 + i as f32, ink);
    }
    assert_ne!(
        cold,
        draw(&mut e, 9.25, ink),
        "position cache must evict old placements"
    );
}

#[test]
fn positioned_label_matches_cold_draw_across_layout_font_and_dpi_changes() {
    let mut warm = TextEngine::bundled_only();
    let mut reference = TextEngine::bundled_only();
    let style = type_scale::LABEL_12;
    let spaced = TypeStyle {
        tracking: 0.125,
        ..style
    };
    for scale in [1.0, 1.25, 2.0, 1.0] {
        warm.set_scale(scale);
        reference.set_scale(scale);
        for (text, style, align, x, y, w) in [
            ("Send ABC 12", style, TextAlign::Start, 0.25, 4.875, 132.0),
            ("Send ABC 12", style, TextAlign::Start, 0.75, 5.625, 132.0),
            ("Send ABC 12", style, TextAlign::End, 0.75, 5.625, 132.0),
            ("Send ABC 12", style, TextAlign::End, 0.75, 5.625, 39.0),
            ("Send ABC 12", spaced, TextAlign::End, 0.75, 5.625, 132.0),
            (
                "Send ABC 12",
                type_scale::TITLE_15,
                TextAlign::End,
                0.75,
                5.625,
                132.0,
            ),
            (
                "Send ADC 12",
                type_scale::TITLE_15,
                TextAlign::End,
                0.75,
                5.625,
                132.0,
            ),
        ] {
            let rect = Rect::new(x, y, w, 19.5);
            for ink in [Color::rgb(4, 8, 16), Color::rgb(255, 255, 250)] {
                reference.clear_raster_cache();
                let draw = |engine: &mut TextEngine| {
                    let mut out = Vec::new();
                    engine.draw_label(text, &style, rect, align, ink, &mut out);
                    out
                };
                assert_eq!(
                    draw(&mut warm),
                    draw(&mut reference),
                    "{text}, {rect:?}, {align:?}, scale={scale}"
                );
            }
        }
    }
}
