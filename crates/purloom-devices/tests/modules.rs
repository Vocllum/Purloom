mod common;
#[path = "common/harness.rs"]
mod harness;

use harness::{
    cases, check_defaults, check_everything, check_no_heap, check_partitions, for_every_entry,
};
use purloom_devices::{
    Curve, DuplicateModule, ModuleEntry, ModuleRegistry, ParameterDefinition, ParameterId,
    ParameterSet, ParameterSpec, StereoEffect, Unit,
};

fn parameter_set(parameters: &[(&str, f32, f32, f32, Curve)]) -> ParameterSet {
    ParameterSet::new(
        parameters
            .iter()
            .map(|&(id, min, max, default, curve)| {
                ParameterDefinition::new(
                    ParameterId::new(id).unwrap(),
                    id,
                    Unit::Unitless,
                    ParameterSpec::new(min, max, default, curve, true).unwrap(),
                )
                .unwrap()
            })
            .collect(),
    )
    .unwrap()
}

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

fn clip_entry() -> ModuleEntry {
    ModuleEntry {
        kind: "test.clip",
        version: 1,
        parameters: parameter_set(&[("threshold", 0.01, 1.0, 0.5, Curve::Linear)]),
        build: |values, _rate| {
            Box::new(HardClip {
                limit: values.first().copied().unwrap_or(0.5),
            })
        },
    }
}

struct Leaky {
    previous: f32,
}

impl StereoEffect for Leaky {
    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        self.previous = 0.0;
        for sample in left.iter_mut().chain(right.iter_mut()) {
            let output = 0.5 * *sample + 0.5 * self.previous;
            self.previous = *sample;
            *sample = output;
        }
    }
}

struct Allocating;

impl StereoEffect for Allocating {
    fn process(&mut self, left: &mut [f32], _right: &mut [f32]) {
        let copy = left.to_vec();
        left.copy_from_slice(&copy);
    }
}

struct Scaled(f32);

impl StereoEffect for Scaled {
    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        for sample in left.iter_mut().chain(right.iter_mut()) {
            *sample *= self.0;
        }
    }
}

fn leaky_entry() -> ModuleEntry {
    ModuleEntry {
        kind: "test.leaky",
        version: 1,
        parameters: parameter_set(&[]),
        build: |_values, _rate| Box::new(Leaky { previous: 0.0 }),
    }
}

fn allocating_entry() -> ModuleEntry {
    ModuleEntry {
        kind: "test.allocating",
        version: 1,
        parameters: parameter_set(&[]),
        build: |_values, _rate| Box::new(Allocating),
    }
}

fn wrong_fallback_entry() -> ModuleEntry {
    ModuleEntry {
        kind: "test.wrong-fallback",
        version: 1,
        parameters: parameter_set(&[("level", 0.0, 1.0, 0.5, Curve::Linear)]),
        build: |values, _rate| Box::new(Scaled(values.first().copied().unwrap_or(0.0))),
    }
}

fn registry_with_clip() -> ModuleRegistry {
    let mut registry = ModuleRegistry::builtin();
    registry.register(clip_entry()).unwrap();
    registry
}

struct Placed<'a> {
    kind: &'a str,
    version: u32,
    stored: Vec<(&'a str, f64)>,
}

fn run_chain(
    registry: &ModuleRegistry,
    devices: &[Placed],
    rate: u32,
    left: &[f32],
    right: &[f32],
) -> (Vec<f32>, Vec<f32>) {
    let mut chain: Vec<Box<dyn StereoEffect>> = devices
        .iter()
        .map(|device| {
            let entry = registry.get(device.kind, device.version).unwrap();
            let actual = entry.actual_values(device.stored.iter().copied());
            (entry.build)(&actual.values, rate)
        })
        .collect();
    let (mut left, mut right) = (left.to_vec(), right.to_vec());
    for effect in &mut chain {
        effect.process(&mut left, &mut right);
    }
    (left, right)
}

fn bits(value: f32) -> u32 {
    value.to_bits()
}

