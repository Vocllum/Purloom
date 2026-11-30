use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use purloom_app::studio::{Services, Studio, StudioEvent};
use purloom_app::{AppAction, PlaybackState, ViewContext};
use purloom_core::{validate_project, ClipId, Command, History, NewNote, Tick, TrackId};
use purloom_interchange::SmfExportOptions;
use purloom_ui::timeline::{GridMode, Viewport};
use purloom_ui::views::ArrangementAction;
use purloom_ui::Modifiers;

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "purloom-m1-contracts-{label}-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn default_ctx() -> ViewContext {
    ViewContext {
        viewport: Viewport {
            left: 0.0,
            scale: 0.1,
        },
        grid: GridMode {
            adaptive: true,
            step: 960,
        },
        width_px: 1200.0,
        mac: false,
    }
}

#[test]
fn starter_project_creates_playable_tracks_devices_assets_and_silent_null_playback() {
    let dir = TempDir::new("starter-null");
    let mut studio = Studio::create_starter(dir.0.clone(), Services::null(Arc::new(|| {}))).unwrap();
    assert!(studio.is_open());
    assert!(!studio.is_dirty());
    assert_eq!(studio.project().tracks().len(), 4);
    assert_eq!(studio.project().note_clips().len(), 4);
    assert_eq!(studio.project().clips().len(), 4);
    assert!(dir.0.join("project.purloom").is_file());
    assert!(dir.0.join("media/kick.wav").is_file());
    assert!(dir.0.join("media/snare.wav").is_file());
    assert!(dir.0.join("media/bass-loop.wav").is_file());

    // Factory device insertion works on starter track
    let drums_id = studio.project().tracks()[0].id;
    let before_devs = studio.project().tracks()[0].devices.len();
    let added = studio.insert_factory_device("purloom.delay", drums_id, None);
    assert!(added.changed);
    assert_eq!(studio.project().tracks()[0].devices.len(), before_devs + 1);
    assert!(studio.undo().changed);
    assert_eq!(studio.project().tracks()[0].devices.len(), before_devs);

    // D25 silent playback advances transport, populates telemetry & real audio peaks with muted=true
    let play = studio.perform(AppAction::PlayStop, default_ctx());
    assert!(play.message.is_none());

    let started = Instant::now();
    let deadline = started + Duration::from_secs(3);
    let mut saw_running_with_peaks = false;
    while Instant::now() < deadline {
        studio.poll(started.elapsed().as_secs_f64());
        if let Some(audio) = studio.audio().cloned() {
            assert!(audio.muted, "D25 null backend must keep audio muted");
            let master_peaks = studio.take_peaks();
            let track_peaks = studio.track_peaks();
            let any_track_peak = track_peaks
                .iter()
                .any(|(_, lr)| lr[0] > 0.0 || lr[1] > 0.0);
            let any_master_peak = master_peaks[0] > 0.0 || master_peaks[1] > 0.0;
            if audio.state == PlaybackState::Running
                && audio.playing
                && studio.playhead_tick() > Tick(0)
                && audio.buffer_frames.is_some()
                && audio.latency_ms > 0.0
                && (any_track_peak || any_master_peak)
            {
                assert!(audio.cpu_pct >= 0.0);
                saw_running_with_peaks = true;
                break;
            }
        }
        thread::sleep(Duration::from_millis(15));
    }
    assert!(
        saw_running_with_peaks,
        "expected silent NullAudioBackend to advance playhead and produce real peaks & telemetry"
    );

    let _ = studio.perform(AppAction::StopOrHome, default_ctx());
}

