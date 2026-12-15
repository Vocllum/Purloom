mod compile_common;
mod export_common;

use std::fs;

use compile_common::{build, constant_stereo, Studio, BUDGET};
use export_common::{
    bits, decode, export_into, export_ok, export_with, float_settings, frame_bytes, header_len,
    noise, registry, u32_at, Capped, RATE,
};
use purloom_audio_io::{encode_wav, AssetFailure, Dither, OutputFormat, Pcm};
use purloom_core::{AssetId, ClipId, Command, DeviceId, Tempo, TempoMap, Tick, TrackId, MAX_TIME};
use purloom_engine::{
    audible_errors, export_project, CompileError, Diagnostic, DiagnosticKind, ExportError,
    ExportRange, ExportRate, ExportSettings, Severity, Subject, Tail, EXPORT_RATES,
};

fn one_clip(frames: usize) -> (Studio, AssetId, TrackId) {
    let mut studio = Studio::new();
    let asset = studio.float("a.wav", &noise(frames * 2, 1), 2, RATE);
    let track = studio.track();
    studio.clip(track, asset, 0, 0, frames as i64);
    (studio, asset, track)
}

fn ticks(start: i64, end: i64) -> ExportSettings {
    ExportSettings {
        range: ExportRange::Ticks(Tick(start)..Tick(end)),
        ..float_settings()
    }
}

fn frames_of(studio: &Studio) -> u64 {
    export_ok(studio, RATE, &float_settings()).1.frames
}

#[test]
fn the_default_settings_follow_the_brief() {
    assert_eq!(
        ExportSettings::default(),
        ExportSettings {
            rate: ExportRate::Current,
            format: OutputFormat::Pcm24,
            dither: None,
            range: ExportRange::Arrangement,
            tail: Tail::Auto,
        }
    );
}

#[test]
fn current_keeps_the_engine_rate_and_an_explicit_rate_gets_its_own_store_entry() {
    let (studio, asset, _) = one_clip(4_800);
    let record = studio.project.assets().get(&asset).unwrap();

    let mut store = studio.store(BUDGET);
    let (bytes, report) =
        export_with(&studio.project, &mut store, 44_100, &float_settings()).unwrap();
    assert_eq!((report.rate, report.frames), (44_100, 4_410));
    assert_eq!(u32_at(&bytes, 24), 44_100);
    assert!(store.get(record, 44_100).is_ok());
    assert!(matches!(
        store.get(record, 48_000),
        Err(AssetFailure::NotLoaded)
    ));

    let mut store = studio.store(BUDGET);
    let explicit = ExportSettings {
        rate: ExportRate::Hz(96_000),
        ..float_settings()
    };
    let (bytes, report) = export_with(&studio.project, &mut store, 44_100, &explicit).unwrap();
    assert_eq!((report.rate, report.frames), (96_000, 9_600));
    assert_eq!(u32_at(&bytes, 24), 96_000);
    assert_eq!(store.get(record, 96_000).unwrap().frames, 9_600);
    assert!(matches!(
        store.get(record, 44_100),
        Err(AssetFailure::NotLoaded)
    ));
}

#[test]
fn every_listed_export_rate_is_accepted_and_lands_in_the_header() {
    assert_eq!(
        EXPORT_RATES,
        [44_100, 48_000, 88_200, 96_000, 176_400, 192_000]
    );
    let (studio, ..) = one_clip(480);
    for hz in EXPORT_RATES {
        let settings = ExportSettings {
            rate: ExportRate::Hz(hz),
            ..float_settings()
        };
        let (bytes, report) = export_ok(&studio, RATE, &settings);
        assert_eq!(report.rate, hz);
        assert_eq!(u32_at(&bytes, 24), hz);
        assert_eq!(report.frames, u64::from(hz) / 100, "{hz} Hz");
    }
}

#[test]
fn other_explicit_rates_are_refused_before_anything_is_loaded_or_written() {
    let (studio, ..) = one_clip(480);
    for hz in [
        0,
        1,
        8_000,
        22_050,
        32_000,
        44_099,
        44_101,
        47_999,
        48_001,
        96_001,
        192_001,
        384_000,
        u32::MAX,
    ] {
        let mut store = studio.store(BUDGET);
        let mut out = Vec::new();
        let settings = ExportSettings {
            rate: ExportRate::Hz(hz),
            ..float_settings()
        };
        let result = export_into(&studio.project, &mut store, RATE, &settings, &mut out);
        assert!(
            matches!(result, Err(ExportError::Rate(rate)) if rate == hz),
            "{hz} Hz"
        );
        assert!(out.is_empty(), "{hz} Hz");
        assert_eq!(store.resident_bytes(), 0, "{hz} Hz");
    }
}

