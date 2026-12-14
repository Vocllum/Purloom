#![cfg(feature = "wgpu")]

use std::sync::Arc;

use purloom_gfx::{
    hash_commands, rasterize, Backdrop, Bitmap, Color, Command, FrameScene, GpuContext,
    GpuRenderer, HighFreqOverlay, LayerId, Mask, OverlayScene, PathData, Point, Rect,
    RetainedLayer, Scene, StrokeStyle, WgpuPowerPreference,
};

fn try_context() -> Option<Arc<GpuContext>> {
    GpuContext::new(WgpuPowerPreference::HighPerformance)
        .or_else(|_| GpuContext::new(WgpuPowerPreference::LowPower))
        .ok()
        .map(Arc::new)
}

#[test]
fn gpu_renders_sdf_shadows_rounded_clips_atlas_paths_and_blur() {
    let Some(ctx) = try_context() else {
        eprintln!("skipping gpu test: no wgpu adapter available in environment");
        return;
    };
    let mut renderer = GpuRenderer::new(ctx);

    let mut scene = Scene::with_scale(320, 200, 1.0, Color::rgb(0xE8, 0xE5, 0xDE));
    // Procedural backdrop (Tide ocean)
    scene.push(Command::BackdropShader {
        rect: Rect::new(0.0, 0.0, 320.0, 200.0),
        radius: 0.0,
        variant: 3,
        time_sec: 1.25,
        primary: Color::rgb(0xE6, 0xF1, 0xF2),
        secondary: Color::rgb(0xCE, 0xE2, 0xE6),
    });
    // E2 Sheet outer shadow + surface + 1px inner sheen
    let card = Rect::new(24.0, 20.0, 272.0, 160.0);
    scene.push(Command::Shadow {
        rect: card,
        radius: 12.0,
        blur: 16.0,
        spread: -4.0,
        offset: Point::new(0.0, 6.0),
        color: Color::rgba(0x1F, 0x43, 0x50, 0x38),
    });
    scene.push(Command::RoundedRect {
        rect: card,
        radii: [12.0, 12.0, 12.0, 12.0],
        fill: Color::rgb(0xF9, 0xF7, 0xF2),
        border_width: 1.0,
        border_color: Color::rgb(0xDE, 0xDA, 0xD2),
    });
    scene.push(Command::InnerShadow {
        rect: card,
        radius: 12.0,
        blur: 0.0,
        spread: 0.0,
        offset: Point::new(0.0, 1.0),
        color: Color::rgba(0xFF, 0xFF, 0xFF, 0xF2),
    });

    // Rounded clip containing an EQ curve, knob arc, and R8 coverage glyph mask
    scene.push(Command::PushRoundedClip {
        rect: card,
        radius: 12.0,
    });
    let mut eq = PathData::new();
    eq.move_to(Point::new(40.0, 130.0));
    eq.cubic_to(
        Point::new(100.0, 130.0),
        Point::new(150.0, 50.0),
        Point::new(220.0, 150.0),
    );
    scene.push(Command::Path {
        path: Arc::new(eq),
        fill: None,
        stroke: Some(StrokeStyle::new(2.0, Color::rgb(0xA4, 0x4D, 0x37))),
    });
    scene.push(Command::Arc {
        center: Point::new(250.0, 72.0),
        radius: 18.0,
        start: 2.35,
        sweep: 3.6,
        width: 3.0,
        color: Color::rgb(0x2C, 0x6A, 0x82),
    });
    let glyph = Arc::new(Mask::new(12, 12, vec![220u8; 144]).expect("valid mask"));
    scene.push(Command::Mask {
        x: 42,
        y: 36,
        mask: glyph,
        color: Color::rgb(0x1D, 0x20, 0x26),
    });
    let bmp =
        Arc::new(Bitmap::new(4, 4, [0x40, 0x80, 0xC0, 0xFF].repeat(16)).expect("valid bitmap"));
    scene.push(Command::Image {
        rect: Rect::new(70.0, 36.0, 16.0, 16.0),
        image: bmp,
        filter: purloom_gfx::ImageFilter::Bilinear,
    });

    // Dual Kawase Backdrop Blur glass chip inside card
    let glass = Rect::new(110.0, 68.0, 110.0, 64.0);
    scene.push(Command::PushRoundedClip {
        rect: glass,
        radius: 10.0,
    });
    scene.push(Command::PushLayer {
        bounds: glass,
        opacity: 1.0,
        backdrop: Some(Backdrop::Blur { radius: 10.0 }),
    });
    scene.push(Command::Rect {
        rect: glass,
        radius: 10.0,
        color: Color::rgba(0xFC, 0xFB, 0xF8, 0xB8),
    });
    scene.push(Command::PopLayer);
    scene.push(Command::PopClip);
    scene.push(Command::PopClip);

    let mut frame = FrameScene::new(scene);
    let mut overlay = HighFreqOverlay::new();
    overlay.push_playhead(Rect::new(160.0, 20.0, 2.0, 160.0));
    overlay.push_meter_bar(
        Rect::new(280.0, 60.0, 6.0, 80.0),
        Color::rgb(0x55, 0x7A, 0x3A),
    );
    frame.overlay = overlay;

    let (img1, t1) = renderer
        .render_headless(&frame, 1, Color::rgb(0xA0, 0x7A, 0x2A))
        .expect("gpu headless render 1");
    assert_eq!((img1.width(), img1.height()), (320, 200));
    assert!(!t1.static_cache_hit);
    assert!(t1.blur_passes >= 3);
    assert!(t1.sdf_instances >= 5);
    assert!(t1.atlas_instances >= 2);
    assert!(t1.path_vertices >= 6);

    // Check glyph pixel is dark ink and playhead pixel is gold
    let glyph_px = img1.pixel(48, 42).expect("glyph pixel");
    assert!(glyph_px[0] < 90 && glyph_px[1] < 90 && glyph_px[2] < 100);
    let playhead_px = img1.pixel(161, 30).expect("playhead pixel");
    assert!(playhead_px[0] > 120 && playhead_px[2] < 80);

    // Second frame with identical static scene & moved playhead MUST hit static GPU cache!
    frame.overlay.clear();
    frame
        .overlay
        .push_playhead(Rect::new(200.0, 20.0, 2.0, 160.0));
    let (img2, t2) = renderer
        .render_headless(&frame, 1, Color::rgb(0xA0, 0x7A, 0x2A))
        .expect("gpu headless render 2");
    assert!(
        t2.static_cache_hit,
        "static scene should stay cached on GPU"
    );
    assert_eq!(
        t2.atlas_uploads, 0,
        "atlas should not re-upload cached masks"
    );
    let moved_px = img2.pixel(201, 30).expect("moved playhead pixel");
    assert!(moved_px[0] > 120 && moved_px[2] < 80);
}

#[test]
fn atlas_and_dedicated_images_keep_nearest_and_bilinear_in_one_frame() {
    use purloom_gfx::ImageFilter;
    let Some(ctx) = try_context() else {
        eprintln!("skipping mixed texture filters: no wgpu adapter available");
        return;
    };
    eprintln!(
        "RGBA filter test: {} ({})",
        ctx.backend_name(),
        ctx.adapter_name()
    );
    let mut renderer = GpuRenderer::new(ctx);
    let mut scene = Scene::with_scale(32, 16, 1.0, Color::rgb(0, 0, 0));
    for (y, height) in [(0.0, 2), (8.0, 1026)] {
        let row = [255, 0, 0, 255, 0, 0, 255, 255];
        let image = Arc::new(Bitmap::new(2, height, row.repeat(height as usize)).unwrap());
        for (x, filter) in [(0.0, ImageFilter::Nearest), (16.0, ImageFilter::Bilinear)] {
            scene.push(Command::Image {
                rect: Rect::new(x, y, 16.0, 8.0),
                image: Arc::clone(&image),
                filter,
            });
        }
    }

    let (image, timings) = renderer
        .render_headless(&FrameScene::new(scene), 1, Color::rgb(0, 0, 0))
        .expect("one frame with both RGBA sampling modes");
    assert_eq!(timings.atlas_uploads, 2);
    for y in [4, 12] {
        assert_eq!(image.pixel(7, y), Some([255, 0, 0, 255]));
        assert_eq!(image.pixel(8, y), Some([0, 0, 255, 255]));
        let left = image.pixel(23, y).unwrap();
        let right = image.pixel(24, y).unwrap();
        assert!(left[0] > left[2] && left[2] > 90, "left {y}: {left:?}");
        assert!(right[2] > right[0] && right[0] > 90, "right {y}: {right:?}");
    }
}

#[test]
fn mask_id_is_monotonic_and_preserves_content_equality() {
    let bytes = vec![180u8; 64];
    let m1 = Mask::new(8, 8, bytes.clone()).expect("valid mask 1");
    let m2 = Mask::new(8, 8, bytes.clone()).expect("valid mask 2");
    let mut diff_bytes = bytes;
    diff_bytes[17] = 42;
    let m3 = Mask::new(8, 8, diff_bytes).expect("valid mask 3");

    assert!(m1.id() > 0);
    assert!(m2.id() > m1.id(), "Mask::id must be strictly monotonic");
    assert!(m3.id() > m2.id());
    assert_eq!(m1, m2, "Mask PartialEq must compare content, ignoring id");
    assert_ne!(m1, m3);

    let c1 = Command::Mask {
        x: 10,
        y: 12,
        mask: Arc::new(m1.clone()),
        color: Color::rgb(10, 20, 30),
    };
    let c2 = Command::Mask {
        x: 10,
        y: 12,
        mask: Arc::new(m2),
        color: Color::rgb(10, 20, 30),
    };
    assert_eq!(c1, c2);
    assert_eq!(hash_commands(&[c1]), hash_commands(&[c2]));

    let Some(ctx) = try_context() else {
        eprintln!("skipping gpu mask atlas test: no wgpu adapter available");
        return;
    };
    let mut renderer = GpuRenderer::new(ctx);
    let shared_mask = Arc::new(m1);

    let mut s1 = Scene::with_scale(64, 64, 1.0, Color::rgb(0xF9, 0xF7, 0xF2));
    s1.push(Command::Mask {
        x: 8,
        y: 8,
        mask: Arc::clone(&shared_mask),
        color: Color::rgb(0x1D, 0x20, 0x26),
    });
    let (_, t1) = renderer
        .render_headless(&FrameScene::new(s1), 1, Color::rgb(0xA0, 0x7A, 0x2A))
        .expect("render 1");
    assert!(!t1.static_cache_hit);
    assert_eq!(t1.atlas_uploads, 1);

    // Same static scene -> cache hit, 0 uploads
    let mut s2 = Scene::with_scale(64, 64, 1.0, Color::rgb(0xF9, 0xF7, 0xF2));
    s2.push(Command::Mask {
        x: 8,
        y: 8,
        mask: Arc::clone(&shared_mask),
        color: Color::rgb(0x1D, 0x20, 0x26),
    });
    let (_, t2) = renderer
        .render_headless(&FrameScene::new(s2), 1, Color::rgb(0xA0, 0x7A, 0x2A))
        .expect("render 2");
    assert!(t2.static_cache_hit);
    assert_eq!(t2.atlas_uploads, 0);

    // Static miss (moved mask) reusing the same MaskId -> still 0 atlas uploads!
    let mut s3 = Scene::with_scale(64, 64, 1.0, Color::rgb(0xF9, 0xF7, 0xF2));
    s3.push(Command::Mask {
        x: 24,
        y: 20,
        mask: shared_mask,
        color: Color::rgb(0x1D, 0x20, 0x26),
    });
    let (img3, t3) = renderer
        .render_headless(&FrameScene::new(s3), 1, Color::rgb(0xA0, 0x7A, 0x2A))
        .expect("render 3");
    assert!(!t3.static_cache_hit);
    assert_eq!(
        t3.atlas_uploads, 0,
        "reused MaskId should hit GPU atlas without re-uploading"
    );
    let px = img3.pixel(26, 22).expect("moved mask pixel");
    assert!(px[0] < 120 && px[1] < 120);
}

