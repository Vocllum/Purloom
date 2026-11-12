mod compile_common;

use std::sync::atomic::{AtomicUsize, Ordering};

use compile_common::{
    bits, build, build_with, channel, constant_stereo, cosine, samples, Studio, BUDGET,
};
use purloom_core::{Command, TrackId};
use purloom_devices::{
    Curve, ModuleEntry, ModuleRegistry, ParameterDefinition, ParameterId, ParameterSet,
    ParameterSpec, StereoEffect, Unit,
};
use purloom_engine::{Diagnostic, DiagnosticKind, Severity, Subject};

const RATE: u32 = 48_000;

struct HardClip {
    limit: f32,
}

impl StereoEffect for HardClip {
    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        for sample in left.iter_mut().chain(right.iter_mut()) {
            *sample = sample.clamp(-self.limit, self.limit);
        }
    }
}

struct Ring(u64);

impl StereoEffect for Ring {
    fn process(&mut self, _left: &mut [f32], _right: &mut [f32]) {}

    fn tail_frames(&self) -> u64 {
        self.0
    }
}

static CALLS: AtomicUsize = AtomicUsize::new(0);

struct Counting;

impl StereoEffect for Counting {
    fn process(&mut self, left: &mut [f32], _right: &mut [f32]) {
        CALLS.fetch_add(left.len(), Ordering::Relaxed);
    }
}

fn parameters(definitions: &[(&str, f32, f32, f32)]) -> ParameterSet {
    ParameterSet::new(
        definitions
            .iter()
            .map(|&(id, min, max, default)| {
                ParameterDefinition::new(
                    ParameterId::new(id).unwrap(),
                    id,
                    Unit::Unitless,
                    ParameterSpec::new(min, max, default, Curve::Linear, true).unwrap(),
                )
                .unwrap()
            })
            .collect(),
    )
    .unwrap()
}

fn entry(kind: &'static str, build: fn(&[f32], u32) -> Box<dyn StereoEffect>) -> ModuleEntry {
    ModuleEntry {
        kind,
        version: 1,
        parameters: parameters(&[("threshold", 0.01, 1.0, 0.5)]),
        build,
    }
}

fn registry() -> ModuleRegistry {
    let mut registry = ModuleRegistry::builtin();
    for module in [
        entry("test.clip", |values, _| {
            Box::new(HardClip {
                limit: values.first().copied().unwrap_or(0.5),
            })
        }),
        entry("test.ring-700", |_, _| Box::new(Ring(700))),
        entry("test.ring-1300", |_, _| Box::new(Ring(1_300))),
        entry("test.ring-max", |_, _| Box::new(Ring(u64::MAX))),
        entry("test.count", |_, _| Box::new(Counting)),
    ] {
        registry.register(module).unwrap();
    }
    registry
}

fn with_wave(frames: usize) -> (Studio, TrackId) {
    let mut studio = Studio::new();
    let wave = cosine(frames, 300.0, 48_000.0, 0.6);
    let stereo: Vec<f32> = wave.iter().flat_map(|&x| [x, -0.5 * x]).collect();
    let asset = studio.float("wave.wav", &stereo, 2, RATE);
    let track = studio.track();
    studio.clip(track, asset, 0, 0, frames as i64);
    (studio, track)
}

fn rendered(studio: &Studio, frames: u64) -> (Vec<f32>, Vec<Diagnostic>) {
    let mut store = studio.store(BUDGET);
    let compiled = build_with(&studio.project, &mut store, &registry(), RATE);
    let diagnostics = compiled.diagnostics.clone();
    (samples(compiled, RATE, 0, frames, 512), diagnostics)
}

#[test]
fn unknown_kinds_and_versions_are_bypassed_with_an_error_each() {
    let (plain, _) = with_wave(1_000);
    let (expected, none) = rendered(&plain, 1_000);
    assert!(none.is_empty());
    for (kind, version) in [
        ("vendor.mystery", 1),
        ("purloom.gain", 2),
        ("purloom.gain", 0),
        ("purloom.peq", 7),
        ("test.clip", 9),
    ] {
        let (mut studio, track) = with_wave(1_000);
        let device = studio.device(track, kind, version, true, &[("gain_db", 0.2)]);
        let (out, diagnostics) = rendered(&studio, 1_000);
        assert_eq!(bits(&out), bits(&expected), "{kind}@{version}");
        assert_eq!(
            diagnostics,
            [Diagnostic {
                severity: Severity::Error,
                subject: Subject::Device(device),
                kind: DiagnosticKind::UnknownModule
            }],
            "{kind}@{version}"
        );
    }
}

