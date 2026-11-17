mod common;
mod modsupport;

use modsupport::{build, call, def, flat, period, silent, Case, Rng, RATES};
use purloom_devices::modulator::{AdsrSource, Tick};
use purloom_devices::{Frame, PortIn, Rig, Slope};

fn noise(seed: u64, len: usize) -> Vec<f32> {
    let mut rng = Rng::new(seed);
    (0..len).map(|_| rng.sample()).collect()
}

fn poisoned(len: usize) -> Vec<f32> {
    let bad = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY];
    (0..len)
        .map(|i| {
            if (100..140).contains(&i) {
                bad[i % 3]
            } else {
                0.5
            }
        })
        .collect()
}

#[test]
fn a_wired_gain_multiplies_per_sample_and_voice_sum_passes_through() {
    let (input, gain) = (noise(1, 2000), noise(2, 2000));
    let vca = def("purloom.vca");
    let mut rig = Rig::new(&vca.description, 48_000).cuts(3);
    rig.feed_audio(0, 0, &input);
    rig.feed_audio(1, 0, &gain);
    rig.run(rig.build(vca.build).as_mut(), 2000);
    let product = input.iter().zip(&gain).map(|(x, g)| (x * g).to_bits());
    assert!(rig.audio_out(2, 0).iter().map(|o| o.to_bits()).eq(product));
    let sum = def("purloom.voice-sum");
    let mut rig = Rig::new(&sum.description, 48_000).cuts(4);
    rig.feed_audio(0, 0, &input);
    rig.run(rig.build(sum.build).as_mut(), 2000);
    assert_eq!(rig.audio_out(1, 0), &input[..]);
}

#[test]
fn an_unwired_gain_reads_the_parameter_ramp_and_an_unwired_input_is_silence() {
    let input = noise(5, 32);
    let mut module = build(&def("purloom.vca"), 48_000, &[1.0]);
    let ins = [
        PortIn {
            audio: [&input, &[]],
            ..silent()
        },
        silent(),
        silent(),
    ];
    for (offset, frames) in [(0, 32), (0, 7), (7, 25), (31, 1)] {
        let frame = Frame {
            frames,
            offset,
            tick: None,
            ..period(0)
        };
        let out = call(
            module.as_mut(),
            frame,
            &ins,
            &[Slope {
                from: 0.25,
                to: 0.75,
            }],
        );
        for (i, x) in input.iter().enumerate().take(frames as usize) {
            let want = f64::from(*x) * (0.25 + 0.5 * f64::from(offset + i as u32 + 1) / 32.0);
            assert!(
                (f64::from(out.audio[2][i]) - want).abs() <= 1e-7,
                "{offset} {i}"
            );
        }
    }
    let out = call(
        module.as_mut(),
        period(0),
        &[silent(), silent(), silent()],
        &[flat(0.5)],
    );
    assert!(out.audio[2].iter().all(|x| *x == 0.0));
}

#[test]
fn an_unwired_gain_is_clamped_to_0_1_and_a_non_finite_ramp_reads_the_default() {
    let input = noise(6, 32);
    let mut module = build(&def("purloom.vca"), 48_000, &[1.0]);
    let ins = [
        PortIn {
            audio: [&input, &[]],
            ..silent()
        },
        silent(),
        silent(),
    ];
    let (nan, inf) = (f32::NAN, f32::INFINITY);
    for (from, to) in [
        (0.5, 4.5),
        (-3.0, 0.5),
        (5.0, 5.0),
        (-5.0, -5.0),
        (nan, nan),
        (inf, 0.5),
        (0.5, -inf),
    ] {
        let out = call(module.as_mut(), period(0), &ins, &[Slope { from, to }]);
        for (i, x) in input.iter().enumerate() {
            let step = (i + 1) as f64 / 32.0;
            let ramp = f64::from(from) + (f64::from(to) - f64::from(from)) * step;
            let gain = if ramp.is_finite() {
                ramp.clamp(0.0, 1.0)
            } else {
                1.0
            };
            assert!(
                (f64::from(out.audio[2][i]) - f64::from(*x) * gain).abs() <= 1e-6,
                "{from} {to} {i}"
            );
        }
    }
}

