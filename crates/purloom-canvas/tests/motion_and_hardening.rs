use purloom_canvas::{
    BoundsClampPolicy, Brush, CanvasDampingRegime, CanvasMotionPolicy, CanvasPoint, CanvasRect,
    CanvasSize, CanvasViewport, Gesture, GesturePoint, Harmony, HiDpiScale, InertialAxis,
    InertialSpringSpec, Scale, Stroke, StrokeId, ViewportLimits, ViewportMotion, MAX_MOTION_DT,
};
use purloom_core::{Tick, MAX_TIME};

#[test]
fn x5_analytical_spring_is_unconditionally_stable_across_regimes_and_snappy_steps() {
    let specs = [
        (
            InertialSpringSpec::new(0.05, 0.70),
            CanvasDampingRegime::Underdamped,
        ),
        (
            InertialSpringSpec::new(0.15, 1.0),
            CanvasDampingRegime::CriticallyDamped,
        ),
        (
            InertialSpringSpec::new(0.15, 1.35),
            CanvasDampingRegime::Overdamped,
        ),
    ];
    for (spec, expected_regime) in specs {
        assert_eq!(spec.regime(), expected_regime);
        let mut axis = InertialAxis::new(spec, 0.0);
        let gen = axis.retarget(1_000.0);
        assert!(!axis.is_settled());
        // Step at worst-case coarse frame dt = 1/30 s where bare semi-implicit Euler explodes.
        for _ in 0..240 {
            let pos = axis.step(MAX_MOTION_DT, CanvasMotionPolicy::Spring);
            assert!(pos.is_finite());
            assert!(pos.abs() < 2_000.0, "divergence detected: pos={pos}");
        }
        assert!(axis.is_settled());
        assert_eq!(axis.position(), 1_000.0);
        assert_eq!(axis.velocity(), 0.0);
        assert!(axis.is_complete_for(gen));
    }
}

#[test]
fn x5_c1_retarget_continuity_and_generation_fencing() {
    let mut axis = InertialAxis::new(InertialSpringSpec::snappy_pan(), 0.0);
    let gen_open = axis.retarget(400.0);

    // Advance partway (~25%–50%), then reverse mid-flight.
    for _ in 0..5 {
        axis.step(1.0 / 60.0, CanvasMotionPolicy::Spring);
    }
    let pos_before = axis.position();
    let vel_before = axis.velocity();
    assert!(pos_before > 10.0 && pos_before < 390.0);
    assert!(vel_before > 0.0);

    let gen_reverse = axis.retarget(0.0);
    assert_ne!(gen_open, gen_reverse);
    // Exact C^1 continuity at retarget boundary: zero jump in position OR velocity!
    assert_eq!(axis.position(), pos_before);
    assert_eq!(axis.velocity(), vel_before);

    // Next step must smoothly decelerate without teleporting.
    let dt = 1.0 / 60.0;
    axis.step(dt, CanvasMotionPolicy::Spring);
    assert!((axis.position() - pos_before).abs() < vel_before.abs() * dt * 2.0 + 10.0);

    // Rapid A <-> B <-> A flips converge cleanly.
    let mut last_gen = gen_reverse;
    for flip in 0..6 {
        last_gen = axis.retarget(if flip % 2 == 0 { 300.0 } else { 50.0 });
        axis.step(dt, CanvasMotionPolicy::Spring);
        assert!(axis.position().is_finite() && axis.velocity().is_finite());
    }
    for _ in 0..180 {
        axis.step(dt, CanvasMotionPolicy::Spring);
    }
    assert!(axis.is_settled());
    assert_eq!(axis.position(), 50.0);

    // Stale generation callbacks MUST NOT fire; only the latest generation fires.
    let mut stale_fired = false;
    assert!(!axis.complete_if_fenced(gen_open, || stale_fired = true));
    assert!(!axis.complete_if_fenced(gen_reverse, || stale_fired = true));
    assert!(!stale_fired);

    let mut current_fired = false;
    assert!(axis.complete_if_fenced(last_gen, || current_fired = true));
    assert!(current_fired);
}

