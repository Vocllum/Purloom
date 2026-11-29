use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, Instant};

use purloom_canvas::{
    CanvasItemId, CanvasPoint, CanvasRect, CanvasSize, CanvasViewport, DamageResolution,
    DirtyRegionTracker, HiDpiScale, IntervalEntry, IntervalIndex, MarqueeMode, SpatialEntry,
    SpatialIndex, TileCacheTracker, TileGrid, ViewportLimits, MAX_DIRTY_RECTS,
};
use purloom_core::Tick;

const CLIP_COUNT: usize = 20_000;
const TRACK_COUNT: usize = 64;
const TRACK_HEIGHT: f64 = 72.0;
const TICKS_PER_BAR: f64 = 3_840.0;
const SONG_BARS: f64 = 1_000.0;
const SONG_TICKS: f64 = SONG_BARS * TICKS_PER_BAR;

struct SplitMix64(u64);

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1_u64 << 53) as f64
    }

    fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.unit()
    }

    fn range_usize(&mut self, bound: usize) -> usize {
        (self.next_u64() as usize) % bound
    }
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

fn build_20k_clips(
    seed: u64,
) -> (
    Vec<SpatialEntry<CanvasItemId>>,
    Vec<IntervalEntry<CanvasItemId>>,
) {
    let mut rng = SplitMix64::new(seed);
    let mut spatial = Vec::with_capacity(CLIP_COUNT);
    let mut intervals = Vec::with_capacity(CLIP_COUNT);

    // 16,000 short/medium MIDI & audio clips across 64 tracks and 1,000 bars.
    for i in 0..16_000_u64 {
        let track = (i as usize) % TRACK_COUNT;
        let start_tick = rng.range(0.0, SONG_TICKS - 7_680.0).floor();
        let len_tick = rng.range(240.0, 7_680.0).floor().max(1.0);
        let y = track as f64 * TRACK_HEIGHT + rng.range(2.0, 12.0);
        let h = rng.range(48.0, 58.0);
        let id = CanvasItemId(i);
        spatial.push(SpatialEntry::new(
            id,
            CanvasRect::new(start_tick, y, len_tick, h),
            (i % 6) as i32,
        ));
        intervals.push(IntervalEntry::new(
            id,
            Tick(start_tick as i64),
            Tick((start_tick + len_tick) as i64),
        ));
    }

    // 3,900 multi-bar container/stem clips (2 to 16 bars).
    for j in 0..3_900_u64 {
        let id = CanvasItemId(16_000 + j);
        let track = (j as usize) % TRACK_COUNT;
        let start_tick = rng.range(0.0, SONG_TICKS - 16.0 * TICKS_PER_BAR).floor();
        let len_tick = rng.range(2.0 * TICKS_PER_BAR, 16.0 * TICKS_PER_BAR).floor();
        let y = track as f64 * TRACK_HEIGHT + 2.0;
        spatial.push(SpatialEntry::new(
            id,
            CanvasRect::new(start_tick, y, len_tick, TRACK_HEIGHT - 4.0),
            8,
        ));
        intervals.push(IntervalEntry::new(
            id,
            Tick(start_tick as i64),
            Tick((start_tick + len_tick) as i64),
        ));
    }

    // 100 song-length automation/pad clips (500 to 1,000 bars) — stress test for interval pruning.
    for k in 0..100_u64 {
        let id = CanvasItemId(19_900 + k);
        let track = (k as usize) % TRACK_COUNT;
        let start_tick = rng.range(0.0, 200.0 * TICKS_PER_BAR).floor();
        let len_tick = rng
            .range(500.0 * TICKS_PER_BAR, SONG_TICKS - start_tick)
            .floor()
            .max(1.0);
        let y = track as f64 * TRACK_HEIGHT;
        spatial.push(SpatialEntry::new(
            id,
            CanvasRect::new(start_tick, y, len_tick, TRACK_HEIGHT),
            -2,
        ));
        intervals.push(IntervalEntry::new(
            id,
            Tick(start_tick as i64),
            Tick((start_tick + len_tick) as i64),
        ));
    }

    assert_eq!(spatial.len(), CLIP_COUNT);
    assert_eq!(intervals.len(), CLIP_COUNT);
    (spatial, intervals)
}

