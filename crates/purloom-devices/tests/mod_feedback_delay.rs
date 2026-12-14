mod common;
mod modsupport;

use modsupport::{build, call, def, flat, period, silent, Case, RATES};
use purloom_devices::modulator::CONTROL_FRAMES;
use purloom_devices::routing::{Route, RoutingBuilder, RoutingError, Scope, Target};
use purloom_devices::{Frame, PortIn, Rig};

#[test]
fn block_mode_delays_by_exact_control_frames_across_rates() {
    for rate in RATES {
        let params = [1.0, 0.0, 1.0, 1.0]; // Block (32), delay 0s, gain 1.0, dry_wet 1.0
        let fd = def("purloom.feedback_delay");
        let mut rig = Rig::new(&fd.description, rate).cuts(42);
        let mut input = vec![0.0; 128];
        for (i, sample) in input.iter_mut().enumerate() {
            *sample = (i + 1) as f32 * 0.01;
        }
        rig.feed_audio(0, 0, &input);
        for (idx, &v) in params.iter().enumerate() {
            rig.set_param(idx, &[v]);
        }
        let mut rt = rig.build(fd.build);
        rig.run(rt.as_mut(), 128);
        let out = rig.audio_out(1, 0);
        assert!(out[..CONTROL_FRAMES as usize].iter().all(|&s| s == 0.0));
        for i in (CONTROL_FRAMES as usize)..128 {
            assert_eq!(
                out[i].to_bits(),
                input[i - CONTROL_FRAMES as usize].to_bits(),
                "rate {rate} frame {i}"
            );
        }
    }
}

#[test]
fn sample_mode_delays_by_one_sample_and_sanitizes_bad_inputs() {
    let params = [0.0, 0.0, 1.0, 1.0]; // Sample (1), delay 0s, gain 1.0, dry_wet 1.0
    let mut rt = build(&def("purloom.feedback_delay"), 48_000, &params);
    let mut input = [0.0f32; 32];
    input[0] = 0.5;
    input[1] = f32::NAN;
    input[2] = f32::INFINITY;
    input[3] = 1e-35; // subnormal -> 0.0
    input[4] = -0.25;
    let ins = [
        PortIn {
            audio: [&input, &[]],
            ..silent()
        },
        silent(),
    ];
    let slopes = params.map(flat);
    let out = call(rt.as_mut(), period(0), &ins, &slopes);
    let audio = &out.audio[1];
    assert_eq!(audio[0], 0.0);
    assert_eq!(audio[1], 0.5);
    assert_eq!(audio[2], 0.0);
    assert_eq!(audio[3], 0.0);
    assert_eq!(audio[4], 0.0);
    assert_eq!(audio[5], -0.25);

    let frame = Frame {
        frames: 4,
        offset: 0,
        tick: None,
        ..period(0)
    };
    let _ = call(rt.as_mut(), frame, &ins, &slopes);
}

#[test]
fn delay_seconds_and_dry_wet_mix_follow_parameter_contract() {
    let rate = 48_000;
    let params = [0.0, 0.01, 0.5, 1.0]; // 10 ms = 480 samples, gain = 0.5
    let fd = def("purloom.feedback_delay");
    let mut rig = Rig::new(&fd.description, rate);
    let mut input = vec![0.0f32; 600];
    input[0] = 1.0;
    rig.feed_audio(0, 0, &input);
    for (idx, &v) in params.iter().enumerate() {
        rig.set_param(idx, &[v]);
    }
    let mut rt = rig.build(fd.build);
    rig.run(rt.as_mut(), 600);
    let out = rig.audio_out(1, 0);
    assert!(out[..480].iter().all(|&s| s == 0.0));
    assert_eq!(out[480], 0.5);
    assert_eq!(rt.tail_frames(), 480);

    // dry_wet = 0.0 passes dry input directly
    let dry_params = [1.0, 0.0, 1.0, 0.0];
    let mut dry_rig = Rig::new(&fd.description, rate);
    dry_rig.feed_audio(0, 0, &input);
    for (idx, &v) in dry_params.iter().enumerate() {
        dry_rig.set_param(idx, &[v]);
    }
    let mut dry_rt = dry_rig.build(fd.build);
    dry_rig.run(dry_rt.as_mut(), 64);
    assert_eq!(dry_rig.audio_out(1, 0)[0], 1.0);
}

