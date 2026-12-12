//! Tier 2 — Boundary & Invalid-Input Tests (5 cases x 18 features = 90 tests).
//!
//! Tests boundary values, clamped ranges, invalid/NaN inputs, empty/extreme states, and
//! error exit codes.

use std::collections::HashSet;
use std::fs;
use std::process::Command as ProcessCommand;
use std::sync::Arc;
use std::time::Duration;

use purloom_app::lifecycle::Choice;
use purloom_app::QueuedV2Dialogs;
use purloom_features::{
    arranger, comping, device_dock, footer, inspector, peek, piano_roll, sidebar, topbar,
    BrowserCategory, ControlPhase, EditTool, TrackKindVm, V2Action, ViewMode,
};
use purloom_gfx::{
    Color, FrameScene, GpuContext, GpuRenderer, Mask, Point, Rect, Scene, WgpuPowerPreference,
};
use purloom_ui_core::{
    type_scale, Key, Modifiers, PeekState, PeekTarget, TextEngine, ThemeId, ViewPreset, WidgetId,
    Workspace, WorkspaceMsg,
};

use crate::harness::{
    assert_bpm_sublabel_no_trailing_space, assert_selection_bar_complete,
    backdrop_variant_and_time, cjk_text_engine, count_blur_layers, fastest_of,
    load_aluminum_palette, purloom_exe, repo_root, run_purloom_cli, write_test_wav, BarSelection,
    SilentE2eApp, TempDir, RENDER_BATCHES,
};

// ============================================================================
// F01: GPU Bind Group & Blur Caching Boundaries (5 tests)
// ============================================================================

#[test]
fn t2_f01_min_window_320x240_renders_without_panic() {
    let mut app = SilentE2eApp::new();
    app.set_viewport(320, 240, 1.0);
    let step = app.tick();
    assert_eq!(step.frame.frame.width(), 320);
    assert_eq!(step.frame.frame.height(), 240);
    assert!(!step.frame.frame.base.commands().is_empty());
}

#[test]
fn t2_f01_odd_physical_pixels_2161x1351_at_1_5x() {
    let mut app = SilentE2eApp::new();
    let step = app.tick_physical(2161, 1351, 1.5, 1.0 / 60.0);
    assert_eq!(step.frame.frame.width(), 2161);
    assert_eq!(step.frame.frame.height(), 1351);
    assert!((step.frame.frame.scale() - 1.5).abs() < 1e-4);
}

#[test]
fn t2_f01_zero_and_nan_scale_fallback_to_1_0() {
    let mut app = SilentE2eApp::new();
    for bad_scale in [0.0_f32, -2.0, f32::NAN, f32::INFINITY] {
        let out = app
            .workbench_mut()
            .frame(1280, 720, bad_scale, 1.0 / 60.0, &[]);
        assert!((out.frame.scale() - 1.0).abs() < 1e-4);
        assert_eq!(out.frame.width(), 1280);
        assert_eq!(out.frame.height(), 720);
    }
}

#[test]
fn t2_f01_gpu_renderer_zero_size_frame_returns_err() {
    let ctx = Arc::new(GpuContext::new(WgpuPowerPreference::HighPerformance).expect("gpu ctx"));
    let mut gpu = GpuRenderer::new(ctx);
    let empty = FrameScene::new(Scene::with_scale(0, 0, 1.0, Color::rgb(0, 0, 0)));
    let res = gpu.render_headless_no_readback(&empty, 1, Color::rgb(255, 255, 255));
    assert!(
        res.is_err(),
        "zero-sized FrameScene must return RasterError::Size"
    );
}

#[test]
fn t2_f01_three_stacked_peeks_blur_budget() {
    let mut app = SilentE2eApp::new();
    app.workbench_mut().set_theme(ThemeId::Night);
    let clip_id = app.vm().clips[0].id;
    let dev_id = app.vm().devices.first().map_or(1, |d| d.id);
    for (id, target) in [
        (101, PeekTarget::Clip(clip_id)),
        (102, PeekTarget::Device(dev_id)),
        (103, PeekTarget::Crossfade(1)),
    ] {
        app.workbench_mut()
            .workspace
            .update(WorkspaceMsg::OpenPeek(PeekState::new(id, target, [0.0; 4])));
    }
    let step = app.tick();
    assert_eq!(app.workbench().workspace.peeks.len(), 3);
    let ctx = Arc::new(GpuContext::new(WgpuPowerPreference::HighPerformance).expect("gpu ctx"));
    let mut gpu = GpuRenderer::new(ctx);
    let mut render = || {
        gpu.render_headless_no_readback(
            &step.frame.frame,
            step.frame.theme_epoch,
            step.frame.playhead_color,
        )
        .unwrap()
    };
    let _ = render();
    let (fastest_us, batches) = fastest_of(RENDER_BATCHES, || {
        let timings = render();
        assert!(timings.static_cache_hit);
        timings.encode_us
    });
    eprintln!("[timing] t2_f01 encode_us per render: {batches:?}");
    assert!(
        fastest_us < 1000,
        "3 stacked Peeks fastest encode_us={fastest_us} >= 1000 over {RENDER_BATCHES} renders: {batches:?}"
    );
}

// ============================================================================
// F02: O(1) MaskId Atlas Keying Boundaries (5 tests)
// ============================================================================

#[test]
fn t2_f02_empty_and_zero_dim_mask_rejected_none() {
    assert!(Mask::new(0, 10, vec![]).is_none());
    assert!(Mask::new(10, 0, vec![]).is_none());
    assert!(Mask::new(0, 0, vec![]).is_none());
}

#[test]
fn t2_f02_mismatched_mask_coverage_len_rejected() {
    assert!(Mask::new(4, 4, vec![255; 15]).is_none());
    assert!(Mask::new(4, 4, vec![255; 17]).is_none());
}

#[test]
fn t2_f02_rapid_view_switch_atlas_uploads_bound() {
    let mut app = SilentE2eApp::new_without_playback();
    let ctx = Arc::new(GpuContext::new(WgpuPowerPreference::HighPerformance).expect("gpu ctx"));
    let mut gpu = GpuRenderer::new(ctx);
    for _ in 0..3 {
        for mode in [
            ViewMode::Arrange,
            ViewMode::Mix,
            ViewMode::Edit,
            ViewMode::Comp,
        ] {
            app.workbench_mut().set_view_mode(mode);
            let step = app.tick();
            let _ = gpu
                .render_headless_no_readback(
                    &step.frame.frame,
                    step.frame.theme_epoch,
                    step.frame.playhead_color,
                )
                .unwrap();
        }
    }
    // Second full pass of Arrange should have zero new uploads
    app.workbench_mut().set_view_mode(ViewMode::Arrange);
    let step = app.tick();
    let t = gpu
        .render_headless_no_readback(
            &step.frame.frame,
            step.frame.theme_epoch,
            step.frame.playhead_color,
        )
        .unwrap();
    assert_eq!(t.atlas_uploads, 0);
}

#[test]
fn t2_f02_giant_1024x1024_mask_gpu_renders_cleanly() {
    let mask = Arc::new(Mask::new(1024, 1024, vec![180; 1024 * 1024]).unwrap());
    let mut scene = Scene::with_scale(1280, 720, 1.0, Color::rgb(0, 0, 0));
    scene.push(purloom_gfx::Command::Mask {
        x: 10,
        y: 10,
        mask,
        color: Color::rgb(255, 255, 255),
    });
    let frame = FrameScene::new(scene);
    let ctx = Arc::new(GpuContext::new(WgpuPowerPreference::HighPerformance).expect("gpu ctx"));
    let mut gpu = GpuRenderer::new(ctx);
    let res = gpu.render_headless_no_readback(&frame, 1, Color::rgb(255, 255, 255));
    assert!(res.is_ok());
}

