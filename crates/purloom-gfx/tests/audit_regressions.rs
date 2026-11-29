use std::sync::Arc;

use purloom_gfx::{
    rasterize, Backdrop, Color, Command, CpuSkiaBackend, DeviceDamage, FrameScene, HighFreqOverlay,
    IRect, LayerId, LineCapStyle, LineJoinStyle, Mask, OverlayScene, PathData, Point, Rect,
    RetainedLayer, Scene, StrokeStyle,
};

const BG: Color = Color::rgb(18, 22, 28);
const PLAYHEAD: Color = HighFreqOverlay::DEFAULT_PLAYHEAD_COLOR;

fn solid_layer(id: u64, bounds: Rect, color: Color) -> RetainedLayer {
    RetainedLayer::from_commands(
        LayerId(id),
        bounds,
        vec![Command::Rect {
            rect: bounds,
            radius: 0.0,
            color,
        }],
    )
}

#[test]
fn p0_3_mid_frame_cache_eviction_preserves_all_retained_layers() {
    // Test both max_entries eviction (2 entries for 5 layers) and max_bytes eviction (4 KiB).
    for (label, mut backend) in [
        (
            "max_entries",
            CpuSkiaBackend::with_cache_limits(2, 1024 * 1024),
        ),
        ("max_bytes", CpuSkiaBackend::with_cache_limits(64, 4096)),
    ] {
        let mut frame = FrameScene::new(Scene::new(160, 80, BG));
        let colors = [
            Color::rgb(220, 60, 60),
            Color::rgb(60, 200, 90),
            Color::rgb(60, 120, 230),
            Color::rgb(230, 190, 50),
            Color::rgb(190, 80, 220),
        ];
        for (idx, &color) in colors.iter().enumerate() {
            let x = 4.0 + (idx as f32) * 30.0;
            frame.push_layer(solid_layer(
                idx as u64 + 1,
                Rect::new(x, 12.0, 26.0, 52.0),
                color,
            ));
        }

        // Frame 1: mid-frame cache eviction occurs while Loop 1 populates 5 layers.
        backend.render(&frame).unwrap();
        assert!(
            backend.cache().stats().evictions > 0,
            "{label}: expected mid-frame evictions"
        );
        let expected_f1 = rasterize(&frame.flatten(PLAYHEAD)).unwrap();
        assert!(
            backend.image().unwrap().pixels_equal(&expected_f1),
            "{label}: frame 1 dropped evicted retained layers"
        );

        // Frame 2: static-unchanged fast path + moving overlay must still show all 5 layers.
        frame.overlay.push_playhead(Rect::new(40.0, 0.0, 2.0, 80.0));
        backend.render(&frame).unwrap();
        assert_eq!(backend.stats().overlay_only_frames, 1);
        let expected_f2 = rasterize(&frame.flatten(PLAYHEAD)).unwrap();
        assert!(
            backend.image().unwrap().pixels_equal(&expected_f2),
            "{label}: frame 2 overlay fast path lost layers"
        );

        // Frame 3: partial static mutation on only the last layer must still keep earlier layers.
        frame.layers[4] = solid_layer(
            5,
            Rect::new(124.0, 12.0, 26.0, 52.0),
            Color::rgb(255, 255, 255),
        );
        frame.overlay.clear();
        backend.render(&frame).unwrap();
        let expected_f3 = rasterize(&frame.flatten(PLAYHEAD)).unwrap();
        assert!(
            backend.image().unwrap().pixels_equal(&expected_f3),
            "{label}: frame 3 partial static update dropped evicted layers"
        );
    }

    // Two layers in the same frame sharing a LayerId with distinct content hashes must not alias.
    let mut backend = CpuSkiaBackend::new();
    let mut frame = FrameScene::new(Scene::new(80, 40, BG));
    frame.push_layer(solid_layer(
        7,
        Rect::new(4.0, 4.0, 24.0, 24.0),
        Color::rgb(255, 0, 0),
    ));
    frame.push_layer(solid_layer(
        7,
        Rect::new(36.0, 4.0, 24.0, 24.0),
        Color::rgb(0, 255, 0),
    ));
    backend.render(&frame).unwrap();
    let expected = rasterize(&frame.flatten(PLAYHEAD)).unwrap();
    assert!(backend.image().unwrap().pixels_equal(&expected));
}