#[test]
fn vca_and_voice_sum_keep_the_module_contract() {
    let (input, gain) = (noise(9, 3000), noise(10, 3000));
    let setup = |rig: &mut Rig| {
        rig.feed_audio(0, 0, &input);
        rig.feed_audio(1, 0, &gain);
    };
    let burst = |rig: &mut Rig| {
        rig.feed_audio(0, 0, &poisoned(3000));
        rig.feed_audio(1, 0, &gain);
    };
    for kind in ["purloom.vca", "purloom.voice-sum"] {
        Case::new(def(kind), 3000, &setup)
            .burst(&burst, 140)
            .check();
    }
}

fn gate(len: usize, spans: &[(usize, usize)]) -> Vec<bool> {
    (0..len)
        .map(|i| spans.iter().any(|(on, off)| (*on..*off).contains(&i)))
        .collect()
}

fn analog(gate: &[bool]) -> Vec<f32> {
    gate.iter().map(|high| f32::from(u8::from(*high))).collect()
}

fn run_adsr(rate: u32, params: &[(usize, f32)], gate: &[bool], seed: u64) -> Rig {
    let adsr = def("purloom.adsr");
    let mut rig = Rig::new(&adsr.description, rate).cuts(seed);
    rig.feed_audio(0, 0, &analog(gate));
    params
        .iter()
        .for_each(|(index, value)| rig.set_param(*index, &[*value]));
    rig.run(rig.build(adsr.build).as_mut(), gate.len());
    rig
}

fn source_run(rate: u32, params: &[(usize, f32)], gate: &[bool]) -> Vec<f32> {
    let mut source = AdsrSource::new(rate as f32);
    for (index, value) in params {
        match index {
            0 => source.set_attack(*value),
            1 => source.set_decay(*value),
            2 => source.set_sustain(*value),
            _ => source.set_release(*value),
        }
    }
    let mut was = false;
    let mut step = |high: bool| {
        match (high, was) {
            (true, false) => source.gate_on(),
            (false, true) => source.gate_off(),
            _ => {}
        }
        was = high;
        source.advance(Tick::free(1))
    };
    gate.iter().map(|high| step(*high)).collect()
}

#[test]
fn the_envelope_is_the_adsr_source_sample_by_sample_with_exact_gate_edges() {
    let cases: [(u32, &[(usize, f32)]); 5] = [
        (44_100, &[]),
        (48_000, &[]),
        (96_000, &[]),
        (8_000, &[(0, 0.001), (3, 0.001)]),
        (96_000, &[(0, 10.0), (1, 0.001), (2, 0.2), (3, 10.0)]),
    ];
    for (rate, params) in cases {
        let gate = gate(70_000, &[(100, 12_000), (30_000, 30_500), (30_520, 31_000)]);
        let rig = run_adsr(rate, params, &gate, 21);
        let bits = |samples: &[f32]| samples.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
        assert!(
            bits(rig.audio_out(1, 0)) == bits(&source_run(rate, params, &gate)),
            "{rate} {params:?}"
        );
        if rate == 8_000 {
            assert_eq!(
                (rig.audio_out(1, 0)[107] < 1.0, rig.audio_out(1, 0)[108]),
                (true, 1.0)
            );
        }
    }
}

fn recurrence(rate: f64, [attack, decay, sustain, release]: [f64; 4], gate: &[bool]) -> Vec<f64> {
    let step = if attack * rate >= 1.0 {
        1.0 / (attack * rate)
    } else {
        1.0
    };
    let pole = |seconds: f64| {
        if seconds * rate >= 1.0 {
            0.001f64.powf(1.0 / (seconds * rate))
        } else {
            0.0
        }
    };
    let (decay, release) = (pole(decay), pole(release));
    let (mut stage, mut level, mut excess, mut position, mut was) = ('i', 0.0, 0.0, 0.0, false);
    let mut next = |high: bool| {
        if high && !was {
            position = if stage == 'a' { position } else { level };
            (stage, excess) = ('a', 0.0);
        }
        if !high && was && stage != 'i' {
            (stage, excess) = ('r', 0.0);
        }
        was = high;
        match stage {
            'a' => {
                position += step;
                level = position.min(1.0);
                if position >= 1.0 {
                    (stage, excess) = ('d', 1.0 - sustain);
                }
            }
            'd' => {
                excess *= decay;
                level = sustain + excess;
                if excess.abs() <= 0.001 * (1.0 - sustain) + 1e-5 {
                    (stage, level, excess) = ('s', sustain, 0.0);
                }
            }
            's' => level = sustain,
            'r' => {
                level *= release;
                if level <= 1e-5 {
                    (stage, level) = ('i', 0.0);
                }
            }
            _ => {}
        }
        level
    };
    gate.iter().map(|high| next(*high)).collect()
}