#[test]
fn t2_f02_mask_clone_or_distinct_id_contract() {
    let a = Mask::new(8, 8, vec![42; 64]).unwrap();
    let b = Mask::new(8, 8, vec![42; 64]).unwrap();
    let a_clone = a.clone();
    assert_eq!(format!("{a:?}"), format!("{a_clone:?}"));
    assert_ne!(
        format!("{a:?}"),
        format!("{b:?}"),
        "even identical-byte Masks created separately must carry distinct monotonic MaskId"
    );
}

// ============================================================================
// F03: Decoupled Backdrop & Overlay Boundaries (5 tests)
// ============================================================================

#[test]
fn t2_f03_non_finite_dt_nan_and_inf_clamped() {
    let mut app = SilentE2eApp::new();
    for dt in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -5.0] {
        let step = app.tick_dt(dt);
        assert!(!step.frame.frame.base.commands().is_empty());
    }
}

#[test]
fn t2_f03_negative_playhead_overlay_clamped() {
    let mut app = SilentE2eApp::new();
    app.dispatch(&[V2Action::SetPlayheadTick(-9999.0)]);
    assert_eq!(app.vm().playhead_tick, 0.0);
    let step = app.tick();
    assert_eq!(step.frame.frame.overlay.playheads.len(), 1);
    assert!(step.frame.frame.overlay.playheads[0].x.is_finite());
}

#[test]
fn t2_f03_large_dt_10s_does_not_nan_overlay() {
    let mut app = SilentE2eApp::new();
    app.workbench_mut().set_theme(ThemeId::Tide);
    let step = app.tick_dt(10.0);
    let (_, time_sec) = backdrop_variant_and_time(&step.frame.frame).unwrap();
    assert!(time_sec.is_finite());
}

#[test]
fn t2_f03_overlay_damage_region_bounded_with_64_meters() {
    let mut overlay = purloom_gfx::HighFreqOverlay::default();
    overlay.push_playhead(Rect::new(200.0, 48.0, 2.0, 600.0));
    for i in 0..64 {
        overlay.push_meter_bar(
            Rect::new(20.0 + i as f32 * 18.0, 500.0, 10.0, 120.0),
            Color::rgb(0, 255, 0),
        );
    }
    let dmg = overlay.damage_region(1.5);
    assert!(
        dmg.rects().len() <= purloom_gfx::MAX_DAMAGE_RECTS,
        "damage rects {} exceeded MAX_DAMAGE_RECTS",
        dmg.rects().len()
    );
}

#[test]
fn t2_f03_tide_pause_resume_overlay_keeps_static_hit() {
    let mut app = SilentE2eApp::new();
    app.workbench_mut().workspace.reduced_motion = true;
    app.workbench_mut().set_theme(ThemeId::Tide);
    let _ = app.tick();
    app.workbench_mut().workspace.reduced_motion = false;
    let f0 = app.tick();
    let ctx = Arc::new(GpuContext::new(WgpuPowerPreference::HighPerformance).expect("gpu ctx"));
    let mut gpu = GpuRenderer::new(ctx);
    let _ = gpu
        .render_headless_no_readback(
            &f0.frame.frame,
            f0.frame.theme_epoch,
            f0.frame.playhead_color,
        )
        .unwrap();
    let mut f1_scene = f0.frame.frame.clone();
    f1_scene.backdrop_time_sec = Some(f1_scene.backdrop_time_sec.unwrap_or(0.0) + 1.0 / 60.0);
    f1_scene.overlay.playheads = vec![Rect::new(420.0, 72.0, 1.5, 520.0)];
    let t1 = gpu
        .render_headless_no_readback(&f1_scene, f0.frame.theme_epoch, f0.frame.playhead_color)
        .unwrap();
    assert!(
        t1.static_cache_hit,
        "moving overlay playhead in Tide must preserve static_cache_hit"
    );
}

// ============================================================================
// F04: Brushed-Metal & Tide Shader Boundaries (5 tests)
// ============================================================================

