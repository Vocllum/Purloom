use std::time::{Duration, Instant};

use purloom_gfx::{
    rasterize, Color, Command, CpuSkiaBackend, FrameScene, HighFreqOverlay, Image, LayerId,
    OverlayScene, Point, Rect, RetainedLayer, Scene,
};

const WIDTH: u32 = 1920;
const HEIGHT: u32 = 1080;
const SCALE: f32 = 1.0;
const TRACK_COUNT: usize = 64;
const TRACK_HEIGHT: f32 = 10.0;
const HEADER_WIDTH: f32 = 240.0;
const ARRANGEMENT_TOP: f32 = 76.0;
const ARRANGEMENT_HEIGHT: f32 = TRACK_COUNT as f32 * TRACK_HEIGHT; // 640.0 -> y = 76..716
const MIXER_TOP: f32 = 716.0;
const MIXER_HEIGHT: f32 = 240.0; // y = 716..956
const RACK_TOP: f32 = 956.0;
const RACK_HEIGHT: f32 = 124.0; // y = 956..1080
const MOD_RING_COUNT: usize = 16;

const THEME_DAY: u64 = 1;
const THEME_NIGHT: u64 = 2;

#[derive(Clone, Copy)]
struct Palette {
    bg: Color,
    chrome: Color,
    surface: Color,
    surface_alt: Color,
    border: Color,
    accent: Color,
    clip_a: Color,
    clip_b: Color,
    playhead: Color,
    meter_low: Color,
    meter_mid: Color,
    meter_peak: Color,
    mod_ring: Color,
}

const DAY_PALETTE: Palette = Palette {
    bg: Color::rgb(232, 229, 222),
    chrome: Color::rgb(246, 244, 238),
    surface: Color::rgb(252, 251, 248),
    surface_alt: Color::rgb(242, 240, 234),
    border: Color::rgb(206, 201, 191),
    accent: Color::rgb(68, 139, 203),
    clip_a: Color::rgb(82, 148, 210),
    clip_b: Color::rgb(95, 168, 132),
    playhead: Color::rgb(160, 122, 42),
    meter_low: Color::rgb(79, 179, 138),
    meter_mid: Color::rgb(228, 178, 68),
    meter_peak: Color::rgb(225, 88, 78),
    mod_ring: Color::rgb(68, 139, 203),
};

const NIGHT_PALETTE: Palette = Palette {
    bg: Color::rgb(22, 24, 28),
    chrome: Color::rgb(32, 35, 42),
    surface: Color::rgb(38, 42, 50),
    surface_alt: Color::rgb(30, 34, 41),
    border: Color::rgb(58, 63, 74),
    accent: Color::rgb(92, 168, 245),
    clip_a: Color::rgb(74, 132, 198),
    clip_b: Color::rgb(72, 152, 122),
    playhead: Color::rgb(242, 193, 78),
    meter_low: Color::rgb(72, 196, 142),
    meter_mid: Color::rgb(238, 186, 72),
    meter_peak: Color::rgb(240, 96, 86),
    mod_ring: Color::rgb(122, 192, 255),
};

fn build_daw_base(palette: Palette, transport_tick: u32) -> Scene {
    let mut base = Scene::with_scale(WIDTH, HEIGHT, SCALE, palette.bg);
    // Transport chrome bar.
    base.push(Command::Rect {
        rect: Rect::new(0.0, 0.0, WIDTH as f32, 48.0),
        radius: 0.0,
        color: palette.chrome,
    });
    base.push(Command::Rect {
        rect: Rect::new(16.0, 10.0, 200.0, 28.0),
        radius: 4.0,
        color: palette.surface,
    });
    // Subtle moving beat LED in transport bar when transport_tick changes.
    let led_x = 24.0 + (transport_tick % 8) as f32 * 22.0;
    base.push(Command::Rect {
        rect: Rect::new(led_x, 16.0, 14.0, 16.0),
        radius: 2.0,
        color: palette.accent,
    });

    // Arrangement bar ruler.
    base.push(Command::Rect {
        rect: Rect::new(HEADER_WIDTH, 48.0, WIDTH as f32 - HEADER_WIDTH, 28.0),
        radius: 0.0,
        color: palette.surface_alt,
    });
    for bar in 0..32 {
        let bx = HEADER_WIDTH + bar as f32 * 52.5;
        base.push(Command::Line {
            from: Point::new(bx, 52.0),
            to: Point::new(bx, 76.0),
            width: 1.0,
            color: palette.border,
        });
    }

    // Pane dividers.
    base.push(Command::Line {
        from: Point::new(0.0, MIXER_TOP),
        to: Point::new(WIDTH as f32, MIXER_TOP),
        width: 1.0,
        color: palette.border,
    });
    base.push(Command::Line {
        from: Point::new(0.0, RACK_TOP),
        to: Point::new(WIDTH as f32, RACK_TOP),
        width: 1.0,
        color: palette.border,
    });
    base
}