#[test]
fn the_envelope_follows_an_f64_recurrence_of_the_stage_rules_at_other_times_and_rates() {
    let cases: [(u32, [f32; 4]); 4] = [
        (96_000, [0.005, 0.1, 0.7, 0.2]),
        (8_000, [0.001, 0.05, 0.3, 0.001]),
        (44_100, [0.02, 0.05, 0.3, 0.03]),
        (48_000, [0.001, 0.4, 1.0, 0.002]),
    ];
    for (rate, times) in cases {
        let gate = gate(30_000, &[(100, 9_000), (12_000, 12_500), (12_520, 16_000)]);
        let params: Vec<(usize, f32)> = times.into_iter().enumerate().collect();
        let rig = run_adsr(rate, &params, &gate, 23);
        let want = recurrence(rate.into(), times.map(f64::from), &gate);
        let worst = (rig.audio_out(1, 0).iter().zip(&want))
            .map(|(got, want)| (f64::from(*got) - want).abs())
            .fold(0.0, f64::max);
        assert!(worst <= 2e-5, "{rate} {times:?} {worst}");
    }
}

#[test]
fn the_shape_is_linear_attack_then_sixty_decibels_per_set_time() {
    for rate in RATES {
        let (on, off) = (100usize, 12_000usize);
        let rig = run_adsr(rate, &[], &gate(70_000, &[(on, off)]), 22);
        let out = rig.audio_out(1, 0);
        let samples = |seconds: f32| f64::from(seconds) * f64::from(rate);
        let (attack, decay, release) = (samples(0.005), samples(0.1), samples(0.2));
        assert_eq!((out[on - 1], out[on] > 0.0, out[off - 1]), (0.0, true, 0.7));
        for k in 0..attack as usize - 1 {
            assert!(
                (f64::from(out[on + k]) - (k + 1) as f64 / attack).abs() <= 1e-6,
                "attack {k}"
            );
        }
        let peak = out.iter().position(|x| *x == 1.0).unwrap();
        assert!((peak as f64 - (on as f64 + attack - 1.0)).abs() <= 1.0);
        for n in 1..(0.8 * decay) as usize {
            let want = 0.7 + 0.3 * 0.001f64.powf(n as f64 / decay);
            assert!((f64::from(out[peak + n]) - want).abs() <= 1e-5, "decay {n}");
        }
        for n in 1..(0.8 * release) as usize {
            let want = 0.7 * 0.001f64.powf(n as f64 / release);
            assert!(
                (f64::from(out[off + n - 1]) - want).abs() <= 1e-5 * (1.0 + want),
                "release {n}"
            );
        }
        assert_eq!(out[68_900], 0.0);
    }
}

#[test]
fn active_tail_and_reset_follow_the_gate_the_level_and_the_release_time() {
    let gate = gate(40_000, &[(50, 5_000)]);
    let adsr = def("purloom.adsr");
    let mut rig = Rig::new(&adsr.description, 48_000);
    rig.feed_audio(0, 0, &analog(&gate));
    rig.set_param(3, &[0.2, 0.5]);
    let mut module = rig.build(adsr.build);
    assert!(!module.active());
    for (i, high) in gate.iter().enumerate() {
        rig.run(module.as_mut(), 1);
        assert_eq!(
            module.active(),
            *high || rig.audio_out(1, 0)[i] > 1e-4,
            "frame {i}"
        );
    }
    assert!(!module.active());
    assert_eq!(module.tail_frames(), 48_000);
    module.reset();
    assert_eq!((module.active(), module.tail_frames()), (false, 48_000));
}