#[test]
fn p0_4_shadow_clamps_huge_and_extreme_bounds_without_oom_or_panic() {
    // Huge scrolled rect partially overlapping the viewport must match a locally bounded equivalent.
    let mut scrolled = Scene::new(80, 60, Color::rgb(240, 240, 240));
    scrolled.push(Command::Shadow {
        rect: Rect::new(-100_000.0, 10.0, 100_040.0, 30.0),
        radius: 6.0,
        blur: 6.0,
        spread: 0.0,
        offset: Point::new(0.0, 2.0),
        color: Color::rgba(0, 0, 0, 180),
    });
    let mut reference = Scene::new(80, 60, Color::rgb(240, 240, 240));
    reference.push(Command::Shadow {
        rect: Rect::new(-200.0, 10.0, 240.0, 30.0),
        radius: 6.0,
        blur: 6.0,
        spread: 0.0,
        offset: Point::new(0.0, 2.0),
        color: Color::rgba(0, 0, 0, 180),
    });
    let scrolled_img = rasterize(&scrolled).unwrap();
    let reference_img = rasterize(&reference).unwrap();
    assert!(scrolled_img.pixels_equal(&reference_img));

    // Extreme coordinates saturating Rect::to_device to i32::MIN / i32::MAX must not panic or OOM.
    let mut covering = Scene::new(40, 40, Color::rgb(200, 200, 200));
    covering.push(Command::Shadow {
        rect: Rect::new(-1.0e12, -1.0e12, 2.0e12, 2.0e12),
        radius: 8.0,
        blur: 4.0,
        spread: 0.0,
        offset: Point::new(0.0, 0.0),
        color: Color::rgba(0, 0, 0, 128),
    });
    let covering_img = rasterize(&covering).unwrap();
    assert!(covering_img.pixel(20, 20).unwrap()[0] < 150);

    // Off-screen shadows at i32::MIN / i32::MAX must be skipped cleanly without panic.
    let mut offscreen = Scene::new(40, 40, BG);
    offscreen.push(Command::Shadow {
        rect: Rect::new(-2_147_483_648.0, 0.0, 1024.0, 40.0),
        radius: 4.0,
        blur: 4.0,
        spread: 0.0,
        offset: Point::new(0.0, 0.0),
        color: Color::rgb(255, 0, 0),
    });
    offscreen.push(Command::Shadow {
        rect: Rect::new(2_147_483_000.0, 0.0, 1024.0, 40.0),
        radius: 4.0,
        blur: 4.0,
        spread: 0.0,
        offset: Point::new(0.0, 0.0),
        color: Color::rgb(255, 0, 0),
    });
    let offscreen_img = rasterize(&offscreen).unwrap();
    let blank_img = rasterize(&Scene::new(40, 40, BG)).unwrap();
    assert!(offscreen_img.pixels_equal(&blank_img));

    // Extreme coordinates inside an offset RetainedLayer (origin > (0, 0)) exercise
    // push_layer, apply_backdrop_blur, shadow, and mask subtractions against non-zero origin.
    let mask = Arc::new(Mask::new(2, 2, vec![255; 4]).unwrap());
    let layer = RetainedLayer::from_commands(
        LayerId(99),
        Rect::new(20.0, 20.0, 40.0, 40.0),
        vec![
            Command::Shadow {
                rect: Rect::new(-1.0e12, -1.0e12, 2.0e12, 2.0e12),
                radius: 4.0,
                blur: 3.0,
                spread: 0.0,
                offset: Point::new(0.0, 0.0),
                color: Color::rgba(0, 0, 0, 100),
            },
            Command::PushLayer {
                bounds: Rect::new(-1.0e12, -1.0e12, 2.0e12, 2.0e12),
                opacity: 0.5,
                backdrop: Some(Backdrop::Blur { radius: 3.0 }),
            },
            Command::Rect {
                rect: Rect::new(24.0, 24.0, 10.0, 10.0),
                radius: 0.0,
                color: Color::rgb(40, 180, 220),
            },
            Command::PopLayer,
            Command::PushLayer {
                bounds: Rect::new(-2_147_483_648.0, -2_147_483_648.0, 1024.0, 1024.0),
                opacity: 0.5,
                backdrop: Some(Backdrop::Blur { radius: 3.0 }),
            },
            Command::PopLayer,
            Command::Mask {
                x: i32::MIN,
                y: i32::MIN,
                mask,
                color: Color::rgb(255, 255, 255),
            },
        ],
    );
    let mut frame = FrameScene::new(Scene::new(80, 80, BG));
    frame.push_layer(layer);
    let mut backend = CpuSkiaBackend::new();
    backend.render(&frame).unwrap();
    assert_ne!(
        backend.image().unwrap().pixel(28, 28),
        Some([18, 22, 28, 255])
    );
}

