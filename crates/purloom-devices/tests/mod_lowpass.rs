mod common;
mod modsupport;

use std::f64::consts::TAU;

use modsupport::{build, call, def, flat, period, silent, Case, Rng, RATES};
use purloom_devices::{Frame, PortIn, Rig, Slope};

type Coefficients = ([f64; 3], [f64; 2]);

fn rbj(cutoff: f64, q: f64, rate: f64) -> Coefficients {
    let w = TAU * cutoff.min(0.45 * rate) / rate;
    let (alpha, c) = (w.sin() / (2.0 * q), w.cos());
    let a0 = 1.0 + alpha;
    let b = (1.0 - c) / 2.0 / a0;
    ([b, 2.0 * b, b], [-2.0 * c / a0, (1.0 - alpha) / a0])
}

fn direct_form_one(input: &[f32], (b, a): Coefficients) -> Vec<f64> {
    let (mut x, mut y) = ([0.0f64; 2], [0.0f64; 2]);
    let mut step = |n: f64| {
        let v = b[0] * n + b[1] * x[0] + b[2] * x[1] - a[0] * y[0] - a[1] * y[1];
        (x, y) = ([n, x[0]], [v, y[0]]);
        v
    };
    input
        .iter()
        .map(|sample| step(f64::from(*sample)))
        .collect()
}

fn transposed(input: &[f32], rate: f64, schedule: &dyn Fn(usize) -> (f64, f64)) -> Vec<f64> {
    let (mut s, mut b, mut a) = ([0.0f64; 2], [0.0; 3], [0.0; 2]);
    let mut out = Vec::new();
    for (i, sample) in input.iter().enumerate() {
        if i % 32 == 0 {
            let (cutoff, q) = schedule(i / 32);
            (b, a) = rbj(cutoff, q, rate);
        }
        let x = f64::from(*sample);
        let y = b[0] * x + s[0];
        s = [b[1] * x - a[0] * y + s[1], b[2] * x - a[1] * y];
        out.push(y);
    }
    out
}

fn magnitude((b, a): Coefficients, w: f64) -> f64 {
    let (c1, s1, c2, s2) = (w.cos(), w.sin(), (2.0 * w).cos(), (2.0 * w).sin());
    let num = (b[0] + b[1] * c1 + b[2] * c2).hypot(b[1] * s1 + b[2] * s2);
    num / (1.0 + a[0] * c1 + a[1] * c2).hypot(a[0] * s1 + a[1] * s2)
}

fn noise(seed: u64, len: usize) -> Vec<f32> {
    let mut rng = Rng::new(seed);
    (0..len).map(|_| rng.sample()).collect()
}

fn run(rate: u32, params: &[(usize, &[f32])], input: &[f32], seed: u64) -> Vec<f32> {
    let lowpass = def("purloom.lowpass");
    let mut rig = Rig::new(&lowpass.description, rate).cuts(seed);
    rig.feed_audio(0, 0, input);
    params
        .iter()
        .for_each(|(index, schedule)| rig.set_param(*index, schedule));
    rig.run(rig.build(lowpass.build).as_mut(), input.len());
    rig.audio_out(1, 0).to_vec()
}

fn close(got: f32, want: f64) -> bool {
    (f64::from(got) - want).abs() <= 1e-5 * want.abs() + 1e-9
}

#[test]
fn the_time_response_matches_an_f64_direct_form_simulation_within_1e_5() {
    let input = noise(0x4C50, 6000);
    for rate in RATES {
        for cutoff in [20.0, 1_000.0, 19_845.0, 20_000.0] {
            for q in [0.1, 0.707, 5.0, 40.0] {
                let got = run(rate, &[(0, &[cutoff]), (1, &[q])], &input, 5);
                let want = direct_form_one(&input, rbj(cutoff.into(), q.into(), rate.into()));
                let bad = got.iter().zip(&want).position(|(g, w)| !close(*g, *w));
                assert_eq!(bad, None, "{rate} {cutoff} {q}");
            }
        }
    }
}