fn brute_force_hit_all(
    entries: &[(u64, SpatialEntry<CanvasItemId>)],
    viewport: &CanvasViewport,
    screen_pt: CanvasPoint,
    slop_px: f64,
) -> Vec<CanvasItemId> {
    let world_pt = viewport.screen_to_world(screen_pt);
    let (sx, sy) = if slop_px > 0.0 {
        (slop_px / viewport.zoom_x(), slop_px / viewport.zoom_y())
    } else {
        (0.0, 0.0)
    };
    let mut hits: Vec<(i32, u64, CanvasItemId)> = entries
        .iter()
        .filter(|(_, e)| {
            if sx <= 0.0 && sy <= 0.0 {
                e.bounds.contains(world_pt)
            } else {
                e.bounds.inflate_xy(sx, sy).contains(world_pt)
            }
        })
        .map(|&(seq, e)| (e.z_order, seq, e.id))
        .collect();
    hits.sort_by(|a, b| (b.0, b.1).cmp(&(a.0, a.1)));
    hits.into_iter().map(|(_, _, id)| id).collect()
}

#[test]
fn twenty_thousand_clips_500_random_pans_zoom_sweeps_and_hit_tests_match_brute_force() {
    let (entries, intervals) = build_20k_clips(0x5EED_2026_0002_0000);
    let seq_entries: Vec<(u64, SpatialEntry<CanvasItemId>)> = entries
        .iter()
        .enumerate()
        .map(|(seq, &entry)| (seq as u64, entry))
        .collect();

    let t_build_spatial = Instant::now();
    let spatial = SpatialIndex::build(entries.iter().copied());
    let spatial_build_ms = t_build_spatial.elapsed().as_secs_f64() * 1_000.0;

    let t_build_interval = Instant::now();
    let interval_idx = IntervalIndex::build(intervals.iter().copied());
    let interval_build_ms = t_build_interval.elapsed().as_secs_f64() * 1_000.0;

    assert_eq!(spatial.len(), CLIP_COUNT);
    assert_eq!(interval_idx.len(), CLIP_COUNT);

    let limits = ViewportLimits::timeline(SONG_TICKS, TRACK_COUNT as f64 * TRACK_HEIGHT);
    let mut rng = SplitMix64::new(0xA11C_E500_5000);

    let query_count = 500usize;
    let mut spatial_times = Vec::with_capacity(query_count);
    let mut interval_times = Vec::with_capacity(query_count);
    let mut hit_times = Vec::with_capacity(query_count);
    let mut total_tested_entries = 0_u64;
    let mut total_spatial_hits = 0_u64;
    let mut normal_zoom_tested = 0_u64;
    let mut normal_zoom_queries = 0_u64;

    let mut spatial_out = Vec::with_capacity(2_048);
    let mut interval_out = Vec::with_capacity(4_096);
    let mut marquee_out = Vec::with_capacity(1_024);

    let dpi_scales = [1.0, 1.5, 2.0];

    for q in 0..query_count {
        // Mix normal editing zoom, extreme zoom-in (sub-beat), extreme zoom-out (whole song),
        // and cursor-anchored zoom sweeps.
        let (zoom_x, zoom_y) = match q % 10 {
            0 => (rng.range(0.5, 4.0), rng.range(1.5, 4.0)), // extreme zoom-in
            1 => (rng.range(0.0003, 0.002), rng.range(0.25, 0.5)), // extreme zoom-out
            _ => (rng.range(0.008, 0.12), rng.range(0.5, 2.0)), // typical arrangement zoom
        };
        let origin_x = rng.range(0.0, SONG_TICKS * 0.92);
        let origin_y = rng.range(0.0, (TRACK_COUNT as f64 - 4.0) * TRACK_HEIGHT);
        let dpi = HiDpiScale::new(dpi_scales[q % dpi_scales.len()]);

        let mut viewport = CanvasViewport::new(
            CanvasPoint::new(origin_x, origin_y),
            zoom_x,
            zoom_y,
            CanvasSize::new(1_680.0, 720.0),
            dpi,
            limits,
        );

        // Exercise cursor-anchored zoom + pan on every 5th iteration.
        if q % 5 == 0 {
            let anchor = CanvasPoint::new(rng.range(80.0, 1_600.0), rng.range(40.0, 680.0));
            let world_before = viewport.screen_to_world(anchor);
            viewport = viewport
                .zoom_at_screen(anchor, 1.35, 1.15)
                .pan_screen(rng.range(-120.0, 120.0), rng.range(-48.0, 48.0));
            assert!(world_before.is_finite());
            assert!(viewport.origin().is_finite());
        }

        // 1. SpatialIndex::cull_visible exact parity vs brute force.
        let overscan_px = if q % 4 == 0 { 64.0 } else { 0.0 };
        spatial_out.clear();
        let t0 = Instant::now();
        let stats = spatial.cull_visible(&viewport, overscan_px, &mut spatial_out);
        spatial_times.push(t0.elapsed());

        let expected_world =
            viewport.screen_rect_to_world(viewport.screen_bounds().inflate(if overscan_px > 0.0 {
                overscan_px
            } else {
                0.0
            }));
        let expected_spatial: BTreeSet<CanvasItemId> = entries
            .iter()
            .filter(|e| e.bounds.intersects(expected_world))
            .map(|e| e.id)
            .collect();
        let actual_spatial: BTreeSet<CanvasItemId> = spatial_out.iter().map(|e| e.id).collect();
        assert_eq!(
            actual_spatial, expected_spatial,
            "SpatialIndex cull mismatch on query {q} (zoom_x={zoom_x}, zoom_y={zoom_y})"
        );
        assert_eq!(stats.hits, expected_spatial.len());
        total_tested_entries += stats.tested_entries as u64;
        total_spatial_hits += stats.hits as u64;
        if q % 10 >= 2 {
            normal_zoom_tested += stats.tested_entries as u64;
            normal_zoom_queries += 1;
        }

        // 2. IntervalIndex::query_range exact parity vs brute force.
        let (tick_start, tick_end) = viewport.visible_tick_range();
        if tick_end > tick_start {
            interval_out.clear();
            let t1 = Instant::now();
            let _visited = interval_idx.query_range(tick_start, tick_end, &mut interval_out);
            interval_times.push(t1.elapsed());

            let expected_intervals: BTreeSet<CanvasItemId> = intervals
                .iter()
                .filter(|e| e.start < tick_end && e.end > tick_start)
                .map(|e| e.id)
                .collect();
            let actual_intervals: BTreeSet<CanvasItemId> =
                interval_out.iter().map(|e| e.id).collect();
            assert_eq!(
                actual_intervals, expected_intervals,
                "IntervalIndex range mismatch on query {q} ([{tick_start:?}, {tick_end:?}))"
            );
        }

        // 3. Screen-space hit-test (front-most & full stack) exact parity vs brute force.
        let screen_pt = CanvasPoint::new(rng.range(0.0, 1_680.0), rng.range(0.0, 720.0));
        let slop_px = if q % 3 == 0 { 4.0 } else { 0.0 };
        let t2 = Instant::now();
        let top_hit = spatial.hit_test_screen(&viewport, screen_pt, slop_px);
        let all_hits = spatial.hit_test_all_screen(&viewport, screen_pt, slop_px);
        hit_times.push(t2.elapsed());

        let expected_stack = brute_force_hit_all(&seq_entries, &viewport, screen_pt, slop_px);
        let actual_stack: Vec<CanvasItemId> = all_hits.iter().map(|e| e.id).collect();
        assert_eq!(
            actual_stack, expected_stack,
            "hit_test_all_screen order mismatch on query {q}"
        );
        assert_eq!(
            top_hit.map(|e| e.id),
            expected_stack.first().copied(),
            "hit_test_screen mismatch on query {q}"
        );

        // 4. Sampled marquee parity (Intersecting + FullyContained).
        if q % 25 == 0 {
            let a = CanvasPoint::new(rng.range(50.0, 700.0), rng.range(40.0, 320.0));
            let b = CanvasPoint::new(rng.range(750.0, 1_600.0), rng.range(360.0, 680.0));
            let world_marquee =
                CanvasRect::from_points(viewport.screen_to_world(a), viewport.screen_to_world(b));
            for mode in [MarqueeMode::Intersecting, MarqueeMode::FullyContained] {
                marquee_out.clear();
                spatial.query_marquee_screen(&viewport, a, b, mode, &mut marquee_out);
                let expected_m: BTreeSet<CanvasItemId> = entries
                    .iter()
                    .filter(|e| match mode {
                        MarqueeMode::Intersecting => e.bounds.intersects(world_marquee),
                        MarqueeMode::FullyContained => world_marquee.contains_rect(e.bounds),
                    })
                    .map(|e| e.id)
                    .collect();
                let actual_m: BTreeSet<CanvasItemId> = marquee_out.iter().map(|e| e.id).collect();
                assert_eq!(actual_m, expected_m, "marquee {mode:?} mismatch on q={q}");
            }
        }
    }

    let (sp_mean, sp_p50, sp_p95, sp_max) = summarize_us(&spatial_times);
    let (iv_mean, iv_p50, iv_p95, iv_max) = summarize_us(&interval_times);
    let (ht_mean, ht_p50, ht_p95, ht_max) = summarize_us(&hit_times);
    let avg_normal_tested = normal_zoom_tested as f64 / normal_zoom_queries.max(1) as f64;
    let avg_tested_pct = (avg_normal_tested / CLIP_COUNT as f64) * 100.0;
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };

    println!(
        "[stress_spatial_viewport:{profile}] 20k_clips_500q: build spatial={spatial_build_ms:.2}ms interval={interval_build_ms:.2}ms | \
         spatial_cull mean={sp_mean:.1}us p50={sp_p50:.1}us p95={sp_p95:.1}us max={sp_max:.1}us (normal_tested={avg_normal_tested:.1}/{CLIP_COUNT} = {avg_tested_pct:.2}%, total_hits={total_spatial_hits}, all_tested={total_tested_entries}) | \
         interval_range mean={iv_mean:.1}us p50={iv_p50:.1}us p95={iv_p95:.1}us max={iv_max:.1}us | \
         hit_test mean={ht_mean:.1}us p50={ht_p50:.1}us p95={ht_p95:.1}us max={ht_max:.1}us"
    );

    assert!(
        avg_tested_pct < 15.0,
        "BVH culling did not prune sub-linearly at normal zoom: {avg_tested_pct:.2}% tested"
    );
    #[cfg(not(debug_assertions))]
    {
        assert!(
            sp_p95 < 1_500.0,
            "release spatial_cull p95 exceeded 1.5ms: {sp_p95:.1}us"
        );
        assert!(
            ht_p95 < 500.0,
            "release hit_test p95 exceeded 0.5ms: {ht_p95:.1}us"
        );
    }
}

