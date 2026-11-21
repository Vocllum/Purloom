mod compile_common;
mod export_common;

use std::f64::consts::TAU;
use std::fs;
use std::sync::Arc;

use compile_common::{samples, Studio, BUDGET};
use purloom_audio_io::{AssetFailure, StretchFailure};
use purloom_core::{ClipId, Command, Tempo, TempoMap, Tick};
use purloom_engine::{
    compile_live, export_project, Diagnostic, DiagnosticKind, ModuleRegistry, Subject,
};

const RATE: u32 = 48_000;

fn set(studio: &mut Studio, id: ClipId, length: i64) {
    studio.run(Command::SetClipStretch {
        id,
        length: Some(Tick(length)),
    });
}

fn tone(frame: usize, hz: f64) -> f32 {
    (TAU * hz * frame as f64 / f64::from(RATE)).sin() as f32
}

fn strongest(samples: &[f32], channel: usize, rate: u32, center: i32) -> f64 {
    (center - 3..=center + 3)
        .map(|hz| {
            let omega = TAU * f64::from(hz) / f64::from(rate);
            let (real, imaginary) =
                samples
                    .chunks_exact(2)
                    .enumerate()
                    .fold((0.0, 0.0), |(r, i), (n, frame)| {
                        let (sin, cos) = (omega * n as f64).sin_cos();
                        (
                            r + cos * f64::from(frame[channel]),
                            i + sin * f64::from(frame[channel]),
                        )
                    });
            real.hypot(imaginary) * 4.0 / samples.len() as f64
        })
        .fold(0.0, f64::max)
}

fn peak(samples: &[f32], channel: usize, from: usize, to: usize) -> f32 {
    samples[2 * from..2 * to]
        .chunks_exact(2)
        .map(|frame| frame[channel].abs())
        .fold(0.0, f32::max)
}

#[test]
fn genuine_stereo_material_keeps_pitch_attacks_and_tail_through_both_ratios() {
    let mut studio = Studio::new();
    let track = studio.track();
    let offset = 1_840_usize;
    let source_frames = 28_800;
    let pulse = 15_000;
    let audio: Vec<_> = (0..offset + source_frames + 1_600)
        .flat_map(|frame| {
            let Some(n) = frame.checked_sub(offset).filter(|&n| n < source_frames) else {
                return [0.99, 0.99];
            };
            let left = if (pulse..pulse + 480).contains(&n)
                || (source_frames - 600..source_frames - 200).contains(&n)
            {
                0.82
            } else {
                0.25 * tone(n, 275.0)
            };
            [left, 0.14 * tone(n, 550.0)]
        })
        .collect();
    let asset = studio.float("stereo.wav", &audio, 2, RATE);
    let file = studio.dir.path().join("stereo.wav");
    let original = fs::read(&file).unwrap();
    let id = studio.clip(track, asset, 257, offset as i64, source_frames as i64);
    let start = 257 * 25;
    let mut store = studio.store(BUDGET);
    let registry = ModuleRegistry::builtin();
    for (ticks, ratio) in [(720, 0.625), (2_016, 1.75)] {
        set(&mut studio, id, ticks);
        let length = ticks as usize * 25;
        let title = format!("{ratio}×");
        let build = |store: &mut _| compile_live(&studio.project, store, &registry, RATE).unwrap();
        let live = build(&mut store);
        assert_eq!(live.diagnostics, [], "{title}");
        assert_eq!(live.content_end, (start + length) as i64);
        let settled = build(&mut store);
        assert!(Arc::ptr_eq(
            &live.plan.buses()[0].clips[0].pcm,
            &settled.plan.buses()[0].clips[0].pcm
        ));
        let heard = samples(live, RATE, 0, (start + length) as u64, 257);
        assert!(heard[..start * 2].iter().all(|&s| s == 0.0));
        let body = &heard[start * 2..];
        assert_eq!(
            (&body[..2], &body[body.len() - 2..]),
            (&[0.0, 0.0][..], &[0.0, 0.0][..])
        );
        let mid = &body[length / 5 * 2..length * 9 / 20 * 2];
        for (channel, pitch) in [(0, 275), (1, 550)] {
            let fundamental = strongest(mid, channel, RATE, pitch);
            let repitched = strongest(
                mid,
                channel,
                RATE,
                (f64::from(pitch) / ratio).round() as i32,
            );
            assert!(
                fundamental > 0.05 && fundamental > 4.0 * repitched,
                "{title} channel {channel}: {fundamental} vs {repitched}"
            );
        }
        let expected = (pulse as f64 * ratio).round() as usize;
        assert!(
            peak(body, 0, expected - 1_800, expected + 1_800) > 0.5,
            "{title} inner attack"
        );
        assert!(
            peak(body, 0, length - 720, length - 210) > 0.6,
            "{title} source tail"
        );
        assert!(
            peak(body, 1, 0, length) <= 0.141,
            "{title} channel separation"
        );
        let seek = start + length / 3;
        let part = samples(settled, RATE, seek as i64, 2_048, 73);
        assert_eq!(part, heard[seek * 2..(seek + 2_048) * 2]);

        let mut wav = Vec::new();
        let report = export_project(
            &studio.project,
            &mut store,
            &registry,
            RATE,
            &export_common::float_settings(),
            &mut wav,
        )
        .unwrap();
        assert_eq!(report.diagnostics, []);
        assert_eq!(report.frames, (start + length) as u64);
        assert_eq!(export_common::decode(&wav).1, heard);
    }
    assert_eq!(fs::read(file).unwrap(), original);
}

