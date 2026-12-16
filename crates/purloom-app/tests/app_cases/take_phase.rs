use std::path::Path;

use purloom_audio_io::{
    encode_wav, import_wav_into, AssetStore, Dither, OutputFormat, DEFAULT_BUDGET_BYTES,
};
use purloom_core::{ClipMixProps, EdgeFades};
use purloom_engine::{
    audible_errors, compile_with_project_fades, prepare_assets, render_blocks, EngineConfig,
    ModuleRegistry,
};

use super::{
    fs, save_atomic, AssetId, BTreeMap, Command, Project, Services, Studio, TempDir, Tick, TrackId,
    SAMPLE_RATE,
};

fn takes(
    dir: &Path,
    lane: usize,
    props: ClipMixProps,
    auto: bool,
) -> (Studio, TrackId, Project, Project) {
    let mut s = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        dir.to_owned(),
        Services::headless(),
    );
    let track = TrackId(
        s.commit(Command::AddTrack {
            name: "Takes".into(),
        })
        .changes
        .created[0],
    );
    s.commit(Command::SetEdgeFades(EdgeFades {
        length_us: 0,
        ..EdgeFades::LEGACY
    }));
    let mut settings = s.comp_settings();
    settings.auto_xfade = auto;
    settings.crossfade_ms = 10.0;
    settings.curve = 0.0;
    s.set_comp_settings(settings);
    let raw: Vec<f32> = [1.0, -1.0]
        .into_iter()
        .flat_map(|sign| {
            (1..=7_200).flat_map(move |i| {
                [
                    sign * i as f32 / 16_384.0,
                    sign * (i - 3600) as f32 / 8192.0,
                ]
            })
        })
        .collect();
    let path = dir.join("passes.wav");
    fs::write(
        &path,
        encode_wav(&raw, 2, SAMPLE_RATE, OutputFormat::Float32, Dither::None).unwrap(),
    )
    .unwrap();
    let import = import_wav_into(dir, &path, s.project()).unwrap();
    let asset = AssetId(s.commit(import.add_asset()).changes.created[0]);
    let split = s
        .split_recording_into_take_lanes(track, asset, Tick(0), Tick(288), 576)
        .unwrap();
    assert_eq!(split.passes.len(), 2);
    assert_eq!(split.active_segments[0].lane_index, 1);
    if props != ClipMixProps::default() {
        assert!(
            s.set_clip_mix_props(split.passes[lane].clip_id, Some(props))
                .changed
        );
    }
    if lane == 1 {
        assert!(
            s.swipe_comp_range(track, 0, Tick(0), Tick(288))
                .unwrap()
                .changed
        );
    }
    let background = s.project().snapshot();
    assert!(
        s.swipe_comp_range(track, lane, Tick(0), Tick(288))
            .unwrap()
            .changed
    );
    let solo = s.project().snapshot();
    assert!(s.undo().changed);
    (s, track, background, solo)
}

fn hear(project: &Project, dir: &Path, rate: u32, at: i64, frames: u64) -> Vec<f32> {
    let mut store = AssetStore::new(dir.to_owned(), DEFAULT_BUDGET_BYTES);
    prepare_assets(project, &mut store, rate).unwrap();
    let built =
        compile_with_project_fades(project, &store, &ModuleRegistry::builtin(), rate).unwrap();
    assert!(audible_errors(project, &built.diagnostics).is_empty());
    let config = EngineConfig {
        voices: 1,
        ..EngineConfig::new(rate)
    };
    let mut pcm = Vec::new();
    render_blocks(config, built.plan, at, frames, 257, |block| {
        pcm.extend_from_slice(block);
        Ok::<(), std::convert::Infallible>(())
    })
    .unwrap();
    pcm
}

fn same(expected: &[f32], actual: &[f32], rate: u32) {
    assert_eq!(expected.len(), actual.len());
    if let Some(i) = expected
        .iter()
        .zip(actual)
        .position(|(a, b)| a.to_bits() != b.to_bits())
    {
        panic!(
            "rate {rate}, sample {i}: expected {}, got {}",
            expected[i], actual[i]
        );
    }
}

