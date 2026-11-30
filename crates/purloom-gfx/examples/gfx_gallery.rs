//! Standalone `wgpu` GPU renderer gallery & performance proof (P1).
//!
//! Exercises Figma Purloom tokens (`E1 Raised`, `E2 Sheet`, `I1 Well`, `E4 Float`),
//! all 4 theme backdrops (`Day`, `Night`, `Meadow`, `Tide Ocean`), analytic rounded-rect
//! outer & inner shadows, shader-side rounded clipping, Dual Kawase backdrop blur,
//! tessellated EQ frequency response curves, audio waveform peaks, rotary DAW knobs,
//! and decoupled `HighFreqOverlay` playheads/meters at 1080p and 4K.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use purloom_gfx::{
    Backdrop, Color, Command, FrameScene, GpuContext, GpuRenderer, HighFreqOverlay, LineCapStyle,
    LineJoinStyle, PathData, Point, Rect, RibbonPoint, Scene, StrokeStyle, WgpuPowerPreference,
};

struct ThemeSwatch {
    variant: u32,
    desk_top: Color,
    desk_bot: Color,
    sheet: Color,
    well: Color,
    raised: Color,
    line: Color,
    shade: Color,
    shade2: Color,
    light: Color,
    accent: Color,
    select: Color,
    clip: Color,
    run: Color,
    playhead: Color,
    ink: Color,
}

fn themes() -> [ThemeSwatch; 4] {
    [
        // Day (Figma 01 编排 · Day)
        ThemeSwatch {
            variant: 0,
            desk_top: Color::rgb(0xEC, 0xE9, 0xE2),
            desk_bot: Color::rgb(0xE4, 0xE0, 0xD8),
            sheet: Color::rgb(0xF9, 0xF7, 0xF2),
            well: Color::rgb(0xEF, 0xEC, 0xE5),
            raised: Color::rgb(0xFF, 0xFF, 0xFF),
            line: Color::rgb(0xDE, 0xDA, 0xD2),
            shade: Color::rgba(0x46, 0x34, 0x18, 0x24),
            shade2: Color::rgba(0x46, 0x34, 0x18, 0x16),
            light: Color::rgba(0xFF, 0xFF, 0xFF, 0xF2),
            accent: Color::rgb(0xA4, 0x4D, 0x37),
            select: Color::rgb(0x2C, 0x6A, 0x82),
            clip: Color::rgb(0xC1, 0x98, 0x3A),
            run: Color::rgb(0x55, 0x7A, 0x3A),
            playhead: Color::rgb(0xA0, 0x7A, 0x2A),
            ink: Color::rgb(0x1D, 0x20, 0x26),
        },
        // Night (Figma 04 混音 · Night)
        ThemeSwatch {
            variant: 1,
            desk_top: Color::rgb(0x13, 0x18, 0x23),
            desk_bot: Color::rgb(0x0E, 0x12, 0x1B),
            sheet: Color::rgb(0x1C, 0x21, 0x2C),
            well: Color::rgb(0x14, 0x19, 0x23),
            raised: Color::rgb(0x29, 0x30, 0x3D),
            line: Color::rgb(0x2A, 0x31, 0x3E),
            shade: Color::rgba(0x03, 0x06, 0x0C, 0x8C),
            shade2: Color::rgba(0x03, 0x06, 0x0C, 0x52),
            light: Color::rgba(0xDF, 0xE8, 0xFF, 0x18),
            accent: Color::rgb(0xE2, 0x94, 0x7A),
            select: Color::rgb(0x8F, 0xBA, 0xD8),
            clip: Color::rgb(0x7D, 0xBD, 0xFA),
            run: Color::rgb(0x9C, 0xC0, 0x8A),
            playhead: Color::rgb(0xDC, 0xC8, 0x8F),
            ink: Color::rgb(0xE7, 0xEB, 0xF2),
        },
        // Meadow (Figma 02 编辑 · Meadow)
        ThemeSwatch {
            variant: 2,
            desk_top: Color::rgb(0xDC, 0xE0, 0xC1),
            desk_bot: Color::rgb(0xD3, 0xD8, 0xB5),
            sheet: Color::rgb(0xF6, 0xF5, 0xE5),
            well: Color::rgb(0xE5, 0xE8, 0xCF),
            raised: Color::rgb(0xFD, 0xFD, 0xF6),
            line: Color::rgb(0xD2, 0xD8, 0xBA),
            shade: Color::rgba(0x3E, 0x4A, 0x22, 0x29),
            shade2: Color::rgba(0x3E, 0x4A, 0x22, 0x18),
            light: Color::rgba(0xFF, 0xFF, 0xFF, 0xF2),
            accent: Color::rgb(0x4F, 0x67, 0x2C),
            select: Color::rgb(0x3D, 0x7C, 0x84),
            clip: Color::rgb(0xC1, 0x98, 0x3A),
            run: Color::rgb(0x5E, 0x8A, 0x36),
            playhead: Color::rgb(0xB3, 0x8B, 0x2E),
            ink: Color::rgb(0x26, 0x2C, 0x1D),
        },
        // Tide (Figma 03 拼接 · Tide Ocean)
        ThemeSwatch {
            variant: 3,
            desk_top: Color::rgb(0xD8, 0xE8, 0xEC),
            desk_bot: Color::rgb(0xBE, 0xD7, 0xDE),
            sheet: Color::rgb(0xF4, 0xF8, 0xF7),
            well: Color::rgb(0xDF, 0xE9, 0xEA),
            raised: Color::rgb(0xFC, 0xFE, 0xFE),
            line: Color::rgb(0xC6, 0xD6, 0xDA),
            shade: Color::rgba(0x1F, 0x43, 0x50, 0x2B),
            shade2: Color::rgba(0x1F, 0x43, 0x50, 0x1A),
            light: Color::rgba(0xFF, 0xFF, 0xFF, 0xF2),
            accent: Color::rgb(0x90, 0x48, 0x39),
            select: Color::rgb(0x2F, 0x82, 0x99),
            clip: Color::rgb(0xBD, 0x71, 0x38),
            run: Color::rgb(0x3F, 0x8F, 0x7A),
            playhead: Color::rgb(0xC5, 0x9A, 0x3E),
            ink: Color::rgb(0x18, 0x28, 0x2E),
        },
    ]
}

