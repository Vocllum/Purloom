use purloom_canvas::{
    canonical_f32_bits, canonical_f64_bits, BoundsClampPolicy, CanvasPoint, CanvasRect, CanvasSize,
    CanvasViewport, DamageResolution, DeviceRect, DirtyRegionTracker, HiDpiScale, TileCacheTracker,
    TileCoord, TileGrid, TileKey, ViewportLimits, DEFAULT_FULL_REDRAW_THRESHOLD, MAX_DIRTY_RECTS,
};
use purloom_core::{Tick, MAX_TIME, PPQ};

#[test]
fn nan_inf_and_zero_size_inputs_never_produce_non_finite_viewport_state() {
    let bad_limits = ViewportLimits {
        min_zoom_x: f64::NAN,
        max_zoom_x: f64::INFINITY,
        min_zoom_y: 10.0,
        max_zoom_y: 2.0, // inverted
        world_bounds: Some(CanvasRect::new(f64::NAN, 0.0, -10.0, f64::INFINITY)),
        clamp_policy: BoundsClampPolicy::Contain,
    };
    let view = CanvasViewport::new(
        CanvasPoint::new(f64::NAN, f64::NEG_INFINITY),
        f64::NAN,
        -5.0,
        CanvasSize::new(0.0, f64::NAN),
        HiDpiScale::new(f64::NAN),
        bad_limits,
    );
    assert!(view.is_empty());
    assert!(view.origin_x().is_finite());
    assert!(view.origin_y().is_finite());
    assert!(view.zoom_x().is_finite() && view.zoom_x() > 0.0);
    assert!(view.zoom_y().is_finite() && view.zoom_y() > 0.0);
    assert_eq!(view.dpi(), HiDpiScale::ONE);
    assert_eq!(view.visible_world_rect(), CanvasRect::ZERO);
    assert_eq!(view.physical_size(), (0, 0));

    let p = view.world_to_screen(CanvasPoint::new(f64::INFINITY, f64::NAN));
    assert!(p.is_finite());
    let w = view.screen_to_world(CanvasPoint::new(f64::NEG_INFINITY, f64::NAN));
    assert!(w.is_finite());
    let t = view.screen_x_to_tick(f64::NAN);
    assert!(t.0 >= 0 && t.0 <= MAX_TIME);

    let panned = view.pan_screen(f64::NAN, f64::INFINITY);
    assert!(panned.origin().is_finite());
    let zoomed = view.zoom_at_screen(CanvasPoint::new(f64::NAN, 10.0), -2.0, f64::INFINITY);
    assert!(zoomed.zoom_x().is_finite() && zoomed.zoom_y().is_finite());
    let fitted = view.fit_world_rect(CanvasRect::new(0.0, 0.0, 0.0, 100.0), f64::NAN, true);
    assert!(fitted.origin().is_finite());
}

#[test]
fn coordinate_and_tick_transforms_round_trip_accurately() {
    let view = CanvasViewport::new(
        CanvasPoint::new(48_000.0, 120.0),
        0.125,
        24.0,
        CanvasSize::new(1_600.0, 900.0),
        HiDpiScale::new(2.0),
        ViewportLimits::default(),
    );
    for pt in [
        CanvasPoint::new(48_000.0, 120.0),
        CanvasPoint::new(54_321.5, 137.25),
        CanvasPoint::new(1_234_567.0, -50.0),
    ] {
        let screen = view.world_to_screen(pt);
        let back = view.screen_to_world(screen);
        assert!((back.x - pt.x).abs() < 1.0e-7, "{pt:?} -> {back:?}");
        assert!((back.y - pt.y).abs() < 1.0e-7, "{pt:?} -> {back:?}");
    }
    for tick in [
        Tick(0),
        Tick(48_000),
        Tick(96_000 + PPQ * 7),
        Tick(1_000_000),
    ] {
        let x = view.tick_to_screen_x(tick);
        assert_eq!(view.screen_x_to_tick(x), tick);
    }

    let offset = CanvasPoint::new(272.0, 48.0);
    let semantic = CanvasPoint::new(340.5, 199.25);
    let presented = CanvasViewport::semantic_to_presentation(semantic, offset);
    let back = CanvasViewport::presentation_to_semantic(presented, offset);
    assert!((back.x - semantic.x).abs() < 1.0e-9);
    assert!((back.y - semantic.y).abs() < 1.0e-9);
}