#[test]
fn editor_unified_operations_handle_both_audio_and_note_clips() {
    let dir = TempDir::new("editor-unified");
    let mut studio = Studio::create_starter(dir.0.clone(), Services::headless()).unwrap();
    let audio_id = *studio.project().clips().keys().next().unwrap();
    let note_id = *studio.project().note_clips().keys().next().unwrap();
    let ctx = default_ctx();

    // Select note clip directly via Editor::apply (standalone, without Workbench)
    studio.apply(
        ArrangementAction::ClickClip {
            clip: note_id.0,
            modifiers: Modifiers::default(),
        },
        ctx,
    );
    assert_eq!(
        studio.editor().selection().note_clips.iter().copied().collect::<Vec<_>>(),
        vec![note_id]
    );
    assert!(studio.editor().selection().clips.is_empty());

    // Shift-click adds audio clip to unified selection
    studio.apply(
        ArrangementAction::ClickClip {
            clip: audio_id.0,
            modifiers: Modifiers {
                shift: true,
                ..Modifiers::default()
            },
        },
        ctx,
    );
    assert!(studio.editor().selection().clips.contains(&audio_id));
    assert!(studio.editor().selection().note_clips.contains(&note_id));

    // Split NoteClip cleanly at midpoint
    studio.apply(
        ArrangementAction::ClickClip {
            clip: note_id.0,
            modifiers: Modifiers::default(),
        },
        ctx,
    );
    let nc = studio.project().note_clip(note_id).unwrap();
    let mid = Tick(nc.start.0 + nc.length.0 / 2);
    studio.set_play_start(mid.0 as f64);
    let count_before = studio.project().note_clips().len();
    let split = studio.perform(AppAction::SplitAtPlayStart, ctx);
    assert!(split.changed);
    assert_eq!(studio.project().note_clips().len(), count_before + 1);
    assert_eq!(studio.editor().selection().note_clips.len(), 2);

    // Duplicate unified selection (both audio and note clips)
    studio.apply(
        ArrangementAction::ClickClip {
            clip: note_id.0,
            modifiers: Modifiers::default(),
        },
        ctx,
    );
    studio.apply(
        ArrangementAction::ClickClip {
            clip: audio_id.0,
            modifiers: Modifiers {
                shift: true,
                ..Modifiers::default()
            },
        },
        ctx,
    );
    let audio_before = studio.project().clips().len();
    let notes_before = studio.project().note_clips().len();
    let dup = studio.perform(AppAction::DuplicateSelection, ctx);
    assert!(dup.changed);
    assert_eq!(studio.project().clips().len(), audio_before + 1);
    assert_eq!(studio.project().note_clips().len(), notes_before + 1);

    // Delete duplicated selection (both audio and note clips)
    let del = studio.perform(AppAction::DeleteSelection, ctx);
    assert!(del.changed);
    assert_eq!(studio.project().clips().len(), audio_before);
    assert_eq!(studio.project().note_clips().len(), notes_before);
    assert!(!studio.editor().selection().has_clips());
    let _ = (ClipId(0), History::new(), NewNote { start: Tick(0), length: Tick(1), key: 60, velocity: 100 }, TrackId(0), validate_project);
}

#[test]
fn interchange_hydration_loads_dawproject_with_wav_assets_and_merges_midi_tracks() {
    let dir_src = TempDir::new("interchange-src");
    let dir_dst = TempDir::new("interchange-dst");
    let studio_src = Studio::create_starter(dir_src.0.clone(), Services::headless()).unwrap();

    let dawproj_path = dir_src.0.join("export.dawproject");
    studio_src.export_dawproject(&dawproj_path).unwrap();

    let smf_path = dir_src.0.join("export.mid");
    studio_src
        .export_smf(&smf_path, &SmfExportOptions::default())
        .unwrap();

    // Hydrate DAWproject into a fresh folder with embedded WAV asset materialization
    let (imported_proj, statuses, _) =
        Studio::import_dawproject_in_folder(&dawproj_path, &dir_dst.0).unwrap();
    assert!(!imported_proj.assets().is_empty());
    assert!(!imported_proj.clips().is_empty());
    assert!(!imported_proj.note_clips().is_empty());

    let mut studio = Studio::empty(Services::headless());
    studio.load_imported_project(imported_proj, statuses, dir_dst.0.clone(), "export.dawproject");
    assert!(studio.is_open());
    assert!(!studio.is_dirty());
    assert_eq!(studio.history().undo_len(), 0);
    assert!(!studio.project().clips().is_empty());
    assert!(studio
        .take_events()
        .iter()
        .any(|ev| matches!(ev, StudioEvent::Opened { .. })));

    // Merge SMF tracks into active studio with single-step undo/redo
    let (midi_proj, _) =
        Studio::import_smf(&smf_path, &purloom_interchange::SmfImportOptions::default()).unwrap();
    let tracks_before = studio.project().tracks().len();
    let notes_before = studio.project().note_clips().len();
    let merged = studio.import_midi_tracks(&midi_proj, Tick(3_840));
    assert!(merged.changed);
    assert!(studio.project().tracks().len() > tracks_before);
    assert!(studio.project().note_clips().len() > notes_before);
    assert!(studio
        .project()
        .note_clips()
        .values()
        .any(|nc| nc.start >= Tick(3_840)));

    assert!(studio.undo().changed);
    assert_eq!(studio.project().tracks().len(), tracks_before);
    assert_eq!(studio.project().note_clips().len(), notes_before);

    assert!(studio.redo().changed);
    assert!(studio.project().tracks().len() > tracks_before);
    let _ = Command::Batch(Vec::new());
}