#[test]
fn the_current_rate_must_be_one_the_wav_writer_can_store() {
    let (studio, ..) = one_clip(480);
    for rate in [8_000, 22_050, 32_000, 192_000] {
        let (bytes, report) = export_ok(&studio, rate, &float_settings());
        assert_eq!(report.rate, rate);
        assert_eq!(u32_at(&bytes, 24), rate);
    }
    for rate in [0, 7_999, 192_001, 384_000, u32::MAX] {
        let mut store = studio.store(BUDGET);
        let mut out = Vec::new();
        let result = export_into(
            &studio.project,
            &mut store,
            rate,
            &float_settings(),
            &mut out,
        );
        assert!(
            matches!(result, Err(ExportError::Rate(reported)) if reported == rate),
            "{rate} Hz"
        );
        assert!(out.is_empty(), "{rate} Hz");
        assert_eq!(store.resident_bytes(), 0, "{rate} Hz");
    }
}

#[test]
fn the_arrangement_ends_at_the_last_audible_clip_plus_the_tail() {
    let mut studio = Studio::new();
    let a = studio.float("a.wav", &noise(2 * 2_400, 1), 2, RATE);
    let b = studio.float("b.wav", &noise(1_200, 2), 1, RATE);
    let t1 = studio.track();
    let t2 = studio.track();
    studio.clip(t1, a, 0, 0, 2_400);
    studio.clip(t2, b, 100, 0, 1_200);
    for (tail, frames) in [
        (Tail::Auto, 3_700),
        (Tail::Frames(0), 3_700),
        (Tail::Frames(77), 3_777),
    ] {
        let settings = ExportSettings {
            tail,
            ..float_settings()
        };
        let (bytes, report) = export_ok(&studio, RATE, &settings);
        let (spec, samples) = decode(&bytes);
        assert_eq!(report.frames, frames, "{tail:?}");
        assert_eq!(spec.frames, frames, "{tail:?}");
        assert_eq!(samples.len() as u64, 2 * frames, "{tail:?}");
        assert_eq!(u32_at(&bytes, 4) as usize, bytes.len() - 8, "{tail:?}");
        assert!(
            samples[3_700 * 2..]
                .iter()
                .all(|sample| sample.to_bits() == 0),
            "{tail:?}"
        );
    }
}

#[test]
fn the_auto_tail_lets_the_chain_ring_and_an_explicit_tail_replaces_it() {
    let mut studio = Studio::new();
    let asset = studio.float("a.wav", &noise(2 * 2_000, 3), 2, RATE);
    let track = studio.track();
    studio.clip(track, asset, 0, 0, 2_000);
    studio.device(track, "purloom.peq", 1, true, &[("gain_db", 0.75)]);
    let tail = build(&studio.project, &mut studio.store(BUDGET), RATE).tail_frames;
    assert!(tail > 0);

    let (bytes, report) = export_ok(&studio, RATE, &float_settings());
    assert_eq!(report.frames, 2_000 + tail);
    let (_, samples) = decode(&bytes);
    assert!(samples[2_000 * 2..].iter().any(|&sample| sample != 0.0));

    let none = ExportSettings {
        tail: Tail::Frames(0),
        ..float_settings()
    };
    let (explicit, report) = export_ok(&studio, RATE, &none);
    assert_eq!(report.frames, 2_000);
    assert_eq!(bits(&decode(&explicit).1), bits(&samples[..2_000 * 2]));
}

#[test]
fn muted_and_unsoloed_tracks_do_not_lengthen_the_arrangement() {
    let mut studio = Studio::new();
    let short = studio.float("s.wav", &noise(2 * 1_000, 4), 2, RATE);
    let long = studio.float("l.wav", &noise(2 * 5_000, 5), 2, RATE);
    let t1 = studio.track();
    let t2 = studio.track();
    studio.clip(t1, short, 0, 0, 1_000);
    studio.clip(t2, long, 0, 0, 5_000);
    assert_eq!(frames_of(&studio), 5_000);
    studio.mix(t2, 1.0, 0.0, true, false);
    assert_eq!(frames_of(&studio), 1_000);
    studio.mix(t2, 1.0, 0.0, false, false);
    studio.mix(t1, 1.0, 0.0, false, true);
    assert_eq!(frames_of(&studio), 1_000);
    studio.mix(t1, 1.0, 0.0, false, false);
    studio.mix(t2, 1.0, 0.0, false, true);
    assert_eq!(frames_of(&studio), 5_000);
}