fn build_gallery_frame(width: u32, height: u32, scale: f32, time_sec: f32) -> FrameScene {
    let lw = width as f32 / scale;
    let lh = height as f32 / scale;
    let mut scene = Scene::with_scale(width, height, scale, Color::rgb(0xE8, 0xE5, 0xDE));
    let mut overlay = HighFreqOverlay::new();

    let pad = 18.0;
    let col_w = (lw - pad * 3.0) * 0.5;
    let row_h = (lh - pad * 3.0) * 0.5;
    let swatches = themes();

    for (idx, sw) in swatches.iter().enumerate() {
        let col = (idx % 2) as f32;
        let row = (idx / 2) as f32;
        let tile = Rect::new(
            pad + col * (col_w + pad),
            pad + row * (row_h + pad),
            col_w,
            row_h,
        );

        // Desk procedural shader (Day grain / Night moon / Meadow sun / Tide ocean waves)
        scene.push(Command::BackdropShader {
            rect: tile,
            radius: 16.0,
            variant: sw.variant,
            time_sec,
            primary: sw.desk_top,
            secondary: sw.desk_bot,
        });
        scene.push(Command::Outline {
            rect: tile,
            radius: 16.0,
            width: 1.0,
            color: sw.line,
        });

        scene.push(Command::PushRoundedClip {
            rect: tile,
            radius: 16.0,
        });

        // Main E2 Sheet panel inside each theme quadrant
        let sheet_r = Rect::new(
            tile.x + 20.0,
            tile.y + 20.0,
            tile.width - 40.0,
            tile.height - 40.0,
        );
        // E2 Sheet dual shadow
        scene.push(Command::Shadow {
            rect: sheet_r,
            radius: 12.0,
            blur: 2.0,
            spread: 0.0,
            offset: Point::new(0.0, 1.0),
            color: sw.shade2,
        });
        scene.push(Command::Shadow {
            rect: sheet_r,
            radius: 12.0,
            blur: 24.0,
            spread: -10.0,
            offset: Point::new(0.0, 8.0),
            color: sw.shade,
        });
        scene.push(Command::RoundedRect {
            rect: sheet_r,
            radii: [12.0; 4],
            fill: sw.sheet,
            border_width: 1.0,
            border_color: sw.line,
        });
        scene.push(Command::InnerShadow {
            rect: sheet_r,
            radius: 12.0,
            blur: 0.0,
            spread: 0.0,
            offset: Point::new(0.0, 1.0),
            color: sw.light,
        });

        // Top D31 Tinted Audio Clip + Waveform
        let clip_r = Rect::new(
            sheet_r.x + 16.0,
            sheet_r.y + 16.0,
            sheet_r.width - 32.0,
            82.0,
        );
        scene.push(Command::RoundedRect {
            rect: clip_r,
            radii: [8.0; 4],
            fill: sw.clip.with_alpha(0.18),
            border_width: 1.0,
            border_color: sw.clip.with_alpha(0.55),
        });
        let header_r = Rect::new(clip_r.x, clip_r.y, clip_r.width, 18.0);
        scene.push(Command::RoundedRect {
            rect: header_r,
            radii: [8.0, 8.0, 0.0, 0.0],
            fill: sw.clip.with_alpha(0.85),
            border_width: 0.0,
            border_color: Color::TRANSPARENT,
        });
        // Waveform peaks (64 bars)
        let wave_mid = clip_r.y + 50.0;
        let mut ribbon_pts = Vec::with_capacity(64);
        for i in 0..64 {
            let t = i as f32 / 63.0;
            let x = clip_r.x + 8.0 + t * (clip_r.width - 16.0);
            let env = ((t * 17.0).sin().abs() * 0.65 + (t * 43.0 + time_sec).cos().abs() * 0.35)
                * (1.0 - (t * 2.0 - 1.0).powi(4) * 0.45);
            let amp = (env * 24.0).max(2.0);
            ribbon_pts.push(RibbonPoint {
                at: Point::new(x, wave_mid),
                width: amp * 2.0,
            });
        }
        scene.push(Command::Ribbon {
            points: ribbon_pts,
            color: sw.clip.with_alpha(0.70),
        });

        // Bottom-left I1 Well containing Ladder 24 EQ response curve + 4 rotary knobs
        let eq_r = Rect::new(
            sheet_r.x + 16.0,
            clip_r.bottom() + 14.0,
            (sheet_r.width - 48.0) * 0.56,
            sheet_r.bottom() - clip_r.bottom() - 30.0,
        );
        scene.push(Command::RoundedRect {
            rect: eq_r,
            radii: [10.0; 4],
            fill: sw.well,
            border_width: 1.0,
            border_color: sw.line,
        });
        scene.push(Command::InnerShadow {
            rect: eq_r,
            radius: 10.0,
            blur: 3.0,
            spread: 0.0,
            offset: Point::new(0.0, 1.0),
            color: sw.shade,
        });

        // EQ Graph screen
        let graph_r = Rect::new(
            eq_r.x + 10.0,
            eq_r.y + 10.0,
            eq_r.width - 20.0,
            eq_r.height * 0.52,
        );
        scene.push(Command::PushRoundedClip {
            rect: graph_r,
            radius: 6.0,
        });
        let mut eq_curve = PathData::new();
        let gx = graph_r.x;
        let gy = graph_r.y;
        let gw = graph_r.width;
        let gh = graph_r.height;
        eq_curve.move_to(Point::new(gx, gy + gh * 0.36));
        eq_curve.cubic_to(
            Point::new(gx + gw * 0.45, gy + gh * 0.36),
            Point::new(gx + gw * 0.58, gy + gh * 0.12),
            Point::new(gx + gw * 0.68, gy + gh * 0.34),
        );
        eq_curve.cubic_to(
            Point::new(gx + gw * 0.78, gy + gh * 0.55),
            Point::new(gx + gw * 0.88, gy + gh * 0.88),
            Point::new(gx + gw, gy + gh * 0.96),
        );
        scene.push(Command::Path {
            path: Arc::new(eq_curve),
            fill: None,
            stroke: Some(StrokeStyle {
                width: 2.2,
                cap: LineCapStyle::Round,
                join: LineJoinStyle::Round,
                dash: None,
                color: sw.clip,
            }),
        });
        scene.push(Command::Circle {
            center: Point::new(gx + gw * 0.62, gy + gh * 0.23),
            radius: 4.5,
            color: sw.select,
        });
        scene.push(Command::PopClip);

        // 4 tactile rotary DAW knobs (E1 Raised cap + sweep arc + indicator)
        let knob_y = graph_r.bottom() + (eq_r.bottom() - graph_r.bottom()) * 0.5;
        let knob_step = eq_r.width / 4.0;
        let values = [0.68_f32, 0.32, 0.55, 0.85];
        for (k, &val) in values.iter().enumerate() {
            let cx = eq_r.x + knob_step * (k as f32 + 0.5);
            let center = Point::new(cx, knob_y);
            let kr = 14.0_f32;
            let track_start = 2.356_f32; // 135 deg
            let track_sweep = 4.712_f32; // 270 deg
            scene.push(Command::Arc {
                center,
                radius: kr + 4.5,
                start: track_start,
                sweep: track_sweep,
                width: 2.5,
                color: sw.line,
            });
            scene.push(Command::Arc {
                center,
                radius: kr + 4.5,
                start: track_start,
                sweep: track_sweep * val,
                width: 2.5,
                color: sw.select,
            });
            scene.push(Command::Shadow {
                rect: Rect::new(cx - kr, knob_y - kr, kr * 2.0, kr * 2.0),
                radius: kr,
                blur: 4.0,
                spread: 0.0,
                offset: Point::new(0.0, 2.0),
                color: sw.shade,
            });
            scene.push(Command::Circle {
                center,
                radius: kr,
                color: sw.raised,
            });
            let ang = track_start + track_sweep * val;
            scene.push(Command::Line {
                from: Point::new(cx + ang.cos() * 4.0, knob_y + ang.sin() * 4.0),
                to: Point::new(cx + ang.cos() * (kr - 3.0), knob_y + ang.sin() * (kr - 3.0)),
                width: 2.0,
                color: sw.ink,
            });
        }

        // Bottom-right E4 Float Glass Peek Card with real Dual Kawase Backdrop Blur!
        let peek_r = Rect::new(
            eq_r.right() + 16.0,
            clip_r.bottom() + 14.0,
            sheet_r.right() - eq_r.right() - 32.0,
            eq_r.height,
        );
        // Colorful background bars behind glass to make Dual Kawase blur visibly obvious
        for stripe in 0..5 {
            let sy = peek_r.y + 10.0 + stripe as f32 * 22.0;
            scene.push(Command::Rect {
                rect: Rect::new(peek_r.x + 8.0, sy, peek_r.width - 16.0, 12.0),
                radius: 4.0,
                color: if stripe % 2 == 0 {
                    sw.accent
                } else {
                    sw.select
                },
            });
        }
        scene.push(Command::Shadow {
            rect: peek_r,
            radius: 12.0,
            blur: 28.0,
            spread: -6.0,
            offset: Point::new(0.0, 12.0),
            color: sw.shade,
        });
        scene.push(Command::PushRoundedClip {
            rect: peek_r,
            radius: 12.0,
        });
        scene.push(Command::PushLayer {
            bounds: peek_r,
            opacity: 1.0,
            backdrop: Some(Backdrop::Blur { radius: 12.0 }),
        });
        scene.push(Command::RoundedRect {
            rect: peek_r,
            radii: [12.0; 4],
            fill: sw.raised.with_alpha(0.72),
            border_width: 1.0,
            border_color: sw.line,
        });
        scene.push(Command::InnerShadow {
            rect: peek_r,
            radius: 12.0,
            blur: 0.0,
            spread: 0.0,
            offset: Point::new(0.0, 1.0),
            color: sw.light,
        });
        // Primary Clay CTA pill inside glass Peek
        let cta = Rect::new(peek_r.x + 16.0, peek_r.bottom() - 42.0, 116.0, 28.0);
        scene.push(Command::Shadow {
            rect: cta,
            radius: 7.0,
            blur: 5.0,
            spread: -1.0,
            offset: Point::new(0.0, 2.0),
            color: sw.shade,
        });
        scene.push(Command::Rect {
            rect: cta,
            radius: 7.0,
            color: sw.accent,
        });
        scene.push(Command::PopLayer);
        scene.push(Command::PopClip);

        // Decoupled high-frequency overlay: moving playhead + stereo peak meters
        let play_x = clip_r.x + ((time_sec * 60.0) % clip_r.width.max(1.0));
        overlay.push_playhead(Rect::new(play_x, clip_r.y, 1.5, clip_r.height));
        let meter_h =
            (peek_r.height - 32.0) * (0.45 + 0.45 * (time_sec * 3.1 + idx as f32).sin().abs());
        overlay.push_meter_bar(
            Rect::new(
                peek_r.right() - 18.0,
                peek_r.bottom() - 16.0 - meter_h,
                5.0,
                meter_h,
            ),
            sw.run,
        );

        scene.push(Command::PopClip);
        let _ = sw.playhead;
    }

    let mut frame = FrameScene::new(scene);
    frame.overlay = overlay;
    frame
}