#[test]
fn incremental_clip_insert_move_delete_stability_and_bounded_query_latency() {
    let (initial_entries, _) = build_20k_clips(0x1234_5678_9ABC_DEF0);
    let mut truth: HashMap<CanvasItemId, SpatialEntry<CanvasItemId>> =
        HashMap::with_capacity(CLIP_COUNT + 1_000);
    for &e in &initial_entries {
        truth.insert(e.id, e);
    }

    let mut index = SpatialIndex::build(initial_entries);
    let mut rng = SplitMix64::new(0x0FED_CBA9_8765_4321);
    let mut next_new_id = CLIP_COUNT as u64;

    let mut move_times = Vec::with_capacity(1_000);
    let mut insert_times = Vec::with_capacity(500);
    let mut delete_times = Vec::with_capacity(500);
    let mut query_times = Vec::with_capacity(200);
    let mut out = Vec::with_capacity(1_024);

    // 20 rounds x (50 moves + 25 inserts + 25 deletes + 10 queries) = 2,000 mutations + 200 queries.
    for round in 0..20 {
        for _ in 0..50 {
            let target_id = CanvasItemId(rng.range_usize(CLIP_COUNT) as u64);
            if let Some(existing) = truth.get(&target_id).copied() {
                let dx = rng.range(-15_360.0, 15_360.0);
                let new_track = rng.range_usize(TRACK_COUNT);
                let new_x = (existing.bounds.x + dx).clamp(0.0, SONG_TICKS - existing.bounds.width);
                let new_y = new_track as f64 * TRACK_HEIGHT + 4.0;
                let moved = SpatialEntry::new(
                    target_id,
                    CanvasRect::new(new_x, new_y, existing.bounds.width, existing.bounds.height),
                    (round % 5) as i32,
                );
                let t0 = Instant::now();
                assert!(index.insert(moved));
                move_times.push(t0.elapsed());
                truth.insert(target_id, moved);
            }
        }

        for _ in 0..25 {
            let id = CanvasItemId(next_new_id);
            next_new_id += 1;
            let track = rng.range_usize(TRACK_COUNT);
            let entry = SpatialEntry::new(
                id,
                CanvasRect::new(
                    rng.range(0.0, SONG_TICKS - 4_000.0),
                    track as f64 * TRACK_HEIGHT + 4.0,
                    rng.range(480.0, 3_840.0),
                    60.0,
                ),
                2,
            );
            let t0 = Instant::now();
            assert!(index.insert(entry));
            insert_times.push(t0.elapsed());
            truth.insert(id, entry);
        }

        for del_i in 0..25 {
            let candidate = CanvasItemId(((round * 97 + del_i * 13) % CLIP_COUNT) as u64);
            let existed = truth.remove(&candidate).is_some();
            let t0 = Instant::now();
            let removed = index.remove(candidate);
            delete_times.push(t0.elapsed());
            assert_eq!(removed, existed, "remove parity mismatch for {candidate:?}");
        }

        assert_eq!(index.len(), truth.len());

        // Interleaved queries verify stability and exact parity across pending staging and auto-rebuilds.
        for q in 0..10 {
            let qrect = CanvasRect::new(
                rng.range(0.0, SONG_TICKS - 60_000.0),
                rng.range(0.0, (TRACK_COUNT as f64 - 10.0) * TRACK_HEIGHT),
                rng.range(12_000.0, 55_000.0),
                rng.range(360.0, 720.0),
            );
            out.clear();
            let t0 = Instant::now();
            index.query_rect(qrect, &mut out);
            query_times.push(t0.elapsed());

            // Full brute-force check on first and last query of each round.
            if q == 0 || q == 9 {
                let expected: BTreeSet<CanvasItemId> = truth
                    .values()
                    .filter(|e| e.bounds.intersects(qrect))
                    .map(|e| e.id)
                    .collect();
                let actual: BTreeSet<CanvasItemId> = out.iter().map(|e| e.id).collect();
                assert_eq!(
                    actual, expected,
                    "post-mutation query mismatch round {round}"
                );
            }
        }
    }

    let (mv_mean, _, mv_p95, mv_max) = summarize_us(&move_times);
    let (in_mean, _, in_p95, in_max) = summarize_us(&insert_times);
    let (dl_mean, _, dl_p95, dl_max) = summarize_us(&delete_times);
    let (qr_mean, qr_p50, qr_p95, qr_max) = summarize_us(&query_times);
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };

    println!(
        "[stress_spatial_viewport:{profile}] incremental_2k_edits (live={}): \
         move mean={mv_mean:.1}us p95={mv_p95:.1}us max={mv_max:.1}us | \
         insert mean={in_mean:.1}us p95={in_p95:.1}us max={in_max:.1}us | \
         delete mean={dl_mean:.1}us p95={dl_p95:.1}us max={dl_max:.1}us | \
         query mean={qr_mean:.1}us p50={qr_p50:.1}us p95={qr_p95:.1}us max={qr_max:.1}us",
        index.len(),
    );

    #[cfg(not(debug_assertions))]
    assert!(
        qr_p95 < 1_000.0,
        "release post-mutation query p95 exceeded 1.0ms: {qr_p95:.1}us"
    );
}

