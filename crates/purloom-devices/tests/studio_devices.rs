mod common;

use common::heap_events;
use purloom_devices::factory::TEMPLATES;
use purloom_devices::{partition_mismatch, Build, ModuleRegistry, ModuleRuntime, Rig};

const STUDIO_EFFECTS: [(&str, &[&str]); 4] = [
    (
        "purloom.reverb",
        &["pre_delay_ms", "size", "decay_s", "damp", "width", "mix"],
    ),
    (
        "purloom.delay",
        &[
            "sync",
            "division",
            "time_ms",
            "tempo_bpm",
            "feedback",
            "damp_hz",
            "ping_pong",
            "width",
            "mix",
        ],
    ),
    (
        "purloom.compressor",
        &[
            "threshold_db",
            "ratio",
            "knee_db",
            "attack_ms",
            "release_ms",
            "makeup_db",
            "mix",
        ],
    ),
    (
        "purloom.chorus",
        &[
            "mode", "rate_hz", "depth", "delay_ms", "feedback", "width", "mix",
        ],
    ),
];

const RATES: [u32; 4] = [44_100, 48_000, 96_000, 192_000];

fn noise(len: usize, seed: u64) -> [Vec<f32>; 2] {
    let mut s = seed;
    let mut next = || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        (s >> 40) as f32 / (1u64 << 24) as f32 * 1.4 - 0.7
    };
    [
        (0..len).map(|_| next()).collect(),
        (0..len).map(|_| next()).collect(),
    ]
}

fn param_pair(kind: &str) -> (&'static [f32], &'static [f32]) {
    match kind {
        "purloom.reverb" => (
            &[10.0, 0.5, 1.8, 0.35, 1.0, 0.4],
            &[25.0, 0.8, 3.0, 0.6, 0.7, 0.8],
        ),
        "purloom.delay" => (
            &[1.0, 7.0, 250.0, 120.0, 0.35, 8_000.0, 0.0, 1.0, 0.5],
            &[0.0, 4.0, 80.0, 140.0, 0.6, 3_000.0, 1.0, 0.5, 0.8],
        ),
        "purloom.compressor" => (
            &[-18.0, 4.0, 6.0, 10.0, 100.0, 0.0, 1.0],
            &[-24.0, 8.0, 12.0, 2.0, 50.0, 3.0, 0.75],
        ),
        "purloom.chorus" => (
            &[0.0, 0.6, 0.5, 8.0, 0.25, 1.0, 0.5],
            &[1.0, 2.5, 0.8, 4.0, -0.5, 0.6, 0.75],
        ),
        _ => unreachable!(),
    }
}

#[test]
fn studio_effects_are_registered_in_entries_defs_and_templates_with_locked_param_keys() {
    let reg = ModuleRegistry::builtin();
    for (kind, expected_keys) in STUDIO_EFFECTS {
        let entry = reg.get(kind, 1).expect("entry missing");
        let def = reg.module(kind, 1).expect("def missing");
        let desc = reg.descriptor(kind, 1).expect("descriptor missing");
        assert_eq!(entry.parameters, def.description.params);
        let keys: Vec<&str> = entry
            .parameters
            .definitions()
            .iter()
            .map(|d| d.id().as_str())
            .collect();
        assert_eq!(keys, expected_keys, "{kind}");
        assert_eq!(desc.latency_samples(), 0);

        let template = TEMPLATES
            .iter()
            .find(|t| t.kind == kind && t.version == 1)
            .expect("factory template missing");
        for definition in entry.parameters.definitions() {
            let needle = format!("\"{}\":", definition.id().as_str());
            assert!(
                template.json.contains(&needle),
                "{kind} template missing {needle}"
            );
            let default_norm = f64::from(definition.spec().default_normalized().value());
            let mut param = purloom_devices::Param::new(definition.spec());
            let _ = param.try_set_normalized(default_norm as f32);
            assert!(
                (param.value() - definition.spec().default_value()).abs() < 1e-5,
                "{kind} {}",
                definition.id()
            );
        }
    }
}

#[test]
fn delay_stereo_effect_responds_to_set_tempo_bpm() {
    let reg = ModuleRegistry::builtin();
    let entry = reg.get("purloom.delay", 1).unwrap();
    let values = entry
        .actual_values([
            ("sync", 1.0),
            ("division", 7.0 / 14.0),
            ("feedback", 0.5),
            ("mix", 1.0),
        ])
        .values;

    let mut fx = (entry.build)(&values, 48_000);
    fx.set_tempo_bpm(150.0);
    let expected_offset = (0.4 * 48_000.0_f64).round() as usize;
    let mut l = vec![0.0_f32; expected_offset + 64];
    let mut r = vec![0.0_f32; expected_offset + 64];
    l[0] = 1.0;
    r[0] = 1.0;
    fx.process(&mut l, &mut r);

    let peak_idx = l
        .iter()
        .enumerate()
        .max_by(|(_, a), (_, b)| a.abs().total_cmp(&b.abs()))
        .unwrap()
        .0;
    assert_eq!(peak_idx, expected_offset);
    assert!((l[expected_offset] - 1.0).abs() < 1e-5);
}