#[test]
fn feedback_delay_passes_the_full_stateful_module_contract() {
    Case::new(def("purloom.feedback_delay"), 256, &|rig| {
        let signal: Vec<f32> = (0..256).map(|i| (i as f32 * 0.05).sin()).collect();
        rig.feed_audio(0, 0, &signal);
    })
    .stateful()
    .check();
}

#[test]
fn routing_builder_allows_cycle_cut_loops_and_still_rejects_unannotated_cycles() {
    let mut bad = RoutingBuilder::new();
    let a = bad.add_node(Scope::Global).unwrap();
    let b = bad.add_node(Scope::Global).unwrap();
    bad.add_route(Route::new(a, Target::Node(b, 0), 1.0))
        .unwrap();
    bad.add_route(Route::new(b, Target::Node(a, 0), 1.0))
        .unwrap();
    assert!(matches!(bad.compile(), Err(RoutingError::Cycle { .. })));

    let mut good = RoutingBuilder::new();
    let n0 = good.add_node(Scope::Global).unwrap();
    let cut = good.add_cycle_cut_node(Scope::Global).unwrap();
    assert!(!good.is_cycle_cut_node(n0));
    assert!(good.is_cycle_cut_node(cut));
    good.add_route(Route::new(n0, Target::Node(cut, 0), 1.0))
        .unwrap();
    good.add_route(Route::new(cut, Target::Node(n0, 0), 0.5))
        .unwrap();
    let plan = good.compile().unwrap();
    assert!(!plan.is_cycle_cut(n0));
    assert!(plan.is_cycle_cut(cut));
    assert_eq!(plan.temporal_edge_count(), 1);
    // Cycle-cut read happens before downstream node n0
    assert_eq!(plan.order(), &[cut, n0]);
}

#[test]
fn one_second_delay_at_96khz_delays_by_exact_96000_samples() {
    let rate = 96_000;
    let params = [0.0, 1.0, 1.0, 1.0]; // Sample mode, 1.0 s delay, gain 1.0, wet 1.0
    let fd = def("purloom.feedback_delay");
    let total = 96_032;
    let mut rig = Rig::new(&fd.description, rate);
    let mut input = vec![0.0f32; total];
    input[0] = 0.75;
    input[1] = -0.25;
    rig.feed_audio(0, 0, &input);
    for (idx, &v) in params.iter().enumerate() {
        rig.set_param(idx, &[v]);
    }
    let mut rt = rig.build(fd.build);
    rig.run(rt.as_mut(), total);
    let out = rig.audio_out(1, 0);
    assert_eq!(rt.tail_frames(), 96_000);
    assert!(out[..96_000].iter().all(|&s| s == 0.0));
    assert_eq!(out[96_000], 0.75);
    assert_eq!(out[96_001], -0.25);
}

#[test]
fn adopt_rejects_mismatched_sample_rates_even_with_equal_buffer_capacity() {
    let fd = def("purloom.feedback_delay");
    let params = [0.0, 0.5, 1.0, 1.0];
    let mut rt_44k = build(&fd, 44_100, &params);
    let mut rt_48k = build(&fd, 48_000, &params);
    assert!(
        !rt_48k.adopt(rt_44k.as_mut()),
        "adopt must reject mismatched sample rates"
    );

    let mut rt_48k_other = build(&fd, 48_000, &params);
    assert!(
        rt_48k_other.adopt(rt_48k.as_mut()),
        "adopt must accept matching sample rates and capacities"
    );
}

fn seconds(frames: usize) -> f32 {
    frames as f32 / 48_000.0
}

