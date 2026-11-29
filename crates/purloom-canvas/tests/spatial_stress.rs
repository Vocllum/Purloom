use std::collections::{BTreeSet, HashMap};

use purloom_canvas::{
    Brush, CanvasItemId, CanvasPoint, CanvasRect, CanvasSize, CanvasViewport, Gesture,
    GesturePoint, Harmony, HiDpiScale, IntervalEntry, IntervalIndex, MarqueeMode, Scale,
    SpatialEntry, SpatialIndex, Stroke, StrokeId, ViewportLimits,
};
use purloom_core::{Tick, PPQ};

struct Rng(u64);

impl Rng {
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
}

#[test]
fn large_session_12000_items_culling_matches_brute_force_and_prunes_sublinearly() {
    let mut rng = Rng(0x00C0_FFEE_2026);
    let mut entries = Vec::with_capacity(12_000);

    // 10,000 short MIDI notes across 64 tracks and 500 bars.
    for i in 0..10_000_u64 {
        let track = (i % 64) as f64;
        let x = rng.range(0.0, 500.0 * 3_840.0);
        let w = rng.range(120.0, 1_920.0);
        let y = track * 72.0 + rng.range(2.0, 56.0);
        let h = rng.range(6.0, 14.0);
        entries.push(SpatialEntry::new(
            CanvasItemId(i),
            CanvasRect::new(x, y, w, h),
            (i % 4) as i32,
        ));
    }
    // 2,000 longer audio/container clips spanning multiple bars.
    for j in 0..2_000_u64 {
        let id = 10_000 + j;
        let track = (j % 64) as f64;
        let x = rng.range(0.0, 480.0 * 3_840.0);
        let w = rng.range(3_840.0, 16.0 * 3_840.0);
        let y = track * 72.0;
        entries.push(SpatialEntry::new(
            CanvasItemId(id),
            CanvasRect::new(x, y, w, 68.0),
            10,
        ));
    }

    let index = SpatialIndex::build(entries.iter().copied());
    assert_eq!(index.len(), 12_000);

    let mut out = Vec::new();
    let mut total_tested = 0_usize;
    let queries = 40;
    for q in 0..queries {
        let origin_x = rng.range(0.0, 460.0 * 3_840.0);
        let origin_y = rng.range(0.0, 48.0 * 72.0);
        let view = CanvasViewport::new(
            CanvasPoint::new(origin_x, origin_y),
            0.03,
            1.0,
            CanvasSize::new(1_280.0, 640.0),
            HiDpiScale::ONE,
            ViewportLimits::default(),
        );
        out.clear();
        let stats = index.cull_visible(&view, 0.0, &mut out);
        total_tested += stats.tested_entries;

        let visible_world = view.visible_world_rect();
        let expected: BTreeSet<CanvasItemId> = entries
            .iter()
            .filter(|e| e.bounds.intersects(visible_world))
            .map(|e| e.id)
            .collect();
        let actual: BTreeSet<CanvasItemId> = out.iter().map(|e| e.id).collect();
        assert_eq!(actual, expected, "cull mismatch on query {q}");
        assert_eq!(stats.hits, expected.len());
    }

    let avg_tested = total_tested as f64 / queries as f64;
    // Must prune aggressively (< 12% of 12,000 items tested on average for a ~2% viewport window).
    assert!(
        avg_tested < 1_500.0,
        "expected sub-linear culling, avg_tested={avg_tested:.1} out of 12000"
    );

    // Marquee Intersecting vs FullyContained oracle check.
    let view = CanvasViewport::new(
        CanvasPoint::new(40_000.0, 200.0),
        0.04,
        1.0,
        CanvasSize::new(1_200.0, 700.0),
        HiDpiScale::ONE,
        ViewportLimits::default(),
    );
    let a = CanvasPoint::new(100.0, 100.0);
    let b = CanvasPoint::new(600.0, 420.0);
    let world_marquee = CanvasRect::from_points(view.screen_to_world(a), view.screen_to_world(b));

    for mode in [MarqueeMode::Intersecting, MarqueeMode::FullyContained] {
        out.clear();
        index.query_marquee_screen(&view, a, b, mode, &mut out);
        let expected: BTreeSet<CanvasItemId> = entries
            .iter()
            .filter(|e| match mode {
                MarqueeMode::Intersecting => e.bounds.intersects(world_marquee),
                MarqueeMode::FullyContained => world_marquee.contains_rect(e.bounds),
            })
            .map(|e| e.id)
            .collect();
        let actual: BTreeSet<CanvasItemId> = out.iter().map(|e| e.id).collect();
        assert_eq!(actual, expected, "marquee mismatch for {mode:?}");
    }
}

