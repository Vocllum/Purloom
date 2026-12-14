#![cfg(target_os = "linux")]

#[allow(unused_imports)]
mod e2e_r2_support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command as Process;
use std::time::Duration;

use e2e_r2_support::{read_wav_f32, HeadlessStudio, TempDir};
use purloom_app::studio::{
    BounceReport, BounceTarget, FreezeOptions, Request, Services, Studio, StudioEvent,
};
use purloom_app::ExportRequest;
use purloom_audio_io::{
    AssetIntegrity, AssetStore, Dither, OutputFormat, SampleFormat, DEFAULT_BUDGET_BYTES,
};
use purloom_core::{AssetStatus, ClipId, Command, NewNote, Tick, TrackId};
use purloom_engine::{ExportRange, ExportRate};
use purloom_plugin_host::{resolve_worker_binary, PluginFormat, SupervisorConfig};

const RATE: u32 = 48_000;
const END: Tick = Tick(480);
const FRAMES: usize = 12_000;
const SLOT: u64 = 71;
const SYNTH: &str = include_str!("../../purloom-plugin-host/tests/fixtures/vst3_synth.rs.in");

fn build_synth(root: &Path) -> PathBuf {
    let src = root.join("test_synth_vst3.rs");
    fs::write(&src, SYNTH).unwrap();
    fs::write(root.join("test_synth_vst3.rs.fault"), "instrument").unwrap();
    let bundle = root.join("TestSynth.vst3");
    let bin = bundle
        .join("Contents")
        .join(format!("{}-linux", std::env::consts::ARCH));
    fs::create_dir_all(&bin).unwrap();
    let result = Process::new("rustc")
        .args([
            "--edition=2021",
            "--crate-type=cdylib",
            "--cfg",
            "purloom_same_sample_instrument",
        ])
        .arg(&src)
        .arg("-o")
        .arg(bin.join("TestSynth.so"))
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    bundle
}

fn write_phrase(song: &mut HeadlessStudio) -> (TrackId, ClipId) {
    let track = TrackId(
        song.commit(Command::AddTrack {
            name: "Keys".into(),
        })
        .changes
        .created[0],
    );
    let clip = ClipId(
        song.commit(Command::AddNoteClip {
            track,
            start: Tick(0),
            length: END,
        })
        .changes
        .created[0],
    );
    let notes = [
        (29, 48, 60, 127),
        (151, 76, 67, 64),
        (211, 30, 72, 32),
        (318, 72, 55, 100),
    ]
    .into_iter()
    .map(|(start, length, key, velocity)| NewNote {
        key,
        velocity,
        start: Tick(start),
        length: Tick(length),
    })
    .collect();
    song.commit(Command::AddNotes { clip, notes });
    song.settle_audio();
    (track, clip)
}

fn assert_phrase(path: &Path, format: SampleFormat) {
    let (spec, pcm) = read_wav_f32(path);
    assert_eq!(
        (spec.sample_rate, spec.channels, spec.format),
        (RATE, 2, format)
    );
    assert_eq!(spec.frames, FRAMES as u64);
    assert_eq!(pcm.len(), FRAMES * 2);
    for (frame, pair) in pcm.chunks_exact(2).enumerate() {
        let weighted_velocity = match frame {
            725..1925 => 127 * 60,
            3775..5275 => 64 * 67,
            5275..5675 => 64 * 67 + 32 * 72,
            5675..6025 => 32 * 72,
            7950..9750 => 100 * 55,
            _ => 0,
        };
        let value = 0.5 * weighted_velocity as f32 / (127.0 * 128.0);
        assert!(
            (pair[0] - value).abs() <= 2.0 / 8388608.0
                && (pair[1] + value).abs() <= 2.0 / 8388608.0,
            "{path:?} frame {frame}: got {pair:?}, expected ±{value}"
        );
    }
}

