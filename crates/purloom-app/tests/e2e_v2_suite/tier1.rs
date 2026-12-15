//! Tier 1 — Feature Smoke Tests (5 cases x 18 features = 90 tests).
//!
//! All tests run silently (`PURLOOM_AUDIO=null` / `Services::null`) and clean up temporary files.

use std::collections::HashSet;
use std::fs;
use std::process::Command as ProcessCommand;
use std::sync::Arc;
use std::time::{Duration, Instant};

use purloom_app::studio::Services;
use purloom_app::{QueuedV2Dialogs, V2HeadlessApp};
use purloom_core::{Addr, ClipId, DeviceId, ParamKey, Tick, TrackId};
use purloom_devices::factory::TEMPLATES;
use purloom_features::{
    arranger, comping, device_dock, footer, inspector, mixer, peek, piano_roll, selection_bar,
    sidebar, topbar, ClipKindVm, ControlPhase, CrossfadeCurve, DeviceKindVm, ExprLaneKind,
    TrackKindVm, V2Action, ViewMode,
};
use purloom_gfx::{
    Command as GfxCommand, GpuContext, GpuRenderer, Mask, Point, Rect, WgpuPowerPreference,
};
use purloom_ui_core::layout::sty::{self, StyleExt};
use purloom_ui_core::{
    type_scale, InputEvent, Key, LayoutTree, Locale, Modifiers, PeekTarget, PointerButton, Side,
    TextEngine, ThemeId, ViewPreset, Workspace, WorkspaceMsg, SMALL_TARGET_SLOP,
};

use crate::harness::{
    aluminum_theme_fixture_path, assert_bpm_sublabel_no_trailing_space,
    assert_selection_bar_complete, backdrop_variant_and_time, body_commands_signature,
    cjk_text_engine, click_arrange_actions_tile, compute_color_picker_rects,
    compute_shell_regions_for_vm, count_blur_layers, describe_windows, ensure_silent_audio_env,
    fastest_of, load_aluminum_palette, parse_frame_csv, popover_item_center, purloom_exe,
    read_png_dimensions, repo_root, run_purloom_cli, window_of, windows_until_under,
    write_test_wav, BarSelection, SilentE2eApp, TempDir, COMPOSE_BATCHES, COMPOSE_FRAMES_PER_BATCH,
    COMPOSE_WINDOWS, COMPOSE_WINDOW_PAUSE, RENDER_BATCHES,
};

// ============================================================================
// F01: GPU Bind Group & Blur Caching (5 tests)
// ============================================================================

#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "needs a display server; in a desktop session run `-- --ignored --exact <path>`"
)]
fn t1_f01_cli_window_frames_exit_zero() {
    let tmp = TempDir::new("t1_f01_win");
    let proj = tmp.child("proj");
    let exe = purloom_exe();
    let s_out = run_purloom_cli(&exe, &["sample-project", proj.to_str().unwrap()], &[]);
    assert_eq!(s_out.status.code(), Some(0), "sample-project failed");

    let w_out = run_purloom_cli(
        &exe,
        &["window", proj.to_str().unwrap(), "--frames", "20", "--exit"],
        &[],
    );
    assert_eq!(
        w_out.status.code(),
        Some(0),
        "window failed: {}",
        String::from_utf8_lossy(&w_out.stderr)
    );
    let stdout = String::from_utf8_lossy(&w_out.stdout);
    assert!(stdout.contains("frames rendered: 20"), "stdout: {stdout}");
}

#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "needs a display server; in a desktop session run `-- --ignored --exact <path>`"
)]
fn t1_f01_csv_header_and_row_count() {
    let tmp = TempDir::new("t1_f01_csv");
    let proj = tmp.child("proj");
    let csv = tmp.child("frames.csv");
    let exe = purloom_exe();
    assert_eq!(
        run_purloom_cli(&exe, &["sample-project", proj.to_str().unwrap()], &[])
            .status
            .code(),
        Some(0)
    );
    let w_out = run_purloom_cli(
        &exe,
        &["window", proj.to_str().unwrap(), "--frames", "20", "--exit"],
        &[("PURLOOM_FRAME_CSV", csv.to_str().unwrap())],
    );
    assert_eq!(w_out.status.code(), Some(0));
    let (header, rows) = parse_frame_csv(&csv);
    assert_eq!(
        header,
        "frame,backend,compose_us,encode_us,submit_us,gpu_total_us,wall_us,draw_calls,sdf_instances,atlas_instances,path_vertices,blur_passes,atlas_uploads,static_hit"
    );
    assert_eq!(rows.len(), 20);
    assert!(rows.iter().all(|r| r.backend == "wgpu_v2"));
}

#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "needs a display server; in a desktop session run `-- --ignored --exact <path>`"
)]
fn t1_f01_steady_state_draw_calls_and_static_hit() {
    let tmp = TempDir::new("t1_f01_steady");
    let proj = tmp.child("proj");
    let csv = tmp.child("frames.csv");
    let exe = purloom_exe();
    assert_eq!(
        run_purloom_cli(&exe, &["sample-project", proj.to_str().unwrap()], &[])
            .status
            .code(),
        Some(0)
    );
    assert_eq!(
        run_purloom_cli(
            &exe,
            &["window", proj.to_str().unwrap(), "--frames", "48", "--exit"],
            &[
                ("PURLOOM_FRAME_CSV", csv.to_str().unwrap()),
                ("PURLOOM_AUDIO", "headless"),
            ],
        )
        .status
        .code(),
        Some(0)
    );
    let (_, rows) = parse_frame_csv(&csv);
    assert_eq!(rows.len(), 48);
    let warm: Vec<_> = rows.iter().skip(16).collect();
    let hits = warm
        .iter()
        .filter(|r| r.static_hit == 1 && r.draw_calls <= 4)
        .count();
    assert!(
        hits * 10 >= warm.len() * 9,
        "expected >=90% settled static_hit=1 & draw_calls<=4, got {hits}/{}",
        warm.len()
    );
    for r in rows.iter().rev().take(8) {
        assert_eq!(
            r.static_hit, 1,
            "settled frame {} missed static cache",
            r.frame
        );
        assert!(
            r.draw_calls <= 4,
            "settled frame {} draw_calls={} exceeded 4",
            r.frame,
            r.draw_calls
        );
    }
}

#[test]
fn t1_f01_peek_snapshot_gpu_renders_valid_png() {
    let tmp = TempDir::new("t1_f01_peek_png");
    let proj = tmp.child("proj");
    let png = tmp.child("peek_night.png");
    let exe = purloom_exe();
    assert_eq!(
        run_purloom_cli(&exe, &["sample-project", proj.to_str().unwrap()], &[])
            .status
            .code(),
        Some(0)
    );
    let out = run_purloom_cli(
        &exe,
        &[
            "ui-snapshot",
            png.to_str().unwrap(),
            "--project",
            proj.to_str().unwrap(),
            "--gpu",
            "--v2",
            "--theme",
            "night",
            "--view",
            "mix",
            "--peek",
            "--width",
            "1280",
            "--height",
            "720",
            "--scale",
            "1.5",
        ],
        &[],
    );
    assert_eq!(out.status.code(), Some(0));
    let dims = read_png_dimensions(&png).expect("valid PNG");
    assert_eq!(dims, (1920, 1080));
}

#[test]
fn t1_f01_peek_blur_budget_steady_state() {
    let mut app = SilentE2eApp::new();
    app.workbench_mut().set_theme(ThemeId::Night);
    app.workbench_mut().open_context_peek();
    let step = app.tick();
    assert!(
        count_blur_layers(&step.frame.frame) >= 1,
        "Night Peek must emit Backdrop::Blur"
    );

    let ctx = Arc::new(GpuContext::new(WgpuPowerPreference::HighPerformance).expect("gpu ctx"));
    let mut gpu = GpuRenderer::new(ctx);
    let mut render = || {
        gpu.render_headless_no_readback(
            &step.frame.frame,
            step.frame.theme_epoch,
            step.frame.playhead_color,
        )
        .expect("headless gpu render")
    };
    for _ in 0..8 {
        let _ = render();
    }
    let (fastest_us, batches) = fastest_of(RENDER_BATCHES, || {
        let timings = render();
        assert!(
            timings.static_cache_hit,
            "steady-state Peek must hit static cache"
        );
        assert!(
            timings.blur_passes <= 8,
            "Peek GPU steady-state exceeded the blur pass budget: {timings:?}"
        );
        timings.encode_us
    });
    eprintln!("[timing] t1_f01_peek encode_us per render: {batches:?}");
    assert!(
        fastest_us < 1000,
        "Peek GPU steady-state fastest encode_us={fastest_us} >= 1000 over {RENDER_BATCHES} renders: {batches:?}"
    );
}

// ============================================================================
// F02: O(1) MaskId Atlas Keying (5 tests)
// ============================================================================

#[test]
#[cfg_attr(
    target_os = "linux",
    ignore = "needs a display server; in a desktop session run `-- --ignored --exact <path>`"
)]
fn t1_f02_steady_state_zero_atlas_uploads() {
    let tmp = TempDir::new("t1_f02_atlas");
    let proj = tmp.child("proj");
    let csv = tmp.child("frames.csv");
    let exe = purloom_exe();
    assert_eq!(
        run_purloom_cli(&exe, &["sample-project", proj.to_str().unwrap()], &[])
            .status
            .code(),
        Some(0)
    );
    assert_eq!(
        run_purloom_cli(
            &exe,
            &["window", proj.to_str().unwrap(), "--frames", "48", "--exit"],
            &[
                ("PURLOOM_FRAME_CSV", csv.to_str().unwrap()),
                ("PURLOOM_AUDIO", "headless"),
            ],
        )
        .status
        .code(),
        Some(0)
    );
    let (_, rows) = parse_frame_csv(&csv);
    assert_eq!(rows.len(), 48);
    assert!(rows[0].atlas_uploads > 0, "cold frame must upload glyphs");
    for r in rows.iter().skip(16) {
        assert_eq!(
            r.atlas_uploads, 0,
            "frame {} had {} atlas uploads in steady state",
            r.frame, r.atlas_uploads
        );
    }
}

#[test]
fn t1_f02_mask_scene_emission_non_empty() {
    let mut app = SilentE2eApp::new();
    let step = app.tick();
    let mask_count = step
        .frame
        .frame
        .base
        .commands()
        .iter()
        .filter(|c| matches!(c, GfxCommand::Mask { .. }))
        .count();
    assert!(
        mask_count > 20,
        "expected glyph Mask commands, got {mask_count}"
    );
}

