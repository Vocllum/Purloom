mod compile_common;
mod instrument_common;
mod synth_graph_common;

use std::f64::consts::TAU;
use std::sync::{Mutex, MutexGuard};

use compile_common::{bits, samples, Studio};
use instrument_common::{
    add_lane, compiled, lane_oracle, node, param, suite_device, unit, wire, ADSR,
};
use purloom_core::{Command, DeviceId, LanePoint};
use purloom_devices::testing::tap_reader;
use synth_graph_common::model::{heard_bare, heard_envelope, heard_moving, heard_sine};
use synth_graph_common::*;

const CONTRACT_TOLERANCE: f64 = 2e-3;

static TAPS: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    TAPS.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn sine_project() -> Synth {
    let mut synth = basic_synth_project();
    synth.studio.run(Command::RemoveLane { id: synth.lane });
    synth.set(MATH, "scale", unit("purloom.math", "scale", 0.0));
    synth.set(OSC, "wave", unit("purloom.osc", "wave", 0.0));
    let (id, name) = (synth.suite, key("cutoff"));
    synth.studio.run(Command::SetDeviceParam {
        id,
        key: name,
        value: 1.0,
    });
    synth
}

fn exposed_lane(synth: &Synth) -> Vec<LanePoint> {
    let lane = synth.studio.project.lane(synth.lane).unwrap();
    assert_eq!(lane.target, param(synth.suite, "cutoff"));
    lane.points().to_vec()
}

fn cutoff_probe() -> (Synth, DeviceId) {
    let mut synth = basic_synth_project();
    let (suite, math) = (synth.suite, synth.node(MATH));
    let points = exposed_lane(&synth);
    let probe = node(&mut synth.studio, suite, "purloom.math", &[]);
    let tap = node(&mut synth.studio, suite, "test.tap", &[]);
    let project = &synth.studio.project;
    let amount = amount_of(project, suite, (MATH, "out"), (LOWPASS, "cutoff"));
    synth.connect((Some(math), "out"), (Some(probe), "offset"), amount);
    synth.connect((Some(probe), "out"), (Some(tap), "in"), 1.0);
    add_lane(&mut synth.studio, param(probe, "offset"), points);
    (synth, tap)
}

#[test]
fn an_open_filter_and_a_sine_follow_the_f64_model_and_stay_silent_before_the_first_note() {
    let synth = sine_project();
    let params = adsr_actual(&synth.studio.project, synth.suite);
    for rate in RATES {
        let (left, right) = left_right(&synth.render(rate, 512));
        assert_eq!(bits(&left), bits(&right));
        let all = voices(rate);
        let expected = heard_sine(rate, params, &all, 20_000.0, left.len());
        let (worst, peak) = peak_error(&left, &expected);
        assert!(peak > 0.6, "rate {rate}: peak {peak}");
        assert!(worst <= 1e-5 * peak, "rate {rate}: worst {worst}");
        let bare = heard_bare(rate, params, &all, left.len());
        let (off, _) = peak_error(&left, &bare);
        assert!(
            off > CONTRACT_TOLERANCE * peak,
            "rate {rate}: the render is within {off} of the bare formula"
        );
        silent_before_the_first_note(&left, rate);
        silent_after_the_last_voice(&left, &expected, rate);
    }
}

#[test]
fn the_cutoff_slope_is_the_lane_plus_the_scaled_lfo_at_every_period_end() {
    let _serial = serial();
    for rate in RATES {
        let (synth, tap) = cutoff_probe();
        let increment = lfo_increment(&synth.studio.project, synth.suite, rate);
        let points = lane_frames(rate);
        let built = compiled(&synth.studio, rate);
        let reader = tap_reader(tap.0, 0).unwrap();
        samples(built, rate, 0, u64::from(rate) * SECONDS as u64, 480);
        let heard = reader.samples();
        assert!(heard.len() >= rate as usize * SECONDS / 32);
        let normalized = |value: f32| (f64::from(value) + 16.0) / 32.0;
        let mut largest = 0.0_f64;
        for (index, sample) in heard.iter().enumerate() {
            let end = sample.grid + 32;
            let (seen, wanted) = (normalized(sample.to), cutoff_at(&points, increment, end));
            assert!((seen - wanted).abs() <= 1e-6, "{rate} {sample:?} {wanted}");
            let lane = lane_oracle(&points, end);
            let sine = (TAU * 2.0 * end as f64 / f64::from(rate)).sin();
            let ideal = (lane + 0.4 * 0.5 * sine).clamp(0.0, 1.0);
            largest = largest.max((seen - ideal).abs());
            if index > 0 {
                assert_eq!(sample.from.to_bits(), heard[index - 1].to.to_bits());
            }
        }
        assert!(largest <= 1e-4, "{rate}: {largest}");
        let low = heard.iter().any(|sample| normalized(sample.to) <= 0.001);
        let high = heard.iter().any(|sample| normalized(sample.to) >= 0.999);
        assert!(low && high, "{rate}: both clamps are reached");
    }
}