#[test]
fn studio_devices_null_below_120db_when_dry_or_unity() {
    let reg = ModuleRegistry::builtin();
    let input = noise(1024, 42);
    let check_null = |kind: &str, overrides: &[(&str, f64)]| {
        let entry = reg.get(kind, 1).unwrap();
        let values = entry.actual_values(overrides.iter().copied()).values;
        let mut fx = (entry.build)(&values, 48_000);
        let (mut l, mut r) = (input[0].clone(), input[1].clone());
        fx.process(&mut l, &mut r);
        let peak = l
            .iter()
            .zip(&input[0])
            .chain(r.iter().zip(&input[1]))
            .map(|(a, b)| (a - b).abs())
            .fold(0.0_f32, f32::max);
        assert!(peak < 1.0e-6, "{kind} null peak={peak}");
        assert_eq!(fx.tail_frames(), 0, "{kind} dry tail_frames should be 0");
    };

    check_null("purloom.reverb", &[("mix", 0.0)]);
    check_null("purloom.delay", &[("mix", 0.0)]);
    check_null("purloom.compressor", &[("mix", 0.0)]);
    check_null(
        "purloom.compressor",
        &[("ratio", 0.0), ("makeup_db", 12.0 / 36.0)],
    );
    check_null("purloom.chorus", &[("mix", 0.0)]);
}

#[test]
fn studio_devices_are_partition_invariant_and_reset_cleanly() {
    let reg = ModuleRegistry::builtin();
    let input = noise(1024, 7);

    for (kind, _) in STUDIO_EFFECTS {
        let def = reg.module(kind, 1).unwrap().clone();
        let (first, latest) = param_pair(kind);
        let setup = |rig: &mut Rig| {
            rig.feed_audio(0, 0, &input[0]);
            rig.feed_audio(0, 1, &input[1]);
            for (index, (a, b)) in first.iter().zip(latest).enumerate() {
                rig.set_param(index, &[*a, *b]);
            }
        };
        let mismatch = partition_mismatch(
            &def.description,
            48_000,
            def.build,
            &setup,
            1024,
            &[1, 2, 3],
        );
        assert_eq!(mismatch, None, "{kind} partition mismatch");

        for rate in RATES {
            let mut rig = Rig::new(&def.description, rate);
            rig.feed_audio(0, 0, &[f32::NAN, f32::INFINITY, 0.5, -0.5]);
            rig.feed_audio(0, 1, &[f32::NEG_INFINITY, 1e-40, -0.5, 0.5]);
            let mut used = rig.build(def.build);
            rig.run(used.as_mut(), 256);
            used.reset();

            let mut fresh_rig = Rig::new(&def.description, rate);
            fresh_rig.feed_audio(0, 0, &input[0][..256]);
            fresh_rig.feed_audio(0, 1, &input[1][..256]);
            let mut fresh = fresh_rig.build(def.build);
            fresh_rig.run(fresh.as_mut(), 256);

            let mut again_rig = Rig::new(&def.description, rate);
            again_rig.feed_audio(0, 0, &input[0][..256]);
            again_rig.feed_audio(0, 1, &input[1][..256]);
            again_rig.run(used.as_mut(), 256);

            for ch in 0..2 {
                let a: Vec<u32> = again_rig
                    .audio_out(1, ch)
                    .iter()
                    .map(|s| s.to_bits())
                    .collect();
                let b: Vec<u32> = fresh_rig
                    .audio_out(1, ch)
                    .iter()
                    .map(|s| s.to_bits())
                    .collect();
                assert_eq!(a, b, "{kind} {rate} ch={ch}");
            }
        }
    }
}

struct Meter(Box<dyn ModuleRuntime>, usize);

impl ModuleRuntime for Meter {
    fn process(&mut self, io: &mut purloom_devices::Io<'_>) {
        self.1 += heap_events(|| self.0.process(io));
    }

    fn reset(&mut self) {
        self.1 += heap_events(|| self.0.reset());
    }
}

#[test]
fn studio_devices_process_reset_and_adopt_never_allocate_on_heap() {
    assert!(heap_events(|| drop(std::hint::black_box(vec![1u8; 64]))) > 0);
    let reg = ModuleRegistry::builtin();
    let input = noise(512, 13);

    for (kind, _) in STUDIO_EFFECTS {
        let def = reg.module(kind, 1).unwrap().clone();
        let (first, latest) = param_pair(kind);
        let mut rig = Rig::new(&def.description, 48_000);
        rig.feed_audio(0, 0, &input[0]);
        rig.feed_audio(0, 1, &input[1]);
        for (i, (a, b)) in first.iter().zip(latest).enumerate() {
            rig.set_param(i, &[*a, *b]);
        }
        let module = rig.build(def.build);
        let mut meter = Meter(module, 0);
        rig.cuts(5).run(&mut meter, 512);
        meter.reset();
        assert_eq!(meter.1, 0, "{kind} allocated in process/reset");

        let mut prev = (def.build)(&Build {
            rate: 48_000,
            values: first,
            instance: 0,
            voice: 0,
            assets: &[],
        });
        let mut next = (def.build)(&Build {
            rate: 48_000,
            values: latest,
            instance: 1,
            voice: 0,
            assets: &[],
        });
        assert_eq!(
            heap_events(|| assert!(next.adopt(&mut *prev))),
            0,
            "{kind} allocated in adopt"
        );
        assert_eq!(
            heap_events(|| {
                std::hint::black_box(next.tail_frames());
            }),
            0,
            "{kind} allocated in tail_frames"
        );
    }
}