fn export_master(song: &mut HeadlessStudio) {
    let output = song.temp.join("reopened.wav");
    let result = song.studio.start_export(ExportRequest {
        output: output.clone(),
        engine_rate: RATE,
        rate: ExportRate::Hz(RATE),
        format: OutputFormat::Pcm24,
        dither: Some(Dither::None),
        range: ExportRange::Arrangement,
    });
    assert!(result.message.is_none(), "{result:?}");
    song.until("master after reopening", |s| s.export_progress().is_none());
    let events = song.events();
    let summary = events
        .iter()
        .find_map(|event| match event {
            StudioEvent::ExportFinished(summary) if summary.path == output => Some(summary),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{events:?}"));
    assert_eq!(
        (summary.audible_errors, summary.clipped, summary.sanitized),
        (0, 0, 0)
    );
    assert_eq!(summary.frames, FRAMES as u64);
    assert_phrase(&output, SampleFormat::Int24);
}

fn native_song() -> (HeadlessStudio, TempDir, TrackId, ClipId) {
    let worker =
        resolve_worker_binary(None).expect("build purloom-plugin-worker before native tests");
    let plugins = TempDir::new("isolated-synth");
    let bundle = build_synth(plugins.path());
    let mut song = HeadlessStudio::new("native-instrument-print", RATE);
    let folder = song.temp.join("song");
    song.studio.request(Request::New {
        folder: folder.clone(),
    });
    song.idle();
    let (track, clip) = write_phrase(&mut song);

    song.studio.configure_plugin_worker(
        SupervisorConfig::default()
            .with_worker_binary(worker)
            .with_process_timeout(Duration::from_secs(5)),
    );
    let mut descriptors = song
        .studio
        .scan_external_plugins(&[plugins.path().to_path_buf()]);
    assert_eq!(descriptors.len(), 1, "{descriptors:?}");
    let desc = descriptors.pop().unwrap();
    assert_eq!(desc.path, bundle);
    assert_eq!(desc.format, PluginFormat::Vst3);
    assert!(desc.supports_note_input);
    song.studio
        .insert_external_plugin(SLOT, track, desc)
        .unwrap();
    song.settle_audio();

    (song, plugins, track, clip)
}

fn print_phrase(song: &mut HeadlessStudio, track: TrackId) -> BounceReport {
    let report = song
        .studio
        .bounce_range_in_place(
            track,
            Tick(0),
            END,
            BounceTarget::NewAudioTrack { name: None },
            FreezeOptions::default()
                .with_sample_rate(RATE)
                .with_tail_seconds(0.0),
        )
        .unwrap();
    assert_ne!(report.target_track_id, track);
    assert_eq!(report.replaced_clips, 0);
    assert_eq!(report.frames, FRAMES as i64);
    assert_phrase(
        &song.studio.folder().unwrap().join(&report.rel_path),
        SampleFormat::Float32,
    );
    report
}

fn assert_source_untouched(studio: &mut Studio, operation: impl FnOnce(&mut Studio) -> String) {
    let project = studio.project().snapshot();
    let statuses = studio.statuses().clone();
    let history = |s: &Studio| {
        (
            s.revision(),
            s.history().undo_len(),
            s.history().redo_len(),
            s.is_dirty(),
            s.external_plugin_generation(SLOT),
        )
    };
    let media_dir = studio.folder().unwrap().join("media");
    let media = || {
        let mut files = Vec::new();
        if media_dir.exists() {
            for entry in fs::read_dir(&media_dir).unwrap() {
                let entry = entry.unwrap();
                if entry.path().is_file() {
                    files.push((entry.file_name(), fs::read(entry.path()).unwrap()));
                }
            }
            files.sort_by(|a, b| a.0.cmp(&b.0));
        }
        files
    };
    let before = history(studio);
    let files = media();
    let message = operation(studio);
    assert!(message.contains("并轨到新音轨"), "{message}");
    assert_eq!(studio.project(), &project);
    assert_eq!(studio.statuses(), &statuses);
    assert_eq!(history(studio), before);
    assert!(media() == files, "rejected edit changed project media");
}

#[test]
fn same_track_replacement_never_erases_the_external_instrument_phrase() {
    let (mut song, _plugins, track, _) = native_song();
    for (start, end) in [(Tick(0), END), (Tick(76), Tick(77))] {
        assert_source_untouched(&mut song.studio, |s| {
            s.bounce_range_in_place(
                track,
                start,
                end,
                BounceTarget::ReplaceOnTrack,
                FreezeOptions::default()
                    .with_sample_rate(RATE)
                    .with_tail_seconds(0.0),
            )
            .unwrap_err()
            .to_string()
        });
    }
    print_phrase(&mut song, track);
}

#[test]
fn same_track_mixed_consolidation_keeps_the_instrument_and_audio_editable() {
    let (mut song, _plugins, track, clip) = native_song();
    let source = print_phrase(&mut song, track);
    let audio = ClipId(
        song.commit(Command::AddClip {
            track,
            asset: source.asset_id,
            start: Tick(77),
            source_offset: 725,
            source_frames: 1850,
        })
        .changes
        .created[0],
    );
    assert_source_untouched(&mut song.studio, |s| {
        let edit = s.consolidate_clips(&[clip, audio], None);
        assert!(!edit.changed, "{edit:?}");
        edit.message
            .expect("consolidation should suggest printing to a new track")
    });
    let edit = song.studio.consolidate_clips(&[audio], None);
    assert!(edit.changed && edit.message.is_none(), "{edit:?}");
    assert_eq!(
        song.studio.project().note_clip(clip).unwrap().notes().len(),
        4
    );
    let gap = song
        .studio
        .bounce_range_in_place(
            track,
            Tick(77),
            Tick(151),
            BounceTarget::ReplaceOnTrack,
            FreezeOptions::default()
                .with_sample_rate(RATE)
                .with_tail_seconds(0.0),
        )
        .unwrap();
    assert_eq!(gap.frames, 1850);
    assert!(gap.peak > 0.1);
    let mut notes: Vec<_> = song
        .studio
        .project()
        .track_note_clips(track)
        .flat_map(|c| {
            c.notes()
                .iter()
                .map(move |n| (c.start.0 + n.start.0, n.length.0, n.key))
        })
        .collect();
    notes.sort_unstable();
    assert_eq!(
        notes,
        [(29, 48, 60), (151, 76, 67), (211, 30, 72), (318, 72, 55)]
    );
}

#[test]
fn isolated_vst3_print_survives_reopening_and_master_export_without_the_plugin() {
    let (mut song, plugins, track, clip) = native_song();
    let original = song.studio.project().note_clip(clip).unwrap().clone();
    let folder = song.studio.folder().unwrap().to_path_buf();
    let bundle = plugins.join("TestSynth.vst3");
    let report = print_phrase(&mut song, track);
    assert!(song.studio.remove_external_plugin(SLOT));
    song.settle_audio();
    song.studio.request(Request::Save);
    song.idle();
    assert!(!song.studio.is_dirty());
    drop(plugins);
    assert!(!bundle.exists());

    song.studio = Studio::open_folder(&folder, Services::headless()).unwrap();
    assert!(song.studio.external_plugin_status(SLOT).is_none());
    assert_eq!(song.studio.project().note_clip(clip), Some(&original));
    let printed = &song.studio.project().clips()[&report.clip_id];
    assert_eq!(
        (printed.track, printed.asset),
        (report.target_track_id, report.asset_id)
    );
    assert_eq!(
        (printed.start, printed.source_offset, printed.source_frames),
        (Tick(0), 0, FRAMES as i64)
    );
    assert_eq!(
        song.studio.statuses().get(&report.asset_id),
        Some(&AssetStatus::Ok)
    );
    let asset = &song.studio.project().assets()[&report.asset_id];
    assert_eq!(asset.rel_path, report.rel_path);
    let store = AssetStore::new(folder, DEFAULT_BUDGET_BYTES);
    assert!(matches!(
        store.probe_asset(asset),
        AssetIntegrity::Ok { .. }
    ));
    export_master(&mut song);
}