#[test]
fn a_sine_through_the_moving_filter_follows_the_lane_and_the_modulation() {
    let mut synth = basic_synth_project();
    synth.set(OSC, "wave", unit("purloom.osc", "wave", 0.0));
    let params = adsr_actual(&synth.studio.project, synth.suite);
    for rate in RATES {
        let increment = lfo_increment(&synth.studio.project, synth.suite, rate);
        let points = lane_frames(rate);
        let hertz = |end: i64| 20.0 * 1_000_f64.powf(cutoff_at(&points, increment, end));
        let (left, right) = left_right(&synth.render(rate, 512));
        assert_eq!(bits(&left), bits(&right));
        let expected = heard_moving(rate, params, &voices(rate), &hertz, left.len());
        let (worst, peak) = peak_error(&left, &expected);
        assert!(peak > 0.2, "rate {rate}: peak {peak}");
        assert!(worst <= 2e-5 * peak, "rate {rate}: worst {worst}");
    }
}

#[test]
fn two_math_nodes_add_then_halve_without_clamping_in_between() {
    let _serial = serial();
    let mut studio = Studio::new();
    let track = studio.track();
    let suite = suite_device(&mut studio, track, &[]);
    let operand = unit("purloom.math", "a", 0.75);
    let first = node(
        &mut studio,
        suite,
        "purloom.math",
        &[("a", operand), ("b", operand)],
    );
    let half = [("scale", unit("purloom.math", "scale", 0.5))];
    let second = node(&mut studio, suite, "purloom.math", &half);
    let tap = node(&mut studio, suite, "test.tap", &[]);
    wire(
        &mut studio,
        suite,
        (Some(first), "out"),
        (Some(second), "a"),
    );
    wire(&mut studio, suite, (Some(second), "out"), (Some(tap), "in"));
    let built = compiled(&studio, 48_000);
    let reader = tap_reader(tap.0, 0).unwrap();
    samples(built, 48_000, 0, 6_400, 480);
    let heard = reader.samples();
    assert!(heard.len() >= 200);
    for sample in &heard {
        assert_eq!(sample.to.to_bits(), 0.75_f32.to_bits(), "{sample:?}");
        assert_eq!(sample.from.to_bits(), 0.75_f32.to_bits(), "{sample:?}");
    }
}

#[test]
fn the_envelope_follows_the_recurrence_gated_at_the_exact_note_frames() {
    let mut synth = basic_synth_project();
    synth.envelope_only();
    let params = adsr_actual(&synth.studio.project, synth.suite);
    for (found, wanted) in params.iter().zip(ADSR) {
        assert!((found - wanted).abs() <= wanted * 1e-5, "{params:?}");
    }
    for rate in RATES {
        let (left, right) = left_right(&synth.render(rate, 512));
        assert_eq!(bits(&left), bits(&right));
        let expected = heard_envelope(rate, params, &voices(rate), left.len());
        let (worst, peak) = peak_error(&left, &expected);
        assert!(peak > 0.7, "rate {rate}: peak {peak}");
        assert!(worst <= 1e-6, "rate {rate}: worst {worst}");
        silent_before_the_first_note(&left, rate);
        silent_after_the_last_voice(&left, &expected, rate);
        let late = |voice: &Voice| Voice {
            on: voice.on + 1,
            off: voice.off + 1,
            ..*voice
        };
        let shifted: Vec<Voice> = voices(rate).iter().map(late).collect();
        let (error, _) = peak_error(&left, &heard_envelope(rate, params, &shifted, left.len()));
        assert!(
            error > 1e-3,
            "rate {rate}: a one frame shift gives only {error}"
        );
    }
}

#[test]
fn the_exposed_attack_and_release_move_the_envelope_and_the_init_preset_restores_the_template() {
    let mut synth = basic_synth_project();
    synth.envelope_only();
    let rate = 48_000;
    let original = synth.render(rate, 512);
    for (name, seconds) in [("attack", 0.02), ("release", 0.06)] {
        let (id, value) = (synth.suite, unit("purloom.adsr", name, seconds));
        synth.studio.run(Command::SetDeviceParam {
            id,
            key: key(name),
            value,
        });
    }
    let params = adsr_actual(&synth.studio.project, synth.suite);
    for (found, wanted) in params.iter().zip([0.02, 0.1, 0.7, 0.06]) {
        assert!((found - wanted).abs() <= wanted * 1e-5, "{params:?}");
    }
    let (left, _) = left_right(&synth.render(rate, 512));
    let expected = heard_envelope(rate, params, &voices(rate), left.len());
    let (worst, peak) = peak_error(&left, &expected);
    assert!(peak > 0.7, "peak {peak}");
    assert!(worst <= 1e-6, "worst {worst}");
    assert_ne!(bits(&left), bits(&left_right(&original).0));

    let inner = synth.studio.project.device(synth.suite).unwrap();
    let preset = inner.inner.as_ref().unwrap().presets[0].id;
    let restore = synth.studio.project.preset_commands(synth.suite, preset);
    synth.studio.run(restore.unwrap());
    assert_eq!(bits(&synth.render(rate, 512)), bits(&original));
}