#[test]
fn hidpi_snapping_eliminates_seams_and_aligns_hairlines_across_scales() {
    for scale_val in [1.0, 1.25, 1.5, 2.0, 3.0] {
        let dpi = HiDpiScale::new(scale_val);
        // Adjacent rects sharing a fractional logical edge must have identical snapped seam.
        let seam = 103.37;
        let left = CanvasRect::new(10.13, 20.41, seam - 10.13, 55.29);
        let right = CanvasRect::new(seam, 20.41, 88.88, 55.29);
        let s_left = dpi.snap_rect_edges(left);
        let s_right = dpi.snap_rect_edges(right);
        assert!(
            (s_left.right() - s_right.x).abs() < 1.0e-9,
            "seam crack at scale {scale_val}: left.right={} right.x={}",
            s_left.right(),
            s_right.x
        );

        // Outward snap strictly contains original rect.
        let outward = dpi.snap_rect_outward(left);
        assert!(outward.x <= left.x + 1.0e-12);
        assert!(outward.y <= left.y + 1.0e-12);
        assert!(outward.right() >= left.right() - 1.0e-12);
        assert!(outward.bottom() >= left.bottom() - 1.0e-12);

        // Hairline centerline lands on exact physical pixel edges.
        for stroke in [0.5, 1.0, 1.5, 2.0] {
            let center = dpi.snap_hairline(42.31, stroke);
            let width = dpi.snap_stroke_width(stroke);
            let phys_left = (center - width * 0.5) * dpi.factor();
            let phys_right = (center + width * 0.5) * dpi.factor();
            assert!(
                (phys_left - phys_left.round()).abs() < 1.0e-9,
                "blurry hairline left at scale {scale_val}, stroke {stroke}: {phys_left}"
            );
            assert!(
                (phys_right - phys_right.round()).abs() < 1.0e-9,
                "blurry hairline right at scale {scale_val}, stroke {stroke}: {phys_right}"
            );
        }

        // Device rect outward rounding covers original rect.
        let dev = left.to_device_rect(dpi);
        assert!(!dev.is_empty());
        assert!(f64::from(dev.x) <= left.x * scale_val + 1.0e-9);
        assert!(dev.right() as f64 >= left.right() * scale_val - 1.0e-9);
    }
}

#[test]
fn cursor_anchored_zoom_locks_world_point_and_resists_limit_drift() {
    let limits = ViewportLimits {
        min_zoom_x: 0.01,
        max_zoom_x: 4.0,
        min_zoom_y: 0.5,
        max_zoom_y: 16.0,
        world_bounds: None,
        clamp_policy: BoundsClampPolicy::Contain,
    };
    let mut view = CanvasViewport::new(
        CanvasPoint::new(10_000.0, 40.0),
        0.1,
        2.0,
        CanvasSize::new(1_280.0, 720.0),
        HiDpiScale::new(1.5),
        limits,
    );
    let cursor = CanvasPoint::new(512.0, 290.0);
    let expected_world = view.screen_to_world(cursor);

    for _ in 0..25 {
        view = view.zoom_at_screen(cursor, 1.25, 1.15);
        let now = view.screen_to_world(cursor);
        assert!((now.x - expected_world.x).abs() < 1.0e-7);
        assert!((now.y - expected_world.y).abs() < 1.0e-7);
    }
    // We hit max_zoom; further zoom-in attempts must NOT drift origin!
    let at_cap = view;
    for _ in 0..10 {
        view = view.zoom_at_screen(cursor, 1.5, 1.5);
        assert!((view.origin_x() - at_cap.origin_x()).abs() < 1.0e-9);
        assert!((view.origin_y() - at_cap.origin_y()).abs() < 1.0e-9);
    }
    // Zoom back out repeatedly and verify anchor stays exact.
    for _ in 0..30 {
        view = view.zoom_at_screen(cursor, 0.8, 0.85);
        let now = view.screen_to_world(cursor);
        assert!((now.x - expected_world.x).abs() < 1.0e-7);
        assert!((now.y - expected_world.y).abs() < 1.0e-7);
    }
}