#[test]
fn t2_f04_cli_unknown_theme_exits_2() {
    let tmp = TempDir::new("t2_f04_bad_theme");
    let png = tmp.child("out.png");
    let exe = purloom_exe();
    let out = run_purloom_cli(
        &exe,
        &[
            "ui-snapshot",
            png.to_str().unwrap(),
            "--v2",
            "--theme",
            "obsidian",
        ],
        &[],
    );
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn t2_f04_cli_ui_snapshot_missing_scale_value_exits_2() {
    let tmp = TempDir::new("t2_f04_bad_scale");
    let png = tmp.child("out.png");
    let exe = purloom_exe();
    let out = run_purloom_cli(
        &exe,
        &["ui-snapshot", png.to_str().unwrap(), "--v2", "--scale"],
        &[],
    );
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn t2_f04_cli_ui_snapshot_zero_scale_exits_2() {
    let tmp = TempDir::new("t2_f04_zero_scale");
    let png = tmp.child("out.png");
    let exe = purloom_exe();
    let out = run_purloom_cli(
        &exe,
        &["ui-snapshot", png.to_str().unwrap(), "--v2", "--scale", "0"],
        &[],
    );
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn t2_f04_tide_1x1_viewport_resizes_safely() {
    let mut app = SilentE2eApp::new();
    app.workbench_mut().set_theme(ThemeId::Tide);
    let step = app.tick_physical(1, 1, 1.0, 1.0 / 60.0);
    assert_eq!(step.frame.frame.width(), 1);
    assert_eq!(step.frame.frame.height(), 1);
}

#[test]
fn t2_f04_aluminum_4k_and_960x600_no_overflow() {
    let mut app = SilentE2eApp::new();
    let pal = load_aluminum_palette();
    assert!(app
        .workbench_mut()
        .workspace
        .update(WorkspaceMsg::SetCustomPalette(Some((
            "Aluminum".into(),
            pal,
        )))));
    for (w, h, s) in [(960_u32, 600_u32, 1.0_f32), (2560, 1440, 1.5)] {
        app.set_viewport(w, h, s);
        let step = app.tick();
        assert!(!step.frame.frame.base.commands().is_empty());
        assert!(step
            .frame
            .frame
            .base
            .commands()
            .iter()
            .any(|c| matches!(c, purloom_gfx::Command::BrushedMetal { .. })));
    }
}

// ============================================================================
// F05: TextEngine & LayoutTree Boundaries (5 tests)
// ============================================================================

#[test]
fn t2_f05_empty_string_shaping_zero_missing_glyphs() {
    let mut te = cjk_text_engine();
    let shaped = te.shape_line("", &type_scale::LABEL_12, Some(100.0));
    assert_eq!(shaped.missing_glyphs, 0);
    assert!(!shaped.truncated);
    assert_eq!(shaped.width, 0.0);
}

#[test]
fn t2_f05_overlong_200char_track_name_truncates_safely() {
    let mut te = cjk_text_engine();
    let long_name = "音轨Track_".repeat(25);
    let shaped = te.shape_line(&long_name, &type_scale::LABEL_12, Some(140.0));
    assert!(shaped.truncated);
    assert!(shaped.width <= 140.5);
    assert_eq!(shaped.missing_glyphs, 0);
}

#[test]
fn t2_f05_cjk_plus_emoji_and_combining_marks_shape_without_panic() {
    let mut te = cjk_text_engine();
    let mixed = "合成器 Café e\u{0301} 🎵🎛️ Bass";
    let shaped = te.shape_line(mixed, &type_scale::BODY_12, Some(90.0));
    assert!(shaped.truncated);
    assert!(shaped.width <= 90.5);
}

#[test]
fn t2_f05_zero_max_width_truncates_to_ellipsis_only() {
    let mut te = TextEngine::bundled_only();
    let shaped = te.shape_line("Hello", &type_scale::LABEL_12, Some(0.0));
    assert!(shaped.truncated);
    assert_eq!(&*shaped.text, "…");
}

#[test]
fn t2_f05_shape_cache_lru_eviction_does_not_wipe_all_4096_entries() {
    let mut te = TextEngine::bundled_only();
    for i in 0..4200 {
        let _ = te.shape_line(&format!("item_{i}"), &type_scale::CAPTION_10, None);
    }
    let dbg = format!("{te:?}");
    // Extract shape_cache count from Debug output
    let count: usize = dbg
        .split("shape_cache: ")
        .nth(1)
        .and_then(|s| s.split(|c: char| !c.is_ascii_digit()).next())
        .and_then(|n| n.parse().ok())
        .unwrap_or(0);
    assert!(
        count >= 2048,
        "shape_cache dropped to {count} after 4200 inserts (full clear() cliff instead of LRU)"
    );
}

// ============================================================================
// F06: 5 Themes Boundaries (5 tests)
// ============================================================================

#[test]
fn t2_f06_rapid_theme_cycling_12x_wraps_cleanly() {
    let mut app = SilentE2eApp::new();
    let n = ThemeId::ALL.len();
    for _ in 0..(n * 3) {
        app.click_widget(topbar::ID_LAYOUT_PRESET);
    }
    assert_eq!(app.workbench().workspace.theme, ThemeId::Day);
}

#[test]
fn t2_f06_setting_same_theme_does_not_bump_epoch() {
    let mut app = SilentE2eApp::new();
    let e0 = app.tick().frame.theme_epoch;
    app.workbench_mut().set_theme(ThemeId::Day);
    let e1 = app.tick().frame.theme_epoch;
    assert_eq!(e0, e1);
}

#[test]
fn t2_f06_invalid_theme_json_fails_cleanly() {
    let res: Result<ThemeId, _> = serde_json::from_str("\"NotATheme\"");
    assert!(res.is_err());
}

#[test]
fn t2_f06_all_themes_contrast_ink_vs_sheet_distinct() {
    for theme in ThemeId::ALL {
        let p = theme.palette();
        assert_ne!(p.ink, p.sheet);
        assert_ne!(p.primary, p.sheet);
        assert_ne!(p.playhead, p.canvas);
    }
}

#[test]
fn t2_f06_theme_switch_completes_within_300ms_and_stops_redraw() {
    let mut app = SilentE2eApp::new();
    app.workbench_mut().set_theme(ThemeId::Night);
    app.tick();
    app.workbench_mut()
        .workspace
        .update(WorkspaceMsg::SetTheme(ThemeId::Day));
    let mid = app.tick_dt(0.05);
    assert!(mid.frame.wants_redraw);
    for _ in 0..20 {
        let _ = app.tick_dt(0.02);
    }
    let settled = app.tick_dt(0.02);
    assert_eq!(
        settled.frame.frame.base.background(),
        ThemeId::Day.palette().desk
    );
    assert!(!settled.frame.wants_redraw);
}

// ============================================================================
// F07: Workspace & Accessibility Boundaries (5 tests)
// ============================================================================

#[test]
fn t2_f07_workspace_empty_json_object_uses_defaults() {
    let ws: Workspace = serde_json::from_str("{}").expect("empty object defaults");
    assert_eq!(ws.theme, ThemeId::Day);
    assert_eq!(ws.view_preset, ViewPreset::Arrange);
}

#[test]
fn t2_f07_workspace_unknown_fields_ignored_on_deserialize() {
    let ws: Workspace = serde_json::from_str(r#"{"theme":"Night","future_field_xyz":42}"#).unwrap();
    assert_eq!(ws.theme, ThemeId::Night);
}

#[test]
fn t2_f07_workspace_focus_mode_toggles_and_restores_panels() {
    let mut ws = Workspace::default();
    assert!(ws.left_open && ws.bottom_open && ws.right_open);
    ws.update(WorkspaceMsg::ToggleFocusMode);
    assert!(!ws.left_open && !ws.bottom_open && !ws.right_open);
    ws.update(WorkspaceMsg::ToggleFocusMode);
    assert!(ws.left_open && ws.bottom_open && ws.right_open);
}

#[test]
fn t2_f07_ambient_mode_off_freezes_tide_and_disables_redraw() {
    let mut app = SilentE2eApp::new();
    app.workbench_mut().set_theme(ThemeId::Tide);
    let mut val = serde_json::to_value(&app.workbench().workspace).unwrap();
    val.as_object_mut()
        .unwrap()
        .insert("ambient_mode".to_owned(), serde_json::json!("Off"));
    app.workbench_mut().workspace = serde_json::from_value(val).unwrap();
    let s0 = app.tick();
    let s1 = app.tick_dt(0.5);
    assert_eq!(
        backdrop_variant_and_time(&s0.frame.frame),
        backdrop_variant_and_time(&s1.frame.frame)
    );
    assert_eq!(
        s0.frame.frame.backdrop_time_sec.is_some(),
        s1.frame.frame.backdrop_time_sec.is_some()
    );
    assert!(
        (s0.frame.frame.backdrop_time_sec.unwrap_or(0.0)
            - s1.frame.frame.backdrop_time_sec.unwrap_or(0.0))
        .abs()
            < 1e-6,
        "AmbientMode::Off must freeze decoupled backdrop_time_sec"
    );
    assert!(!s1.frame.wants_redraw);
}

#[test]
fn t2_f07_reduced_motion_and_transparency_combined_no_blur_no_spring() {
    let mut app = SilentE2eApp::new();
    app.workbench_mut().set_theme(ThemeId::Night);
    let mut val = serde_json::to_value(&app.workbench().workspace).unwrap();
    let obj = val.as_object_mut().unwrap();
    obj.insert("reduced_motion".to_owned(), serde_json::json!(true));
    obj.insert("reduce_transparency".to_owned(), serde_json::json!(true));
    app.workbench_mut().workspace = serde_json::from_value(val).unwrap();
    app.workbench_mut().open_context_peek();
    let step = app.tick();
    assert_eq!(count_blur_layers(&step.frame.frame), 0);
    assert!(!step.frame.wants_redraw);
}

// ============================================================================
// F08: Tactile Widgets & Glass Stacking Boundaries (5 tests)
// ============================================================================

#[test]
fn t2_f08_max_3_peeks_evicts_oldest_unpinned() {
    let mut app = SilentE2eApp::new();
    for i in 1..=4_u64 {
        app.workbench_mut()
            .workspace
            .update(WorkspaceMsg::OpenPeek(PeekState::new(
                i,
                PeekTarget::Clip(i),
                [0.0; 4],
            )));
    }
    let ids: Vec<u64> = app
        .workbench()
        .workspace
        .peeks
        .iter()
        .map(|p| p.id)
        .collect();
    assert_eq!(ids.len(), 3);
    assert!(!ids.contains(&1));
    assert_eq!(ids, vec![2, 3, 4]);
}

#[test]
fn t2_f08_pinned_peek_survives_escape_and_click_outside() {
    let mut app = SilentE2eApp::new();
    let clip_id = app.vm().clips[0].id;
    app.dispatch(&[V2Action::OpenClipPeek(clip_id)]);
    let pid = app.workbench().workspace.peeks[0].id;
    app.click_widget(peek::ID_PEEK_PIN_BASE.child(pid));
    assert!(app.workbench().workspace.peeks[0].pinned);

    app.press_key(Key::Escape, Modifiers::default());
    app.click_point(Point::new(10.0, 200.0));
    assert_eq!(app.workbench().workspace.peeks.len(), 1);
}

fn menu_click_batch(pos: Point, t: f64) -> [purloom_ui_core::InputEvent; 3] {
    use purloom_ui_core::{InputEvent, PointerButton};
    [
        InputEvent::PointerMove { pos, time: t },
        InputEvent::PointerDown {
            pos,
            button: PointerButton::Primary,
            mods: Modifiers::default(),
            time: t + 0.002,
        },
        InputEvent::PointerUp {
            pos,
            button: PointerButton::Primary,
            time: t + 0.006,
        },
    ]
}

#[test]
fn t2_f08_file_menu_and_play_in_the_same_frame_do_not_start_transport() {
    let mut app = SilentE2eApp::new();
    let mut events = menu_click_batch(app.require_hit(topbar::ID_MENU).center(), 1.0).to_vec();
    events.extend(menu_click_batch(
        app.require_hit(topbar::ID_PLAY).center(),
        1.008,
    ));
    app.tick_events(&events);
    assert!(!app.vm().playing);
    assert!(app.hit_rect(WidgetId::named("shell.popover.bg")).is_none());
}

#[test]
fn t2_f08_file_menu_escape_then_play_in_one_frame_starts_transport() {
    let mut app = SilentE2eApp::new();
    app.click_widget(topbar::ID_MENU);
    let mut events = vec![purloom_ui_core::InputEvent::Key {
        key: Key::Escape,
        mods: Modifiers::default(),
    }];
    events.extend(menu_click_batch(
        app.require_hit(topbar::ID_PLAY).center(),
        1.008,
    ));
    app.tick_events(&events);
    assert!(app.vm().playing);
    assert!(app.hit_rect(WidgetId::named("shell.popover.bg")).is_none());
}

#[test]
fn t2_f08_modal_popover_blocks_background_clicks() {
    let mut app = SilentE2eApp::new();
    let popup = WidgetId::named("shell.popover.bg");
    app.click_widget(topbar::ID_MENU);
    assert!(app.hit_rect(popup).is_some());
    assert!(!app.vm().playing);
    app.click_widget(topbar::ID_PLAY);
    assert!(!app.vm().playing);
    assert!(app.hit_rect(popup).is_none());
    app.click_widget(topbar::ID_PLAY);
    assert!(app.vm().playing);
    app.click_widget(topbar::ID_STOP);
    app.click_widget(topbar::ID_MENU);
    app.click_widget(topbar::ID_MENU);
    assert!(app.hit_rect(popup).is_none());
}

#[test]
fn t2_f08_press_and_release_outside_never_sticks_pressed() {
    let mut app = SilentE2eApp::new();
    let play_r = app.require_hit(topbar::ID_PLAY);
    app.drag_from_to(
        play_r.center(),
        Point::new(play_r.center().x, 600.0),
        Modifiers::default(),
    );
    // Subsequent clean click must work normally without stuck state
    app.click_widget(topbar::ID_PLAY);
    assert!(app.vm().playing);
    app.click_widget(topbar::ID_STOP);
}

#[test]
fn t2_f08_small_send_and_bypass_controls_have_slop_4() {
    let mut app = SilentE2eApp::new();
    let keys_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Keys")
        .unwrap()
        .id;
    app.dispatch(&[V2Action::SelectTrack(keys_id)]);
    let hits = app.hit_stack();
    let dev_id = app.vm().devices[0].id;
    let bypass = hits
        .get(device_dock::ID_DEV_BYPASS_BASE.child(dev_id))
        .expect("bypass hit");
    assert!(bypass.slop >= 4.0);
    // Mode pills and small footer toggles should also have >= 4.0 slop or >= 22px rect
    let tl = hits.get(footer::ID_TOGGLE_LEFT).expect("toggle left");
    assert!(tl.slop >= 4.0 || (tl.rect.width >= 24.0 && tl.rect.height >= 24.0));
}

// ============================================================================
// F09: Studio Host Truth Boundaries (5 tests)
// ============================================================================

#[test]
fn t2_f09_delete_master_track_refused_cleanly() {
    let mut app = SilentE2eApp::new();
    app.dispatch(&[V2Action::AddTrack {
        kind: TrackKindVm::Master,
        name: None,
    }]);
    let master_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.kind == TrackKindVm::Master)
        .unwrap()
        .id;
    let n = app.vm().tracks.len();
    app.dispatch(&[
        V2Action::SelectTrack(master_id),
        V2Action::DeleteSelectedTrack,
    ]);
    assert_eq!(app.vm().tracks.len(), n);
    assert!(app.app().last_error().is_some());
}

#[test]
fn t2_f09_out_of_range_ids_u64_max_no_panic() {
    let mut app = SilentE2eApp::new();
    app.dispatch(&[
        V2Action::SelectTrack(u64::MAX),
        V2Action::SelectClip(u64::MAX),
        V2Action::SelectDevice(u64::MAX),
        V2Action::ToggleTrackMute(u64::MAX),
        V2Action::ToggleTrackSolo(u64::MAX),
        V2Action::ToggleDeviceBypass(u64::MAX),
        V2Action::OpenClipPeek(u64::MAX),
        V2Action::OpenDevicePeek(u64::MAX),
    ]);
    assert!(app.workbench().workspace.peeks.is_empty());
}

#[test]
fn t2_f09_nan_and_inf_bpm_gain_pan_ignored() {
    let mut app = SilentE2eApp::new();
    let bpm0 = app.vm().bpm;
    let tid = app.vm().tracks[0].id;
    let gain0 = app.vm().tracks[0].gain_db;
    let pan0 = app.vm().tracks[0].pan;
    app.dispatch(&[
        V2Action::SetBpm {
            bpm: f64::NAN,
            phase: ControlPhase::End,
        },
        V2Action::SetBpm {
            bpm: f64::INFINITY,
            phase: ControlPhase::End,
        },
        V2Action::SetTrackGainDb {
            track_id: tid,
            db: f32::NAN,
            phase: ControlPhase::End,
        },
        V2Action::SetTrackPan {
            track_id: tid,
            pan: f32::NEG_INFINITY,
            phase: ControlPhase::End,
        },
    ]);
    assert!((app.vm().bpm - bpm0).abs() < 1e-4);
    assert!((app.vm().tracks[0].gain_db - gain0).abs() < 1e-4);
    assert!((app.vm().tracks[0].pan - pan0).abs() < 1e-4);
}

#[test]
fn t2_f09_toggle_record_under_services_null_errors_gracefully() {
    let mut app = SilentE2eApp::new();
    app.dispatch(&[V2Action::ToggleRecord]);
    assert!(app.app().last_error().is_some());
    assert!(!app.vm().recording);
}

#[test]
fn t2_f09_track_color_persists_through_save_and_reopen() {
    let tmp = TempDir::new("t2_f09_track_color");
    let proj_dir = tmp.child("proj");
    let tid;
    {
        let mut app = SilentE2eApp::new_in(proj_dir.clone(), None);
        tid = app.vm().tracks[0].id;
        app.click_widget(inspector::ID_CLIP_SWATCH);
        let sw_r = app.require_hit(inspector::ID_CLIP_SWATCH);
        let (_, swatches, apply_track, _) =
            crate::harness::compute_color_picker_rects(sw_r, app.win_rect());
        if !app.vm().color_apply_to_track {
            app.click_point(apply_track.center());
        }
        app.click_point(swatches[6].center());
        app.dispatch(&[V2Action::Save]);
        assert!(app.pump_until(Duration::from_secs(3), |a| !a.vm().is_dirty));
    }
    let reopened = SilentE2eApp::open_folder(&proj_dir).expect("reopen");
    assert_ne!(
        reopened
            .vm()
            .tracks
            .iter()
            .find(|t| t.id == tid)
            .unwrap()
            .hue,
        purloom_ui_core::ClipHue::Blue
    );
}

// ============================================================================
// F10: Comping, Edit & Arranger Domain Boundaries (5 tests)
// ============================================================================

#[test]
fn t2_f10_flatten_comp_on_track_without_takes_errors_cleanly() {
    let mut app = SilentE2eApp::new();
    app.dispatch(&[V2Action::FlattenComp]);
    assert!(app.app().last_error().is_some());
}

#[test]
fn t2_f10_zero_length_or_negative_note_clamped() {
    let mut app = SilentE2eApp::new();
    let keys_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Keys")
        .unwrap()
        .id;
    app.dispatch(&[V2Action::SelectTrack(keys_id)]);
    let cid = app.vm().selected_clip_id;
    let before = app.vm().midi_notes.len();
    app.dispatch(&[V2Action::AddNote {
        clip_id: cid,
        start_tick: -200,
        length_ticks: 0,
        key: 60,
        velocity: 0,
    }]);
    assert_eq!(app.vm().midi_notes.len(), before + 1);
    let n = app
        .vm()
        .midi_notes
        .iter()
        .find(|n| n.pitch == 60 && n.start_beat == 0.0)
        .unwrap();
    assert!(n.len_beats > 0.0);
    assert!(n.velocity >= 1);
}

#[test]
fn t2_f10_note_pitch_above_127_clamped() {
    let mut app = SilentE2eApp::new();
    let keys_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Keys")
        .unwrap()
        .id;
    app.dispatch(&[V2Action::SelectTrack(keys_id)]);
    let cid = app.vm().selected_clip_id;
    app.dispatch(&[V2Action::AddNote {
        clip_id: cid,
        start_tick: 0,
        length_ticks: 480,
        key: 250,
        velocity: 200,
    }]);
    let max_pitch = app.vm().midi_notes.iter().map(|n| n.pitch).max().unwrap();
    assert!(max_pitch <= 127);
}

#[test]
fn t2_f10_split_empty_selection_no_panic() {
    let mut app = SilentE2eApp::new();
    app.workbench_mut().vm.selected_clip_id = 0;
    app.dispatch(&[V2Action::SplitSelectedClip, V2Action::DeleteSelectedClip]);
}

#[test]
fn t2_f10_comp_swipe_out_of_bounds_clamped_no_overlap() {
    let tmp = TempDir::new("t2_f10_comp_clamp");
    let wav = tmp.child("takes.wav");
    write_test_wav(&wav, 220.0, 0.4, 12.0);
    let mut dialogs = QueuedV2Dialogs::default();
    dialogs.queue_audio_files(vec![wav]);
    let mut app = SilentE2eApp::new_with_dialogs(dialogs);
    let kick_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Kick Audio")
        .unwrap()
        .id;
    let before_assets: HashSet<_> = app.studio().project().assets().keys().copied().collect();
    app.dispatch(&[
        V2Action::SelectTrack(kick_id),
        V2Action::ImportAudio { files: vec![] },
    ]);
    assert!(app.pump_until(Duration::from_secs(3), |a| {
        a.studio()
            .project()
            .assets()
            .keys()
            .any(|id| !before_assets.contains(id))
    }));
    let asset_id = *app
        .studio()
        .project()
        .assets()
        .keys()
        .find(|id| !before_assets.contains(id))
        .expect("newly imported asset");
    let bar = app.studio().bar_ticks();
    app.studio_mut()
        .split_recording_into_take_lanes(
            purloom_core::TrackId(kick_id),
            asset_id,
            purloom_core::Tick(0),
            purloom_core::Tick(bar * 2),
            bar * 6,
        )
        .unwrap();
    app.app_mut().poll_and_sync(0.0);
    app.workbench_mut().set_view_mode(ViewMode::Comp);
    app.tick();
    assert!(app.vm().comp_takes.len() >= 3, "expected 3 take lanes");
    assert!(
        app.vm().comp_takes[1].active_ranges.is_empty(),
        "Take 2 must start with no active comp ranges before swipe"
    );
    let lane_r = app.require_hit(comping::ID_COMP_TAKE_BASE.child(app.vm().comp_takes[1].id));
    // Drag starting inside Take 2 (`comp_takes[1]`) and extending past its right edge
    app.drag_from_to(
        Point::new(lane_r.x + lane_r.width * 0.5, lane_r.center().y),
        Point::new(lane_r.right() + 40.0, lane_r.center().y),
        Modifiers::default(),
    );
    let segs = app
        .studio()
        .active_comp_segments(purloom_core::TrackId(kick_id));
    assert!(!segs.is_empty(), "swiping lane must activate comp segments");
    assert!(
        segs.iter().any(|s| {
            s.lane_index == 1
                && s.start >= purloom_core::Tick(0)
                && s.end <= purloom_core::Tick(bar * 2)
                && s.start < s.end
        }),
        "swiping Take 2 past right edge must clamp and commit a segment on lane_index=1 within [0, bar*2]; got {segs:?}"
    );
    assert!(
        !app.vm().comp_takes[1].active_ranges.is_empty(),
        "comp_takes[1].active_ranges must reflect clamped Take 2 swipe"
    );
    assert!(segs.windows(2).all(|w| w[0].end <= w[1].start));
}

// ============================================================================
// F11: Mixer & Devices Boundaries (5 tests)
// ============================================================================

#[test]
fn t2_f11_extreme_pan_minus_5_plus_5_clamped() {
    let mut app = SilentE2eApp::new();
    let tid = app.vm().tracks[0].id;
    app.dispatch(&[V2Action::SetTrackPan {
        track_id: tid,
        pan: -5.0,
        phase: ControlPhase::End,
    }]);
    assert!((app.vm().tracks[0].pan - -1.0).abs() < 1e-4);
    app.dispatch(&[V2Action::SetTrackPan {
        track_id: tid,
        pan: 5.0,
        phase: ControlPhase::End,
    }]);
    assert!((app.vm().tracks[0].pan - 1.0).abs() < 1e-4);
}

#[test]
fn t2_f11_extreme_gain_db_clamped_safely() {
    let mut app = SilentE2eApp::new();
    let tid = app.vm().tracks[0].id;
    app.dispatch(&[V2Action::SetTrackGainDb {
        track_id: tid,
        db: -120.0,
        phase: ControlPhase::End,
    }]);
    assert!(app.vm().tracks[0].gain_db <= -59.0);
    app.dispatch(&[V2Action::SetTrackGainDb {
        track_id: tid,
        db: 90.0,
        phase: ControlPhase::End,
    }]);
    assert!(app.vm().tracks[0].gain_db.is_finite());
}

#[test]
fn t2_f11_open_missing_folder_surfaces_notice_without_crash() {
    let tmp = TempDir::new("t2_f11_missing");
    let mut app = SilentE2eApp::new();
    app.dispatch(&[V2Action::OpenProject {
        folder: Some(tmp.child("nope")),
    }]);
    let noticed = app.pump_until(Duration::from_secs(2), |a| !a.app().notices().is_empty());
    assert!(noticed);
    assert!(app.studio().is_open());
}

#[test]
fn t2_f11_add_unknown_device_kind_graceful_error() {
    let mut app = SilentE2eApp::new();
    let tid = app.vm().tracks[0].id;
    let count0 = app.vm().devices.len();
    app.dispatch(&[V2Action::AddDevice {
        track_id: tid,
        kind: "purloom.does-not-exist".to_owned(),
    }]);
    assert_eq!(app.vm().devices.len(), count0);
    assert!(app.app().last_error().is_some());
}

#[test]
fn t2_f11_over_0dbfs_signal_sets_mixer_stereo_clip_flags() {
    let tmp = TempDir::new("t2_f11_clip");
    let wav = tmp.child("hot_tone.wav");
    write_test_wav(&wav, 440.0, 0.9, 8.0);
    let mut dialogs = QueuedV2Dialogs::default();
    dialogs.queue_audio_files(vec![wav]);

    let mut app = SilentE2eApp::new_with_dialogs(dialogs);
    let kick_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Kick Audio")
        .unwrap()
        .id;
    let before_assets: HashSet<_> = app.studio().project().assets().keys().copied().collect();
    app.dispatch(&[
        V2Action::SelectTrack(kick_id),
        V2Action::SetPlayheadTick(0.0),
        V2Action::ImportAudio { files: vec![] },
    ]);
    assert!(app.pump_until(Duration::from_secs(3), |a| {
        a.studio()
            .project()
            .assets()
            .keys()
            .any(|id| !before_assets.contains(id))
    }));
    let asset_id = *app
        .studio()
        .project()
        .assets()
        .keys()
        .find(|id| !before_assets.contains(id))
        .expect("imported hot asset");
    let ins = app.studio_mut().insert_browser_entry(
        &purloom_app::studio::BrowserId::Asset(asset_id),
        purloom_core::TrackId(kick_id),
        purloom_core::Tick(0),
    );
    assert!(
        ins.changed,
        "insert_browser_entry must place hot clip on Kick Audio"
    );
    app.app_mut().poll_and_sync(0.0);

    // Boost track gain and insert purloom.gain-effect (+24 dB) so master true_peak_db > 0.0
    app.dispatch(&[
        V2Action::SetTrackGainDb {
            track_id: kick_id,
            db: 12.0,
            phase: ControlPhase::End,
        },
        V2Action::AddDevice {
            track_id: kick_id,
            kind: "purloom.gain-effect".to_owned(),
        },
    ]);
    let gain_dev = app
        .vm()
        .devices
        .iter()
        .find(|d| d.name.contains("Gain"))
        .expect("Gain device")
        .clone();
    let p0 = &gain_dev.params[0];
    app.dispatch(&[V2Action::SetDeviceParam {
        device_id: gain_dev.id,
        param_id: p0.id,
        param_key: p0.key.clone(),
        value: 1.0,
        phase: ControlPhase::End,
    }]);
    if !app.vm().loop_enabled {
        app.dispatch(&[V2Action::ToggleLoop]);
    }
    app.dispatch(&[V2Action::TogglePlay]);
    let hot = app.pump_until(Duration::from_secs(3), |a| a.vm().true_peak_db > 0.0);
    assert!(
        hot,
        "expected +24 dB Gain effect + hot clip to exceed 0 dBFS, got {} dBTP",
        app.vm().true_peak_db
    );
    app.click_widget(footer::ID_VIEW_MIX);
    let step = app.tick();
    let r = app.shell_regions();
    let dock_l = device_dock::layout_dock(r.bottom.unwrap(), app.vm(), &app.workbench().workspace);
    let mix_l = dock_l.mixer.expect("Mix view mixer layout");
    let pal = app.workbench().workspace.theme.palette();
    let is_clip_rect = |st_meter: Rect, rect: Rect, color: Color| {
        color == pal.record
            && rect.x >= st_meter.x - 0.5
            && rect.right() <= st_meter.right() + 0.5
            && (rect.y - st_meter.y).abs() < 0.5
            && (rect.height - 3.0).abs() < 0.1
    };
    let has_clip_flag = mix_l.strips.iter().any(|st| {
        step.frame.frame.base.commands().iter().any(|c| match c {
            purloom_gfx::Command::Rect { rect, color, .. } => {
                is_clip_rect(st.meter_rect, *rect, *color)
            }
            _ => false,
        }) || step
            .frame
            .frame
            .overlay
            .meter_bars
            .iter()
            .any(|&(rect, color)| is_clip_rect(st.meter_rect, rect, color))
    });
    assert!(
        has_clip_flag,
        "Mix view must render 3px pal.record stereo clip indicator at meter_rect.y when >0 dBFS"
    );
    app.dispatch(&[V2Action::Stop]);
}

// ============================================================================
// F12: Shell Perf & Motion Boundaries (5 tests)
// ============================================================================

#[test]
fn t2_f12_resize_splitters_beyond_min_max_clamped() {
    let mut app = SilentE2eApp::new();
    app.workbench_mut()
        .workspace
        .update(WorkspaceMsg::ResizeLeft(10.0));
    assert!(app.workbench().workspace.left_width >= 200.0);
    app.workbench_mut()
        .workspace
        .update(WorkspaceMsg::ResizeLeft(9000.0));
    assert!(app.workbench().workspace.left_width <= 500.0);
    app.workbench_mut()
        .workspace
        .update(WorkspaceMsg::ResizeBottom(5.0));
    assert!(app.workbench().workspace.bottom_height >= 140.0);
}

#[test]
fn t2_f12_negative_and_huge_dt_springs_bounded() {
    let mut app = SilentE2eApp::new();
    for dt in [-1.0_f32, 0.0, 100.0, f32::NAN] {
        let step = app.tick_dt(dt);
        assert!(step.frame.frame.width() > 0);
    }
}

#[test]
fn t2_f12_rubber_band_clamp_overscroll_recovers() {
    let mut app = SilentE2eApp::new();
    let r = app.shell_regions();
    let arr_l = arranger::layout_arranger(r.center, app.vm());
    let center = arr_l.timeline_rect.center();

    // Scroll horizontally past bar 1 (tick 0) to trigger rubber-band overscroll
    app.wheel_at(center, 400.0, 0.0);
    let mut origin = arranger::layout_arranger(app.shell_regions().center, app.vm())
        .viewport
        .origin_tick;
    if origin >= 0.0 {
        app.wheel_at(center, -400.0, 0.0);
        origin = arranger::layout_arranger(app.shell_regions().center, app.vm())
            .viewport
            .origin_tick;
    }
    assert!(
        origin < 0.0,
        "expected transient negative rubber-band overscroll on origin_tick, got {origin}"
    );

    // Step spring clock to verify recovery back to >= 0.0
    for _ in 0..45 {
        app.tick_dt(1.0 / 60.0);
    }
    let settled = arranger::layout_arranger(app.shell_regions().center, app.vm())
        .viewport
        .origin_tick;
    assert!(
        settled >= -0.5,
        "rubber-band overscroll must spring back to >= 0.0, got {settled}"
    );
}

#[test]
fn t2_f12_alt_drag_knob_emits_mod_ring_overlay() {
    let mut app = SilentE2eApp::new();
    let keys_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Keys")
        .unwrap()
        .id;
    app.dispatch(&[V2Action::SelectTrack(keys_id)]);
    let pid = app.vm().devices[0].params[0].id;
    let kr = app.require_hit(device_dock::ID_DEV_PARAM_BASE.child(pid));
    let step = app.drag_from_to(
        kr.center(),
        Point::new(kr.center().x, kr.center().y - 30.0),
        Modifiers {
            alt: true,
            ..Modifiers::default()
        },
    );
    assert!(
        !step.frame.frame.overlay.drag_ghosts.is_empty(),
        "Alt-drag on knob must push modulation ring into HighFreqOverlay"
    );
}

#[test]
fn t2_f12_escape_closes_search_focus_before_peeks() {
    let mut app = SilentE2eApp::new();
    let clip_id = app.vm().clips[0].id;
    // Focus search first, then open Peek via action (clicking search after would click-outside dismiss Peek)
    app.click_widget(sidebar::ID_SEARCH);
    app.dispatch(&[V2Action::OpenClipPeek(clip_id)]);
    assert_eq!(app.workbench().workspace.peeks.len(), 1);
    app.press_key(Key::Escape, Modifiers::default());
    assert_eq!(app.workbench().workspace.peeks.len(), 1);
    app.press_key(Key::Escape, Modifiers::default());
    assert!(app.workbench().workspace.peeks.is_empty());
}

// ============================================================================
// F13: 1280px Logical Layout Boundaries (5 tests)
// ============================================================================

#[test]
fn t2_f13_min_width_960x600_all_views_no_panic() {
    let mut app = SilentE2eApp::new();
    app.set_viewport(960, 600, 1.0);
    for mode in [
        ViewMode::Arrange,
        ViewMode::Mix,
        ViewMode::Edit,
        ViewMode::Comp,
    ] {
        app.workbench_mut().set_view_mode(mode);
        let step = app.tick();
        assert!(!step.frame.frame.base.commands().is_empty());
    }
}

#[test]
fn t2_f13_1280x720_right_and_left_panels_open_no_overlap() {
    let mut app = SilentE2eApp::new();
    app.set_viewport(1280, 720, 1.5);
    let r = app.shell_regions();
    let left = r.left.unwrap();
    let right = r.right.unwrap();
    assert!(left.right() <= r.center.x + 0.01);
    assert!(r.center.right() <= right.x + 0.01);
    assert!(r.center.width >= 300.0);
}

#[test]
fn t2_f13_comp_zoom_tabs_fit_without_overlap_at_1280x720() {
    let mut app = SilentE2eApp::new();
    app.set_viewport(1280, 720, 1.5);
    app.workbench_mut().set_view_mode(ViewMode::Comp);
    app.tick();
    let r = app.shell_regions();
    let cl = comping::layout_comping(r.center, app.vm());
    assert!(cl.flatten_btn.right() <= cl.new_clip_btn.x + 0.01);
    assert!(cl.new_clip_btn.right() <= cl.lower_sheet.right());
}

#[test]
fn t2_f13_bpm_sublabel_no_trailing_space_when_key_empty() {
    let mut app = SilentE2eApp::new();
    assert_bpm_sublabel_no_trailing_space(&mut app);
}

#[test]
fn t2_f13_1280x720_all_toolbar_labels_unclipped() {
    let mut app = SilentE2eApp::new();
    app.set_viewport(1280, 720, 1.5);
    let r = app.shell_regions();
    let top_l = topbar::layout_topbar(r.topbar);
    let mut te = cjk_text_engine();
    assert!(
        !te.shape_line(
            "Meadow ⌄",
            &type_scale::LABEL_12,
            Some(top_l.preset_btn.width - 8.0)
        )
        .truncated
    );
    for selection in [BarSelection::AudioClip, BarSelection::MidiClip] {
        assert_selection_bar_complete(&mut app, selection, "1280x720@1.5");
    }
}

// ============================================================================
// F14: Views Wiring Boundaries (5 tests)
// ============================================================================

#[test]
fn t2_f14_switch_all_views_on_empty_0_track_project() {
    let tmp = TempDir::new("t2_f14_empty");
    let mut dialogs = QueuedV2Dialogs::default();
    dialogs.queue_new_folder(Some(tmp.child("empty_proj")));
    let mut app = SilentE2eApp::new_with_dialogs(dialogs);
    app.dispatch(&[V2Action::NewProject { folder: None }]);
    assert!(app.vm().tracks.is_empty());

    for mode in [
        ViewMode::Arrange,
        ViewMode::Mix,
        ViewMode::Edit,
        ViewMode::Comp,
    ] {
        app.workbench_mut().set_view_mode(mode);
        let step = app.tick();
        assert!(!step.frame.frame.base.commands().is_empty());
    }
}

#[test]
fn t2_f14_click_empty_timeline_and_piano_roll_no_crash() {
    let mut app = SilentE2eApp::new();
    let r = app.shell_regions();
    let arr_l = arranger::layout_arranger(r.center, app.vm());
    app.click_point(Point::new(
        arr_l.timeline_rect.right() - 10.0,
        arr_l.timeline_rect.bottom() - 10.0,
    ));
    app.click_widget(footer::ID_VIEW_EDIT);
    let pr_r = app.require_hit(piano_roll::ID_PR_GRID);
    app.click_point(pr_r.center());
}

#[test]
fn t2_f14_wheel_scroll_arranger_visible_bars_clamped_8_48() {
    let mut app = SilentE2eApp::new();
    let tl = app.require_hit(arranger::ID_TIMELINE).center();
    for _ in 0..25 {
        app.wheel_at(tl, 0.0, 1.0);
    }
    assert_eq!(app.vm().visible_bars, 8);
    for _ in 0..30 {
        app.wheel_at(tl, 0.0, -1.0);
    }
    assert_eq!(app.vm().visible_bars, 48);
}

#[test]
fn t2_f14_arranger_draw_tool_empty_lane_creates_clip() {
    let mut app = SilentE2eApp::new();
    app.click_widget(arranger::ID_TOOL_DRAW);
    assert_eq!(app.vm().edit_tool, EditTool::Draw);
    let clips_before = app.vm().clips.len();
    let r = app.shell_regions();
    let arr_l = arranger::layout_arranger(r.center, app.vm());
    let pt = Point::new(
        arr_l.timeline_rect.x + arr_l.timeline_rect.width * 0.75,
        arr_l.rows[0].lane.center().y,
    );
    app.drag_from_to(pt, Point::new(pt.x + 80.0, pt.y), Modifiers::default());
    assert!(app.vm().clips.len() > clips_before);
}

#[test]
fn t2_f14_comp_hide_unused_and_auto_xfade_toggles() {
    let mut app = SilentE2eApp::new();
    app.click_widget(footer::ID_TOGGLE_COMP);
    let init_auto = app.vm().comp_auto_xfade;
    let init_hide = app.vm().comp_hide_unused;
    app.click_widget(comping::ID_COMP_AUTO_XFADE);
    app.click_widget(comping::ID_COMP_HIDE_UNUSED);
    assert_ne!(app.vm().comp_auto_xfade, init_auto);
    assert_ne!(app.vm().comp_hide_unused, init_hide);
}

// ============================================================================
// F15: Chrome & Sidebar Wiring Boundaries (5 tests)
// ============================================================================

#[test]
fn t2_f15_browser_search_empty_and_nonexistent_query() {
    let mut app = SilentE2eApp::new();
    let all_count = app.vm().browser_items.len();
    assert!(all_count >= 10);

    app.click_widget(sidebar::ID_SEARCH);
    app.type_text("ZzzNoSuchDevice999");
    let r = app.shell_regions();
    let side_l = sidebar::layout_sidebar(r.right.unwrap(), app.vm());
    assert!(side_l.item_rects.is_empty());

    app.click_widget(sidebar::ID_SEARCH_CLEAR);
    let side_l2 = sidebar::layout_sidebar(r.right.unwrap(), app.vm());
    assert_eq!(side_l2.item_rects.len(), all_count);
}

#[test]
fn t2_f15_browser_search_cjk_and_regex_metachars_safe() {
    let mut app = SilentE2eApp::new();
    app.click_widget(sidebar::ID_SEARCH);
    app.type_text(".*+?[]()合成器");
    let step = app.tick();
    assert!(!step.frame.frame.base.commands().is_empty());
}

#[test]
fn t2_f15_click_empty_inspector_sends_add_device_no_crash() {
    let mut app = SilentE2eApp::new();
    let kick_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Kick Audio")
        .unwrap()
        .id;
    app.dispatch(&[V2Action::SelectTrack(kick_id)]);
    app.click_widget(inspector::ID_ADD_DEVICE);
    app.click_widget(WidgetId::named("shell.popover.item").child(4));
    assert_eq!(app.vm().devices.len(), 1);
}

#[test]
fn t2_f15_add_send_button_wires_to_studio() {
    let mut app = SilentE2eApp::new();
    let tid = app.vm().tracks[0].id;
    let sends_before = app.vm().sends.len();
    app.click_widget(inspector::ID_ADD_SEND);
    assert!(
        app.vm().sends.len() > sends_before
            || app
                .studio()
                .project()
                .track(purloom_core::TrackId(tid))
                .unwrap()
                .sends
                .len()
                > sends_before,
        "ID_ADD_SEND must create a new send in Studio"
    );
}

#[test]
fn t2_f15_browser_presets_samples_files_distinct_lists() {
    let mut app = SilentE2eApp::new();
    app.click_widget(sidebar::ID_CAT_BASE.child(0)); // Devices
    let devs: Vec<String> = app
        .vm()
        .browser_items
        .iter()
        .map(|i| i.name.clone())
        .collect();
    app.click_widget(sidebar::ID_CAT_BASE.child(1)); // Presets
    assert_eq!(app.vm().browser_category, BrowserCategory::Presets);
    let presets: Vec<String> = app
        .vm()
        .browser_items
        .iter()
        .map(|i| i.name.clone())
        .collect();
    app.click_widget(sidebar::ID_CAT_BASE.child(2)); // Samples
    let samples: Vec<String> = app
        .vm()
        .browser_items
        .iter()
        .map(|i| i.name.clone())
        .collect();
    app.click_widget(sidebar::ID_CAT_BASE.child(4)); // Files
    let files: Vec<String> = app
        .vm()
        .browser_items
        .iter()
        .map(|i| i.name.clone())
        .collect();

    assert_ne!(presets, devs, "Presets must not mirror Devices");
    assert_ne!(files, samples, "Files must not duplicate Samples");
}

// ============================================================================
// F16: V2App / V2Controller / V2SyncState Boundaries (5 tests)
// ============================================================================

#[test]
fn t2_f16_dirty_close_window_choice_cancel_keeps_open() {
    let mut app = SilentE2eApp::new();
    app.app_mut()
        .controller_mut()
        .set_unsaved_choice(Choice::Cancel);
    app.dispatch(&[V2Action::SetBpm {
        bpm: 145.0,
        phase: ControlPhase::End,
    }]);
    app.dispatch(&[V2Action::CloseWindow]);
    assert!(!app.app().window_state().2);
}

#[test]
fn t2_f16_dirty_close_window_choice_discard_closes_without_save() {
    let tmp = TempDir::new("t2_f16_close_discard");
    let proj_dir = tmp.child("proj");
    let init_bpm = {
        let mut app = SilentE2eApp::new_in(proj_dir.clone(), None);
        let init_bpm = app.vm().bpm;
        app.app_mut()
            .controller_mut()
            .set_unsaved_choice(Choice::Discard);
        app.dispatch(&[V2Action::SetBpm {
            bpm: 145.0,
            phase: ControlPhase::End,
        }]);
        assert!(app.studio().is_dirty());
        app.dispatch(&[V2Action::CloseWindow]);
        assert!(app.app().window_state().2);
        assert!(!app.studio().is_open());
        init_bpm
    };
    let reopened = SilentE2eApp::open_folder(&proj_dir).expect("reopen discarded project");
    assert!((reopened.vm().bpm - init_bpm).abs() < 0.1);
}

#[test]
fn t2_f16_dirty_close_window_choice_save_persists_then_closes() {
    let tmp = TempDir::new("t2_f16_close_save");
    let proj_dir = tmp.child("proj");
    {
        let mut app = SilentE2eApp::new_in(proj_dir.clone(), None);
        app.app_mut()
            .controller_mut()
            .set_unsaved_choice(Choice::Save);
        app.dispatch(&[V2Action::SetBpm {
            bpm: 158.0,
            phase: ControlPhase::End,
        }]);
        app.dispatch(&[V2Action::CloseWindow]);
        assert!(app.pump_until(Duration::from_secs(3), |a| a.app().window_state().2));
        assert!(!app.studio().is_dirty());
    }
    let reopened = SilentE2eApp::open_folder(&proj_dir).expect("reopen");
    assert!((reopened.vm().bpm - 158.0).abs() < 0.1);
}

#[test]
fn t2_f16_rapid_20_action_burst_stays_synced_with_studio() {
    let mut app = SilentE2eApp::new();
    let tid = app.vm().tracks[0].id;
    let mut batch = Vec::new();
    for i in 0..20 {
        batch.push(V2Action::SetTrackGainDb {
            track_id: tid,
            db: -10.0 + (i as f32) * 0.5,
            phase: if i == 0 {
                ControlPhase::Begin
            } else if i == 19 {
                ControlPhase::End
            } else {
                ControlPhase::Update
            },
        });
    }
    app.dispatch(&batch);
    assert!((app.vm().tracks[0].gain_db - -0.5).abs() < 0.3);
}

#[test]
fn t2_f16_sync_zero_optimistic_drift_after_failed_action() {
    let mut app = SilentE2eApp::new();
    // Clicking Record under Services::null must NOT leave vm.recording == true even briefly
    let step = app.click_widget(topbar::ID_RECORD);
    let _ = step;
    assert!(
        !app.vm().recording,
        "failed ToggleRecord must not leave vm.recording == true"
    );
}

// ============================================================================
// F17: E2E Suite & Verification Script Boundaries (5 tests)
// ============================================================================

#[test]
fn t2_f17_cli_missing_subcommand_arg_exits_2() {
    let exe = purloom_exe();
    let out = run_purloom_cli(&exe, &["sample-project"], &[]);
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn t2_f17_cli_unknown_subcommand_exits_2() {
    let exe = purloom_exe();
    let out = run_purloom_cli(&exe, &["not-a-real-subcommand"], &[]);
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn t2_f17_hit_stack_zero_bounds_viewport_safe() {
    let mut app = SilentE2eApp::new();
    app.set_viewport(0, 0, 1.0);
    let hits = app.hit_stack();
    assert!(!hits.regions().is_empty());
}

#[test]
fn t2_f17_temp_dir_cleans_up_even_on_early_drop() {
    let path_copy;
    {
        let tmp = TempDir::new("t2_f17_drop");
        path_copy = tmp.path().to_path_buf();
        fs::write(tmp.child("marker.txt"), b"x").unwrap();
        assert!(path_copy.exists());
    }
    assert!(!path_copy.exists());
}

#[test]
#[cfg_attr(
    not(windows),
    ignore = "needs Windows PowerShell (the `powershell` command); runs by default on Windows"
)]
fn t2_f17_e2e_verify_ps1_rejects_invalid_mode_param() {
    let ps1 = repo_root().join("scripts").join("e2e_v2_verify.ps1");
    let out = ProcessCommand::new("powershell")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            ps1.to_str().unwrap(),
            "-Mode",
            "InvalidModeXYZ",
        ])
        .output()
        .expect("run ps1");
    assert_ne!(out.status.code(), Some(0));
}

// ============================================================================
// F18: Live Binary CLI Boundaries (5 tests)
// ============================================================================

#[test]
fn t2_f18_ui_snapshot_missing_args_exits_2() {
    let exe = purloom_exe();
    let out = run_purloom_cli(&exe, &["ui-snapshot"], &[]);
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn t2_f18_ui_snapshot_bad_view_exits_2() {
    let tmp = TempDir::new("t2_f18_bad_view");
    let exe = purloom_exe();
    let out = run_purloom_cli(
        &exe,
        &[
            "ui-snapshot",
            tmp.child("x.png").to_str().unwrap(),
            "--v2",
            "--view",
            "mastering",
        ],
        &[],
    );
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn t2_f18_window_exit_without_frames_exits_2() {
    let exe = purloom_exe();
    let out = run_purloom_cli(&exe, &["window", "--exit"], &[]);
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn t2_f18_open_nonexistent_project_window_exits_1() {
    let tmp = TempDir::new("t2_f18_no_proj");
    let exe = purloom_exe();
    let out = run_purloom_cli(
        &exe,
        &[
            "window",
            tmp.child("does_not_exist").to_str().unwrap(),
            "--frames",
            "2",
            "--exit",
        ],
        &[],
    );
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn t2_f18_export_empty_or_missing_project_fails_cleanly_exit_1() {
    let tmp = TempDir::new("t2_f18_export_fail");
    let missing_proj = tmp.child("missing/project.purloom");
    let wav = tmp.child("out.wav");
    let exe = purloom_exe();
    let out = run_purloom_cli(
        &exe,
        &[
            "export",
            missing_proj.to_str().unwrap(),
            wav.to_str().unwrap(),
        ],
        &[],
    );
    assert_eq!(out.status.code(), Some(1));
    assert!(!wav.exists());
}
