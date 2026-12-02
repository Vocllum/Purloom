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