#[test]
fn x5_motion_policies_reduced_crossfade_and_instant() {
    let mut instant = InertialAxis::new(InertialSpringSpec::scroll_inertia(), 0.0);
    instant.retarget(500.0);
    let pos = instant.step(1.0 / 60.0, CanvasMotionPolicy::Instant);
    assert_eq!(pos, 500.0);
    assert!(instant.is_settled());

    let mut reduced = InertialAxis::new(InertialSpringSpec::snappy_pan(), 0.0);
    reduced.retarget(500.0);
    let mut prev = 0.0;
    for _ in 0..120 {
        let p = reduced.step(1.0 / 60.0, CanvasMotionPolicy::ReducedCrossfade);
        assert!(
            p >= prev && p <= 500.0,
            "non-monotonic or overshoot: {prev} -> {p}"
        );
        prev = p;
    }
    assert!(reduced.is_settled());
    assert_eq!(reduced.position(), 500.0);
}

#[test]
fn viewport_motion_keeps_cursor_anchor_locked_across_animated_zoom_and_midflight_resize() {
    let initial = CanvasViewport::new(
        CanvasPoint::new(20_000.0, 100.0),
        0.1,
        1.0,
        CanvasSize::new(1_280.0, 720.0),
        HiDpiScale::new(2.0),
        ViewportLimits {
            min_zoom_x: 0.01,
            max_zoom_x: 4.0,
            min_zoom_y: 0.5,
            max_zoom_y: 8.0,
            world_bounds: None,
            clamp_policy: BoundsClampPolicy::Contain,
        },
    );
    let cursor = CanvasPoint::new(640.0, 360.0);
    let anchored_world = initial.screen_to_world(cursor);

    let mut motion = ViewportMotion::new(initial, CanvasMotionPolicy::Spring);
    let gen1 = motion.zoom_at_screen(cursor, 2.0, 1.5);
    assert!(motion.is_animating());

    for frame in 0..10 {
        let v = motion.step(1.0 / 60.0);
        let now = v.screen_to_world(cursor);
        assert!(
            (now.x - anchored_world.x).abs() < 1.0e-5,
            "frame {frame} x drift: {now:?} vs {anchored_world:?}"
        );
        assert!(
            (now.y - anchored_world.y).abs() < 1.0e-5,
            "frame {frame} y drift: {now:?} vs {anchored_world:?}"
        );
    }

    // Mid-flight second wheel click + viewport resize must preserve anchor and C^1 zoom velocity!
    let vel_before = motion.zoom_velocity_log();
    assert!(vel_before.x > 0.0);
    motion.set_viewport_size(CanvasSize::new(1_440.0, 800.0), HiDpiScale::new(1.5));
    let gen2 = motion.zoom_at_screen(cursor, 1.5, 1.0);
    assert_ne!(gen1, gen2);
    assert_eq!(motion.zoom_velocity_log(), vel_before);

    for frame in 0..180 {
        let v = motion.step(1.0 / 60.0);
        let now = v.screen_to_world(cursor);
        assert!(
            (now.x - anchored_world.x).abs() < 1.0e-5,
            "post-retarget frame {frame} drift: {now:?} vs {anchored_world:?}"
        );
    }
    assert!(!motion.is_animating());
    assert!(motion.is_complete_for(gen2));
    assert!((motion.viewport().zoom_x() - 0.3).abs() < 1.0e-4);
    assert!((motion.viewport().zoom_y() - 1.5).abs() < 1.0e-4);
}