#[test]
fn a_releasing_envelope_is_active_until_reset_and_stays_active_through_adopt() {
    let adsr = def("purloom.adsr");
    let mut rig = Rig::new(&adsr.description, 48_000);
    rig.feed_audio(0, 0, &analog(&gate(700, &[(10, 500)])));
    let mut donor = rig.build(adsr.build);
    rig.run(donor.as_mut(), 700);
    let mut next = rig.build(adsr.build);
    assert!(donor.active() && !next.active());
    assert!(next.adopt(&mut *donor) && next.active());
    donor.reset();
    assert!(!donor.active());
}

fn held_gate_level(gate: f32) -> f32 {
    let adsr = def("purloom.adsr");
    let mut rig = Rig::new(&adsr.description, 48_000);
    rig.feed_audio(0, 0, &[gate; 400]);
    rig.set_param(0, &[0.001]);
    rig.run(rig.build(adsr.build).as_mut(), 400);
    rig.audio_out(1, 0)[399]
}

#[test]
fn a_gate_sample_of_one_half_or_more_is_high_and_anything_else_is_low() {
    for high in [0.5, 0.75, 1.0, 20.0, f32::INFINITY] {
        assert!(held_gate_level(high) > 0.5, "{high}");
    }
    for low in [0.0, 0.499_999_97, -1.0, f32::NEG_INFINITY, f32::NAN] {
        assert_eq!(held_gate_level(low), 0.0, "{low}");
    }
}

#[test]
fn a_reset_during_a_held_gate_restarts_the_attack_from_silence() {
    let adsr = def("purloom.adsr");
    let mut rig = Rig::new(&adsr.description, 48_000);
    rig.feed_audio(0, 0, &[1.0; 400]);
    let mut module = rig.build(adsr.build);
    rig.run(module.as_mut(), 200);
    module.reset();
    rig.run(module.as_mut(), 100);
    let out = rig.audio_out(1, 0);
    let bits = |samples: &[f32]| samples.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
    assert!(out[200] > 0.0 && bits(&out[200..300]) == bits(&out[..100]));
}

#[test]
fn adopt_carries_the_envelope_and_applies_the_parameters_of_the_new_instance() {
    let (adsr, split) = (def("purloom.adsr"), 1_024);
    let gates = analog(&gate(6_000, &[(10, 3_000)]));
    let (old, new) = ([0.005f32, 0.1, 0.7, 0.2], [0.001f32, 0.02, 0.3, 0.05]);
    let rig = |seed: u64, schedule: &dyn Fn(usize) -> Vec<f32>| {
        let mut rig = Rig::new(&adsr.description, 48_000).cuts(seed);
        rig.feed_audio(0, 0, &gates);
        (0..4).for_each(|i| rig.set_param(i, &schedule(i)));
        rig
    };
    let mut kept = rig(1, &|i| [vec![old[i]; split / 32], vec![new[i]]].concat());
    kept.run(kept.build(adsr.build).as_mut(), 6_000);
    let mut donor_rig = rig(2, &|i| vec![old[i]]);
    let mut donor = donor_rig.build(adsr.build);
    donor_rig.run(donor.as_mut(), split);
    let mut adopted = rig(3, &|i| vec![new[i]]);
    adopted.run(adopted.build(adsr.build).as_mut(), split);
    let mut next = adopted.build(adsr.build);
    assert!(next.adopt(&mut *donor));
    adopted.run(next.as_mut(), 6_000 - split);
    let tail = |rig: &Rig| {
        let out = &rig.audio_out(1, 0)[split..];
        out.iter().map(|x| x.to_bits()).collect::<Vec<_>>()
    };
    assert!(tail(&adopted) == tail(&kept));
}

#[test]
fn the_envelope_keeps_the_module_contract() {
    let gates = analog(&gate(
        6_000,
        &[(100, 3_000), (3_010, 3_500), (3_700, 5_000)],
    ));
    let setup = |rig: &mut Rig| rig.feed_audio(0, 0, &gates);
    let burst = |rig: &mut Rig| rig.feed_audio(0, 0, &poisoned(6_000));
    Case::new(def("purloom.adsr"), 6_000, &setup)
        .burst(&burst, 140)
        .stateful()
        .check();
}