fn build_header_band(band: usize, palette: Palette) -> RetainedLayer {
    let tracks_per_band = 8;
    let first_track = band * tracks_per_band;
    let y0 = ARRANGEMENT_TOP + first_track as f32 * TRACK_HEIGHT;
    let bounds = Rect::new(0.0, y0, HEADER_WIDTH, tracks_per_band as f32 * TRACK_HEIGHT);
    let mut cmds = Vec::with_capacity(tracks_per_band * 5 + 1);
    cmds.push(Command::Rect {
        rect: bounds,
        radius: 0.0,
        color: palette.chrome,
    });
    for offset in 0..tracks_per_band {
        let track = first_track + offset;
        let ty = y0 + offset as f32 * TRACK_HEIGHT;
        let stripe_color = if track % 2 == 0 {
            palette.clip_a
        } else {
            palette.clip_b
        };
        cmds.push(Command::Rect {
            rect: Rect::new(2.0, ty + 1.0, 4.0, TRACK_HEIGHT - 2.0),
            radius: 0.0,
            color: stripe_color,
        });
        cmds.push(Command::Rect {
            rect: Rect::new(10.0, ty + 1.0, 140.0, TRACK_HEIGHT - 2.0),
            radius: 2.0,
            color: if track % 2 == 0 {
                palette.surface
            } else {
                palette.surface_alt
            },
        });
        // Mute / Solo / Arm micro-buttons.
        cmds.push(Command::Rect {
            rect: Rect::new(158.0, ty + 2.0, 18.0, TRACK_HEIGHT - 4.0),
            radius: 1.5,
            color: palette.border,
        });
        cmds.push(Command::Rect {
            rect: Rect::new(180.0, ty + 2.0, 18.0, TRACK_HEIGHT - 4.0),
            radius: 1.5,
            color: palette.border,
        });
        cmds.push(Command::Rect {
            rect: Rect::new(202.0, ty + 2.0, 18.0, TRACK_HEIGHT - 4.0),
            radius: 1.5,
            color: stripe_color.mix(palette.surface, 0.5),
        });
    }
    RetainedLayer::from_commands(LayerId(100 + band as u64), bounds, cmds)
}

fn build_arrangement_band(band: usize, palette: Palette, clip_shift_x: f32) -> RetainedLayer {
    let tracks_per_band = 4;
    let first_track = band * tracks_per_band;
    let y0 = ARRANGEMENT_TOP + first_track as f32 * TRACK_HEIGHT;
    let lane_w = WIDTH as f32 - HEADER_WIDTH;
    let bounds = Rect::new(
        HEADER_WIDTH,
        y0,
        lane_w,
        tracks_per_band as f32 * TRACK_HEIGHT,
    );
    let mut cmds = Vec::with_capacity(tracks_per_band * 18 + 1);
    cmds.push(Command::Rect {
        rect: bounds,
        radius: 0.0,
        color: palette.surface,
    });
    for offset in 0..tracks_per_band {
        let track = first_track + offset;
        let ty = y0 + offset as f32 * TRACK_HEIGHT;
        if track % 2 == 1 {
            cmds.push(Command::Rect {
                rect: Rect::new(HEADER_WIDTH, ty, lane_w, TRACK_HEIGHT),
                radius: 0.0,
                color: palette.surface_alt,
            });
        }
        let clip_color = if track % 3 == 0 {
            palette.clip_a
        } else {
            palette.clip_b
        };
        // 7 visible clips per track -> 64 * 7 = 448 visible clips across 1080p arrangement.
        for clip_idx in 0..7 {
            let phase = ((track * 17 + clip_idx * 29) % 40) as f32;
            let cx = HEADER_WIDTH + 8.0 + clip_idx as f32 * 234.0 + phase + clip_shift_x;
            let cw = (176.0 - (phase * 0.6)).max(64.0);
            if cx + cw > WIDTH as f32 - 4.0 {
                continue;
            }
            cmds.push(Command::Rect {
                rect: Rect::new(cx, ty + 1.0, cw, TRACK_HEIGHT - 2.0),
                radius: 2.0,
                color: clip_color.mix(palette.surface, 0.25),
            });
            cmds.push(Command::Line {
                from: Point::new(cx + 3.0, ty + TRACK_HEIGHT * 0.5),
                to: Point::new(cx + cw - 3.0, ty + TRACK_HEIGHT * 0.5),
                width: 1.0,
                color: clip_color,
            });
        }
    }
    RetainedLayer::from_commands(LayerId(200 + band as u64), bounds, cmds)
}

