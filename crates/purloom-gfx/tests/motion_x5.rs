use purloom_gfx::{
    DampingRegime, MotionPolicy, Point, Rect, Spring, Spring2D, SpringRect, SpringSpec,
    MAX_SPRING_DT,
};

#[test]
fn analytical_oscillator_satisfies_ode_and_semigroup_property_across_all_three_regimes() {
    let specs = [
        (SpringSpec::new(0.25, 0.5), DampingRegime::Underdamped),
        (SpringSpec::new(0.22, 0.90), DampingRegime::Underdamped),
        (SpringSpec::new(0.18, 1.0), DampingRegime::CriticallyDamped),
        (SpringSpec::new(0.20, 1.5), DampingRegime::Overdamped),
        (SpringSpec::new(0.08, 1.05), DampingRegime::Overdamped),
    ];

    for (spec, expected_regime) in specs {
        assert_eq!(spec.regime(), expected_regime);

        // 1. Semigroup composition property: Phi(dt2, Phi(dt1, (y0, v0))) == Phi(dt1 + dt2, (y0, v0)).
        let (y0, v0) = (120.0_f64, -45.0_f64);
        let (dt1, dt2) = (0.017_f64, 0.029_f64);
        let (y1, v1) = spec.evaluate(y0, v0, dt1);
        let (y_seq, v_seq) = spec.evaluate(y1, v1, dt2);
        let (y_dir, v_dir) = spec.evaluate(y0, v0, dt1 + dt2);
        assert!(
            (y_seq - y_dir).abs() < 1e-10,
            "{expected_regime:?}: y_seq={y_seq} vs y_dir={y_dir}"
        );
        assert!(
            (v_seq - v_dir).abs() < 1e-9,
            "{expected_regime:?}: v_seq={v_seq} vs v_dir={v_dir}"
        );

        // 2. Central finite-difference check against x'' + 2*zeta*omega*x' + omega^2*x == 0.
        let t = 0.05_f64;
        let h = 1e-6_f64;
        let (ym, vm) = spec.evaluate(y0, v0, t - h);
        let (y, v) = spec.evaluate(y0, v0, t);
        let (yp, vp) = spec.evaluate(y0, v0, t + h);
        let dy_dt = (yp - ym) / (2.0 * h);
        let dv_dt = (vp - vm) / (2.0 * h);
        assert!((dy_dt - v).abs() < 1e-5, "dy/dt={dy_dt} vs v={v}");

        let omega = spec.angular_frequency();
        let zeta = f64::from(spec.damping_ratio);
        let residual = dv_dt + 2.0 * zeta * omega * v + omega * omega * y;
        assert!(
            residual.abs() < 1e-3,
            "{expected_regime:?}: ODE residual={residual}"
        );
    }
}

#[test]
fn regime_boundary_near_critical_damping_is_continuous() {
    let under = SpringSpec::new(0.20, 0.999_8);
    let crit = SpringSpec::new(0.20, 1.0);
    let over = SpringSpec::new(0.20, 1.000_2);
    assert_eq!(under.regime(), DampingRegime::Underdamped);
    assert_eq!(crit.regime(), DampingRegime::CriticallyDamped);
    assert_eq!(over.regime(), DampingRegime::Overdamped);

    let (yu, vu) = under.evaluate(100.0, 25.0, 0.04);
    let (yc, vc) = crit.evaluate(100.0, 25.0, 0.04);
    let (yo, vo) = over.evaluate(100.0, 25.0, 0.04);
    assert!((yu - yc).abs() < 0.05, "yu={yu} yc={yc}");
    assert!((yo - yc).abs() < 0.05, "yo={yo} yc={yc}");
    assert!((vu - vc).abs() < 0.5, "vu={vu} vc={vc}");
    assert!((vo - vc).abs() < 0.5, "vo={vo} vc={vc}");
}

#[test]
fn undamped_oscillator_conserves_mechanical_energy() {
    let spec = SpringSpec::new(0.5, 0.0);
    let omega = spec.angular_frequency();
    let (y0, v0) = (10.0_f64, 5.0_f64);
    let e0 = 0.5 * v0 * v0 + 0.5 * omega * omega * y0 * y0;
    for k in 1..=20 {
        let (y, v) = spec.evaluate(y0, v0, k as f64 * 0.037);
        let ek = 0.5 * v * v + 0.5 * omega * omega * y * y;
        assert!((ek - e0).abs() / e0 < 1e-12, "step {k}: e0={e0} ek={ek}");
    }
}

#[test]
fn unconditionally_stable_at_max_dt_where_semi_implicit_euler_diverges() {
    // T = 0.10 s => omega_0 = 62.83 rad/s => omega_0 * (1/30) = 2.094 > 2 (Euler unstable!).
    let spec = SpringSpec::new(0.10, 0.88);
    let mut spring = Spring::new(spec, 0.0);
    spring.retarget(200.0);
    for _ in 0..60 {
        spring.step(MAX_SPRING_DT);
        assert!(spring.position().is_finite());
        assert!(spring.position() > -50.0 && spring.position() < 260.0);
    }
    assert!(spring.is_settled());
    assert_eq!(spring.position(), 200.0);
    assert_eq!(spring.velocity(), 0.0);
}