fn assert_nothing_to_export(studio: &Studio, label: &str) {
    for tail in [Tail::Auto, Tail::Frames(0), Tail::Frames(100)] {
        let settings = ExportSettings {
            tail,
            ..float_settings()
        };
        let mut store = studio.store(BUDGET);
        let mut out = Vec::new();
        let result = export_into(&studio.project, &mut store, RATE, &settings, &mut out);
        assert!(
            matches!(result, Err(ExportError::NothingToExport)),
            "{label} {tail:?}"
        );
        assert!(out.is_empty(), "{label} {tail:?}");
    }
}

#[test]
fn an_arrangement_without_audible_content_is_nothing_to_export_whatever_the_tail() {
    assert_nothing_to_export(&Studio::new(), "empty project");

    let (mut muted, _, track) = one_clip(1_000);
    muted.mix(track, 1.0, 0.0, true, false);
    assert_nothing_to_export(&muted, "muted clip");

    let mut ringing = Studio::new();
    let track = ringing.track();
    ringing.device(track, "purloom.peq", 1, true, &[("gain_db", 0.75)]);
    let tail = build(&ringing.project, &mut ringing.store(BUDGET), RATE).tail_frames;
    assert!(tail > 0);
    assert_nothing_to_export(&ringing, "device without clips");

    let mut lost = Studio::new();
    let asset = lost.float("gone.wav", &noise(2 * 500, 6), 2, RATE);
    let track = lost.track();
    lost.clip(track, asset, 0, 0, 500);
    fs::remove_file(lost.dir.path().join("gone.wav")).unwrap();
    assert_nothing_to_export(&lost, "clip without its file");
}

#[test]
fn a_tick_range_is_the_frames_between_its_ticks_and_has_no_tail() {
    let (studio, ..) = one_clip(48_000);
    for tail in [Tail::Auto, Tail::Frames(0), Tail::Frames(999)] {
        let settings = ExportSettings {
            tail,
            ..ticks(960, 1_440)
        };
        let (bytes, report) = export_ok(&studio, RATE, &settings);
        assert_eq!(report.frames, 12_000, "{tail:?}");
        assert_eq!(decode(&bytes).0.frames, 12_000, "{tail:?}");
    }
    let (bytes, report) = export_ok(&studio, RATE, &ticks(0, 3_840));
    assert_eq!(report.frames, 96_000);
    let (_, samples) = decode(&bytes);
    assert!(samples[48_000 * 2..]
        .iter()
        .all(|sample| sample.to_bits() == 0));
}

#[test]
fn a_tick_range_never_gets_the_device_tail() {
    let mut studio = Studio::new();
    let asset = studio.float("a.wav", &noise(2 * 4_000, 51), 2, RATE);
    let track = studio.track();
    studio.clip(track, asset, 0, 0, 4_000);
    studio.device(track, "purloom.peq", 1, true, &[("gain_db", 0.75)]);
    assert!(build(&studio.project, &mut studio.store(BUDGET), RATE).tail_frames > 0);
    for tail in [Tail::Auto, Tail::Frames(500)] {
        let settings = ExportSettings {
            tail,
            ..ticks(0, 40)
        };
        let (bytes, report) = export_ok(&studio, RATE, &settings);
        assert_eq!(report.frames, 1_000, "{tail:?}");
        assert_eq!(decode(&bytes).0.frames, 1_000, "{tail:?}");
    }
}

#[test]
fn a_tick_range_is_the_slice_of_the_full_export_for_every_format_even_with_dither() {
    let (studio, ..) = one_clip(48_000);
    let cases = [
        (OutputFormat::Pcm16, None),
        (OutputFormat::Pcm16, Some(Dither::None)),
        (OutputFormat::Pcm24, None),
        (OutputFormat::Pcm24, Some(Dither::Tpdf)),
        (OutputFormat::Float32, None),
    ];
    for (format, dither) in cases {
        let full_settings = ExportSettings {
            format,
            dither,
            tail: Tail::Frames(0),
            ..ExportSettings::default()
        };
        let part_settings = ExportSettings {
            range: ExportRange::Ticks(Tick(960)..Tick(1_440)),
            ..full_settings.clone()
        };
        let (full, _) = export_ok(&studio, RATE, &full_settings);
        let (part, report) = export_ok(&studio, RATE, &part_settings);
        let (header, width) = (header_len(format), frame_bytes(format));
        assert_eq!(report.frames, 12_000);
        assert!(
            part[header..] == full[header + 24_000 * width..header + 36_000 * width],
            "{format:?} {dither:?}"
        );
    }
}

