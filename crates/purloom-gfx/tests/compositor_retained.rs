use std::sync::Arc;

use purloom_gfx::{
    rasterize, Backdrop, Bitmap, Color, Command, CpuSkiaBackend, DamagePlan, DamageRegionSet,
    FrameLifecycle, FrameLifecycleError, FrameScene, FrameState, GfxBackend, HighFreqOverlay,
    IRect, Image, ImageFilter, LayerId, LineCapStyle, LineJoinStyle, Mask, OverlayScene, PathData,
    Point, RasterError, Rect, RetainedLayer, RetainedLayerCache, RetainedLayerKey, Scene,
    StrokeStyle, DEFAULT_FULL_REDRAW_THRESHOLD, MAX_DAMAGE_RECTS,
};

const BG: Color = Color::rgb(24, 26, 30);
const PANEL: Color = Color::rgb(42, 46, 54);
const ACCENT: Color = Color::rgb(90, 169, 255);
const METER_LOW: Color = Color::rgb(79, 179, 138);
const METER_HIGH: Color = Color::rgb(239, 106, 95);
const PLAYHEAD: Color = Color::rgb(242, 193, 78);

fn build_sample_base(width: u32, height: u32, scale: f32) -> Scene {
    let mut base = Scene::with_scale(width, height, scale, BG);
    base.push(Command::Rect {
        rect: Rect::new(4.0, 4.0, (width as f32 / scale) - 8.0, 24.0),
        radius: 4.0,
        color: PANEL,
    });
    base.push(Command::Outline {
        rect: Rect::new(
            4.0,
            32.0,
            (width as f32 / scale) - 8.0,
            (height as f32 / scale) - 36.0,
        ),
        radius: 6.0,
        width: 1.0,
        color: Color::rgb(70, 74, 84),
    });
    base
}

/// Builds a realistic opaque-backed DAW track-lane retained layer containing rounded inner clips,
/// translucent highlights, tiled texture, and vector strokes.
fn track_layer(id: u64, bounds: Rect, fill: Color, bar_x: f32) -> RetainedLayer {
    let mask = Arc::new(Mask::new(2, 2, vec![255, 0, 0, 255]).unwrap());
    let commands = vec![
        Command::Rect {
            rect: bounds,
            radius: 0.0,
            color: fill,
        },
        Command::Rect {
            rect: Rect::new(
                bounds.x + 2.0,
                bounds.y + 2.0,
                bounds.width - 4.0,
                bounds.height - 4.0,
            ),
            radius: 4.0,
            color: fill.mix(Color::rgb(255, 255, 255), 0.12),
        },
        Command::Gradient {
            rect: Rect::new(bounds.x + 3.0, bounds.y + 3.0, bounds.width - 6.0, 8.0),
            radius: 2.0,
            top: Color::rgb(255, 255, 255).with_alpha(0.25),
            bottom: Color::TRANSPARENT,
        },
        Command::Tile {
            rect: Rect::new(bounds.x + bar_x, bounds.y + 12.0, 12.0, 6.0),
            mask,
            color: Color::rgb(220, 230, 240),
        },
        Command::Line {
            from: Point::new(bounds.x + 4.0, bounds.y + bounds.height - 3.0),
            to: Point::new(bounds.right() - 4.0, bounds.y + bounds.height - 3.0),
            width: 1.0,
            color: Color::rgb(12, 14, 18),
        },
    ];
    RetainedLayer::from_commands(LayerId(id), bounds, commands)
}

fn assert_pixels_equal(actual: &Image, expected: &Image, label: &str) {
    assert_eq!(
        (actual.width(), actual.height()),
        (expected.width(), expected.height()),
        "{label}: size mismatch"
    );
    if actual.pixels_equal(expected) {
        return;
    }
    let mut count = 0usize;
    let mut max_diff = 0_u8;
    for y in 0..actual.height() {
        for x in 0..actual.width() {
            let pa = actual.pixel(x, y).unwrap();
            let pe = expected.pixel(x, y).unwrap();
            if pa != pe {
                let d = pa
                    .iter()
                    .zip(pe.iter())
                    .map(|(u, v)| u.abs_diff(*v))
                    .max()
                    .unwrap_or(0);
                max_diff = max_diff.max(d);
                if count < 12 {
                    eprintln!("{label} diff at ({x},{y}): actual={pa:?} expected={pe:?}");
                }
                count += 1;
            }
        }
    }
    panic!("{label}: {count} pixels differ (max_diff={max_diff})");
}

