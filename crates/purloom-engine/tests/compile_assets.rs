mod compile_common;

use std::fs;
use std::ops::Range;
use std::path::PathBuf;

use compile_common::{
    bits, build, channel, constant_stereo, cosine, nearest, samples, Studio, BUDGET,
};
use purloom_audio_io::{resampled_frames, AssetFailure, AssetStore, OutputFormat, Pcm};
use purloom_core::{AssetId, ClipId, Command, DeviceId, TrackId};
use purloom_devices::ModuleRegistry;
use purloom_engine::{
    compile, compile_with_edge_fade, prepare_assets, CompileError, Compiled, Diagnostic,
    DiagnosticKind, Engine, EngineConfig, Severity, Subject,
};

const RATE: u32 = 48_000;
const FAR_HALF: f64 = 0.541_196_100_146_197;

struct Scenario {
    studio: Studio,
    a_on_t1: ClipId,
    a_on_t2: ClipId,
    b_table: Vec<f32>,
}

fn scenario() -> Scenario {
    let mut studio = Studio::new();
    let mut a = Vec::new();
    for n in 0..44_100_usize {
        let t = n as f64 / 44_100.0;
        a.push((0.5 * (std::f64::consts::TAU * 441.0 * t).cos()) as f32);
        a.push((0.25 * (std::f64::consts::TAU * 882.0 * t).cos()) as f32);
    }
    let a = studio.wav("a.wav", &a, 2, 44_100, OutputFormat::Pcm16);
    let b_table = cosine(48_000, 500.0, 48_000.0, 0.5);
    let b = studio.float("b.wav", &b_table, 1, 48_000);
    let t1 = studio.track();
    studio.mix(t1, 0.5, 0.0, false, false);
    let t2 = studio.track();
    studio.mix(t2, 1.0, 0.5, false, false);
    let a_on_t1 = studio.clip(t1, a, 0, 0, 44_100);
    studio.clip(t1, b, 960, 4_800, 24_000);
    let a_on_t2 = studio.clip(t2, a, 1_920, 22_050, 22_050);
    Scenario {
        studio,
        a_on_t1,
        a_on_t2,
        b_table,
    }
}

fn render_looped(compiled: Compiled, range: Range<i64>, frames: usize, block: usize) -> Vec<f32> {
    let (mut engine, mut processor) = Engine::new(EngineConfig::new(RATE), compiled.plan).unwrap();
    engine.set_loop(Some(range)).unwrap();
    engine.play().unwrap();
    let mut out = vec![0.0; frames * 2];
    for chunk in out.chunks_mut(block * 2) {
        processor.process(chunk);
    }
    out
}

fn timeline_position(frame: usize) -> usize {
    if frame < 60_000 {
        frame
    } else {
        12_000 + (frame - 60_000) % 48_000
    }
}

fn analytic_a(seconds: f64) -> [f64; 2] {
    [
        0.5 * (std::f64::consts::TAU * 441.0 * seconds).cos(),
        0.25 * (std::f64::consts::TAU * 882.0 * seconds).cos(),
    ]
}

#[test]
fn two_rates_and_a_loop_follow_the_analytic_oracle() {
    let scenario = scenario();
    let mut store = scenario.studio.store(BUDGET);
    let compiled = build(&scenario.studio.project, &mut store, RATE);
    assert!(compiled.diagnostics.is_empty());
    let out = render_looped(compiled, 12_000..60_000, 96_000, 1_024);
    let mut worst = 0.0_f64;
    let mut compared = 0_usize;
    for frame in 0..96_000_usize {
        let position = timeline_position(frame);
        let mut expected = [0.0_f64; 2];
        let mut compare = false;
        if position < 48_000 {
            let [left, right] = analytic_a(position as f64 / 48_000.0);
            let b = if position >= 24_000 {
                f64::from(scenario.b_table[4_800 + position - 24_000])
            } else {
                0.0
            };
            expected = [0.5 * (left + b), 0.5 * (right + b)];
            compare = (128..48_000 - 128).contains(&position);
        } else if position < 72_000 {
            let [left, right] = analytic_a(0.5 + (position - 48_000) as f64 / 48_000.0);
            expected = [FAR_HALF * left, right];
            compare = position < 72_000 - 128;
        }
        if compare {
            for channel in 0..2 {
                let error = (f64::from(out[frame * 2 + channel]) - expected[channel]).abs();
                worst = worst.max(error);
                assert!(error <= 2e-3, "frame {frame} channel {channel}: {error}");
            }
            compared += 1;
        }
    }
    assert!(compared > 80_000, "{compared}");
    assert!(worst > 1e-6, "the oracle must be exercised, not echoed");
}