#[test]
fn tile_eviction_and_memory_bound_under_rapid_viewport_scrubbing() {
    let limits = ViewportLimits::timeline(SONG_TICKS, TRACK_COUNT as f64 * TRACK_HEIGHT);
    let mut viewport = CanvasViewport::new(
        CanvasPoint::new(0.0, 0.0),
        0.04,
        1.0,
        CanvasSize::new(1_680.0, 720.0),
        HiDpiScale::new(2.0),
        limits,
    );
    let grid = TileGrid::square(256.0).with_prefetch(1);
    let max_cached_tiles = 256usize;
    let mut cache = TileCacheTracker::new(max_cached_tiles);
    let mut dirty = DirtyRegionTracker::new();
    let owner = 1_u64;
    let mut active_theme = 1_u64;
    let mut revision = 1_u64;

    // 1. Steady-state playback (120 frames, no viewport motion): 100% cache hit after frame 0.
    cache.begin_frame();
    let cold_plan = cache.plan_visible_tiles(owner, revision, &viewport, &grid, active_theme);
    assert!(!cold_plan.misses.is_empty());
    let mut prev_playhead = Tick(0);
    for f in 1..=120_i64 {
        cache.begin_frame();
        let plan = cache.plan_visible_tiles(owner, revision, &viewport, &grid, active_theme);
        assert!(
            plan.misses.is_empty(),
            "steady playback frame {f} incurred tile misses"
        );
        dirty.clear();
        let next_playhead = Tick(f * 240);
        dirty.mark_playhead_move(&viewport, prev_playhead, next_playhead, 2.0);
        prev_playhead = next_playhead;
        let res = dirty.resolve_for_viewport(&viewport);
        assert!(
            matches!(res, DamageResolution::Regions(_)),
            "playhead move should stay partial, got {res:?}"
        );
        assert!(dirty.coverage_ratio(viewport.screen_bounds()) < 0.02);
    }

    // 2. Rapid viewport scrubbing: 1,000 frames of fast pans, zoom sweeps, jumps, edits & theme flips.
    let mut rng = SplitMix64::new(0x5C80_B123_4567_89AB);
    let scrub_frames = 1_000usize;
    let mut frame_times = Vec::with_capacity(scrub_frames);
    let mut peak_entries = 0usize;
    let mut total_hits = 0_u64;
    let mut total_misses = 0_u64;

    for frame_idx in 0..scrub_frames {
        let t0 = Instant::now();
        match frame_idx % 12 {
            0..=5 => {
                // Fast horizontal + vertical scrub.
                viewport = viewport.pan_screen(rng.range(-420.0, 620.0), rng.range(-180.0, 180.0));
            }
            6..=8 => {
                // Cursor-anchored zoom sweep.
                let anchor = CanvasPoint::new(rng.range(100.0, 1_580.0), rng.range(80.0, 640.0));
                let factor = if frame_idx % 2 == 0 { 1.18 } else { 0.85 };
                viewport = viewport.zoom_at_screen(anchor, factor, 1.0);
            }
            9 => {
                // Sudden jump to a distant bar (e.g. clicking minimap).
                viewport = viewport.follow_world_x(rng.range(0.0, SONG_TICKS), 0.15);
            }
            10 => {
                // Localized clip edit invalidates only intersecting tiles.
                let vis = viewport.visible_world_rect();
                let edit = CanvasRect::new(
                    vis.x + vis.width * 0.25,
                    vis.y + vis.height * 0.25,
                    vis.width * 0.1,
                    TRACK_HEIGHT,
                );
                cache.invalidate_world_rect(owner, &viewport, &grid, edit);
                dirty.clear();
                dirty.mark_world_rect(&viewport, edit);
                assert!(dirty.rects().len() <= MAX_DIRTY_RECTS);
                let dev_rects = dirty.to_device_rects(&viewport);
                let (pw, ph) = viewport.physical_size();
                for r in dev_rects {
                    assert!(r.x >= 0 && r.y >= 0);
                    assert!(r.right() <= i64::from(pw) && r.bottom() <= i64::from(ph));
                }
            }
            _ => {
                // Periodic theme switch + prune old theme.
                if frame_idx % 120 == 11 {
                    active_theme = if active_theme == 1 { 2 } else { 1 };
                    revision += 1;
                    cache.retain_theme(active_theme);
                }
            }
        }

        cache.begin_frame();
        let plan = cache.plan_visible_tiles(owner, revision, &viewport, &grid, active_theme);
        total_hits += plan.hits.len() as u64;
        total_misses += plan.misses.len() as u64;

        // Every 25 frames, spatially prune tiles outside a 2-tile keep ring around visible bounds.
        if frame_idx % 25 == 0 {
            let keep = grid.visible_tiles(&viewport);
            cache.evict_outside(owner, keep);
        }

        frame_times.push(t0.elapsed());
        let len = cache.len();
        peak_entries = peak_entries.max(len);
        assert!(
            len <= max_cached_tiles,
            "TileCacheTracker exceeded memory cap {max_cached_tiles}: len={len} at frame {frame_idx}"
        );
    }

    let stats = cache.stats();
    let (mean_us, p50_us, p95_us, max_us) = summarize_us(&frame_times);
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };

    println!(
        "[stress_spatial_viewport:{profile}] tile_scrub_1000f: peak_tiles={peak_entries}/{max_cached_tiles} \
         evictions={} invalidations={} hits={total_hits} misses={total_misses} | \
         scrub_plan mean={mean_us:.1}us p50={p50_us:.1}us p95={p95_us:.1}us max={max_us:.1}us",
        stats.evictions, stats.invalidations,
    );

    assert!(
        stats.evictions > 0,
        "rapid viewport scrubbing across 1000 frames must trigger LRU/spatial evictions"
    );
    assert!(peak_entries <= max_cached_tiles);

    #[cfg(not(debug_assertions))]
    assert!(
        p95_us < 500.0,
        "release tile scrub planning p95 exceeded 0.5ms: {p95_us:.1}us"
    );
}
