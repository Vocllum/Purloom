mod compile_common;
mod export_common;

use std::collections::BTreeMap;
use std::fs;

use compile_common::{build_with, Studio, TestDirectory, BUDGET};
use export_common::{export_ok, export_with, noise, registry, RATE};
use purloom_audio_io::{encode_wav, import_wav, AssetStore, Dither, OutputFormat, WavWriter};
use purloom_core::{
    open_project, AssetId, AssetStatus, ClipId, Command, DeviceId, History, ModuleKind, ParamKey,
    Project, Tempo, TempoMap, Tick, TrackId, TrackMix,
};
use purloom_engine::{render_blocks, Engine, EngineConfig, ExportSettings};

fn scene() -> Studio {
    let mut studio = Studio::new();
    let a = studio.float("a.wav", &noise(2 * 6_000, 21), 2, RATE);
    let b = studio.wav("b.wav", &noise(5_000, 22), 1, 44_100, OutputFormat::Pcm16);
    let c = studio.float("c.wav", &noise(2 * 12_000, 23), 2, RATE);
    let t1 = studio.track();
    let t2 = studio.track();
    let t3 = studio.track();
    studio.mix(t1, 0.8, -0.3, false, false);
    studio.mix(t2, 0.6, 0.4, false, false);
    studio.mix(t3, 1.0, 0.0, true, false);
    studio.clip(t1, a, 0, 0, 6_000);
    studio.clip(t2, b, 80, 0, 5_000);
    studio.clip(t3, c, 0, 0, 12_000);
    studio.device(t1, "test.clip", 1, true, &[("threshold", 0.3)]);
    studio.device(t1, "purloom.peq", 1, true, &[("gain_db", 0.75)]);
    studio.device(t2, "purloom.gain", 1, true, &[("gain_db", 0.45)]);
    let tempo_map = TempoMap::new(
        Tempo::from_bpm(120).unwrap(),
        &[(Tick(200), Tempo::from_bpm(90).unwrap())],
    )
    .unwrap();
    studio.run(Command::SetTempoMap { tempo_map });
    studio
}

fn resolved_dither(settings: &ExportSettings) -> Dither {
    settings
        .dither
        .unwrap_or(if settings.format == OutputFormat::Pcm16 {
            Dither::Tpdf
        } else {
            Dither::None
        })
}

fn light() -> EngineConfig {
    EngineConfig {
        voices: 1,
        ..EngineConfig::new(RATE)
    }
}

fn fixed_blocks(studio: &Studio, settings: &ExportSettings, frames: u64, block: usize) -> Vec<u8> {
    let mut store = studio.store(BUDGET);
    let compiled = build_with(&studio.project, &mut store, &registry(), RATE);
    let mut out = Vec::new();
    let mut writer = WavWriter::new(
        &mut out,
        RATE,
        2,
        settings.format,
        resolved_dither(settings),
        frames,
    )
    .unwrap();
    render_blocks(light(), compiled.plan, 0, frames, block, |chunk| {
        writer.write_frames(chunk)
    })
    .unwrap();
    writer.finish().unwrap();
    out
}

fn callback(
    studio: &Studio,
    settings: &ExportSettings,
    frames: u64,
    schedule: &[usize],
) -> Vec<u8> {
    let mut store = studio.store(BUDGET);
    let compiled = build_with(&studio.project, &mut store, &registry(), RATE);
    let (mut engine, mut processor) = Engine::new(light(), compiled.plan).unwrap();
    engine.seek(0).unwrap();
    engine.play().unwrap();
    let mut out = Vec::new();
    let mut writer = WavWriter::new(
        &mut out,
        RATE,
        2,
        settings.format,
        resolved_dither(settings),
        frames,
    )
    .unwrap();
    let mut buffer = vec![0.0_f32; 2 * schedule.iter().max().unwrap()];
    let (mut left, mut turn) = (frames as usize, 0);
    while left > 0 {
        let take = schedule[turn % schedule.len()].min(left);
        processor.process(&mut buffer[..2 * take]);
        writer.write_frames(&buffer[..2 * take]).unwrap();
        left -= take;
        turn += 1;
    }
    writer.finish().unwrap();
    out
}