#[test]
fn the_b_clip_alone_is_bit_exact_where_it_sounds_and_positive_zero_elsewhere() {
    let mut scenario = scenario();
    scenario.studio.run(Command::RemoveClip {
        id: scenario.a_on_t1,
    });
    scenario.studio.run(Command::RemoveClip {
        id: scenario.a_on_t2,
    });
    let mut store = scenario.studio.store(BUDGET);
    let compiled = build(&scenario.studio.project, &mut store, RATE);
    assert_eq!(compiled.content_end, 48_000);
    let out = render_looped(compiled, 12_000..60_000, 96_000, 480);
    let mut sounded = 0;
    for frame in 0..96_000_usize {
        let position = timeline_position(frame);
        let expected = if (24_000..48_000).contains(&position) {
            sounded += 1;
            0.0 + scenario.b_table[4_800 + position - 24_000] * 0.5
        } else {
            0.0
        };
        for channel in 0..2 {
            assert_eq!(
                out[frame * 2 + channel].to_bits(),
                expected.to_bits(),
                "frame {frame} position {position}"
            );
        }
    }
    assert_eq!(sounded, 48_000);
}

struct Pair {
    studio: Studio,
    broken: purloom_core::AssetId,
    broken_clip: ClipId,
}

fn pair(name: &str, bytes: Option<&[u8]>) -> Pair {
    let mut studio = Studio::new();
    let good = studio.float("good.wav", &cosine(480, 300.0, 48_000.0, 0.5), 1, RATE);
    let first = studio.track();
    studio.clip(first, good, 0, 0, 480);
    let broken = match bytes {
        Some(bytes) => studio.file(name, bytes, 2, RATE, 4_800),
        None => studio.float(name, &constant_stereo(0.25, -0.5, 4_800), 2, RATE),
    };
    let second = studio.track();
    let broken_clip = studio.clip(second, broken, 0, 0, 4_800);
    Pair {
        studio,
        broken,
        broken_clip,
    }
}

fn assert_omitted_like_removed(
    mut pair: Pair,
    budget: u64,
    expected: impl Fn(&AssetFailure) -> bool,
) {
    let mut store = pair.studio.store(budget);
    let compiled = build(&pair.studio.project, &mut store, RATE);
    let [only] = compiled.diagnostics.as_slice() else {
        panic!("{:?}", compiled.diagnostics);
    };
    assert_eq!(only.severity, Severity::Error);
    assert_eq!(only.subject, Subject::Asset(pair.broken));
    let DiagnosticKind::AssetUnavailable(failure) = &only.kind else {
        panic!("{only:?}");
    };
    assert!(expected(failure), "{failure:?}");
    assert_eq!(compiled.plan.buses()[1].clips.len(), 0);
    let with_failure = samples(compiled, RATE, 0, 600, 512);
    assert!(with_failure.iter().any(|&sample| sample != 0.0));

    pair.studio.run(Command::RemoveClip {
        id: pair.broken_clip,
    });
    let mut store = pair.studio.store(budget);
    let compiled = build(&pair.studio.project, &mut store, RATE);
    assert!(compiled.diagnostics.is_empty());
    let without_clip = samples(compiled, RATE, 0, 600, 512);
    assert_eq!(bits(&with_failure), bits(&without_clip));
}

#[test]
fn a_missing_file_omits_its_clip_and_renders_like_the_project_without_it() {
    let pair = pair("gone.wav", None);
    fs::remove_file(pair.studio.dir.path().join("gone.wav")).unwrap();
    assert_omitted_like_removed(pair, BUDGET, |failure| *failure == AssetFailure::Missing);
}

#[test]
fn garbage_bytes_with_a_matching_hash_are_unreadable() {
    let garbage = b"RIFX this is not a wave file ".repeat(40);
    let pair = pair("garbage.wav", Some(&garbage));
    assert_omitted_like_removed(pair, BUDGET, |failure| {
        matches!(failure, AssetFailure::Unreadable(_))
    });
}

#[test]
fn a_file_changed_without_changing_its_length_is_changed() {
    let pair = pair("same-length.wav", None);
    let path = pair.studio.dir.path().join("same-length.wav");
    let mut bytes = fs::read(&path).unwrap();
    let last = bytes.len() - 5;
    bytes[last] ^= 0x40;
    fs::write(&path, &bytes).unwrap();
    assert_omitted_like_removed(pair, BUDGET, |failure| *failure == AssetFailure::Changed);
}