fn build_mixer_half(half: usize, palette: Palette) -> RetainedLayer {
    let half_w = WIDTH as f32 * 0.5;
    let x0 = half as f32 * half_w;
    let bounds = Rect::new(x0, MIXER_TOP, half_w, MIXER_HEIGHT);
    let mut cmds = Vec::with_capacity(32 * 6 + 1);
    cmds.push(Command::Rect {
        rect: bounds,
        radius: 0.0,
        color: palette.chrome,
    });
    let start_ch = half * 32;
    for ch_offset in 0..32 {
        let ch = start_ch + ch_offset;
        let sx = 64.0 + ch as f32 * 28.0;
        // Channel strip backdrop.
        cmds.push(Command::Rect {
            rect: Rect::new(sx, MIXER_TOP + 8.0, 24.0, MIXER_HEIGHT - 16.0),
            radius: 3.0,
            color: palette.surface,
        });
        // Static stereo meter trough (L & R).
        cmds.push(Command::Rect {
            rect: Rect::new(sx + 4.0, MIXER_TOP + 22.0, 5.0, 148.0),
            radius: 0.0,
            color: palette.bg,
        });
        cmds.push(Command::Rect {
            rect: Rect::new(sx + 11.0, MIXER_TOP + 22.0, 5.0, 148.0),
            radius: 0.0,
            color: palette.bg,
        });
        // Fader slot and cap.
        cmds.push(Command::Rect {
            rect: Rect::new(sx + 19.0, MIXER_TOP + 24.0, 2.0, 144.0),
            radius: 0.0,
            color: palette.border,
        });
        let cap_y = MIXER_TOP + 54.0 + ((ch * 13) % 88) as f32;
        cmds.push(Command::Rect {
            rect: Rect::new(sx + 16.0, cap_y, 7.0, 12.0),
            radius: 1.5,
            color: palette.accent,
        });
    }
    RetainedLayer::from_commands(LayerId(300 + half as u64), bounds, cmds)
}

fn build_device_rack_half(half: usize, palette: Palette, knob_accent: Color) -> RetainedLayer {
    let half_w = WIDTH as f32 * 0.5;
    let x0 = half as f32 * half_w;
    let bounds = Rect::new(x0, RACK_TOP, half_w, RACK_HEIGHT);
    let mut cmds = Vec::with_capacity(8 * 5 + 3);
    cmds.push(Command::Rect {
        rect: bounds,
        radius: 0.0,
        color: palette.surface_alt,
    });
    // Two device panels per half -> 4 devices, 4 knobs each = 16 knobs total.
    for dev in 0..2 {
        let px = x0 + 16.0 + dev as f32 * 468.0;
        cmds.push(Command::Rect {
            rect: Rect::new(px, RACK_TOP + 10.0, 452.0, RACK_HEIGHT - 20.0),
            radius: 6.0,
            color: palette.surface,
        });
        cmds.push(Command::Outline {
            rect: Rect::new(px, RACK_TOP + 10.0, 452.0, RACK_HEIGHT - 20.0),
            radius: 6.0,
            width: 1.0,
            color: palette.border,
        });
        for k in 0..4 {
            let knob_idx = half * 8 + dev * 4 + k;
            let cx = px + 60.0 + k as f32 * 110.0;
            let cy = RACK_TOP + 62.0;
            cmds.push(Command::Circle {
                center: Point::new(cx, cy),
                radius: 20.0,
                color: palette.chrome,
            });
            cmds.push(Command::Circle {
                center: Point::new(cx, cy),
                radius: 14.0,
                color: palette.bg,
            });
            let angle = -2.2 + ((knob_idx * 37) % 100) as f32 * 0.044;
            cmds.push(Command::Line {
                from: Point::new(cx, cy),
                to: Point::new(cx + angle.cos() * 12.0, cy + angle.sin() * 12.0),
                width: 2.0,
                color: knob_accent,
            });
        }
    }
    RetainedLayer::from_commands(LayerId(400 + half as u64), bounds, cmds)
}