#[test]
fn backdrop_time_sec_decouples_tide_animation_and_overlay_fast_path() {
    let Some(ctx) = try_context() else {
        eprintln!("skipping gpu backdrop test: no wgpu adapter available");
        return;
    };
    let mut renderer = GpuRenderer::new(ctx);

    let mut scene = Scene::with_scale(240, 160, 1.0, Color::rgb(0xD6, 0xE7, 0xEB));
    scene.push(Command::BackdropShader {
        rect: Rect::new(0.0, 0.0, 240.0, 160.0),
        radius: 0.0,
        variant: 3,
        time_sec: 0.0,
        primary: Color::rgb(0xD6, 0xE7, 0xEB),
        secondary: Color::rgb(0xE1, 0xEC, 0xEC),
    });
    let float_r = Rect::new(120.0, 40.0, 96.0, 80.0);
    scene.push(Command::PushRoundedClip {
        rect: float_r,
        radius: 12.0,
    });
    scene.push(Command::PushLayer {
        bounds: float_r,
        opacity: 1.0,
        backdrop: Some(Backdrop::Blur { radius: 18.0 }),
    });
    scene.push(Command::Rect {
        rect: float_r,
        radius: 12.0,
        color: Color::rgba(0xF4, 0xF8, 0xF7, 0xD8),
    });
    scene.push(Command::PopLayer);
    scene.push(Command::PopClip);

    let glyph = Arc::new(Mask::new(8, 8, vec![220u8; 64]).expect("mask"));
    scene.push(Command::Mask {
        x: 132,
        y: 52,
        mask: glyph,
        color: Color::rgb(0x18, 0x28, 0x2E),
    });

    let mut frame = FrameScene::new(scene);
    frame.backdrop_time_sec = Some(0.5);
    frame
        .overlay
        .push_playhead(Rect::new(20.0, 0.0, 2.0, 160.0));

    let (img1, t1) = renderer
        .render_headless(&frame, 1, Color::rgb(0xC5, 0x9A, 0x3E))
        .expect("tide frame 1");
    assert!(!t1.static_cache_hit);
    assert!(t1.blur_passes >= 3);

    // Advance backdrop_time_sec & move playhead: MUST keep static_cache_hit == true & atlas_uploads == 0!
    frame.backdrop_time_sec = Some(4.5);
    frame.overlay.clear();
    frame
        .overlay
        .push_playhead(Rect::new(60.0, 0.0, 2.0, 160.0));
    let (img2, t2) = renderer
        .render_headless(&frame, 1, Color::rgb(0xC5, 0x9A, 0x3E))
        .expect("tide frame 2");
    assert!(
        t2.static_cache_hit,
        "advancing backdrop_time_sec must NOT invalidate static_pass"
    );
    assert_eq!(t2.atlas_uploads, 0);
    assert!(
        t2.blur_passes >= 3,
        "animated Tide backdrop must refresh BackdropBlur under floats"
    );

    let mut ocean_diffs = 0u32;
    for y in 10..150 {
        for x in 70..115 {
            if img1.pixel(x, y) != img2.pixel(x, y) {
                ocean_diffs += 1;
            }
        }
    }
    assert!(
        ocean_diffs > 200,
        "Tide ocean pixels should animate across backdrop_time_sec (got {ocean_diffs} diffs)"
    );

    // Exercise decoupled overlay + backdrop headless fast path
    let mut ov3 = OverlayScene::new();
    ov3.push_playhead(
        Rect::new(90.0, 0.0, 2.0, 160.0),
        Color::rgb(0xC5, 0x9A, 0x3E),
    );
    let (img3, t3) = renderer
        .render_overlay_and_backdrop_headless(&ov3, 1.0, Some(8.25))
        .expect("overlay+backdrop fast path 3");
    assert!(t3.static_cache_hit);
    assert_eq!(t3.atlas_uploads, 0);
    assert!(t3.blur_passes >= 3);

    let mut ov3_ocean_diffs = 0u32;
    for y in 10..150 {
        for x in 70..115 {
            if img2.pixel(x, y) != img3.pixel(x, y) {
                ov3_ocean_diffs += 1;
            }
        }
    }
    assert!(ov3_ocean_diffs > 200);
    let p90 = img3.pixel(91, 20).expect("playhead x=91");
    assert!(p90[0] > 160 && p90[2] < 90);

    // Same backdrop_time_sec, new overlay: 0 blur_passes (zero scene_tex redraw)!
    let mut ov4 = OverlayScene::new();
    ov4.push_playhead(
        Rect::new(105.0, 0.0, 2.0, 160.0),
        Color::rgb(0xC5, 0x9A, 0x3E),
    );
    let (img4, t4) = renderer
        .render_overlay_and_backdrop_headless(&ov4, 1.0, Some(8.25))
        .expect("overlay-only fast path 4");
    assert!(t4.static_cache_hit);
    assert_eq!(
        t4.blur_passes, 0,
        "unchanged backdrop_time_sec must skip scene_tex redraw"
    );
    let p105 = img4.pixel(106, 20).expect("playhead x=106");
    assert!(p105[0] > 160 && p105[2] < 90);
}

#[test]
fn retained_layers_isolation_and_clipped_blur() {
    let Some(ctx) = try_context() else {
        eprintln!("skipping gpu retained layer test: no wgpu adapter available");
        return;
    };
    let mut renderer = GpuRenderer::new(ctx);

    let mut base = Scene::with_scale(280, 160, 1.0, Color::rgb(20, 24, 30));
    // High-contrast vertical stripes across the entire viewport
    for stripe in (0..280).step_by(8) {
        base.push(Command::Rect {
            rect: Rect::new(stripe as f32, 0.0, 4.0, 160.0),
            radius: 0.0,
            color: Color::rgb(230, 230, 230),
        });
    }
    // Intentionally unbalanced PushClip + PushLayer in `base` — must NOT leak into RetainedLayers!
    base.push(Command::PushClip(Rect::new(0.0, 0.0, 10.0, 10.0)));
    base.push(Command::PushLayer {
        bounds: Rect::new(0.0, 0.0, 280.0, 160.0),
        opacity: 0.25,
        backdrop: None,
    });

    // Layer 0: BackdropBlur claiming full-screen bounds, clipped by layer.bounds, plus unbalanced clip leak
    let layer0_bounds = Rect::new(40.0, 40.0, 100.0, 80.0);
    let layer0 = RetainedLayer::from_commands(
        LayerId::new(1),
        layer0_bounds,
        vec![
            Command::PushLayer {
                bounds: Rect::new(0.0, 0.0, 280.0, 160.0),
                opacity: 1.0,
                backdrop: Some(Backdrop::Blur { radius: 14.0 }),
            },
            Command::PopLayer,
            Command::PushClip(Rect::new(0.0, 0.0, 8.0, 8.0)),
            Command::PushLayer {
                bounds: layer0_bounds,
                opacity: 0.1,
                backdrop: None,
            },
        ],
    );

    // Layer 1: Bright opaque green block outside Layer 0 — must NOT be affected by base/layer0 leaks!
    let layer1_bounds = Rect::new(176.0, 40.0, 64.0, 64.0);
    let layer1 = RetainedLayer::from_commands(
        LayerId::new(2),
        layer1_bounds,
        vec![Command::Rect {
            rect: layer1_bounds,
            radius: 0.0,
            color: Color::rgb(20, 220, 40),
        }],
    );

    let mut frame = FrameScene::new(base);
    frame.push_layer(layer0);
    frame.push_layer(layer1);

    let (img, t1) = renderer
        .render_headless(&frame, 1, Color::rgb(0xA0, 0x7A, 0x2A))
        .expect("retained layers render");
    assert!(t1.blur_passes >= 3);

    // Outside layer0_bounds (x=20..24, y=20): stripes must stay crisp (not blurred!)
    let crisp_white = img.pixel(17, 20).expect("crisp white stripe");
    let crisp_dark = img.pixel(21, 20).expect("crisp dark stripe");
    assert!(
        crisp_white[0] > 215,
        "outside layer0 must stay unblurred white"
    );
    assert!(
        crisp_dark[0] < 40,
        "outside layer0 must stay unblurred dark"
    );

    // Inside layer0_bounds (x=90, y=80): blurred stripes should be mid-grey (~125)
    let blurred = img.pixel(90, 80).expect("blurred interior");
    assert!(
        blurred[0] > 70 && blurred[0] < 190,
        "inside layer0 should be blurred, got {:?}",
        blurred
    );

    // Layer 1 must render full bright green (no clip/opacity leak from base or layer 0)
    let l1_px = img.pixel(208, 72).expect("layer1 green pixel");
    assert!(
        l1_px[0] < 40 && l1_px[1] > 200 && l1_px[2] < 60,
        "layer1 leaked clip/opacity: {:?}",
        l1_px
    );
}