#[test]
fn the_export_equals_every_block_size_and_an_irregular_realtime_callback() {
    let studio = scene();
    for format in [OutputFormat::Float32, OutputFormat::Pcm16] {
        let settings = ExportSettings {
            format,
            ..ExportSettings::default()
        };
        let (reference, report) = export_ok(&studio, RATE, &settings);
        assert!(
            (7_443..=12_000).contains(&report.frames),
            "{}",
            report.frames
        );
        for block in [1_usize, 63, 480, 1_024, 4_096, 5_000] {
            let bytes = fixed_blocks(&studio, &settings, report.frames, block);
            assert!(bytes == reference, "{format:?} block {block}");
        }
        let bytes = callback(
            &studio,
            &settings,
            report.frames,
            &[480, 481, 479, 1, 2_048],
        );
        assert!(bytes == reference, "{format:?} irregular callback");
    }
}

fn run(history: &mut History, project: &mut Project, command: Command) {
    history.do_(project, command).unwrap();
}

#[test]
fn a_saved_and_reopened_project_exports_the_bytes_of_the_unsaved_one() {
    let dir = TestDirectory::new();
    let sources = dir.path().join("sources");
    fs::create_dir(&sources).unwrap();
    let source = |name: &str, bytes: Vec<u8>| {
        let path = sources.join(name);
        fs::write(&path, bytes).unwrap();
        path
    };
    let files = [
        source(
            "a.wav",
            encode_wav(
                &noise(2 * 6_000, 31),
                2,
                44_100,
                OutputFormat::Pcm16,
                Dither::None,
            )
            .unwrap(),
        ),
        source(
            "b.wav",
            encode_wav(
                &noise(4_000, 32),
                1,
                48_000,
                OutputFormat::Float32,
                Dither::None,
            )
            .unwrap(),
        ),
        source(
            "c.wav",
            encode_wav(
                &noise(2 * 8_000, 33),
                2,
                96_000,
                OutputFormat::Pcm24,
                Dither::None,
            )
            .unwrap(),
        ),
    ];

    let mut project = Project::new();
    let mut history = History::new();
    let mut assets = Vec::new();
    for file in &files {
        let imported = import_wav(dir.path(), file).unwrap();
        assets.push((AssetId(project.next_id()), imported.frames));
        run(&mut history, &mut project, imported.add_asset());
    }
    let mut tracks = Vec::new();
    for name in ["lead", "pad"] {
        tracks.push(TrackId(project.next_id()));
        run(
            &mut history,
            &mut project,
            Command::AddTrack {
                name: name.to_owned(),
            },
        );
    }
    for (track, asset, start, offset, frames) in [
        (tracks[0], assets[0], 0, 0, 6_000),
        (tracks[0], assets[1], 120, 500, 3_000),
        (tracks[1], assets[2], 60, 100, 7_000),
        (tracks[1], assets[0], 300, 1_000, 4_000),
    ] {
        run(
            &mut history,
            &mut project,
            Command::AddClip {
                track,
                asset: asset.0,
                start: Tick(start),
                source_offset: offset,
                source_frames: frames,
            },
        );
    }
    run(
        &mut history,
        &mut project,
        Command::SetTrackMix {
            id: tracks[0],
            mix: TrackMix {
                gain: 0.3,
                pan: -0.123_456_79,
                mute: false,
                solo: false,
            },
        },
    );
    run(
        &mut history,
        &mut project,
        Command::SetTrackMix {
            id: tracks[1],
            mix: TrackMix {
                gain: 1.7,
                pan: 0.777_777_7,
                mute: false,
                solo: false,
            },
        },
    );
    let parameters = |pairs: &[(&str, f64)]| -> BTreeMap<ParamKey, f64> {
        pairs
            .iter()
            .map(|&(key, value)| (ParamKey::new(key).unwrap(), value))
            .collect()
    };
    for (track, kind, params) in [
        (
            tracks[0],
            "purloom.gain",
            parameters(&[("gain_db", 0.314_159_265_358_979_3)]),
        ),
        (
            tracks[0],
            "purloom.peq",
            parameters(&[
                ("freq", 0.618_033_988_749_894_9),
                ("q", 0.577_215_664_901_532_9),
                ("gain_db", 0.737_410_562_873_613),
            ]),
        ),
    ] {
        let position = project
            .tracks()
            .iter()
            .find(|candidate| candidate.id == track)
            .unwrap()
            .devices
            .len();
        run(
            &mut history,
            &mut project,
            Command::AddDevice {
                track,
                position,
                kind: ModuleKind::new(kind).unwrap(),
                module_version: 1,
                enabled: true,
                params,
            },
        );
    }
    let tempo_map = TempoMap::new(
        Tempo::from_milli_bpm(97_300).unwrap(),
        &[(Tick(500), Tempo::from_milli_bpm(133_333).unwrap())],
    )
    .unwrap();
    run(
        &mut history,
        &mut project,
        Command::SetTempoMap { tempo_map },
    );

    let path = dir.path().join("song.purloom");
    project.save_atomic(&path).unwrap();
    let opened = open_project(&path).unwrap();
    assert!(opened
        .asset_statuses
        .values()
        .all(|status| *status == AssetStatus::Ok));
    assert_eq!(opened.project, project);

    for format in [
        OutputFormat::Float32,
        OutputFormat::Pcm16,
        OutputFormat::Pcm24,
    ] {
        let settings = ExportSettings {
            format,
            ..ExportSettings::default()
        };
        let rate = project.preferred_sample_rate();
        let mut first = AssetStore::new(dir.path().to_path_buf(), BUDGET);
        let (before, report) = export_with(&project, &mut first, rate, &settings).unwrap();
        let mut second = AssetStore::new(dir.path().to_path_buf(), BUDGET);
        let (after, reopened) = export_with(&opened.project, &mut second, rate, &settings).unwrap();
        assert!(report.frames > 6_000, "{}", report.frames);
        assert!(report.diagnostics.is_empty());
        assert_eq!(report, reopened, "{format:?}");
        assert!(before == after, "{format:?}");
    }
}