#[test]
fn a_tick_range_follows_the_tempo_map_and_the_export_rate() {
    let mut studio = Studio::new();
    let asset = studio.float("a.wav", &noise(80_000, 6), 1, RATE);
    let track = studio.track();
    studio.clip(track, asset, 0, 0, 80_000);
    let slow_down = TempoMap::new(
        Tempo::from_bpm(120).unwrap(),
        &[(Tick(960), Tempo::from_bpm(60).unwrap())],
    )
    .unwrap();
    studio.run(Command::SetTempoMap {
        tempo_map: slow_down,
    });
    let full_settings = ExportSettings {
        tail: Tail::Frames(0),
        ..float_settings()
    };
    let (_, full) = decode(&export_ok(&studio, RATE, &full_settings).0);
    let (bytes, report) = export_ok(&studio, RATE, &ticks(480, 1_920));
    assert_eq!(report.frames, 60_000);
    assert_eq!(bits(&decode(&bytes).1), bits(&full[12_000 * 2..72_000 * 2]));

    let (flat, ..) = one_clip(500);
    let at_44_100 = ExportSettings {
        rate: ExportRate::Hz(44_100),
        ..ticks(0, 960)
    };
    assert_eq!(export_ok(&flat, RATE, &at_44_100).1.frames, 22_050);
}

#[test]
fn empty_reversed_and_oversized_tick_ranges_are_refused_without_writing() {
    let (studio, ..) = one_clip(1_000);
    for (start, end) in [
        (0, 0),
        (100, 100),
        (200, 100),
        (-500, -100),
        (-100, 0),
        (i64::MIN, i64::MIN),
        (i64::MAX, i64::MAX),
    ] {
        let mut store = studio.store(BUDGET);
        let mut out = Vec::new();
        let result = export_into(
            &studio.project,
            &mut store,
            RATE,
            &ticks(start, end),
            &mut out,
        );
        assert!(
            matches!(result, Err(ExportError::NothingToExport)),
            "{start}..{end}"
        );
        assert!(out.is_empty(), "{start}..{end}");
    }
    for (start, end) in [
        (0, MAX_TIME),
        (0, i64::MAX),
        (MAX_TIME - 1, MAX_TIME),
        (MAX_TIME / 2, MAX_TIME),
    ] {
        let mut store = studio.store(BUDGET);
        let mut out = Vec::new();
        let result = export_into(
            &studio.project,
            &mut store,
            RATE,
            &ticks(start, end),
            &mut out,
        );
        assert!(
            matches!(result, Err(ExportError::TooLarge)),
            "{start}..{end}"
        );
        assert!(out.is_empty(), "{start}..{end}");
    }
}

#[test]
fn a_tick_range_starting_before_the_timeline_starts_at_frame_zero() {
    let (studio, ..) = one_clip(48_000);
    let (clamped, report) = export_ok(&studio, RATE, &ticks(-960, 480));
    assert_eq!(report.frames, 12_000);
    let (exact, _) = export_ok(&studio, RATE, &ticks(0, 480));
    assert!(clamped == exact);
}

#[test]
fn a_tick_range_over_a_project_without_clips_is_silence_of_that_length() {
    let studio = Studio::new();
    let (bytes, report) = export_ok(&studio, RATE, &ticks(0, 960));
    assert_eq!(report.frames, 24_000);
    assert_eq!(bytes.len(), 58 + 24_000 * 8);
    assert!(bytes[58..].iter().all(|&byte| byte == 0));
}