#[test]
fn a_sine_comes_out_with_the_analytic_magnitude_at_the_edge_cutoffs() {
    const WINDOW: usize = 4800;
    const SETTLE: usize = 48_000;
    for rate in RATES {
        for cutoff in [20.0f32, 1_000.0, 20_000.0] {
            for ratio in [0.5, 1.0, 2.0, 8.0] {
                let cycles = (f64::from(cutoff) * ratio * WINDOW as f64 / f64::from(rate)).round();
                let f = f64::from(rate) * cycles.max(1.0) / WINDOW as f64;
                if f > 0.4 * f64::from(rate) {
                    continue;
                }
                let w = TAU * f / f64::from(rate);
                let input: Vec<f32> = (0..SETTLE + WINDOW)
                    .map(|n| (0.5 * (w * n as f64).sin()) as f32)
                    .collect();
                let out = run(rate, &[(0, &[cutoff])], &input, 6);
                let project = |(re, im): (f64, f64), n: usize| {
                    let (sin, cos) = (w * n as f64).sin_cos();
                    (re + f64::from(out[n]) * cos, im + f64::from(out[n]) * sin)
                };
                let (re, im) = (SETTLE..SETTLE + WINDOW).fold((0.0, 0.0), project);
                let amplitude = 2.0 * re.hypot(im) / WINDOW as f64;
                let want = 0.5 * magnitude(rbj(cutoff.into(), 0.707f32.into(), rate.into()), w);
                assert!(
                    (amplitude - want).abs() <= 1e-5 * want + 1e-7,
                    "{rate} {cutoff} {f}: {amplitude} against {want}"
                );
            }
        }
    }
}

#[test]
fn coefficients_follow_the_period_end_value_with_state_continuity() {
    let input = noise(0x5343, 3200);
    let cutoffs = [1_000.0f32, 300.0, 8_000.0, 50.0, 12_000.0, 20.0, 20_000.0];
    let qs = [0.707f32, 5.0, 0.2, 20.0, 1.0];
    let at = |schedule: &[f32], k: usize| f64::from(schedule[k.min(schedule.len() - 1)]);
    for rate in RATES {
        let got = run(rate, &[(0, &cutoffs), (1, &qs)], &input, 7);
        let want = transposed(&input, rate.into(), &|k| (at(&cutoffs, k), at(&qs, k)));
        assert_eq!(
            got.iter().zip(&want).position(|(g, w)| !close(*g, *w)),
            None,
            "{rate}"
        );
    }
}

#[test]
fn a_cutoff_above_forty_five_percent_of_the_rate_is_clamped_inside_the_module() {
    let input = noise(0x434C, 2000);
    assert_eq!(
        run(44_100, &[(0, &[20_000.0])], &input, 8),
        run(44_100, &[(0, &[19_845.0])], &input, 9)
    );
    assert!(run(8_000, &[(0, &[20_000.0])], &input, 10)
        .iter()
        .all(|x| x.abs() < 100.0));
}