fn build_daw_frame(palette: Palette) -> FrameScene {
    let mut frame = FrameScene::new(build_daw_base(palette, 0));
    for band in 0..8 {
        frame.push_layer(build_header_band(band, palette));
    }
    for band in 0..16 {
        frame.push_layer(build_arrangement_band(band, palette, 0.0));
    }
    for half in 0..2 {
        frame.push_layer(build_mixer_half(half, palette));
    }
    for half in 0..2 {
        frame.push_layer(build_device_rack_half(half, palette, palette.accent));
    }
    frame
}

fn build_playback_overlay(step: usize, palette: Palette) -> OverlayScene {
    let mut overlay = OverlayScene::new();

    // 1. Playhead sweeping smoothly across the arrangement pane.
    let playhead_x =
        HEADER_WIDTH + 6.0 + ((step as f32) * 11.5) % (WIDTH as f32 - HEADER_WIDTH - 12.0);
    overlay.push_playhead(
        Rect::new(playhead_x, 48.0, 2.0, ARRANGEMENT_HEIGHT + 28.0),
        palette.playhead,
    );

    // 2. 64 stereo meters (128 bars) in the mixer dock.
    let meter_bottom = MIXER_TOP + 170.0;
    for ch in 0..TRACK_COUNT {
        let sx = 64.0 + ch as f32 * 28.0;
        let phase_l = ((step * 7 + ch * 19) % 100) as f32 / 100.0;
        let phase_r = ((step * 9 + ch * 23 + 13) % 100) as f32 / 100.0;
        let h_l = 8.0 + (phase_l * 136.0);
        let h_r = 8.0 + (phase_r * 136.0);
        let color_for = |h: f32| {
            if h > 122.0 {
                palette.meter_peak
            } else if h > 92.0 {
                palette.meter_mid
            } else {
                palette.meter_low
            }
        };
        overlay.push_meter_bar(
            Rect::new(sx + 4.0, meter_bottom - h_l, 5.0, h_l),
            color_for(h_l),
        );
        overlay.push_meter_bar(
            Rect::new(sx + 11.0, meter_bottom - h_r, 5.0, h_r),
            color_for(h_r),
        );
    }

    // 3. 16 modulation rings around the 16 device rack knobs.
    for ring in 0..MOD_RING_COUNT {
        let half = ring / 8;
        let in_half = ring % 8;
        let dev = in_half / 4;
        let k = in_half % 4;
        let half_w = WIDTH as f32 * 0.5;
        let x0 = half as f32 * half_w;
        let px = x0 + 16.0 + dev as f32 * 468.0;
        let cx = px + 60.0 + k as f32 * 110.0;
        let cy = RACK_TOP + 62.0;
        let frac = 0.15 + (((step * 5 + ring * 17) % 85) as f32 / 100.0);
        overlay.push_ring(
            Rect::new(cx - 24.0, cy - 24.0, 48.0, 48.0),
            frac,
            3.0,
            palette.mod_ring,
        );
    }

    overlay
}

fn overlay_to_high_freq(overlay: &OverlayScene) -> HighFreqOverlay {
    let mut hf = HighFreqOverlay::new();
    for &(rect, _) in &overlay.playheads {
        hf.push_playhead(rect);
    }
    for &(rect, color) in &overlay.meter_bars {
        hf.push_meter_bar(rect, color);
    }
    hf.extend_ghosts(overlay.commands.iter().cloned());
    hf
}

fn summarize_us(samples: &[Duration]) -> (f64, f64, f64, f64) {
    let mut micros: Vec<f64> = samples
        .iter()
        .map(|d| d.as_secs_f64() * 1_000_000.0)
        .collect();
    micros.sort_by(|a, b| a.total_cmp(b));
    let mean = micros.iter().sum::<f64>() / micros.len().max(1) as f64;
    let p50 = micros[micros.len() / 2];
    let p95 = micros[((micros.len() as f64 * 0.95) as usize).min(micros.len() - 1)];
    let max = *micros.last().unwrap_or(&0.0);
    (mean, p50, p95, max)
}