fn max_channel_diff(a: &Image, b: &Image) -> u8 {
    assert_eq!((a.width(), a.height()), (b.width(), b.height()));
    let mut max_diff = 0_u8;
    for y in 0..a.height() {
        for x in 0..a.width() {
            let pa = a.pixel(x, y).unwrap();
            let pb = b.pixel(x, y).unwrap();
            for ch in 0..4 {
                max_diff = max_diff.max(pa[ch].abs_diff(pb[ch]));
            }
        }
    }
    max_diff
}

#[test]
fn damage_region_set_coalesces_clamps_and_promotes_threshold() {
    let viewport = Rect::new(0.0, 0.0, 100.0, 100.0);
    let mut set = DamageRegionSet::new();
    assert!((set.threshold() - DEFAULT_FULL_REDRAW_THRESHOLD).abs() < 1e-6);
    assert!(set.is_empty());

    // Disjoint A and C, then bridge B merges all three into a single rect.
    set.add(Rect::new(10.0, 10.0, 10.0, 10.0));
    set.add(Rect::new(30.0, 10.0, 10.0, 10.0));
    assert_eq!(set.rects().len(), 2);
    set.add(Rect::new(20.0, 10.0, 10.0, 10.0));
    assert_eq!(set.rects(), &[Rect::new(10.0, 10.0, 30.0, 10.0)]);
    assert!((set.damaged_area(viewport) - 300.0).abs() < 1e-3);
    assert!((set.coverage_ratio(viewport) - 0.03).abs() < 1e-5);
    assert!(!set.should_promote_full(viewport));

    // Empty, NaN, and completely out-of-bounds rects are ignored / clamped.
    set.add(Rect::ZERO);
    set.add(Rect::new(f32::NAN, 0.0, 10.0, 10.0));
    set.add(Rect::new(150.0, 150.0, 20.0, 20.0));
    set.add(Rect::new(-10.0, 10.0, 15.0, 10.0));
    set.clamp_to(viewport);
    assert_eq!(
        set.rects(),
        &[
            Rect::new(10.0, 10.0, 30.0, 10.0),
            Rect::new(0.0, 10.0, 5.0, 10.0),
        ]
    );
    assert_eq!(
        set.resolve(viewport),
        DamagePlan::Regions(vec![
            Rect::new(10.0, 10.0, 30.0, 10.0),
            Rect::new(0.0, 10.0, 5.0, 10.0),
        ])
    );

    // Pushing coverage over 40% promotes to Full.
    set.add(Rect::new(0.0, 50.0, 100.0, 41.0));
    assert!(set.should_promote_full(viewport));
    assert_eq!(set.resolve(viewport), DamagePlan::Full(viewport));

    // Exceeding MAX_DAMAGE_RECTS collapses cleanly to the bounding box.
    let mut many = DamageRegionSet::with_threshold(0.95);
    for idx in 0..=MAX_DAMAGE_RECTS {
        many.add(Rect::new((idx * 4) as f32, 0.0, 2.0, 2.0));
    }
    assert_eq!(many.rects().len(), 1);
    assert_eq!(
        many.rects()[0],
        Rect::new(0.0, 0.0, (MAX_DAMAGE_RECTS * 4 + 2) as f32, 2.0)
    );

    // Device-pixel conversion respects HiDPI scale and clamps to framebuffer size.
    let mut scaled = DamageRegionSet::new();
    scaled.add(Rect::new(1.25, 2.5, 3.25, 4.0));
    let dev = scaled.to_device((100, 100), 2.0);
    assert_eq!(dev.rects(), &[IRect::new(2, 5, 7, 8)]);
}