#[test]
fn the_impulse_response_never_leaves_denormals_and_rings_out_within_the_tail() {
    for (cutoff, q) in [
        (20.0f32, 40.0f32),
        (1_000.0, 0.707),
        (20_000.0, 0.1),
        (200.0, 5.0),
        (10_000.0, 0.5),
        (3_000.0, 0.5),
        (19_000.0, 0.52),
    ] {
        for rate in RATES {
            let tail = build(&def("purloom.lowpass"), rate, &[cutoff, q]).tail_frames() as usize;
            assert!(
                tail > 0 && tail as f64 <= 10.0 * f64::from(rate) + 1.0,
                "{cutoff} {q} {rate}: {tail}"
            );
            let mut impulse = vec![0.0f32; (tail + 2_000).max(4_000)];
            impulse[0] = 1.0;
            let out = run(rate, &[(0, &[cutoff]), (1, &[q])], &impulse, 11);
            let peak = out.iter().fold(0.0f32, |m, x| m.max(x.abs()));
            assert!(
                out.iter()
                    .all(|x| *x == 0.0 || x.abs() >= f32::MIN_POSITIVE),
                "denormal output"
            );
            assert!(
                out[tail..].iter().all(|x| x.abs() <= 1e-6 * peak),
                "{cutoff} {q} {rate} rings past {tail}"
            );
            let exact = direct_form_one(&impulse, rbj(cutoff.into(), q.into(), rate.into()));
            let top = exact.iter().fold(0.0f64, |m, x| m.max(x.abs()));
            let settled = exact
                .iter()
                .rposition(|x| x.abs() > 1e-6 * top)
                .map_or(0, |last| last + 1);
            assert!(
                settled < tail && tail <= 3 * settled + 16,
                "{cutoff} {q} {rate}: tail {tail} against the exact ring-out {settled}"
            );
        }
    }
}

#[test]
fn an_impulse_response_ends_in_exact_zeros_just_above_the_flush_floor() {
    let mut impulse = vec![0.0f32; 4_000];
    impulse[0] = 1.0;
    for rate in RATES {
        let out = run(rate, &[(0, &[1_000.0]), (1, &[0.707])], &impulse, 12);
        let last = out.iter().rposition(|x| *x != 0.0).unwrap();
        let magnitude = out[last].abs();
        assert!(
            last < 3_000 && (1e-30..1e-27).contains(&magnitude),
            "{rate} {last} {magnitude}"
        );
    }
}

#[test]
fn the_lowpass_keeps_the_module_contract() {
    let input = noise(0x4B50, 4096);
    let poisoned: Vec<f32> = (0..4096)
        .map(|i| match i {
            100..=119 => f32::NAN,
            120..=139 => f32::INFINITY,
            140..=159 => f32::NEG_INFINITY,
            _ => input[i],
        })
        .collect();
    let schedules = |rig: &mut Rig| {
        rig.set_param(
            0,
            &[1_000.0, 300.0, 8_000.0, 50.0, 12_000.0, 20.0, 20_000.0],
        );
        rig.set_param(1, &[0.707, 5.0, 0.2, 40.0, 1.0]);
    };
    let setup = |rig: &mut Rig| {
        rig.feed_audio(0, 0, &input);
        schedules(rig);
    };
    let burst = |rig: &mut Rig| {
        rig.feed_audio(0, 0, &poisoned);
        schedules(rig);
    };
    Case::new(def("purloom.lowpass"), 4096, &setup)
        .burst(&burst, 160)
        .stateful()
        .check();
}

#[test]
fn adopt_keeps_the_cutoff_the_previous_instance_applied_until_the_next_tick() {
    let lowpass = def("purloom.lowpass");
    let input = noise(0xAD07, 32);
    let ins = [
        PortIn {
            audio: [&input, &[]],
            control: Slope::default(),
            events: &[],
        },
        silent(),
    ];
    let swept = [flat(6_000.0), flat(3.0)];
    let running = || {
        let mut module = build(&lowpass, 48_000, &[1_000.0, 0.707]);
        call(module.as_mut(), period(0), &ins, &swept);
        module
    };
    let (mut previous, mut reference) = (running(), running());
    let mut adopting = build(&lowpass, 48_000, &[200.0, 8.0]);
    assert!(adopting.adopt(&mut *previous));
    let inside = Frame {
        frames: 25,
        offset: 7,
        tick: None,
        grid: 7,
        ..period(0)
    };
    let got = call(adopting.as_mut(), inside, &ins, &swept);
    let want = call(reference.as_mut(), inside, &ins, &swept);
    let bits = |out: &modsupport::Out| out.audio[1].iter().map(|s| s.to_bits()).collect::<Vec<_>>();
    assert_eq!(bits(&got), bits(&want));
    assert!(want.audio[1].iter().any(|&sample| sample != 0.0));
}