#[test]
fn a_file_cut_short_inside_its_data_is_unreadable() {
    let mut whole = Studio::new();
    let id = whole.float("whole.wav", &constant_stereo(0.25, -0.5, 4_800), 2, RATE);
    let bytes = fs::read(whole.dir.path().join("whole.wav")).unwrap();
    assert_eq!(id, AssetId(1));
    let pair = pair("cut.wav", Some(&bytes[..bytes.len() / 2]));
    assert_omitted_like_removed(pair, BUDGET, |failure| {
        matches!(failure, AssetFailure::Unreadable(_))
    });
}

#[test]
fn a_budget_that_cannot_hold_the_decoded_audio_is_too_large() {
    let pair = pair("big.wav", None);
    assert_omitted_like_removed(pair, 10_000, |failure| {
        *failure
            == AssetFailure::TooLarge {
                needed: 4_800 * 2 * 4,
                budget: 10_000,
            }
    });
}

#[test]
fn compiling_without_loading_names_every_asset_not_loaded_and_plays_nothing() {
    let pair = pair("never-loaded.wav", None);
    let store = pair.studio.store(BUDGET);
    let compiled = compile(
        &pair.studio.project,
        &store,
        &ModuleRegistry::builtin(),
        RATE,
    )
    .unwrap();
    let subjects: Vec<Subject> = compiled.diagnostics.iter().map(|d| d.subject).collect();
    assert_eq!(
        subjects,
        [Subject::Asset(AssetId(1)), Subject::Asset(pair.broken)]
    );
    for diagnostic in &compiled.diagnostics {
        assert_eq!(
            diagnostic.kind,
            DiagnosticKind::AssetUnavailable(AssetFailure::NotLoaded)
        );
        assert_eq!(diagnostic.severity, Severity::Error);
    }
    assert_eq!(compiled.content_end, 0);
    let out = samples(compiled, RATE, 0, 600, 512);
    assert!(out.iter().all(|sample| sample.to_bits() == 0));
}

#[test]
fn prepare_assets_loads_exactly_the_assets_that_clips_use() {
    let mut studio = Studio::new();
    let used = studio.float("used.wav", &cosine(1_000, 100.0, 48_000.0, 0.5), 1, RATE);
    let unused = studio.float("unused.wav", &cosine(1_000, 200.0, 48_000.0, 0.5), 1, RATE);
    let removed = studio.float("removed.wav", &cosine(1_000, 300.0, 48_000.0, 0.5), 1, RATE);
    let track = studio.track();
    studio.clip(track, used, 0, 0, 1_000);
    let clip = studio.clip(track, removed, 960, 0, 1_000);
    studio.run(Command::RemoveClip { id: clip });
    let mut store = studio.store(BUDGET);
    prepare_assets(&studio.project, &mut store, RATE).unwrap();
    let record = |id: AssetId| studio.project.assets()[&id].clone();
    assert!(store.get(&record(used), RATE).is_ok());
    assert_eq!(
        store.get(&record(unused), RATE),
        Err(AssetFailure::NotLoaded)
    );
    assert_eq!(
        store.get(&record(removed), RATE),
        Err(AssetFailure::NotLoaded)
    );
    assert_eq!(store.resident_bytes(), 1_000 * 4);
    prepare_assets(&studio.project, &mut store, RATE).unwrap();
    assert_eq!(store.resident_bytes(), 1_000 * 4);
}

#[test]
fn under_a_tight_budget_earlier_assets_stay_and_the_one_that_does_not_fit_is_too_large() {
    let mut studio = Studio::new();
    let first = studio.float("first.wav", &cosine(1_000, 100.0, 48_000.0, 0.5), 1, RATE);
    let second = studio.float("second.wav", &cosine(1_000, 200.0, 48_000.0, 0.5), 1, RATE);
    let third = studio.float("third.wav", &cosine(1_000, 300.0, 48_000.0, 0.5), 1, RATE);
    let track = studio.track();
    studio.clip(track, third, 0, 0, 1_000);
    studio.clip(track, second, 960, 0, 1_000);
    studio.clip(track, first, 1_920, 0, 1_000);
    let mut store = studio.store(2 * 1_000 * 4);
    let compiled = build(&studio.project, &mut store, RATE);
    assert_eq!(
        compiled.diagnostics,
        [Diagnostic {
            severity: Severity::Error,
            subject: Subject::Asset(third),
            kind: DiagnosticKind::AssetUnavailable(AssetFailure::TooLarge {
                needed: 4_000,
                budget: 8_000
            }),
        }]
    );
    assert_eq!(compiled.plan.buses()[0].clips.len(), 2);
    assert_eq!(store.resident_bytes(), 8_000);
}

