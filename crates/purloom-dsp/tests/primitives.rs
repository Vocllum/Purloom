use purloom_dsp::{
    db_to_gain, equal_power_pan, gain_to_db, midi_to_hz, Adsr, AdsrStage, DelayLine, Lfo, LfoShape,
    OnePole, Oscillator, Ramp, Svf, SvfOutput, Waveform, SILENCE_DB,
};

const RATE: f32 = 48_000.0;

fn close(actual: f32, expected: f32, tolerance: f32) -> bool {
    (actual - expected).abs() <= tolerance
}

#[test]
fn unit_conversions_hit_reference_points() {
    assert_eq!(db_to_gain(0.0), 1.0);
    assert!(close(db_to_gain(-6.0206), 0.5, 1e-4));
    assert_eq!(db_to_gain(SILENCE_DB), 0.0);
    assert_eq!(gain_to_db(1.0), 0.0);
    assert!(close(gain_to_db(0.5), -6.0206, 1e-3));
    assert_eq!(gain_to_db(0.0), SILENCE_DB);
    assert_eq!(gain_to_db(f32::NAN), SILENCE_DB);
    assert_eq!(gain_to_db(1e-12), SILENCE_DB);
    assert_eq!(midi_to_hz(69.0), 440.0);
    assert!(close(midi_to_hz(81.0), 880.0, 1e-3));
    assert!(close(midi_to_hz(57.0), 220.0, 1e-3));
    assert!(close(midi_to_hz(60.0), 261.6256, 1e-3));
}

#[test]
fn equal_power_pan_keeps_total_power() {
    let (left, right) = equal_power_pan(0.0);
    assert!(close(left, std::f32::consts::FRAC_1_SQRT_2, 1e-6));
    assert!(close(right, std::f32::consts::FRAC_1_SQRT_2, 1e-6));
    let (left, right) = equal_power_pan(-1.0);
    assert!(close(left, 1.0, 1e-6) && close(right, 0.0, 1e-6));
    let (left, right) = equal_power_pan(3.0);
    assert!(close(left, 0.0, 1e-6) && close(right, 1.0, 1e-6));
    for pan in [-0.7, -0.2, 0.4, 0.9] {
        let (left, right) = equal_power_pan(pan);
        assert!(close(left * left + right * right, 1.0, 1e-5));
    }
}

#[test]
fn ramps_reach_the_target_in_exactly_the_given_frames() {
    let mut ramp = Ramp::new(0.0);
    ramp.set_target(1.0, 4);
    let values: Vec<f32> = (0..6).map(|_| ramp.next_value()).collect();
    assert_eq!(values, vec![0.25, 0.5, 0.75, 1.0, 1.0, 1.0]);
    ramp.set_target(-2.0, 0);
    assert_eq!(
        (ramp.value(), ramp.target(), ramp.next_value()),
        (-2.0, -2.0, -2.0)
    );
    ramp.set_target(1.0, 3);
    ramp.next_value();
    assert_eq!(ramp.value(), -1.0);
    ramp.set_target(0.0, 2);
    assert_eq!(ramp.next_value(), -0.5);
    assert_eq!(ramp.next_value(), 0.0);
}

#[test]
fn one_pole_reaches_63_percent_after_its_time_constant() {
    let mut smoother = OnePole::new(0.01, RATE, 0.0);
    for _ in 0..480 {
        smoother.process(1.0);
    }
    assert!(
        close(smoother.value(), 1.0 - (-1.0f32).exp(), 0.01),
        "{}",
        smoother.value()
    );
    let mut instant = OnePole::new(0.0, RATE, 0.0);
    assert_eq!(instant.process(0.8), 0.8);
}

fn rising_zero_crossings(samples: &[f32]) -> usize {
    samples
        .windows(2)
        .filter(|pair| pair[0] < 0.0 && pair[1] >= 0.0)
        .count()
}