#[test]
fn retained_layer_cache_hits_invalidates_and_evicts_lru() {
    let mut cache = RetainedLayerCache::with_limits(2, 1024 * 1024);
    cache.begin_frame();

    let l1 = track_layer(1, Rect::new(0.0, 0.0, 20.0, 20.0), PANEL, 2.0);
    let l2 = track_layer(2, Rect::new(24.0, 0.0, 20.0, 20.0), ACCENT, 2.0);
    let l3 = track_layer(3, Rect::new(48.0, 0.0, 20.0, 20.0), METER_LOW, 2.0);

    let (_, hit) = cache
        .get_or_rasterize_retained(&l1, 1.0, (128, 128), 1, true)
        .unwrap()
        .unwrap();
    assert!(!hit);
    let (_, hit) = cache
        .get_or_rasterize_retained(&l1, 1.0, (128, 128), 1, true)
        .unwrap()
        .unwrap();
    assert!(hit);

    cache.begin_frame();
    let (_, hit) = cache
        .get_or_rasterize_retained(&l2, 1.0, (128, 128), 1, true)
        .unwrap()
        .unwrap();
    assert!(!hit);

    // Touch l1 on frame 3 so l2 becomes least-recently-used.
    cache.begin_frame();
    let (_, hit) = cache
        .get_or_rasterize_retained(&l1, 1.0, (128, 128), 1, true)
        .unwrap()
        .unwrap();
    assert!(hit);

    // Inserting l3 with max_entries = 2 evicts l2 (LRU), preserving l1 and l3.
    let (_, hit) = cache
        .get_or_rasterize_retained(&l3, 1.0, (128, 128), 1, true)
        .unwrap()
        .unwrap();
    assert!(!hit);
    assert_eq!(cache.len(), 2);
    assert_eq!(cache.stats().evictions, 1);

    let key_l1 = RetainedLayerKey::from_layer(&l1, 1.0, 20, 1);
    let key_l2 = RetainedLayerKey::from_layer(&l2, 1.0, 20, 1);
    let key_l3 = RetainedLayerKey::from_layer(&l3, 1.0, 20, 1);
    assert!(cache.peek(&key_l1).is_some());
    assert!(cache.peek(&key_l2).is_none());
    assert!(cache.peek(&key_l3).is_some());

    // Revision change on l1 invalidates stale revision and replaces it.
    let l1_rev2 = track_layer(1, Rect::new(0.0, 0.0, 20.0, 20.0), METER_HIGH, 4.0);
    assert_ne!(l1.content_hash, l1_rev2.content_hash);
    let (_, hit) = cache
        .get_or_rasterize_retained(&l1_rev2, 1.0, (128, 128), 1, true)
        .unwrap()
        .unwrap();
    assert!(!hit);
    assert!(cache.peek(&key_l1).is_none());

    // Theme switch invalidates old theme entries.
    let removed = cache.retain_theme(2);
    assert_eq!(removed, 2);
    assert!(cache.is_empty());
    assert_eq!(cache.total_bytes(), 0);
}