#[test]
fn compiling_reads_no_disk_when_the_store_already_holds_the_audio() {
    let mut studio = Studio::new();
    let hash = "ab".repeat(32);
    let asset = studio.record("not-on-disk.wav", hash.clone(), 2, RATE, 100);
    let track = studio.track();
    studio.clip(track, asset, 0, 10, 50);
    let nowhere: PathBuf = studio.dir.path().join("no-such-media-folder");
    let mut store = AssetStore::new(nowhere.clone(), BUDGET);
    let pcm = Pcm::new(2, constant_stereo(0.25, 0.5, 100).into()).unwrap();
    store.insert_synthetic(&hash, RATE, pcm);
    prepare_assets(&studio.project, &mut store, RATE).unwrap();
    let registry = ModuleRegistry::builtin();
    let compiled = compile_with_edge_fade(&studio.project, &store, &registry, RATE, 0.0).unwrap();
    assert!(compiled.diagnostics.is_empty());
    assert_eq!(compiled.plan.buses()[0].clips.len(), 1);
    assert_eq!(compiled.content_end, 50);
    assert!(!nowhere.exists());
    let out = samples(compiled, RATE, 0, 60, 60);
    assert_eq!(channel(&out, 0)[..50], vec![0.25; 50]);
    assert_eq!(channel(&out, 1)[50..], vec![0.0; 10]);
}

#[test]
fn rates_outside_the_engine_range_are_refused_and_load_nothing() {
    let mut studio = Studio::new();
    let asset = studio.float("a.wav", &cosine(1_000, 100.0, 48_000.0, 0.5), 1, RATE);
    let track = studio.track();
    studio.clip(track, asset, 0, 0, 1_000);
    let registry = ModuleRegistry::builtin();
    for bad in [0, 1, 7_999, 384_001, u32::MAX] {
        let mut store = studio.store(BUDGET);
        assert_eq!(
            prepare_assets(&studio.project, &mut store, bad),
            Err(CompileError::Rate(bad))
        );
        assert_eq!(store.resident_bytes(), 0);
        assert!(matches!(
            compile(&studio.project, &store, &registry, bad),
            Err(CompileError::Rate(rate)) if rate == bad
        ));
    }
    for good in [8_000, 384_000] {
        let mut store = studio.store(BUDGET);
        let compiled = build(&studio.project, &mut store, good);
        assert_eq!(compiled.plan.rate(), Some(good));
    }
}

#[test]
fn channels_beyond_the_first_two_are_dropped_with_a_warning() {
    let mut studio = Studio::new();
    let three: Vec<f32> = (0..200).flat_map(|_| [0.25, 0.5, 0.75]).collect();
    let asset = studio.float("three.wav", &three, 3, RATE);
    let track = studio.track();
    studio.clip(track, asset, 0, 0, 200);
    let mut store = studio.store(BUDGET);
    let compiled = build(&studio.project, &mut store, RATE);
    assert_eq!(
        compiled.diagnostics,
        [Diagnostic {
            severity: Severity::Warning,
            subject: Subject::Asset(asset),
            kind: DiagnosticKind::ChannelsDropped
        }]
    );
    let out = samples(compiled, RATE, 0, 200, 200);
    assert_eq!(channel(&out, 0), vec![0.25; 200]);
    assert_eq!(channel(&out, 1), vec![0.5; 200]);
}

#[test]
fn diagnostics_describe_the_project_and_not_what_is_audible() {
    let loud = pair("gone.wav", None);
    fs::remove_file(loud.studio.dir.path().join("gone.wav")).unwrap();
    let mut silent = pair("gone.wav", None);
    fs::remove_file(silent.studio.dir.path().join("gone.wav")).unwrap();
    let tracks: Vec<TrackId> = silent
        .studio
        .project
        .tracks()
        .iter()
        .map(|t| t.id)
        .collect();
    silent.studio.mix(tracks[1], 1.0, 0.0, true, false);
    silent.studio.mix(tracks[0], 1.0, 0.0, false, true);
    let mut store = loud.studio.store(BUDGET);
    let one = build(&loud.studio.project, &mut store, RATE).diagnostics;
    let mut store = silent.studio.store(BUDGET);
    let other = build(&silent.studio.project, &mut store, RATE).diagnostics;
    assert_eq!(one.len(), 1);
    assert_eq!(one, other);
}

