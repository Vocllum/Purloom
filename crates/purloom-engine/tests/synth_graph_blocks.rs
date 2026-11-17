mod compile_common;
mod instrument_common;
mod synth_graph_common;

use std::sync::Arc;

use compile_common::{bits, SplitMix, BUDGET};
use instrument_common::{compiled, decode_float, registry, render_sizes, unit};
use purloom_audio_io::OutputFormat;
use purloom_engine::{
    export_project, host_pair, DeviceFormat, Engine, EngineConfig, ExportSettings, ManualClock,
    PumpConfig, Tail,
};
use synth_graph_common::*;

fn blocks_agree(rate: u32, seed: u64) {
    let synth = basic_synth_project();
    let reference = bits(&synth.render(rate, 512));
    assert!(reference.iter().any(|value| *value != 0));
    for block in [1, 7, 32, 64] {
        assert_eq!(
            bits(&synth.render(rate, block)),
            reference,
            "{rate} {block}"
        );
    }
    let frames = rate as usize * SECONDS;
    let (mut random, mut sizes, mut total) = (SplitMix(seed), Vec::new(), 0);
    while total < frames {
        let size = (random.between(1, 700) as usize).min(frames - total);
        sizes.push(size);
        total += size;
    }
    let cut = render_sizes(compiled(&synth.studio, rate).plan, rate, 0, &sizes);
    assert_eq!(bits(&cut), reference, "{rate} random partition");
}

#[test]
fn every_block_size_gives_the_same_bits_at_44100() {
    blocks_agree(44_100, 0x6d36_6201);
}

#[test]
fn every_block_size_gives_the_same_bits_at_48000() {
    blocks_agree(48_000, 0x6d36_6202);
}

#[test]
fn every_block_size_gives_the_same_bits_at_96000() {
    blocks_agree(96_000, 0x6d36_6203);
}

fn host_equals_export(rate: u32) {
    let mut synth = basic_synth_project();
    synth.studio.mix(synth.track, 0.45, 0.0, false, false);
    let built = compiled(&synth.studio, rate);
    let end = voices(rate).iter().map(|voice| voice.off).max().unwrap();
    assert_eq!(built.content_end, end);
    let tail: u64 = 20_000;
    let settings = ExportSettings {
        format: OutputFormat::Float32,
        tail: Tail::Frames(tail),
        ..ExportSettings::default()
    };
    let mut bytes = Vec::new();
    let mut store = synth.studio.store(BUDGET);
    let project = &synth.studio.project;
    let report = export_project(
        project,
        &mut store,
        &registry(),
        rate,
        &settings,
        &mut bytes,
    )
    .unwrap();
    assert_eq!(report.sanitized, 0);
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    let exported = decode_float(&bytes);
    assert_eq!(exported.len() as i64, (end + tail as i64) * 2);
    assert!(exported.iter().any(|value| *value != 0.0));

    let config = PumpConfig {
        declick: false,
        ..PumpConfig::new(DeviceFormat::F32, 2)
    };
    let clock = Arc::new(ManualClock::new(0));
    let (mut control, mut pump) =
        host_pair(EngineConfig::new(rate), config, built.plan, clock).unwrap();
    control.play().unwrap();
    let mut heard = Vec::new();
    while heard.len() < exported.len() {
        let mut callback = vec![0.0_f32; 480 * 2];
        pump.render(&mut callback);
        heard.extend_from_slice(&callback);
    }
    heard.truncate(exported.len());
    assert_eq!(bits(&heard), bits(&exported), "{rate}");
}

#[test]
fn the_host_pump_and_the_export_render_the_same_bits_at_44100() {
    host_equals_export(44_100);
}

#[test]
fn the_host_pump_and_the_export_render_the_same_bits_at_48000() {
    host_equals_export(48_000);
}

#[test]
fn the_host_pump_and_the_export_render_the_same_bits_at_96000() {
    host_equals_export(96_000);
}

fn after_playing(synth: &Synth, rate: u32, played: usize, from: i64, frames: usize) -> Vec<f32> {
    let (mut engine, mut processor) =
        Engine::new(EngineConfig::new(rate), compiled(&synth.studio, rate).plan).unwrap();
    engine.play().unwrap();
    processor.process(&mut vec![0.0; played * 2]);
    engine.seek(from).unwrap();
    let mut heard = vec![0.0; frames * 2];
    processor.process(&mut heard);
    heard
}

#[test]
fn seeking_after_playing_equals_a_fresh_plan_when_the_lfo_depth_is_zero() {
    let mut synth = basic_synth_project();
    synth.set(MATH, "scale", unit("purloom.math", "scale", 0.0));
    for rate in RATES {
        let frames = rate as usize * 3 / 2;
        for tick in [START + 1_200, START + 1_440] {
            let from = frame(tick, rate);
            let fresh = render_sizes(compiled(&synth.studio, rate).plan, rate, from, &[frames]);
            let again = after_playing(&synth, rate, rate as usize * SECONDS, from, frames);
            assert_eq!(bits(&again), bits(&fresh), "{rate} from tick {tick}");
            let on = (frame(START + 1_445, rate) - from) as usize;
            assert!(fresh[..on * 2].iter().all(|value| value.to_bits() == 0));
            assert!(fresh[(on + 50) * 2..].iter().any(|value| *value != 0.0));
        }
    }
}

#[test]
fn a_free_running_lfo_keeps_its_phase_across_a_seek() {
    let synth = basic_synth_project();
    let rate = 48_000;
    let (from, frames) = (frame(START + 1_200, rate), 72_000);
    let fresh = render_sizes(compiled(&synth.studio, rate).plan, rate, from, &[frames]);
    let again = after_playing(&synth, rate, rate as usize * 23 / 10, from, frames);
    assert_ne!(bits(&again), bits(&fresh));
}

#[test]
fn the_template_default_of_eight_voices_sounds_like_four_for_three_notes() {
    let (four, eight) = (basic_synth_project(), synth_with_voices(None));
    let stored_voices = stored(&eight.studio.project, eight.node(NOTE), "voices");
    assert_eq!(actual("purloom.note", "voices", stored_voices), 8.0);
    let rate = 48_000;
    assert_eq!(
        bits(&four.render(rate, 512)),
        bits(&eight.render(rate, 512))
    );
}