#[test]
fn a_disabled_device_is_left_out_without_a_word() {
    let (plain, _) = with_wave(1_000);
    let (expected, _) = rendered(&plain, 1_000);
    let (mut studio, track) = with_wave(1_000);
    let quiet = studio.device(track, "purloom.gain", 1, false, &[("gain_db", 0.25)]);
    studio.device(track, "vendor.mystery", 1, false, &[]);
    let (out, diagnostics) = rendered(&studio, 1_000);
    assert!(diagnostics.is_empty());
    assert_eq!(bits(&out), bits(&expected));
    studio.run(Command::SetDeviceEnabled {
        id: quiet,
        enabled: true,
    });
    let (out, diagnostics) = rendered(&studio, 1_000);
    assert_eq!(diagnostics.len(), 0);
    assert_ne!(bits(&out), bits(&expected));
}

#[test]
fn unknown_parameters_are_reported_once_each_and_the_known_ones_apply() {
    let (mut studio, track) = with_wave(1_000);
    let device = studio.device(
        track,
        "purloom.gain",
        1,
        true,
        &[("zzz", 0.1), ("gain_db", 0.75), ("bogus", 0.5)],
    );
    let (out, diagnostics) = rendered(&studio, 1_000);
    let key = |name: &str| Diagnostic {
        severity: Severity::Warning,
        subject: Subject::Device(device),
        kind: DiagnosticKind::UnknownParam(name.to_owned()),
    };
    assert_eq!(diagnostics, [key("bogus"), key("zzz")]);
    let (plain, _) = with_wave(1_000);
    let (source, _) = rendered(&plain, 1_000);
    let gain = 10f64.powf(-12.0 / 20.0) as f32;
    for (got, original) in out.iter().zip(&source) {
        let expected = original * gain;
        assert!((got - expected).abs() <= 2e-7 * expected.abs().max(1e-3));
    }
}

#[test]
fn the_gain_module_follows_the_decibel_formula_through_the_whole_pipeline() {
    let mut studio = Studio::new();
    let asset = studio.float("one.wav", &constant_stereo(1.0, 1.0, 40), 2, RATE);
    let track = studio.track();
    studio.clip(track, asset, 0, 0, 40);
    let device = studio.device(track, "purloom.gain", 1, true, &[]);
    let mut store = studio.store(BUDGET);
    let registry = registry();
    let compiled = build_with(&studio.project, &mut store, &registry, RATE);
    assert_eq!(
        bits(&samples(compiled, RATE, 0, 40, 40)),
        vec![1.0_f32.to_bits(); 80]
    );
    for step in [0_i64, 1, 17, 64, 100, 111, 127, 128] {
        studio.run(Command::SetDeviceParam {
            id: device,
            key: purloom_core::ParamKey::new("gain_db").unwrap(),
            value: step as f64 / 128.0,
        });
        let compiled = build_with(&studio.project, &mut store, &registry, RATE);
        let out = samples(compiled, RATE, 0, 40, 40);
        let decibels = -120.0 + 1.125 * step as f64;
        let expected = if step == 0 {
            0.0
        } else {
            10f64.powf(decibels / 20.0) as f32
        };
        for value in out {
            assert!(
                value.to_bits().abs_diff(expected.to_bits()) <= 1,
                "step {step}: {value} vs {expected}"
            );
        }
    }
}

fn steady_state_decibels(samples: &[f32], hz: f64, rate: f64, periods: usize) -> f64 {
    let period = (rate / hz).round() as usize;
    let window = &samples[samples.len() - periods * period..];
    let (mut sine, mut cosine) = (0.0, 0.0);
    for (index, &value) in window.iter().enumerate() {
        let phase = std::f64::consts::TAU * hz * index as f64 / rate;
        sine += f64::from(value) * phase.sin();
        cosine += f64::from(value) * phase.cos();
    }
    let amplitude = 2.0 * sine.hypot(cosine) / window.len() as f64;
    20.0 * (amplitude / 0.1).log10()
}

fn peaking_decibels(hz: f64, rate: f64, gain_db: f64, centre: f64, q: f64) -> f64 {
    let amplitude = 10f64.powf(gain_db / 40.0);
    let w0 = std::f64::consts::TAU * centre / rate;
    let alpha = w0.sin() / (2.0 * q);
    let b = [
        1.0 + alpha * amplitude,
        -2.0 * w0.cos(),
        1.0 - alpha * amplitude,
    ];
    let a = [
        1.0 + alpha / amplitude,
        -2.0 * w0.cos(),
        1.0 - alpha / amplitude,
    ];
    let w = std::f64::consts::TAU * hz / rate;
    let response = |c: [f64; 3]| {
        let real = c[0] + c[1] * w.cos() + c[2] * (2.0 * w).cos();
        let imaginary = -(c[1] * w.sin() + c[2] * (2.0 * w).sin());
        real.hypot(imaginary)
    };
    20.0 * (response(b) / response(a)).log10()
}