#[test]
fn one_store_serves_every_rate_with_its_own_audio() {
    let mut studio = Studio::new();
    let asset = studio.float("rate.wav", &cosine(1_000, 100.0, 44_100.0, 0.5), 1, 44_100);
    let track = studio.track();
    studio.clip(track, asset, 0, 0, 1_000);
    let mut store = studio.store(BUDGET);
    for rate in [48_000_u32, 96_000, 44_100, 48_000, 8_000] {
        let compiled = build(&studio.project, &mut store, rate);
        assert!(compiled.diagnostics.is_empty(), "{rate} Hz");
        let clip = &compiled.plan.buses()[0].clips[0];
        assert_eq!(
            clip.pcm.frames,
            resampled_frames(1_000, 44_100, rate),
            "{rate} Hz"
        );
        assert_eq!(
            i128::from(clip.frames),
            nearest(1_000, rate, 44_100),
            "{rate} Hz"
        );
    }
}

#[test]
fn audio_shorter_than_its_record_or_malformed_drops_the_clip_instead_of_failing() {
    let hash = "cd".repeat(32);
    let stereo = |frames: usize| constant_stereo(0.5, 0.5, frames).into_boxed_slice();
    let cases: [(Pcm, usize); 3] = [
        (Pcm::new(2, stereo(50)).unwrap(), 1),
        (
            Pcm {
                channels: 2,
                frames: 100,
                samples: stereo(30),
            },
            2,
        ),
        (
            Pcm {
                channels: 3,
                frames: 100,
                samples: stereo(150),
            },
            2,
        ),
    ];
    for (pcm, dropped) in cases {
        let mut studio = Studio::new();
        let asset = studio.record("short.wav", hash.clone(), 2, RATE, 100);
        let track = studio.track();
        let whole = studio.clip(track, asset, 0, 0, 100);
        let part = studio.clip(track, asset, 960, 0, 40);
        let mut store = AssetStore::new(studio.dir.path().join("nowhere"), BUDGET);
        store.insert_synthetic(&hash, RATE, pcm);
        let compiled = build(&studio.project, &mut store, RATE);
        let ids: Vec<Subject> = [whole, part]
            .iter()
            .take(dropped)
            .map(|id| Subject::Clip(*id))
            .collect();
        let got: Vec<Subject> = compiled.diagnostics.iter().map(|d| d.subject).collect();
        assert_eq!(got, ids);
        for diagnostic in &compiled.diagnostics {
            assert_eq!(diagnostic.kind, DiagnosticKind::ClipOutOfRange);
            assert_eq!(diagnostic.severity, Severity::Error);
        }
        assert_eq!(compiled.plan.buses()[0].clips.len(), 2 - dropped);
    }
}

#[test]
fn diagnostics_order_by_subject_then_kind_and_payload_and_carry_the_documented_severity() {
    let subjects = [
        Subject::Track(TrackId(9)),
        Subject::Clip(ClipId(1)),
        Subject::Asset(AssetId(1)),
        Subject::Device(DeviceId(1)),
    ];
    assert!(subjects.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(Subject::Clip(ClipId(1)) < Subject::Clip(ClipId(2)));
    let unavailable = DiagnosticKind::AssetUnavailable;
    let kinds = [
        (unavailable(AssetFailure::Missing), Severity::Error),
        (
            unavailable(AssetFailure::Unreadable("a".into())),
            Severity::Error,
        ),
        (
            unavailable(AssetFailure::Unreadable("b".into())),
            Severity::Error,
        ),
        (unavailable(AssetFailure::Changed), Severity::Error),
        (
            unavailable(AssetFailure::TooLarge {
                needed: 1,
                budget: 5,
            }),
            Severity::Error,
        ),
        (
            unavailable(AssetFailure::TooLarge {
                needed: 2,
                budget: 1,
            }),
            Severity::Error,
        ),
        (unavailable(AssetFailure::NotLoaded), Severity::Error),
        (DiagnosticKind::ChannelsDropped, Severity::Warning),
        (DiagnosticKind::ClipTooShort, Severity::Warning),
        (DiagnosticKind::ClipOutOfRange, Severity::Error),
        (DiagnosticKind::OverlapDepthExceeded, Severity::Error),
        (DiagnosticKind::UnknownModule, Severity::Error),
        (DiagnosticKind::UnknownParam("a".into()), Severity::Warning),
        (DiagnosticKind::UnknownParam("b".into()), Severity::Warning),
    ];
    for (first, (a, severity)) in kinds.iter().enumerate() {
        assert_eq!(
            Diagnostic::new(subjects[0], a.clone()).severity,
            *severity,
            "{a:?}"
        );
        for (second, (b, _)) in kinds.iter().enumerate() {
            assert_eq!(a.cmp(b), first.cmp(&second), "{a:?} against {b:?}");
        }
    }
}