#[test]
fn overlay_compositing_is_pixel_exact_and_skips_static_rebuilds() {
    let mut backend = CpuSkiaBackend::new();
    backend.set_playhead_color(PLAYHEAD);

    let mut frame = FrameScene::new(build_sample_base(160, 120, 1.0));
    frame.push_layer(track_layer(
        1,
        Rect::new(8.0, 36.0, 144.0, 32.0),
        Color::rgb(52, 62, 74),
        6.0,
    ));
    frame.push_layer(track_layer(
        2,
        Rect::new(8.0, 72.0, 144.0, 32.0),
        Color::rgb(64, 56, 70),
        10.0,
    ));

    // Initial present builds base and both retained layers, matching flatten() bit-for-bit.
    backend.present(&frame).unwrap();
    let expected = rasterize(&frame.flatten(PLAYHEAD)).unwrap();
    assert_pixels_equal(backend.image().unwrap(), &expected, "initial present");
    assert_eq!(backend.stats().base_rebuilds, 1);
    assert_eq!(backend.stats().layer_cache_misses, 2);
    assert_eq!(backend.stats().overlay_only_frames, 0);

    // Sweep playhead, meters, and translucent drag ghost across 15 frames via FrameScene.
    for step in 0..15 {
        frame.overlay.clear();
        let x = 16.0 + (step as f32) * 8.0;
        frame.overlay.push_playhead(Rect::new(x, 32.0, 2.0, 80.0));
        frame.overlay.push_meter_bar(
            Rect::new(
                146.0,
                40.0 + (step % 4) as f32 * 4.0,
                4.0,
                24.0 - (step % 4) as f32 * 4.0,
            ),
            if step % 3 == 0 { METER_HIGH } else { METER_LOW },
        );
        frame.overlay.push_ghost(Command::Rect {
            rect: Rect::new(x + 4.0, 44.0, 18.0, 14.0),
            radius: 3.0,
            color: ACCENT.with_alpha(0.4),
        });

        let damage = backend.render(&frame).unwrap();
        assert!(!damage.is_empty());
        assert!(damage.coverage_ratio((160, 120)) < 0.25);

        let expected = rasterize(&frame.flatten(PLAYHEAD)).unwrap();
        assert!(
            backend.image().unwrap().pixels_equal(&expected),
            "pixel mismatch on overlay step {step}"
        );
    }

    let stats = backend.stats();
    assert_eq!(stats.base_rebuilds, 1);
    assert_eq!(stats.layer_cache_misses, 2);
    assert_eq!(stats.overlay_only_frames, 15);
    assert_eq!(stats.layer_cache_hits, 30);

    // Direct OverlayScene::composite_onto and CpuSkiaBackend::present_overlay also stay pixel-exact.
    let mut overlay_scene = OverlayScene::new();
    overlay_scene.push_playhead(Rect::new(52.0, 32.0, 2.0, 80.0), PLAYHEAD);
    overlay_scene.push_meter_bar(Rect::new(146.0, 44.0, 4.0, 20.0), METER_LOW);
    overlay_scene.push_ring(Rect::new(20.0, 42.0, 18.0, 18.0), 0.75, 2.0, ACCENT);
    overlay_scene.push_highlight(
        Rect::new(60.0, 40.0, 24.0, 16.0),
        2.0,
        ACCENT.with_alpha(0.25),
    );

    backend.present_overlay(&overlay_scene).unwrap();
    let mut flat_frame = frame.clone();
    flat_frame.overlay = HighFreqOverlay::new();
    flat_frame
        .overlay
        .push_playhead(Rect::new(52.0, 32.0, 2.0, 80.0));
    flat_frame
        .overlay
        .push_meter_bar(Rect::new(146.0, 44.0, 4.0, 20.0), METER_LOW);
    flat_frame
        .overlay
        .extend_ghosts(overlay_scene.commands.clone());
    let expected = rasterize(&flat_frame.flatten(PLAYHEAD)).unwrap();
    assert!(backend.image().unwrap().pixels_equal(&expected));

    let static_only = {
        let mut s = frame.clone();
        s.overlay.clear();
        rasterize(&s.flatten(PLAYHEAD)).unwrap()
    };
    let direct_overlay = overlay_scene.composite_onto(&static_only, 1.0).unwrap();
    assert!(direct_overlay.pixels_equal(&expected));
}