fn assert_pixels_identical(actual: &Image, expected: &Image, label: &str) {
    assert_eq!(
        (actual.width(), actual.height()),
        (expected.width(), expected.height()),
        "{label}: dimension mismatch"
    );
    if actual.pixels_equal(expected) {
        return;
    }
    let mut diffs = 0usize;
    for y in 0..actual.height() {
        for x in 0..actual.width() {
            let pa = actual.pixel(x, y).unwrap();
            let pe = expected.pixel(x, y).unwrap();
            if pa != pe {
                if diffs < 8 {
                    eprintln!("{label} pixel diff at ({x},{y}): actual={pa:?} expected={pe:?}");
                }
                diffs += 1;
            }
        }
    }
    panic!("{label}: {diffs} pixels diverged");
}

#[test]
fn overlay_present_1080p_stays_within_budget_and_is_pixel_exact() {
    let palette = DAY_PALETTE;
    let mut backend = CpuSkiaBackend::new();
    backend.set_theme_id(THEME_DAY);
    backend.set_playhead_color(palette.playhead);

    let frame = build_daw_frame(palette);
    assert_eq!(frame.layers.len(), 28);

    // Cold initial full render.
    let cold_start = Instant::now();
    backend.render(&frame).unwrap();
    let cold_ms = cold_start.elapsed().as_secs_f64() * 1_000.0;
    assert_eq!(backend.stats().base_rebuilds, 1);
    assert_eq!(backend.stats().layer_cache_misses, 28);

    // Warm up overlay pipeline for 10 frames.
    for step in 0..10 {
        let overlay = build_playback_overlay(step, palette);
        backend.present_overlay(&overlay).unwrap();
    }

    let stats_before = backend.stats();
    let measured_frames = 120usize;
    let mut samples = Vec::with_capacity(measured_frames);
    let mut max_damage_ratio = 0.0_f64;
    let mut sum_damage_ratio = 0.0_f64;
    let mut final_overlay = OverlayScene::new();

    for i in 0..measured_frames {
        let step = 10 + i;
        let overlay = build_playback_overlay(step, palette);
        let t0 = Instant::now();
        let damage = backend.present_overlay(&overlay).unwrap();
        let dt = t0.elapsed();
        samples.push(dt);
        let ratio = damage.coverage_ratio((WIDTH, HEIGHT));
        max_damage_ratio = max_damage_ratio.max(ratio);
        sum_damage_ratio += ratio;
        if i + 1 == measured_frames {
            final_overlay = overlay;
        }
    }

    let stats_after = backend.stats();
    let delta_base_rebuilds = stats_after.base_rebuilds - stats_before.base_rebuilds;
    let delta_overlay_frames = stats_after.overlay_only_frames - stats_before.overlay_only_frames;
    let delta_full_promotions = stats_after.full_promotions - stats_before.full_promotions;
    let delta_partial_updates = stats_after.partial_updates - stats_before.partial_updates;
    let (mean_us, p50_us, p95_us, max_us) = summarize_us(&samples);
    let mean_ms = mean_us / 1_000.0;
    let mean_damage_pct = (sum_damage_ratio / measured_frames as f64) * 100.0;
    let max_damage_pct = max_damage_ratio * 100.0;
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };

    println!(
        "[perf_1080p_budget:{profile}] overlay_120f: cold_full={cold_ms:.3}ms | \
         mean={mean_ms:.3}ms p50={:.3}ms p95={:.3}ms max={:.3}ms | \
         damage mean={mean_damage_pct:.2}% max={max_damage_pct:.2}% | \
         base_rebuilds_delta={delta_base_rebuilds} partial={delta_partial_updates} full_promo={delta_full_promotions}",
        p50_us / 1_000.0,
        p95_us / 1_000.0,
        max_us / 1_000.0,
    );

    assert_eq!(
        delta_base_rebuilds, 0,
        "overlay-only playback must never rebuild base"
    );
    assert_eq!(delta_overlay_frames, measured_frames as u64);
    assert_eq!(
        delta_full_promotions, 0,
        "1080p playhead + 64 stereo meters + 16 mod rings must not promote to full redraw"
    );
    assert_eq!(delta_partial_updates, measured_frames as u64);
    assert!(
        max_damage_ratio <= 0.28,
        "bounded overlay damage ratio exceeded 28%: {max_damage_pct:.2}%"
    );

    #[cfg(not(debug_assertions))]
    assert!(
        mean_ms < 2.0,
        "release 1080p overlay mean frame time exceeded 2.0 ms budget: {mean_ms:.3} ms"
    );
    #[cfg(debug_assertions)]
    assert!(
        mean_ms < 45.0,
        "debug 1080p overlay mean frame time exceeded 45.0 ms sanity bound: {mean_ms:.3} ms"
    );

    // Strict determinism: final dirty-rect present must be pixel-identical to fresh full render
    // AND flattened reference rasterize().
    let mut reference_frame = frame.clone();
    reference_frame.overlay = overlay_to_high_freq(&final_overlay);

    let mut cold_backend = CpuSkiaBackend::new();
    cold_backend.set_theme_id(THEME_DAY);
    cold_backend.set_playhead_color(palette.playhead);
    cold_backend.render(&reference_frame).unwrap();

    assert_pixels_identical(
        backend.image().unwrap(),
        cold_backend.image().unwrap(),
        "1080p overlay dirty-rect vs cold compositor",
    );

    let flat_expected = rasterize(&reference_frame.flatten(palette.playhead)).unwrap();
    assert_pixels_identical(
        backend.image().unwrap(),
        &flat_expected,
        "1080p overlay dirty-rect vs flatten rasterize",
    );
}

