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
use purloom_plugin_host::{
    resolve_worker_binary, PluginDescriptor, PluginFormat, PluginOpaqueState, SupervisorConfig,
};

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
    assert_phrase_at_gain(path, format, 0.5);
}

fn assert_phrase_at_gain(path: &Path, format: SampleFormat, gain: f32) {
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
        let value = gain * weighted_velocity as f32 / (127.0 * 128.0);
        assert!(
            (pair[0] - value).abs() <= 2.0 / 8388608.0
                && (pair[1] + value).abs() <= 2.0 / 8388608.0,
            "{path:?} frame {frame}: got {pair:?}, expected ±{value}"
        );
    }
}

fn export_master(song: &mut HeadlessStudio) {
    export_master_at_gain(song, 0.5, ExportRange::Arrangement);
}

fn export_master_at_gain(song: &mut HeadlessStudio, gain: f32, range: ExportRange) {
    let output = song.temp.join("reopened.wav");
    let result = song.studio.start_export(ExportRequest {
        output: output.clone(),
        engine_rate: RATE,
        rate: ExportRate::Hz(RATE),
        format: OutputFormat::Pcm24,
        dither: Some(Dither::None),
        range,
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
    assert_phrase_at_gain(&output, SampleFormat::Int24, gain);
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

fn synth_descriptor(song: &mut HeadlessStudio, plugins: &TempDir) -> PluginDescriptor {
    let [desc]: [PluginDescriptor; 1] = song
        .studio
        .scan_external_plugins(&[plugins.path().to_path_buf()])
        .try_into()
        .unwrap();
    assert_eq!(desc.path, plugins.join("TestSynth.vst3"));
    desc
}

fn native_preset(desc: &PluginDescriptor, gain: f32, revision: u64) -> PluginOpaqueState {
    use purloom_plugin_host::{
        ParamChange, PluginWorkerSupervisor, Vst3StateEnvelope, WorkerPluginSpec,
    };

    let mut worker = PluginWorkerSupervisor::spawn(
        SupervisorConfig::default()
            .with_worker_binary(resolve_worker_binary(None).unwrap())
            .with_audio_format(RATE, 64)
            .with_process_timeout(Duration::from_secs(5)),
        WorkerPluginSpec::Vst3 {
            path: desc.path.clone(),
            stable_id: desc.stable_id.clone(),
        },
    )
    .unwrap();
    let result = worker.process_stereo_block(
        &[0.0; 128],
        &mut [0.0; 128],
        &[ParamChange {
            sample_offset: 0,
            param_id: 0,
            value: gain.into(),
        }],
    );
    assert_eq!(result.fault, None);
    let bytes = worker.save_state().unwrap();
    let state = Vst3StateEnvelope::decode(&bytes).unwrap();
    assert_eq!(&state.component_state[4..8], &gain.to_le_bytes());
    assert_eq!(&state.controller_state[..4], b"TCTR");
    PluginOpaqueState::new(desc.format, &desc.stable_id, &desc.version, bytes, revision)
}

fn refuse_untrusted_restore(song: &mut HeadlessStudio, track: TrackId, desc: PluginDescriptor) {
    let project = song.studio.project().snapshot();
    song.events();
    if song
        .studio
        .request_saved_insert_restore(track, desc)
        .is_ok()
    {
        song.until("refuse untrusted plugin", |s| !s.insert_job_pending());
        assert_insert_warning(song);
    }
    assert!(!song.studio.insert_job_pending());
    assert!(!song.studio.saved_insert_connected(track));
    assert!(song.studio.external_plugin_status(SLOT).is_none());
    assert_eq!(song.studio.project(), &project);
    assert!(!song.studio.is_dirty());
}

fn assert_insert_warning(song: &mut HeadlessStudio) {
    use purloom_app::studio::NoticeKind;
    let events = song.events();
    let warned = events.iter().any(|e| {
        matches!(
            e,
            StudioEvent::Notice {
                kind: NoticeKind::Warning | NoticeKind::Error,
                text,
            } if !text.is_empty()
        )
    });
    assert!(warned, "{events:?}");
}

#[test]
fn saved_insert_requires_a_local_scan_then_restores_the_audible_native_preset() {
    let (mut song, plugins, track, clip) = native_song();
    let desc = synth_descriptor(&mut song, &plugins);
    let folder = song.studio.folder().unwrap().to_path_buf();
    let original = song.studio.project().note_clip(clip).unwrap().clone();
    let gain = 0.375;
    let applied = native_preset(&desc, gain, 7);
    song.studio
        .save_external_plugin_state(SLOT, applied.clone());
    song.studio.recover_external_plugin(SLOT).unwrap();
    song.settle_audio();
    let queued = native_preset(&desc, 0.625, 8);
    song.studio.save_external_plugin_state(SLOT, queued);
    assert!(song.studio.project().saved_insert(track).is_none());
    let history = song.studio.history().undo_len();
    song.studio.request_insert_snapshot(SLOT).unwrap();
    assert!(song.studio.insert_job_pending());
    assert!(song.studio.project().saved_insert(track).is_none());
    song.until("snapshot live VST3", |s| !s.insert_job_pending());
    assert!(
        song.studio.saved_insert_connected(track),
        "{:?}",
        song.events()
    );
    let saved = song.studio.project().saved_insert(track).unwrap().clone();
    assert_eq!(saved.slot_id, SLOT);
    assert_eq!(saved.format, purloom_core::SavedInsertFormat::Vst3);
    assert_eq!(saved.stable_id, desc.stable_id);
    assert_eq!(saved.version, desc.version);
    assert_eq!(saved.state.as_ref(), applied.verified_bytes().unwrap());
    assert_eq!(saved.state_hash, applied.blake3_hash);
    assert_eq!(song.studio.history().undo_len(), history + 1);
    song.studio.request(Request::Save);
    song.idle();
    assert!(!song.studio.is_dirty());
    drop(song.studio);
    drop(song.playback.borrow_mut().take());
    let trace = plugins.join("test_synth_vst3.rs.trace");
    fs::write(&trace, "").unwrap();
    song.studio = Studio::open_folder(&folder, Services::headless()).unwrap();
    song.idle();
    assert_eq!(song.studio.project().saved_insert(track), Some(&saved));
    assert_eq!(song.studio.project().note_clip(clip), Some(&original));
    assert!(!song.studio.saved_insert_connected(track));
    assert!(song.studio.external_plugin_status(SLOT).is_none());
    assert!(!song.studio.insert_job_pending());

    let outputs = song.temp.join("blocked");
    fs::create_dir(&outputs).unwrap();
    let refused = song.studio.start_export(ExportRequest {
        output: outputs.join("unresolved.wav"),
        engine_rate: RATE,
        rate: ExportRate::Hz(RATE),
        format: OutputFormat::Pcm24,
        dither: Some(Dither::None),
        range: ExportRange::Arrangement,
    });
    assert!(refused.message.is_some(), "{refused:?}");
    assert!(song.studio.export_progress().is_none());
    assert_eq!(fs::read_dir(&outputs).unwrap().count(), 0);
    song.studio.configure_plugin_worker(
        SupervisorConfig::default()
            .with_worker_binary(resolve_worker_binary(None).unwrap())
            .with_process_timeout(Duration::from_secs(5)),
    );
    refuse_untrusted_restore(&mut song, track, desc);
    assert_eq!(fs::read_to_string(&trace).unwrap(), "");
    let verified = synth_descriptor(&mut song, &plugins);
    let mut wrong = verified.clone();
    wrong.stable_id.push_str(".wrong");
    refuse_untrusted_restore(&mut song, track, wrong);
    let mut wrong = verified.clone();
    wrong.version.push_str(".wrong");
    refuse_untrusted_restore(&mut song, track, wrong);
    let mut wrong = verified.clone();
    wrong.path = plugins.join("unscanned.vst3");
    refuse_untrusted_restore(&mut song, track, wrong);
    let history = song.studio.history().undo_len();
    song.studio
        .request_saved_insert_restore(track, verified)
        .unwrap();
    assert!(song.studio.insert_job_pending());
    assert!(!song.studio.saved_insert_connected(track));
    song.until("restore native VST3", |s| !s.insert_job_pending());
    assert!(
        song.studio.saved_insert_connected(track),
        "{:?}",
        song.events()
    );
    assert_eq!(
        song.studio.external_plugin_status(SLOT),
        Some(purloom_plugin_host::PluginStatus::Ready)
    );
    assert!(fs::read_to_string(&trace).unwrap().contains("processing"));
    assert_eq!(song.studio.project().saved_insert(track), Some(&saved));
    assert_eq!(song.studio.history().undo_len(), history);
    assert!(!song.studio.is_dirty());
    let generation = song.studio.external_plugin_generation(SLOT).unwrap();
    let (fence, restores) = song.studio.recover_external_plugin(SLOT).unwrap();
    assert_eq!(fence.worker_generation, generation.next());
    assert_eq!(restores.len(), 1, "worker restart lost the project state");
    assert!(song.studio.saved_insert_connected(track));
    assert_eq!(song.studio.history().undo_len(), history);
    export_master_at_gain(&mut song, gain, ExportRange::Ticks(Tick(0)..END));
}

#[test]
fn saved_insert_rejects_a_stale_snapshot_even_if_undo_restores_the_track_id() {
    let (mut song, _plugins, track, clip) = native_song();
    let history = song.studio.history().undo_len();
    song.studio.request_insert_snapshot(SLOT).unwrap();
    assert!(song.studio.insert_job_pending());
    assert!(song.studio.remove_tracks(&[track]).changed);
    assert!(song.studio.project().track(track).is_none());
    assert!(song.studio.undo().changed);
    song.until("reject snapshot after delete and undo", |s| {
        !s.insert_job_pending()
    });
    assert!(song.studio.project().note_clip(clip).is_some());
    assert!(song.studio.project().saved_insert(track).is_none());
    assert!(!song.studio.saved_insert_connected(track));
    assert!(song.studio.external_plugin_status(SLOT).is_none());
    assert_eq!(song.studio.history().undo_len(), history);
    assert!(song.studio.can_redo());
}

#[test]
fn saved_insert_snapshot_failure_leaves_the_last_good_preset_and_history_intact() {
    let (mut song, plugins, track, _) = native_song();
    let desc = synth_descriptor(&mut song, &plugins);
    let preset = native_preset(&desc, 0.75, 7);
    song.studio.save_external_plugin_state(SLOT, preset);
    song.studio.recover_external_plugin(SLOT).unwrap();
    song.studio.request_insert_snapshot(SLOT).unwrap();
    song.until("first native snapshot", |s| !s.insert_job_pending());
    assert!(song.studio.project().saved_insert(track).is_some());
    let project = song.studio.project().snapshot();
    let history = song.studio.history().undo_len();
    let revision = song.studio.revision();
    fs::write(
        plugins.join("test_synth_vst3.rs.fault"),
        "get-component-state",
    )
    .unwrap();
    song.events();
    song.studio.request_insert_snapshot(SLOT).unwrap();
    assert!(song.studio.insert_job_pending());
    song.until("refused native snapshot", |s| !s.insert_job_pending());
    assert_insert_warning(&mut song);
    assert_eq!(song.studio.project(), &project);
    assert_eq!(song.studio.history().undo_len(), history);
    assert_eq!(song.studio.revision(), revision);
    assert!(song.studio.saved_insert_connected(track));
}

#[test]
fn saved_insert_capture_does_not_let_a_save_publish_an_outdated_project() {
    let (mut song, _plugins, track, _) = native_song();
    let dest = song.temp.join("stale");
    let original = song.studio.folder().unwrap().to_path_buf();
    song.studio.request_insert_snapshot(SLOT).unwrap();
    let save = song.studio.request(Request::Save);
    assert!(save.message.is_some_and(|m| m.contains("插件")));
    assert!(!song.studio.jobs().saving);
    assert!(song.studio.save_as(dest.clone()).is_err());
    assert!(!dest.exists());
    assert_eq!(song.studio.folder().unwrap(), original);
    song.until("await explicit capture", |s| !s.insert_job_pending());
    assert!(song.studio.saved_insert_connected(track));
    assert!(song.studio.is_dirty());
    song.studio.save_as(dest.clone()).unwrap();
    let opened = Studio::open_folder(&dest, Services::headless()).unwrap();
    assert_eq!(
        opened.project().saved_insert(track),
        song.studio.project().saved_insert(track)
    );
}

#[test]
fn saved_insert_reload_without_scan_authority_preserves_the_current_worker() {
    let (mut song, _plugins, track, _) = native_song();
    song.studio.request_insert_snapshot(SLOT).unwrap();
    song.until("capture before scan revoked", |s| !s.insert_job_pending());
    assert!(song.studio.saved_insert_connected(track));
    let generation = song.studio.external_plugin_generation(SLOT);
    assert!(song.studio.scan_external_plugins(&[]).is_empty());
    assert!(
        song.studio.recover_external_plugin(SLOT).is_err(),
        "reload must not bypass the project pin"
    );
    assert_eq!(song.studio.external_plugin_generation(SLOT), generation);
    assert!(song.studio.saved_insert_connected(track));
}

#[test]
fn saved_insert_capture_is_cancelled_by_a_play_stop_pair_between_polls() {
    use purloom_app::legacy_domain::timeline::{GridMode, Viewport};
    use purloom_app::{AppAction, ViewContext};
    let (mut song, _plugins, track, _) = native_song();
    let context = ViewContext {
        viewport: Viewport {
            left: 0.0,
            scale: 4.0,
        },
        width_px: 1200.0,
        grid: GridMode {
            adaptive: false,
            step: 15,
        },
        mac: false,
    };
    let revision = song.studio.revision();
    song.studio.request_insert_snapshot(SLOT).unwrap();
    for _ in 0..2 {
        assert!(song
            .studio
            .perform(AppAction::PlayStop, context)
            .message
            .is_none());
    }
    assert_eq!(song.studio.revision(), revision);
    song.until("reject stale capture after transport", |s| {
        !s.insert_job_pending()
    });
    assert!(song.studio.project().saved_insert(track).is_none());
    assert_eq!(song.studio.revision(), revision);
}

#[test]
fn saved_insert_v2_scanned_vst3_instrument_round_trips_through_extensions() {
    use purloom_app::{v2_app::V2SettingsRuntime, QueuedV2Dialogs, V2Controller};
    use purloom_features::{
        dialogs_settings::{
            layout_settings_modal, ClapRowAction, SettingsTab, ID_SETTINGS_CLAP_RESCAN,
            ID_SETTINGS_INSERT_RESTORE, ID_SETTINGS_INSERT_SNAPSHOT,
        },
        V2Action,
    };
    use purloom_gfx::Rect;
    use purloom_plugin_host::Vst3StateEnvelope;

    fn settle(app: &mut V2Controller) {
        let start = std::time::Instant::now();
        loop {
            app.poll_and_sync(start.elapsed().as_secs_f64());
            if !app.vm().settings.scan_pending
                && !app.studio().insert_job_pending()
                && !app.studio().jobs().saving
            {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(15),
                "{:?}",
                app.notices()
            );
            std::thread::yield_now();
        }
    }

    fn click(
        app: &mut V2Controller,
        id: Option<purloom_ui_core::WidgetId>,
        expected: V2Action,
        t: f64,
    ) {
        use purloom_ui_core::{InputEvent, Modifiers, PointerButton, Sense};
        let _ = app.step_logical(1280, 860, 1., 0.016, &[], t);
        let hits = app.workbench().hit_stack();
        let rect = if let Some(key) = id {
            hits.get(key).expect("visible settings control").rect
        } else {
            let layout = layout_settings_modal(
                Rect::new(0., 0., 1280., 860.),
                &app.workbench().settings_state,
                &app.vm().settings,
            );
            layout.clap_rows[0]
                .action_rect
                .expect("visible insert button")
        };
        let pos = rect.center();
        let hit = hits.hit(pos, Sense::CLICK).expect("target is clickable");
        if let Some(key) = id {
            assert_eq!(hit.id, key);
        }
        let button = PointerButton::Primary;
        let events = [
            InputEvent::PointerMove {
                pos,
                time: t + 0.01,
            },
            InputEvent::PointerDown {
                pos,
                button,
                mods: Modifiers::default(),
                time: t + 0.02,
            },
            InputEvent::PointerUp {
                pos,
                button,
                time: t + 0.04,
            },
        ];
        let out = app.step_logical(1280, 860, 1., 0.016, &events, t + 0.05);
        assert_eq!(out.frame.actions, [expected]);
    }

    let plugins = TempDir::new("vst3-extensions");
    let bundle = build_synth(plugins.path());
    let mut song = HeadlessStudio::new("vst3-settings", RATE);
    let folder = song.temp.join("song");
    song.studio.request(Request::New {
        folder: folder.clone(),
    });
    song.idle();
    let (track, _) = write_phrase(&mut song);
    song.studio.request(Request::Save);
    song.idle();
    drop(song.studio);
    drop(song.playback.borrow_mut().take());

    let open = || {
        let mut studio = Studio::open_folder(&folder, Services::headless()).unwrap();
        studio.configure_plugin_worker(
            SupervisorConfig::default()
                .with_worker_binary(resolve_worker_binary(None).unwrap())
                .with_process_timeout(Duration::from_secs(5)),
        );
        let mut app = V2Controller::new(studio, None, true, Box::<QueuedV2Dialogs>::default());
        let mut rt = V2SettingsRuntime::in_memory();
        rt.profile.autosave_enabled = false;
        rt.profile.auto_recovery_enabled = false;
        rt.profile.include_default_clap_paths = false;
        rt.profile.clap_search_paths = vec![plugins.path().to_owned()];
        app.set_settings_runtime(rt);
        app.dispatch_actions(&[
            V2Action::SelectTrack(track.0),
            V2Action::OpenSettings(SettingsTab::Extensions),
        ]);
        settle(&mut app);
        assert!(!app.vm().settings.include_default_clap_paths);
        assert!(app.studio().external_plugin_slot_latencies().is_empty());
        click(
            &mut app,
            Some(ID_SETTINGS_CLAP_RESCAN),
            V2Action::RescanClapPlugins,
            0.25,
        );
        settle(&mut app);
        app
    };
    let mut app = open();
    let vm = &app.vm().settings;
    let [row] = vm.clap_plugins.as_slice() else {
        panic!("{:?} {:?}", vm.clap_plugins, app.notices());
    };
    assert!(row.is_vst3 && row.slot_id.is_none());
    assert_eq!(row.path, bundle.to_str().unwrap());
    let uid = row.stable_id.clone();
    let ticket = row.insert.unwrap();
    assert_eq!(ticket.track, track.0);
    let layout = layout_settings_modal(
        Rect::new(0., 0., 1280., 860.),
        &app.workbench().settings_state,
        vm,
    );
    assert_eq!(
        layout.clap_rows[0].action_kind,
        ClapRowAction::Insert(ticket)
    );
    assert!(layout.clap_rows[0].action_rect.is_some());

    click(&mut app, None, V2Action::InsertScannedPlugin(ticket), 1.);
    settle(&mut app);
    let card = app.vm().settings.selected_insert.as_ref().unwrap();
    assert!(card.connected && card.can_snapshot && !card.saved);
    let slot_id = card.slot_id;
    let hosted = &app.vm().settings.clap_plugins[0];
    assert!(hosted.is_vst3 && hosted.slot_id == Some(slot_id) && hosted.insert.is_none());
    assert!(app
        .poll_hosted_clap_slots(&V2SettingsRuntime::in_memory())
        .is_empty());

    click(
        &mut app,
        Some(ID_SETTINGS_INSERT_SNAPSHOT.child(track.0).child(slot_id)),
        V2Action::SnapshotExternalInsert {
            track: track.0,
            slot_id,
        },
        2.,
    );
    settle(&mut app);
    let saved = app.studio().project().saved_insert(track).unwrap().clone();
    assert_eq!(saved.format, purloom_core::SavedInsertFormat::Vst3);
    assert_eq!(saved.stable_id, uid);
    let envelope = Vst3StateEnvelope::decode(&saved.state).unwrap();
    assert_eq!(&envelope.component_state[..4], b"TSYN");
    assert_eq!(&envelope.controller_state[..4], b"TCTR");
    app.workbench_mut().close_dialog();
    app.dispatch_actions(&[V2Action::Save]);
    settle(&mut app);
    assert!(!app.studio().is_dirty());
    drop(app);

    let mut app = open();
    assert_eq!(app.studio().project().saved_insert(track), Some(&saved));
    assert!(app.studio().external_plugin_monitor(slot_id).is_none());
    click(
        &mut app,
        Some(ID_SETTINGS_INSERT_RESTORE.child(track.0).child(slot_id)),
        V2Action::RestoreSavedInsert {
            track: track.0,
            slot_id,
        },
        2.,
    );
    settle(&mut app);
    assert!(
        app.studio().saved_insert_connected(track),
        "{:?}",
        app.notices()
    );
    song.studio = std::mem::replace(app.studio_mut(), Studio::empty(Services::headless()));
    export_master_at_gain(&mut song, 0.5, ExportRange::Ticks(Tick(0)..END));
}