#[test]
fn brushed_metal_gpu_vs_cpu_parity_per_corner_and_hash() {
    let rect = Rect::new(20.0, 16.0, 140.0, 64.0);
    let cmd = Command::BrushedMetal {
        rect,
        radius: [16.0, 4.0, 12.0, 0.0],
        base: Color::rgb(0xD2, 0xD6, 0xDC),
        tint: Color::rgb(0x3B, 0x7E, 0xA1),
        chamfer_light: Color::rgba(0xFF, 0xFF, 0xFF, 0x99),
        chamfer_shade: Color::rgba(0x00, 0x00, 0x00, 0x55),
        grain_strength: 0.65,
    };
    assert_eq!(cmd.bounds(1.0), Some(rect));
    let empty_cmd = Command::BrushedMetal {
        rect: Rect::ZERO,
        radius: [0.0; 4],
        base: Color::rgb(0xD2, 0xD6, 0xDC),
        tint: Color::rgb(0x3B, 0x7E, 0xA1),
        chamfer_light: Color::TRANSPARENT,
        chamfer_shade: Color::TRANSPARENT,
        grain_strength: 0.5,
    };
    assert_eq!(empty_cmd.bounds(1.0), None);

    let h_base = hash_commands(&[cmd.clone()]);
    let h_grain = hash_commands(&[Command::BrushedMetal {
        rect,
        radius: [16.0, 4.0, 12.0, 0.0],
        base: Color::rgb(0xD2, 0xD6, 0xDC),
        tint: Color::rgb(0x3B, 0x7E, 0xA1),
        chamfer_light: Color::rgba(0xFF, 0xFF, 0xFF, 0x99),
        chamfer_shade: Color::rgba(0x00, 0x00, 0x00, 0x55),
        grain_strength: 1.25,
    }]);
    let h_chamfer = hash_commands(&[Command::BrushedMetal {
        rect,
        radius: [16.0, 4.0, 12.0, 0.0],
        base: Color::rgb(0xD2, 0xD6, 0xDC),
        tint: Color::rgb(0x3B, 0x7E, 0xA1),
        chamfer_light: Color::rgba(0xFF, 0xFF, 0xFF, 0xCC),
        chamfer_shade: Color::rgba(0x00, 0x00, 0x00, 0x55),
        grain_strength: 0.65,
    }]);
    assert_ne!(h_base, h_grain);
    assert_ne!(h_base, h_chamfer);

    let bg = Color::rgb(0x18, 0x1C, 0x22);
    let mut scene = Scene::with_scale(180, 96, 1.0, bg);
    scene.push(cmd);

    let cpu_img = rasterize(&scene).expect("cpu rasterize brushed metal");

    let Some(ctx) = try_context() else {
        eprintln!("skipping gpu brushed metal test: no wgpu adapter available");
        return;
    };
    let mut renderer = GpuRenderer::new(ctx);
    let (gpu_img, _) = renderer
        .render_headless(&FrameScene::new(scene), 1, Color::rgb(0xA0, 0x7A, 0x2A))
        .expect("gpu render brushed metal");

    // Per-corner radii check: top-left (r=16) corner pixel (21,17) must be background;
    // bottom-left (r=0) corner pixel (21,78) must be metal!
    let tl_gpu = gpu_img.pixel(21, 17).expect("tl corner gpu");
    let tl_cpu = cpu_img.pixel(21, 17).expect("tl corner cpu");
    assert_eq!(tl_gpu, [0x18, 0x1C, 0x22, 0xFF]);
    assert_eq!(tl_cpu, [0x18, 0x1C, 0x22, 0xFF]);

    let bl_gpu = gpu_img.pixel(21, 78).expect("bl corner gpu");
    let bl_cpu = cpu_img.pixel(21, 78).expect("bl corner cpu");
    assert!(bl_gpu[0] > 120 && bl_cpu[0] > 120);

    // Top 1px chamfer brighter than interior; bottom 1px chamfer darker than interior
    let top_px = gpu_img.pixel(90, 16).expect("top chamfer");
    let mid_px = gpu_img.pixel(90, 48).expect("interior metal");
    let bot_px = gpu_img.pixel(90, 79).expect("bottom chamfer");
    assert!(
        top_px[1] > mid_px[1] + 10,
        "top chamfer {:?} should be brighter than interior {:?}",
        top_px,
        mid_px
    );
    assert!(
        bot_px[1] + 10 < mid_px[1],
        "bottom chamfer {:?} should be darker than interior {:?}",
        bot_px,
        mid_px
    );

    // GPU vs CPU interior average parity
    let mut gpu_sum = [0u64; 3];
    let mut cpu_sum = [0u64; 3];
    let mut count = 0u64;
    for y in 24..72 {
        for x in 40..140 {
            let gp = gpu_img.pixel(x, y).expect("gpu px");
            let cp = cpu_img.pixel(x, y).expect("cpu px");
            for c in 0..3 {
                gpu_sum[c] += u64::from(gp[c]);
                cpu_sum[c] += u64::from(cp[c]);
            }
            count += 1;
        }
    }
    for c in 0..3 {
        let g_avg = gpu_sum[c] as i64 / count as i64;
        let c_avg = cpu_sum[c] as i64 / count as i64;
        assert!(
            (g_avg - c_avg).abs() <= 12,
            "channel {c} GPU avg {g_avg} vs CPU avg {c_avg} diverged"
        );
    }
}

#[test]
fn tide_backdrop_shader_non_clipping_and_wave_modulation() {
    let Some(ctx) = try_context() else {
        eprintln!("skipping gpu tide shader test: no wgpu adapter available");
        return;
    };
    let mut renderer = GpuRenderer::new(ctx);

    let mut imgs = Vec::new();
    for &t in &[0.0_f32, 3.5, 7.5, 11.5] {
        let mut scene = Scene::with_scale(256, 160, 1.0, Color::rgb(0xD6, 0xE7, 0xEB));
        scene.push(Command::BackdropShader {
            rect: Rect::new(0.0, 0.0, 256.0, 160.0),
            radius: 0.0,
            variant: 3,
            time_sec: t,
            primary: Color::rgb(0xD6, 0xE7, 0xEB),
            secondary: Color::rgb(0xE1, 0xEC, 0xEC),
        });
        let (img, _) = renderer
            .render_headless(&FrameScene::new(scene), 1, Color::rgb(0xC5, 0x9A, 0x3E))
            .expect("tide render");
        let mut max_rgb = 0u8;
        let mut min_lum = 255u8;
        let mut max_lum = 0u8;
        for y in 0..160 {
            for x in 0..256 {
                let p = img.pixel(x, y).expect("px");
                max_rgb = max_rgb.max(p[0]).max(p[1]).max(p[2]);
                let lum = ((u16::from(p[0]) + u16::from(p[1]) + u16::from(p[2])) / 3) as u8;
                min_lum = min_lum.min(lum);
                max_lum = max_lum.max(lum);
            }
        }
        assert!(
            max_rgb < 248,
            "Tide ocean clipped at t={t}: max_rgb={max_rgb} >= 248"
        );
        assert!(
            max_lum - min_lum >= 25,
            "Tide ocean appears too flat (expected rich depth + caustics) at t={t}: min={min_lum}, max={max_lum}"
        );
        assert!(
            min_lum <= 55,
            "Tide ocean abyss should be deep water at t={t}: min={min_lum}"
        );
        imgs.push(img);
    }

    let mut changed = 0u32;
    for y in 0..160 {
        for x in 0..256 {
            if imgs[0].pixel(x, y) != imgs[1].pixel(x, y) {
                changed += 1;
            }
        }
    }
    assert!(
        changed > 5000,
        "Tide waves should modulate smoothly across time"
    );
}