fn render(oscillator: &mut Oscillator, waveform: Waveform, frames: usize) -> Vec<f32> {
    (0..frames)
        .map(|_| oscillator.next_sample(waveform))
        .collect()
}

#[test]
fn oscillators_run_at_the_set_frequency() {
    for waveform in [
        Waveform::Sine,
        Waveform::Saw,
        Waveform::Square,
        Waveform::Triangle,
    ] {
        let mut oscillator = Oscillator::default();
        oscillator.set_frequency(1_000.0, RATE);
        oscillator.reset(0.1);
        let samples = render(&mut oscillator, waveform, RATE as usize);
        let crossings = rising_zero_crossings(&samples);
        assert!(
            (999..=1001).contains(&crossings),
            "{waveform:?}: {crossings}"
        );
        assert!(
            samples.iter().all(|sample| sample.abs() <= 1.3),
            "{waveform:?}"
        );
    }
}

#[test]
fn polyblep_softens_the_saw_discontinuity() {
    let mut oscillator = Oscillator::default();
    oscillator.set_frequency(4_800.0, RATE);
    let samples = render(&mut oscillator, Waveform::Saw, 400);
    let largest_step = samples
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).abs())
        .fold(0.0, f32::max);
    assert!(largest_step < 1.5, "{largest_step}");
    let mean = samples.iter().sum::<f32>() / samples.len() as f32;
    assert!(close(mean, 0.0, 0.02), "{mean}");
}

#[test]
fn square_duty_cycle_sets_the_mean() {
    let mut oscillator = Oscillator::default();
    oscillator.set_frequency(100.0, RATE);
    oscillator.set_pulse_width(0.25);
    let samples = render(&mut oscillator, Waveform::Square, RATE as usize);
    let mean = samples.iter().sum::<f32>() / samples.len() as f32;
    assert!(close(mean, -0.5, 0.01), "{mean}");
    oscillator.set_pulse_width(2.0);
    let wide = render(&mut oscillator, Waveform::Square, RATE as usize);
    let mean = wide.iter().sum::<f32>() / wide.len() as f32;
    assert!(close(mean, 0.9, 0.01), "{mean}");
}

fn steady_amplitude(filter: &mut Svf, hz: f32, pick: impl Fn(&SvfOutput) -> f32) -> f32 {
    filter.reset();
    let mut source = Oscillator::default();
    source.set_frequency(hz, RATE);
    let mut peak: f32 = 0.0;
    for index in 0..(RATE as usize / 2) {
        let output = filter.process(source.next_sample(Waveform::Sine));
        if index > RATE as usize / 4 {
            peak = peak.max(pick(&output).abs());
        }
    }
    peak
}

#[test]
fn the_state_variable_filter_has_the_expected_responses() {
    let q = std::f32::consts::FRAC_1_SQRT_2;
    let mut filter = Svf::default();
    filter.set(1_000.0, q, RATE);
    let low = |output: &SvfOutput| output.low;
    let high = |output: &SvfOutput| output.high;
    assert!(close(steady_amplitude(&mut filter, 1_000.0, low), q, 0.02));
    assert!(close(steady_amplitude(&mut filter, 100.0, low), 1.0, 0.02));
    assert!(steady_amplitude(&mut filter, 10_000.0, low) < 0.015);
    assert!(close(steady_amplitude(&mut filter, 1_000.0, high), q, 0.02));
    assert!(steady_amplitude(&mut filter, 100.0, high) < 0.015);
    assert!(close(
        steady_amplitude(&mut filter, 1_000.0, |o| o.band),
        q,
        0.02
    ));
    assert!(steady_amplitude(&mut filter, 1_000.0, |o| o.notch()) < 0.02);
    filter.set(1_000.0, 4.0, RATE);
    assert!(close(
        steady_amplitude(&mut filter, 1_000.0, |o| o.band),
        4.0,
        0.1
    ));
}