#[test]
fn compositor_matches_flatten_rasterize_across_randomized_layer_mutations_and_hidpi() {
    let mut seed: u64 = 0x5eed_cafe_1234_5678;
    let mut next_u32 = || -> u32 {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 32) as u32
    };

    for scale in [1.0_f32, 2.0_f32] {
        let (width, height) = if scale == 2.0 { (240, 160) } else { (120, 80) };
        let mut backend = CpuSkiaBackend::new();
        backend.set_playhead_color(PLAYHEAD);

        let mut layers: Vec<RetainedLayer> = vec![
            track_layer(
                1,
                Rect::new(6.0, 32.0, 50.0, 20.0),
                Color::rgb(60, 70, 90),
                4.0,
            ),
            track_layer(
                2,
                Rect::new(40.0, 40.0, 50.0, 20.0),
                Color::rgb(90, 60, 70),
                6.0,
            ),
        ];
        let mut xrgb_buffer = vec![0_u32; (width as usize) * (height as usize)];

        for step in 0..35 {
            let op = next_u32() % 6;
            match op {
                0 => {
                    if let Some(layer) = layers.first_mut() {
                        let r = 40 + (next_u32() % 180) as u8;
                        let g = 40 + (next_u32() % 180) as u8;
                        let b = 40 + (next_u32() % 180) as u8;
                        *layer =
                            track_layer(layer.id.raw(), layer.bounds, Color::rgb(r, g, b), 4.0);
                    }
                }
                1 => {
                    if let Some(layer) = layers.last_mut() {
                        let nx = 6.0 + (next_u32() % 45) as f32;
                        let ny = 30.0 + (next_u32() % 22) as f32;
                        *layer = track_layer(
                            layer.id.raw(),
                            Rect::new(nx, ny, 48.0, 20.0),
                            Color::rgb(70, 110, 90),
                            5.0,
                        );
                    }
                }
                2 => {
                    if layers.len() < 4 {
                        let id = 10 + step as u64;
                        let nx = 8.0 + (next_u32() % 40) as f32;
                        let ny = 32.0 + (next_u32() % 20) as f32;
                        layers.push(track_layer(
                            id,
                            Rect::new(nx, ny, 44.0, 18.0),
                            Color::rgb(100, 90, 60),
                            3.0,
                        ));
                    }
                }
                3 => {
                    if layers.len() > 1 {
                        layers.remove(0);
                    }
                }
                4 => {
                    layers.reverse();
                }
                _ => {}
            }

            let mut frame = FrameScene::new(build_sample_base(width, height, scale));
            frame.layers = layers.clone();
            let px = 10.0 + (next_u32() % 90) as f32;
            frame.overlay.push_playhead(Rect::new(px, 28.0, 2.0, 48.0));
            if step % 2 == 0 {
                frame.overlay.push_meter_bar(
                    Rect::new(108.0, 32.0, 6.0, 10.0 + (next_u32() % 30) as f32),
                    METER_LOW,
                );
            }

            let damage = backend.render(&frame).unwrap();
            let actual = backend.image().unwrap();
            let expected = rasterize(&frame.flatten(PLAYHEAD)).unwrap();
            assert!(
                actual.pixels_equal(&expected),
                "scale={scale} step={step} op={op} pixel divergence"
            );

            // Verify write_xrgb_dirty keeps xrgb_buffer identical to full write_xrgb.
            backend.write_xrgb_dirty(&damage, &mut xrgb_buffer, width as usize);
            let mut full_xrgb = vec![0_u32; xrgb_buffer.len()];
            expected.write_xrgb(&mut full_xrgb);
            assert_eq!(
                xrgb_buffer, full_xrgb,
                "scale={scale} step={step} write_xrgb_dirty diverged"
            );
        }
    }
}

#[test]
fn translucent_rounded_layers_are_incremental_exact_and_within_1lsb_of_single_pass() {
    let mut incremental = CpuSkiaBackend::new();
    incremental.set_playhead_color(PLAYHEAD);

    let rounded_card = |id: u64, x: f32, y: f32, color: Color| {
        let bounds = Rect::new(x, y, 48.0, 28.0);
        RetainedLayer::from_commands(
            LayerId(id),
            bounds,
            vec![Command::Rect {
                rect: bounds,
                radius: 6.0,
                color,
            }],
        )
    };

    let mut frame = FrameScene::new(build_sample_base(120, 90, 1.0));
    frame.push_layer(rounded_card(1, 10.0, 36.0, ACCENT.with_alpha(0.75)));
    frame.push_layer(rounded_card(2, 34.0, 44.0, METER_LOW.with_alpha(0.6)));
    incremental.present(&frame).unwrap();

    // Move card 2 and advance playhead; compare incremental compositor vs cold compositor & flatten.
    frame.layers[1] = rounded_card(2, 50.0, 40.0, METER_HIGH.with_alpha(0.65));
    frame
        .overlay
        .push_playhead(Rect::new(42.0, 32.0, 2.0, 52.0));
    incremental.present(&frame).unwrap();

    let mut cold = CpuSkiaBackend::new();
    cold.set_playhead_color(PLAYHEAD);
    cold.present(&frame).unwrap();
    assert!(incremental
        .image()
        .unwrap()
        .pixels_equal(cold.image().unwrap()));

    let flat = rasterize(&frame.flatten(PLAYHEAD)).unwrap();
    assert!(max_channel_diff(incremental.image().unwrap(), &flat) <= 1);
}