#[test]
fn internal_tempo_uses_the_musical_fraction_at_each_change_and_rate() {
    let mut studio = Studio::new();
    let track = studio.track();
    let tone: Vec<_> = (0..RATE as usize)
        .map(|n| {
            let amplitude = if n < RATE as usize / 2 { 0.09 } else { 0.44 };
            amplitude * tone(n, 440.0)
        })
        .collect();
    let asset = studio.float("tempo.wav", &tone, 1, RATE);
    let id = studio.clip(track, asset, 480, 0, i64::from(RATE));
    set(&mut studio, id, 1_920);
    let mut store = studio.store(BUDGET);
    studio.run(Command::SetTempoMap {
        tempo_map: TempoMap::new(
            Tempo::DEFAULT,
            &[(Tick(1_440), Tempo::from_bpm(80).unwrap())],
        )
        .unwrap(),
    });
    assert_eq!(studio.project.clip_end(id), Some(Tick(2_400)));
    for rate in [44_100, RATE] {
        let rate_frames = rate as usize;
        let compiled = compile_live(
            &studio.project,
            &mut store,
            &ModuleRegistry::builtin(),
            rate,
        )
        .unwrap();
        let start = rate_frames / 4;
        let length = rate_frames * 5 / 4;
        assert_eq!(compiled.diagnostics, []);
        assert_eq!(compiled.content_end, (start + length) as i64);
        let samples = samples(compiled, rate, start as i64, length as u64, 309);
        assert!(peak(&samples, 0, rate_frames * 3 / 8, rate_frames * 9 / 20) < 0.11);
        assert!(peak(&samples, 0, rate_frames * 11 / 20, rate_frames * 3 / 5) > 0.28);
        let latter = &samples[rate_frames * 6 / 5..rate_frames * 2];
        assert!(strongest(latter, 0, rate, 440) > 6.0 * strongest(latter, 0, rate, 293));
    }
}

#[test]
fn unsupported_metadata_is_reported_before_decode_and_missing_audio_stays_missing() {
    let mut studio = Studio::new();
    let track = studio.track();
    let specs = [
        (
            i64::from(RATE) * 61,
            1_920 * 61,
            StretchFailure::SourceTooLong,
        ),
        (
            i64::from(RATE) * 40,
            1_920 * 61,
            StretchFailure::TargetTooLong,
        ),
        (i64::from(RATE), 300, StretchFailure::Ratio),
        (300, 20, StretchFailure::TooShort),
    ];
    let mut expected = Vec::new();
    let mut skipped = Vec::new();
    for (n, (frames, length, why)) in specs.into_iter().enumerate() {
        let name = format!("refused-{n}.wav");
        let asset = studio.record(&name, format!("{n:064x}"), 1, RATE, frames);
        let clip = studio.clip(track, asset, 0, 0, frames);
        set(&mut studio, clip, length);
        expected.push(Diagnostic::new(
            Subject::Clip(clip),
            DiagnosticKind::Stretch(why),
        ));
        skipped.push(asset);
    }
    let missing = studio.record("missing.wav", "a".repeat(64), 1, RATE, i64::from(RATE));
    let clip = studio.clip(track, missing, 0, 0, i64::from(RATE));
    set(&mut studio, clip, 2_400);
    expected.push(Diagnostic::new(
        Subject::Asset(missing),
        DiagnosticKind::AssetUnavailable(AssetFailure::Missing),
    ));
    let mut store = studio.store(BUDGET);
    let compiled = compile_live(
        &studio.project,
        &mut store,
        &ModuleRegistry::builtin(),
        RATE,
    )
    .unwrap();
    assert_eq!(compiled.diagnostics, expected);
    assert_eq!(compiled.content_end, 0);
    for id in skipped {
        assert!(matches!(
            store.get(&studio.project.assets()[&id], RATE),
            Err(AssetFailure::NotLoaded)
        ));
    }
    assert_eq!(store.resident_bytes(), 0);
}