fn check_cut(lane: usize, props: ClipMixProps, lo: i64, hi: i64) {
    let temp = TempDir::new("take-clock");
    let dir = &temp.0;
    let (mut s, track, background, solo) = takes(dir, lane, props, false);
    assert!(
        s.swipe_comp_range(track, lane, Tick(lo), Tick(hi))
            .unwrap()
            .changed
    );
    let cut = s.project().snapshot();
    assert!(s.undo().changed);
    assert_eq!(s.project().take_lanes(), background.take_lanes());
    assert!(s.redo().changed);
    save_atomic(s.project(), dir.join("project.purloom")).unwrap();
    drop(s);
    let loaded = Studio::open_folder(dir, Services::headless()).unwrap();
    assert_eq!(loaded.project().take_lanes(), cut.take_lanes());
    for rate in [44_100, 48_000, 88_200, 96_000, 176_400, 192_000] {
        let view = cut.tempo_map().at_rate(rate).unwrap();
        let (a, b) = (view.frame_at(Tick(lo)), view.frame_at(Tick(hi)));
        let span = view.frame_at(Tick(288)) as u64;
        let mut expected = hear(&background, dir, rate, 0, span);
        let whole = hear(&solo, dir, rate, 0, span);
        let range = 2 * a as usize..2 * b as usize;
        expected[range.clone()].copy_from_slice(&whole[range]);
        for project in [&cut, loaded.project()] {
            same(&expected, &hear(project, dir, rate, 0, span), rate);
        }
        let seek = a + 37;
        let len = (b - seek) as u64;
        same(
            &hear(&solo, dir, rate, seek, len),
            &hear(&cut, dir, rate, seek, len),
            rate,
        );
    }
}

fn cycle(reverse: bool, pitch: f32) -> ClipMixProps {
    ClipMixProps {
        loop_enabled: true,
        loop_length_ticks: Some(Tick(96)),
        pitch_semitones: pitch,
        reverse,
        ..Default::default()
    }
}

#[test]
fn reverse_swipe_retains_the_original_right_edge() {
    check_cut(
        0,
        ClipMixProps {
            reverse: true,
            ..Default::default()
        },
        48,
        96,
    );
}

#[test]
fn short_reverse_cycle_swipe_preserves_the_longer_read_period() {
    check_cut(0, cycle(true, 0.0), 144, 192);
}

#[test]
fn octave_swipe_does_not_prematurely_exhaust_its_source() {
    check_cut(
        0,
        ClipMixProps {
            pitch_semitones: 12.0,
            ..Default::default()
        },
        48,
        96,
    );
}

#[test]
fn later_pass_pitch_retains_its_nonzero_asset_offset_and_fractional_phase() {
    check_cut(1, cycle(true, -3.0), 55, 216);
}

#[test]
fn default_loop_period_does_not_shrink_to_a_pitched_swipe() {
    check_cut(
        1,
        ClipMixProps {
            loop_length_ticks: None,
            ..cycle(false, 12.0)
        },
        0,
        120,
    );
}

#[test]
fn unprocessed_swipes_keep_their_original_channels() {
    check_cut(0, ClipMixProps::default(), 48, 96);
}

#[test]
fn crossfade_handles_keep_the_take_clock_and_use_the_slice_envelope() {
    let temp = TempDir::new("take-handles");
    let dir = &temp.0;
    let (mut s, track, background, solo) = takes(dir, 0, cycle(true, 12.0), true);
    assert!(
        s.swipe_comp_range(track, 0, Tick(144), Tick(192))
            .unwrap()
            .changed
    );
    let listen = |p: &Project| hear(p, dir, SAMPLE_RATE, 0, 7200);
    let (bed, take, mix) = (listen(&background), listen(&solo), listen(s.project()));
    for (i, &sample) in mix.iter().enumerate() {
        let frame = i / 2;
        let (bed_gain, take_gain) = match frame {
            3360..3840 => ((3839 - frame) as f32 / 480.0, (frame - 3360) as f32 / 480.0),
            3840..4560 => (0.0, 1.0),
            4560..5040 => ((frame - 4560) as f32 / 480.0, (5039 - frame) as f32 / 480.0),
            _ => (1.0, 0.0),
        };
        let expected = bed[i] * bed_gain + take[i] * take_gain;
        assert!(
            (sample - expected).abs() < 1e-6,
            "sample {i}: {sample} != {expected}"
        );
    }
}

#[path = "take_print.rs"]
mod print;

#[path = "take_flatten.rs"]
mod flatten;
