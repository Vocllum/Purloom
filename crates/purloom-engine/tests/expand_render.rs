mod compile_common;

use compile_common::{samples, SplitMix, Studio, BUDGET};
use purloom_core::{Command, DeviceId, ParamKey};
use purloom_devices::ModuleRegistry;
use purloom_engine::{compile, plan_expand, prepare_assets};

const CLIP_FRAMES: usize = 3_000;
const WINDOW: u64 = (CLIP_FRAMES + 3_000) as u64;

fn studio(rate: u32, seed: u64) -> (Studio, Vec<DeviceId>) {
    let mut random = SplitMix(seed);
    let mut studio = Studio::new();
    let noise: Vec<f32> = (0..CLIP_FRAMES * 2)
        .map(|_| (random.unit() as f32 - 0.5) * 0.9)
        .collect();
    let asset = studio.float("noise.wav", &noise, 2, rate);
    let track = studio.track();
    studio.clip(track, asset, 0, 0, CLIP_FRAMES as i64);
    studio.mix(track, 0.8, -0.25, false, false);
    let devices = vec![
        studio.device(track, "purloom.gain", 1, true, &[("gain_db", 0.6)]),
        studio.device(
            track,
            "purloom.peq",
            1,
            true,
            &[("freq", 0.55), ("q", 0.3), ("gain_db", 0.7)],
        ),
        studio.device(track, "purloom.gain", 1, true, &[("gain_db", 0.35)]),
    ];
    (studio, devices)
}

fn heard(studio: &Studio, rate: u32, block: usize) -> Vec<f32> {
    let mut store = studio.store(BUDGET);
    prepare_assets(&studio.project, &mut store, rate).unwrap();
    let compiled = compile(&studio.project, &store, &ModuleRegistry::builtin(), rate).unwrap();
    assert!(compiled.diagnostics.is_empty());
    samples(compiled, rate, 0, WINDOW, block)
}

fn assert_bits(left: &[f32], right: &[f32], context: &str) {
    assert_eq!(left.len(), right.len(), "{context}");
    let differs = |(a, b): (&f32, &f32)| a.to_bits() != b.to_bits();
    if let Some(at) = left.iter().zip(right).position(differs) {
        panic!(
            "{context}: sample {at} is {} against {}",
            left[at], right[at]
        );
    }
    assert!(left.iter().any(|sample| *sample != 0.0), "{context}");
}

fn expand(studio: &mut Studio, id: DeviceId) {
    let command = plan_expand(&studio.project, id, &ModuleRegistry::builtin()).unwrap();
    studio.run(command);
}

#[test]
fn an_expanded_device_renders_the_same_bits_as_the_leaf_at_every_rate_and_block_size() {
    for rate in [44_100, 48_000, 96_000] {
        let (mut studio, devices) = studio(rate, u64::from(rate));
        let before: Vec<Vec<f32>> = [1, 7, 64, 512]
            .iter()
            .map(|&block| heard(&studio, rate, block))
            .collect();
        for &device in &devices {
            expand(&mut studio, device);
        }
        for track in studio.project.tracks() {
            assert!(track.devices.iter().all(|device| device.inner.is_some()));
        }
        for (&block, expected) in [1, 7, 64, 512].iter().zip(&before) {
            let context = format!("rate {rate} block {block}");
            assert_bits(&heard(&studio, rate, block), expected, &context);
        }
    }
}

#[test]
fn expanding_one_device_at_a_time_never_changes_the_bits() {
    let rate = 48_000;
    let (mut studio, devices) = studio(rate, 3);
    let expected = heard(&studio, rate, 64);
    for (step, &device) in devices.iter().enumerate() {
        expand(&mut studio, device);
        assert_bits(
            &heard(&studio, rate, 64),
            &expected,
            &format!("step {step}"),
        );
    }
}

#[test]
fn an_edit_through_an_exposed_key_sounds_like_the_same_edit_on_the_leaf() {
    let rate = 44_100;
    let edits: [(usize, &str, f64); 4] = [
        (0, "gain_db", 0.2),
        (1, "freq", 0.8),
        (1, "q", 0.65),
        (2, "gain_db", 0.9),
    ];
    let (mut plain, devices) = studio(rate, 5);
    let (mut folded, _) = studio(rate, 5);
    for &device in &devices {
        expand(&mut folded, device);
    }
    let mut previous = heard(&plain, rate, 32);
    for (index, key, value) in edits {
        let command = |id| Command::SetDeviceParam {
            id,
            key: ParamKey::new(key).unwrap(),
            value,
        };
        plain.run(command(devices[index]));
        folded.run(command(devices[index]));
        let context = format!("device {index} key {key}");
        let (heard_plain, heard_folded) = (heard(&plain, rate, 32), heard(&folded, rate, 32));
        assert_bits(&heard_folded, &heard_plain, &context);
        let differs = |(a, b): (&f32, &f32)| a.to_bits() != b.to_bits();
        assert!(
            previous.iter().zip(&heard_plain).any(differs),
            "{context} changed nothing"
        );
        previous = heard_plain;
    }
}

#[test]
fn undoing_an_expansion_gives_back_the_leaf_and_its_bits() {
    let rate = 96_000;
    let (mut studio, devices) = studio(rate, 8);
    let expected = heard(&studio, rate, 64);
    let start = studio.project.snapshot();
    for &device in &devices {
        expand(&mut studio, device);
    }
    for _ in &devices {
        studio.history.undo(&mut studio.project).unwrap();
    }
    assert!(studio.project.tracks() == start.tracks());
    assert_bits(&heard(&studio, rate, 64), &expected, "after undo");
}