fn percentile(sorted: &[u64], pct: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let idx = ((sorted.len() - 1) as f64 * pct).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn bench_resolution(
    renderer: &mut GpuRenderer,
    label: &str,
    width: u32,
    height: u32,
    scale: f32,
    frames: usize,
    csv_rows: &mut Vec<String>,
) {
    // Warmup
    let warm = build_gallery_frame(width, height, scale, 0.0);
    let _ = renderer.render_headless_no_readback(&warm, 1, Color::rgb(0xA0, 0x7A, 0x2A));

    let mut animated_us = Vec::with_capacity(frames);
    let mut overlay_only_us = Vec::with_capacity(frames);

    for i in 0..frames {
        let frame = build_gallery_frame(width, height, scale, i as f32 * 0.016);
        let t = renderer
            .render_headless_no_readback(&frame, 1, Color::rgb(0xA0, 0x7A, 0x2A))
            .expect("animated gpu frame");
        animated_us.push(t.total_us);
        csv_rows.push(format!(
            "{label},animated,{i},{},{},{},{},{},{},{},{}",
            t.encode_us,
            t.submit_us,
            t.total_us,
            t.draw_calls,
            t.sdf_instances,
            t.atlas_instances,
            t.path_vertices,
            t.blur_passes,
        ));
    }

    // Static scene + moving playhead/meter overlay (tests zero-rebuild static GPU cache)
    let base_frame = build_gallery_frame(width, height, scale, 0.5);
    let _ = renderer.render_headless_no_readback(&base_frame, 1, Color::rgb(0xA0, 0x7A, 0x2A));
    for i in 0..frames {
        let mut f = base_frame.clone();
        f.overlay.clear();
        f.overlay
            .push_playhead(Rect::new(40.0 + (i as f32 * 7.0) % 600.0, 40.0, 2.0, 400.0));
        let t = renderer
            .render_headless_no_readback(&f, 1, Color::rgb(0xA0, 0x7A, 0x2A))
            .expect("overlay-only gpu frame");
        assert!(
            t.static_cache_hit,
            "static cache should hit on overlay-only update"
        );
        overlay_only_us.push(t.total_us);
        csv_rows.push(format!(
            "{label},overlay_only,{i},{},{},{},{},{},{},{},{}",
            t.encode_us,
            t.submit_us,
            t.total_us,
            t.draw_calls,
            t.sdf_instances,
            t.atlas_instances,
            t.path_vertices,
            t.blur_passes,
        ));
    }

    animated_us.sort_unstable();
    overlay_only_us.sort_unstable();
    println!(
        "[{label} {width}x{height} @{scale}x] animated(full+blur+ocean): p50={:.2}ms p95={:.2}ms p99={:.2}ms | overlay-only(cached static): p50={:.2}ms p99={:.2}ms",
        percentile(&animated_us, 0.50) as f64 / 1000.0,
        percentile(&animated_us, 0.95) as f64 / 1000.0,
        percentile(&animated_us, 0.99) as f64 / 1000.0,
        percentile(&overlay_only_us, 0.50) as f64 / 1000.0,
        percentile(&overlay_only_us, 0.99) as f64 / 1000.0,
    );
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let mut out_png: Option<PathBuf> = None;
    let mut out_csv: Option<PathBuf> = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--out" if i + 1 < args.len() => {
                out_png = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--csv" if i + 1 < args.len() => {
                out_csv = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            _ => i += 1,
        }
    }

    let ctx = Arc::new(
        GpuContext::new(WgpuPowerPreference::HighPerformance)
            .expect("failed to initialize wgpu GPU context"),
    );
    println!(
        "GPU Adapter: {} ({})",
        ctx.adapter_name(),
        ctx.backend_name()
    );
    let mut renderer = GpuRenderer::new(ctx);

    let mut csv_rows = vec![
        "profile,mode,frame,encode_us,submit_us,total_us,draw_calls,sdf_instances,atlas_instances,path_vertices,blur_passes".to_owned(),
    ];
    bench_resolution(&mut renderer, "1080p", 1920, 1080, 1.0, 60, &mut csv_rows);
    bench_resolution(&mut renderer, "4k", 3840, 2160, 2.0, 60, &mut csv_rows);

    if let Some(png_path) = out_png {
        let frame = build_gallery_frame(1920, 1080, 1.0, 1.4);
        let (img, timings) = renderer
            .render_headless(&frame, 1, Color::rgb(0xA0, 0x7A, 0x2A))
            .expect("render gallery PNG");
        let bytes = img.encode_png().expect("encode gallery PNG");
        if let Some(parent) = png_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        fs::write(&png_path, bytes).expect("write gallery PNG");
        println!(
            "Wrote GPU gallery PNG: {} ({}x{}, draw_calls={}, sdf={}, blur_passes={}, total={:.2}ms)",
            png_path.display(),
            img.width(),
            img.height(),
            timings.draw_calls,
            timings.sdf_instances,
            timings.blur_passes,
            timings.total_us as f64 / 1000.0,
        );
    }
    if let Some(csv_path) = out_csv {
        if let Some(parent) = csv_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        fs::write(&csv_path, csv_rows.join("\n")).expect("write CSV");
        println!("Wrote GPU timings CSV: {}", csv_path.display());
    }
}