#[test]
fn viewport_motion_kinetic_flick_coasts_exponentially_and_arrests_at_bounds() {
    let bounds = CanvasRect::new(0.0, 0.0, 50_000.0, 2_000.0);
    let start = CanvasViewport::new(
        CanvasPoint::new(10_000.0, 200.0),
        0.5,
        1.0,
        CanvasSize::new(1_000.0, 500.0),
        HiDpiScale::ONE,
        ViewportLimits {
            world_bounds: Some(bounds),
            clamp_policy: BoundsClampPolicy::Contain,
            ..ViewportLimits::default()
        },
    );
    let mut motion = ViewportMotion::new(start, CanvasMotionPolicy::Spring);
    let gen = motion.flick_screen(1_500.0, 0.0);
    let mut prev_x = start.origin_x();
    for _ in 0..180 {
        let v = motion.step(1.0 / 60.0);
        // Critically damped kinetic flick must advance monotonically with zero overshoot.
        assert!(v.origin_x() >= prev_x - 1.0e-9);
        prev_x = v.origin_x();
    }
    assert!(motion.is_complete_for(gen));
    assert!(motion.viewport().origin_x() > start.origin_x() + 50.0);

    // Aggressive flick straight into left wall x = 0 arrests cleanly at 0.0 without NaN or negative origin.
    motion.flick_screen(-500_000.0, -500_000.0);
    for _ in 0..240 {
        let v = motion.step(1.0 / 60.0);
        assert!(v.origin_x() >= 0.0 && v.origin_x().is_finite());
        assert!(v.origin_y() >= 0.0 && v.origin_y().is_finite());
    }
    assert!(!motion.is_animating());
    assert_eq!(motion.viewport().origin_x(), 0.0);
    assert_eq!(motion.viewport().origin_y(), 0.0);
}

#[test]
fn existing_gesture_harmony_and_interpret_are_hardened_against_extreme_values() {
    let harmony = Harmony::new(11, Scale::Major).unwrap();
    // Extreme i32 degrees & pitches must not overflow.
    let _ = harmony.degree_at_or_below(i32::MIN);
    let _ = harmony.degree_at_or_below(i32::MAX);
    let _ = harmony.pitch_of_degree(i32::MIN);
    let _ = harmony.pitch_of_degree(i32::MAX);
    assert!(harmony.contains(harmony.snap(f32::NAN)));
    assert!(harmony.contains(harmony.snap(f32::INFINITY)));
    assert!(harmony.contains(harmony.snap(f32::NEG_INFINITY)));

    // Extreme tick spans near MAX_TIME / i64::MAX must never overflow in Gesture::sample or interpret.
    let near_max = Tick(i64::MAX - 200);
    let at_max = Tick(i64::MAX);
    let g = Gesture::new(vec![
        GesturePoint::new(near_max, 60.0, 0.5, 0),
        GesturePoint::new(at_max, 72.0, 0.9, 100),
    ])
    .unwrap();
    assert_eq!(g.len(), 2);
    assert!(!g.is_empty());
    assert_eq!(g.tick_span(), (near_max, at_max));
    assert_eq!(g.pitch_range(), (60.0, 72.0));
    let mid = g.sample(Tick(i64::MAX - 100));
    assert!((mid.pitch - 66.0).abs() < 1.0e-3);
    assert!((mid.pressure - 0.7).abs() < 1.0e-3);

    for brush in [
        Brush::Melody {
            step: Tick(480),
            gate: 0.8,
        },
        Brush::Chord {
            step: Tick(960),
            voices: 3,
        },
        Brush::Scatter {
            density: 2.0,
            spread: 4.0,
        },
        Brush::Pulse {
            step: Tick(480),
            accent_every: 4,
        },
    ] {
        let stroke = Stroke::new(StrokeId(99), brush, g.clone()).unwrap();
        let notes = stroke.interpret(harmony);
        for note in &notes {
            assert!(harmony.contains(note.pitch));
            assert!(note.end().0 >= note.start.0);
        }
    }

    // Large tick span (> 2^40) preserves accurate midpoint interpolation in f64.
    let wide = Gesture::new(vec![
        GesturePoint::new(Tick(0), 40.0, 0.2, 0),
        GesturePoint::new(Tick(MAX_TIME), 80.0, 0.8, 10_000),
    ])
    .unwrap();
    let half = wide.sample(Tick(MAX_TIME / 2));
    assert!((half.pitch - 60.0).abs() < 1.0e-3);
    assert!((half.pressure - 0.5).abs() < 1.0e-3);
}