#[test]
fn the_builtin_registry_holds_exactly_the_two_documented_modules() {
    let registry = ModuleRegistry::builtin();
    assert_eq!(registry.entries().len(), 6);
    for kind in [
        "purloom.reverb",
        "purloom.delay",
        "purloom.compressor",
        "purloom.chorus",
    ] {
        assert!(registry.get(kind, 1).is_some(), "{kind}");
    }
    let gain = registry.get("purloom.gain", 1).unwrap();
    assert_eq!((gain.kind, gain.version), ("purloom.gain", 1));
    let described: Vec<_> = gain
        .parameters
        .definitions()
        .iter()
        .map(|definition| {
            let spec = definition.spec();
            (
                definition.id().as_str().to_owned(),
                spec.min(),
                spec.max(),
                spec.default_value(),
                spec.curve(),
            )
        })
        .collect();
    assert_eq!(
        described,
        vec![("gain_db".to_owned(), -120.0, 24.0, 0.0, Curve::Linear)]
    );
    let peq = registry.get("purloom.peq", 1).unwrap();
    assert_eq!((peq.kind, peq.version), ("purloom.peq", 1));
    let described: Vec<_> = peq
        .parameters
        .definitions()
        .iter()
        .map(|definition| {
            let spec = definition.spec();
            (
                definition.id().as_str().to_owned(),
                spec.min(),
                spec.max(),
                spec.default_value(),
                spec.curve(),
            )
        })
        .collect();
    assert_eq!(
        described,
        vec![
            (
                "freq".to_owned(),
                20.0,
                20_000.0,
                1_000.0,
                Curve::Exponential
            ),
            ("q".to_owned(), 0.1, 40.0, 0.707, Curve::Exponential),
            ("gain_db".to_owned(), -24.0, 24.0, 0.0, Curve::Linear),
        ]
    );
}

#[test]
fn unknown_kinds_and_versions_are_not_found() {
    let registry = ModuleRegistry::builtin();
    for (kind, version) in [
        ("purloom.gain", 0),
        ("purloom.gain", 2),
        ("purloom.gain", u32::MAX),
        ("purloom.peq", 0),
        ("purloom.peq", 2),
        ("Purloom.gain", 1),
        ("purloom.GAIN", 1),
        ("purloom.gain ", 1),
        (" purloom.gain", 1),
        ("purloom", 1),
        ("purloom.gain.extra", 1),
        ("gain", 1),
        ("", 1),
        ("", 0),
        ("test.clip", 1),
    ] {
        assert!(registry.get(kind, version).is_none(), "{kind}@{version}");
    }
    assert!(ModuleRegistry::new().get("purloom.gain", 1).is_none());
    assert!(ModuleRegistry::default().entries().is_empty());
}

#[test]
fn a_second_registration_of_the_same_kind_and_version_is_refused_and_changes_nothing() {
    let mut registry = ModuleRegistry::builtin();
    let replacement = ModuleEntry {
        kind: "purloom.gain",
        version: 1,
        parameters: parameter_set(&[("other", 0.0, 1.0, 0.5, Curve::Linear)]),
        build: |_values, _rate| Box::new(Scaled(0.0)),
    };
    assert_eq!(
        registry.register(replacement.clone()),
        Err(DuplicateModule {
            kind: "purloom.gain",
            version: 1
        })
    );
    assert_eq!(registry.entries().len(), 6);
    let kept = registry.get("purloom.gain", 1).unwrap();
    assert_eq!(kept.parameters.definitions()[0].id().as_str(), "gain_db");
    let mut left = [1.0f32, -0.5];
    let mut right = [0.25f32, 2.0];
    (kept.build)(&[0.0], 48_000).process(&mut left, &mut right);
    assert_eq!((left, right), ([1.0, -0.5], [0.25, 2.0]));
    let message = registry.register(replacement).unwrap_err().to_string();
    assert!(message.contains("purloom.gain") && message.contains('1'));

    let mut registry = ModuleRegistry::new();
    registry.register(clip_entry()).unwrap();
    assert!(registry.register(clip_entry()).is_err());
    assert_eq!(registry.entries().len(), 1);
}