#[test]
fn inner_shadow_strips_and_shadow_early_out_pixel_equivalence() {
    let Some(ctx) = try_context() else {
        eprintln!("skipping gpu shadow equivalence test: no wgpu adapter available");
        return;
    };
    let mut renderer = GpuRenderer::new(ctx);

    // Analytic WGSL reference evaluator (unoptimized full-domain math, NO early-out, NO 4-strip split)
    fn sd_rounded_box(px: f32, py: f32, hx: f32, hy: f32, r: f32) -> f32 {
        let r = r.min(hx.min(hy));
        let qx = px.abs() - hx + r;
        let qy = py.abs() - hy + r;
        qx.max(qy).min(0.0) + (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() - r
    }
    fn erf_approx(x: f32) -> f32 {
        let s = if x > 0.0 {
            1.0
        } else if x < 0.0 {
            -1.0
        } else {
            0.0
        };
        let a = x.abs();
        let t = 1.0 + (0.278393 + (0.230389 + 0.078108 * (a * a)) * a) * a;
        let t2 = t * t;
        s - s / (t2 * t2)
    }
    fn shadow_x_integral(x: f32, y: f32, sigma: f32, corner: f32, hx: f32, hy: f32) -> f32 {
        let delta = (hy - corner - y.abs()).min(0.0);
        let curved = hx - corner + (corner * corner - delta * delta).max(0.0).sqrt();
        let inv = std::f32::consts::FRAC_1_SQRT_2 / sigma.max(0.001);
        let i0 = 0.5 + 0.5 * erf_approx((x + curved) * inv);
        let i1 = 0.5 + 0.5 * erf_approx((x - curved) * inv);
        i0 - i1
    }
    fn ref_shadow_alpha(px: f32, py: f32, hx: f32, hy: f32, r: f32, sigma: f32) -> f32 {
        if sigma < 0.35 {
            let d = sd_rounded_box(px, py, hx, hy, r);
            return (0.5 - d).clamp(0.0, 1.0);
        }
        let corner = r.min(hx.min(hy));
        let low = py - hy;
        let high = py + hy;
        let start = (-3.0 * sigma).clamp(low, high);
        let end = (3.0 * sigma).clamp(low, high);
        let step = (end - start) * 0.25;
        if step <= 1e-5 {
            return 0.0;
        }
        let mut y = start + step * 0.5;
        let mut value = 0.0;
        let inv_norm = 0.398_942_3 / sigma;
        for _ in 0..4 {
            let g = (-0.5 * (y * y) / (sigma * sigma)).exp() * inv_norm;
            value += shadow_x_integral(px, py - y, sigma, corner, hx, hy) * g * step;
            y += step;
        }
        value.clamp(0.0, 1.0)
    }

    let bg = Color::rgb(0x22, 0x28, 0x34);
    let scale = 1.5_f32;
    let w = 360u32;
    let h = 240u32;
    let mut scene = Scene::with_scale(w, h, scale, bg);

    // 1. Negative-spread E4 outer shadow (tests tightened margin + rounded_box_shadow_alpha early-out)
    let outer_rect = Rect::new(24.0, 16.0, 96.0, 88.0);
    let outer_r = 12.0;
    let outer_blur = 14.0;
    let outer_spread = -6.0;
    let outer_off = Point::new(0.0, 8.0);
    let outer_col = Color::rgba(0x03, 0x06, 0x0C, 0x90);
    scene.push(Command::Shadow {
        rect: outer_rect,
        radius: outer_r,
        blur: outer_blur,
        spread: outer_spread,
        offset: outer_off,
        color: outer_col,
    });

    // 2. Large E2 crisp InnerShadow top sheen (tests 4-strip decomposition at fractional scale=1.5)
    let crisp_rect = Rect::new(130.0, 16.0, 96.0, 56.0);
    let crisp_r = 10.0;
    let crisp_col = Color::rgba(0xFF, 0xFF, 0xFF, 0xE0);
    scene.push(Command::InnerShadow {
        rect: crisp_rect,
        radius: crisp_r,
        blur: 0.0,
        spread: 0.0,
        offset: Point::new(0.0, 1.0),
        color: crisp_col,
    });

    // 3. Large I1 blurred InnerShadow well (tests 4-strip decomposition + early-out)
    let well_rect = Rect::new(130.0, 84.0, 96.0, 62.0);
    let well_r = 8.0;
    let well_blur = 5.0;
    let well_spread = 1.0;
    let well_off = Point::new(0.0, 2.0);
    let well_col = Color::rgba(0x04, 0x08, 0x10, 0x96);
    scene.push(Command::InnerShadow {
        rect: well_rect,
        radius: well_r,
        blur: well_blur,
        spread: well_spread,
        offset: well_off,
        color: well_col,
    });

    let (gpu_img, _) = renderer
        .render_headless(&FrameScene::new(scene), 1, Color::rgb(0xA0, 0x7A, 0x2A))
        .expect("shadow equivalence render");

    let blend_over = |dst: &mut [f32; 3], col: Color, a: f32| {
        let sa = col.a * a;
        if sa <= 0.0005 {
            return;
        }
        dst[0] = col.r * sa + dst[0] * (1.0 - sa);
        dst[1] = col.g * sa + dst[1] * (1.0 - sa);
        dst[2] = col.b * sa + dst[2] * (1.0 - sa);
    };

    let mut max_diff = 0i32;
    for py in 0..h {
        for px in 0..w {
            let fx = px as f32 + 0.5;
            let fy = py as f32 + 0.5;
            let mut rgb = [bg.r, bg.g, bg.b];

            // Outer shadow ref
            {
                let hx = outer_rect.width * scale * 0.5;
                let hy = outer_rect.height * scale * 0.5;
                let cx = outer_rect.x * scale + hx;
                let cy = outer_rect.y * scale + hy;
                let shx = (hx + outer_spread * scale).max(0.5);
                let shy = (hy + outer_spread * scale).max(0.5);
                let sr = (outer_r * scale + outer_spread * scale).max(0.0);
                let sigma = outer_blur * scale * 0.5;
                let a = ref_shadow_alpha(
                    fx - cx - outer_off.x * scale,
                    fy - cy - outer_off.y * scale,
                    shx,
                    shy,
                    sr,
                    sigma,
                );
                blend_over(&mut rgb, outer_col, a);
            }
            // Crisp inner shadow ref
            {
                let hx = crisp_rect.width * scale * 0.5;
                let hy = crisp_rect.height * scale * 0.5;
                let cx = crisp_rect.x * scale + hx;
                let cy = crisp_rect.y * scale + hy;
                let d_outer = sd_rounded_box(fx - cx, fy - cy, hx, hy, crisp_r * scale);
                let inside = (0.5 - d_outer).clamp(0.0, 1.0);
                if inside > 0.001 {
                    let hole = ref_shadow_alpha(
                        fx - cx,
                        fy - cy - 1.0 * scale,
                        hx,
                        hy,
                        crisp_r * scale,
                        0.0,
                    );
                    let a = (1.0 - hole).clamp(0.0, 1.0) * inside;
                    blend_over(&mut rgb, crisp_col, a);
                }
            }
            // Blurred well inner shadow ref
            {
                let hx = well_rect.width * scale * 0.5;
                let hy = well_rect.height * scale * 0.5;
                let cx = well_rect.x * scale + hx;
                let cy = well_rect.y * scale + hy;
                let d_outer = sd_rounded_box(fx - cx, fy - cy, hx, hy, well_r * scale);
                let inside = (0.5 - d_outer).clamp(0.0, 1.0);
                if inside > 0.001 {
                    let ihx = (hx - well_spread * scale).max(0.5);
                    let ihy = (hy - well_spread * scale).max(0.5);
                    let ir = (well_r * scale - well_spread * scale).max(0.0);
                    let hole = ref_shadow_alpha(
                        fx - cx - well_off.x * scale,
                        fy - cy - well_off.y * scale,
                        ihx,
                        ihy,
                        ir,
                        well_blur * scale * 0.5,
                    );
                    let a = (1.0 - hole).clamp(0.0, 1.0) * inside;
                    blend_over(&mut rgb, well_col, a);
                }
            }

            let gp = gpu_img.pixel(px, py).expect("gpu px");
            for c in 0..3 {
                let ref_u8 = (rgb[c].clamp(0.0, 1.0) * 255.0).round() as i32;
                let d = (i32::from(gp[c]) - ref_u8).abs();
                if d > max_diff {
                    max_diff = d;
                }
            }
        }
    }
    assert!(
        max_diff <= 1,
        "GPU shadow optimization diverged from analytic reference: max_diff={max_diff} > 1 LSB"
    );
}

#[test]
fn multi_frame_blur_and_overlay_ring_stability() {
    let Some(ctx) = try_context() else {
        eprintln!("skipping gpu blur ring stress test: no wgpu adapter available");
        return;
    };
    let mut renderer = GpuRenderer::new(ctx);

    let mut scene = Scene::with_scale(320, 200, 1.0, Color::rgb(0x11, 0x15, 0x1E));
    for i in 0..6 {
        let r = Rect::new(12.0 + i as f32 * 48.0, 30.0, 42.0, 120.0);
        scene.push(Command::Rect {
            rect: Rect::new(r.x + 6.0, r.y + 10.0, 30.0, 100.0),
            radius: 4.0,
            color: Color::rgb(0xE2, 0x94, 0x7A),
        });
        scene.push(Command::PushRoundedClip {
            rect: r,
            radius: 8.0,
        });
        scene.push(Command::PushLayer {
            bounds: r,
            opacity: 1.0,
            backdrop: Some(Backdrop::Blur { radius: 14.0 }),
        });
        scene.push(Command::Rect {
            rect: r,
            radius: 8.0,
            color: Color::rgba(0x1C, 0x21, 0x2C, 0xB0),
        });
        scene.push(Command::PopLayer);
        scene.push(Command::PopClip);
    }

    let mut frame = FrameScene::new(scene);
    for f in 0..16u32 {
        frame.overlay.clear();
        frame
            .overlay
            .push_playhead(Rect::new(16.0 + (f * 15) as f32, 10.0, 2.0, 180.0));
        frame.overlay.push_meter_bar(
            Rect::new(300.0, 40.0, 6.0, 10.0 + (f * 6) as f32),
            Color::rgb(0x9C, 0xC0, 0x8A),
        );
        let (img, timings) = renderer
            .render_headless(&frame, 1, Color::rgb(0xDC, 0xC8, 0x8F))
            .expect("ring stress frame");
        if f == 0 {
            assert!(!timings.static_cache_hit);
            assert_eq!(timings.blur_passes, 24);
        } else {
            assert!(timings.static_cache_hit);
            assert_eq!(timings.blur_passes, 0);
        }
        let ph = img
            .pixel(17 + f * 15, 20)
            .expect("playhead pixel in stress test");
        assert!(ph[0] > 180 && ph[1] > 170);
    }
}

#[test]
fn retained_layer_unbalanced_pop_cannot_escape_bounds() {
    let mut base = Scene::with_scale(220, 140, 1.0, Color::rgb(20, 24, 30));
    // Unbalanced pops followed by unclosed PushLayer in `base` must stay scoped to `base`
    base.push(Command::PopClip);
    base.push(Command::PopLayer);
    base.push(Command::PushLayer {
        bounds: Rect::new(0.0, 0.0, 220.0, 140.0),
        opacity: 0.25,
        backdrop: None,
    });
    base.push(Command::Rect {
        rect: Rect::new(8.0, 8.0, 24.0, 24.0),
        radius: 0.0,
        color: Color::rgb(220, 40, 40),
    });

    // Layer 0: [PopClip, PopLayer, out-of-bounds Rect] must NOT pop layer0.bounds
    let l0_bounds = Rect::new(40.0, 40.0, 60.0, 50.0);
    let layer0 = RetainedLayer::from_commands(
        LayerId::new(10),
        l0_bounds,
        vec![
            Command::PopClip,
            Command::PopLayer,
            Command::Rect {
                rect: Rect::new(0.0, 0.0, 220.0, 140.0),
                radius: 0.0,
                color: Color::rgb(240, 200, 40),
            },
        ],
    );

    // Layer 1: [PushClip(inner), PopClip, PopClip, Rect(larger than inner, inside l1_bounds)]
    // Second PopClip must hit layer1's clip floor and NOT pop l1_bounds.
    let l1_bounds = Rect::new(120.0, 40.0, 60.0, 50.0);
    let l1_inner = Rect::new(135.0, 55.0, 20.0, 20.0);
    let layer1 = RetainedLayer::from_commands(
        LayerId::new(11),
        l1_bounds,
        vec![
            Command::PushClip(l1_inner),
            Command::PopClip,
            Command::PopClip,
            Command::Rect {
                rect: Rect::new(105.0, 25.0, 95.0, 85.0),
                radius: 0.0,
                color: Color::rgb(40, 200, 220),
            },
        ],
    );

    let mut frame = FrameScene::new(base);
    frame.push_layer(layer0);
    frame.push_layer(layer1);

    let playhead_col = Color::rgb(0xA0, 0x7A, 0x2A);
    let cpu_img = rasterize(&frame.flatten(playhead_col)).expect("cpu flatten rasterize");

    let Some(ctx) = try_context() else {
        eprintln!("skipping gpu retained layer unbalanced pop test: no wgpu adapter available");
        return;
    };
    let mut renderer = GpuRenderer::new(ctx);
    let (gpu_img, _) = renderer
        .render_headless(&frame, 1, playhead_col)
        .expect("gpu render unbalanced pop");

    // Direct spot assertions for clarity
    assert_eq!(
        gpu_img.pixel(20, 20),
        cpu_img.pixel(20, 20),
        "base layer 0.25 opacity rect parity"
    );
    assert_eq!(
        gpu_img.pixel(35, 45),
        Some([20, 24, 30, 255]),
        "layer0 out-of-bounds rect must be clipped to layer0.bounds"
    );
    assert_eq!(
        gpu_img.pixel(60, 60),
        Some([240, 200, 40, 255]),
        "layer0 interior must render at full opacity"
    );
    assert_eq!(
        gpu_img.pixel(115, 45),
        Some([20, 24, 30, 255]),
        "layer1 extra PopClip must NOT pop layer1.bounds"
    );
    assert_eq!(
        gpu_img.pixel(125, 45),
        Some([40, 200, 220, 255]),
        "layer1 inside bounds outside inner clip must render"
    );

    // Full-frame CPU vs GPU parity
    let mut max_diff = 0i32;
    for y in 0..140u32 {
        for x in 0..220u32 {
            let g = gpu_img.pixel(x, y).expect("gpu px");
            let c = cpu_img.pixel(x, y).expect("cpu px");
            for ch in 0..4 {
                max_diff = max_diff.max((i32::from(g[ch]) - i32::from(c[ch])).abs());
            }
        }
    }
    assert!(
        max_diff <= 1,
        "CPU vs GPU diverged on unbalanced RetainedLayer pops: max_diff={max_diff}"
    );
}

#[test]
fn brushed_metal_alpha_push_layer_and_tiny_rect_parity() {
    let Some(ctx) = try_context() else {
        eprintln!("skipping gpu brushed metal parity test: no wgpu adapter available");
        return;
    };
    let mut renderer = GpuRenderer::new(ctx);

    let bg = Color::rgb(0x18, 0x1C, 0x22);
    let tint = Color::rgb(0x3B, 0x7E, 0xA1);
    let cl = Color::rgba(0xFF, 0xFF, 0xFF, 0x99);
    let cs = Color::rgba(0x00, 0x00, 0x00, 0x55);

    // 1. Translucent base.a = 0.5 directly on scene
    let r1 = Rect::new(16.0, 16.0, 120.0, 48.0);
    let mut s1 = Scene::with_scale(160, 80, 1.0, bg);
    s1.push(Command::BrushedMetal {
        rect: r1,
        radius: [0.0; 4],
        base: Color::rgba(0xD2, 0xD6, 0xDC, 0x80),
        tint,
        chamfer_light: cl,
        chamfer_shade: cs,
        grain_strength: 0.65,
    });
    let cpu1 = rasterize(&s1).expect("cpu alpha brushed metal");
    let (gpu1, _) = renderer
        .render_headless(&FrameScene::new(s1), 1, Color::rgb(0xFF, 0xFF, 0xFF))
        .expect("gpu alpha brushed metal");

    let mut gpu_sum = [0u64; 3];
    let mut cpu_sum = [0u64; 3];
    let mut count = 0u64;
    for y in 22..58 {
        for x in 24..128 {
            let gp = gpu1.pixel(x, y).expect("gpu px");
            let cp = cpu1.pixel(x, y).expect("cpu px");
            for c in 0..3 {
                gpu_sum[c] += u64::from(gp[c]);
                cpu_sum[c] += u64::from(cp[c]);
            }
            count += 1;
        }
    }
    for c in 0..3 {
        let g_avg = gpu_sum[c] as i64 / count as i64;
        let c_avg = cpu_sum[c] as i64 / count as i64;
        assert!(
            (g_avg - c_avg).abs() <= 4,
            "base.a=0.5 channel {c}: gpu_avg={g_avg} vs cpu_avg={c_avg}"
        );
    }
    let top_g1 = gpu1.pixel(76, 16).expect("top gpu1");
    let top_c1 = cpu1.pixel(76, 16).expect("top cpu1");
    for c in 0..3 {
        assert!(
            (i32::from(top_g1[c]) - i32::from(top_c1[c])).abs() <= 4,
            "base.a=0.5 top chamfer channel {c}: gpu={top_g1:?} vs cpu={top_c1:?}"
        );
    }

    // 2. Opaque BrushedMetal inside PushLayer { opacity: 0.5 } (must NOT double-attenuate chamfers/tint)
    let mut s2 = Scene::with_scale(160, 80, 1.0, bg);
    s2.push(Command::PushLayer {
        bounds: r1,
        opacity: 0.5,
        backdrop: None,
    });
    s2.push(Command::BrushedMetal {
        rect: r1,
        radius: [0.0; 4],
        base: Color::rgb(0xD2, 0xD6, 0xDC),
        tint,
        chamfer_light: cl,
        chamfer_shade: cs,
        grain_strength: 0.65,
    });
    s2.push(Command::PopLayer);
    let cpu2 = rasterize(&s2).expect("cpu push_layer brushed metal");
    let (gpu2, _) = renderer
        .render_headless(&FrameScene::new(s2), 2, Color::rgb(0xFF, 0xFF, 0xFF))
        .expect("gpu push_layer brushed metal");

    let mut gpu2_sum = [0u64; 3];
    let mut cpu2_sum = [0u64; 3];
    for y in 22..58 {
        for x in 24..128 {
            let gp = gpu2.pixel(x, y).expect("gpu px");
            let cp = cpu2.pixel(x, y).expect("cpu px");
            for c in 0..3 {
                gpu2_sum[c] += u64::from(gp[c]);
                cpu2_sum[c] += u64::from(cp[c]);
            }
        }
    }
    for c in 0..3 {
        let g_avg = gpu2_sum[c] as i64 / count as i64;
        let c_avg = cpu2_sum[c] as i64 / count as i64;
        assert!(
            (g_avg - c_avg).abs() <= 4,
            "PushLayer(0.5) channel {c}: gpu_avg={g_avg} vs cpu_avg={c_avg}"
        );
    }
    let top_g2 = gpu2.pixel(76, 16).expect("top gpu2");
    let top_c2 = cpu2.pixel(76, 16).expect("top cpu2");
    for c in 0..3 {
        assert!(
            (i32::from(top_g2[c]) - i32::from(top_c2[c])).abs() <= 4,
            "PushLayer(0.5) top chamfer channel {c}: gpu={top_g2:?} vs cpu={top_c2:?}"
        );
    }

    // 3. Tiny 1x1 and 1x0.5 rects at scale=1.0 and scale=1.5
    for &(scale, epoch) in &[(1.0_f32, 3u64), (1.5_f32, 4u64)] {
        let mut s_tiny = Scene::with_scale(48, 36, scale, bg);
        // 1x1 rect: top chamfer applies, bottom chamfer must NOT override it
        s_tiny.push(Command::BrushedMetal {
            rect: Rect::new(8.0, 8.0, 1.0, 1.0),
            radius: [0.0; 4],
            base: Color::rgb(0x80, 0x84, 0x8C),
            tint: Color::rgb(0x3B, 0x7E, 0xA1),
            chamfer_light: Color::rgb(0xFF, 0xFF, 0xFF),
            chamfer_shade: Color::rgb(0x00, 0x00, 0x00),
            grain_strength: 0.0,
        });
        // 1x0.5 rect: neither top nor bottom chamfer applies
        s_tiny.push(Command::BrushedMetal {
            rect: Rect::new(20.0, 8.0, 1.0, 0.5),
            radius: [0.0; 4],
            base: Color::rgb(0x80, 0x84, 0x8C),
            tint: Color::rgb(0x3B, 0x7E, 0xA1),
            chamfer_light: Color::rgb(0xFF, 0xFF, 0xFF),
            chamfer_shade: Color::rgb(0x00, 0x00, 0x00),
            grain_strength: 0.0,
        });
        let cpu_t = rasterize(&s_tiny).expect("cpu tiny brushed metal");
        let (gpu_t, _) = renderer
            .render_headless(
                &FrameScene::new(s_tiny),
                epoch,
                Color::rgb(0xFF, 0xFF, 0xFF),
            )
            .expect("gpu tiny brushed metal");

        let px_1x1_x = (8.5 * scale).floor() as u32;
        let px_1x1_y = (8.5 * scale).floor() as u32;
        let g11 = gpu_t.pixel(px_1x1_x, px_1x1_y).expect("gpu 1x1");
        let c11 = cpu_t.pixel(px_1x1_x, px_1x1_y).expect("cpu 1x1");
        assert!(
            g11[0] > 200 && c11[0] > 200,
            "1x1 at scale={scale} must have bright top chamfer without bottom override: gpu={g11:?}, cpu={c11:?}"
        );
        for c in 0..3 {
            assert!(
                (i32::from(g11[c]) - i32::from(c11[c])).abs() <= 2,
                "1x1 scale={scale} ch={c}: gpu={g11:?} vs cpu={c11:?}"
            );
        }

        let px_half_x = (20.25 * scale).floor() as u32;
        let px_half_y = (8.25 * scale).floor() as u32;
        let gh = gpu_t.pixel(px_half_x, px_half_y).expect("gpu 1x0.5");
        let ch = cpu_t.pixel(px_half_x, px_half_y).expect("cpu 1x0.5");
        assert!(
            gh[0] < 160 && ch[0] < 160,
            "1x0.5 at scale={scale} must NOT apply top chamfer: gpu={gh:?}, cpu={ch:?}"
        );
    }
}

#[test]
fn outer_shadow_extreme_negative_spread_parity() {
    let Some(ctx) = try_context() else {
        eprintln!("skipping gpu extreme negative spread shadow test: no wgpu adapter available");
        return;
    };
    let mut renderer = GpuRenderer::new(ctx);

    fn sd_rounded_box(px: f32, py: f32, hx: f32, hy: f32, r: f32) -> f32 {
        let r = r.min(hx.min(hy));
        let qx = px.abs() - hx + r;
        let qy = py.abs() - hy + r;
        qx.max(qy).min(0.0) + (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() - r
    }
    fn erf_approx(x: f32) -> f32 {
        let s = if x > 0.0 {
            1.0
        } else if x < 0.0 {
            -1.0
        } else {
            0.0
        };
        let a = x.abs();
        let t = 1.0 + (0.278393 + (0.230389 + 0.078108 * (a * a)) * a) * a;
        let t2 = t * t;
        s - s / (t2 * t2)
    }
    fn shadow_x_integral(x: f32, y: f32, sigma: f32, corner: f32, hx: f32, hy: f32) -> f32 {
        let delta = (hy - corner - y.abs()).min(0.0);
        let curved = hx - corner + (corner * corner - delta * delta).max(0.0).sqrt();
        let inv = std::f32::consts::FRAC_1_SQRT_2 / sigma.max(0.001);
        let i0 = 0.5 + 0.5 * erf_approx((x + curved) * inv);
        let i1 = 0.5 + 0.5 * erf_approx((x - curved) * inv);
        i0 - i1
    }
    fn ref_shadow_alpha(px: f32, py: f32, hx: f32, hy: f32, r: f32, sigma: f32) -> f32 {
        if sigma < 0.35 {
            let d = sd_rounded_box(px, py, hx, hy, r);
            return (0.5 - d).clamp(0.0, 1.0);
        }
        let corner = r.min(hx.min(hy));
        let low = py - hy;
        let high = py + hy;
        let start = (-3.0 * sigma).clamp(low, high);
        let end = (3.0 * sigma).clamp(low, high);
        let step = (end - start) * 0.25;
        if step <= 1e-5 {
            return 0.0;
        }
        let mut y = start + step * 0.5;
        let mut value = 0.0;
        let inv_norm = 0.398_942_3 / sigma;
        for _ in 0..4 {
            let g = (-0.5 * (y * y) / (sigma * sigma)).exp() * inv_norm;
            value += shadow_x_integral(px, py - y, sigma, corner, hx, hy) * g * step;
            y += step;
        }
        value.clamp(0.0, 1.0)
    }

    let bg = Color::rgb(0xF0, 0xEC, 0xE4);
    let w = 96u32;
    let h = 96u32;
    let rect = Rect::new(43.0, 43.0, 10.0, 10.0);
    let radius = 2.0;
    let blur = 8.0;
    let spread = -20.0;
    let offset = Point::new(0.0, 0.0);
    let col = Color::rgba(0x06, 0x0A, 0x12, 0xD8);

    let mut scene = Scene::with_scale(w, h, 1.0, bg);
    scene.push(Command::Shadow {
        rect,
        radius,
        blur,
        spread,
        offset,
        color: col,
    });
    let (gpu_img, _) = renderer
        .render_headless(&FrameScene::new(scene), 1, Color::rgb(0xFF, 0xFF, 0xFF))
        .expect("extreme negative spread render");

    let hx = rect.width * 0.5;
    let hy = rect.height * 0.5;
    let cx = rect.x + hx;
    let cy = rect.y + hy;
    let shx = (hx + spread).max(0.5);
    let shy = (hy + spread).max(0.5);
    let sr = (radius + spread).max(0.0);
    let sigma = blur * 0.5;

    let mut max_diff = 0i32;
    for py in 0..h {
        for px in 0..w {
            let fx = px as f32 + 0.5;
            let fy = py as f32 + 0.5;
            let a = ref_shadow_alpha(fx - cx, fy - cy, shx, shy, sr, sigma);
            let sa = col.a * a;
            let gp = gpu_img.pixel(px, py).expect("gpu px");
            let ref_rgb = [col.r, col.g, col.b];
            let bg_rgb = [bg.r, bg.g, bg.b];
            for c in 0..3 {
                let expected = if sa <= 0.0005 {
                    bg_rgb[c]
                } else {
                    ref_rgb[c] * sa + bg_rgb[c] * (1.0 - sa)
                };
                let ref_u8 = (expected.clamp(0.0, 1.0) * 255.0).round() as i32;
                max_diff = max_diff.max((i32::from(gp[c]) - ref_u8).abs());
            }
        }
    }
    assert!(
        max_diff <= 1,
        "extreme negative spread shadow clipped/diverged: max_diff={max_diff} > 1 LSB"
    );
}

#[test]
fn present_pipelines_multi_format_and_overlay_parity() {
    let Some(ctx) = try_context() else {
        eprintln!("skipping multi-format PresentPipelines test: no wgpu adapter available");
        return;
    };
    let mut renderer = GpuRenderer::new(Arc::clone(&ctx));

    let build_frame = |w: u32, h: u32, with_overlay: bool| -> FrameScene {
        let mut scene = Scene::with_scale(w, h, 1.0, Color::rgb(0x18, 0x20, 0x28));
        scene.push(Command::BackdropShader {
            rect: Rect::new(0.0, 0.0, w as f32, h as f32),
            radius: 0.0,
            variant: 3,
            time_sec: 1.5,
            primary: Color::rgb(0xD6, 0xE7, 0xEB),
            secondary: Color::rgb(0xE1, 0xEC, 0xEC),
        });
        // Distinct R/B swatches to detect any RB channel swap
        scene.push(Command::Rect {
            rect: Rect::new(12.0, 12.0, 48.0, 32.0),
            radius: 4.0,
            color: Color::rgb(0xA4, 0x4D, 0x37),
        });
        scene.push(Command::Rect {
            rect: Rect::new(68.0, 12.0, 48.0, 32.0),
            radius: 4.0,
            color: Color::rgb(0x2C, 0x6A, 0x82),
        });
        // Translucent card overlapping overlay zone
        scene.push(Command::Rect {
            rect: Rect::new(12.0, 56.0, 120.0, 44.0),
            radius: 6.0,
            color: Color::rgba(0xF0, 0xEA, 0xDE, 0x80),
        });
        let mask = Arc::new(Mask::new(8, 8, vec![220u8; 64]).expect("mask"));
        scene.push(Command::Mask {
            x: 132,
            y: 16,
            mask,
            color: Color::rgb(0x14, 0x18, 0x20),
        });
        let bmp = Arc::new(Bitmap::new(4, 4, [0xE0, 0x40, 0x20, 0xFF].repeat(16)).expect("bmp"));
        scene.push(Command::Image {
            rect: Rect::new(132.0, 32.0, 12.0, 12.0),
            image: bmp,
            filter: purloom_gfx::ImageFilter::Bilinear,
        });
        let mut p = PathData::new();
        p.move_to(Point::new(20.0, 96.0));
        p.line_to(Point::new(110.0, 96.0));
        scene.push(Command::Path {
            path: Arc::new(p),
            fill: None,
            stroke: Some(StrokeStyle::new(2.0, Color::rgb(0xB8, 0x3C, 0x2A))),
        });
        scene.push(Command::Arc {
            center: Point::new(140.0, 80.0),
            radius: 12.0,
            start: 0.0,
            sweep: 4.5,
            width: 2.5,
            color: Color::rgb(0x2A, 0x80, 0xB8),
        });

        let mut frame = FrameScene::new(scene);
        frame.backdrop_time_sec = Some(1.5);
        if with_overlay {
            frame
                .overlay
                .push_playhead(Rect::new(40.0, 50.0, 2.0, 54.0));
            frame.overlay.push_meter_bar(
                Rect::new(90.0, 56.0, 8.0, 40.0),
                Color::rgba(0x40, 0xC8, 0x70, 0xB4),
            );
        }
        frame
    };

    let playhead_col = Color::rgb(0xE0, 0x90, 0x28);
    let frame_ov = build_frame(160, 120, true);
    let frame_empty = build_frame(160, 120, false);

    let (base_ov, _) = renderer
        .render_headless_with_format(&frame_ov, 1, playhead_col, wgpu::TextureFormat::Rgba8Unorm)
        .expect("baseline Rgba8Unorm with overlay");
    let (base_empty, _) = renderer
        .render_headless_with_format(
            &frame_empty,
            1,
            playhead_col,
            wgpu::TextureFormat::Rgba8Unorm,
        )
        .expect("baseline Rgba8Unorm empty overlay");

    let mut ov_scene = OverlayScene::new();
    ov_scene.push_highlight(
        Rect::new(20.0, 58.0, 30.0, 20.0),
        4.0,
        Color::rgba(0x40, 0x90, 0xD0, 0x90),
    );
    let ov_mask = Arc::new(Mask::new(8, 8, vec![200u8; 64]).expect("ov mask"));
    ov_scene.push_command(Command::Mask {
        x: 60,
        y: 62,
        mask: ov_mask,
        color: Color::rgb(0xD8, 0x48, 0x30),
    });
    let ov_bmp = Arc::new(Bitmap::new(4, 4, [0x20, 0xB0, 0xE0, 0xFF].repeat(16)).expect("ov bmp"));
    ov_scene.push_command(Command::Image {
        rect: Rect::new(80.0, 62.0, 10.0, 10.0),
        image: ov_bmp,
        filter: purloom_gfx::ImageFilter::Bilinear,
    });
    let mut ov_path = PathData::new();
    ov_path.move_to(Point::new(100.0, 62.0));
    ov_path.line_to(Point::new(140.0, 74.0));
    ov_scene.push_command(Command::Path {
        path: Arc::new(ov_path),
        fill: None,
        stroke: Some(StrokeStyle::new(2.0, Color::rgb(0xE8, 0xC0, 0x40))),
    });
    let (base_fast_ov, _) = renderer
        .render_overlay_and_backdrop_headless_with_format(
            &ov_scene,
            1.0,
            Some(1.5),
            wgpu::TextureFormat::Rgba8Unorm,
        )
        .expect("baseline fast overlay Rgba8Unorm");

    let max_image_diff = |a: &purloom_gfx::Image, b: &purloom_gfx::Image| -> i32 {
        assert_eq!((a.width(), a.height()), (b.width(), b.height()));
        let mut md = 0i32;
        for y in 0..a.height() {
            for x in 0..a.width() {
                let pa = a.pixel(x, y).expect("pa");
                let pb = b.pixel(x, y).expect("pb");
                for c in 0..4 {
                    md = md.max((i32::from(pa[c]) - i32::from(pb[c])).abs());
                }
            }
        }
        md
    };

    for fmt in [
        wgpu::TextureFormat::Bgra8Unorm,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        wgpu::TextureFormat::Bgra8UnormSrgb,
    ] {
        if !ctx.supports_render_target_readback(fmt) {
            eprintln!("skipping unsupported format {fmt:?}");
            continue;
        }
        let (img_ov, _) = renderer
            .render_headless_with_format(&frame_ov, 1, playhead_col, fmt)
            .expect("render with overlay");
        let diff_ov = max_image_diff(&img_ov, &base_ov);
        assert!(
            diff_ov <= 1,
            "format {fmt:?} non-empty overlay diverged from Rgba8Unorm: max_diff={diff_ov}"
        );

        let (img_empty, _) = renderer
            .render_headless_with_format(&frame_empty, 1, playhead_col, fmt)
            .expect("render empty overlay");
        let diff_empty = max_image_diff(&img_empty, &base_empty);
        assert!(
            diff_empty <= 1,
            "format {fmt:?} empty overlay diverged from Rgba8Unorm: max_diff={diff_empty}"
        );

        if fmt.is_srgb() {
            // Verify scene_view vs overlay_target.view 0-LSB parity outside overlay rects
            for y in 0..46u32 {
                for x in 0..160u32 {
                    assert_eq!(
                        img_ov.pixel(x, y),
                        img_empty.pixel(x, y),
                        "sRGB {fmt:?} overlay_target diverged from scene_view at untouched ({x},{y})"
                    );
                }
            }
        }

        let (img_fast_ov, _) = renderer
            .render_overlay_and_backdrop_headless_with_format(&ov_scene, 1.0, Some(1.5), fmt)
            .expect("fast overlay with format");
        let diff_fast = max_image_diff(&img_fast_ov, &base_fast_ov);
        assert!(
            diff_fast <= 1,
            "format {fmt:?} OverlayScene (Sdf+Atlas+Paths) diverged from Rgba8Unorm: max_diff={diff_fast}"
        );
    }

    // Format-switch + resize transitions on the same GpuRenderer
    let big_frame = build_frame(240, 160, true);
    let mut fresh = GpuRenderer::new(Arc::clone(&ctx));
    let (fresh_big, _) = fresh
        .render_headless_with_format(&big_frame, 2, playhead_col, wgpu::TextureFormat::Rgba8Unorm)
        .expect("fresh big render");

    let sequence = [
        (160u32, 120u32, wgpu::TextureFormat::Bgra8Unorm),
        (240, 160, wgpu::TextureFormat::Bgra8UnormSrgb),
        (240, 160, wgpu::TextureFormat::Bgra8Unorm),
        (240, 160, wgpu::TextureFormat::Rgba8UnormSrgb),
        (240, 160, wgpu::TextureFormat::Rgba8Unorm),
    ];
    let mut last_img = None;
    for &(w, h, fmt) in &sequence {
        if !ctx.supports_render_target_readback(fmt) {
            continue;
        }
        let f = if (w, h) == (160, 120) {
            &frame_ov
        } else {
            &big_frame
        };
        let (img, _) = renderer
            .render_headless_with_format(f, 2, playhead_col, fmt)
            .expect("transition render");
        last_img = Some((w, h, img));
    }
    if let Some((w, h, final_img)) = last_img {
        if (w, h) == (240, 160) {
            let diff = max_image_diff(&final_img, &fresh_big);
            assert!(
                diff <= 1,
                "post-resize/format-switch render diverged from fresh render: max_diff={diff}"
            );
        }
    }
}

#[test]
fn ceramic_cap_gpu_and_cpu_render_dome_lighting_and_rim_catchlights() {
    let Some(ctx) = try_context() else {
        eprintln!("skipping ceramic_cap_gpu_and_cpu_render_dome_lighting_and_rim_catchlights: no wgpu adapter");
        return;
    };
    let mut renderer = GpuRenderer::new(ctx);

    let bg = Color::rgb(0xEE, 0xEE, 0xEC);
    let cap_r = Rect::new(16.0, 16.0, 32.0, 32.0);
    let fader_r = Rect::new(64.0, 20.0, 28.0, 12.0);
    let base = Color::rgb(0xE8, 0xE8, 0xE4);
    let hi = Color::rgb(0xFF, 0xFD, 0xF8);
    let rl = Color::rgba(0xFF, 0xFF, 0xFF, 0xEB);
    let rs = Color::rgba(0x18, 0x1A, 0x1F, 0x38);

    let c1 = Command::CeramicCap {
        rect: cap_r,
        radii: [16.0; 4],
        base,
        highlight: hi,
        rim_light: rl,
        rim_shade: rs,
        gloss: 18.0,
        warmth: 0.25,
    };
    let c2 = Command::CeramicCap {
        rect: fader_r,
        radii: [3.5; 4],
        base,
        highlight: hi,
        rim_light: rl,
        rim_shade: rs,
        gloss: 18.0,
        warmth: 0.25,
    };
    assert_eq!(c1.bounds(1.0), Some(cap_r));
    assert_eq!(
        Command::CeramicCap {
            rect: Rect::ZERO,
            radii: [4.0; 4],
            base,
            highlight: hi,
            rim_light: rl,
            rim_shade: rs,
            gloss: 18.0,
            warmth: 0.0,
        }
        .bounds(1.0),
        None
    );

    let h_a = hash_commands(&[c1.clone()]);
    let c1_alt = Command::CeramicCap {
        rect: cap_r,
        radii: [16.0; 4],
        base,
        highlight: hi,
        rim_light: rl,
        rim_shade: rs,
        gloss: 32.0,
        warmth: 0.25,
    };
    let h_b = hash_commands(&[c1_alt]);
    assert_ne!(h_a, h_b);

    let mut scene = Scene::with_scale(120, 64, 1.0, bg);
    scene.push(c1);
    scene.push(c2);

    let cpu = rasterize(&scene).expect("cpu ceramic cap");
    let (gpu, _) = renderer
        .render_headless(&FrameScene::new(scene), 1, Color::rgb(0xFF, 0xFF, 0xFF))
        .expect("gpu ceramic cap");

    for (name, img) in [("gpu", &gpu), ("cpu", &cpu)] {
        let tl = img.pixel(25, 25).expect("top-left dome");
        let br = img.pixel(39, 39).expect("bottom-right dome");
        let tl_lum = u32::from(tl[0]) + u32::from(tl[1]) + u32::from(tl[2]);
        let br_lum = u32::from(br[0]) + u32::from(br[1]) + u32::from(br[2]);
        assert!(
            tl_lum > br_lum,
            "{name}: top-left ceramic dome ({tl:?}) must be brighter than bottom-right ({br:?})"
        );
        let fader_top = img.pixel(78, 20).expect("fader top rim");
        let fader_bot = img.pixel(78, 31).expect("fader bottom rim");
        assert!(
            fader_top[0] > fader_bot[0],
            "{name}: fader top rim ({fader_top:?}) must exceed bottom bounce ({fader_bot:?})"
        );
    }
}

#[test]
fn rounded_rect_per_corner_and_inner_shadow_cpu_parity() {
    let bg = Color::rgb(0xFF, 0xFF, 0xFF);
    let fill = Color::rgb(0x20, 0x60, 0x80);
    let mut scene = Scene::with_scale(64, 64, 1.0, bg);
    scene.push(Command::RoundedRect {
        rect: Rect::new(8.0, 8.0, 24.0, 20.0),
        radii: [8.0, 8.0, 0.0, 0.0],
        fill,
        border_width: 0.0,
        border_color: Color::TRANSPARENT,
    });
    scene.push(Command::InnerShadow {
        rect: Rect::new(8.0, 36.0, 40.0, 20.0),
        radius: 4.0,
        blur: 3.0,
        spread: 0.0,
        offset: Point::new(0.0, 1.0),
        color: Color::rgba(0x00, 0x00, 0x00, 0x40),
    });

    let cpu = rasterize(&scene).expect("cpu parity");
    // Bottom-left corner at (8, 27) must remain sharp and filled (not rounded to r=8).
    let bl = cpu.pixel(8, 27).expect("bottom-left pixel");
    assert_eq!(bl, [0x20, 0x60, 0x80, 0xFF]);
    // Top-left corner at (8, 8) is rounded off to bg.
    let tl = cpu.pixel(8, 8).expect("top-left pixel");
    assert_eq!(tl, [0xFF, 0xFF, 0xFF, 0xFF]);
    // InnerShadow left/right mid-edge at (8, 46) must stay clean white (no 4-sided outline).
    let mid_left = cpu.pixel(8, 46).expect("inner shadow left mid edge");
    assert_eq!(mid_left, [0xFF, 0xFF, 0xFF, 0xFF]);
    let top_mid = cpu.pixel(28, 36).expect("inner shadow top edge");
    assert!(
        top_mid[0] < 0xF0,
        "top edge should carry directional inner shadow, got {top_mid:?}"
    );
}

#[test]
fn ceramic_cap_sub_2px_height_paints_top_edge_only_on_cpu_and_gpu() {
    let Some(ctx) = try_context() else {
        eprintln!("skipping ceramic_cap_sub_2px_height_paints_top_edge_only_on_cpu_and_gpu: no wgpu adapter");
        return;
    };
    let mut renderer = GpuRenderer::new(ctx);
    let bg = Color::rgb(0xEE, 0xEE, 0xEC);
    let base = Color::rgb(0x24, 0x26, 0x2B);
    let hi = Color::rgb(0x38, 0x3A, 0x40);
    let rim_light = Color::rgb(0xFF, 0xFF, 0xFE);
    let rim_shade = Color::rgba(0x06, 0x08, 0x0D, 0x80);

    let mut scene = Scene::with_scale(48, 32, 1.0, bg);
    scene.push(Command::CeramicCap {
        rect: Rect::new(10.0, 10.0, 20.0, 1.5),
        radii: [0.0; 4],
        base,
        highlight: hi,
        rim_light,
        rim_shade,
        gloss: 12.0,
        warmth: 0.15,
    });

    let cpu = rasterize(&scene).expect("cpu sub-2px ceramic cap");
    let (gpu, _) = renderer
        .render_headless(&FrameScene::new(scene), 1, Color::rgb(0xFF, 0xFF, 0xFF))
        .expect("gpu sub-2px ceramic cap");

    for (name, img) in [("gpu", &gpu), ("cpu", &cpu)] {
        let top = img.pixel(20, 10).expect("top 1px edge");
        let bot = img.pixel(20, 11).expect("lower sub-2px row");
        assert!(
            top[0] > 230 && top[1] > 230 && top[2] > 230,
            "{name}: top 1px row should carry rim_light catchlight, got {top:?}"
        );
        assert!(
            bot[0] < top[0].saturating_sub(15),
            "{name}: sub-2px lower row ({bot:?}) must not be filled solid with rim_light ({top:?})"
        );
    }
}

#[test]
fn ceramic_cap_rounded_sub_2px_height_matches_cpu_and_gpu_at_corners() {
    let Some(ctx) = try_context() else {
        eprintln!("skipping ceramic_cap_rounded_sub_2px_height_matches_cpu_and_gpu_at_corners: no wgpu adapter");
        return;
    };
    let mut renderer = GpuRenderer::new(ctx);
    let bg = Color::rgb(0xEE, 0xEE, 0xEC);
    let base = Color::rgb(0x24, 0x26, 0x2B);
    let hi = Color::rgb(0x38, 0x3A, 0x40);
    let rim_light = Color::rgb(0xFF, 0xFF, 0xFE);
    let rim_shade = Color::rgba(0x06, 0x08, 0x0D, 0x80);

    for scale in [1.0_f32, 2.0] {
        for h in [1.5_f32, 1.9] {
            for radii in [[0.75_f32; 4], [4.0_f32; 4]] {
                let mut scene =
                    Scene::with_scale((48.0 * scale) as u32, (32.0 * scale) as u32, scale, bg);
                scene.push(Command::CeramicCap {
                    rect: Rect::new(10.0, 10.0, 20.0, h),
                    radii,
                    base,
                    highlight: hi,
                    rim_light,
                    rim_shade,
                    gloss: 12.0,
                    warmth: 0.15,
                });
                let cpu = rasterize(&scene).expect("cpu rounded sub-2px");
                let (gpu, _) = renderer
                    .render_headless(&FrameScene::new(scene), 1, Color::rgb(0xFF, 0xFF, 0xFF))
                    .expect("gpu rounded sub-2px");

                let top_y = (10.0 * scale).round() as u32;
                let corner_x0 = (10.0 * scale).round() as u32;
                let corner_x1 = (30.0 * scale).round() as u32 - 1;
                for (label, px_x) in [("top-left", corner_x0), ("top-right", corner_x1)] {
                    let c = cpu.pixel(px_x, top_y).expect("cpu corner");
                    let g = gpu.pixel(px_x, top_y).expect("gpu corner");
                    let diff = (0..3)
                        .map(|ch| (i32::from(c[ch]) - i32::from(g[ch])).abs())
                        .max()
                        .unwrap_or(0);
                    assert!(
                        diff <= 20,
                        "scale={scale} h={h} radii={radii:?} {label} ({px_x},{top_y}): cpu={c:?} vs gpu={g:?} diverged by {diff} LSB"
                    );
                }

                let mut max_diff = 0_i32;
                let mut max_at = (0u32, 0u32);
                let x_end = (30.0 * scale).ceil() as u32;
                let y_end = ((10.0 + h) * scale).ceil() as u32;
                for py in top_y..y_end {
                    for px in corner_x0..x_end {
                        let c = cpu.pixel(px, py).expect("cpu px");
                        let g = gpu.pixel(px, py).expect("gpu px");
                        let d = (0..3)
                            .map(|ch| (i32::from(c[ch]) - i32::from(g[ch])).abs())
                            .max()
                            .unwrap_or(0);
                        if d > max_diff {
                            max_diff = d;
                            max_at = (px, py);
                        }
                    }
                }
                assert!(
                    max_diff <= 32,
                    "scale={scale} h={h} radii={radii:?}: max_diff={max_diff} at {max_at:?} (cpu={:?}, gpu={:?})",
                    cpu.pixel(max_at.0, max_at.1),
                    gpu.pixel(max_at.0, max_at.1),
                );
            }
        }
    }
}

#[test]
fn large_backdrop_over_2048px_and_image_styled_fit_tint_tile_render_on_gpu_and_cpu() {
    use purloom_gfx::{Bitmap, ImageFit};
    use std::sync::Arc;

    let Some(ctx) = try_context() else {
        eprintln!("skipping gpu large backdrop test: no wgpu adapter available");
        return;
    };
    let mut renderer = GpuRenderer::new(ctx);

    // 2560x1440 exceeds the 2048x2048 GpuAtlas limit and must route through dedicated backdrop texture.
    let w = 2560u32;
    let h = 1440u32;
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let r = ((x * 255) / w) as u8;
            let g = ((y * 255) / h) as u8;
            let b = 180u8;
            rgba.extend_from_slice(&[r, g, b, 255]);
        }
    }
    let big_bmp = Arc::new(Bitmap::new(w, h, rgba).expect("2560x1440 bitmap"));
    assert_ne!(big_bmp.id(), 0);
    assert_ne!(big_bmp.rgba_hash(), 0);

    let mut scene = Scene::with_scale(320, 180, 1.0, Color::rgb(0x10, 0x10, 0x10));
    scene.push(Command::ImageStyled {
        rect: Rect::new(0.0, 0.0, 320.0, 180.0),
        image: Arc::clone(&big_bmp),
        fit: ImageFit::Cover,
        radii: [0.0; 4],
        tint: Color::rgba(0xFF, 0xCC, 0xFF, 0xCC),
    });

    let cpu = rasterize(&scene).expect("cpu 2560x1440 cover");
    let (gpu, _) = renderer
        .render_headless(&FrameScene::new(scene), 1, Color::rgb(0xC5, 0x9A, 0x3E))
        .expect("gpu 2560x1440 cover");

    let c_tl = cpu.pixel(20, 20).expect("cpu tl");
    let g_tl = gpu.pixel(20, 20).expect("gpu tl");
    let c_br = cpu.pixel(300, 160).expect("cpu br");
    let g_br = gpu.pixel(300, 160).expect("gpu br");
    assert_ne!(
        g_tl,
        [0x10, 0x10, 0x10, 0xFF],
        "2560x1440 backdrop must not be dropped"
    );
    assert_ne!(
        g_tl, g_br,
        "2560x1440 gradient backdrop must vary across viewport"
    );
    for ch in 0..3 {
        assert!(
            (i32::from(c_tl[ch]) - i32::from(g_tl[ch])).abs() <= 16,
            "tl ch={ch}: cpu={c_tl:?} gpu={g_tl:?}"
        );
        assert!(
            (i32::from(c_br[ch]) - i32::from(g_br[ch])).abs() <= 16,
            "br ch={ch}: cpu={c_br:?} gpu={g_br:?}"
        );
    }

    // Tile + Contain + rounded clip parity
    let mut tile_px = Vec::with_capacity(16 * 16 * 4);
    for y in 0..16u32 {
        for x in 0..16u32 {
            let v = if (x + y) % 2 == 0 { 220 } else { 40 };
            tile_px.extend_from_slice(&[v, 160, 200, 255]);
        }
    }
    let tile_bmp = Arc::new(Bitmap::new(16, 16, tile_px).expect("tile bmp"));
    let mut tile_scene = Scene::with_scale(160, 120, 1.0, Color::rgb(0x08, 0x18, 0x22));
    tile_scene.push(Command::ImageStyled {
        rect: Rect::new(10.0, 10.0, 140.0, 100.0),
        image: tile_bmp,
        fit: ImageFit::Tile {
            tile_w: 16.0,
            tile_h: 16.0,
        },
        radii: [12.0; 4],
        tint: Color::rgb(0xFF, 0xFF, 0xFF).with_alpha(0.75),
    });
    let tile_cpu = rasterize(&tile_scene).expect("cpu tile");
    let (tile_gpu, _) = renderer
        .render_headless(
            &FrameScene::new(tile_scene),
            2,
            Color::rgb(0xC5, 0x9A, 0x3E),
        )
        .expect("gpu tile");
    assert_eq!(
        tile_gpu.pixel(10, 10),
        Some([0x08, 0x18, 0x22, 0xFF]),
        "rounded corner clipped"
    );
    let tc = tile_cpu.pixel(50, 50).expect("cpu tile mid");
    let tg = tile_gpu.pixel(50, 50).expect("gpu tile mid");
    for ch in 0..3 {
        assert!((i32::from(tc[ch]) - i32::from(tg[ch])).abs() <= 18);
    }
}