#[test]
fn bounds_clamping_policies_and_fit_follow_behave_cleanly() {
    let bounds = CanvasRect::new(0.0, 0.0, 30_720.0, 1_000.0);
    let contain = CanvasViewport::new(
        CanvasPoint::new(29_000.0, 900.0),
        0.1,
        1.0,
        CanvasSize::new(1_000.0, 400.0),
        HiDpiScale::ONE,
        ViewportLimits {
            world_bounds: Some(bounds),
            clamp_policy: BoundsClampPolicy::Contain,
            ..ViewportLimits::default()
        },
    );
    // Visible width is 10_000 ticks, so max origin_x under Contain is 30_720 - 10_000 = 20_720.
    assert!((contain.origin_x() - 20_720.0).abs() < 1.0e-9);
    assert!((contain.origin_y() - 600.0).abs() < 1.0e-9);

    let overscroll = contain.with_limits(ViewportLimits {
        world_bounds: Some(bounds),
        clamp_policy: BoundsClampPolicy::AllowTailOverscroll,
        ..ViewportLimits::default()
    });
    let panned_end = overscroll.pan_world(15_000.0, 0.0);
    assert!((panned_end.origin_x() - 30_720.0).abs() < 1.0e-9);

    let target = CanvasRect::new(3_840.0, 100.0, 7_680.0, 200.0);
    let fitted = contain.fit_world_rect(target, 40.0, false);
    let screen_target = fitted.world_rect_to_screen(target);
    assert!((screen_target.x - 40.0).abs() < 1.0e-6);
    assert!((screen_target.width - 920.0).abs() < 1.0e-6);
    assert!((screen_target.y - 40.0).abs() < 1.0e-6);
    assert!((screen_target.height - 320.0).abs() < 1.0e-6);

    let followed = fitted.follow_world_x(25_000.0, 0.125);
    let vis = followed.visible_world_rect();
    assert!(25_000.0 >= vis.x && 25_000.0 < vis.right());
}

#[test]
fn retained_tiles_zero_misses_during_playhead_scrub_and_invalidate_on_edit_or_theme() {
    let view = CanvasViewport::new(
        CanvasPoint::new(0.0, 0.0),
        0.1,
        1.0,
        CanvasSize::new(1_024.0, 512.0),
        HiDpiScale::new(2.0),
        ViewportLimits::default(),
    );
    let grid = TileGrid::square(256.0);
    let visible = grid.visible_tiles(&view);
    assert_eq!(visible.cols(), 4);
    assert_eq!(visible.rows(), 2);
    assert_eq!(visible.tile_count(), 8);

    // Adjacent tile screen rects must be seamless at HiDPI 2.0x.
    let t0 = grid.tile_screen_rect(&view, TileCoord::new(0, 0));
    let t1 = grid.tile_screen_rect(&view, TileCoord::new(1, 0));
    assert!((t0.right() - t1.x).abs() < 1.0e-9);

    // Canonical -0.0 == +0.0 bit compatibility with purloom-gfx.
    assert_eq!(canonical_f32_bits(-0.0), canonical_f32_bits(0.0));
    assert_eq!(canonical_f64_bits(-0.0), canonical_f64_bits(0.0));

    let day_theme = 1_u64;
    let night_theme = 2_u64;
    let owner = 42_u64;
    let mut cache = TileCacheTracker::new(64);

    // Frame 1 populates all 8 visible tiles.
    cache.begin_frame();
    let first = cache.plan_visible_tiles(owner, 1, &view, &grid, day_theme);
    assert_eq!(first.misses.len(), 8);
    assert!(first.hits.is_empty());

    // 60 frames of playhead/meter overlay motion without model edit or zoom: ZERO tile misses!
    for _ in 0..60 {
        cache.begin_frame();
        let plan = cache.plan_visible_tiles(owner, 1, &view, &grid, day_theme);
        assert!(plan.misses.is_empty());
        assert_eq!(plan.hits.len(), 8);
    }

    // Pure pan by 1 tile right (256px): reuses 6 warm tiles, misses ONLY the 2 newly revealed tiles!
    let panned = view.pan_screen(256.0, 0.0);
    cache.begin_frame();
    let pan_plan = cache.plan_visible_tiles(owner, 1, &panned, &grid, day_theme);
    assert_eq!(pan_plan.hits.len(), 6);
    assert_eq!(pan_plan.misses.len(), 2);

    // World edit inside tile (2, 0) invalidates only that 1 tile!
    let edit_world = CanvasRect::new(5_200.0, 10.0, 500.0, 50.0);
    let invalidated = cache.invalidate_world_rect(owner, &panned, &grid, edit_world);
    assert_eq!(invalidated, 1);

    // Theme switch Day -> Night produces distinct RetainedLayerKey fields and retains only Night.
    let key_day = TileKey::for_viewport(owner, TileCoord::new(1, 0), 1, &panned, &grid, day_theme);
    let key_night =
        TileKey::for_viewport(owner, TileCoord::new(1, 0), 1, &panned, &grid, night_theme);
    assert_ne!(
        key_day.retained_layer_key_fields(),
        key_night.retained_layer_key_fields()
    );
    assert_eq!(key_night.retained_layer_key_fields().4, night_theme);

    let removed_old_theme = cache.retain_theme(night_theme);
    assert!(removed_old_theme > 0);
    assert!(cache.is_empty());

    // LRU budget eviction evicts oldest-used tiles while retaining newest frames.
    let mut small = TileCacheTracker::new(4);
    for col in 0..6_i64 {
        small.begin_frame();
        let k = TileKey::for_viewport(owner, TileCoord::new(col, 0), 1, &view, &grid, day_theme);
        assert!(!small.request_tile(k));
    }
    assert_eq!(small.len(), 4);
    assert_eq!(small.stats().evictions, 2);
    let evicted = TileKey::for_viewport(owner, TileCoord::new(0, 0), 1, &view, &grid, day_theme);
    let retained = TileKey::for_viewport(owner, TileCoord::new(5, 0), 1, &view, &grid, day_theme);
    assert!(!small.contains(&evicted));
    assert!(small.contains(&retained));
}