#[test]
fn p0_4_write_xrgb_dirty_clamps_narrow_stride_without_row_corruption() {
    let mut scene = Scene::new(10, 4, BG);
    let row_colors = [
        (Color::rgb(0xFF, 0x00, 0x00), 0x00FF_0000_u32),
        (Color::rgb(0x00, 0xFF, 0x00), 0x0000_FF00_u32),
        (Color::rgb(0x00, 0x00, 0xFF), 0x0000_00FF_u32),
        (Color::rgb(0xFF, 0xFF, 0xFF), 0x00FF_FFFF_u32),
    ];
    for (row, &(color, _)) in row_colors.iter().enumerate() {
        scene.push(Command::Rect {
            rect: Rect::new(0.0, row as f32, 10.0, 1.0),
            radius: 0.0,
            color,
        });
    }
    let image = rasterize(&scene).unwrap();

    const SENTINEL: u32 = 0xDEAD_BEEF;
    let stride = 4_usize;
    let mut out = vec![SENTINEL; stride * 4];

    // Damage spans full 10px width on row 0; must write only 4 words in row 0, never row 1+.
    let mut d0 = DeviceDamage::new();
    d0.add(IRect::new(0, 0, 10, 1));
    image.write_xrgb_dirty(&d0, &mut out, stride);
    assert_eq!(&out[0..4], &[row_colors[0].1; 4]);
    assert_eq!(&out[4..16], &[SENTINEL; 12]);

    // Damage completely past stride (x0 >= stride) must be a no-op.
    let mut d_past = DeviceDamage::new();
    d_past.add(IRect::new(6, 0, 4, 4));
    image.write_xrgb_dirty(&d_past, &mut out, stride);
    assert_eq!(&out[0..4], &[row_colors[0].1; 4]);
    assert_eq!(&out[4..16], &[SENTINEL; 12]);

    // Damage starting at x=2 extending past stride must update only columns 2..4 on rows 1..3.
    let mut d_partial = DeviceDamage::new();
    d_partial.add(IRect::new(2, 1, 8, 2));
    image.write_xrgb_dirty(&d_partial, &mut out, stride);
    assert_eq!(
        &out[4..8],
        &[SENTINEL, SENTINEL, row_colors[1].1, row_colors[1].1]
    );
    assert_eq!(
        &out[8..12],
        &[SENTINEL, SENTINEL, row_colors[2].1, row_colors[2].1]
    );
    assert_eq!(&out[12..16], &[SENTINEL; 4]);
}