#[test]
fn filters_survive_extreme_settings() {
    let mut filter = Svf::default();
    filter.set(1e9, 1e9, RATE);
    let mut source = Oscillator::default();
    source.set_frequency(5_000.0, RATE);
    for _ in 0..RATE as usize {
        let output = filter.process(source.next_sample(Waveform::Saw));
        assert!(output.low.is_finite() && output.high.is_finite());
    }
    filter.set(-5.0, 0.0, RATE);
    assert!(filter.process(1.0).low.is_finite());
}

#[test]
fn adsr_segments_take_their_set_times() {
    let mut envelope = Adsr::default();
    envelope.set(0.01, 0.1, 0.5, 0.2, RATE);
    assert_eq!(envelope.next_level(), 0.0);
    envelope.gate_on();
    for _ in 0..479 {
        envelope.next_level();
    }
    assert_eq!(envelope.stage(), AdsrStage::Attack);
    assert_eq!(envelope.next_level(), 1.0);
    assert_eq!(envelope.stage(), AdsrStage::Decay);
    let mut decay_frames = 0;
    while envelope.stage() == AdsrStage::Decay {
        envelope.next_level();
        decay_frames += 1;
    }
    assert!((4_700..=4_801).contains(&decay_frames), "{decay_frames}");
    assert_eq!(envelope.next_level(), 0.5);
    envelope.gate_off();
    for _ in 0..9_600 {
        envelope.next_level();
    }
    assert!(
        close(envelope.level(), 0.5 * 0.001, 0.5 * 0.0002),
        "{}",
        envelope.level()
    );
    while envelope.is_active() {
        envelope.next_level();
    }
    assert_eq!((envelope.level(), envelope.stage()), (0.0, AdsrStage::Idle));
}

#[test]
fn retriggering_continues_from_the_current_level() {
    let mut envelope = Adsr::default();
    envelope.set(0.01, 0.05, 0.6, 0.3, RATE);
    envelope.gate_on();
    for _ in 0..3_000 {
        envelope.next_level();
    }
    envelope.gate_off();
    for _ in 0..2_000 {
        envelope.next_level();
    }
    let before = envelope.level();
    assert!(before > 0.05 && before < 0.6);
    envelope.gate_on();
    let after = envelope.next_level();
    assert!(
        after > before && after - before < 0.01,
        "{before} -> {after}"
    );
    envelope.reset();
    envelope.gate_off();
    assert_eq!(envelope.stage(), AdsrStage::Idle);
    envelope.set(0.0, 0.0, 0.3, 0.0, RATE);
    envelope.gate_on();
    assert_eq!(envelope.next_level(), 1.0);
    assert_eq!(envelope.next_level(), 0.3);
}

#[test]
fn adsr_long_decays_follow_the_exponential_and_reach_the_sustain_level() {
    for (decay, sustain) in [
        (0.5, 0.7),
        (2.0, 0.7),
        (10.0, 0.25),
        (30.0, 0.7),
        (30.0, 0.95),
    ] {
        let mut adsr = Adsr::default();
        adsr.set(0.0, decay, sustain, 0.1, RATE);
        adsr.gate_on();
        assert_eq!(adsr.next_level(), 1.0);
        let half = (decay * RATE / 2.0) as usize;
        for _ in 1..half {
            adsr.next_level();
        }
        let expected = (1.0 - sustain) * 0.001f32.sqrt();
        let excess = adsr.next_level() - sustain;
        assert!(
            (excess - expected).abs() <= expected * 0.03,
            "{decay} s, sustain {sustain}: {excess} vs {expected}"
        );
        for _ in half..(decay * RATE * 1.02) as usize + 64 {
            adsr.next_level();
        }
        assert_eq!(
            adsr.stage(),
            AdsrStage::Sustain,
            "{decay} s, sustain {sustain}"
        );
        assert_eq!(adsr.level(), sustain);
    }
}