#[test]
fn undo_returns_the_original_bytes_and_redo_the_edited_ones() {
    let mut studio = scene();
    let t1 = studio.project.tracks()[0].id;
    let peq = studio.project.tracks()[0].devices[1].id;
    let clip = *studio.project.clips().keys().next().unwrap();
    let formats = [OutputFormat::Float32, OutputFormat::Pcm16];
    let render = |studio: &Studio| -> Vec<Vec<u8>> {
        formats
            .iter()
            .map(|&format| {
                let settings = ExportSettings {
                    format,
                    ..ExportSettings::default()
                };
                export_ok(studio, RATE, &settings).0
            })
            .collect()
    };
    let original = render(&studio);
    let base = studio.history.undo_len();

    studio.run(Command::MoveClip {
        id: ClipId(clip.0),
        track: t1,
        start: Tick(40),
    });
    studio.run(Command::TrimClip {
        id: ClipId(clip.0),
        start: Tick(40),
        source_offset: 300,
        source_frames: 4_000,
    });
    studio.run(Command::SetTrackMix {
        id: t1,
        mix: TrackMix {
            gain: 0.55,
            pan: 0.2,
            mute: false,
            solo: false,
        },
    });
    studio.run(Command::SetDeviceParam {
        id: DeviceId(peq.0),
        key: ParamKey::new("gain_db").unwrap(),
        value: 0.3,
    });
    studio.run(Command::SetTempoMap {
        tempo_map: TempoMap::new(Tempo::from_bpm(100).unwrap(), &[]).unwrap(),
    });
    let edited = render(&studio);
    for (before, after) in original.iter().zip(&edited) {
        assert!(before != after);
    }

    let edits = studio.history.undo_len() - base;
    assert_eq!(edits, 5);
    for _ in 0..edits {
        assert!(studio.history.undo(&mut studio.project).unwrap());
    }
    assert_eq!(studio.history.undo_len(), base);
    assert!(render(&studio) == original);

    for _ in 0..edits {
        assert!(studio.history.redo(&mut studio.project).unwrap());
    }
    assert!(!studio.history.redo(&mut studio.project).unwrap());
    assert!(render(&studio) == edited);
}