#[test]
fn exports_beyond_the_riff_limit_are_refused_before_a_byte_is_written_or_rendered() {
    let (studio, ..) = one_clip(1_000);
    let largest = [
        (OutputFormat::Pcm16, 1_073_741_814_u64),
        (OutputFormat::Pcm24, 715_827_876),
        (OutputFormat::Float32, 536_870_905),
    ];
    for (format, frames) in largest {
        for tail in [frames + 1 - 1_000, u64::MAX] {
            let settings = ExportSettings {
                format,
                tail: Tail::Frames(tail),
                ..ExportSettings::default()
            };
            let mut sink = Capped::new(0);
            let result = export_project(
                &studio.project,
                &mut studio.store(BUDGET),
                &registry(),
                RATE,
                &settings,
                &mut sink,
            );
            assert!(
                matches!(result, Err(ExportError::TooLarge)),
                "{format:?} tail {tail}"
            );
        }
    }
}

#[test]
fn format_and_dither_choices_reach_the_writer() {
    let (studio, ..) = one_clip(4_800);
    let (reference, _) = export_ok(&studio, RATE, &float_settings());
    let (_, samples) = decode(&reference);
    for format in [
        OutputFormat::Pcm16,
        OutputFormat::Pcm24,
        OutputFormat::Float32,
    ] {
        for dither in [None, Some(Dither::None), Some(Dither::Tpdf)] {
            let settings = ExportSettings {
                format,
                dither,
                ..ExportSettings::default()
            };
            let (bytes, _) = export_ok(&studio, RATE, &settings);
            let resolved = dither.unwrap_or(if format == OutputFormat::Pcm16 {
                Dither::Tpdf
            } else {
                Dither::None
            });
            let expected = encode_wav(&samples, 2, RATE, format, resolved).unwrap();
            assert!(bytes == expected, "{format:?} {dither:?}");
        }
    }
    let with = |format, dither| {
        let settings = ExportSettings {
            format,
            dither,
            ..ExportSettings::default()
        };
        export_ok(&studio, RATE, &settings).0
    };
    assert!(with(OutputFormat::Pcm16, None) == with(OutputFormat::Pcm16, Some(Dither::Tpdf)));
    assert!(with(OutputFormat::Pcm16, None) != with(OutputFormat::Pcm16, Some(Dither::None)));
    assert!(with(OutputFormat::Pcm24, None) == with(OutputFormat::Pcm24, Some(Dither::None)));
    assert!(with(OutputFormat::Pcm24, None) != with(OutputFormat::Pcm24, Some(Dither::Tpdf)));
}

#[test]
fn peak_and_clipped_describe_the_rendered_mix() {
    let mut studio = Studio::new();
    let loud = studio.float("loud.wav", &constant_stereo(0.75, 0.75, 1_000), 2, RATE);
    let t1 = studio.track();
    let t2 = studio.track();
    studio.clip(t1, loud, 0, 0, 1_000);
    studio.clip(t2, loud, 0, 0, 1_000);
    for format in [
        OutputFormat::Float32,
        OutputFormat::Pcm16,
        OutputFormat::Pcm24,
    ] {
        let settings = ExportSettings {
            format,
            ..ExportSettings::default()
        };
        let (_, report) = export_ok(&studio, RATE, &settings);
        assert_eq!(
            (report.frames, report.peak, report.clipped, report.sanitized),
            (1_000, 1.5, 2_000, 0),
            "{format:?}"
        );
    }
    studio.mix(t1, 0.5, 0.0, false, false);
    studio.mix(t2, 0.5, 0.0, false, false);
    let (_, report) = export_ok(&studio, RATE, &float_settings());
    assert_eq!(
        (report.frames, report.peak, report.clipped, report.sanitized),
        (1_000, 0.75, 0, 0)
    );
}

#[test]
fn non_finite_samples_in_the_mix_are_silenced_and_counted_once_each() {
    let mut studio = Studio::new();
    let hash = "ab".repeat(32);
    let asset = studio.record("synthetic.wav", hash.clone(), 2, RATE, 8);
    let track = studio.track();
    studio.clip(track, asset, 0, 0, 8);
    let mut samples = vec![0.25_f32; 16];
    samples[0] = f32::NAN;
    samples[5] = f32::INFINITY;
    samples[10] = f32::NEG_INFINITY;
    let mut store = studio.store(BUDGET);
    drop(store.insert_synthetic(
        &hash,
        RATE,
        Pcm::new(2, samples.into_boxed_slice()).unwrap(),
    ));
    let (bytes, report) =
        export_with(&studio.project, &mut store, RATE, &float_settings()).unwrap();
    assert_eq!((report.frames, report.sanitized, report.peak), (8, 3, 0.25));
    let (_, decoded) = decode(&bytes);
    let mut expected = vec![0.25_f32; 16];
    for index in [0, 5, 10] {
        expected[index] = 0.0;
    }
    assert_eq!(bits(&decoded), bits(&expected));
}

