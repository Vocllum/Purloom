mod compile_common;

use std::sync::Arc;

use compile_common::{samples, SplitMix, Studio, BUDGET};
use purloom_audio_io::OutputFormat;
use purloom_core::{Command, DeviceId, ModuleKind, ParamKey};
use purloom_devices::ModuleRegistry;
use purloom_engine::{
    compile, export_project, host_pair, prepare_assets, Compiled, DeviceFormat, Engine,
    EngineConfig, ExportSettings, HostControl, ManualClock, Pump, PumpConfig,
};

const CLIP_FRAMES: usize = 3_000;
const WINDOW: u64 = (CLIP_FRAMES + 3_000) as u64;

fn legacy_registry() -> ModuleRegistry {
    let builtin = ModuleRegistry::builtin();
    let mut registry = ModuleRegistry::new();
    for kind in ["purloom.gain", "purloom.peq"] {
        registry
            .register(builtin.get(kind, 1).unwrap().clone())
            .unwrap();
    }
    registry
}

fn compiled(studio: &Studio, registry: &ModuleRegistry, rate: u32) -> Compiled {
    let mut store = studio.store(BUDGET);
    prepare_assets(&studio.project, &mut store, rate).unwrap();
    compile(&studio.project, &store, registry, rate).unwrap()
}

fn studio(rate: u32, seed: u64) -> Studio {
    let mut random = SplitMix(seed);
    let mut studio = Studio::new();
    let noise: Vec<f32> = (0..CLIP_FRAMES * 2)
        .map(|_| (random.unit() as f32 - 0.5) * 0.9)
        .collect();
    let asset = studio.float("noise.wav", &noise, 2, rate);
    let (first, second, empty) = (studio.track(), studio.track(), studio.track());
    studio.clip(first, asset, 0, 0, CLIP_FRAMES as i64);
    studio.clip(second, asset, 24, 0, CLIP_FRAMES as i64);
    studio.clip(empty, asset, 48, 0, CLIP_FRAMES as i64);
    studio.mix(first, 0.8, -0.25, false, false);
    studio.mix(empty, 1.0, 0.5, false, false);
    let devices: [(_, _, &[(&str, f64)]); 4] = [
        (first, "purloom.gain", &[("gain_db", 0.6)]),
        (
            first,
            "purloom.peq",
            &[("freq", 0.55), ("q", 0.3), ("gain_db", 0.7)],
        ),
        (first, "purloom.gain", &[("gain_db", 0.35)]),
        (second, "purloom.peq", &[("freq", 0.2), ("gain_db", 0.2)]),
    ];
    for (track, kind, params) in devices {
        studio.device(track, kind, 1, true, params);
    }
    studio
}

fn assert_bits(heard: &[f32], expected: &[f32], context: &str) {
    assert_eq!(heard.len(), expected.len(), "{context}");
    let differs = |(a, b): (&f32, &f32)| a.to_bits() != b.to_bits();
    if let Some(at) = heard.iter().zip(expected).position(differs) {
        panic!(
            "{context}: sample {at} is {} against {}",
            heard[at], expected[at]
        );
    }
}

fn both(studio: &Studio, rate: u32) -> (Compiled, Compiled) {
    let graph = compiled(studio, &ModuleRegistry::builtin(), rate);
    let legacy = compiled(studio, &legacy_registry(), rate);
    assert_eq!(graph.diagnostics, legacy.diagnostics, "rate {rate}");
    assert_eq!(graph.tail_frames, legacy.tail_frames, "rate {rate}");
    assert!(legacy.plan.buses().iter().all(|bus| bus.graph.is_none()));
    (graph, legacy)
}

fn assert_same(studio: &Studio, rate: u32, block: usize) {
    let (graph, legacy) = both(studio, rate);
    let heard = samples(graph, rate, 0, WINDOW, block);
    let expected = samples(legacy, rate, 0, WINDOW, block);
    assert_bits(&heard, &expected, &format!("rate {rate} block {block}"));
}

fn exported(studio: &Studio, registry: &ModuleRegistry) -> Vec<u8> {
    let settings = ExportSettings {
        format: OutputFormat::Float32,
        ..ExportSettings::default()
    };
    let (mut bytes, store) = (Vec::new(), &mut studio.store(BUDGET));
    let project = &studio.project;
    export_project(project, store, registry, 48_000, &settings, &mut bytes).unwrap();
    bytes
}

#[test]
fn the_exported_file_is_the_same_through_the_graph_and_the_chain() {
    let studio = studio(48_000, 8);
    let graph = exported(&studio, &ModuleRegistry::builtin());
    assert!(graph.len() > 10_000 && graph == exported(&studio, &legacy_registry()));
}

#[test]
fn every_track_sounds_inside_the_compared_window() {
    for solo in 0..3 {
        let mut studio = studio(48_000, 1);
        let track = studio.project.tracks()[solo].id;
        studio.mix(track, 1.0, 0.0, false, true);
        let (graph, _) = both(&studio, 48_000);
        let heard = samples(graph, 48_000, 0, WINDOW, 64);
        assert!(heard.iter().any(|sample| *sample != 0.0), "track {solo}");
    }
}

#[test]
fn the_graph_and_the_chain_render_the_same_bits_at_every_rate_and_block_size() {
    for rate in [44_100, 48_000, 96_000] {
        let studio = studio(rate, u64::from(rate));
        let graph = both(&studio, rate).0;
        let on_graph: Vec<bool> = graph
            .plan
            .buses()
            .iter()
            .map(|b| b.graph.is_some())
            .collect();
        assert_eq!(on_graph, [true, true, false]);
        assert!(graph.plan.buses().iter().all(|bus| bus.chain.is_empty()));
        for block in [1, 7, 32, 64, 512] {
            assert_same(&studio, rate, block);
        }
    }
}