#[test]
fn dirty_region_tracker_coalesces_playhead_strips_and_promotes_above_threshold() {
    let view = CanvasViewport::new(
        CanvasPoint::ZERO,
        0.1,
        1.0,
        CanvasSize::new(1_000.0, 500.0),
        HiDpiScale::new(2.0),
        ViewportLimits::default(),
    );
    let mut dirty = DirtyRegionTracker::new();
    assert!((dirty.threshold() - DEFAULT_FULL_REDRAW_THRESHOLD).abs() < 1.0e-12);

    // Playhead sweep marks only two narrow vertical strips (< 1% area).
    dirty.mark_playhead_move(&view, Tick(1_000), Tick(4_000), 2.0);
    match dirty.resolve_for_viewport(&view) {
        DamageResolution::Regions(regions) => {
            assert_eq!(regions.len(), 2);
            assert!(dirty.coverage_ratio(view.screen_bounds()) < 0.02);
        }
        other => panic!("expected partial playhead regions, got {other:?}"),
    }
    let dev_rects = dirty.to_device_rects(&view);
    assert_eq!(dev_rects.len(), 2);
    assert!(dev_rects
        .iter()
        .all(|r| r.x >= 0 && r.y == 0 && r.height == 1_000));

    // Overlapping and touching regions coalesce to pairwise-disjoint fixed point.
    dirty.clear();
    dirty.mark_screen_rect(CanvasRect::new(10.0, 10.0, 40.0, 40.0));
    dirty.mark_screen_rect(CanvasRect::new(50.0, 10.0, 40.0, 40.0)); // touches right edge
    dirty.mark_screen_rect(CanvasRect::new(20.0, 30.0, 50.0, 30.0)); // overlaps
    assert_eq!(dirty.rects().len(), 1);
    assert_eq!(dirty.rects()[0], CanvasRect::new(10.0, 10.0, 80.0, 50.0));

    // Exceeding MAX_DIRTY_RECTS collapses cleanly to bounding union.
    dirty.clear();
    for i in 0..MAX_DIRTY_RECTS {
        dirty.mark_screen_rect(CanvasRect::new((i as f64) * 30.0, 10.0, 10.0, 10.0));
    }
    assert_eq!(dirty.rects().len(), MAX_DIRTY_RECTS);
    dirty.mark_screen_rect(CanvasRect::new(
        (MAX_DIRTY_RECTS as f64) * 30.0,
        10.0,
        10.0,
        10.0,
    ));
    assert_eq!(dirty.rects().len(), 1);
    assert_eq!(
        dirty.rects()[0],
        CanvasRect::new(0.0, 10.0, (MAX_DIRTY_RECTS as f64) * 30.0 + 10.0, 10.0)
    );

    // Coverage > 40% promotes to Full redraw.
    dirty.clear();
    dirty.mark_screen_rect(CanvasRect::new(0.0, 0.0, 500.0, 450.0)); // 45% of 1000x500
    assert_eq!(
        dirty.resolve_for_viewport(&view),
        DamageResolution::Full(view.screen_bounds())
    );
    assert_eq!(
        dirty.to_device_rects(&view),
        vec![DeviceRect::new(0, 0, 2_000, 1_000)]
    );
}