#[test]
fn unavailable_assets_do_not_stop_the_export_and_are_listed_in_the_report() {
    let mut studio = Studio::new();
    let good = studio.float("good.wav", &noise(2 * 2_000, 7), 2, RATE);
    let gone = studio.float("gone.wav", &noise(2 * 2_000, 8), 2, RATE);
    let t1 = studio.track();
    let t2 = studio.track();
    studio.clip(t1, good, 0, 0, 2_000);
    let lost = studio.clip(t2, gone, 0, 0, 2_000);
    fs::remove_file(studio.dir.path().join("gone.wav")).unwrap();
    let (bytes, report) = export_ok(&studio, RATE, &float_settings());
    assert_eq!(
        report.diagnostics,
        [Diagnostic {
            severity: Severity::Error,
            subject: Subject::Asset(gone),
            kind: DiagnosticKind::AssetUnavailable(AssetFailure::Missing),
        }]
    );
    studio.run(Command::RemoveClip { id: lost });
    let (without, clean) = export_ok(&studio, RATE, &float_settings());
    assert!(clean.diagnostics.is_empty());
    assert!(bytes == without);
}

#[test]
fn clip_mute_reclassifies_missing_media_per_instance_and_preserves_the_live_neighbor() {
    let mut studio = Studio::new();
    let good = studio.float("good.wav", &noise(2 * 1_000, 9), 2, RATE);
    let gone = studio.float("gone.wav", &noise(2 * 1_000, 10), 2, RATE);
    let track = studio.track();
    studio.clip(track, good, 0, 0, 1_000);
    let (baseline, _) = export_ok(&studio, RATE, &float_settings());
    let lost = studio.clip(track, gone, 0, 0, 1_000);
    fs::remove_file(studio.dir.path().join("gone.wav")).unwrap();
    let mut stale = export_ok(&studio, RATE, &float_settings()).1.diagnostics;
    assert_eq!(stale.len(), 1);
    assert_eq!(stale[0].subject, Subject::Asset(gone));
    stale.push(Diagnostic {
        severity: Severity::Error,
        subject: Subject::Clip(lost),
        kind: DiagnosticKind::ClipOutOfRange,
    });
    assert_eq!(audible_errors(&studio.project, &stale).len(), 2);
    studio.run(Command::SetClipMixProps {
        clip: lost,
        props: Some(purloom_core::ClipMixProps {
            muted: true,
            ..Default::default()
        }),
    });
    assert!(audible_errors(&studio.project, &stale).is_empty());
    let (muted, report) = export_ok(&studio, RATE, &float_settings());
    assert!(report.diagnostics.is_empty());
    assert!(baseline == muted);
    studio.clip(track, gone, 0, 0, 1_000);
    let heard = audible_errors(&studio.project, &stale);
    assert_eq!(heard, [&stale[0]]);
    let (_, again) = export_ok(&studio, RATE, &float_settings());
    assert_eq!(audible_errors(&studio.project, &again.diagnostics).len(), 1);
}

#[test]
fn a_missing_asset_counts_only_when_an_audible_track_uses_it() {
    let mut studio = Studio::new();
    let good = studio.float("good.wav", &noise(2 * 1_000, 9), 2, RATE);
    let gone = studio.float("gone.wav", &noise(2 * 1_000, 10), 2, RATE);
    let t1 = studio.track();
    let t2 = studio.track();
    studio.clip(t1, good, 0, 0, 1_000);
    studio.clip(t2, gone, 0, 0, 1_000);
    fs::remove_file(studio.dir.path().join("gone.wav")).unwrap();

    studio.mix(t2, 1.0, 0.0, true, false);
    let report = export_ok(&studio, RATE, &float_settings()).1;
    assert_eq!(report.diagnostics.len(), 1);
    assert!(audible_errors(&studio.project, &report.diagnostics).is_empty());

    studio.mix(t2, 1.0, 0.0, false, false);
    let report = export_ok(&studio, RATE, &float_settings()).1;
    assert_eq!(
        audible_errors(&studio.project, &report.diagnostics).len(),
        1
    );

    studio.mix(t2, 1.0, 0.0, true, false);
    studio.clip(t1, gone, 500, 0, 500);
    let report = export_ok(&studio, RATE, &float_settings()).1;
    let heard = audible_errors(&studio.project, &report.diagnostics);
    assert_eq!(heard.len(), 1);
    assert_eq!(heard[0].subject, Subject::Asset(gone));
}