#[test]
fn adsr_repeated_identical_settings_do_not_disturb_a_long_decay() {
    for (decay, sustain) in [(30.0, 0.9), (30.0, 0.7), (10.0, 0.95)] {
        let mut plain = Adsr::default();
        plain.set(0.0, decay, sustain, 0.1, RATE);
        plain.gate_on();
        let mut reapplied = plain;
        for block in 0..(decay * RATE * 1.02) as usize / 32 {
            reapplied.set(0.0, decay, sustain, 0.1, RATE);
            for _ in 0..32 {
                plain.next_level();
                reapplied.next_level();
            }
            assert_eq!(
                plain, reapplied,
                "{decay} s, sustain {sustain}, block {block}"
            );
        }
        assert_eq!(reapplied.stage(), AdsrStage::Sustain);
        assert_eq!(reapplied.level(), sustain);
    }
}

#[test]
fn adsr_changing_the_sustain_mid_decay_keeps_the_level_continuous() {
    for (from, to) in [(0.7, 0.4), (0.7, 0.0), (0.4, 0.8), (0.5, 1.0)] {
        let mut adsr = Adsr::default();
        adsr.set(0.0, 1.0, from, 0.1, RATE);
        adsr.gate_on();
        for _ in 0..4_000 {
            adsr.next_level();
        }
        assert_eq!(adsr.stage(), AdsrStage::Decay);
        let before = adsr.level();
        adsr.set(0.0, 1.0, to, 0.1, RATE);
        let after = adsr.next_level();
        assert!(
            (after - before).abs() < 0.01,
            "{from}->{to}: {before} -> {after}"
        );
        assert_eq!(adsr.stage(), AdsrStage::Decay);
        for _ in 0..(RATE * 2.0) as usize {
            adsr.next_level();
        }
        assert_eq!(adsr.stage(), AdsrStage::Sustain, "{from}->{to}");
        assert_eq!(adsr.level(), to);
    }
}

fn attack_envelope(attack: f32, rate: f32) -> Adsr {
    let mut adsr = Adsr::default();
    adsr.set(attack, 0.1, 0.5, 0.1, rate);
    adsr.gate_on();
    adsr
}

fn frames_until_the_peak(adsr: &mut Adsr) -> u64 {
    let mut frames = 0;
    while adsr.stage() == AdsrStage::Attack {
        adsr.next_level();
        frames += 1;
    }
    frames
}

#[test]
fn adsr_attack_lasts_its_set_time_at_every_audio_rate() {
    for rate in [44_100.0, 48_000.0, 96_000.0, 192_000.0, 384_000.0] {
        for attack in [0.005, 0.01, 0.1, 1.0, 5.0, 30.0] {
            let expected = f64::from(attack) * f64::from(rate);
            let frames = frames_until_the_peak(&mut attack_envelope(attack, rate));
            assert!(
                (frames as f64 - expected).abs() <= 1.0,
                "{attack} s at {rate} Hz: {frames} frames, expected {expected}"
            );
        }
    }
}

#[test]
fn adsr_attack_is_a_straight_line_whatever_its_length() {
    for (attack, rate) in [
        (0.01, 48_000.0),
        (1.0, 96_000.0),
        (5.0, 192_000.0),
        (30.0, 384_000.0),
    ] {
        let expected = f64::from(attack) * f64::from(rate);
        let mut adsr = attack_envelope(attack, rate);
        let mut frames = 0;
        for quarter in 1..=3u64 {
            while frames < expected as u64 * quarter / 4 {
                adsr.next_level();
                frames += 1;
            }
            let wanted = frames as f64 / expected;
            assert!(
                (f64::from(adsr.level()) - wanted).abs() <= 1e-6,
                "{attack} s at {rate} Hz, {frames} frames: {} vs {wanted}",
                adsr.level()
            );
        }
        assert_eq!(adsr.stage(), AdsrStage::Attack);
    }
}