#[test]
fn critical_and_overdamped_presets_converge_without_overshoot() {
    for spec in [
        SpringSpec::precision_splitter(),
        SpringSpec::meter_ballistics(),
        SpringSpec::scroll_inertia(),
    ] {
        let mut spring = Spring::new(spec, 0.0);
        spring.retarget(100.0);
        let mut prev = 0.0_f32;
        for _ in 0..180 {
            let pos = spring.step(1.0 / 60.0);
            assert!(pos >= prev - 1e-4, "non-monotonic step: {prev} -> {pos}");
            assert!(pos <= 100.0 + 1e-4, "overshoot detected: {pos}");
            prev = pos;
        }
        assert!(spring.is_settled());
        assert_eq!(spring.position(), 100.0);
    }
}

#[test]
fn retarget_preserves_c1_velocity_and_fences_stale_completions() {
    let mut spring = Spring::new(SpringSpec::snappy_drawer(), 0.0);
    let gen1 = spring.retarget(100.0);
    assert_eq!(gen1, 1);

    // Advance mid-flight so velocity is strongly positive.
    for _ in 0..4 {
        spring.step(1.0 / 60.0);
    }
    let pos_before = spring.position();
    let vel_before = spring.velocity();
    assert!(
        vel_before > 100.0,
        "expected active velocity, got {vel_before}"
    );
    assert!(!spring.is_settled());

    // Retarget backward mid-flight: position and velocity MUST remain bit-identical.
    let gen2 = spring.retarget(0.0);
    assert_eq!(gen2, 2);
    assert_eq!(spring.position(), pos_before);
    assert_eq!(spring.velocity(), vel_before);
    assert!(!spring.is_complete_for(gen1));
    assert!(!spring.is_complete_for(gen2));

    // Step until settled on gen2.
    for _ in 0..180 {
        spring.step(1.0 / 60.0);
    }
    assert!(spring.is_settled());
    assert_eq!(spring.position(), 0.0);

    // Completion callback fenced on stale gen1 MUST no-op; gen2 MUST fire.
    let mut stale_fired = false;
    let mut current_fired = false;
    assert!(!spring.complete_if_fenced(gen1, || stale_fired = true));
    assert!(spring.complete_if_fenced(gen2, || current_fired = true));
    assert!(!stale_fired);
    assert!(current_fired);
}

#[test]
fn rest_snap_requires_both_position_and_velocity_within_epsilons() {
    let spec = SpringSpec::new(0.25, 0.5).with_rest_epsilons(1e-2, 1e-2);
    // Starting exactly at target (y = 0) with high velocity must NOT snap to rest.
    let mut spring = Spring::with_velocity(spec, 50.0, 50.0, 400.0);
    assert!(!spring.is_settled());
    spring.step(1.0 / 60.0);
    assert!(spring.position() > 52.0);
}

#[test]
fn step_clamps_dt_and_respects_motion_policies() {
    // Large dt > MAX_SPRING_DT behaves identically to MAX_SPRING_DT.
    let mut a = Spring::new(SpringSpec::snappy_drawer(), 0.0);
    let mut b = Spring::new(SpringSpec::snappy_drawer(), 0.0);
    a.retarget(100.0);
    b.retarget(100.0);
    assert_eq!(a.step(5.0), b.step(MAX_SPRING_DT));
    assert_eq!(a.step(-1.0), a.position());
    assert_eq!(a.step(f32::NAN), a.position());

    // Instant policy snaps immediately.
    let mut instant = Spring::new(SpringSpec::snappy_drawer(), 0.0);
    instant.retarget(100.0);
    assert_eq!(
        instant.step_with_policy(1.0 / 60.0, MotionPolicy::Instant),
        100.0
    );
    assert!(instant.is_settled());

    // ReducedCrossfade is strictly monotonic with zero overshoot even for underdamped spec.
    let mut reduced = Spring::new(SpringSpec::new(0.20, 0.3), 0.0);
    reduced.retarget(100.0);
    let mut prev = 0.0_f32;
    for _ in 0..120 {
        let p = reduced.step_with_policy(1.0 / 60.0, MotionPolicy::ReducedCrossfade);
        assert!(p >= prev && p <= 100.0);
        prev = p;
    }
    assert!(reduced.is_settled());
    assert_eq!(reduced.position(), 100.0);
}

#[test]
fn spring_2d_and_spring_rect_track_presentation_geometry_and_fencing() {
    let mut p = Spring2D::new(SpringSpec::snappy_drawer(), Point::new(0.0, 0.0));
    let g = p.retarget(Point::new(80.0, -40.0));
    for _ in 0..180 {
        p.step(1.0 / 60.0);
    }
    assert!(p.is_complete_for(g));
    assert_eq!(p.position(), Point::new(80.0, -40.0));

    let mut r = SpringRect::new(
        SpringSpec::precision_splitter(),
        Rect::new(10.0, 20.0, 360.0, 220.0),
    );
    let gr = r.retarget(Rect::new(120.0, 80.0, 480.0, 300.0));
    for _ in 0..180 {
        r.step(1.0 / 60.0);
    }
    assert!(r.is_complete_for(gr));
    assert_eq!(r.presentation_rect(), Rect::new(120.0, 80.0, 480.0, 300.0));

    // Stiffness/damping factory maps to snappy underdamped range.
    let from_kc = SpringSpec::from_stiffness_damping(450.0, 38.0);
    assert!(from_kc.damping_ratio > 0.85 && from_kc.damping_ratio < 0.95);
}