#[test]
fn p1_12_offscreen_and_zero_opacity_push_layer_do_not_corrupt_origin_pixel() {
    let mut scene = Scene::new(32, 32, BG);
    // Off-screen translucent layer containing commands covering (0, 0) and an unbalanced clip.
    scene.push(Command::PushLayer {
        bounds: Rect::new(100.0, 100.0, 20.0, 20.0),
        opacity: 0.5,
        backdrop: None,
    });
    scene.push(Command::PushClip(Rect::new(24.0, 24.0, 4.0, 4.0)));
    scene.push(Command::Rect {
        rect: Rect::new(0.0, 0.0, 32.0, 32.0),
        radius: 0.0,
        color: Color::rgb(255, 0, 0),
    });
    scene.push(Command::PushLayer {
        bounds: Rect::new(0.0, 0.0, 32.0, 32.0),
        opacity: 0.5,
        backdrop: Some(Backdrop::Blur { radius: 4.0 }),
    });
    scene.push(Command::Rect {
        rect: Rect::new(0.0, 0.0, 32.0, 32.0),
        radius: 0.0,
        color: Color::rgb(0, 0, 255),
    });
    scene.push(Command::PopLayer);
    scene.push(Command::PopLayer);

    // Zero-opacity on-screen layer with backdrop blur must also discard cleanly.
    scene.push(Command::PushLayer {
        bounds: Rect::new(0.0, 0.0, 32.0, 32.0),
        opacity: 0.0,
        backdrop: Some(Backdrop::Blur { radius: 4.0 }),
    });
    scene.push(Command::Rect {
        rect: Rect::new(0.0, 0.0, 32.0, 32.0),
        radius: 0.0,
        color: Color::rgb(255, 255, 0),
    });
    scene.push(Command::PopLayer);

    // Subsequent draw after PopLayer must not be clipped by the discarded layer's unbalanced clip.
    scene.push(Command::Rect {
        rect: Rect::new(10.0, 10.0, 4.0, 4.0),
        radius: 0.0,
        color: Color::rgb(0, 255, 0),
    });

    let img = rasterize(&scene).unwrap();
    assert_eq!(img.pixel(0, 0), Some([18, 22, 28, 255]));
    assert_eq!(img.pixel(1, 1), Some([18, 22, 28, 255]));
    assert_eq!(img.pixel(11, 11), Some([0, 255, 0, 255]));
}

#[test]
fn p2_17_path_damage_covers_sharp_miter_joins_and_diagonal_square_caps() {
    // 1. Acute miter join (1/sin(theta/2) ~ 3.77 < miter_limit 4.0) extends ~18.9px past vertex.
    let mut v_path = PathData::new();
    v_path
        .move_to(Point::new(10.0, 20.0))
        .line_to(Point::new(50.0, 31.0))
        .line_to(Point::new(10.0, 42.0));
    let mut miter_stroke = StrokeStyle::new(10.0, Color::rgb(255, 220, 80));
    miter_stroke.join = LineJoinStyle::Miter;
    miter_stroke.cap = LineCapStyle::Butt;
    let miter_cmd = Command::Path {
        path: Arc::new(v_path),
        fill: None,
        stroke: Some(miter_stroke),
    };
    let miter_bounds = miter_cmd.bounds(1.0).unwrap();
    assert!(
        miter_bounds.right() >= 69.5,
        "miter bounds too tight: {miter_bounds:?}"
    );

    let mut backend = CpuSkiaBackend::new();
    let mut frame = FrameScene::new(Scene::new(100, 80, BG));
    frame.overlay.push_ghost(miter_cmd);
    backend.render(&frame).unwrap();
    // Prove tiny-skia actually painted the miter spike beyond x = 62 (> 50 + stroke_width).
    assert_ne!(
        backend.image().unwrap().pixel(64, 31),
        Some([18, 22, 28, 255]),
        "expected miter spike to paint at x=64"
    );
    // Clear overlay: damage must erase the entire miter spike with zero ghost pixels.
    frame.overlay.clear();
    backend.render(&frame).unwrap();
    let clean = rasterize(&Scene::new(100, 80, BG)).unwrap();
    assert!(
        backend.image().unwrap().pixels_equal(&clean),
        "miter join ghost pixels remained after overlay clear"
    );

    // 2. 45-degree diagonal stroke with Square cap extends (width/2)*sqrt(2) ~ 14.14px past end.
    let mut diag = PathData::new();
    diag.move_to(Point::new(20.0, 20.0))
        .line_to(Point::new(50.0, 50.0));
    let mut square_stroke = StrokeStyle::new(20.0, Color::rgb(80, 200, 255));
    square_stroke.cap = LineCapStyle::Square;
    square_stroke.join = LineJoinStyle::Bevel;
    let square_cmd = Command::Path {
        path: Arc::new(diag),
        fill: None,
        stroke: Some(square_stroke),
    };
    let square_bounds = square_cmd.bounds(1.0).unwrap();
    assert!(
        square_bounds.right() >= 50.0 + 10.0 * std::f32::consts::SQRT_2 - 1e-3,
        "square cap bounds too tight: {square_bounds:?}"
    );

    frame.overlay.push_ghost(square_cmd);
    backend.render(&frame).unwrap();
    // Prove square cap corner actually painted past x = 61 (> 50 + width/2).
    assert_ne!(
        backend.image().unwrap().pixel(62, 50),
        Some([18, 22, 28, 255]),
        "expected 45-degree square cap corner to paint at x=62"
    );
    frame.overlay.clear();
    backend.render(&frame).unwrap();
    assert!(
        backend.image().unwrap().pixels_equal(&clean),
        "square cap ghost pixels remained after overlay clear"
    );
}