#[test]
fn delay_edits_do_not_click_or_starve_when_retargeted() {
    const EDIT: usize = 1024;
    const N: usize = 3072;
    let fd = def("purloom.feedback_delay");
    let signal: Vec<_> = (0..N)
        .map(|i| 0.75 * (std::f32::consts::TAU * (i % 256) as f32 / 256.0).cos())
        .collect();
    let mut time = vec![seconds(256); EDIT / 32];
    time.extend([seconds(384); 16]);
    time.extend([64, 448, 288, 640, 320, 96, 704, 544].map(seconds));
    let render = |seed, swap| {
        let mut rig = Rig::new(&fd.description, 48_000).cuts(seed);
        rig.set_param(1, &time);
        rig.feed_audio(0, 0, &signal);
        let mut rt = rig.build(fd.build);
        let split = EDIT + 91;
        rig.run(rt.as_mut(), split);
        if swap {
            let mut next = build(&fd, 48_000, &[1.0, seconds(384), 1.0, 1.0]);
            assert_eq!(common::heap_events(|| assert!(next.adopt(rt.as_mut()))), 0);
            rt = next;
        }
        rig.run(rt.as_mut(), N - split);
        assert_eq!(rt.tail_frames(), 544);
        rig.audio_out(1, 0).to_vec()
    };
    let out = render(11, false);
    // The two read positions differ by half a cycle. A hard cut jumps by
    // 1.5 at the edit; the unprocessed tone moves by <0.019 per sample.
    for (i, pair) in out[EDIT - 1..].windows(2).enumerate() {
        assert!(
            pair[1].abs() <= 0.750001 && (pair[1] - pair[0]).abs() < 0.035,
            "discontinuity at {}: {pair:?}",
            EDIT + i
        );
    }
    assert_eq!(&out[256..EDIT], &signal[..EDIT - 256]);
    assert_eq!(&out[1408..1536], &signal[1408 - 384..1536 - 384]);
    assert_eq!(&out[2560..], &signal[2560 - 544..N - 544]);
    let swapped = render(42, true);
    assert_eq!(
        out.iter()
            .zip(&swapped)
            .position(|(a, b)| a.to_bits() != b.to_bits()),
        None,
        "moving the live ring changed the waveform"
    );
}

#[test]
fn delay_edits_adoption_preserves_the_fade_and_the_replacement_target() {
    let fd = def("purloom.feedback_delay");
    let mut rig = Rig::new(&fd.description, 48_000);
    let mut time = vec![seconds(256); 32];
    time.push(seconds(384));
    rig.set_param(1, &time);
    rig.feed_audio(0, 0, &[0.75; 768]);
    let mut old = rig.build(fd.build);
    rig.run(old.as_mut(), 1088);
    let previous = rig.audio_out(1, 0)[1087];
    // At frame 1024 the 256-frame tap has fallen silent, the 384 tap still
    // reads 0.75, and the new plan asks for a 64-frame tap.
    let mut new = build(&fd, 48_000, &[1.0, seconds(64), 1.0, 1.0]);
    assert!(new.adopt(old.as_mut()));
    let mut frame = Frame {
        tick: None,
        ..period(1088)
    };
    let slopes = [1.0, seconds(64), 1.0, 1.0].map(flat);
    let first = call(new.as_mut(), frame, &[silent(), silent()], &slopes).audio[1][0];
    assert!(
        previous > 0.01 && (first - previous).abs() < 0.01,
        "swap: {previous} -> {first}"
    );
    assert!(new.tail_frames() >= 384);
    assert_eq!(common::heap_events(|| new.reset()), 0);
    assert_eq!(new.tail_frames(), 64);
    let mut hit = [0.0; 32];
    hit[0] = 0.625;
    for i in 0..3 {
        let src = if i == 0 {
            PortIn {
                audio: [&hit, &[]],
                ..silent()
            }
        } else {
            silent()
        };
        let out = call(new.as_mut(), frame, &[src, silent()], &slopes);
        let want = if i == 2 { hit } else { [0.0; 32] };
        assert_eq!(out.audio[1], want);
        frame.grid += 32;
    }
}

#[test]
fn delay_edits_block_mode_retires_both_short_taps_immediately() {
    let fd = def("purloom.feedback_delay");
    let mut rig = Rig::new(&fd.description, 48_000).cuts(79);
    rig.set_param(0, &[0.0, 0.0, 1.0]);
    rig.set_param(1, &[0.0, seconds(16), 0.0]);
    let mut signal = [0.0; 128];
    signal[62] = 0.5;
    signal[63] = -0.25;
    rig.feed_audio(0, 0, &signal);
    let mut rt = rig.build(fd.build);
    rig.run(rt.as_mut(), 128);
    assert_eq!(&rig.audio_out(1, 0)[64..], &signal[32..96]);
    assert_eq!(rt.tail_frames(), u64::from(CONTROL_FRAMES));
}