#[test]
fn mute_and_solo_leave_the_graph_and_the_chain_equal() {
    for (mute, solo) in [(true, false), (false, true)] {
        let mut studio = studio(48_000, 5);
        let first = studio.project.tracks()[0].id;
        studio.mix(first, 0.8, -0.25, mute, solo);
        assert_same(&studio, 48_000, 64);
    }
}

#[test]
fn the_processor_gives_the_same_bits_through_play_stop_seek_loop_and_ragged_blocks() {
    let studio = studio(48_000, 9);
    for seed in 1..=3 {
        let (graph, legacy) = both(&studio, 48_000);
        let scratch_frames = [1_024, 33, 7][seed as usize - 1];
        let config = EngineConfig {
            scratch_frames,
            ..EngineConfig::new(48_000)
        };
        let mut pair = [graph, legacy].map(|c| Engine::new(config, c.plan).unwrap());
        let mut random = SplitMix(seed);
        for step in 0..120 {
            let op = random.below(8);
            let (frames, from) = (random.between(1, 700) as usize, random.between(0, 5_000));
            let range = from..from + random.between(1, 2_000);
            let mut heard = Vec::new();
            for (engine, processor) in &mut pair {
                match op {
                    0 => engine.play().unwrap(),
                    1 => engine.stop().unwrap(),
                    2 => engine.seek(from).unwrap(),
                    3 => engine.set_loop(Some(range.clone())).unwrap(),
                    4 => engine.set_loop(None).unwrap(),
                    _ => {}
                }
                let mut out = vec![0.0; frames * 2];
                processor.process(&mut out);
                heard.push(out);
            }
            assert_bits(
                &heard[0],
                &heard[1],
                &format!("seed {seed} step {step} op {op}"),
            );
        }
    }
}

#[test]
fn after_a_seeded_stream_of_edits_undos_and_redos_the_graph_still_equals_the_chain() {
    let mut studio = studio(44_100, 3);
    let mut random = SplitMix(2024);
    for step in 0..60 {
        let tracks = studio.project.tracks().to_vec();
        let devices: Vec<DeviceId> = tracks
            .iter()
            .flat_map(|t| t.devices.iter().map(|d| d.id))
            .collect();
        let key = |random: &mut SplitMix| {
            ParamKey::new(random.pick(&["gain_db", "freq", "q", "zeta"])).unwrap()
        };
        match random.below(8) {
            0..=2 => {
                let track = &tracks[random.below(tracks.len() as u64) as usize];
                let kind = random.pick(&[
                    "purloom.gain",
                    "purloom.peq",
                    "purloom.gain",
                    "vendor.mystery",
                ]);
                let params =
                    ["gain_db", "freq", "q"].map(|k| (ParamKey::new(k).unwrap(), random.unit()));
                studio.try_run(Command::AddDevice {
                    track: track.id,
                    position: random.below(track.devices.len() as u64 + 1) as usize,
                    kind: ModuleKind::new(kind).unwrap(),
                    module_version: 1,
                    enabled: random.chance(7, 8),
                    params: params.into_iter().collect(),
                });
            }
            3 if !devices.is_empty() => {
                studio.try_run(Command::RemoveDevice {
                    id: random.pick(&devices),
                });
            }
            4 | 5 if !devices.is_empty() => {
                let (id, key, value) = (random.pick(&devices), key(&mut random), random.unit());
                studio.try_run(Command::SetDeviceParam { id, key, value });
            }
            6 => drop(studio.history.undo(&mut studio.project)),
            _ => drop(studio.history.redo(&mut studio.project)),
        }
        if step % 3 == 2 {
            assert_same(&studio, 44_100, 64);
        }
    }
}

fn host(compiled: Compiled) -> (HostControl, Pump) {
    let pump = PumpConfig::new(DeviceFormat::F32, 2);
    let clock = Arc::new(ManualClock::new(0));
    host_pair(EngineConfig::new(48_000), pump, compiled.plan, clock).unwrap()
}

#[test]
fn the_host_pump_gives_the_same_bits_through_the_graph_and_the_chain() {
    let (graph, legacy) = both(&studio(48_000, 6), 48_000);
    let mut hosts = [graph, legacy].map(host);
    let mut heard: [Vec<f32>; 2] = Default::default();
    let mut random = SplitMix(11);
    for step in 0..100 {
        let op = random.below(8);
        let (frames, from) = (random.between(1, 900) as usize, random.between(0, 5_000));
        let range = from..from + random.between(1, 2_000);
        for ((control, pump), log) in hosts.iter_mut().zip(&mut heard) {
            match op {
                0 => control.play().unwrap(),
                1 => control.stop().unwrap(),
                2 => control.seek(from).unwrap(),
                3 => control.set_loop(Some(range.clone())).unwrap(),
                4 => control.set_loop(None).unwrap(),
                _ => {}
            }
            let mut out = vec![0.0_f32; frames * 2];
            pump.render(out.as_mut_slice());
            log.extend(out);
        }
        assert_eq!(heard[0].len(), heard[1].len(), "step {step}");
    }
    assert!(heard[0].iter().any(|sample| *sample != 0.0));
    assert_bits(&heard[0], &heard[1], "host pump");
}