#[test]
fn new_commands_shadow_linear_gradient_path_image_rounded_clip_and_backdrop_blur() {
    let mut scene = Scene::new(100, 80, BG);

    scene.push(Command::Shadow {
        rect: Rect::new(16.0, 16.0, 32.0, 24.0),
        radius: 6.0,
        blur: 4.0,
        spread: 0.0,
        offset: Point::new(0.0, 3.0),
        color: Color::rgba(0, 0, 0, 160),
    });

    scene.push(Command::LinearGradient {
        rect: Rect::new(16.0, 16.0, 32.0, 24.0),
        radius: 6.0,
        from: Point::new(16.0, 28.0),
        to: Point::new(48.0, 28.0),
        stops: Arc::from([
            (0.0, Color::rgb(255, 0, 0)),
            (0.5, Color::rgb(0, 255, 0)),
            (1.0, Color::rgb(0, 0, 255)),
        ]),
    });

    let mut path = PathData::new();
    path.move_to(Point::new(10.0, 60.0)).cubic_to(
        Point::new(30.0, 45.0),
        Point::new(60.0, 75.0),
        Point::new(90.0, 60.0),
    );
    let mut stroke = StrokeStyle::new(2.0, Color::rgb(255, 255, 255));
    stroke.cap = LineCapStyle::Round;
    stroke.join = LineJoinStyle::Round;
    stroke.dash = Some(Arc::from([4.0, 3.0]));
    scene.push(Command::Path {
        path: Arc::new(path),
        fill: None,
        stroke: Some(stroke),
    });

    let bitmap = Arc::new(
        Bitmap::new(
            2,
            2,
            vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
            ],
        )
        .unwrap(),
    );
    scene.push(Command::Image {
        rect: Rect::new(60.0, 10.0, 20.0, 20.0),
        image: bitmap,
        filter: ImageFilter::Nearest,
    });

    scene.push(Command::PushRoundedClip {
        rect: Rect::new(60.0, 40.0, 24.0, 24.0),
        radius: 10.0,
    });
    scene.push(Command::Rect {
        rect: Rect::new(60.0, 40.0, 24.0, 24.0),
        radius: 0.0,
        color: ACCENT,
    });
    scene.push(Command::PopClip);

    let img = rasterize(&scene).unwrap();
    let left_px = img.pixel(18, 28).unwrap();
    let right_px = img.pixel(45, 28).unwrap();
    assert!(left_px[0] > left_px[2]);
    assert!(right_px[2] > right_px[0]);

    let shadow_px = img.pixel(32, 42).unwrap();
    assert!(shadow_px[0] < 24 && shadow_px[1] < 26 && shadow_px[2] < 30);

    assert_eq!(img.pixel(62, 12), Some([255, 0, 0, 255]));
    assert_eq!(img.pixel(77, 12), Some([0, 255, 0, 255]));
    assert_eq!(img.pixel(62, 27), Some([0, 0, 255, 255]));
    assert_eq!(img.pixel(77, 27), Some([255, 255, 255, 255]));

    assert_eq!(img.pixel(60, 40), Some([24, 26, 30, 255]));
    assert_eq!(img.pixel(72, 52), Some([90, 169, 255, 255]));

    // Backdrop blur + group opacity toggling via CpuSkiaBackend (D29 policy).
    let mut blur_scene = Scene::new(40, 40, Color::rgb(0, 0, 0));
    blur_scene.push(Command::Rect {
        rect: Rect::new(0.0, 0.0, 20.0, 40.0),
        radius: 0.0,
        color: Color::rgb(255, 255, 255),
    });
    blur_scene.push(Command::PushLayer {
        bounds: Rect::new(10.0, 0.0, 20.0, 40.0),
        opacity: 0.5,
        backdrop: Some(Backdrop::Blur { radius: 4.0 }),
    });
    blur_scene.push(Command::Rect {
        rect: Rect::new(12.0, 12.0, 16.0, 16.0),
        radius: 0.0,
        color: Color::rgb(0, 0, 255),
    });
    blur_scene.push(Command::PopLayer);

    let mut with_blur = CpuSkiaBackend::new();
    with_blur.set_backdrop_blur_enabled(true);
    with_blur
        .present(&FrameScene::new(blur_scene.clone()))
        .unwrap();

    let mut without_blur = CpuSkiaBackend::new();
    without_blur.set_backdrop_blur_enabled(false);
    without_blur.present(&FrameScene::new(blur_scene)).unwrap();

    assert!(with_blur.image().unwrap().pixel(21, 5).unwrap()[0] > 0);
    assert_eq!(
        without_blur.image().unwrap().pixel(21, 5),
        Some([0, 0, 0, 255])
    );
}