#[test]
fn hit_testing_respects_z_order_insertion_order_and_screen_slop() {
    let mut index = SpatialIndex::new();
    let base = CanvasRect::new(100.0, 50.0, 200.0, 40.0);
    assert!(index.insert(SpatialEntry::new(CanvasItemId(1), base, 0)));
    assert!(index.insert(SpatialEntry::new(CanvasItemId(2), base, 0))); // same z, later seq wins
    assert!(index.insert(SpatialEntry::new(CanvasItemId(3), base, 5))); // higher z wins
    assert!(index.insert(SpatialEntry::new(CanvasItemId(4), base, -2))); // lower z behind

    let view = CanvasViewport::new(
        CanvasPoint::ZERO,
        2.0,
        1.0,
        CanvasSize::new(1_000.0, 400.0),
        HiDpiScale::ONE,
        ViewportLimits::default(),
    );
    let inside_screen = view.world_to_screen(CanvasPoint::new(150.0, 70.0));
    let top = index.hit_test_screen(&view, inside_screen, 0.0).unwrap();
    assert_eq!(top.id, CanvasItemId(3));

    let stack: Vec<CanvasItemId> = index
        .hit_test_all_screen(&view, inside_screen, 0.0)
        .into_iter()
        .map(|e| e.id)
        .collect();
    assert_eq!(
        stack,
        vec![
            CanvasItemId(3),
            CanvasItemId(2),
            CanvasItemId(1),
            CanvasItemId(4),
        ]
    );

    // Just outside right edge by 3 logical pixels: misses with slop=0, hits with slop=4.
    let outside_screen = CanvasPoint::new(
        view.world_to_screen(CanvasPoint::new(300.0, 70.0)).x + 3.0,
        70.0,
    );
    assert!(index.hit_test_screen(&view, outside_screen, 0.0).is_none());
    assert_eq!(
        index
            .hit_test_screen(&view, outside_screen, 4.0)
            .unwrap()
            .id,
        CanvasItemId(3)
    );
}

#[test]
fn dynamic_drag_updates_removals_and_nearest_match_oracle() {
    let mut rng = Rng(0x000B_ADF0_0D77);
    let mut truth: HashMap<CanvasItemId, SpatialEntry<CanvasItemId>> = HashMap::new();
    let mut initial = Vec::with_capacity(2_500);
    for i in 0..2_500_u64 {
        let entry = SpatialEntry::new(
            CanvasItemId(i),
            CanvasRect::new(
                rng.range(0.0, 50_000.0),
                rng.range(0.0, 2_000.0),
                rng.range(20.0, 400.0),
                rng.range(10.0, 60.0),
            ),
            (i % 7) as i32,
        );
        truth.insert(entry.id, entry);
        initial.push(entry);
    }
    let mut index = SpatialIndex::build(initial);

    // Perform 400 live moves, 100 inserts, 100 deletes (exercising pending staging & auto-rebuilds).
    for step in 0..400_u64 {
        let id = CanvasItemId(step * 5);
        let moved = SpatialEntry::new(
            id,
            CanvasRect::new(
                rng.range(0.0, 50_000.0),
                rng.range(0.0, 2_000.0),
                rng.range(25.0, 300.0),
                rng.range(12.0, 50.0),
            ),
            (step % 9) as i32,
        );
        assert!(index.insert(moved));
        truth.insert(id, moved);
    }
    for extra in 2_500..2_600_u64 {
        let entry = SpatialEntry::new(
            CanvasItemId(extra),
            CanvasRect::new(
                rng.range(0.0, 50_000.0),
                rng.range(0.0, 2_000.0),
                80.0,
                20.0,
            ),
            1,
        );
        assert!(index.insert(entry));
        truth.insert(entry.id, entry);
    }
    for drop_id in 0..100_u64 {
        let id = CanvasItemId(drop_id * 3 + 1);
        assert_eq!(index.remove(id), truth.remove(&id).is_some());
    }
    // Reject empty/NaN bounds safely.
    assert!(!index.insert(SpatialEntry::new(
        CanvasItemId(99_999),
        CanvasRect::new(f64::NAN, 0.0, 10.0, 10.0),
        0,
    )));
    assert_eq!(index.len(), truth.len());

    // Verify 25 rect queries and 25 nearest-neighbor queries against ground truth.
    let mut out = Vec::new();
    for _ in 0..25 {
        let q = CanvasRect::new(
            rng.range(0.0, 45_000.0),
            rng.range(0.0, 1_800.0),
            rng.range(500.0, 4_000.0),
            rng.range(100.0, 400.0),
        );
        out.clear();
        index.query_rect(q, &mut out);
        let expected: BTreeSet<CanvasItemId> = truth
            .values()
            .filter(|e| e.bounds.intersects(q))
            .map(|e| e.id)
            .collect();
        let actual: BTreeSet<CanvasItemId> = out.iter().map(|e| e.id).collect();
        assert_eq!(actual, expected);

        let pt = CanvasPoint::new(rng.range(0.0, 50_000.0), rng.range(0.0, 2_000.0));
        let max_d = 600.0;
        let got = index.nearest(pt, max_d);
        let oracle_dist = truth
            .values()
            .map(|e| e.bounds.distance_sq_to_point(pt).sqrt())
            .filter(|&d| d <= max_d)
            .fold(f64::INFINITY, f64::min);
        if oracle_dist.is_finite() {
            let (_, got_d) = got.expect("expected nearest match");
            assert!(
                (got_d - oracle_dist).abs() < 1.0e-9,
                "nearest distance mismatch: got {got_d}, expected {oracle_dist}"
            );
        } else {
            assert!(got.is_none());
        }
    }
}