#[test]
fn adsr_retriggering_a_long_attack_finishes_the_remaining_distance_on_time() {
    let rate = 384_000.0;
    let total = 30.0 * f64::from(rate);
    let mut adsr = attack_envelope(30.0, rate);
    for _ in 0..(total * 0.4) as u64 {
        adsr.next_level();
    }
    adsr.gate_off();
    for _ in 0..20_000 {
        adsr.next_level();
    }
    let start = adsr.level();
    assert!(start > 0.0 && start < 0.05, "{start}");
    adsr.gate_on();
    let frames = frames_until_the_peak(&mut adsr);
    let expected = (1.0 - f64::from(start)) * total;
    assert!(
        (frames as f64 - expected).abs() <= 1.0,
        "{frames} frames, expected {expected}"
    );
}

#[test]
fn adsr_attack_time_changes_continue_from_the_current_level() {
    let mut adsr = attack_envelope(0.01, RATE);
    for _ in 0..240 {
        adsr.next_level();
    }
    assert!((adsr.level() - 0.5).abs() <= 1e-6, "{}", adsr.level());
    adsr.set(0.02, 0.1, 0.5, 0.1, RATE);
    let remaining = frames_until_the_peak(&mut adsr);
    assert!((remaining as i64 - 480).abs() <= 1, "{remaining}");
}

#[test]
fn adsr_gate_on_during_the_attack_does_not_disturb_the_ramp() {
    let mut plain = attack_envelope(30.0, 384_000.0);
    let mut retriggered = plain;
    for _ in 0..6_250 {
        retriggered.gate_on();
        for _ in 0..32 {
            plain.next_level();
            retriggered.next_level();
        }
    }
    assert_eq!(plain, retriggered);
    assert_eq!(plain.stage(), AdsrStage::Attack);
}

#[test]
fn lfo_shapes_follow_their_phase() {
    let mut lfo = Lfo::new(1);
    lfo.set_rate(2.0, RATE);
    assert!(close(lfo.value(LfoShape::Sine), 0.0, 1e-6));
    assert!(close(lfo.value(LfoShape::Triangle), 0.0, 1e-6));
    assert_eq!(lfo.value(LfoShape::SawUp), -1.0);
    assert_eq!(lfo.value(LfoShape::SawDown), 1.0);
    assert_eq!(lfo.value(LfoShape::Square), 1.0);
    lfo.advance(6_000, LfoShape::Sine);
    assert!(close(lfo.phase(), 0.25, 1e-5));
    assert!(close(lfo.value(LfoShape::Sine), 1.0, 1e-4));
    assert!(close(lfo.value(LfoShape::Triangle), 1.0, 1e-4));
    lfo.advance(6_000, LfoShape::Sine);
    assert_eq!(lfo.value(LfoShape::Square), -1.0);
    lfo.retrigger(0.0);
    let mut sign_changes = 0;
    let mut last = lfo.value(LfoShape::Sine);
    for _ in 0..(RATE as usize / 32) {
        let value = lfo.advance(32, LfoShape::Sine);
        if (value >= 0.0) != (last >= 0.0) {
            sign_changes += 1;
        }
        last = value;
    }
    assert!((3..=5).contains(&sign_changes), "{sign_changes}");
}

#[test]
fn random_lfo_shapes_are_reproducible_and_change_once_per_cycle() {
    let sequence = |seed: u64| {
        let mut lfo = Lfo::new(seed);
        lfo.set_rate(10.0, RATE);
        (0..400)
            .map(|_| lfo.advance(120, LfoShape::SampleHold))
            .collect::<Vec<f32>>()
    };
    let a = sequence(7);
    assert_eq!(a, sequence(7));
    assert_ne!(a, sequence(8));
    let changes = a.windows(2).filter(|pair| pair[0] != pair[1]).count();
    assert!((9..=10).contains(&changes), "{changes}");
    assert!(a.iter().all(|value| (-1.0..=1.0).contains(value)));

    let mut lfo = Lfo::new(3);
    lfo.set_rate(1.0, RATE);
    let first = lfo.advance(48_000, LfoShape::SampleHold);
    lfo.retrigger(0.0);
    assert_eq!(lfo.advance(48_000, LfoShape::SampleHold), first);

    let mut smooth = Lfo::new(5);
    smooth.set_rate(1.0, RATE);
    let steps: Vec<f32> = (0..2_000)
        .map(|_| smooth.advance(48, LfoShape::SmoothRandom))
        .collect();
    let jump = steps
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).abs())
        .fold(0.0, f32::max);
    assert!(jump < 0.01, "{jump}");
}