#[test]
fn tide_clip_sand_header_and_seaglass_body_render_on_gpu_and_cpu() {
    let Some(ctx) = try_context() else {
        eprintln!("skipping gpu tide clip test: no wgpu adapter available");
        return;
    };
    let mut renderer = GpuRenderer::new(ctx);
    let mut scene = Scene::with_scale(240, 120, 1.0, Color::rgb(0xF4, 0xF9, 0xFA));
    scene.push(Command::ClipSeaGlassBody {
        rect: Rect::new(20.0, 20.0, 200.0, 80.0),
        radii: [4.0; 4],
        track_color: Color::rgb(0x1B, 0x8E, 0x8C),
        glass_tint: Color::rgb(0x7A, 0xD2, 0xD6),
        body_opacity: 0.26,
        rim_alpha: 0.85,
    });
    scene.push(Command::ClipSandHeader {
        rect: Rect::new(20.0, 20.0, 200.0, 18.0),
        radii: [4.0, 4.0, 0.0, 0.0],
        base_sand: Color::rgb(0xE6, 0xD4, 0xAE),
        track_color: Color::rgb(0x1B, 0x8E, 0x8C),
        grain_strength: 0.85,
        shoreline_foam: 0.85,
    });

    let cpu = rasterize(&scene).expect("cpu tide clip");
    let (gpu, _) = renderer
        .render_headless(&FrameScene::new(scene), 1, Color::rgb(0xC5, 0x9A, 0x3E))
        .expect("gpu tide clip");

    let head_gpu = gpu.pixel(60, 28).expect("gpu sand header");
    let head_cpu = cpu.pixel(60, 28).expect("cpu sand header");
    let body_gpu = gpu.pixel(60, 65).expect("gpu seaglass body");
    let body_cpu = cpu.pixel(60, 65).expect("cpu seaglass body");

    // Sand header is warm sunlit silica-teal, not flat white or flat black
    assert!(head_gpu[0] > 120 && head_gpu[1] > 140);
    assert!(head_cpu[0] > 120 && head_cpu[1] > 140);
    // Sea-glass body is translucent aqua over #F4F9FA
    assert!(
        body_gpu[2] > body_gpu[0],
        "seaglass should lean aqua: {body_gpu:?}"
    );
    assert!(
        body_cpu[2] > body_cpu[0],
        "cpu seaglass should lean aqua: {body_cpu:?}"
    );
}