struct World {
    studio: Studio,
    t1: TrackId,
    t2: TrackId,
    table: Vec<(Diagnostic, [bool; 5])>,
}

fn world() -> World {
    let mut studio = Studio::new();
    let x = studio.float("x.wav", &noise(400, 1), 2, RATE);
    let y = studio.float("y.wav", &noise(400, 2), 2, RATE);
    let z = studio.float("z.wav", &noise(400, 3), 2, RATE);
    let t1 = studio.track();
    let t2 = studio.track();
    let c1 = studio.clip(t1, x, 0, 0, 100);
    let c2 = studio.clip(t2, x, 0, 0, 100);
    let c3 = studio.clip(t2, y, 10, 0, 100);
    studio.clip(t1, z, 20, 0, 100);
    let d1 = studio.device(t1, "purloom.gain", 1, true, &[]);
    let d2 = studio.device(t2, "purloom.gain", 1, true, &[]);
    let missing = DiagnosticKind::AssetUnavailable(AssetFailure::Missing);
    let changed = DiagnosticKind::AssetUnavailable(AssetFailure::Changed);
    let out_of_range = DiagnosticKind::ClipOutOfRange;
    let rows: Vec<(Subject, DiagnosticKind, [bool; 5])> = vec![
        (
            Subject::Asset(x),
            missing.clone(),
            [true, true, true, false, true],
        ),
        (Subject::Asset(y), missing, [true, false, true, false, true]),
        (
            Subject::Asset(z),
            changed,
            [true, true, false, false, false],
        ),
        (
            Subject::Clip(c1),
            out_of_range.clone(),
            [true, true, false, false, false],
        ),
        (
            Subject::Clip(c2),
            out_of_range.clone(),
            [true, false, true, false, true],
        ),
        (
            Subject::Clip(c3),
            DiagnosticKind::OverlapDepthExceeded,
            [true, false, true, false, true],
        ),
        (
            Subject::Device(d1),
            DiagnosticKind::UnknownModule,
            [true, true, false, false, false],
        ),
        (
            Subject::Device(d2),
            DiagnosticKind::UnknownModule,
            [true, false, true, false, true],
        ),
        (
            Subject::Track(t1),
            out_of_range.clone(),
            [true, true, false, false, false],
        ),
        (
            Subject::Track(t2),
            out_of_range.clone(),
            [true, false, true, false, true],
        ),
        (Subject::Clip(c1), DiagnosticKind::ClipTooShort, [false; 5]),
        (
            Subject::Asset(x),
            DiagnosticKind::ChannelsDropped,
            [false; 5],
        ),
        (
            Subject::Device(d1),
            DiagnosticKind::UnknownParam("k".to_owned()),
            [false; 5],
        ),
        (
            Subject::Asset(AssetId(9_999)),
            DiagnosticKind::AssetUnavailable(AssetFailure::Missing),
            [false; 5],
        ),
        (
            Subject::Clip(ClipId(9_999)),
            out_of_range.clone(),
            [false; 5],
        ),
        (
            Subject::Device(DeviceId(9_999)),
            DiagnosticKind::UnknownModule,
            [false; 5],
        ),
        (Subject::Track(TrackId(9_999)), out_of_range, [false; 5]),
    ];
    World {
        studio,
        t1,
        t2,
        table: rows
            .into_iter()
            .map(|(subject, kind, expected)| (Diagnostic::new(subject, kind), expected))
            .collect(),
    }
}

#[test]
fn only_error_diagnostics_of_audible_subjects_count() {
    let mut world = world();
    let (t1, t2) = (world.t1, world.t2);
    let scenarios: [([bool; 2], [bool; 2]); 5] = [
        ([false, false], [false, false]),
        ([false, false], [true, false]),
        ([false, false], [false, true]),
        ([true, false], [true, false]),
        ([false, false], [true, true]),
    ];
    for (index, (first, second)) in scenarios.into_iter().enumerate() {
        world.studio.mix(t1, 1.0, 0.0, first[0], first[1]);
        world.studio.mix(t2, 1.0, 0.0, second[0], second[1]);
        let all: Vec<Diagnostic> = world.table.iter().map(|(d, _)| d.clone()).collect();
        let expected: Vec<&Diagnostic> = world
            .table
            .iter()
            .filter(|(_, heard)| heard[index])
            .map(|(diagnostic, _)| diagnostic)
            .collect();
        let found = audible_errors(&world.studio.project, &all);
        assert_eq!(found, expected, "scenario {index}");
    }
}