#[test]
fn p2_17_aa_pad_scales_correctly_below_unity_scale() {
    let mut overlay = OverlayScene::new();
    overlay.push_playhead(Rect::new(40.0, 40.0, 20.0, 20.0), PLAYHEAD);
    let damage = overlay.damage_region(0.25);
    assert_eq!(damage.rects().len(), 1);
    let r = damage.rects()[0];
    // 1.5 device px at scale 0.25 equals 6.0 logical px on each side.
    assert!((r.x - 34.0).abs() < 1e-4, "expected x=34.0, got {r:?}");
    assert!((r.y - 34.0).abs() < 1e-4, "expected y=34.0, got {r:?}");
    assert!(
        (r.right() - 66.0).abs() < 1e-4,
        "expected right=66.0, got {r:?}"
    );
    assert!(
        (r.bottom() - 66.0).abs() < 1e-4,
        "expected bottom=66.0, got {r:?}"
    );

    // End-to-end compositor check at sub-unity scales (0.5 and 0.25) with subpixel layer & overlay.
    for scale in [0.5_f32, 0.25_f32] {
        let mut incremental = CpuSkiaBackend::new();
        let mut frame = FrameScene::new(Scene::with_scale(80, 60, scale, BG));
        frame.push_layer(solid_layer(
            1,
            Rect::new(20.5, 20.5, 40.0, 30.0),
            Color::rgb(200, 90, 90),
        ));
        frame
            .overlay
            .push_playhead(Rect::new(30.5, 10.0, 2.0, 80.0));
        incremental.render(&frame).unwrap();

        // Move both the retained layer and the overlay to a new subpixel position;
        // incremental output must match a cold compositor bit-for-bit (zero AA ghost fringes).
        frame.layers[0] = solid_layer(
            1,
            Rect::new(80.5, 40.5, 40.0, 30.0),
            Color::rgb(90, 200, 120),
        );
        frame.overlay.clear();
        frame
            .overlay
            .push_playhead(Rect::new(90.5, 10.0, 2.0, 80.0));
        incremental.render(&frame).unwrap();

        let mut cold = CpuSkiaBackend::new();
        cold.render(&frame).unwrap();
        assert!(
            incremental
                .image()
                .unwrap()
                .pixels_equal(cold.image().unwrap()),
            "scale={scale}: incremental sub-unity update diverged from cold compositor"
        );

        let flat = rasterize(&frame.flatten(PLAYHEAD)).unwrap();
        let actual = incremental.image().unwrap();
        let mut max_diff = 0_u8;
        for y in 0..actual.height() {
            for x in 0..actual.width() {
                let pa = actual.pixel(x, y).unwrap();
                let pb = flat.pixel(x, y).unwrap();
                for ch in 0..4 {
                    max_diff = max_diff.max(pa[ch].abs_diff(pb[ch]));
                }
            }
        }
        assert!(
            max_diff <= 1,
            "scale={scale}: diverged from flatten by {max_diff} LSB"
        );
    }
}