#[test]
fn frame_lifecycle_enforces_ordered_transitions_and_backend_errors() {
    let mut lc = FrameLifecycle::new();
    assert_eq!(lc.current(), None);
    let t = lc.capture();
    assert_eq!(t.state, FrameState::Captured);
    assert!(matches!(
        lc.present(t.frame_id),
        Err(FrameLifecycleError::InvalidTransition {
            from: FrameState::Captured,
            to: FrameState::Presented
        })
    ));
    let t = lc.submit(t.frame_id).unwrap();
    assert_eq!(t.state, FrameState::Submitted);
    let t = lc.present(t.frame_id).unwrap();
    assert_eq!(t.state, FrameState::Presented);
    let t = lc.retire(t.frame_id).unwrap();
    assert_eq!(t.state, FrameState::Retired);
    assert_eq!(lc.retired_count(), 1);

    let mut backend = CpuSkiaBackend::new();
    assert!(matches!(
        backend.present_overlay(&OverlayScene::new()),
        Err(RasterError::Backend(_))
    ));
    assert!(matches!(
        backend.present(&FrameScene::new(Scene::new(0, 10, BG))),
        Err(RasterError::Size)
    ));
}

#[cfg(feature = "wgpu")]
#[test]
fn wgpu_backend_scaffold_reports_unattached_honestly_and_supports_software_staging() {
    use purloom_gfx::{WgpuBackend, WgpuBackendConfig, WgpuSurfaceState};

    let mut frame = FrameScene::new(build_sample_base(64, 48, 1.0));
    frame.push_layer(track_layer(
        7,
        Rect::new(4.0, 32.0, 56.0, 12.0),
        ACCENT,
        2.0,
    ));

    let mut unattached = WgpuBackend::new(WgpuBackendConfig::default());
    assert_eq!(unattached.surface_state(), WgpuSurfaceState::Unattached);
    assert!(matches!(
        unattached.present(&frame),
        Err(RasterError::Backend(_))
    ));
    assert_eq!(unattached.last_upload_plan().viewport, (64, 48));
    assert_eq!(unattached.last_upload_plan().uploaded_layers.len(), 1);

    let mut staged = WgpuBackend::with_software_staging(WgpuBackendConfig::default());
    assert_eq!(staged.surface_state(), WgpuSurfaceState::SoftwareStaged);
    staged.present(&frame).unwrap();
    let expected = rasterize(&frame.flatten(HighFreqOverlay::DEFAULT_PLAYHEAD_COLOR)).unwrap();
    assert!(staged.staged_image().unwrap().pixels_equal(&expected));
}

#[test]
fn overlay_readouts_do_not_count_as_drags_and_share_the_same_occlusion_path() {
    let rect = Rect::new(50.0, 30.0, 20.0, 10.0);
    let readout = Command::Rect {
        rect,
        radius: 0.0,
        color: METER_LOW,
    };
    let preview = Command::Rect {
        rect,
        radius: 0.0,
        color: ACCENT,
    };
    let mut live = HighFreqOverlay::new();
    live.telemetry.push(readout.clone());
    assert!(!live.is_empty());
    assert!(live.drag_ghosts.is_empty());
    assert!(!live.to_overlay_scene(PLAYHEAD).is_empty());
    live.push_ghost(preview.clone());
    let ordered = vec![readout, preview];
    assert_eq!(live.to_commands(PLAYHEAD), ordered);
    let overlays = live.to_overlay_scene(PLAYHEAD);
    assert_eq!(overlays.commands, ordered);
    let cover = [rect.inflate(2.0)];
    assert!(live.occluded(&cover, 1.0).is_empty());
    assert!(overlays.occluded(&cover, 1.0).is_empty());
    live.clear();
    assert!(live.is_empty());
    assert!(live.telemetry.is_empty());
}