#[test]
fn degenerate_stacked_identical_rects_do_not_overflow_stack() {
    let rect = CanvasRect::new(100.0, 100.0, 50.0, 50.0);
    let entries =
        (0..2_000_u64).map(|id| SpatialEntry::new(CanvasItemId(id), rect, (id % 5) as i32));
    let index = SpatialIndex::build(entries);
    assert_eq!(index.len(), 2_000);
    let mut out = Vec::new();
    index.query_rect(CanvasRect::new(110.0, 110.0, 5.0, 5.0), &mut out);
    assert_eq!(out.len(), 2_000);
    let top = index
        .hit_test_point(CanvasPoint::new(120.0, 120.0), CanvasSize::ZERO)
        .unwrap();
    // Highest z_order is 4, highest id with id % 5 == 4 is 1999.
    assert_eq!(top.id, CanvasItemId(1_999));
}

#[test]
fn interval_index_handles_song_length_clips_and_10000_short_notes_sublinearly() {
    let mut entries = Vec::with_capacity(10_005);
    // 5 song-length pad clips spanning [0, 2_000_000) — adversarial for naive prefix-max scans!
    for id in 0..5_u64 {
        entries.push(IntervalEntry::new(
            CanvasItemId(id),
            Tick(0),
            Tick(2_000_000),
        ));
    }
    // 10,000 short 16th notes distributed evenly across the song.
    for i in 0..10_000_u64 {
        let start = Tick((i as i64) * 200);
        entries.push(IntervalEntry::new(
            CanvasItemId(100 + i),
            start,
            Tick(start.0 + 180),
        ));
    }
    let index = IntervalIndex::build(entries.iter().copied());
    assert_eq!(index.len(), 10_005);

    let mut out = Vec::new();
    // Query a narrow late-song window [1_900_000, 1_902_000).
    let visited = index.query_range(Tick(1_900_000), Tick(1_902_000), &mut out);
    let expected: BTreeSet<CanvasItemId> = entries
        .iter()
        .filter(|e| e.start.0 < 1_902_000 && e.end.0 > 1_900_000)
        .map(|e| e.id)
        .collect();
    let actual: BTreeSet<CanvasItemId> = out.iter().map(|e| e.id).collect();
    assert_eq!(actual, expected);
    assert!(
        visited < 500,
        "expected O(k log N) pruning even with song-length clips, visited={visited}"
    );

    // Exact playhead active notes check.
    out.clear();
    index.query_at(Tick(500_050), &mut out);
    let active_expected: BTreeSet<CanvasItemId> = entries
        .iter()
        .filter(|e| e.start.0 <= 500_050 && 500_050 < e.end.0)
        .map(|e| e.id)
        .collect();
    let active_actual: BTreeSet<CanvasItemId> = out.iter().map(|e| e.id).collect();
    assert_eq!(active_actual, active_expected);
    assert!(active_actual.len() >= 6); // 5 song-length pads + active note
}

#[test]
fn bridges_note_events_and_strokes_into_spatial_and_interval_indices() {
    let harmony = Harmony::new(2, Scale::Dorian).unwrap();
    let strokes: Vec<Stroke> = (0..16_u64)
        .map(|bar| {
            let start = (bar as i64) * PPQ * 4;
            let gesture = Gesture::new(vec![
                GesturePoint::new(Tick(start), 55.0 + (bar % 8) as f32 * 2.0, 0.7, 0),
                GesturePoint::new(
                    Tick(start + PPQ * 4),
                    60.0 + (bar % 8) as f32 * 2.0,
                    0.8,
                    1_000,
                ),
            ])
            .unwrap();
            Stroke::new(
                StrokeId(bar + 1),
                Brush::Melody {
                    step: Tick(PPQ / 2),
                    gate: 0.9,
                },
                gesture,
            )
            .unwrap()
        })
        .collect();
    let stroke_index = SpatialIndex::from_strokes(&strokes);
    assert_eq!(stroke_index.len(), 16);
    let hit = stroke_index
        .hit_test_point(
            CanvasPoint::new((PPQ * 4 + 100) as f64, 58.0),
            CanvasSize::new(10.0, 2.0),
        )
        .unwrap();
    assert_eq!(hit.id, StrokeId(2));

    let notes: Vec<_> = strokes.iter().flat_map(|s| s.interpret(harmony)).collect();
    let note_spatial = SpatialIndex::from_note_events(&notes);
    let note_intervals = IntervalIndex::from_note_events(&notes);
    assert_eq!(note_spatial.len(), notes.len());
    assert_eq!(note_intervals.len(), notes.len());

    let mut culled = Vec::new();
    note_intervals.query_range(Tick(PPQ * 8), Tick(PPQ * 12), &mut culled);
    assert!(!culled.is_empty());
    assert!(culled
        .iter()
        .all(|e| e.start < Tick(PPQ * 12) && e.end > Tick(PPQ * 8)));
}