mod tide_foreground {
    use super::{
        try_context, Arc, Backdrop, Color, Command, FrameScene, GpuRenderer, OverlayScene, Rect,
        Scene,
    };
    use purloom_gfx::Image;
    use wgpu::TextureFormat::{Bgra8Unorm, Rgba8Unorm};

    #[derive(Clone, Copy, Debug)]
    enum SceneKind {
        First,
        Underpainted,
        Blurred,
    }

    fn scene(kind: SceneKind, time_sec: f32) -> FrameScene {
        let full = Rect::new(0.0, 0.0, 240.0, 160.0);
        let mut scene = Scene::with_scale(240, 160, 1.0, Color::rgb(25, 42, 61));
        if matches!(kind, SceneKind::Underpainted) {
            scene.push(Command::Rect {
                rect: full,
                radius: 0.0,
                color: Color::rgb(180, 35, 21),
            });
        }
        scene.push(Command::BackdropShader {
            rect: full,
            radius: 0.0,
            variant: 3,
            time_sec,
            primary: Color::rgb(214, 231, 235),
            secondary: Color::rgb(225, 236, 236),
        });
        scene.push(Command::Rect {
            rect: Rect::new(8.0, 8.0, 28.0, 16.0),
            radius: 2.0,
            color: Color::rgb(180, 36, 24),
        });
        if matches!(kind, SceneKind::Blurred) {
            scene.push(Command::PushLayer {
                bounds: Rect::new(8.0, 32.0, 168.0, 120.0),
                opacity: 1.0,
                backdrop: Some(Backdrop::Blur { radius: 10.0 }),
            });
        }
        for i in 0..96 {
            let x = 8.0 + (i % 12) as f32 * 14.0;
            let y = 33.0 + (i / 12) as f32 * 15.0;
            scene.push(Command::PushClip(Rect::new(x, y, 12.0, 13.0)));
            scene.push(Command::Rect {
                rect: Rect::new(x - 2.0, y, 15.0, 10.0),
                radius: 0.0,
                color: Color::rgba(30, 69, 96, 170),
            });
            scene.push(Command::Rect {
                rect: Rect::new(x + 4.0, y + 4.0, 11.0, 11.0),
                radius: 0.0,
                color: Color::rgba(225, 125, 45, 102),
            });
            scene.push(Command::PopClip);
        }
        if matches!(kind, SceneKind::Blurred) {
            scene.push(Command::PopLayer);
        }
        FrameScene::new(scene)
    }