#[test]
fn single_pane_dirty_redraw_vs_theme_switch_and_cache_hit_rate() {
    let mut backend = CpuSkiaBackend::new();
    backend.set_theme_id(THEME_DAY);
    backend.set_playhead_color(DAY_PALETTE.playhead);

    let mut frame = build_daw_frame(DAY_PALETTE);
    let mut xrgb_dirty_buf = vec![0_u32; (WIDTH as usize) * (HEIGHT as usize)];

    // Initial cold build.
    let init_damage = backend.render(&frame).unwrap();
    backend.write_xrgb_dirty(&init_damage, &mut xrgb_dirty_buf, WIDTH as usize);

    // 1. Steady playback via FrameScene (120 frames, static base + layers unchanged, overlay moving):
    // verifies RetainedLayerCache hit rate > 95%.
    let steady_frames = 120usize;
    let mut steady_samples = Vec::with_capacity(steady_frames);
    let cache_before_steady = backend.cache().stats();
    for step in 0..steady_frames {
        let overlay = build_playback_overlay(step, DAY_PALETTE);
        frame.overlay = overlay_to_high_freq(&overlay);
        let t0 = Instant::now();
        let damage = backend.render(&frame).unwrap();
        steady_samples.push(t0.elapsed());
        backend.write_xrgb_dirty(&damage, &mut xrgb_dirty_buf, WIDTH as usize);
    }
    let cache_after_steady = backend.cache().stats();
    let total_hits = cache_after_steady.hits;
    let total_misses = cache_after_steady.misses;
    let hit_rate = total_hits as f64 / (total_hits + total_misses).max(1) as f64;
    let steady_hits = cache_after_steady.hits - cache_before_steady.hits;
    let steady_misses = cache_after_steady.misses - cache_before_steady.misses;

    assert_eq!(
        steady_misses, 0,
        "steady playback must incur zero retained layer cache misses"
    );
    assert_eq!(steady_hits, (steady_frames * frame.layers.len()) as u64);
    assert!(
        hit_rate > 0.95,
        "RetainedLayerCache hit rate during steady playback fell below 95%: {:.2}%",
        hit_rate * 100.0
    );

    // 2. Single-pane dirty redraw: mutate 1 arrangement lane-group layer (tracks 12..15) across 15 iterations.
    let mut single_pane_samples = Vec::with_capacity(15);
    let mut single_pane_damage_max = 0.0_f64;
    let misses_before_pane = backend.cache().stats().misses;
    let hits_before_pane = backend.cache().stats().hits;
    for edit in 1..=15 {
        // Layer index 8 + 3 = 11 is arrangement band 3 (tracks 12..15).
        frame.layers[11] = build_arrangement_band(3, DAY_PALETTE, (edit as f32) * 3.0);
        let t0 = Instant::now();
        let damage = backend.render(&frame).unwrap();
        single_pane_samples.push(t0.elapsed());
        single_pane_damage_max = single_pane_damage_max.max(damage.coverage_ratio((WIDTH, HEIGHT)));
        backend.write_xrgb_dirty(&damage, &mut xrgb_dirty_buf, WIDTH as usize);
    }
    let pane_misses = backend.cache().stats().misses - misses_before_pane;
    let pane_hits = backend.cache().stats().hits - hits_before_pane;
    assert_eq!(
        pane_misses, 15,
        "single-pane edit should miss exactly 1 retained layer per edit"
    );
    assert_eq!(
        pane_hits,
        15 * (frame.layers.len() as u64 - 1),
        "all 27 untouched panes must hit cache on single-pane edit"
    );
    assert!(
        single_pane_damage_max <= 0.30,
        "single-pane dirty redraw damage exceeded 30%: {:.2}%",
        single_pane_damage_max * 100.0
    );

    // Verify dirty-rect single-pane output AND incremental XRGB buffer are pixel-identical to fresh render.
    let mut cold_after_pane = CpuSkiaBackend::new();
    cold_after_pane.set_theme_id(THEME_DAY);
    cold_after_pane.set_playhead_color(DAY_PALETTE.playhead);
    cold_after_pane.render(&frame).unwrap();
    assert_pixels_identical(
        backend.image().unwrap(),
        cold_after_pane.image().unwrap(),
        "single-pane dirty redraw vs cold render",
    );
    let mut full_xrgb = vec![0_u32; xrgb_dirty_buf.len()];
    cold_after_pane.write_xrgb(&mut full_xrgb);
    assert_eq!(
        xrgb_dirty_buf, full_xrgb,
        "incremental write_xrgb_dirty diverged from full write_xrgb"
    );

    // 3. Full theme-switch rebuild (Day -> Night -> Day across 6 switches).
    let mut theme_samples = Vec::with_capacity(6);
    for toggle in 0..6 {
        let (theme_id, palette) = if toggle % 2 == 0 {
            (THEME_NIGHT, NIGHT_PALETTE)
        } else {
            (THEME_DAY, DAY_PALETTE)
        };
        backend.set_theme_id(theme_id);
        backend.set_playhead_color(palette.playhead);
        let mut next_frame = build_daw_frame(palette);
        next_frame.overlay = overlay_to_high_freq(&build_playback_overlay(toggle + 5, palette));

        let t0 = Instant::now();
        let damage = backend.render(&next_frame).unwrap();
        theme_samples.push(t0.elapsed());
        assert!(
            damage.is_full((WIDTH, HEIGHT)),
            "theme switch must trigger full-frame damage"
        );
        frame = next_frame;
    }

    // Verify theme-switched final frame matches fresh cold render bit-for-bit.
    let mut cold_theme = CpuSkiaBackend::new();
    cold_theme.set_theme_id(THEME_DAY);
    cold_theme.set_playhead_color(DAY_PALETTE.playhead);
    cold_theme.render(&frame).unwrap();
    assert_pixels_identical(
        backend.image().unwrap(),
        cold_theme.image().unwrap(),
        "theme-switched output vs cold render",
    );

    let (steady_mean_us, _, steady_p95_us, _) = summarize_us(&steady_samples);
    let (pane_mean_us, pane_p50_us, pane_p95_us, _) = summarize_us(&single_pane_samples);
    let (theme_mean_us, theme_p50_us, theme_p95_us, _) = summarize_us(&theme_samples);
    let speedup = theme_mean_us / pane_mean_us.max(1.0);
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };

    println!(
        "[perf_1080p_budget:{profile}] steady_framescene_120f: mean={:.3}ms p95={:.3}ms | \
         cache_hit_rate={:.2}% (hits={total_hits} misses={total_misses} bytes={}) | \
         single_pane_dirty: mean={:.3}ms p50={:.3}ms p95={:.3}ms max_damage={:.2}% | \
         theme_switch_full: mean={:.3}ms p50={:.3}ms p95={:.3}ms | speedup={speedup:.2}x",
        steady_mean_us / 1_000.0,
        steady_p95_us / 1_000.0,
        hit_rate * 100.0,
        backend.cache().total_bytes(),
        pane_mean_us / 1_000.0,
        pane_p50_us / 1_000.0,
        pane_p95_us / 1_000.0,
        single_pane_damage_max * 100.0,
        theme_mean_us / 1_000.0,
        theme_p50_us / 1_000.0,
        theme_p95_us / 1_000.0,
    );

    assert!(
        pane_mean_us < theme_mean_us,
        "single-pane dirty redraw ({:.3}ms) should be faster than full theme-switch rebuild ({:.3}ms)",
        pane_mean_us / 1_000.0,
        theme_mean_us / 1_000.0
    );
}