#[test]
fn the_error_messages_state_what_is_wrong() {
    let rate = ExportError::Rate(50_000).to_string();
    assert!(
        rate.contains("50000") && rate.contains("44100") && rate.contains("192000"),
        "{rate}"
    );
    let nothing = ExportError::NothingToExport.to_string();
    assert!(nothing.contains("nothing to export"), "{nothing}");
    let large = ExportError::TooLarge.to_string();
    assert!(large.contains("4 GiB"), "{large}");
    let io = ExportError::Io(std::io::Error::other("disk full"));
    assert!(io.to_string().contains("disk full"));
    assert!(std::error::Error::source(&io).is_some());
    let compile = ExportError::Compile(CompileError::Rate(5));
    assert!(compile.to_string().contains("5 Hz"));
    assert!(std::error::Error::source(&compile).is_some());
    assert!(std::error::Error::source(&ExportError::TooLarge).is_none());
}

mod saved_insert_export {
    use super::*;
    use purloom_core::{SavedInsert, SavedInsertFormat};
    use purloom_engine::{
        export_project_with_dag_workers, export_project_with_edge_fade,
        export_project_with_inserts, make_mock_descriptor, HostedPluginSlot, MockPluginBackend,
        PluginDescriptor, PluginFormat, PluginOpaqueState,
    };

    fn pending() -> (Studio, TrackId, PluginDescriptor) {
        let (mut studio, _, track) = one_clip(4800);
        let desc = make_mock_descriptor(98, "test.synth", PluginFormat::Clap, 0);
        let state =
            PluginOpaqueState::new(desc.format, &desc.stable_id, &desc.version, vec![14, 27], 1);
        studio
            .project
            .apply(Command::SetSavedInsert {
                track,
                insert: Some(SavedInsert {
                    slot_id: 71,
                    format: SavedInsertFormat::Clap,
                    stable_id: desc.stable_id.clone(),
                    name: desc.name.clone(),
                    version: desc.version.clone(),
                    binary_hash: *purloom_audio_io::ContentDigest::from_bytes(
                        b"trusted local binary",
                    )
                    .as_bytes(),
                    state: state.blob,
                    state_hash: state.blake3_hash,
                }),
            })
            .unwrap();
        (studio, track, desc)
    }

    #[test]
    fn all_wav_writers_refuse_a_silent_dry_fallback_before_asset_io() {
        let (studio, _, _) = pending();
        let project = &studio.project;
        let registry = registry();
        let settings = float_settings();
        for route in ["plain", "dag", "fade", "slots"] {
            let mut store = studio.store(BUDGET);
            let mut out = Vec::new();
            let result = match route {
                "plain" => {
                    export_project(project, &mut store, &registry, RATE, &settings, &mut out)
                }
                "dag" => export_project_with_dag_workers(
                    project, &mut store, &registry, RATE, &settings, 2, &mut out,
                ),
                "fade" => export_project_with_edge_fade(
                    project, &mut store, &registry, RATE, &settings, 1.0, &mut out,
                ),
                _ => export_project_with_inserts(
                    project,
                    &mut store,
                    &registry,
                    RATE,
                    &settings,
                    1,
                    vec![],
                    &mut out,
                ),
            };
            let error = result.expect_err(route);
            assert!(error.to_string().contains("71"), "{route}: {error}");
            assert!(out.is_empty(), "{route}");
            assert_eq!(store.resident_bytes(), 0, "{route}");
        }
    }

    #[test]
    fn a_matching_slot_id_and_descriptor_are_not_a_verified_render() {
        let (studio, track, desc) = pending();
        let mut backend = MockPluginBackend::new();
        let _control = backend.register_plugin(desc.clone(), 0.5);
        let impostor =
            HostedPluginSlot::instantiate(71, track.0, 1, &mut backend, desc, RATE, 1024).unwrap();
        let mut out = Vec::new();
        let error = export_project_with_inserts(
            &studio.project,
            &mut studio.store(BUDGET),
            &registry(),
            RATE,
            &float_settings(),
            1,
            vec![impostor],
            &mut out,
        )
        .expect_err("unproven worker must not replace saved sound");
        assert!(error.to_string().contains("71"), "{error}");
        assert!(out.is_empty());
    }
}