#[test]
fn other_versions_and_other_kinds_register_beside_existing_entries() {
    let mut registry = registry_with_clip();
    let mut second_version = clip_entry();
    second_version.version = 2;
    registry.register(second_version).unwrap();
    let mut other_kind = clip_entry();
    other_kind.kind = "test.clip-b";
    registry.register(other_kind).unwrap();
    assert_eq!(registry.entries().len(), 9);
    for (kind, version) in [
        ("purloom.gain", 1),
        ("purloom.peq", 1),
        ("purloom.reverb", 1),
        ("purloom.delay", 1),
        ("purloom.compressor", 1),
        ("purloom.chorus", 1),
        ("test.clip", 1),
        ("test.clip", 2),
        ("test.clip-b", 1),
    ] {
        let entry = registry.get(kind, version).unwrap();
        assert_eq!((entry.kind, entry.version), (kind, version));
    }
    assert!(registry.get("test.clip", 3).is_none());
}

#[test]
fn registered_effects_can_move_to_another_thread() {
    let registry = registry_with_clip();
    let mut effects: Vec<Box<dyn StereoEffect>> = registry
        .entries()
        .iter()
        .map(|entry| (entry.build)(&[], 48_000))
        .collect();
    std::thread::spawn(move || {
        let (mut left, mut right) = ([0.5f32; 4], [0.25f32; 4]);
        for effect in &mut effects {
            effect.process(&mut left, &mut right);
        }
    })
    .join()
    .unwrap();
}

#[test]
fn the_default_tail_of_an_effect_is_zero() {
    let registry = registry_with_clip();
    let clip = registry.get("test.clip", 1).unwrap();
    assert_eq!((clip.build)(&[], 48_000).tail_frames(), 0);
}

#[test]
fn an_empty_map_gives_the_defaults_literally() {
    let registry = ModuleRegistry::builtin();
    let gain = registry.get("purloom.gain", 1).unwrap();
    let actual = gain.actual_values(std::iter::empty());
    assert_eq!(actual.values.len(), 1);
    assert_eq!(bits(actual.values[0]), bits(0.0));
    assert!(actual.unknown.is_empty());
    let peq = registry.get("purloom.peq", 1).unwrap();
    let actual = peq.actual_values(std::iter::empty());
    assert_eq!(
        actual.values.iter().copied().map(bits).collect::<Vec<_>>(),
        [1_000.0f32, 0.707, 0.0].map(bits)
    );
}

#[test]
fn values_follow_the_parameter_order_and_missing_keys_take_their_own_default() {
    let peq = ModuleRegistry::builtin()
        .get("purloom.peq", 1)
        .unwrap()
        .clone();
    let only_q = peq.actual_values([("q", 1.0)]);
    assert_eq!(only_q.values, vec![1_000.0, 40.0, 0.0]);
    let only_gain = peq.actual_values([("gain_db", 1.0)]);
    assert_eq!(only_gain.values, vec![1_000.0, 0.707, 24.0]);
    let only_freq = peq.actual_values([("freq", 1.0)]);
    assert_eq!(only_freq.values, vec![20_000.0, 0.707, 0.0]);
    let reordered = peq.actual_values([("gain_db", 0.0), ("freq", 0.0), ("q", 0.0)]);
    assert_eq!(reordered.values, vec![20.0, 0.1, -24.0]);
}

#[test]
fn the_endpoints_of_every_curve_map_exactly() {
    let registry = ModuleRegistry::builtin();
    let gain = registry.get("purloom.gain", 1).unwrap();
    assert_eq!(gain.actual_values([("gain_db", 0.0)]).values, vec![-120.0]);
    assert_eq!(gain.actual_values([("gain_db", 1.0)]).values, vec![24.0]);
    let peq = registry.get("purloom.peq", 1).unwrap();
    let low = peq.actual_values([("freq", 0.0), ("q", 0.0), ("gain_db", 0.0)]);
    assert_eq!(low.values, vec![20.0, 0.1, -24.0]);
    let high = peq.actual_values([("freq", 1.0), ("q", 1.0), ("gain_db", 1.0)]);
    assert_eq!(high.values, vec![20_000.0, 40.0, 24.0]);
}