#[test]
fn lfo_advances_the_maximum_frame_count_without_losing_fractional_phase() {
    let mut lfo = Lfo::new(7);
    lfo.set_rate(12_000.0, RATE);
    lfo.retrigger(0.125);
    assert_eq!(lfo.advance(u32::MAX, LfoShape::SawUp), 0.75);
    assert_eq!(lfo.phase(), 0.875);
    assert_eq!(lfo.value(LfoShape::SampleHold).to_bits(), 0xbf1a_d4f2);
    lfo.set_rate(0.0, RATE);
    lfo.retrigger(f32::from_bits(1.0f32.to_bits() - 1));
    assert!(lfo.phase() < 1.0);
}

#[test]
fn lfo_rates_above_nyquist_run_at_half_the_sample_rate() {
    let mut fast = Lfo::new(1);
    fast.set_rate(100_000.0, RATE);
    let mut nyquist = Lfo::new(1);
    nyquist.set_rate(RATE / 2.0, RATE);
    assert_eq!(fast, nyquist);
}

#[test]
fn lfo_phase_stays_below_one_when_the_integer_phase_rounds_up() {
    let mut lfo = Lfo::new(1);
    lfo.set_rate(0.001_743_2, RATE);
    lfo.retrigger(f32::from_bits(1.0f32.to_bits() - 1));
    lfo.advance(1, LfoShape::SawUp);
    assert!(lfo.phase() < 1.0, "{}", lfo.phase());
    assert!(lfo.value(LfoShape::SawUp) < 1.0);
}

#[test]
fn lfo_retrigger_with_a_non_finite_phase_restarts_from_zero() {
    for phase in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let mut lfo = Lfo::new(9);
        lfo.set_rate(5.0, RATE);
        lfo.advance(10_000, LfoShape::SampleHold);
        assert!(lfo.phase() > 0.0);
        lfo.retrigger(phase);
        let mut fresh = Lfo::new(9);
        fresh.set_rate(5.0, RATE);
        fresh.retrigger(0.0);
        assert_eq!(lfo.phase(), 0.0);
        assert_eq!(lfo, fresh);
    }
}

#[test]
fn lfo_block_sizes_preserve_phase_and_random_state() {
    for hz in [0.0, 0.37, 123.456, 12_000.0, 24_000.0] {
        for phase in [0.0, 0.125, -0.25] {
            let mut whole = Lfo::new(71);
            whole.set_rate(hz, RATE);
            whole.retrigger(phase);
            let mut chunks = whole;
            whole.advance(u32::MAX, LfoShape::Sine);
            chunks.advance(1_000_000_001, LfoShape::SampleHold);
            chunks.advance(2_000_000_002, LfoShape::Square);
            chunks.advance(u32::MAX - 3_000_000_003, LfoShape::SmoothRandom);
            assert_eq!(whole, chunks, "{hz} Hz at phase {phase}");
            for shape in [
                LfoShape::Sine,
                LfoShape::Triangle,
                LfoShape::SawUp,
                LfoShape::SawDown,
                LfoShape::Square,
                LfoShape::SampleHold,
                LfoShape::SmoothRandom,
            ] {
                assert_eq!(whole.value(shape), chunks.value(shape));
            }
        }
    }
}