    fn check_pixels(actual: &Image, reference: &Image) {
        assert_eq!(
            (actual.width(), actual.height()),
            (reference.width(), reference.height())
        );
        let error = actual
            .as_raw_premul()
            .iter()
            .zip(reference.as_raw_premul())
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        assert!(
            error <= 2,
            "Tide differs from the cold draw by {error} levels"
        );
        assert_eq!(actual.pixel(16, 16), Some([180, 36, 24, 255]));
    }

    #[test]
    fn hot_tide_composes_only_the_animated_base_under_static_ink() {
        let Some(ctx) = try_context() else {
            eprintln!("skipping Tide GPU test: no wgpu adapter available");
            return;
        };
        let mut gpu = GpuRenderer::new(Arc::clone(&ctx));
        let ink = Color::rgb(249, 156, 16);
        let cursor = Rect::new(214.0, 0.0, 2.0, 160.0);
        for fmt in [Rgba8Unorm, Bgra8Unorm] {
            if fmt == Bgra8Unorm && !ctx.supports_render_target_readback(fmt) {
                continue;
            }
            let mut a = scene(SceneKind::First, 4.5);
            a.overlay.push_playhead(cursor);
            let (full3, cold3) = gpu.render_headless_with_format(&a, 1, ink, fmt).unwrap();
            let (full4, cold4) = gpu
                .render_headless_with_format(&scene(SceneKind::First, 8.25), 2, ink, fmt)
                .unwrap();
            assert!(!cold3.static_cache_hit && !cold4.static_cache_hit);
            assert!(cold3.draw_calls >= 96 && cold4.draw_calls >= 96);
            let mut frame = scene(SceneKind::First, 0.0);
            frame.backdrop_time_sec = Some(0.5);
            let (_, first) = gpu
                .render_headless_with_format(&frame, 3, ink, fmt)
                .unwrap();
            assert!(!first.static_cache_hit);
            let empty = OverlayScene::new();
            gpu.render_overlay_and_backdrop_headless_with_format(&empty, 1.0, Some(2.0), fmt)
                .unwrap();
            frame.backdrop_time_sec = Some(4.5);
            frame.overlay.push_playhead(cursor);
            let (third, hot3) = gpu
                .render_headless_with_format(&frame, 3, ink, fmt)
                .unwrap();
            let (fourth, hot4) = gpu
                .render_overlay_and_backdrop_headless_with_format(&empty, 1.0, Some(8.25), fmt)
                .unwrap();
            check_pixels(&third, &full3);
            check_pixels(&fourth, &full4);
            let mut changes = 0;
            for y in 8..152 {
                for x in 180..208 {
                    if third.pixel(x, y) != fourth.pixel(x, y) {
                        changes += 1;
                    }
                }
            }
            assert!(
                changes > 200,
                "Tide stopped moving: {changes} changed pixels"
            );
            for hot in [hot3, hot4] {
                assert!(hot.static_cache_hit && hot.blur_passes == 0 && hot.atlas_uploads == 0);
                assert!(
                    (1..=4).contains(&hot.draw_calls),
                    "{fmt:?}: {} draws replayed the foreground",
                    hot.draw_calls
                );
            }
            let (held, timing) = gpu
                .render_overlay_and_backdrop_headless_with_format(&empty, 1.0, Some(8.25), fmt)
                .unwrap();
            assert!(held.pixels_equal(&fourth));
            assert!((1..=2).contains(&timing.draw_calls));
        }
    }