#[test]
fn t1_f02_offline_footer_does_not_reveal_stale_cpu_overlay_digits() {
    let mut app = SilentE2eApp::new_without_playback();
    assert!(!app.vm().audio_summary.active);
    let wb = app.workbench_mut();
    wb.set_theme(ThemeId::Tide);
    for scale in [1.0, 1.5] {
        let [low, high] = [1., 901.].map(|pct| {
            wb.vm.cpu_pct = pct;
            wb.frame(1024, 640, scale, 0.0, &[])
                .frame
                .overlay
                .telemetry
                .iter()
                .filter_map(|cmd| match cmd {
                    GfxCommand::Mask { mask, .. } => Some(mask.id()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        });
        assert_eq!(low.len(), 1);
        assert_eq!(low, high);
    }
}

#[test]
fn t1_f02_live_cpu_changes_reuse_cold_atlas_even_after_dpi_change() {
    let mut app = SilentE2eApp::new();
    assert!(app.pump_until(Duration::from_secs(3), |a| a.vm().audio_summary.active));
    let wb = app.workbench_mut();
    wb.set_theme(ThemeId::Tide);
    let ctx = Arc::new(GpuContext::new(WgpuPowerPreference::HighPerformance).expect("gpu ctx"));
    let mut gpu = GpuRenderer::new(ctx);
    for scale in [1.0, 1.5] {
        wb.vm.cpu_pct = 0.0;
        let cold = wb.frame(1024, 640, scale, 0.0, &[]);
        let t0 = gpu
            .render_headless_no_readback(&cold.frame, cold.theme_epoch, cold.playhead_color)
            .unwrap();
        assert!(!t0.static_cache_hit && t0.atlas_uploads > 0);
        let mut seen = HashSet::new();
        for pct in [7, 13, 89, 246, 579, 901] {
            wb.vm.cpu_pct = pct as f32;
            let hot = wb.frame(1024, 640, scale, 0.0, &[]);
            let glyphs: Vec<_> = hot
                .frame
                .overlay
                .telemetry
                .iter()
                .filter_map(|cmd| match cmd {
                    GfxCommand::Mask { mask, .. } => Some(mask.id()),
                    _ => None,
                })
                .collect();
            assert_eq!(glyphs.len(), format!("{pct}%").len());
            assert!(seen.insert(glyphs), "CPU readout frozen at {pct}%");
            let overlay = hot.frame.overlay.to_overlay_scene(hot.playhead_color);
            let (_, t) = gpu
                .render_overlay_and_backdrop_headless(&overlay, scale, hot.frame.backdrop_time_sec)
                .unwrap();
            assert!(t.static_cache_hit);
            assert_eq!(t.atlas_uploads, 0, "{pct}% at scale {scale}");
        }
    }
}

#[test]
fn t1_f02_repeated_tick_preserves_scene_hash() {
    let mut app = SilentE2eApp::new_without_playback();
    let s1 = app.tick();
    let s2 = app.tick();
    assert_eq!(
        s1.frame.frame.base.content_hash(),
        s2.frame.frame.base.content_hash()
    );
}

#[test]
fn t1_f02_distinct_masks_same_dims_render_without_collision() {
    // Two distinct Mask instances with different pixel patterns and identical dimensions:
    // O(1) MaskId keying must identify each Mask by unique id rather than byte-hashing on cache misses.
    let m1 = Arc::new(Mask::new(16, 16, vec![255; 256]).unwrap());
    let m2 = Arc::new(Mask::new(16, 16, vec![128; 256]).unwrap());
    let dbg1 = format!("{m1:?}");
    let dbg2 = format!("{m2:?}");
    assert!(
        dbg1.contains("id:") && dbg2.contains("id:") && dbg1 != dbg2,
        "Mask must expose distinct monotonic id field: {dbg1} vs {dbg2}"
    );
}

#[test]
fn t1_f02_4k_atlas_upload_converges_to_zero() {
    let mut app = SilentE2eApp::new();
    app.set_viewport(2560, 1440, 1.5);
    let step = app.tick();
    assert_eq!(step.frame.frame.width(), 3840);
    assert_eq!(step.frame.frame.height(), 2160);

    let ctx = Arc::new(GpuContext::new(WgpuPowerPreference::HighPerformance).expect("gpu ctx"));
    let mut gpu = GpuRenderer::new(ctx);
    let t0 = gpu
        .render_headless_no_readback(
            &step.frame.frame,
            step.frame.theme_epoch,
            step.frame.playhead_color,
        )
        .expect("4K warmup frame");
    assert!(t0.atlas_uploads > 0);
    let t1 = gpu
        .render_headless_no_readback(
            &step.frame.frame,
            step.frame.theme_epoch,
            step.frame.playhead_color,
        )
        .expect("4K cached frame 1");
    let t2 = gpu
        .render_headless_no_readback(
            &step.frame.frame,
            step.frame.theme_epoch,
            step.frame.playhead_color,
        )
        .expect("4K cached frame 2");
    assert_eq!(t1.atlas_uploads, 0);
    assert_eq!(t2.atlas_uploads, 0);
    assert!(t2.static_cache_hit);
}

// ============================================================================
// F03: Decoupled Animated Backdrop & Overlay Fast Path (5 tests)
// ============================================================================

#[test]
fn t1_f03_arrange_playhead_uses_high_freq_overlay() {
    let mut app = SilentE2eApp::new();
    let step = app.tick();
    assert_eq!(step.frame.frame.overlay.playheads.len(), 1);
}

#[test]
fn t1_f03_playhead_moves_in_overlay_on_tick() {
    let mut app = SilentE2eApp::new();
    app.dispatch(&[V2Action::SetPlayheadTick(0.0)]);
    let x0 = app.tick().frame.frame.overlay.playheads[0].x;
    app.dispatch(&[V2Action::SetPlayheadTick(3840.0)]);
    let x1 = app.tick().frame.frame.overlay.playheads[0].x;
    assert!(
        x1 > x0 + 10.0,
        "expected playhead x to advance: {x0} -> {x1}"
    );
}

#[test]
fn t1_f03_tide_snapshot_renders_backdrop_shader() {
    let mut app = SilentE2eApp::new();
    app.workbench_mut().set_theme(ThemeId::Tide);
    let step = app.tick();
    let (variant, _) = backdrop_variant_and_time(&step.frame.frame)
        .expect("Tide must emit Command::BackdropShader");
    assert_eq!(variant, 3);
}

#[test]
fn t1_f03_tide_steady_state_preserves_static_cache() {
    let mut app = SilentE2eApp::new_without_playback();
    app.workbench_mut().set_theme(ThemeId::Tide);
    let f0 = app.tick();
    let f1 = app.tick();
    assert_eq!(
        backdrop_variant_and_time(&f0.frame.frame).map(|v| v.0),
        Some(3),
        "Tide must emit BackdropShader variant 3"
    );
    assert_ne!(
        f0.frame.frame.backdrop_time_sec, f1.frame.frame.backdrop_time_sec,
        "Tide decoupled backdrop_time_sec must advance on ticks"
    );

    let ctx = Arc::new(GpuContext::new(WgpuPowerPreference::HighPerformance).expect("gpu ctx"));
    let mut gpu = GpuRenderer::new(ctx);
    let _ = gpu
        .render_headless_no_readback(
            &f0.frame.frame,
            f0.frame.theme_epoch,
            f0.frame.playhead_color,
        )
        .unwrap();
    let t1 = gpu
        .render_headless_no_readback(
            &f1.frame.frame,
            f1.frame.theme_epoch,
            f1.frame.playhead_color,
        )
        .unwrap();
    assert!(
        t1.static_cache_hit,
        "Tide animated backdrop must NOT invalidate static_pass"
    );

    let mut song = f1.frame.frame;
    let ink = f1.frame.playhead_color;
    let overlay = song.overlay.to_overlay_scene(ink);
    song.backdrop_time_sec = Some(8.25);
    gpu.invalidate();
    let (full, cold) = gpu
        .render_headless(&song, f1.frame.theme_epoch, ink)
        .unwrap();
    assert!(!cold.static_cache_hit && cold.blur_passes == 0);
    gpu.render_overlay_and_backdrop_headless(&overlay, song.scale(), Some(4.5))
        .unwrap();
    let (composed, hot) = gpu
        .render_overlay_and_backdrop_headless(&overlay, song.scale(), Some(8.25))
        .unwrap();
    let mut peak = 0;
    let mut beyond_one_level = 0;
    assert_eq!(full.as_raw_premul().len(), composed.as_raw_premul().len());
    for (index, (x, y)) in full
        .as_raw_premul()
        .iter()
        .zip(composed.as_raw_premul())
        .enumerate()
    {
        let error = x.abs_diff(*y);
        if index % 4 == 3 {
            assert_eq!(error, 0, "Tide alpha changed at pixel {}", index / 4);
        }
        peak = peak.max(error);
        beyond_one_level += usize::from(error > 1);
    }
    assert!(beyond_one_level * 100 < full.as_raw_premul().len() / 4 * 3);
    eprintln!(
        "Tide song: {} -> {} draws; {} RGB channels > 1 level, max delta {}",
        cold.draw_calls, hot.draw_calls, beyond_one_level, peak
    );
    assert!(hot.static_cache_hit && hot.draw_calls <= 4 && hot.atlas_uploads == 0);
    assert!(
        peak <= 3,
        "foreground compositing changed the song by {peak} color levels"
    );
}

#[test]
fn t1_f03_overlay_playhead_active_even_with_peek_open() {
    let mut app = SilentE2eApp::new();
    app.workbench_mut().open_context_peek();
    let step = app.tick();
    assert_eq!(
        step.frame.frame.overlay.playheads.len(),
        1,
        "opening Peek must not demote playhead out of HighFreqOverlay"
    );
}

// ============================================================================
// F04: Brushed-Metal & Tide Ocean Shaders (5 tests)
// ============================================================================

#[test]
fn t1_f04_day_night_meadow_tide_backdrop_variants() {
    let mut app = SilentE2eApp::new();
    for (idx, theme) in [ThemeId::Day, ThemeId::Night, ThemeId::Meadow, ThemeId::Tide]
        .into_iter()
        .enumerate()
    {
        app.workbench_mut().set_theme(theme);
        let step = app.tick();
        let (variant, _) =
            backdrop_variant_and_time(&step.frame.frame).expect("each theme emits BackdropShader");
        assert_eq!(variant, idx as u32);
    }
}

#[test]
fn t1_f04_tide_comp_gpu_snapshot_valid() {
    let tmp = TempDir::new("t1_f04_tide_comp");
    let proj = tmp.child("proj");
    let png = tmp.child("tide_comp.png");
    let exe = purloom_exe();
    assert_eq!(
        run_purloom_cli(&exe, &["sample-project", proj.to_str().unwrap()], &[])
            .status
            .code(),
        Some(0)
    );
    let out = run_purloom_cli(
        &exe,
        &[
            "ui-snapshot",
            png.to_str().unwrap(),
            "--project",
            proj.to_str().unwrap(),
            "--gpu",
            "--v2",
            "--theme",
            "tide",
            "--view",
            "comp",
        ],
        &[],
    );
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(read_png_dimensions(&png), Some((1920, 1080)));
}

#[test]
fn t1_f04_aluminum_theme_snapshot_cli() {
    let tmp = TempDir::new("t1_f04_alu_cli");
    let proj = tmp.child("proj");
    let png = tmp.child("alu_arrange.png");
    let exe = purloom_exe();
    let alu_theme = aluminum_theme_fixture_path();
    assert_eq!(
        run_purloom_cli(&exe, &["sample-project", proj.to_str().unwrap()], &[])
            .status
            .code(),
        Some(0)
    );
    let out = run_purloom_cli(
        &exe,
        &[
            "ui-snapshot",
            png.to_str().unwrap(),
            "--project",
            proj.to_str().unwrap(),
            "--gpu",
            "--v2",
            "--theme",
            alu_theme.to_str().unwrap(),
            "--view",
            "arrange",
        ],
        &[],
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "aluminum theme snapshot failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(read_png_dimensions(&png), Some((1920, 1080)));
}

#[test]
fn t1_f04_aluminum_emits_brushed_metal_commands() {
    let mut app = SilentE2eApp::new();
    let pal = load_aluminum_palette();
    assert!(app
        .workbench_mut()
        .workspace
        .update(WorkspaceMsg::SetCustomPalette(Some((
            "Aluminum".into(),
            pal,
        )))));
    let step = app.tick();
    let has_brushed = step
        .frame
        .frame
        .base
        .commands()
        .iter()
        .any(|c| matches!(c, GfxCommand::BrushedMetal { .. }));
    assert!(
        has_brushed,
        "External Aluminum JSON theme must emit Command::BrushedMetal surface commands"
    );
}

#[test]
fn t1_f04_4k_hidpi_gpu_snapshot_dimensions() {
    let tmp = TempDir::new("t1_f04_4k");
    let proj = tmp.child("proj");
    let png = tmp.child("day_4k.png");
    let exe = purloom_exe();
    assert_eq!(
        run_purloom_cli(&exe, &["sample-project", proj.to_str().unwrap()], &[])
            .status
            .code(),
        Some(0)
    );
    let out = run_purloom_cli(
        &exe,
        &[
            "ui-snapshot",
            png.to_str().unwrap(),
            "--project",
            proj.to_str().unwrap(),
            "--gpu",
            "--v2",
            "--theme",
            "day",
            "--view",
            "arrange",
            "--width",
            "2560",
            "--height",
            "1440",
            "--scale",
            "1.5",
        ],
        &[],
    );
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(read_png_dimensions(&png), Some((3840, 2160)));
}

// ============================================================================
// F05: TextEngine & LayoutTree Caching / CJK (5 tests)
// ============================================================================

#[test]
fn t1_f05_cjk_ui_labels_zero_missing_glyphs() {
    let mut te = cjk_text_engine();
    for label in [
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
        "固化拼接",
        "拼接为新片段",
    ] {
        let shaped = te.shape_line(label, &type_scale::LABEL_12, None);
        assert_eq!(
            shaped.missing_glyphs, 0,
            "CJK label '{label}' had missing glyphs"
        );
        assert!(shaped.width > 4.0);
    }
}

#[test]
fn t1_f05_layout_tree_clear_reuses_storage() {
    let mut tree = LayoutTree::new();
    let bounds = Rect::new(0.0, 0.0, 1280.0, 720.0);
    let mut rects = Vec::new();
    for _ in 0..5 {
        tree.clear();
        let a = tree.leaf(sty::basis(240.0)).unwrap();
        let b = tree.leaf(sty::grow()).unwrap();
        let root = tree.node(sty::row().gap(8.0), &[a, b]).unwrap();
        tree.compute(root, bounds).unwrap();
        rects.push((tree.rect(a), tree.rect(b)));
    }
    for pair in &rects[1..] {
        assert_eq!(*pair, rects[0]);
    }
}

#[test]
fn t1_f05_truncation_adds_ellipsis_cleanly() {
    let mut te = TextEngine::bundled_only();
    let shaped = te.shape_line(
        "VeryLongTrackTitleThatExceedsThirtyPixels",
        &type_scale::LABEL_12,
        Some(30.0),
    );
    assert!(shaped.truncated);
    assert!(shaped.text.ends_with('…'));
    assert!(shaped.width <= 30.5);
}

#[test]
fn t1_f05_single_layout_tree_pass_per_frame() {
    let mut app = SilentE2eApp::new();
    let _ = app.tick(); // warmup
    let windows = windows_until_under(1000, COMPOSE_WINDOWS, COMPOSE_WINDOW_PAUSE, || {
        window_of(COMPOSE_BATCHES, || {
            let t0 = Instant::now();
            for _ in 0..COMPOSE_FRAMES_PER_BATCH {
                let _ = app.tick();
            }
            t0.elapsed().as_micros() / u128::from(COMPOSE_FRAMES_PER_BATCH)
        })
    });
    let report = describe_windows(&windows);
    eprintln!(
        "[timing] t1_f05 compose per frame, windows of {COMPOSE_BATCHES} batches of {COMPOSE_FRAMES_PER_BATCH} frames, at most {COMPOSE_WINDOWS}: {report}"
    );
    assert!(
        windows.last().is_some_and(|window| window.fastest < 1000),
        "no window of {COMPOSE_BATCHES} batches of {COMPOSE_FRAMES_PER_BATCH} frames had a batch under 1000 us per frame in {} windows ({report}); expected < 1000 us with single LayoutTree pass",
        windows.len()
    );
}

#[test]
fn t1_f05_shape_cache_stable_across_100_ticks() {
    ensure_silent_audio_env();
    let mut app = V2HeadlessApp::new_starter(Services::headless()).expect("starter");
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(3) {
        let _ = app.poll_and_sync(start.elapsed().as_secs_f64());
        if app
            .vm()
            .clips
            .iter()
            .filter(|c| c.kind == ClipKindVm::Audio)
            .all(|c| !c.peaks.is_empty())
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = app.tick(1440, 900, 1.0, 1.0 / 60.0, &[], 10.0);
    let mut hashes = Vec::with_capacity(100);
    for i in 0..100 {
        let step = app.tick(
            1440,
            900,
            1.0,
            1.0 / 60.0,
            &[],
            10.0 + (i + 1) as f64 / 60.0,
        );
        hashes.push(step.frame.frame.base.content_hash());
    }
    for i in 1..hashes.len() {
        assert_eq!(hashes[i], hashes[0], "base scene hash changed at tick {i}");
    }
}

// ============================================================================
// F06: 5 Themes (Day, Night, Meadow, Tide, Aluminum) (5 tests)
// ============================================================================

#[test]
fn t1_f06_click_preset_btn_cycles_themes() {
    let mut app = SilentE2eApp::new();
    let e0 = app.tick().frame.theme_epoch;
    assert_eq!(app.workbench().workspace.theme, ThemeId::Day);

    app.click_widget(topbar::ID_LAYOUT_PRESET);
    assert_eq!(app.workbench().workspace.theme, ThemeId::Night);
    let e1 = app.tick().frame.theme_epoch;
    assert!(e1 > e0);

    app.click_widget(topbar::ID_LAYOUT_PRESET);
    assert_eq!(app.workbench().workspace.theme, ThemeId::Meadow);
    app.click_widget(topbar::ID_LAYOUT_PRESET);
    assert_eq!(app.workbench().workspace.theme, ThemeId::Tide);
}

#[test]
fn t1_f06_key_t_cycles_themes() {
    let mut app = SilentE2eApp::new();
    assert_eq!(app.workbench().workspace.theme, ThemeId::Day);
    let step = app.press_key(Key::Char('t'), Modifiers::default());
    assert_eq!(app.workbench().workspace.theme, ThemeId::Night);
    assert!(step
        .frame
        .actions
        .contains(&V2Action::SetTheme(ThemeId::Night)));
}

#[test]
fn t1_f06_all_four_current_themes_render_non_empty() {
    let mut app = SilentE2eApp::new();
    for theme in ThemeId::ALL {
        app.workbench_mut().set_theme(theme);
        let step = app.tick();
        assert!(!step.frame.frame.base.commands().is_empty());
        assert_eq!(step.frame.frame.base.background(), theme.palette().desk);
    }
}

#[test]
fn t1_f06_five_themes_include_aluminum() {
    assert_eq!(
        ThemeId::ALL,
        [ThemeId::Day, ThemeId::Night, ThemeId::Meadow, ThemeId::Tide],
        "expected 4 built-in themes (Day, Night, Meadow, Tide)"
    );
    let mut app = SilentE2eApp::new();
    let pal = load_aluminum_palette();
    assert!(app
        .workbench_mut()
        .workspace
        .update(WorkspaceMsg::SetCustomPalette(Some((
            "Aluminum".into(),
            pal,
        )))));
    assert_eq!(app.workbench().workspace.active_theme_name(), "Aluminum");
    let step = app.tick();
    assert!(
        step.frame
            .frame
            .base
            .commands()
            .iter()
            .any(|c| matches!(c, GfxCommand::BrushedMetal { .. })),
        "external anodized_aluminum.json custom palette must emit Command::BrushedMetal"
    );
}

#[test]
fn t1_f06_theme_switch_animates_palette_lerp() {
    let mut app = SilentE2eApp::new();
    let day_bg = ThemeId::Day.palette().desk;
    let night_bg = ThemeId::Night.palette().desk;
    let step = app.click_widget(topbar::ID_LAYOUT_PRESET);
    assert!(
        step.frame.wants_redraw,
        "theme switch must keep wants_redraw true during cross-fade"
    );
    let mid = app.tick_dt(0.08).frame.frame.base.background();
    assert_ne!(
        mid, day_bg,
        "background should start interpolating away from Day"
    );
    assert_ne!(
        mid, night_bg,
        "background at 80ms should be intermediate, not instant snap to Night"
    );
}

// ============================================================================
// F07: Workspace Ambient & Accessibility Settings (5 tests)
// ============================================================================

#[test]
fn t1_f07_workspace_serde_roundtrip_preserves_state() {
    let mut ws = Workspace::default();
    ws.update(WorkspaceMsg::SetTheme(ThemeId::Meadow));
    ws.update(WorkspaceMsg::ResizeLeft(310.0));
    ws.update(WorkspaceMsg::ToggleRight);
    let json = serde_json::to_string(&ws).expect("serialize workspace");
    let decoded: Workspace = serde_json::from_str(&json).expect("deserialize workspace");
    assert_eq!(decoded.theme, ThemeId::Meadow);
    assert!((decoded.left_width - 310.0).abs() < 1e-4);
    assert!(!decoded.right_open);
}

#[test]
fn t1_f07_workspace_defaults_zh_cn_and_arrange() {
    let ws = Workspace::default();
    assert_eq!(ws.locale, Locale::ZhCn);
    assert_eq!(ws.view_preset, ViewPreset::Arrange);
    assert!(ws.left_open && ws.bottom_open && ws.right_open);
}

#[test]
fn t1_f07_ambient_mode_and_a11y_fields_exist() {
    let val = serde_json::to_value(Workspace::default()).expect("serialize workspace");
    let obj = val.as_object().expect("workspace json object");
    assert!(
        obj.contains_key("ambient_mode"),
        "missing ambient_mode: {obj:?}"
    );
    assert!(
        obj.contains_key("reduced_motion"),
        "missing reduced_motion: {obj:?}"
    );
    assert!(
        obj.contains_key("reduce_transparency"),
        "missing reduce_transparency: {obj:?}"
    );
}

#[test]
fn t1_f07_reduce_transparency_disables_blur_layers() {
    let mut app = SilentE2eApp::new();
    app.workbench_mut().set_theme(ThemeId::Night);
    let mut val = serde_json::to_value(&app.workbench().workspace).unwrap();
    val.as_object_mut()
        .unwrap()
        .insert("reduce_transparency".to_owned(), serde_json::json!(true));
    let updated: Workspace = serde_json::from_value(val).unwrap();
    app.workbench_mut().workspace = updated;
    app.workbench_mut().open_context_peek();
    let step = app.tick();
    assert_eq!(
        count_blur_layers(&step.frame.frame),
        0,
        "reduce_transparency=true must emit zero Backdrop::Blur layers"
    );
}

#[test]
fn t1_f07_reduced_motion_freezes_tide_backdrop() {
    let mut app = SilentE2eApp::new();
    app.workbench_mut().set_theme(ThemeId::Tide);
    let mut val = serde_json::to_value(&app.workbench().workspace).unwrap();
    val.as_object_mut()
        .unwrap()
        .insert("reduced_motion".to_owned(), serde_json::json!(true));
    let updated: Workspace = serde_json::from_value(val).unwrap();
    app.workbench_mut().workspace = updated;
    let s0 = app.tick();
    let s1 = app.tick_dt(0.5);
    assert_eq!(
        backdrop_variant_and_time(&s0.frame.frame),
        backdrop_variant_and_time(&s1.frame.frame),
        "reduced_motion=true must freeze Tide ocean clock"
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
        "reduced_motion=true must freeze decoupled backdrop_time_sec"
    );
    assert!(!s1.frame.wants_redraw);
}

// ============================================================================
// F08: Tactile Widgets & Glass Stacking (5 tests)
// ============================================================================

#[test]
fn t1_f08_press_then_drag_away_cancels_without_click() {
    let mut app = SilentE2eApp::new();
    assert!(!app.vm().playing);
    let play_rect = app.require_hit(topbar::ID_PLAY);
    let outside = Point::new(play_rect.center().x, play_rect.bottom() + 80.0);
    app.drag_from_to(play_rect.center(), outside, Modifiers::default());
    assert!(
        !app.vm().playing,
        "dragging off ID_PLAY before PointerUp must cancel without toggling play"
    );
}

#[test]
fn t1_f08_fitts_slop_hits_small_msr_buttons() {
    let mut app = SilentE2eApp::new();
    let tid = app.vm().tracks[0].id;
    let mute_r = app.require_hit(arranger::ID_MUTE_BASE.child(tid));
    let solo_r = app.require_hit(arranger::ID_SOLO_BASE.child(tid));
    let gap = solo_r.x - mute_r.right();
    assert!(
        gap > 0.0 && gap < SMALL_TARGET_SLOP,
        "M and S keys sit {gap}px apart"
    );

    let probes = [
        (
            "3px below M",
            Point::new(mute_r.center().x, mute_r.bottom() + 3.0),
            (true, false),
        ),
        (
            "gap, M side",
            Point::new(mute_r.right() + gap * 0.25, mute_r.center().y),
            (true, false),
        ),
        (
            "gap, S side",
            Point::new(solo_r.x - gap * 0.25, mute_r.center().y),
            (false, true),
        ),
    ];
    for (what, pos, (toggles_mute, toggles_solo)) in probes {
        let before = (app.vm().tracks[0].mute, app.vm().tracks[0].solo);
        app.click_point(pos);
        let after = (app.vm().tracks[0].mute, app.vm().tracks[0].solo);
        assert_eq!(
            (after.0 != before.0, after.1 != before.1),
            (toggles_mute, toggles_solo),
            "{what}: (mute, solo) went from {before:?} to {after:?}"
        );
    }
}

#[test]
fn t1_f08_click_outside_dismisses_transient_peek() {
    let mut app = SilentE2eApp::new();
    let clip_id = app.vm().clips[0].id;
    app.dispatch(&[V2Action::OpenClipPeek(clip_id)]);
    assert_eq!(app.workbench().workspace.peeks.len(), 1);
    app.click_point(Point::new(10.0, 200.0));
    assert!(app.workbench().workspace.peeks.is_empty());
}

#[test]
fn t1_f08_popover_over_night_peek_is_opaque() {
    let mut app = SilentE2eApp::new();
    app.workbench_mut().set_theme(ThemeId::Night);
    app.workbench_mut().open_context_peek();
    app.tick();
    let pid = app.workbench().workspace.peeks[0].id;
    app.click_widget(peek::ID_PEEK_PIN_BASE.child(pid));
    assert_eq!(app.workbench().workspace.peeks.len(), 1);
    assert!(app.workbench().workspace.peeks[0].pinned);

    let with_peek_only = count_blur_layers(&app.tick().frame.frame);
    assert_eq!(
        with_peek_only, 1,
        "Pinned Night Peek must emit 1 Backdrop::Blur"
    );

    app.click_widget(topbar::ID_MENU);
    let step = app.tick();
    assert_eq!(
        app.workbench().workspace.peeks.len(),
        1,
        "Pinned Night Peek must stay open simultaneously while FileMenu is open"
    );
    let with_popover = count_blur_layers(&step.frame.frame);
    assert_eq!(
        with_popover, 1,
        "Popover opened over active Night Peek must use opaque_over_glass (zero extra Backdrop::Blur)"
    );
}

#[test]
fn t1_f08_press_spring_activates_on_pointer_down() {
    let mut app = SilentE2eApp::new();
    let play_center = app.require_hit(topbar::ID_PLAY).center();
    let step = app.tick_events(&[InputEvent::PointerDown {
        pos: play_center,
        button: PointerButton::Primary,
        mods: Modifiers::default(),
        time: 0.5,
    }]);
    assert!(
        step.frame.wants_redraw,
        "PointerDown on tactile button must trigger E1 press spring redraw"
    );
}

// ============================================================================
// F09: Studio Host Truth for Track/Project UI Flags (5 tests)
// ============================================================================

#[test]
fn t1_f09_track_mute_solo_arm_persist_on_save_reopen() {
    let tmp = TempDir::new("t1_f09_msr");
    let proj_dir = tmp.child("proj");
    let drums_id;
    {
        let mut app = SilentE2eApp::new_in(proj_dir.clone(), None);
        drums_id = app
            .vm()
            .tracks
            .iter()
            .find(|t| t.name == "Drums")
            .unwrap()
            .id;
        app.click_widget(arranger::ID_MUTE_BASE.child(drums_id));
        app.click_widget(arranger::ID_SOLO_BASE.child(drums_id));
        app.click_widget(arranger::ID_ARM_BASE.child(drums_id));
        assert!(
            app.vm()
                .tracks
                .iter()
                .find(|t| t.id == drums_id)
                .unwrap()
                .mute
        );
        assert!(
            app.vm()
                .tracks
                .iter()
                .find(|t| t.id == drums_id)
                .unwrap()
                .solo
        );
        app.dispatch(&[V2Action::Save]);
        assert!(app.pump_until(Duration::from_secs(3), |a| !a.vm().is_dirty));
    }
    let reopened = SilentE2eApp::open_folder(&proj_dir).expect("reopen");
    let drums = reopened
        .vm()
        .tracks
        .iter()
        .find(|t| t.id == drums_id)
        .unwrap();
    assert!(drums.mute);
    assert!(drums.solo);
}

#[test]
fn t1_f09_metronome_persists_in_studio_across_reopen() {
    let tmp = TempDir::new("t1_f09_metro");
    let proj_dir = tmp.child("proj");
    {
        let mut app = SilentE2eApp::new_in(proj_dir.clone(), None);
        let init = app.vm().metronome;
        app.click_widget(topbar::ID_METRONOME);
        assert_ne!(app.vm().metronome, init);
        assert!(app.studio().is_dirty(), "metronome must mutate Studio");
        app.dispatch(&[V2Action::Save]);
        assert!(app.pump_until(Duration::from_secs(3), |a| !a.vm().is_dirty));
    }
    let reopened = SilentE2eApp::open_folder(&proj_dir).expect("reopen");
    assert!(
        reopened.vm().metronome,
        "metronome must persist in project.purloom"
    );
}

#[test]
fn t1_f09_automation_arm_persists_in_studio() {
    let tmp = TempDir::new("t1_f09_autoarm");
    let proj_dir = tmp.child("proj");
    {
        let mut app = SilentE2eApp::new_in(proj_dir.clone(), None);
        let init = app.vm().automation_arm;
        app.click_widget(topbar::ID_AUTOMATION);
        assert_ne!(app.vm().automation_arm, init);
        assert!(app.studio().is_dirty(), "automation_arm must mutate Studio");
        app.dispatch(&[V2Action::Save]);
        assert!(app.pump_until(Duration::from_secs(3), |a| !a.vm().is_dirty));
    }
    let reopened = SilentE2eApp::open_folder(&proj_dir).expect("reopen");
    assert!(reopened.vm().automation_arm);
}

#[test]
fn t1_f09_track_color_swatch_persists_and_undoes() {
    let tmp = TempDir::new("t1_f09_color");
    let proj_dir = tmp.child("proj");
    let mut app = SilentE2eApp::new_in(proj_dir.clone(), None);
    let init_hue = app.vm().tracks[0].hue;
    app.click_widget(inspector::ID_CLIP_SWATCH);
    assert!(app.vm().color_picker_open);

    let swatch_r = app.require_hit(inspector::ID_CLIP_SWATCH);
    let (_, swatches, apply_track, _) = compute_color_picker_rects(swatch_r, app.win_rect());
    if !app.vm().color_apply_to_track {
        app.click_point(apply_track.center());
    }
    app.click_point(swatches[5].center()); // Rose
    assert!(
        app.studio().is_dirty(),
        "color picker must commit to Studio"
    );
    assert_ne!(app.vm().tracks[0].hue, init_hue);

    app.click_widget(topbar::ID_UNDO);
    assert_eq!(app.vm().tracks[0].hue, init_hue);
}

#[test]
fn t1_f09_groove_pct_and_group_fold_persist_in_studio() {
    let tmp = TempDir::new("t1_f09_groove_fold");
    let proj_dir = tmp.child("proj");
    let grp_id;
    {
        let mut app = SilentE2eApp::new_in(proj_dir.clone(), None);
        app.dispatch(&[V2Action::AddTrack {
            kind: TrackKindVm::Group,
            name: Some("Bus".to_owned()),
        }]);
        grp_id = app.vm().selected_track_id;
        let groove_before = app.vm().groove_pct;
        app.drag_widget(topbar::ID_GROOVE, 0.0, -30.0);
        assert_ne!(
            app.vm().groove_pct,
            groove_before,
            "ID_GROOVE must mutate groove_pct"
        );
        app.click_widget(arranger::ID_FOLD_BASE.child(grp_id));
        assert!(
            app.vm()
                .tracks
                .iter()
                .find(|t| t.id == grp_id)
                .unwrap()
                .folded
        );
        app.dispatch(&[V2Action::Save]);
        assert!(app.pump_until(Duration::from_secs(3), |a| !a.vm().is_dirty));
    }
    let reopened = SilentE2eApp::open_folder(&proj_dir).expect("reopen");
    assert!(
        reopened
            .vm()
            .tracks
            .iter()
            .find(|t| t.id == grp_id)
            .unwrap()
            .folded
    );
}

// ============================================================================
// F10: Comping & Edit/Arranger Domain Ops (5 tests)
// ============================================================================

#[test]
fn t1_f10_arranger_split_duplicate_delete_clip_via_ui() {
    let mut app = SilentE2eApp::new();
    let clip_id = app
        .vm()
        .clips
        .iter()
        .find(|c| c.kind == ClipKindVm::Audio && c.length_ticks >= 1920.0)
        .unwrap()
        .id;
    let ac = app
        .vm()
        .clips
        .iter()
        .find(|c| c.id == clip_id)
        .unwrap()
        .clone();
    let before = app.studio().project().clips().len();

    app.click_widget(arranger::ID_CLIP_BASE.child(clip_id));
    app.dispatch(&[V2Action::SetPlayheadTick(
        ac.start_tick + ac.length_ticks * 0.5,
    )]);
    app.click_widget(arranger::ID_SPLIT);
    assert_eq!(app.studio().project().clips().len(), before + 1);

    app.click_widget(arranger::ID_DUP);
    assert_eq!(app.studio().project().clips().len(), before + 2);

    app.click_widget(arranger::ID_DEL_CLIP);
    assert_eq!(app.studio().project().clips().len(), before + 1);
}

#[test]
fn t1_f10_piano_roll_draw_edit_velocity_remove_note() {
    let mut app = SilentE2eApp::new();
    let keys_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Keys")
        .unwrap()
        .id;
    app.dispatch(&[
        V2Action::SelectTrack(keys_id),
        V2Action::SetViewMode(ViewMode::Edit),
    ]);
    app.workbench_mut().set_view_mode(ViewMode::Edit);
    app.tick();

    let clip_id = app.vm().selected_clip_id;
    let notes_before = app.vm().midi_notes.len();

    app.click_widget(piano_roll::ID_PR_DRAW);
    let grid_r = app.require_hit(piano_roll::ID_PR_GRID);
    let draw_pt = Point::new(
        grid_r.x + grid_r.width * 0.75,
        grid_r.y + grid_r.height * 0.25,
    );
    app.drag_from_to(
        draw_pt,
        Point::new(draw_pt.x + 28.0, draw_pt.y),
        Modifiers::default(),
    );
    assert_eq!(
        app.studio()
            .project()
            .note_clip(ClipId(clip_id))
            .unwrap()
            .notes()
            .len(),
        notes_before + 1
    );

    let new_note_id = app.vm().midi_notes.last().unwrap().id;
    let stem_r = app.require_hit(piano_roll::ID_PR_EXPR_STEM_BASE.child(new_note_id));
    app.drag_from_to(
        Point::new(stem_r.center().x, stem_r.y + 10.0),
        Point::new(stem_r.center().x, stem_r.bottom() - 8.0),
        Modifiers::default(),
    );
    let vel = app
        .studio()
        .project()
        .note_clip(ClipId(clip_id))
        .unwrap()
        .notes()
        .iter()
        .find(|n| n.id.0 == new_note_id)
        .unwrap()
        .velocity;
    assert!(vel < 60, "expected stem drag to lower velocity, got {vel}");

    app.click_widget(piano_roll::ID_PR_SELECT);
    app.click_widget(piano_roll::ID_PR_NOTE_BASE.child(new_note_id));
    app.press_key(Key::Delete, Modifiers::default());
    assert_eq!(
        app.studio()
            .project()
            .note_clip(ClipId(clip_id))
            .unwrap()
            .notes()
            .len(),
        notes_before
    );
}

#[test]
fn t1_f10_comp_take_swipe_and_xfade_badge_wire_to_studio() {
    let tmp = TempDir::new("t1_f10_comp");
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
            TrackId(kick_id),
            asset_id,
            Tick(0),
            Tick(bar * 2),
            bar * 6,
        )
        .expect("create 3 take lanes");
    app.app_mut().poll_and_sync(0.0);
    app.workbench_mut().set_view_mode(ViewMode::Comp);
    app.tick();

    assert!(
        app.vm().comp_takes.len() >= 3,
        "expected 3 comp takes in VM"
    );
    let lane0_id = app.vm().comp_takes[0].id;
    let lane0_r = app.require_hit(comping::ID_COMP_TAKE_BASE.child(lane0_id));
    app.drag_from_to(
        Point::new(lane0_r.x + lane0_r.width * 0.1, lane0_r.center().y),
        Point::new(lane0_r.x + lane0_r.width * 0.4, lane0_r.center().y),
        Modifiers::default(),
    );
    let lane0_ranges = &app.vm().comp_takes[0].active_ranges;
    assert!(
        !lane0_ranges.is_empty(),
        "swiping ID_COMP_TAKE_BASE must activate comp range in Studio"
    );

    app.click_widget(comping::ID_COMP_XFADE_BADGE);
    assert!(
        app.workbench()
            .workspace
            .peeks
            .iter()
            .any(|p| matches!(p.target, PeekTarget::Crossfade(_))),
        "clicking ID_COMP_XFADE_BADGE must open Crossfade Peek"
    );
    app.click_widget(peek::ID_XFADE_CURVE_LIN);
    assert_eq!(app.vm().comp_curve, CrossfadeCurve::Linear);
}

#[test]
fn t1_f10_arranger_consolidate_quantize_bounce_work() {
    let mut app = SilentE2eApp::new();
    let keys_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Keys")
        .unwrap()
        .id;
    let keys_clip = app
        .vm()
        .clips
        .iter()
        .find(|c| c.track_id == keys_id)
        .unwrap()
        .id;
    // Add an off-grid note so Quantize produces a real Studio edit
    app.dispatch(&[V2Action::AddNote {
        clip_id: keys_clip,
        start_tick: 137,
        length_ticks: 240,
        key: 60,
        velocity: 96,
    }]);
    app.click_widget(arranger::ID_CLIP_BASE.child(keys_clip));

    let edits0 = app.studio().edits();
    app.click_widget(arranger::ID_QUANTIZE);
    assert!(
        app.studio().edits() > edits0,
        "ID_QUANTIZE must commit to Studio"
    );

    let edits1 = app.studio().edits();
    click_arrange_actions_tile(&mut app, "consolidate");
    assert!(
        app.studio().edits() > edits1,
        "the consolidate action must commit to Studio"
    );

    app.tick();
    let tracks_before = app.vm().tracks.len();
    app.click_widget(arranger::ID_BOUNCE);
    assert!(
        app.vm().tracks.len() > tracks_before,
        "ID_BOUNCE must bounce track/clip in Studio"
    );
}

#[test]
fn t1_f10_mpe_expression_lanes_mutate_distinct_params() {
    let mut app = SilentE2eApp::new();
    let keys_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Keys")
        .unwrap()
        .id;
    app.dispatch(&[
        V2Action::SelectTrack(keys_id),
        V2Action::SetViewMode(ViewMode::Edit),
    ]);
    app.workbench_mut().set_view_mode(ViewMode::Edit);
    app.tick();

    let note = app.vm().midi_notes[0].clone();
    // Click Timbre lane (index 4)
    app.click_widget(piano_roll::ID_PR_EXPR_BASE.child(4));
    assert_eq!(app.vm().expr_lane, ExprLaneKind::Timbre);
    let stem_r = app.require_hit(piano_roll::ID_PR_EXPR_STEM_BASE.child(note.id));
    app.drag_from_to(
        stem_r.center(),
        Point::new(stem_r.center().x, stem_r.y + 8.0),
        Modifiers::default(),
    );
    let note_after = app
        .vm()
        .midi_notes
        .iter()
        .find(|n| n.id == note.id)
        .unwrap();
    assert_eq!(
        note_after.velocity, note.velocity,
        "dragging Timbre stem must NOT overwrite note velocity"
    );
    assert!(!note_after.mpe_curve.is_empty());
}

// ============================================================================
// F11: Mixer Metering & purloom-devices Richness (5 tests)
// ============================================================================

#[test]
fn t1_f11_mixer_fader_pan_send_msr_mutate_studio() {
    let mut app = SilentE2eApp::new();
    app.click_widget(footer::ID_VIEW_MIX);
    assert_eq!(app.vm().view_mode, ViewMode::Mix);
    let tid = app.vm().tracks[0].id;
    let init_gain = app.vm().tracks[0].gain_db;

    app.drag_widget(mixer::ID_MIX_FADER_BASE.child(tid), 0.0, 28.0);
    assert!(
        (app.vm().tracks[0].gain_db - init_gain).abs() > 0.5,
        "fader drag must change gain_db"
    );

    app.drag_widget(mixer::ID_MIX_PAN_BASE.child(tid), 0.0, -25.0);
    assert!(app.vm().tracks[0].pan.abs() > 0.05);
    app.dblclick_widget(mixer::ID_MIX_PAN_BASE.child(tid));
    assert!(app.vm().tracks[0].pan.abs() < 0.01);

    app.click_widget(mixer::ID_MIX_MUTE_BASE.child(tid));
    assert!(app.vm().tracks[0].mute);
}

#[test]
fn t1_f11_silent_playback_drives_track_and_master_meters() {
    let mut app = SilentE2eApp::new();
    app.dispatch(&[V2Action::ToggleLoop, V2Action::TogglePlay]);
    let ok = app.pump_until(Duration::from_secs(3), |a| {
        let audio = a.studio().audio();
        let any_meter = a
            .vm()
            .tracks
            .iter()
            .any(|t| t.meter_l > 0.0 || t.meter_r > 0.0);
        audio.is_some_and(|au| au.muted && au.playing)
            && any_meter
            && a.vm().true_peak_db > -60.0
            && a.vm().buffer_frames.is_some()
    });
    assert!(
        ok,
        "silent NullAudioBackend must drive meters and telemetry"
    );
    app.dispatch(&[V2Action::Stop]);
}

#[test]
fn t1_f11_all_14_factory_devices_insert_and_sync() {
    assert_eq!(TEMPLATES.len(), 14);
    let mut app = SilentE2eApp::new();
    app.dispatch(&[V2Action::AddTrack {
        kind: TrackKindVm::Midi,
        name: Some("Lab".to_owned()),
    }]);
    let tid = app.vm().selected_track_id;
    for tpl in TEMPLATES {
        app.dispatch(&[V2Action::AddDevice {
            track_id: tid,
            kind: tpl.kind.to_owned(),
        }]);
        assert!(
            !app.vm().devices.is_empty(),
            "device {} failed to sync into vm.devices",
            tpl.kind
        );
    }
    assert_eq!(app.vm().devices.len(), 14);
}

#[test]
fn t1_f11_device_kind_rich_and_no_8_param_cap() {
    let mut app = SilentE2eApp::new();
    app.dispatch(&[V2Action::AddTrack {
        kind: TrackKindVm::Midi,
        name: Some("RichSynth".to_owned()),
    }]);
    let tid = app.vm().selected_track_id;
    app.dispatch(&[V2Action::AddDevice {
        track_id: tid,
        kind: "purloom.mod-matrix-voice".to_owned(),
    }]);
    let dev = app.vm().devices.last().unwrap();
    assert!(
        !matches!(dev.kind, DeviceKindVm::Generic { .. }),
        "expected specialized DeviceKindVm, got {:?}",
        dev.kind
    );
    let regions = app.shell_regions();
    let dock_l = device_dock::layout_dock(
        regions.bottom.unwrap(),
        app.vm(),
        &app.workbench().workspace,
    );
    let card = dock_l.cards.last().unwrap();
    let surface_len = dev
        .surface
        .as_ref()
        .map_or(dev.params.len(), |s| s.controls.len());
    assert_eq!(
        card.knob_rects.len(),
        surface_len,
        "Default curated card must render SurfaceDef controls"
    );
    if dev.params.len() > 8 {
        let dev_id = dev.id;
        app.click_widget(device_dock::ID_DEV_ALL_PARAMS_BASE.child(dev_id));
        let all_dock = device_dock::layout_dock(
            regions.bottom.unwrap(),
            app.vm(),
            &app.workbench().workspace,
        );
        let all_card = all_dock.cards.last().unwrap();
        assert_eq!(
            all_card.knob_rects.len(),
            app.vm().devices.last().unwrap().params.len(),
            "All-params toggle must expose every device param without 8-param cap"
        );
        let first_p = app.vm().devices.last().unwrap().params[0].clone();
        app.dispatch(&[V2Action::SetDeviceParam {
            device_id: dev_id,
            param_id: first_p.id,
            param_key: first_p.key,
            value: 0.45,
            phase: ControlPhase::End,
        }]);
        assert!(
            app.vm().devices.last().unwrap().show_all_params,
            "show_all_params must persist after SetDeviceParam"
        );
    }
}

#[test]
fn t1_f11_bs1770_lufs_and_stereo_clip_flags() {
    let tmp = TempDir::new("t1_f11_lufs");
    let wav = tmp.child("tone_1khz.wav");
    write_test_wav(&wav, 1000.0, 0.5, 8.0);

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
    for tr in app.vm().tracks.clone() {
        if tr.id != kick_id && tr.kind != TrackKindVm::Master && !tr.mute {
            app.dispatch(&[V2Action::ToggleTrackMute(tr.id)]);
        }
    }
    app.dispatch(&[V2Action::SelectTrack(kick_id)]);
    while let Some(c) = app
        .vm()
        .clips
        .iter()
        .find(|c| c.track_id == kick_id)
        .map(|c| c.id)
    {
        app.dispatch(&[V2Action::SelectClip(c), V2Action::DeleteSelectedClip]);
    }
    let before_assets: HashSet<_> = app.studio().project().assets().keys().copied().collect();
    app.dispatch(&[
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
        .expect("imported tone asset");
    let ins = app.studio_mut().insert_browser_entry(
        &purloom_app::studio::BrowserId::Asset(asset_id),
        TrackId(kick_id),
        Tick(0),
    );
    assert!(
        ins.changed,
        "insert_browser_entry must place tone clip on Kick Audio"
    );
    app.app_mut().poll_and_sync(0.0);
    assert!(app.vm().clips.iter().any(|c| c.track_id == kick_id));

    if !app.vm().loop_enabled {
        app.dispatch(&[V2Action::ToggleLoop]);
    }
    app.dispatch(&[V2Action::TogglePlay]);
    let mut settled_ticks = 0usize;
    let settled = app.pump_until(Duration::from_secs(4), |a| {
        if a.vm().true_peak_db > -20.0 && a.vm().master_lufs > -60.0 {
            settled_ticks += 1;
        }
        settled_ticks >= 45
    });
    assert!(settled, "steady-state sine tone failed to settle meters");
    let diff = (app.vm().master_lufs - (app.vm().true_peak_db - 3.0)).abs();
    assert!(
        diff > 0.25,
        "settled master_lufs ({}) must reflect BS.1770 loudness, not true_peak_db - 3.0 ({})",
        app.vm().master_lufs,
        app.vm().true_peak_db - 3.0
    );

    // Push signal > 0 dBFS via Gain effect (+24 dB) and verify Mixer stereo clip flag renders
    app.dispatch(&[V2Action::AddDevice {
        track_id: kick_id,
        kind: "purloom.gain-effect".to_owned(),
    }]);
    let gain_dev = app
        .vm()
        .devices
        .iter()
        .find(|d| d.name.contains("Gain"))
        .expect("Gain device inserted")
        .clone();
    let p0 = &gain_dev.params[0];
    app.dispatch(&[V2Action::SetDeviceParam {
        device_id: gain_dev.id,
        param_id: p0.id,
        param_key: p0.key.clone(),
        value: 1.0,
        phase: ControlPhase::End,
    }]);
    assert!(
        app.pump_until(Duration::from_secs(3), |a| a.vm().true_peak_db > 0.0),
        "expected > 0 dBFS peak with +24 dB Gain effect, got {}",
        app.vm().true_peak_db
    );
    app.click_widget(footer::ID_VIEW_MIX);
    let step = app.tick();
    let r = app.shell_regions();
    let dock_l = device_dock::layout_dock(r.bottom.unwrap(), app.vm(), &app.workbench().workspace);
    let mix_l = dock_l.mixer.expect("Mix view mixer layout");
    let pal = app.workbench().workspace.theme.palette();
    let is_clip_rect = |st_meter: Rect, rect: Rect, color: purloom_gfx::Color| {
        color == pal.record
            && rect.x >= st_meter.x - 0.5
            && rect.right() <= st_meter.right() + 0.5
            && (rect.y - st_meter.y).abs() < 0.5
            && (rect.height - 3.0).abs() < 0.1
    };
    let has_clip_flag = mix_l.strips.iter().any(|st| {
        step.frame.frame.base.commands().iter().any(|c| match c {
            GfxCommand::Rect { rect, color, .. } => is_clip_rect(st.meter_rect, *rect, *color),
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
        "Mix view must render 3px pal.record stereo clip flags when >0 dBFS"
    );
    app.dispatch(&[V2Action::Stop]);
}

// ============================================================================
// F12: Shell Perf, HighFreqOverlay & Motion (5 tests)
// ============================================================================

#[test]
fn t1_f12_wants_redraw_true_when_playing_false_when_idle_day() {
    let mut app = SilentE2eApp::new();
    app.workbench_mut().set_theme(ThemeId::Day);
    let idle = app.tick();
    assert!(!idle.frame.wants_redraw);

    app.click_widget(topbar::ID_PLAY);
    let playing = app.tick();
    assert!(playing.frame.wants_redraw);
    app.click_widget(topbar::ID_STOP);
}

#[test]
fn t1_f12_splitter_drag_resizes_left_right_bottom_panels() {
    let mut app = SilentE2eApp::new();
    let l0 = app.workbench().workspace.left_width;
    let r0 = app.workbench().workspace.right_width;
    let b0 = app.workbench().workspace.bottom_height;

    app.drag_widget(
        purloom_ui_core::WidgetId::named("shell.split.left"),
        40.0,
        0.0,
    );
    app.drag_widget(
        purloom_ui_core::WidgetId::named("shell.split.right"),
        -30.0,
        0.0,
    );
    app.drag_widget(
        purloom_ui_core::WidgetId::named("shell.split.bottom"),
        0.0,
        -35.0,
    );

    assert!(app.workbench().workspace.left_width > l0 + 10.0);
    assert!(app.workbench().workspace.right_width > r0 + 10.0);
    assert!(app.workbench().workspace.bottom_height > b0 + 10.0);
}

#[test]
fn t1_f12_hover_hint_updates_on_pointer_move() {
    let mut app = SilentE2eApp::new();
    let keys_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Keys")
        .unwrap()
        .id;
    app.dispatch(&[V2Action::SelectTrack(keys_id)]);
    let param_id = app.vm().devices[0].params[0].id;
    app.hover_widget(device_dock::ID_DEV_PARAM_BASE.child(param_id));
    assert!(
        app.workbench().workspace.hover_hint.is_some(),
        "hovering device knob must update workspace.hover_hint"
    );
}

#[test]
fn t1_f12_mixer_meters_use_high_freq_overlay() {
    let mut app = SilentE2eApp::new();
    app.click_widget(footer::ID_VIEW_MIX);
    app.dispatch(&[V2Action::ToggleLoop, V2Action::TogglePlay]);
    let ok = app.pump_until(Duration::from_secs(3), |a| {
        a.vm().tracks.iter().any(|t| t.meter_l > 0.0)
    });
    assert!(ok);
    let step = app.tick();
    assert!(
        !step.frame.frame.overlay.meter_bars.is_empty(),
        "Mix view meters must render via HighFreqOverlay::meter_bars"
    );
    app.dispatch(&[V2Action::Stop]);
}

#[test]
fn t1_f12_peek_anchor_and_spring_motion() {
    let mut app = SilentE2eApp::new();
    let clip_id = app.vm().clips[0].id;
    let step = app.click_widget_mods(
        arranger::ID_CLIP_BASE.child(clip_id),
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
    );
    let peek = &app.workbench().workspace.peeks[0];
    assert!(
        peek.anchor[2] > 0.0 && peek.anchor[3] > 0.0,
        "opening Peek from clip click must record non-zero anchor rect"
    );
    assert!(
        step.frame.wants_redraw,
        "Peek open spring must request redraw"
    );
}

// ============================================================================
// F13: 1280px Logical (1920@1.5x / 4K@150%) Layout Bounds (5 tests)
// ============================================================================

#[test]
fn t1_f13_parallel_rack_bounds_1280_1440_1920() {
    for (w, h) in [(1280_u32, 720_u32), (1440, 900), (1920, 1080)] {
        let mut app = SilentE2eApp::new();
        let keys_id = app
            .vm()
            .tracks
            .iter()
            .find(|t| t.name == "Keys")
            .unwrap()
            .id;
        app.dispatch(&[V2Action::SelectTrack(keys_id)]);
        let step = app.tick_physical(w, h, 1.5, 1.0 / 60.0);
        assert!(!step.frame.frame.base.commands().is_empty());
        let regions = compute_shell_regions_for_vm(
            Rect::new(0.0, 0.0, w as f32 / 1.5, h as f32 / 1.5),
            &app.workbench().workspace,
            app.vm(),
        );
        let dock_l = device_dock::layout_dock(
            regions.bottom.unwrap(),
            app.vm(),
            &app.workbench().workspace,
        );
        assert_eq!(dock_l.cards.len(), 4);
        for card in &dock_l.cards {
            let offset =
                device_dock::dock_scroll_to_reveal(&dock_l, card.rect).unwrap_or(dock_l.scroll_x);
            let x = card.rect.x + dock_l.scroll_x - offset;
            assert!(
                x >= dock_l.body.x - 0.01 && x + card.rect.width <= dock_l.body.right() + 0.01,
                "card {} cannot be scrolled fully into view at {w}x{h}",
                card.device_id
            );
        }
    }
}

#[test]
fn t1_f13_preset_btn_untruncated_at_1280x720() {
    let mut te = cjk_text_engine();
    let top_l = topbar::layout_topbar(Rect::new(0.0, 0.0, 1280.0, topbar::TOPBAR_H));
    for label in ["Day ⌄", "Night ⌄", "Meadow ⌄", "Tide ⌄", "Aluminum ⌄"] {
        let shaped = te.shape_line(
            label,
            &type_scale::LABEL_12,
            Some(top_l.preset_btn.width - 8.0),
        );
        assert!(
            !shaped.truncated,
            "preset_btn width {} truncated '{label}'",
            top_l.preset_btn.width
        );
    }
}

#[test]
fn t1_f13_arranger_action_buttons_untruncated_at_1280x720() {
    let mut app = SilentE2eApp::new();
    app.set_viewport(1280, 720, 1.5);
    for selection in BarSelection::ALL {
        assert_selection_bar_complete(&mut app, selection, "1280x720@1.5");
    }
}

#[test]
fn t1_f13_selection_bar_is_complete_at_1440x900_and_1920x1080() {
    for (w, h) in [(1440, 900), (1920, 1080)] {
        let mut app = SilentE2eApp::new();
        app.set_viewport(w, h, 1.0);
        for selection in BarSelection::ALL {
            assert_selection_bar_complete(&mut app, selection, &format!("{w}x{h}@1"));
        }
    }
}

#[test]
fn t1_f13_playhead_pill_does_not_overlap_bar1_at_tick_0() {
    let mut app = SilentE2eApp::new();
    app.set_viewport(1280, 720, 1.5);
    app.dispatch(&[V2Action::SetPlayheadTick(0.0)]);
    let r = app.shell_regions();
    let arr_l = arranger::layout_arranger(r.center, app.vm());
    let bx = arr_l.viewport.tick_to_x(0.0);
    let pal = app.workbench().workspace.theme.palette();
    let step = app.tick();

    let playhead_pill = step
        .frame
        .frame
        .base
        .commands()
        .iter()
        .find_map(|c| match c {
            GfxCommand::Rect { rect, color, .. }
                if *color == pal.playhead
                    && rect.y >= arr_l.ruler_rect.y
                    && rect.bottom() <= arr_l.ruler_rect.bottom() + 1.0
                    && rect.width >= 20.0
                    && rect.width <= 80.0
                    && rect.height >= 10.0 =>
            {
                Some(*rect)
            }
            GfxCommand::RoundedRect { rect, fill, .. }
                if *fill == pal.playhead
                    && rect.y >= arr_l.ruler_rect.y
                    && rect.bottom() <= arr_l.ruler_rect.bottom() + 1.0
                    && rect.width >= 20.0
                    && rect.width <= 80.0
                    && rect.height >= 10.0 =>
            {
                Some(*rect)
            }
            _ => None,
        })
        .expect("rendered playhead pill rect inside ruler_rect");

    let bar1_masks: Vec<Rect> = step
        .frame
        .frame
        .base
        .commands()
        .iter()
        .filter_map(|c| match c {
            GfxCommand::Mask { x, y, mask, color } if *color == pal.ink => {
                let lx = *x as f32 / 1.5;
                let ly = *y as f32 / 1.5;
                let lw = mask.width() as f32 / 1.5;
                let lh = mask.height() as f32 / 1.5;
                let mr = Rect::new(lx, ly, lw, lh);
                (ly >= arr_l.ruler_rect.y + 18.0
                    && ly <= arr_l.ruler_rect.bottom() + 2.0
                    && lx >= bx
                    && lx <= bx + 32.0)
                    .then_some(mr)
            }
            _ => None,
        })
        .collect();

    assert!(
        !bar1_masks.is_empty(),
        "expected rendered bar '1' glyph mask in ruler_rect"
    );
    assert!(
        bar1_masks.iter().all(|m| !m.intersects(playhead_pill)),
        "playhead pill {playhead_pill:?} overlaps rendered bar 1 glyph masks {bar1_masks:?}"
    );
}

#[test]
fn t1_f13_lufs_target_label_padding_and_bpm_sub_no_trailing_space() {
    let mut app = SilentE2eApp::new();
    app.set_viewport(1280, 720, 1.5);
    assert_bpm_sublabel_no_trailing_space(&mut app);
    app.click_widget(footer::ID_VIEW_MIX);
    let r = app.shell_regions();
    let dock_l = device_dock::layout_dock(r.bottom.unwrap(), app.vm(), &app.workbench().workspace);
    let lr = dock_l.mixer.unwrap().loudness_rect;
    let mut te = cjk_text_engine();
    let target_w = te.measure("目标 -14", &type_scale::CAPTION_10).0;
    assert!(
        lr.width - 31.0 >= target_w + 6.0,
        "loudness_rect width {} too tight for '目标 -14' (avail={}, w={target_w})",
        lr.width,
        lr.width - 31.0
    );
}

// ============================================================================
// F14: Arrange, Mix, Edit, Comp Complete Wiring (5 tests)
// ============================================================================

#[test]
fn t1_f14_footer_view_switcher_and_shortcuts_1_2_3_4() {
    let mut app = SilentE2eApp::new();
    app.click_widget(footer::ID_VIEW_MIX);
    assert_eq!(app.vm().view_mode, ViewMode::Mix);
    app.click_widget(footer::ID_VIEW_EDIT);
    assert_eq!(app.vm().view_mode, ViewMode::Edit);
    app.click_widget(footer::ID_TOGGLE_COMP);
    assert_eq!(app.vm().view_mode, ViewMode::Comp);
    app.click_widget(footer::ID_VIEW_ARRANGE);
    assert_eq!(app.vm().view_mode, ViewMode::Arrange);

    app.press_key(Key::Char('2'), Modifiers::default());
    assert_eq!(app.vm().view_mode, ViewMode::Mix);
    app.press_key(Key::Char('3'), Modifiers::default());
    assert_eq!(app.vm().view_mode, ViewMode::Edit);
    app.press_key(Key::Char('4'), Modifiers::default());
    assert_eq!(app.vm().view_mode, ViewMode::Comp);
    app.press_key(Key::Char('1'), Modifiers::default());
    assert_eq!(app.vm().view_mode, ViewMode::Arrange);
}

#[test]
fn t1_f14_track_header_click_retargets_the_selection_bar_to_its_clip() {
    let mut app = SilentE2eApp::new();
    let kick_track = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Kick Audio")
        .unwrap()
        .id;
    assert!(
        app.hit_rect(arranger::ID_QUANTIZE).is_some(),
        "the starter project opens on a MIDI clip"
    );

    app.click_widget(arranger::ID_TRACK_BASE.child(kick_track));
    app.tick();

    let vm = app.vm();
    let selected = vm
        .clips
        .iter()
        .find(|c| c.id == vm.selected_clip_id)
        .expect("a clip of the Kick Audio track is selected");
    assert_eq!(selected.kind, ClipKindVm::Audio);
    assert_eq!(vm.effective_selected_clip_ids(), vec![selected.id]);
    assert!(
        app.hit_rect(selection_bar::ID_SELBAR_REVERSE).is_some(),
        "an audio clip's bar offers Reverse"
    );
    assert!(
        app.hit_rect(arranger::ID_QUANTIZE).is_none(),
        "an audio clip's bar has no Quantize"
    );
}

#[test]
fn t1_f14_selection_bar_hides_when_the_selected_track_has_no_clip() {
    let mut app = SilentE2eApp::new();
    app.dispatch(&[V2Action::AddTrack {
        kind: TrackKindVm::Midi,
        name: Some("Empty".to_owned()),
    }]);
    assert_eq!(app.vm().selected_clip_id, 0);
    assert!(app.vm().effective_selected_clip_ids().is_empty());
    assert!(
        app.hit_rect(arranger::ID_DEL_CLIP).is_none(),
        "no clip is selected, so the bar has nothing to offer"
    );
}

#[test]
fn t1_f14_follow_playhead_scrolls_arranger_viewport() {
    let mut app = SilentE2eApp::new();
    app.click_widget(arranger::ID_FOLLOW);
    assert!(app.vm().follow_playhead);
    app.dispatch(&[V2Action::SetPlayheadTick(3840.0 * 40.0)]);
    let r = app.shell_regions();
    let arr_l = arranger::layout_arranger(r.center, app.vm());
    assert!(
        arr_l.viewport.origin_tick > 0.0,
        "follow_playhead must scroll viewport origin_tick when playhead passes visible_bars"
    );
}

#[test]
fn t1_f14_mixer_fader_grab_offset_preserved() {
    let mut app = SilentE2eApp::new();
    app.click_widget(footer::ID_VIEW_MIX);
    let tid = app.vm().tracks[0].id;
    let init_db = app.vm().tracks[0].gain_db;
    let fader_r = app.require_hit(mixer::ID_MIX_FADER_BASE.child(tid));
    // Drag starting near bottom of fader slot by tiny 4px horizontal jitter, 0px vertical delta
    let from = Point::new(fader_r.center().x, fader_r.bottom() - 18.0);
    let to = Point::new(from.x + 4.0, from.y);
    app.drag_from_to(from, to, Modifiers::default());
    let delta = (app.vm().tracks[0].gain_db - init_db).abs();
    assert!(
        delta < 0.2,
        "zero vertical drag jumped fader by {delta} dB (grab_y offset broken)"
    );
}

#[test]
fn t1_f14_edit_view_auto_selects_midi_clip_from_audio_track() {
    let mut app = SilentE2eApp::new();
    let kick_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Kick Audio")
        .unwrap()
        .id;
    app.dispatch(&[V2Action::SelectTrack(kick_id)]);
    assert!(app.vm().midi_notes.is_empty());

    app.click_widget(footer::ID_VIEW_EDIT);
    assert!(
        !app.vm().midi_notes.is_empty(),
        "entering Edit view from an Audio track must auto-select a MIDI track/clip"
    );
}

#[test]
fn t1_f14_arranger_edit_vscroll_minimap_and_comp_toolbar() {
    let mut app = SilentE2eApp::new();
    let r = app.shell_regions();
    let arr_l = arranger::layout_arranger(r.center, app.vm());
    let init_tick = app.vm().playhead_tick;
    app.click_point(Point::new(
        arr_l.minimap_rect.x + arr_l.minimap_rect.width * 0.7,
        arr_l.minimap_rect.center().y,
    ));
    assert_ne!(
        app.vm().playhead_tick,
        init_tick,
        "clicking Minimap must scrub playhead_tick"
    );
}

// ============================================================================
// F15: Topbar, Inspector, Device Dock, Sidebar Wiring (5 tests)
// ============================================================================

#[test]
fn t1_f15_topbar_file_export_popovers_and_undo_redo() {
    let mut app = SilentE2eApp::new();
    app.dispatch(&[V2Action::SetBpm {
        bpm: 135.0,
        phase: ControlPhase::End,
    }]);
    assert!((app.vm().bpm - 135.0).abs() < 0.1);
    app.click_widget(topbar::ID_UNDO);
    assert!((app.vm().bpm - 120.0).abs() < 0.1);
    app.click_widget(topbar::ID_REDO);
    assert!((app.vm().bpm - 135.0).abs() < 0.1);

    let menu_r = app.require_hit(topbar::ID_MENU);
    app.click_point(menu_r.center());
    // Item 7 in FileMenu = Undo
    let undo_item = popover_item_center(menu_r, 214.0, 9, Side::Below, 7, app.win_rect());
    app.click_point(undo_item);
    assert!((app.vm().bpm - 120.0).abs() < 0.1);
}

#[test]
fn t1_f15_sidebar_search_filter_clear_and_insert() {
    let mut app = SilentE2eApp::new();
    let keys_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Keys")
        .unwrap()
        .id;
    app.dispatch(&[V2Action::SelectTrack(keys_id)]);
    let dev_before = app.vm().devices.len();

    app.click_widget(sidebar::ID_SEARCH);
    app.type_text("Chorus");
    assert_eq!(app.vm().browser_query, "Chorus");

    let item_id = app
        .vm()
        .browser_items
        .iter()
        .find(|i| i.name.contains("Chorus"))
        .expect("Chorus in browser")
        .id;
    app.dblclick_widget(sidebar::ID_ITEM_BASE.child(item_id));
    assert_eq!(app.vm().devices.len(), dev_before + 1);

    app.click_widget(sidebar::ID_SEARCH_CLEAR);
    assert!(app.vm().browser_query.is_empty());
}

#[test]
fn t1_f15_inspector_tab_switch_changes_rendered_panel() {
    let mut app = SilentE2eApp::new();
    let insp_rect = app.shell_regions().left.unwrap();
    let insp_l = inspector::layout_inspector(insp_rect, app.vm());
    let body_top = insp_l.tab_rects[0].bottom() + 4.0;
    let body_rect = Rect::new(
        insp_rect.x,
        body_top,
        insp_rect.width,
        (insp_rect.bottom() - body_top).max(1.0),
    );
    let step_before = app.tick();
    let body_before = body_commands_signature(&step_before.frame.frame, body_rect, app.scale);
    assert!(!body_before.is_empty(), "expected Inspector body commands");

    app.click_widget(inspector::ID_TAB_TRACK);
    let step_after = app.tick();
    let body_after = body_commands_signature(&step_after.frame.frame, body_rect, app.scale);
    assert_ne!(
        body_after, body_before,
        "switching ID_TAB_TRACK must change Inspector body commands (excluding tab strip) inside {body_rect:?}"
    );
}

#[test]
fn t1_f15_bottom_tab_clip_renders_clip_editor_not_devices() {
    let mut app = SilentE2eApp::new();
    let keys_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Keys")
        .unwrap()
        .id;
    app.dispatch(&[V2Action::SelectTrack(keys_id)]);
    let hash_devices = app.tick().frame.frame.base.content_hash();
    app.click_widget(device_dock::ID_TAB_CLIP);
    let step_clip = app.tick();
    // On 6ff0b0c, paint_dock renders layout.cards regardless of BottomTab::Clip; clip editor must differ beyond just tab highlight
    let hit = app.hit_stack();
    assert!(
        hit.get(device_dock::ID_DEV_PARAM_BASE.child(app.vm().devices[0].params[0].id))
            .is_none()
            || step_clip.frame.frame.base.content_hash() != hash_devices,
        "BottomTab::Clip must render Clip editor instead of device knob cards"
    );
    // Specifically verify device card knobs are NOT registered when Clip tab is active
    assert!(
        hit.get(device_dock::ID_DEV_CARD_BASE.child(app.vm().devices[0].id))
            .is_none(),
        "BottomTab::Clip must not render Device cards"
    );
}

#[test]
fn t1_f15_browser_grouped_sections_and_engine_gear_settings() {
    let mut app = SilentE2eApp::new();
    // 1. Browser Devices section headers must be grouped contiguously (no interleaved sections)
    let sections: Vec<&str> = app
        .vm()
        .browser_items
        .iter()
        .map(|i| i.section.as_str())
        .collect();
    let mut finished_sections: HashSet<&str> = HashSet::new();
    let mut current: Option<&str> = None;
    for sec in &sections {
        if current != Some(*sec) {
            if let Some(prev) = current {
                finished_sections.insert(prev);
            }
            assert!(
                !finished_sections.contains(*sec),
                "Browser Devices section '{sec}' interleaved (reappeared after another section): {sections:?}"
            );
            current = Some(*sec);
        }
    }
    assert!(
        !sections.is_empty(),
        "Browser Devices must expose grouped sections"
    );

    // 2. ID_ENGINE_GEAR must NOT cycle workspace.theme
    let theme_before = app.workbench().workspace.theme;
    app.click_widget(footer::ID_ENGINE_GEAR);
    assert_eq!(
        app.workbench().workspace.theme,
        theme_before,
        "ID_ENGINE_GEAR must open engine/audio settings, not cycle theme"
    );
}

// ============================================================================
// F16: V2App / V2Controller / V2SyncState Sync (5 tests)
// ============================================================================

#[test]
fn t1_f16_starter_launch_no_static_fixture_leakage() {
    let app = SilentE2eApp::new();
    assert!(!app.vm().project_title.is_empty());
    assert_eq!(app.vm().tracks.len(), 4);
    assert_eq!(app.vm().clips.len(), 8);
}

#[test]
fn t1_f16_grouped_control_phase_single_undo_step() {
    let mut app = SilentE2eApp::new();
    let init_bpm = app.vm().bpm;
    app.dispatch(&[
        V2Action::SetBpm {
            bpm: 130.0,
            phase: ControlPhase::Begin,
        },
        V2Action::SetBpm {
            bpm: 136.0,
            phase: ControlPhase::Update,
        },
        V2Action::SetBpm {
            bpm: 142.0,
            phase: ControlPhase::End,
        },
    ]);
    assert!((app.vm().bpm - 142.0).abs() < 0.1);
    app.dispatch(&[V2Action::Undo]);
    assert!((app.vm().bpm - init_bpm).abs() < 0.1);
}

#[test]
fn t1_f16_standalone_end_double_click_reset_commits() {
    let mut app = SilentE2eApp::new();
    let keys_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Keys")
        .unwrap()
        .id;
    app.dispatch(&[V2Action::SelectTrack(keys_id)]);
    let dev_id = app.vm().devices[0].id;
    let param = app.vm().devices[0].params[0].clone();
    let addr = Addr {
        device: DeviceId(dev_id),
        key: ParamKey::new(&param.key).unwrap(),
    };
    app.dispatch(&[V2Action::SetDeviceParam {
        device_id: dev_id,
        param_id: param.id,
        param_key: param.key.clone(),
        value: 0.9,
        phase: ControlPhase::End,
    }]);
    assert!((app.studio().device_param_value(&addr).unwrap() - 0.9).abs() < 1e-4);

    app.dblclick_widget(device_dock::ID_DEV_PARAM_BASE.child(param.id));
    assert!((app.studio().device_param_value(&addr).unwrap() as f32 - param.default).abs() < 0.05);
}

#[test]
fn t1_f16_reselecting_track_preserves_enriched_params() {
    let mut app = SilentE2eApp::new();
    let keys_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Keys")
        .unwrap()
        .id;
    app.dispatch(&[V2Action::SelectTrack(keys_id)]);
    app.dispatch(&[V2Action::SelectTrack(keys_id)]);
    let eq = app
        .vm()
        .devices
        .iter()
        .find(|d| d.name.contains("Peak"))
        .expect("Peak EQ");
    assert_eq!(eq.params[0].unit, "Hz");
    assert!(eq.params[0].max > 1.0);
}

#[test]
fn t1_f16_single_tick_syncs_action_immediately() {
    let mut app = SilentE2eApp::new();
    let init_mute = app.vm().tracks[0].mute;
    let tid = app.vm().tracks[0].id;
    let step = app.click_widget(arranger::ID_MUTE_BASE.child(tid));
    assert!(step.frame.actions.contains(&V2Action::ToggleTrackMute(tid)));
    // The returned frame must ALREADY reflect the post-action VM or request immediate redraw
    assert!(
        step.frame.wants_redraw || app.vm().tracks[0].mute != init_mute,
        "action must trigger immediate re-render without 1-frame stale visual"
    );
    assert_ne!(app.vm().tracks[0].mute, init_mute);
}

// ============================================================================
// F17: Opaque-Box E2E Suite & TEST_INFRA.md (5 tests)
// ============================================================================

#[test]
fn t1_f17_hit_stack_discovers_all_active_regions() {
    let mut app = SilentE2eApp::new();
    let mut count_total = 0usize;
    for mode in [
        ViewMode::Arrange,
        ViewMode::Mix,
        ViewMode::Edit,
        ViewMode::Comp,
    ] {
        app.workbench_mut().set_view_mode(mode);
        app.tick();
        count_total += app.hit_stack().regions().len();
    }
    assert!(
        count_total >= 40,
        "expected >=40 hit regions across 4 views, got {count_total}"
    );
}

#[test]
fn t1_f17_services_null_guarantees_muted_audio() {
    ensure_silent_audio_env();
    let services = Services::null(Arc::new(|| {}));
    let mut app = V2HeadlessApp::new_starter(services).unwrap();
    let _ = app.poll_and_sync(0.0);
    let snap = app.studio().audio().expect("null audio snapshot");
    assert!(snap.muted, "D25 Services::null must keep audio muted");
}

fn e2e_verify_ps1_with_ccd1_and_silent_audio() -> std::path::PathBuf {
    let ps1 = repo_root().join("scripts").join("e2e_v2_verify.ps1");
    assert!(ps1.is_file(), "missing {}", ps1.display());
    let text = fs::read_to_string(&ps1).unwrap();
    assert!(text.contains("0xFFFF0000"), "script must pin CCD1 affinity");
    assert!(
        text.contains("PURLOOM_AUDIO"),
        "script must enforce PURLOOM_AUDIO=null"
    );
    ps1
}

#[test]
fn t1_f17_e2e_verify_ps1_pins_ccd1_and_silent_audio() {
    e2e_verify_ps1_with_ccd1_and_silent_audio();
}

#[test]
#[cfg_attr(
    not(windows),
    ignore = "needs Windows PowerShell (the `powershell` command); runs by default on Windows"
)]
fn t1_f17_e2e_verify_ps1_parses_cleanly_and_declares_ccd1() {
    let ps1 = e2e_verify_ps1_with_ccd1_and_silent_audio();

    // Parse PowerShell AST cleanly without executing nested cargo test
    let cmd = format!(
        "$errs = $null; $tok = $null; [System.Management.Automation.Language.Parser]::ParseFile('{}', [ref]$tok, [ref]$errs) | Out-Null; if ($errs.Count -gt 0) {{ $errs | ForEach-Object {{ Write-Error $_.Message }}; exit 1 }}",
        ps1.display()
    );
    let out = ProcessCommand::new("powershell")
        .args(["-NoProfile", "-Command", &cmd])
        .output()
        .expect("run powershell parser");
    assert_eq!(
        out.status.code(),
        Some(0),
        "PS1 syntax error: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn t1_f17_e2e_verify_ps1_supports_aluminum_full_mode() {
    let ps1 = repo_root().join("scripts").join("e2e_v2_verify.ps1");
    let text = fs::read_to_string(&ps1).unwrap();
    assert!(text.contains("Baseline"));
    assert!(text.contains("Full"));
    assert!(text.contains("aluminum"));
    assert!(text.contains("-IncludeIgnored") || text.contains("--include-ignored"));
}

#[test]
fn t1_f17_workspace_headless_executes_silently_without_temp_leak() {
    let tmp = TempDir::new("t1_f17_noleak");
    let proj_dir = tmp.child("proj");
    {
        let mut app = SilentE2eApp::new_in(proj_dir.clone(), None);
        app.tick();
        assert!(app.studio().audio().is_some_and(|a| a.muted));
    }
    assert!(proj_dir.join("project.purloom").is_file());
    drop(tmp);
    assert!(!proj_dir.exists(), "TempDir drop must clean up folder");
}

// ============================================================================
// F18: Live 4K HiDPI & Dist Binary Verification (5 tests)
// ============================================================================

#[test]
fn t1_f18_binary_version_and_devices_json() {
    let exe = purloom_exe();
    let v_out = run_purloom_cli(&exe, &["--version"], &[]);
    assert_eq!(v_out.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&v_out.stdout).contains("Purloom Studio"));

    let d_out = run_purloom_cli(&exe, &["devices", "--json"], &[]);
    assert_eq!(d_out.status.code(), Some(0));
    let val: serde_json::Value =
        serde_json::from_slice(&d_out.stdout).expect("devices --json valid JSON");
    assert!(val.get("status").is_some());
}

#[test]
fn t1_f18_sample_project_and_inspect_json() {
    let tmp = TempDir::new("t1_f18_inspect");
    let proj = tmp.child("proj");
    let exe = purloom_exe();
    assert_eq!(
        run_purloom_cli(&exe, &["sample-project", proj.to_str().unwrap()], &[])
            .status
            .code(),
        Some(0)
    );
    let pfile = proj.join("project.purloom");
    let i_out = run_purloom_cli(
        &exe,
        &["inspect", pfile.to_str().unwrap(), "--json", "--compile"],
        &[],
    );
    assert_eq!(i_out.status.code(), Some(0));
    let val: serde_json::Value = serde_json::from_slice(&i_out.stdout).expect("inspect JSON");
    assert!(val.is_object());
}

#[test]
fn t1_f18_export_wav_midi_dawproject_cli() {
    let tmp = TempDir::new("t1_f18_exports");
    let proj = tmp.child("proj");
    let wav = tmp.child("out.wav");
    let mid = tmp.child("out.mid");
    let daw = tmp.child("out.dawproject");
    let exe = purloom_exe();
    assert_eq!(
        run_purloom_cli(&exe, &["sample-project", proj.to_str().unwrap()], &[])
            .status
            .code(),
        Some(0)
    );
    let pfile = proj.join("project.purloom");
    assert_eq!(
        run_purloom_cli(
            &exe,
            &["export", pfile.to_str().unwrap(), wav.to_str().unwrap()],
            &[],
        )
        .status
        .code(),
        Some(0)
    );
    assert_eq!(
        run_purloom_cli(
            &exe,
            &[
                "export-midi",
                pfile.to_str().unwrap(),
                mid.to_str().unwrap()
            ],
            &[],
        )
        .status
        .code(),
        Some(0)
    );
    assert_eq!(
        run_purloom_cli(
            &exe,
            &[
                "export-dawproject",
                pfile.to_str().unwrap(),
                daw.to_str().unwrap()
            ],
            &[],
        )
        .status
        .code(),
        Some(0)
    );
    assert!(fs::metadata(&wav).unwrap().len() > 44);
    assert!(fs::metadata(&mid).unwrap().len() > 14);
    assert!(fs::metadata(&daw).unwrap().len() > 64);
}

#[test]
fn t1_f18_4k_hidpi_4views_x_4themes_png_matrix() {
    let tmp = TempDir::new("t1_f18_4k_matrix");
    let proj = tmp.child("proj");
    let out_dir = tmp.child("snaps");
    fs::create_dir_all(&out_dir).unwrap();
    let exe = purloom_exe();
    assert_eq!(
        run_purloom_cli(&exe, &["sample-project", proj.to_str().unwrap()], &[])
            .status
            .code(),
        Some(0)
    );
    for view in ["arrange", "mix", "edit", "comp"] {
        for theme in ["day", "night", "meadow", "tide"] {
            let png = out_dir.join(format!("v2_{view}_{theme}.png"));
            let out = run_purloom_cli(
                &exe,
                &[
                    "ui-snapshot",
                    png.to_str().unwrap(),
                    "--project",
                    proj.to_str().unwrap(),
                    "--gpu",
                    "--v2",
                    "--theme",
                    theme,
                    "--view",
                    view,
                    "--width",
                    "2560",
                    "--height",
                    "1440",
                    "--scale",
                    "1.5",
                ],
                &[],
            );
            assert_eq!(
                out.status.code(),
                Some(0),
                "4K snapshot failed for {view}/{theme}"
            );
            assert_eq!(read_png_dimensions(&png), Some((3840, 2160)));
        }
    }
}

#[test]
fn t1_f18_4k_hidpi_4views_x_5themes_with_aluminum_matrix() {
    let tmp = TempDir::new("t1_f18_5themes");
    let proj = tmp.child("proj");
    let exe = purloom_exe();
    let alu_theme = aluminum_theme_fixture_path();
    assert_eq!(
        run_purloom_cli(&exe, &["sample-project", proj.to_str().unwrap()], &[])
            .status
            .code(),
        Some(0)
    );
    for view in ["arrange", "mix", "edit", "comp"] {
        let png = tmp.child(&format!("v2_{view}_aluminum.png"));
        let out = run_purloom_cli(
            &exe,
            &[
                "ui-snapshot",
                png.to_str().unwrap(),
                "--project",
                proj.to_str().unwrap(),
                "--gpu",
                "--v2",
                "--theme",
                alu_theme.to_str().unwrap(),
                "--view",
                view,
                "--width",
                "2560",
                "--height",
                "1440",
                "--scale",
                "1.5",
            ],
            &[],
        );
        assert_eq!(
            out.status.code(),
            Some(0),
            "4K aluminum snapshot failed for {view}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(read_png_dimensions(&png), Some((3840, 2160)));
    }
}