fn within_ulps(actual: f32, expected: f64, ulps: f64) -> bool {
    let nearest = expected.abs() as f32;
    let spacing = f64::from(f32::from_bits(nearest.to_bits() + 1)) - f64::from(nearest);
    (f64::from(actual) - expected).abs() <= ulps * spacing
}

#[test]
fn stored_values_map_through_the_linear_and_exponential_curves() {
    let peq = ModuleRegistry::builtin()
        .get("purloom.peq", 1)
        .unwrap()
        .clone();
    for n in [0.0625f64, 0.25, 0.5, 0.75, 0.9375, 0.3, 0.7] {
        let narrowed = f64::from(n as f32);
        let actual = peq.actual_values([("freq", n), ("q", n), ("gain_db", n)]);
        let freq = 20.0 * 1000f64.powf(narrowed);
        let q = 0.1 * 400f64.powf(narrowed);
        let gain_db = -24.0 + 48.0 * narrowed;
        assert!(within_ulps(actual.values[0], freq, 1.0), "freq at {n}");
        assert!(within_ulps(actual.values[1], q, 1.0), "q at {n}");
        assert!(
            within_ulps(actual.values[2], gain_db, 1.0),
            "gain_db at {n}"
        );
    }
    let gain = ModuleRegistry::builtin()
        .get("purloom.gain", 1)
        .unwrap()
        .clone();
    for n in [0.25f64, 0.5, 0.75, 0.2, 0.9] {
        let actual = gain.actual_values([("gain_db", n)]);
        let expected = -120.0 + 144.0 * f64::from(n as f32);
        assert!(within_ulps(actual.values[0], expected, 1.0), "gain at {n}");
    }
}

#[test]
fn a_stored_value_is_narrowed_to_f32_with_round_to_nearest_before_it_is_mapped() {
    let peq = ModuleRegistry::builtin()
        .get("purloom.peq", 1)
        .unwrap()
        .clone();
    let frequency_of = |narrowed: f32| (20.0 * 1000f64.powf(f64::from(narrowed))) as f32;
    for base in [0.55f32, 0.6, 0.7, 0.8, 0.93] {
        let below = base;
        let above = f32::from_bits(base.to_bits() + 1);
        assert_ne!(frequency_of(below), frequency_of(above));
        let midpoint = (f64::from(below) + f64::from(above)) / 2.0;
        let rounds_up = midpoint + 1e-12;
        let rounds_down = midpoint - 1e-12;
        assert_eq!(rounds_up as f32, above);
        assert_eq!(rounds_down as f32, below);
        assert_eq!(
            peq.actual_values([("freq", rounds_up)]).values[0],
            frequency_of(above),
            "just above the midpoint after {base}"
        );
        assert_eq!(
            peq.actual_values([("freq", rounds_down)]).values[0],
            frequency_of(below),
            "just below the midpoint after {base}"
        );
    }
}

#[test]
fn values_outside_zero_to_one_clamp_and_non_finite_values_count_as_missing() {
    let peq = ModuleRegistry::builtin()
        .get("purloom.peq", 1)
        .unwrap()
        .clone();
    let defaults = vec![1_000.0f32, 0.707, 0.0];
    for (stored, expected) in [
        (1.5f64, 20_000.0f32),
        (1e300, 20_000.0),
        (f64::MAX, 20_000.0),
        (-0.5, 20.0),
        (-1e300, 20.0),
        (-0.0, 20.0),
        (0.0, 20.0),
    ] {
        assert_eq!(
            peq.actual_values([("freq", stored)]).values[0],
            expected,
            "{stored:e}"
        );
    }
    for stored in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(
            peq.actual_values([("freq", stored), ("q", stored), ("gain_db", stored)])
                .values,
            defaults,
            "{stored}"
        );
    }
}