    #[test]
    fn tide_cache_restores_an_opaque_scene_across_target_changes() {
        let Some(ctx) = try_context() else {
            eprintln!("skipping Tide GPU test: no wgpu adapter available");
            return;
        };
        let mut gpu = GpuRenderer::new(Arc::clone(&ctx));
        let mut frame = scene(SceneKind::First, 0.0);
        let ink = Color::rgb(1, 2, 3);
        let empty = OverlayScene::new();
        frame.backdrop_time_sec = Some(1.0);
        gpu.render_headless(&frame, 2, ink).unwrap();
        frame.backdrop_time_sec = Some(2.0);
        gpu.render_headless(&frame, 2, ink).unwrap();
        let (split, warm) = gpu.render_headless(&frame, 2, ink).unwrap();
        assert!(warm.static_cache_hit && warm.draw_calls == 2);
        let full = gpu.render_headless_no_readback(&frame, 2, ink).unwrap();
        assert!(full.static_cache_hit && full.draw_calls >= 96);
        let (plain, held) = gpu.render_headless(&frame, 2, ink).unwrap();
        assert!(held.static_cache_hit && held.draw_calls == 1);
        check_pixels(&split, &plain);
        let srgb = wgpu::TextureFormat::Rgba8UnormSrgb;
        if ctx.supports_render_target_readback(srgb) {
            let (resumed, _) = gpu
                .render_overlay_and_backdrop_headless(&empty, 1.0, Some(3.0))
                .unwrap();
            let (linear, switched) = gpu
                .render_overlay_and_backdrop_headless_with_format(&empty, 1.0, Some(3.0), srgb)
                .unwrap();
            assert!(switched.static_cache_hit && switched.draw_calls >= 96);
            check_pixels(&linear, &resumed);
            let (back, restored) = gpu
                .render_overlay_and_backdrop_headless(&empty, 1.0, Some(3.0))
                .unwrap();
            assert_eq!(restored.draw_calls, 1);
            check_pixels(&back, &resumed);
        }
    }

    #[test]
    fn fixed_time_is_one_draw_and_ineligible_scenes_stay_ordered() {
        let Some(ctx) = try_context() else {
            eprintln!("skipping Tide GPU test: no wgpu adapter available");
            return;
        };
        let mut gpu = GpuRenderer::new(ctx);
        let ink = Color::rgb(249, 156, 16);
        let empty = OverlayScene::new();
        let mut fixed = scene(SceneKind::First, 0.0);
        fixed.backdrop_time_sec = Some(0.0);
        let (cold, _) = gpu.render_headless(&fixed, 1, ink).unwrap();
        let (still, timing) = gpu
            .render_overlay_and_backdrop_headless(&empty, 1.0, Some(0.0))
            .unwrap();
        assert!(still.pixels_equal(&cold) && timing.static_cache_hit);
        assert_eq!(timing.draw_calls, 1);

        for kind in [SceneKind::Underpainted, SceneKind::Blurred] {
            let (reference, _) = gpu.render_headless(&scene(kind, 8.25), 2, ink).unwrap();
            let mut frame = scene(kind, 0.0);
            frame.backdrop_time_sec = Some(0.5);
            gpu.render_headless(&frame, 3, ink).unwrap();
            gpu.render_overlay_and_backdrop_headless(&empty, 1.0, Some(4.5))
                .unwrap();
            let (actual, timing) = gpu
                .render_overlay_and_backdrop_headless(&empty, 1.0, Some(8.25))
                .unwrap();
            check_pixels(&actual, &reference);
            assert!(
                timing.static_cache_hit && timing.draw_calls >= 96,
                "{kind:?}: {timing:?}"
            );
            assert_eq!(timing.blur_passes > 0, matches!(kind, SceneKind::Blurred));
        }
    }
}