#[test]
fn the_peq_module_matches_the_rbj_closed_form_in_steady_state_at_each_rate() {
    for (rate, tones) in [
        (44_100_u32, [441.0, 900.0, 4_410.0]),
        (48_000, [250.0, 1_000.0, 4_000.0]),
        (96_000, [500.0, 1_000.0, 8_000.0]),
    ] {
        for hz in tones {
            let frames = rate as usize / 2;
            let mut studio = Studio::new();
            let wave = cosine(frames, hz, f64::from(rate), 0.1);
            let asset = studio.float("tone.wav", &wave, 1, rate);
            let track = studio.track();
            studio.clip(track, asset, 0, 0, frames as i64);
            studio.device(track, "purloom.peq", 1, true, &[("gain_db", 0.75)]);
            let mut store = studio.store(BUDGET);
            let compiled = build(&studio.project, &mut store, rate);
            let out = channel(&samples(compiled, rate, 0, frames as u64, 512), 0);
            let measured = steady_state_decibels(&out, hz, f64::from(rate), 20);
            let expected = peaking_decibels(hz, f64::from(rate), 12.0, 1_000.0, 0.707);
            assert!(
                (measured - expected).abs() <= 0.05,
                "{rate} Hz tone {hz}: {measured} dB vs {expected} dB"
            );
        }
    }
}

#[test]
fn the_reported_tail_is_where_the_impulse_response_falls_below_minus_120_db() {
    for rate in [44_100_u32, 48_000, 96_000] {
        let mut studio = Studio::new();
        let asset = studio.float("click.wav", &[1.0], 1, rate);
        let track = studio.track();
        studio.clip(track, asset, 0, 0, 1);
        studio.device(
            track,
            "purloom.peq",
            1,
            true,
            &[("gain_db", 0.9), ("q", 0.8)],
        );
        let mut store = studio.store(BUDGET);
        let compiled = build(&studio.project, &mut store, rate);
        let (end, tail) = (compiled.content_end, compiled.tail_frames);
        assert_eq!(end, 1);
        assert!(tail > 100 && tail < 10 * u64::from(rate), "{tail}");
        let out = channel(&samples(compiled, rate, 0, 1 + tail + 3_000, 512), 0);
        let loud_before = out[1..tail as usize].iter().any(|v| v.abs() >= 1e-6);
        assert!(loud_before, "the filter must ring for a while at {rate} Hz");
        assert!(
            out[1 + tail as usize..].iter().all(|v| v.abs() < 1e-6),
            "{rate} Hz tail {tail}"
        );
    }
}

#[test]
fn the_chain_runs_in_device_order() {
    let wave = constant_stereo(0.8, 0.8, 100);
    let mut results = Vec::new();
    for gain_first in [true, false] {
        let mut studio = Studio::new();
        let asset = studio.float("w.wav", &wave, 2, RATE);
        let track = studio.track();
        studio.clip(track, asset, 0, 0, 100);
        if gain_first {
            studio.device(
                track,
                "purloom.gain",
                1,
                true,
                &[("gain_db", 100.0 / 128.0)],
            );
            studio.device(track, "test.clip", 1, true, &[]);
        } else {
            studio.device(track, "test.clip", 1, true, &[]);
            studio.device(
                track,
                "purloom.gain",
                1,
                true,
                &[("gain_db", 100.0 / 128.0)],
            );
        }
        let (out, diagnostics) = rendered(&studio, 100);
        assert!(diagnostics.is_empty());
        results.push(out[0]);
    }
    let gain = 10f64.powf(-7.5 / 20.0) as f32;
    assert!((results[0] - 0.8 * gain).abs() < 1e-6, "{}", results[0]);
    assert!((results[1] - 0.5 * gain).abs() < 1e-6, "{}", results[1]);
    assert!(results[0] - results[1] > 0.1);
}

#[test]
fn each_track_has_its_own_chain() {
    let mut studio = Studio::new();
    let asset = studio.float("w.wav", &constant_stereo(0.8, 0.8, 100), 2, RATE);
    let (first, second) = (studio.track(), studio.track());
    studio.clip(first, asset, 0, 0, 100);
    studio.clip(second, asset, 0, 0, 100);
    studio.device(second, "test.clip", 1, true, &[]);
    let (out, _) = rendered(&studio, 100);
    assert!((out[0] - 1.3).abs() < 1e-6, "{}", out[0]);
}