#[test]
fn unknown_keys_are_reported_sorted_without_repeats_and_change_nothing() {
    let peq = ModuleRegistry::builtin()
        .get("purloom.peq", 1)
        .unwrap()
        .clone();
    let known = peq.actual_values([("freq", 0.25), ("gain_db", 0.75)]);
    assert!(known.unknown.is_empty());
    let mixed = peq.actual_values([
        ("zeta", 0.5),
        ("freq", 0.25),
        ("Q", 0.5),
        ("alpha", 0.1),
        ("gain_db", 0.75),
        ("zeta", 0.9),
        ("", 0.2),
        ("freq ", 0.3),
    ]);
    assert_eq!(mixed.values, known.values);
    assert_eq!(mixed.unknown, vec!["", "Q", "alpha", "freq ", "zeta"]);
    let only_unknown = peq.actual_values([("nothing", 1.0)]);
    assert_eq!(only_unknown.values, vec![1_000.0, 0.707, 0.0]);
    assert_eq!(only_unknown.unknown, vec!["nothing"]);
}

#[test]
fn the_last_entry_for_a_repeated_key_wins() {
    let gain = ModuleRegistry::builtin()
        .get("purloom.gain", 1)
        .unwrap()
        .clone();
    let repeated = gain.actual_values([("gain_db", 0.0), ("gain_db", 1.0)]);
    assert_eq!(repeated.values, vec![24.0]);
    let reversed = gain.actual_values([("gain_db", 1.0), ("gain_db", 0.0)]);
    assert_eq!(reversed.values, vec![-120.0]);
}

#[test]
fn stepped_parameters_quantize_through_param() {
    let entry = ModuleEntry {
        kind: "test.steps",
        version: 1,
        parameters: parameter_set(&[("mode", 0.0, 3.0, 0.0, Curve::Stepped { levels: 4 })]),
        build: |_values, _rate| Box::new(Scaled(1.0)),
    };
    for (stored, expected) in [
        (0.0, 0.0f32),
        (0.1, 0.0),
        (0.2, 1.0),
        (0.4, 1.0),
        (0.5, 2.0),
        (0.7, 2.0),
        (0.9, 3.0),
        (1.0, 3.0),
    ] {
        assert_eq!(
            entry.actual_values([("mode", stored)]).values,
            vec![expected],
            "stored {stored}"
        );
    }
}

#[test]
fn every_builtin_module_passes_the_generic_harness() {
    for_every_entry(&ModuleRegistry::builtin(), check_everything);
}

#[test]
fn the_harness_also_covers_a_test_only_non_linear_module() {
    let registry = registry_with_clip();
    assert_eq!(registry.entries().len(), 7);
    for_every_entry(&registry, check_everything);
}

#[test]
fn the_harness_covers_every_rate_and_parameter_corner() {
    for entry in ModuleRegistry::builtin().entries() {
        let all = cases(entry);
        assert_eq!(all.len(), 5 * 9, "{}", entry.kind);
        for rate in harness::RATES {
            assert!(all.iter().any(|case| case.rate == rate));
        }
        assert!(all.iter().any(|case| case.label.starts_with("defaults")));
        assert!(all.iter().any(|case| case.label.starts_with("all minimum")));
        assert!(all.iter().any(|case| case.label.starts_with("all maximum")));
    }
}

#[test]
fn the_harness_flags_a_module_whose_state_depends_on_the_block_length() {
    let entry = leaky_entry();
    let case = &cases(&entry)[0];
    let message = check_partitions(&entry, case, 5).unwrap_err();
    assert!(
        message.contains("left") || message.contains("right"),
        "{message}"
    );
    assert!(check_everything(&entry).is_err());
}

#[test]
fn the_harness_flags_a_module_that_allocates_while_processing() {
    let entry = allocating_entry();
    let case = &cases(&entry)[0];
    check_partitions(&entry, case, 5).unwrap();
    let message = check_no_heap(&entry, case).unwrap_err();
    assert!(message.contains("heap events"), "{message}");
}

#[test]
fn the_harness_flags_a_build_whose_fallback_differs_from_the_declared_default() {
    let entry = wrong_fallback_entry();
    let message = check_defaults(&entry).unwrap_err();
    assert!(message.contains("build(&[])"), "{message}");
}

#[test]
fn the_harness_passes_a_well_behaved_module() {
    check_everything(&clip_entry()).unwrap();
}