#[test]
fn p2_17_partial_damage_backdrop_blur_matches_full_rasterize_without_double_blur() {
    let build_scene = |indicator_color: Color, corner_color: Color| {
        let mut base = Scene::new(120, 80, BG);
        // High-contrast vertical split behind the frosted panel.
        base.push(Command::Rect {
            rect: Rect::new(0.0, 0.0, 32.0, 80.0),
            radius: 0.0,
            color: Color::rgb(220, 40, 40),
        });
        base.push(Command::Rect {
            rect: Rect::new(32.0, 0.0, 88.0, 80.0),
            radius: 0.0,
            color: Color::rgb(30, 80, 200),
        });
        // Small animated indicator behind the blur layer.
        base.push(Command::Rect {
            rect: Rect::new(24.0, 24.0, 12.0, 12.0),
            radius: 0.0,
            color: indicator_color,
        });
        // Frosted glass layer (24x32 = 8% of viewport, well below 40% promotion threshold).
        base.push(Command::PushLayer {
            bounds: Rect::new(20.0, 16.0, 24.0, 32.0),
            opacity: 0.85,
            backdrop: Some(Backdrop::Blur { radius: 4.0 }),
        });
        base.push(Command::Rect {
            rect: Rect::new(20.0, 16.0, 24.0, 32.0),
            radius: 4.0,
            color: Color::rgba(255, 255, 255, 64),
        });
        base.push(Command::PopLayer);
        // Unrelated indicator far outside the blur layer.
        base.push(Command::Rect {
            rect: Rect::new(96.0, 60.0, 10.0, 10.0),
            radius: 0.0,
            color: corner_color,
        });
        FrameScene::new(base)
    };

    let mut backend = CpuSkiaBackend::new();

    // Frame 1: cold render.
    let f1 = build_scene(Color::rgb(40, 220, 80), Color::rgb(120, 120, 120));
    backend.render(&f1).unwrap();
    assert!(backend
        .image()
        .unwrap()
        .pixels_equal(&rasterize(&f1.flatten(PLAYHEAD)).unwrap()));

    // Frame 2: partial dirty rect strictly inside the blur panel -> must expand to full blur
    // panel, stay partial overall, and match cold full rasterize bit-for-bit (no double blur).
    let mut f2 = build_scene(Color::rgb(240, 220, 40), Color::rgb(120, 120, 120));
    f2.mark_dirty(Rect::new(24.0, 24.0, 12.0, 12.0));
    let dmg2 = backend.render(&f2).unwrap();
    assert!(!dmg2.is_full((120, 80)), "expected partial damage update");
    assert!(
        backend
            .image()
            .unwrap()
            .pixels_equal(&rasterize(&f2.flatten(PLAYHEAD)).unwrap()),
        "frame 2 partial backdrop blur diverged from full rasterize"
    );

    // Frame 3: second consecutive partial edit inside the blur panel must also avoid double-blur.
    let mut f3 = build_scene(Color::rgb(255, 80, 200), Color::rgb(120, 120, 120));
    f3.mark_dirty(Rect::new(24.0, 24.0, 12.0, 12.0));
    let dmg3 = backend.render(&f3).unwrap();
    assert!(!dmg3.is_full((120, 80)));
    assert!(
        backend
            .image()
            .unwrap()
            .pixels_equal(&rasterize(&f3.flatten(PLAYHEAD)).unwrap()),
        "frame 3 partial backdrop blur diverged from full rasterize"
    );

    // Frame 4: partial edit completely outside the blur panel must stay localized and bit-exact.
    let mut f4 = build_scene(Color::rgb(255, 80, 200), Color::rgb(20, 240, 240));
    f4.mark_dirty(Rect::new(96.0, 60.0, 10.0, 10.0));
    let dmg4 = backend.render(&f4).unwrap();
    assert!(!dmg4.is_full((120, 80)));
    assert_eq!(dmg4.rects(), &[IRect::new(96, 60, 10, 10)]);
    assert!(
        backend
            .image()
            .unwrap()
            .pixels_equal(&rasterize(&f4.flatten(PLAYHEAD)).unwrap()),
        "frame 4 outside-blur partial update diverged from full rasterize"
    );
}