#[test]
fn the_end_and_the_tail_count_audible_buses_and_enabled_known_devices_only() {
    let mut studio = Studio::new();
    let source = |studio: &mut Studio, name: &str, frames: usize| {
        studio.float(name, &vec![0.25; frames], 1, RATE)
    };
    let (short, long, longest) = (
        source(&mut studio, "short.wav", 1_000),
        source(&mut studio, "long.wav", 2_000),
        source(&mut studio, "longest.wav", 5_000),
    );
    let tracks: Vec<TrackId> = (0..3).map(|_| studio.track()).collect();
    studio.clip(tracks[0], short, 0, 0, 1_000);
    studio.clip(tracks[1], long, 0, 0, 2_000);
    studio.clip(tracks[2], longest, 0, 0, 5_000);
    studio.device(tracks[0], "test.ring-700", 1, true, &[]);
    studio.device(tracks[0], "test.ring-1300", 1, true, &[]);
    let disabled = studio.device(tracks[0], "test.ring-max", 1, false, &[]);
    studio.device(tracks[0], "vendor.mystery", 1, true, &[]);
    studio.device(tracks[1], "test.ring-1300", 1, true, &[]);
    studio.device(tracks[2], "test.ring-max", 1, true, &[]);
    let mut store = studio.store(BUDGET);
    let registry = registry();

    studio.mix(tracks[2], 1.0, 0.0, true, false);
    let compiled = build_with(&studio.project, &mut store, &registry, RATE);
    assert_eq!((compiled.content_end, compiled.tail_frames), (2_000, 2_000));

    studio.mix(tracks[1], 1.0, 0.0, false, true);
    let compiled = build_with(&studio.project, &mut store, &registry, RATE);
    assert_eq!((compiled.content_end, compiled.tail_frames), (2_000, 1_300));

    studio.mix(tracks[1], 1.0, 0.0, false, false);
    studio.mix(tracks[2], 1.0, 0.0, false, true);
    let compiled = build_with(&studio.project, &mut store, &registry, RATE);
    assert_eq!(compiled.content_end, 5_000);
    assert_eq!(compiled.tail_frames, 10 * u64::from(RATE));

    studio.mix(tracks[2], 1.0, 0.0, true, false);
    studio.mix(tracks[1], 1.0, 0.0, true, false);
    let compiled = build_with(&studio.project, &mut store, &registry, RATE);
    assert_eq!((compiled.content_end, compiled.tail_frames), (1_000, 2_000));

    studio.run(Command::SetDeviceEnabled {
        id: disabled,
        enabled: true,
    });
    let compiled = build_with(&studio.project, &mut store, &registry, 44_100);
    assert_eq!(compiled.tail_frames, 441_000);
}

#[test]
fn tails_saturate_instead_of_wrapping_and_an_empty_project_has_none() {
    let mut studio = Studio::new();
    let asset = studio.float("a.wav", &[0.5; 10], 1, RATE);
    let track = studio.track();
    studio.clip(track, asset, 0, 0, 10);
    studio.device(track, "test.ring-max", 1, true, &[]);
    studio.device(track, "test.ring-max", 1, true, &[]);
    studio.device(track, "test.ring-700", 1, true, &[]);
    let mut store = studio.store(BUDGET);
    let compiled = build_with(&studio.project, &mut store, &registry(), RATE);
    assert_eq!(compiled.tail_frames, 480_000);
    let empty = Studio::new();
    let mut store = empty.store(BUDGET);
    let compiled = build_with(&empty.project, &mut store, &registry(), RATE);
    assert_eq!((compiled.content_end, compiled.tail_frames), (0, 0));
    assert!(compiled.diagnostics.is_empty());
}

#[test]
fn an_audible_bus_without_clips_still_contributes_its_chain_tail() {
    let mut studio = Studio::new();
    let track = studio.track();
    studio.device(track, "test.ring-700", 1, true, &[]);
    let mut store = studio.store(BUDGET);
    let compiled = build_with(&studio.project, &mut store, &registry(), RATE);
    assert_eq!((compiled.content_end, compiled.tail_frames), (0, 700));
}

#[test]
fn the_devices_of_a_silenced_track_keep_running() {
    let (mut studio, track) = with_wave(300);
    studio.device(track, "test.count", 1, true, &[]);
    studio.mix(track, 1.0, 0.0, true, false);
    let before = CALLS.load(Ordering::Relaxed);
    let (out, _) = rendered(&studio, 300);
    assert_eq!(bits(&out), vec![0; 600]);
    assert_eq!(CALLS.load(Ordering::Relaxed) - before, 300);
}