#[test]
fn lfo_random_skip_matches_individually_observed_cycles() {
    for cycles in [0, 1, 2, 3, 47, 1_024] {
        let mut whole = Lfo::new(3);
        whole.set_rate(12_000.0, RATE);
        whole.retrigger(0.125);
        let mut single = whole;
        whole.advance(cycles * 4 + 2, LfoShape::SmoothRandom);
        for _ in 0..cycles {
            single.advance(4, LfoShape::SampleHold);
        }
        single.advance(2, LfoShape::SmoothRandom);
        assert_eq!(whole, single);
        assert_eq!(whole.phase(), 0.625);
    }
}

#[test]
fn lfo_retrigger_replays_after_a_large_skip_and_zero_frames_hold_state() {
    let mut lfo = Lfo::new(19);
    lfo.set_rate(20_000.0, RATE);
    lfo.retrigger(0.25);
    let before = lfo;
    assert_eq!(
        lfo.advance(0, LfoShape::SampleHold),
        before.value(LfoShape::SampleHold)
    );
    assert_eq!(lfo, before);
    let value = lfo.advance(u32::MAX, LfoShape::SmoothRandom);
    lfo.retrigger(0.25);
    assert_eq!(lfo, before);
    assert_eq!(lfo.advance(u32::MAX, LfoShape::SmoothRandom), value);
}

#[test]
fn lfo_invalid_frequencies_stop_and_invalid_phases_reset() {
    for hz in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -1.0] {
        let mut lfo = Lfo::new(1);
        lfo.set_rate(hz, RATE);
        lfo.retrigger(0.25);
        let before = lfo;
        assert_eq!(lfo.advance(100, LfoShape::Sine), 1.0);
        assert_eq!(lfo, before, "{hz} Hz");
    }
    for phase in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let mut lfo = Lfo::new(1);
        lfo.retrigger(phase);
        assert_eq!(lfo.phase(), 0.0);
        assert_eq!(lfo, Lfo::new(1));
    }
}

#[test]
fn lfo_retrigger_wraps_every_finite_phase() {
    for (input, expected) in [
        (1.25f32, 0.25f32),
        (-0.25, 0.75),
        (2.5, 0.5),
        (-1.75, 0.25),
        (16_777_216.0, 0.0),
        (-16_777_216.0, 0.0),
        (f32::MAX, 0.0),
        (-f32::MAX, 0.0),
        (-1e-20, 0.0),
        (-1e-10, 0.0),
    ] {
        let mut lfo = Lfo::new(1);
        lfo.retrigger(input);
        assert_eq!(lfo.phase(), expected, "retrigger({input:e})");
    }
}

#[test]
fn lfo_rate_rounds_to_the_nearest_phase_unit() {
    let after_one_frame = |hz: f32| {
        let mut lfo = Lfo::new(1);
        lfo.set_rate(hz, RATE);
        lfo.advance(1, LfoShape::SawUp);
        lfo.phase()
    };
    assert_eq!(after_one_frame(1.0), 89_478.0 / 4_294_967_296.0);
    assert_eq!(after_one_frame(5.0e-6), 0.0);
    assert_eq!(after_one_frame(6.0e-6), 1.0 / 4_294_967_296.0);
}

#[test]
fn delay_lines_read_whole_and_fractional_delays() {
    let mut line = DelayLine::new(8);
    assert_eq!(line.max_delay(), 8.0);
    line.push(1.0);
    assert_eq!(line.read(0.0), 1.0);
    for _ in 0..3 {
        line.push(0.0);
    }
    assert_eq!(line.read(3.0), 1.0);
    assert_eq!(line.read(2.0), 0.0);
    assert_eq!(line.read(2.5), 0.5);
    assert_eq!(line.read(3.25), 0.75);
    assert_eq!(line.read(f32::NAN), 0.0);
    for _ in 0..4 {
        line.push(0.0);
    }
    assert_eq!(line.read(7.0), 1.0);
    assert_eq!(line.read(100.0), 0.0);
    line.clear();
    assert_eq!(line.read(0.0), 0.0);
}