#[test]
fn chain_order_changes_the_result_when_a_module_is_not_linear() {
    let registry = registry_with_clip();
    let frames = 256;
    let left: Vec<f32> = (0..frames)
        .map(|n| (0.8 * (std::f64::consts::TAU * n as f64 / 64.0).sin()) as f32)
        .collect();
    let right: Vec<f32> = (0..frames)
        .map(|n| (0.3 * (std::f64::consts::TAU * n as f64 / 40.0).cos()) as f32)
        .collect();
    let gain = || Placed {
        kind: "purloom.gain",
        version: 1,
        stored: vec![("gain_db", 0.875)],
    };
    let clip = || Placed {
        kind: "test.clip",
        version: 1,
        stored: vec![],
    };
    let (gain_first_left, gain_first_right) =
        run_chain(&registry, &[gain(), clip()], 48_000, &left, &right);
    let (clip_first_left, clip_first_right) =
        run_chain(&registry, &[clip(), gain()], 48_000, &left, &right);
    let factor = 10f64.powf(6.0 / 20.0);
    for n in 0..frames {
        for (input, gain_first, clip_first) in [
            (left[n], gain_first_left[n], clip_first_left[n]),
            (right[n], gain_first_right[n], clip_first_right[n]),
        ] {
            let amplified = f64::from(input) * factor;
            assert!(
                within_ulps(gain_first, amplified.clamp(-0.5, 0.5), 2.0),
                "gain first at {n}"
            );
            assert!(
                within_ulps(clip_first, f64::from(input).clamp(-0.5, 0.5) * factor, 2.0),
                "clip first at {n}"
            );
        }
    }
    let peak_difference = gain_first_left
        .iter()
        .zip(&clip_first_left)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0f32, f32::max);
    assert!(peak_difference > 0.4, "the orders agree: {peak_difference}");
    assert_ne!(gain_first_left, clip_first_left);
    assert_ne!(gain_first_right, clip_first_right);
}

#[test]
fn chain_order_of_two_linear_modules_changes_the_result_only_by_rounding() {
    let registry = registry_with_clip();
    let frames = 4_000;
    let mut state = 0x1234_5678_9ABC_DEF1u64;
    let mut noise = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        ((state >> 40) as f32 / (1u64 << 23) as f32) - 1.0
    };
    let left: Vec<f32> = (0..frames).map(|_| noise()).collect();
    let right: Vec<f32> = (0..frames).map(|_| noise()).collect();
    let gain = || Placed {
        kind: "purloom.gain",
        version: 1,
        stored: vec![("gain_db", 0.8)],
    };
    let peq = || Placed {
        kind: "purloom.peq",
        version: 1,
        stored: vec![("freq", 0.62), ("q", 0.5), ("gain_db", 0.9)],
    };
    let (a_left, a_right) = run_chain(&registry, &[gain(), peq()], 44_100, &left, &right);
    let (b_left, b_right) = run_chain(&registry, &[peq(), gain()], 44_100, &left, &right);
    let peak = a_left
        .iter()
        .chain(&a_right)
        .map(|sample| sample.abs())
        .fold(0.0f32, f32::max);
    assert!(peak > 0.5, "the chain is silent: {peak}");
    let difference = a_left
        .iter()
        .zip(&b_left)
        .chain(a_right.iter().zip(&b_right))
        .map(|(a, b)| (a - b).abs())
        .fold(0.0f32, f32::max);
    assert!(
        difference <= 4e-7 * peak,
        "{difference:e} against peak {peak}"
    );
}

#[test]
fn a_chain_built_from_stored_values_runs_through_every_registered_device() {
    let registry = registry_with_clip();
    let left = [0.5f32; 8];
    let right = [-0.25f32; 8];
    let devices = [
        Placed {
            kind: "purloom.gain",
            version: 1,
            stored: vec![("gain_db", 0.0), ("unused", 0.5)],
        },
        Placed {
            kind: "test.clip",
            version: 1,
            stored: vec![],
        },
    ];
    let (out_left, out_right) = run_chain(&registry, &devices, 48_000, &left, &right);
    assert!(out_left
        .iter()
        .chain(&out_right)
        .all(|sample| *sample == 0.0));
}
