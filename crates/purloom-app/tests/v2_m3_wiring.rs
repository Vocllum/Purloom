use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use purloom_app::lifecycle::Choice;
use purloom_app::studio::Services;
use purloom_app::{QueuedV2Dialogs, V2HeadlessApp};
use purloom_audio_io::{encode_wav, Dither, OutputFormat};
use purloom_core::{Addr, ClipId, DeviceId, ParamKey, Tick, TrackId};
use purloom_features::{BrowserCategory, ControlPhase, TrackKindVm, V2Action, ViewMode};
use purloom_ui_core::{BottomTab, PeekTarget, ThemeId};

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "purloom-v2-m3-{label}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn child(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn null_services() -> Services {
    Services::null(Arc::new(|| {}))
}

fn pump_until(
    app: &mut V2HeadlessApp,
    timeout: Duration,
    mut pred: impl FnMut(&mut V2HeadlessApp) -> bool,
) -> bool {
    let start = Instant::now();
    let deadline = start + timeout;
    while Instant::now() < deadline {
        app.poll_and_sync(start.elapsed().as_secs_f64());
        if pred(app) {
            return true;
        }
        thread::sleep(Duration::from_millis(15));
    }
    false
}

fn write_test_wav(path: &Path) {
    let rate = 48_000_u32;
    let frames = 12_000_usize;
    let mut samples = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let t = i as f32 / rate as f32;
        let s = (t * 440.0 * std::f32::consts::TAU).sin() * 0.4;
        samples.push(s);
        samples.push(s);
    }
    let bytes = encode_wav(&samples, 2, rate, OutputFormat::Pcm16, Dither::None).unwrap();
    fs::write(path, bytes).unwrap();
}

#[test]
fn interchange_controller_only_midi_does_not_announce_an_import() {
    let dir = TempDir::new("cc-only");
    let path = dir.child("volume.mid");
    fs::write(&path, b"MThd\x00\x00\x00\x06\x00\x00\x00\x01\x03\xc0MTrk\x00\x00\x00\x08\x00\xb0\x07\x64\x00\xff\x2f\x00").unwrap();
    let mut app = V2HeadlessApp::new_starter(null_services()).unwrap();
    let before = app.studio().revision();
    app.dispatch_actions(&[V2Action::ImportMidi { path: Some(path) }]);
    assert_eq!(app.studio().revision(), before);
    assert!(!app.studio().is_dirty());
    let toast = &app.workbench().active_toast().unwrap().message;
    assert!(
        toast.contains("未导入") && toast.contains("音符"),
        "{toast}"
    );
}

#[test]
fn interchange_export_notice_reports_missing_audio_in_the_archive() {
    let dir = TempDir::new("archive-audio");
    let mut app = V2HeadlessApp::new_starter(null_services()).unwrap();
    let studio = app.studio();
    let asset = studio.project().assets().values().next().unwrap();
    let audio = studio.folder().unwrap().join(&asset.rel_path);
    fs::rename(&audio, dir.child("unavailable.wav")).unwrap();
    let path = dir.child("mix.dawproject");
    app.dispatch_actions(&[V2Action::ExportDawproject {
        path: Some(path.clone()),
    }]);
    assert!(path.is_file());
    let toast = &app.workbench().active_toast().unwrap().message;
    assert!(
        toast.contains("已导出 DAWproject")
            && toast.contains("警告 1")
            && toast.contains("音频")
            && toast.contains("mix.dawproject"),
        "{toast}"
    );
}

#[test]
fn interchange_midi_insert_discloses_ignored_tempo_and_meter_without_changing_the_song() {
    let dir = TempDir::new("midi-map");
    let path = dir.child("piano.mid");
    let mut bytes = b"MThd\x00\x00\x00\x06\x00\x00\x00\x01\x03\xc0MTrk".to_vec();
    let track = b"\x00\xff\x51\x03\x09\x27\xc0\x00\xff\x58\x04\x03\x02\x18\x08\x00\x90\x3c\x64\x87\x40\x80\x3c\x00\x00\xff\x2f\x00";
    bytes.extend((track.len() as u32).to_be_bytes());
    bytes.extend(track);
    fs::write(&path, bytes).unwrap();
    let mut app = V2HeadlessApp::new_starter(null_services()).unwrap();
    let before = app.studio().project();
    let (tempo, meter, clips) = (
        before.tempo_map().clone(),
        before.meter_map().clone(),
        before.note_clips().len(),
    );
    app.dispatch_actions(&[V2Action::ImportMidi { path: Some(path) }]);
    let project = app.studio().project();
    assert_eq!(project.note_clips().len(), clips + 1);
    assert_eq!(project.tempo_map(), &tempo);
    assert_eq!(project.meter_map(), &meter);
    let toast = &app
        .workbench()
        .active_toast()
        .expect("missing import report")
        .message;
    assert!(
        toast.contains("速度") && toast.contains("拍号") && toast.contains("已丢弃 2"),
        "{toast}"
    );
}

#[test]
fn interchange_archive_gets_a_fresh_recovery_slot_until_saved() {
    let dir = TempDir::new("archive-recovery");
    let root = dir.child("unsaved-recovery");
    let archive = dir.child("song.dawproject");
    let mut app = V2HeadlessApp::new_starter(null_services()).unwrap();
    app.controller_mut()
        .enable_unsaved_recovery_in(root.clone());
    app.dispatch_actions(&[V2Action::ExportDawproject {
        path: Some(archive.clone()),
    }]);
    let original = app.studio().recovery_folder_override().unwrap().to_owned();
    app.dispatch_actions(&[V2Action::ImportDawproject {
        path: Some(archive),
    }]);
    let slot = app
        .studio()
        .recovery_folder_override()
        .expect("imported document needs a recovery slot")
        .to_owned();
    assert!(slot.starts_with(&root));
    assert_ne!(slot, original);
    assert!(pump_until(&mut app, Duration::from_secs(5), |a| matches!(
        a.controller().probe_crash_recovery(&slot),
        purloom_app::studio::RecoveryProbe::Available(_)
    )));
    app.dispatch_actions(&[V2Action::SaveAs {
        folder: Some(dir.child("saved")),
    }]);
    assert!(!app.studio().is_dirty());
    assert!(!slot.exists());
}

#[test]
fn starter_launch_is_open_editable_dynamic() {
    let mut app = V2HeadlessApp::new_starter(null_services()).unwrap();
    assert!(app.studio().is_open());
    assert!(!app.studio().is_dirty());
    assert!(!app.vm().project_title.is_empty());
    assert_eq!(app.vm().tracks.len(), 4);
    assert_eq!(app.vm().clips.len(), 8);

    // Wait for waveforms to populate audio clip peaks
    let peaks_ready = pump_until(&mut app, Duration::from_secs(3), |a| {
        a.vm()
            .clips
            .iter()
            .filter(|c| c.kind == purloom_features::ClipKindVm::Audio)
            .all(|c| !c.peaks.is_empty())
    });
    assert!(
        peaks_ready,
        "expected starter audio clips to receive waveform peaks"
    );

    // Select Keys (MIDI track with 4 devices) vs Kick Audio (Audio track with 0 devices)
    let keys_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Keys")
        .unwrap()
        .id;
    let kick_audio_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Kick Audio")
        .unwrap()
        .id;

    app.dispatch_actions(&[V2Action::SelectTrack(keys_id)]);
    assert_eq!(app.vm().selected_track_id, keys_id);
    assert_eq!(app.vm().devices.len(), 4);
    assert!(!app.vm().midi_notes.is_empty());

    // Enriched DeviceParamVm metadata comes from device_params::registry()
    let eq_dev = app
        .vm()
        .devices
        .iter()
        .find(|d| d.name.contains("Peak"))
        .expect("Keys has Peak EQ");
    assert!(!eq_dev.params.is_empty());
    assert!(eq_dev
        .params
        .iter()
        .any(|p| p.unit == "Hz" || p.unit == "dB"));
    assert!(eq_dev.params.iter().any(|p| p.max > 1.0 || p.min < 0.0));

    // Switch to Kick Audio -> Devices and MIDI notes clear immediately!
    app.dispatch_actions(&[V2Action::SelectTrack(kick_audio_id)]);
    assert_eq!(app.vm().selected_track_id, kick_audio_id);
    assert!(app.vm().devices.is_empty());
    assert!(app.vm().midi_notes.is_empty());
}

#[test]
fn track_clip_note_device_browser_and_window_actions_all_mutate_and_sync() {
    let mut app = V2HeadlessApp::new_starter(null_services()).unwrap();

    // 1. Track add, mute, solo, arm, fold, auto, gain, pan, delete
    let init_tracks = app.vm().tracks.len();
    app.dispatch_actions(&[V2Action::AddTrack {
        kind: TrackKindVm::Midi,
        name: Some("Lead Synth".to_owned()),
    }]);
    assert_eq!(app.vm().tracks.len(), init_tracks + 1);
    let lead_id = app.vm().selected_track_id;
    assert_eq!(app.vm().selected_track().unwrap().name, "Lead Synth");

    app.dispatch_actions(&[
        V2Action::ToggleTrackMute(lead_id),
        V2Action::ToggleTrackSolo(lead_id),
        V2Action::ToggleTrackArm(lead_id),
        V2Action::ToggleGroupFold(lead_id),
        V2Action::ToggleTrackAutomation(lead_id),
        V2Action::SetTrackGainDb {
            track_id: lead_id,
            db: -6.0,
            phase: ControlPhase::End,
        },
        V2Action::SetTrackPan {
            track_id: lead_id,
            pan: -0.5,
            phase: ControlPhase::End,
        },
    ]);
    let lead_vm = app.vm().selected_track().unwrap();
    assert!(lead_vm.mute);
    assert!(lead_vm.solo);
    assert!(lead_vm.arm);
    assert!(lead_vm.folded);
    assert!(lead_vm.auto_open);
    assert!((lead_vm.gain_db - -6.0).abs() < 0.25);
    assert!((lead_vm.pan - -0.5).abs() < 1e-4);

    // Delete added track
    app.dispatch_actions(&[V2Action::DeleteSelectedTrack]);
    assert_eq!(app.vm().tracks.len(), init_tracks);

    // 2. Clip ops on BOTH Audio Clip and MIDI NoteClip (Select, Move, Split, Duplicate, Delete, Dock, Peek)
    let audio_clip_id = app
        .vm()
        .clips
        .iter()
        .find(|c| c.kind == purloom_features::ClipKindVm::Audio)
        .unwrap()
        .id;
    let midi_clip_id = app
        .vm()
        .clips
        .iter()
        .find(|c| c.kind == purloom_features::ClipKindVm::Midi)
        .unwrap()
        .id;

    // Split MIDI NoteClip at midpoint
    let nc = app
        .studio()
        .project()
        .note_clip(ClipId(midi_clip_id))
        .unwrap();
    let mid_tick = (nc.start.0 + nc.length.0 / 2) as f64;
    let nc_count_before = app.studio().project().note_clips().len();
    app.dispatch_actions(&[
        V2Action::SelectClip(midi_clip_id),
        V2Action::SetPlayheadTick(mid_tick),
        V2Action::SplitSelectedClip,
    ]);
    assert_eq!(
        app.studio().project().note_clips().len(),
        nc_count_before + 1
    );

    // Split Audio Clip at midpoint
    let ac = *app
        .studio()
        .project()
        .clips()
        .get(&ClipId(audio_clip_id))
        .unwrap();
    let ac_end = app
        .studio()
        .project()
        .clip_end(ClipId(audio_clip_id))
        .unwrap();
    let ac_mid = (ac.start.0 + (ac_end.0 - ac.start.0) / 2) as f64;
    let ac_count_before = app.studio().project().clips().len();
    app.dispatch_actions(&[
        V2Action::SelectClip(audio_clip_id),
        V2Action::SetPlayheadTick(ac_mid),
        V2Action::SplitSelectedClip,
    ]);
    assert_eq!(app.studio().project().clips().len(), ac_count_before + 1);

    // Duplicate & Delete selected audio clip + OpenClipInDock + OpenClipPeek
    app.dispatch_actions(&[
        V2Action::SelectClip(audio_clip_id),
        V2Action::DuplicateSelectedClip,
    ]);
    let dup_id = app.vm().selected_clip_id;
    assert_ne!(dup_id, audio_clip_id);
    assert_eq!(app.studio().project().clips().len(), ac_count_before + 2);

    app.dispatch_actions(&[V2Action::OpenClipInDock(dup_id)]);
    assert!(app.workbench().workspace.bottom_open);
    assert_eq!(app.workbench().workspace.bottom_tab, BottomTab::Clip);

    app.dispatch_actions(&[V2Action::OpenClipPeek(dup_id)]);
    assert!(app
        .workbench()
        .workspace
        .peeks
        .iter()
        .any(|p| p.target == PeekTarget::Clip(dup_id)));

    app.dispatch_actions(&[V2Action::DeleteSelectedClip]);
    assert_eq!(app.studio().project().clips().len(), ac_count_before + 1);

    // Comping actions: BounceCompNewClip on Kick Audio + FlattenComp graceful error without take lanes
    let kick_audio_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Kick Audio")
        .unwrap()
        .id;
    let tracks_before_bounce = app.vm().tracks.len();
    app.dispatch_actions(&[
        V2Action::SelectTrack(kick_audio_id),
        V2Action::BounceCompNewClip,
    ]);
    assert_eq!(app.vm().tracks.len(), tracks_before_bounce + 1);
    app.dispatch_actions(&[V2Action::FlattenComp]);
    assert!(app.last_error().is_some());

    // 3. Piano Roll Note ops (AddNote, EditNote, SetNoteVelocity, RemoveNote)
    app.dispatch_actions(&[V2Action::SelectClip(midi_clip_id)]);
    let notes_before = app.vm().midi_notes.len();
    app.dispatch_actions(&[V2Action::AddNote {
        clip_id: midi_clip_id,
        start_tick: 120,
        length_ticks: 480,
        key: 72,
        velocity: 110,
    }]);
    assert_eq!(app.vm().midi_notes.len(), notes_before + 1);
    let added_note_id = app
        .studio()
        .project()
        .note_clip(ClipId(midi_clip_id))
        .unwrap()
        .notes()
        .iter()
        .find(|n| n.key == 72 && n.start == Tick(120))
        .unwrap()
        .id
        .0;

    app.dispatch_actions(&[
        V2Action::EditNote {
            clip_id: midi_clip_id,
            note_id: added_note_id,
            start_tick: 240,
            length_ticks: 960,
            key: 74,
            phase: ControlPhase::End,
        },
        V2Action::SetNoteVelocity {
            clip_id: midi_clip_id,
            note_id: added_note_id,
            velocity: 64,
            phase: ControlPhase::End,
        },
    ]);
    let edited = app
        .studio()
        .project()
        .note_clip(ClipId(midi_clip_id))
        .unwrap()
        .notes()
        .iter()
        .find(|n| n.id.0 == added_note_id)
        .unwrap();
    assert_eq!(edited.start, Tick(240));
    assert_eq!(edited.length, Tick(960));
    assert_eq!(edited.key, 74);
    assert_eq!(edited.velocity, 64);

    app.dispatch_actions(&[V2Action::RemoveNote {
        clip_id: midi_clip_id,
        note_id: added_note_id,
    }]);
    assert_eq!(app.vm().midi_notes.len(), notes_before);

    // 4. Device Add, Select, Bypass, Peek & DSP Parameter Sync
    let keys_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Keys")
        .unwrap()
        .id;
    app.dispatch_actions(&[V2Action::SelectTrack(keys_id)]);
    let devs_before = app.vm().devices.len();
    app.dispatch_actions(&[V2Action::AddDevice {
        track_id: keys_id,
        kind: "purloom.delay".to_owned(),
    }]);
    assert_eq!(app.vm().devices.len(), devs_before + 1);
    let delay_id = app.vm().selected_device_id;
    let first_param = app.vm().selected_device().unwrap().params[0].clone();

    app.dispatch_actions(&[
        V2Action::ToggleDeviceBypass(delay_id),
        V2Action::OpenDevicePeek(delay_id),
        V2Action::SetDeviceParam {
            device_id: delay_id,
            param_id: first_param.id,
            param_key: first_param.key.clone(),
            value: 0.77,
            phase: ControlPhase::End,
        },
    ]);
    assert!(!app.vm().selected_device().unwrap().enabled);
    assert!(app
        .workbench()
        .workspace
        .peeks
        .iter()
        .any(|p| p.target == PeekTarget::Device(delay_id)));
    let addr = Addr {
        device: DeviceId(delay_id),
        key: ParamKey::new(&first_param.key).unwrap(),
    };
    let live_val = app.studio().device_param_value(&addr).unwrap();
    assert!((live_val - 0.77).abs() < 1e-4);

    // 5. Browser Search, Category & TriggerBrowserItem
    app.dispatch_actions(&[
        V2Action::SetBrowserCategory(BrowserCategory::Devices),
        V2Action::SetBrowserQuery("Chorus".to_owned()),
    ]);
    assert!(!app.vm().browser_items.is_empty());
    assert!(app
        .vm()
        .browser_items
        .iter()
        .all(|i| i.name.to_lowercase().contains("chorus")
            || i.subtitle.to_lowercase().contains("chorus")));
    let item_id = app.vm().browser_items[0].id;
    let devs_before_browser = app.vm().devices.len();
    app.dispatch_actions(&[V2Action::TriggerBrowserItem(item_id)]);
    assert_eq!(app.vm().devices.len(), devs_before_browser + 1);

    // 6. View, Theme, Metronome, AutomationArm & Window controls (including dirty CloseWindow without deadlock)
    app.dispatch_actions(&[
        V2Action::ToggleMetronome,
        V2Action::ToggleAutomationArm,
        V2Action::SetTheme(ThemeId::Night),
        V2Action::SetViewMode(ViewMode::Edit),
        V2Action::MinimizeWindow,
        V2Action::MaximizeWindow,
    ]);
    assert!(app.vm().metronome);
    assert!(app.vm().automation_arm);
    assert_eq!(app.workbench().workspace.theme, ThemeId::Night);
    assert_eq!(app.vm().view_mode, ViewMode::Edit);
    assert_eq!(app.window_state(), (true, true, false));

    let step = app.tick(1440, 900, 1.0, 1.0 / 60.0, &[], 0.1);
    assert!(!step.frame.frame.base.commands().is_empty());

    assert!(app.studio().is_dirty());
    app.dispatch_actions(&[V2Action::CloseWindow]);
    assert_eq!(app.window_state(), (true, true, true));
}

#[test]
fn control_phase_drags_coalesce_to_single_undo_and_standalone_end_commits_atomically() {
    let mut app = V2HeadlessApp::new_starter(null_services()).unwrap();
    let keys_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Keys")
        .unwrap()
        .id;
    app.dispatch_actions(&[V2Action::SelectTrack(keys_id)]);

    let dev_id = app.vm().devices[0].id;
    let param = app.vm().devices[0].params[0].clone();
    let addr = Addr {
        device: DeviceId(dev_id),
        key: ParamKey::new(&param.key).unwrap(),
    };
    let orig_param = app.studio().device_param_value(&addr).unwrap();

    // Continuous device param drag: Begin -> 5 Updates -> End = 1 Undo step
    app.dispatch_actions(&[V2Action::SetDeviceParam {
        device_id: dev_id,
        param_id: param.id,
        param_key: param.key.clone(),
        value: 0.2,
        phase: ControlPhase::Begin,
    }]);
    for step_v in [0.3_f32, 0.4, 0.5, 0.6, 0.8] {
        app.dispatch_actions(&[V2Action::SetDeviceParam {
            device_id: dev_id,
            param_id: param.id,
            param_key: param.key.clone(),
            value: step_v,
            phase: ControlPhase::Update,
        }]);
    }
    app.dispatch_actions(&[V2Action::SetDeviceParam {
        device_id: dev_id,
        param_id: param.id,
        param_key: param.key.clone(),
        value: 0.85,
        phase: ControlPhase::End,
    }]);
    assert!((app.studio().device_param_value(&addr).unwrap() - 0.85).abs() < 1e-4);
    app.dispatch_actions(&[V2Action::Undo]);
    assert!((app.studio().device_param_value(&addr).unwrap() - orig_param).abs() < 1e-4);
    app.dispatch_actions(&[V2Action::Redo]);
    assert!((app.studio().device_param_value(&addr).unwrap() - 0.85).abs() < 1e-4);

    // Standalone ControlPhase::End (double-click reset without Begin) MUST NOT be dropped!
    app.dispatch_actions(&[V2Action::SetDeviceParam {
        device_id: dev_id,
        param_id: param.id,
        param_key: param.key.clone(),
        value: param.default,
        phase: ControlPhase::End,
    }]);
    assert!(
        (app.studio().device_param_value(&addr).unwrap() - f64::from(param.default)).abs() < 1e-4
    );

    // Standalone ControlPhase::End on SetTrackPan
    app.dispatch_actions(&[V2Action::SetTrackPan {
        track_id: keys_id,
        pan: -0.75,
        phase: ControlPhase::End,
    }]);
    assert!(
        (app.studio()
            .project()
            .track(TrackId(keys_id))
            .unwrap()
            .mix
            .pan
            - -0.75)
            .abs()
            < 1e-4
    );

    // Grouped BPM drag: Begin -> Update* -> End = 1 Undo step
    let orig_bpm = app.vm().bpm;
    app.dispatch_actions(&[
        V2Action::SetBpm {
            bpm: 125.0,
            phase: ControlPhase::Begin,
        },
        V2Action::SetBpm {
            bpm: 132.0,
            phase: ControlPhase::Update,
        },
        V2Action::SetBpm {
            bpm: 140.0,
            phase: ControlPhase::End,
        },
    ]);
    assert!((app.vm().bpm - 140.0).abs() < 0.05);
    app.dispatch_actions(&[V2Action::Undo]);
    assert!((app.vm().bpm - orig_bpm).abs() < 0.05);

    // Grouped MoveClip + EditNote + SetNoteVelocity
    let clip_id = app.vm().selected_clip_id;
    let orig_start = app
        .studio()
        .project()
        .note_clip(ClipId(clip_id))
        .unwrap()
        .start;
    app.dispatch_actions(&[
        V2Action::MoveClip {
            clip_id,
            start_tick: 480.0,
            phase: ControlPhase::Begin,
        },
        V2Action::MoveClip {
            clip_id,
            start_tick: 960.0,
            phase: ControlPhase::Update,
        },
        V2Action::MoveClip {
            clip_id,
            start_tick: 1920.0,
            phase: ControlPhase::End,
        },
    ]);
    assert_eq!(
        app.studio()
            .project()
            .note_clip(ClipId(clip_id))
            .unwrap()
            .start,
        Tick(1920)
    );
    app.dispatch_actions(&[V2Action::Undo]);
    assert_eq!(
        app.studio()
            .project()
            .note_clip(ClipId(clip_id))
            .unwrap()
            .start,
        orig_start
    );

    // Grouped SetTrackGainDb, SetTrackPan, EditNote, SetNoteVelocity: Begin -> Update -> End = 1 Undo step each
    let orig_gain = app
        .studio()
        .project()
        .track(TrackId(keys_id))
        .unwrap()
        .mix
        .gain;
    app.dispatch_actions(&[
        V2Action::SetTrackGainDb {
            track_id: keys_id,
            db: -3.0,
            phase: ControlPhase::Begin,
        },
        V2Action::SetTrackGainDb {
            track_id: keys_id,
            db: -9.0,
            phase: ControlPhase::Update,
        },
        V2Action::SetTrackGainDb {
            track_id: keys_id,
            db: -12.0,
            phase: ControlPhase::End,
        },
    ]);
    assert!(
        (app.studio()
            .project()
            .track(TrackId(keys_id))
            .unwrap()
            .mix
            .gain
            - orig_gain)
            .abs()
            > 0.1
    );
    app.dispatch_actions(&[V2Action::Undo]);
    assert!(
        (app.studio()
            .project()
            .track(TrackId(keys_id))
            .unwrap()
            .mix
            .gain
            - orig_gain)
            .abs()
            < 1e-4
    );

    let orig_pan = app
        .studio()
        .project()
        .track(TrackId(keys_id))
        .unwrap()
        .mix
        .pan;
    app.dispatch_actions(&[
        V2Action::SetTrackPan {
            track_id: keys_id,
            pan: 0.2,
            phase: ControlPhase::Begin,
        },
        V2Action::SetTrackPan {
            track_id: keys_id,
            pan: 0.6,
            phase: ControlPhase::Update,
        },
        V2Action::SetTrackPan {
            track_id: keys_id,
            pan: 0.8,
            phase: ControlPhase::End,
        },
    ]);
    assert!(
        (app.studio()
            .project()
            .track(TrackId(keys_id))
            .unwrap()
            .mix
            .pan
            - 0.8)
            .abs()
            < 1e-4
    );
    app.dispatch_actions(&[V2Action::Undo]);
    assert!(
        (app.studio()
            .project()
            .track(TrackId(keys_id))
            .unwrap()
            .mix
            .pan
            - orig_pan)
            .abs()
            < 1e-4
    );

    let note_before = app
        .studio()
        .project()
        .note_clip(ClipId(clip_id))
        .unwrap()
        .notes()[0];
    app.dispatch_actions(&[
        V2Action::EditNote {
            clip_id,
            note_id: note_before.id.0,
            start_tick: note_before.start.0 + 120,
            length_ticks: note_before.length.0,
            key: note_before.key + 2,
            phase: ControlPhase::Begin,
        },
        V2Action::EditNote {
            clip_id,
            note_id: note_before.id.0,
            start_tick: note_before.start.0 + 240,
            length_ticks: note_before.length.0,
            key: note_before.key + 4,
            phase: ControlPhase::End,
        },
    ]);
    assert_eq!(
        app.studio()
            .project()
            .note_clip(ClipId(clip_id))
            .unwrap()
            .notes()[0]
            .key,
        note_before.key + 4
    );
    app.dispatch_actions(&[V2Action::Undo]);
    assert_eq!(
        app.studio()
            .project()
            .note_clip(ClipId(clip_id))
            .unwrap()
            .notes()[0]
            .key,
        note_before.key
    );

    app.dispatch_actions(&[
        V2Action::SetNoteVelocity {
            clip_id,
            note_id: note_before.id.0,
            velocity: 50,
            phase: ControlPhase::Begin,
        },
        V2Action::SetNoteVelocity {
            clip_id,
            note_id: note_before.id.0,
            velocity: 120,
            phase: ControlPhase::End,
        },
    ]);
    assert_eq!(
        app.studio()
            .project()
            .note_clip(ClipId(clip_id))
            .unwrap()
            .notes()[0]
            .velocity,
        120
    );
    app.dispatch_actions(&[V2Action::Undo]);
    assert_eq!(
        app.studio()
            .project()
            .note_clip(ClipId(clip_id))
            .unwrap()
            .notes()[0]
            .velocity,
        note_before.velocity
    );
}

#[test]
fn file_lifecycle_and_interchange_roundtrips_work_with_queued_dialogs() {
    let tmp = TempDir::new("interchange");
    let save_as_dir = tmp.child("saved_as");
    let new_dir = tmp.child("fresh_new");
    let wav_import = tmp.child("import_tone.wav");
    write_test_wav(&wav_import);
    let wav_export = tmp.child("mixdown.wav");
    let midi_export = tmp.child("song.mid");
    let daw_export = tmp.child("song.dawproject");

    let mut dialogs = QueuedV2Dialogs::default();
    dialogs.queue_save_as_folder(Some(save_as_dir.clone()));
    dialogs.queue_audio_files(vec![wav_import.clone()]);
    dialogs.queue_export_wav(Some(wav_export.clone()));
    dialogs.queue_export_midi(Some(midi_export.clone()));
    dialogs.queue_export_dawproject(Some(daw_export.clone()));
    dialogs.queue_new_folder(Some(new_dir.clone()));
    dialogs.queue_import_dawproject(Some(daw_export.clone()));
    dialogs.queue_import_midi(Some(midi_export.clone()));
    dialogs.queue_open_folder(Some(save_as_dir.clone()));

    let mut app = V2HeadlessApp::new_starter(null_services())
        .unwrap()
        .with_queued_dialogs(dialogs);

    // Edit BPM -> SaveAs -> verify clean & media copied
    app.dispatch_actions(&[
        V2Action::SetBpm {
            bpm: 128.0,
            phase: ControlPhase::End,
        },
        V2Action::SaveAs { folder: None },
    ]);
    assert!(!app.vm().is_dirty);
    assert!(save_as_dir.join("project.purloom").is_file());
    assert!(save_as_dir.join("media/kick.wav").is_file());

    // ImportAudio -> wait for async import job
    let clips_before = app.studio().project().clips().len();
    app.dispatch_actions(&[V2Action::ImportAudio { files: Vec::new() }]);
    let imported = pump_until(&mut app, Duration::from_secs(3), |a| {
        a.studio().project().clips().len() > clips_before
    });
    assert!(imported, "expected ImportAudio to add WAV clip");

    // Save -> wait for Save job
    app.dispatch_actions(&[V2Action::Save]);
    let saved = pump_until(&mut app, Duration::from_secs(3), |a| !a.vm().is_dirty);
    assert!(saved);

    // ExportWav -> wait for export job
    app.dispatch_actions(&[V2Action::ExportWav { path: None }]);
    let exported_wav = pump_until(&mut app, Duration::from_secs(5), |_| wav_export.is_file());
    assert!(exported_wav, "expected ExportWav to produce WAV file");
    assert!(fs::metadata(&wav_export).unwrap().len() > 44);

    // ExportMidi & ExportDawproject
    app.dispatch_actions(&[
        V2Action::ExportMidi { path: None },
        V2Action::ExportDawproject { path: None },
    ]);
    assert!(midi_export.is_file());
    assert!(daw_export.is_file());

    // NewProject -> creates empty open project (0 tracks, 0 clips)
    app.dispatch_actions(&[V2Action::NewProject { folder: None }]);
    assert!(app.studio().is_open());
    assert!(app.vm().tracks.is_empty());
    assert!(app.vm().clips.is_empty());

    // ImportDawproject + ImportMidi
    app.dispatch_actions(&[V2Action::ImportDawproject { path: None }]);
    assert!(!app.vm().tracks.is_empty());
    let tracks_before_midi = app.vm().tracks.len();
    app.dispatch_actions(&[V2Action::ImportMidi { path: None }]);
    assert!(app.vm().tracks.len() > tracks_before_midi);

    // OpenProject -> reloads save_as_dir
    app.dispatch_actions(&[V2Action::OpenProject { folder: None }]);
    let reopened = pump_until(&mut app, Duration::from_secs(3), |a| {
        a.studio().folder() == Some(save_as_dir.as_path()) && (a.vm().bpm - 128.0).abs() < 0.1
    });
    assert!(reopened, "expected OpenProject to reload SaveAs project");
}

#[test]
fn d25_silent_playback_advances_transport_updates_meters_and_smooths_telemetry() {
    let mut app = V2HeadlessApp::new_starter(null_services()).unwrap();

    // Ensure Loop is enabled on starter project and start silent playback
    app.dispatch_actions(&[V2Action::ToggleLoop, V2Action::TogglePlay]);
    assert!(app.vm().playing);
    assert!(app.vm().loop_enabled);

    let start = Instant::now();
    let deadline = start + Duration::from_secs(3);
    let mut saw_real_telemetry_and_meters = false;
    while Instant::now() < deadline {
        let now_s = start.elapsed().as_secs_f64();
        let step = app.tick(1440, 900, 1.0, 1.0 / 60.0, &[], now_s);
        let _ = step;
        if let Some(audio) = app.studio().audio() {
            assert!(audio.muted, "D25 null backend MUST remain muted");
            let any_track_meter = app
                .vm()
                .tracks
                .iter()
                .any(|t| t.meter_l > 0.0 || t.meter_r > 0.0);
            if audio.playing
                && app.vm().playhead_tick > 0.0
                && app.vm().buffer_frames.is_some()
                && app.vm().latency_ms > 0.0
                && any_track_meter
                && app.vm().true_peak_db > -60.0
            {
                saw_real_telemetry_and_meters = true;
                break;
            }
        }
        thread::sleep(Duration::from_millis(15));
    }
    assert!(
        saw_real_telemetry_and_meters,
        "expected silent NullAudioBackend playback to drive playhead, meters, buffer_frames, and latency_ms"
    );

    // Stop playback and verify meters decay / playing resets cleanly
    app.dispatch_actions(&[V2Action::Stop]);
    let stopped = pump_until(&mut app, Duration::from_secs(2), |a| !a.vm().playing);
    assert!(stopped);
}

#[test]
fn error_paths_and_invalid_inputs_do_not_panic_or_corrupt_state() {
    let tmp = TempDir::new("errors");
    let mut app = V2HeadlessApp::new_starter(null_services()).unwrap();

    // 1. Open missing folder -> error surfaced, studio remains intact
    let missing_dir = tmp.child("does_not_exist");
    app.dispatch_actions(&[V2Action::OpenProject {
        folder: Some(missing_dir),
    }]);
    let err_surfaced = pump_until(&mut app, Duration::from_secs(2), |a| {
        !a.notices().is_empty()
    });
    assert!(err_surfaced);
    assert!(app.studio().is_open());

    // 2. ToggleRecord under Services::null() -> clean error, no panic
    app.take_notices();
    app.dispatch_actions(&[V2Action::ToggleRecord]);
    assert!(app.last_error().is_some());
    assert!(!app.vm().recording);

    // 3. Delete Master track -> refused cleanly
    app.dispatch_actions(&[V2Action::AddTrack {
        kind: TrackKindVm::Master,
        name: None,
    }]);
    let master_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.kind == TrackKindVm::Master)
        .unwrap()
        .id;
    let tracks_before = app.vm().tracks.len();
    app.dispatch_actions(&[
        V2Action::SelectTrack(master_id),
        V2Action::DeleteSelectedTrack,
    ]);
    assert_eq!(app.vm().tracks.len(), tracks_before);

    // 4. Out-of-range IDs & NaN floats -> safe no-op
    app.dispatch_actions(&[
        V2Action::SelectTrack(u64::MAX),
        V2Action::SelectClip(u64::MAX),
        V2Action::SelectDevice(u64::MAX),
        V2Action::SetBpm {
            bpm: f64::NAN,
            phase: ControlPhase::End,
        },
        V2Action::SetPlayheadTick(-500.0),
        V2Action::SetTrackGainDb {
            track_id: u64::MAX,
            db: f32::INFINITY,
            phase: ControlPhase::End,
        },
        V2Action::SetDeviceParam {
            device_id: u64::MAX,
            param_id: u64::MAX,
            param_key: "cutoff".to_owned(),
            value: f32::NAN,
            phase: ControlPhase::End,
        },
    ]);
    assert_eq!(app.vm().playhead_tick, 0.0);
}

#[test]
fn reselecting_already_selected_track_or_clip_preserves_enriched_device_params() {
    let mut app = V2HeadlessApp::new_starter(null_services()).unwrap();
    let keys_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Keys")
        .unwrap()
        .id;
    let keys_clip_id = app
        .vm()
        .clips
        .iter()
        .find(|c| c.track_id == keys_id)
        .unwrap()
        .id;

    // Select Keys and confirm Peak EQ param[0] is enriched (Hz, max > 1.0, readout != "57%")
    app.dispatch_actions(&[V2Action::SelectTrack(keys_id)]);
    let eq_before = app
        .vm()
        .devices
        .iter()
        .find(|d| d.name.contains("Peak"))
        .expect("Keys has Peak EQ");
    assert_eq!(eq_before.params[0].unit, "Hz");
    assert!(eq_before.params[0].max > 1.0);
    assert_ne!(eq_before.params[0].readout, "57%");

    // Re-selecting already-selected Keys track MUST preserve enriched DeviceParamVm metadata
    app.dispatch_actions(&[V2Action::SelectTrack(keys_id)]);
    let eq_after_track = app
        .vm()
        .devices
        .iter()
        .find(|d| d.name.contains("Peak"))
        .expect("Keys still has Peak EQ");
    assert_eq!(eq_after_track.params[0].unit, "Hz");
    assert!(eq_after_track.params[0].max > 1.0);
    assert_ne!(eq_after_track.params[0].readout, "57%");

    // Re-selecting already-selected clip (SelectClip & OpenClipInDock) MUST preserve enrichment
    app.dispatch_actions(&[V2Action::SelectClip(keys_clip_id)]);
    let eq_after_clip = app
        .vm()
        .devices
        .iter()
        .find(|d| d.name.contains("Peak"))
        .expect("Keys still has Peak EQ");
    assert_eq!(eq_after_clip.params[0].unit, "Hz");
    assert!(eq_after_clip.params[0].max > 1.0);
    assert_ne!(eq_after_clip.params[0].readout, "57%");

    app.dispatch_actions(&[V2Action::OpenClipInDock(keys_clip_id)]);
    let eq_after_dock = app
        .vm()
        .devices
        .iter()
        .find(|d| d.name.contains("Peak"))
        .expect("Keys still has Peak EQ");
    assert_eq!(eq_after_dock.params[0].unit, "Hz");
    assert!(eq_after_dock.params[0].max > 1.0);
    assert_ne!(eq_after_dock.params[0].readout, "57%");
}

#[test]
fn open_peek_with_u64_max_or_missing_ids_does_not_panic_or_create_bogus_peeks() {
    let mut app = V2HeadlessApp::new_starter(null_services()).unwrap();
    assert!(app.workbench().workspace.peeks.is_empty());

    app.dispatch_actions(&[
        V2Action::OpenClipPeek(u64::MAX),
        V2Action::OpenClipPeek(999_999_999),
        V2Action::OpenDevicePeek(u64::MAX),
        V2Action::OpenDevicePeek(999_999_999),
    ]);

    assert!(
        app.workbench().workspace.peeks.is_empty(),
        "non-existent clip/device peeks must not create PeekState entries"
    );
}

#[test]
fn set_playhead_tick_mid_device_drag_finishes_gesture_cleanly() {
    let mut app = V2HeadlessApp::new_starter(null_services()).unwrap();
    let keys_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Keys")
        .unwrap()
        .id;
    app.dispatch_actions(&[V2Action::SelectTrack(keys_id)]);

    let dev_id = app.vm().devices[0].id;
    let param = app.vm().devices[0].params[0].clone();
    let addr = Addr {
        device: DeviceId(dev_id),
        key: ParamKey::new(&param.key).unwrap(),
    };

    // Start a continuous drag, interrupt with SetPlayheadTick, then perform a fresh drag
    app.dispatch_actions(&[
        V2Action::SetDeviceParam {
            device_id: dev_id,
            param_id: param.id,
            param_key: param.key.clone(),
            value: 0.25,
            phase: ControlPhase::Begin,
        },
        V2Action::SetDeviceParam {
            device_id: dev_id,
            param_id: param.id,
            param_key: param.key.clone(),
            value: 0.45,
            phase: ControlPhase::Update,
        },
        V2Action::SetPlayheadTick(1920.0),
    ]);
    assert_eq!(app.vm().playhead_tick, 1920.0);
    assert!((app.studio().device_param_value(&addr).unwrap() - 0.45).abs() < 1e-4);

    // Subsequent Begin -> Update -> End must not see any stuck gesture or dropped updates
    app.dispatch_actions(&[
        V2Action::SetDeviceParam {
            device_id: dev_id,
            param_id: param.id,
            param_key: param.key.clone(),
            value: 0.70,
            phase: ControlPhase::Begin,
        },
        V2Action::SetDeviceParam {
            device_id: dev_id,
            param_id: param.id,
            param_key: param.key.clone(),
            value: 0.85,
            phase: ControlPhase::Update,
        },
        V2Action::SetDeviceParam {
            device_id: dev_id,
            param_id: param.id,
            param_key: param.key.clone(),
            value: 0.90,
            phase: ControlPhase::End,
        },
    ]);
    assert!((app.studio().device_param_value(&addr).unwrap() - 0.90).abs() < 1e-4);
}

mod transport_initial_map {
    use super::*;
    use purloom_core::{Command, Meter, MeterMap, Tempo, TempoMap};

    fn tempos(initial_milli: u32) -> TempoMap {
        let tempo = |milli| Tempo::from_milli_bpm(milli).unwrap();
        TempoMap::new(
            tempo(initial_milli),
            &[
                (Tick(15_360), tempo(120_000)),
                (Tick(15_361), tempo(120_001)),
                (Tick(15_367), tempo(120_007)),
                (Tick(16_001), tempo(123_457)),
                (Tick(22_333), tempo(423_500)),
            ],
        )
        .unwrap()
    }

    fn meters(initial: Meter) -> MeterMap {
        MeterMap::new(&[
            (Tick(0), initial),
            (Tick(3840), Meter::new(7, 8).unwrap()),
            (Tick(7777), Meter::new(5, 16).unwrap()),
        ])
        .unwrap()
    }

    fn song(path: &Path) -> V2HeadlessApp {
        let mut app = V2HeadlessApp::new_starter_in(path.to_owned(), null_services()).unwrap();
        for cmd in [
            Command::SetTempoMap {
                tempo_map: tempos(100_000),
            },
            Command::SetMeterMap {
                meter_map: meters(Meter::COMMON),
            },
        ] {
            assert!(app.studio_mut().commit(cmd).changed);
        }
        app.dispatch_actions(&[V2Action::SetPlayheadTick(16_320.0)]);
        app
    }

    fn check_maps(app: &V2HeadlessApp, milli: u32, meter: Meter) {
        let song = app.studio().project();
        assert_eq!(song.tempo_map(), &tempos(milli));
        assert_eq!(song.meter_map(), &meters(meter));
        assert_eq!(app.vm().bpm, f64::from(milli) / 1000.0);
        assert_eq!(
            (app.vm().meter_num, app.vm().meter_den),
            (meter.numerator(), meter.denominator())
        );
    }

    fn check_roundtrip(mut app: V2HeadlessApp, path: &Path, milli_bpm: u32, meter: Meter) {
        check_maps(&app, milli_bpm, meter);
        app.dispatch_actions(&[V2Action::Undo]);
        check_maps(&app, 100_000, Meter::COMMON);
        app.dispatch_actions(&[V2Action::Redo]);
        check_maps(&app, milli_bpm, meter);
        app.dispatch_actions(&[V2Action::Save]);
        assert!(pump_until(&mut app, Duration::from_secs(3), |a| !a
            .studio()
            .is_dirty()));
        drop(app);
        let reopened = V2HeadlessApp::open_folder(path, null_services()).unwrap();
        check_maps(&reopened, milli_bpm, meter);
    }

    #[test]
    fn bpm_drag_preserves_every_later_tick_and_milli_bpm_in_one_edit() {
        let tmp = TempDir::new("tempo-segments");
        let path = tmp.child("song");
        let mut app = song(&path);
        let history = app.studio().history().undo_len();
        for (bpm, phase) in [
            (100.0, ControlPhase::Begin),
            (107.125, ControlPhase::Update),
            (118.75, ControlPhase::Update),
            (120.0, ControlPhase::End),
        ] {
            app.dispatch_actions(&[V2Action::SetBpm { bpm, phase }]);
            assert_eq!(
                app.studio().project().tempo_map(),
                &tempos((bpm * 1000.0).round() as u32)
            );
        }
        assert_eq!(app.studio().history().undo_len(), history + 1);
        check_roundtrip(app, &path, 120_000, Meter::COMMON);
    }

    #[test]
    fn initial_meter_rejects_an_invalid_beat_and_preserves_later_changes_at_their_ticks() {
        let tmp = TempDir::new("meter-segments");
        let path = tmp.child("song");
        let mut app = song(&path);
        let history = app.studio().history().undo_len();
        app.dispatch_actions(&[V2Action::SetTimeSignature { num: 7, den: 3 }]);
        check_maps(&app, 100_000, Meter::COMMON);
        assert_eq!(app.studio().history().undo_len(), history);
        app.dispatch_actions(&[V2Action::SetTimeSignature { num: 7, den: 8 }]);
        assert_eq!(app.studio().history().undo_len(), history + 1);
        check_roundtrip(app, &path, 100_000, Meter::new(7, 8).unwrap());
    }
}

#[test]
fn dirty_close_window_with_choice_save_waits_for_async_save_and_persists() {
    let tmp = TempDir::new("close_save");
    let proj_dir = tmp.child("proj");
    let mut app = V2HeadlessApp::new_starter_in(proj_dir.clone(), null_services()).unwrap();
    app.controller_mut().set_unsaved_choice(Choice::Save);

    app.dispatch_actions(&[V2Action::SetBpm {
        bpm: 166.0,
        phase: ControlPhase::End,
    }]);
    assert!(app.studio().is_dirty());

    app.dispatch_actions(&[V2Action::CloseWindow]);
    let closed = pump_until(&mut app, Duration::from_secs(3), |a| a.window_state().2);
    assert!(
        closed,
        "CloseWindow with Choice::Save should close after async save finishes"
    );
    assert!(!app.studio().is_dirty());
    drop(app);

    let reopened = V2HeadlessApp::open_folder(&proj_dir, null_services()).unwrap();
    assert!((reopened.vm().bpm - 166.0).abs() < 0.05);
}

#[test]
fn device_graph_toggle_and_show_all_params_persist_across_controller_steps() {
    use purloom_features::{device_dock, modular_graph};
    use purloom_ui_core::{InputEvent, Modifiers, PointerButton, WidgetId};

    let mut app = V2HeadlessApp::new_starter(null_services()).unwrap();
    app.dispatch_actions(&[V2Action::AddTrack {
        kind: TrackKindVm::Midi,
        name: Some("WT".to_owned()),
    }]);
    let tid = app.vm().selected_track_id;
    app.dispatch_actions(&[V2Action::AddDevice {
        track_id: tid,
        kind: "purloom.wavetable-synth".to_owned(),
    }]);
    let dev_id = app.vm().devices.last().expect("wavetable synth").id;
    let first_param = app.vm().devices.last().unwrap().params[0].clone();
    let total_params = app.vm().devices.last().unwrap().params.len();
    assert!(total_params > 6);

    let click_widget = |app: &mut V2HeadlessApp, id: WidgetId| {
        let _ = app.tick(1920, 1080, 1.0, 1.0 / 60.0, &[], 0.01);
        let pos = app
            .workbench()
            .hit_stack()
            .get(id)
            .unwrap_or_else(|| panic!("missing hit region for {id:?}"))
            .rect
            .center();
        let evs = [
            InputEvent::PointerMove { pos, time: 0.02 },
            InputEvent::PointerDown {
                pos,
                button: PointerButton::Primary,
                mods: Modifiers::default(),
                time: 0.03,
            },
            InputEvent::PointerUp {
                pos,
                button: PointerButton::Primary,
                time: 0.05,
            },
        ];
        app.tick(1920, 1080, 1.0, 1.0 / 60.0, &evs, 0.06)
    };

    // 1. Clicking "模块图" opens the graph view; clicking "← 返回面板" closes it (no double-flip).
    click_widget(
        &mut app,
        device_dock::ID_DEV_GRAPH_TOGGLE_BASE.child(dev_id),
    );
    assert_eq!(
        app.vm().open_device_graph_id,
        Some(dev_id),
        "clicking graph toggle button must open modular graph view"
    );
    click_widget(&mut app, modular_graph::ID_GRAPH_BACK_TO_SURFACE);
    assert_eq!(
        app.vm().open_device_graph_id,
        None,
        "clicking back-to-surface button must close modular graph view"
    );

    // 2. Clicking "全部" keeps show_all_params=true across SetDeviceParam + poll_and_sync/tick.
    click_widget(&mut app, device_dock::ID_DEV_ALL_PARAMS_BASE.child(dev_id));
    assert!(
        app.vm().devices.last().unwrap().show_all_params,
        "clicking all-params toggle must enable show_all_params"
    );
    app.dispatch_actions(&[V2Action::SetDeviceParam {
        device_id: dev_id,
        param_id: first_param.id,
        param_key: first_param.key.clone(),
        value: 0.42,
        phase: ControlPhase::End,
    }]);
    app.poll_and_sync(0.1);
    let _ = app.tick(1920, 1080, 1.0, 1.0 / 60.0, &[], 0.12);
    assert!(
        app.vm().devices.last().unwrap().show_all_params,
        "show_all_params must persist across SetDeviceParam and poll_and_sync"
    );
    let regions = purloom_features::compute_shell_regions_for_vm(
        purloom_gfx::Rect::new(0.0, 0.0, 1920.0, 1080.0),
        &app.workbench().workspace,
        app.vm(),
    );
    let dock_l = device_dock::layout_dock(
        regions.bottom.unwrap(),
        app.vm(),
        &app.workbench().workspace,
    );
    assert_eq!(
        dock_l.cards.last().unwrap().knob_rects.len(),
        total_params,
        "all-params knob count must remain expanded after param edit"
    );
}

#[test]
fn all_seven_suite_instruments_modular_graph_fit_canvas_with_zero_overlaps_across_resolutions() {
    use purloom_features::{compute_shell_regions_for_vm, device_dock, modular_graph};
    use purloom_gfx::Rect;

    const SUITE_KINDS: &[&str] = &[
        "purloom.basic-synth",
        "purloom.wavetable-synth",
        "purloom.fm-synth",
        "purloom.audio-rate-fm",
        "purloom.mod-matrix-voice",
        "purloom.drum-kit",
        "purloom.drum-machine",
        "purloom.feedback-echo",
    ];
    const RESOLUTIONS: &[(f32, f32)] = &[
        (960.0, 600.0),
        (1024.0, 700.0),
        (1152.0, 720.0),
        (1280.0, 800.0),
        (1440.0, 900.0),
        (1600.0, 900.0),
        (1920.0, 1080.0),
    ];

    for &kind in SUITE_KINDS {
        let mut app = V2HeadlessApp::new_starter(null_services()).unwrap();
        app.dispatch_actions(&[V2Action::AddTrack {
            kind: TrackKindVm::Midi,
            name: Some(format!("Suite-{kind}")),
        }]);
        let tid = app.vm().selected_track_id;
        app.dispatch_actions(&[V2Action::AddDevice {
            track_id: tid,
            kind: kind.to_owned(),
        }]);
        let dev_id = app
            .vm()
            .devices
            .last()
            .unwrap_or_else(|| panic!("expected {kind} to be added"))
            .id;
        app.dispatch_actions(&[V2Action::ToggleDeviceGraphView(dev_id)]);
        assert_eq!(
            app.vm().open_device_graph_id,
            Some(dev_id),
            "{kind} must expose a modular graph"
        );

        for &(w, h) in RESOLUTIONS {
            let regions = compute_shell_regions_for_vm(
                Rect::new(0.0, 0.0, w, h),
                &app.workbench().workspace,
                app.vm(),
            );
            let bottom = regions
                .bottom
                .unwrap_or_else(|| panic!("missing bottom dock at {w}x{h} for {kind}"));
            let dock_l = device_dock::layout_dock(bottom, app.vm(), &app.workbench().workspace);
            let gl = dock_l
                .modular_graph
                .as_ref()
                .unwrap_or_else(|| panic!("missing modular_graph layout at {w}x{h} for {kind}"));
            assert!(
                !gl.nodes.is_empty(),
                "{kind} at {w}x{h} should contain at least 1 graph node"
            );

            for (i, a) in gl.nodes.iter().enumerate() {
                assert!(
                    a.rect.x >= gl.canvas.x
                        && a.rect.right() <= gl.canvas.right()
                        && a.rect.y >= gl.canvas.y
                        && a.rect.bottom() <= gl.canvas.bottom(),
                    "{kind}@{w}x{h}: node {} {:?} exceeds canvas {:?}",
                    a.label,
                    a.rect,
                    gl.canvas
                );
                for b in &gl.nodes[i + 1..] {
                    assert!(
                        !a.rect.intersects(b.rect),
                        "{kind}@{w}x{h}: node overlap {} {:?} vs {} {:?}",
                        a.label,
                        a.rect,
                        b.label,
                        b.rect
                    );
                }
            }
            for (i, pa) in gl.ports.iter().enumerate() {
                let la = modular_graph::port_label_rect(gl, pa);
                for pb in &gl.ports[i + 1..] {
                    assert!(
                        !pa.hit_rect.intersects(pb.hit_rect),
                        "{kind}@{w}x{h}: port hit_rect overlap ({:?},{}) {:?} vs ({:?},{}) {:?}",
                        pa.node_id,
                        pa.port_key,
                        pa.hit_rect,
                        pb.node_id,
                        pb.port_key,
                        pb.hit_rect
                    );
                    let lb = modular_graph::port_label_rect(gl, pb);
                    assert!(
                        !la.intersects(lb),
                        "{kind}@{w}x{h}: port_label_rect overlap ({:?},{}) {:?} vs ({:?},{}) {:?}",
                        pa.node_id,
                        pa.port_key,
                        la,
                        pb.node_id,
                        pb.port_key,
                        lb
                    );
                }
            }
            for (i, wa) in gl.wires.iter().enumerate() {
                if wa.mid_rect.is_empty() {
                    continue;
                }
                for n in &gl.nodes {
                    assert!(
                        !n.rect.intersects(wa.mid_rect),
                        "{kind}@{w}x{h}: wire {} mid_rect {:?} occluded by node {} {:?}",
                        wa.wire_id,
                        wa.mid_rect,
                        n.label,
                        n.rect
                    );
                }
                for p in &gl.ports {
                    assert!(
                        !p.hit_rect.intersects(wa.mid_rect),
                        "{kind}@{w}x{h}: wire {} mid_rect {:?} overlaps port ({:?},{}) {:?}",
                        wa.wire_id,
                        wa.mid_rect,
                        p.node_id,
                        p.port_key,
                        p.hit_rect
                    );
                }
                for wb in &gl.wires[i + 1..] {
                    if !wb.mid_rect.is_empty() {
                        assert!(
                            !wa.mid_rect.intersects(wb.mid_rect),
                            "{kind}@{w}x{h}: wire mid_rect overlap {} {:?} vs {} {:?}",
                            wa.wire_id,
                            wa.mid_rect,
                            wb.wire_id,
                            wb.mid_rect
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn expandable_2d_device_container_serial_parallel_bypass_wrap_and_undo() {
    let mut app = V2HeadlessApp::new_starter(Services::headless()).expect("starter");
    let tid = app.vm().selected_track_id;

    app.dispatch_actions(&[V2Action::AddDevice {
        track_id: tid,
        kind: "purloom.fx-layer".to_owned(),
    }]);
    let owner_id = app.vm().selected_device_id;
    let initial_cont = app
        .vm()
        .devices
        .iter()
        .find(|d| d.id == owner_id)
        .and_then(|d| d.container.clone())
        .expect("FX Layer projects DeviceContainerVm");
    assert_eq!(initial_cont.layers.len(), 2);
    // D42: fresh FX Layer starts with empty pass-through parallel layers at unity (0 dB).
    assert!(initial_cont.layers[0].cells.is_empty());
    assert!(initial_cont.layers[1].cells.is_empty());
    assert!(initial_cont.layers[0].gain_node_id.is_some());
    assert!(initial_cont.layers[1].gain_node_id.is_some());
    assert!(
        (initial_cont.layers[0].gain_norm - purloom_features::snapshot::CONTAINER_UNITY_GAIN_NORM)
            .abs()
            < 1e-4
    );
    let orig_l0_len = initial_cont.layers[0].cells.len();

    app.dispatch_actions(&[V2Action::AppendContainerSerialStage {
        owner_id,
        layer_index: 0,
        module_kind: "purloom.peq".to_owned(),
    }]);
    assert!(purloom_core::validate_project(app.studio().project()).is_ok());
    let after_serial = app
        .vm()
        .devices
        .iter()
        .find(|d| d.id == owner_id)
        .and_then(|d| d.container.clone())
        .expect("container after serial append");
    assert_eq!(after_serial.layers[0].cells.len(), orig_l0_len + 1);
    let first_node_id = after_serial.layers[0].cells[0].node_id;

    // D42: adding a parallel layer with empty module_kind creates an empty pass-through layer.
    app.dispatch_actions(&[V2Action::AddContainerParallelLayer {
        owner_id,
        module_kind: String::new(),
    }]);
    assert!(purloom_core::validate_project(app.studio().project()).is_ok());
    let after_parallel = app
        .vm()
        .devices
        .iter()
        .find(|d| d.id == owner_id)
        .and_then(|d| d.container.clone())
        .expect("container after parallel add");
    assert_eq!(after_parallel.layers.len(), 3);
    assert!(after_parallel.layers[2].cells.is_empty());
    assert!(after_parallel.layers[2].gain_node_id.is_some());

    app.dispatch_actions(&[V2Action::ToggleContainerCellBypass {
        owner_id,
        node_id: first_node_id,
    }]);
    let after_bypass = app
        .vm()
        .devices
        .iter()
        .find(|d| d.id == owner_id)
        .and_then(|d| d.container.clone())
        .expect("container after bypass");
    assert!(!after_bypass.layers[0].cells[0].enabled);

    let folder = app.studio().folder().expect("starter folder").to_path_buf();
    let store = purloom_audio_io::AssetStore::new(folder, purloom_audio_io::DEFAULT_BUDGET_BYTES);
    let registry = purloom_devices::ModuleRegistry::builtin();
    assert!(
        purloom_engine::compile(app.studio().project(), &store, &registry, 48_000).is_ok(),
        "expanded 2D container must compile cleanly in purloom-engine"
    );

    app.dispatch_actions(&[V2Action::Undo, V2Action::Undo]);
    let after_undo = app
        .vm()
        .devices
        .iter()
        .find(|d| d.id == owner_id)
        .and_then(|d| d.container.clone())
        .expect("container after undo");
    assert_eq!(after_undo.layers.len(), 2);

    app.dispatch_actions(&[V2Action::AddDevice {
        track_id: tid,
        kind: "purloom.lowpass".to_owned(),
    }]);
    let leaf_id = app.vm().selected_device_id;
    app.dispatch_actions(&[V2Action::WrapDeviceInContainer {
        track_id: tid,
        device_id: leaf_id,
    }]);
    let wrapped_id = app.vm().selected_device_id;
    let wrapped = app
        .vm()
        .devices
        .iter()
        .find(|d| d.id == wrapped_id)
        .and_then(|d| d.container.clone())
        .expect("wrapped device must become a 2D container");
    assert_eq!(wrapped.layers.len(), 2);
    assert_eq!(wrapped.layers[0].cells.len(), 1);
    assert_eq!(wrapped.layers[0].cells[0].kind, "purloom.lowpass");
    assert!(
        wrapped.layers[1].cells.is_empty(),
        "D42: wrapped parallel layer 2 must start empty pass-through"
    );
    assert!(purloom_core::validate_project(app.studio().project()).is_ok());
}

#[test]
fn commercial_daw_workflows_pins_range_loop_reverse_normalize_and_midi_ops() {
    let tmp = TempDir::new("commercial_daw");
    let prefs_dir = tmp.child("prefs");
    fs::create_dir_all(&prefs_dir).unwrap();

    let mut app = V2HeadlessApp::new_starter(null_services()).unwrap();
    app.controller_mut().set_settings_runtime(
        purloom_app::v2_app::V2SettingsRuntime::in_directory(&prefs_dir),
    );
    assert!(
        !app.workbench()
            .workspace
            .pinned_actions
            .iter()
            .any(|k| k == "freeze"),
        "freeze should not be pinned by default"
    );
    app.dispatch_actions(&[V2Action::TogglePinnedAction("freeze".to_owned())]);
    assert!(app
        .workbench()
        .workspace
        .pinned_actions
        .iter()
        .any(|k| k == "freeze"));

    let mut app_reloaded = V2HeadlessApp::new_starter(null_services()).unwrap();
    app_reloaded.controller_mut().set_settings_runtime(
        purloom_app::v2_app::V2SettingsRuntime::in_directory(&prefs_dir),
    );
    assert!(
        app_reloaded
            .workbench()
            .workspace
            .pinned_actions
            .iter()
            .any(|k| k == "freeze"),
        "pinned action must persist across settings reload"
    );

    app.dispatch_actions(&[V2Action::LoopSelectedRange {
        start_tick: 1920.0,
        end_tick: 5760.0,
    }]);
    assert!(app.vm().loop_enabled);
    assert!((app.vm().loop_start_tick - 1920.0).abs() < 1e-2);
    assert!((app.vm().loop_end_tick - 5760.0).abs() < 1e-2);

    let ramp_wav = tmp.child("ramp.wav");
    {
        let rate = 48_000_u32;
        let frames = 24_000_usize;
        let mut samples = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let amp = 0.04 + 0.36 * (i as f32 / frames as f32);
            let s = ((i as f32 / rate as f32) * 330.0 * std::f32::consts::TAU).sin() * amp;
            samples.push(s);
            samples.push(s);
        }
        let bytes = encode_wav(&samples, 2, rate, OutputFormat::Pcm16, Dither::None).unwrap();
        fs::write(&ramp_wav, bytes).unwrap();
    }
    let audio_tid = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.kind == TrackKindVm::Audio)
        .expect("starter audio track")
        .id;
    let clips_before = app.studio().project().clips().len();
    app.dispatch_actions(&[
        V2Action::SelectTrack(audio_tid),
        V2Action::ImportAudio {
            files: vec![ramp_wav],
        },
    ]);
    assert!(
        pump_until(&mut app, Duration::from_secs(3), |a| {
            a.studio().project().clips().len() > clips_before
        }),
        "expected ramp WAV import"
    );
    app.studio_mut().wait_waveforms();
    app.poll_and_sync(0.1);
    let ramp_cid = app
        .studio()
        .project()
        .clips()
        .keys()
        .copied()
        .max_by_key(|c| c.0)
        .expect("imported audio clip")
        .0;
    let peaks_fwd = app.studio().clip_peaks(ClipId(ramp_cid), 64);
    assert!(peaks_fwd.len() >= 4);
    let fwd_first = peaks_fwd
        .first()
        .map_or(0.0, |(lo, hi)| lo.abs().max(hi.abs()));
    let fwd_last = peaks_fwd
        .last()
        .map_or(0.0, |(lo, hi)| lo.abs().max(hi.abs()));
    assert!(
        fwd_last > fwd_first * 2.0,
        "forward ramp peaks should grow toward tail ({fwd_first} -> {fwd_last})"
    );

    app.dispatch_actions(&[V2Action::ReverseAudioClip(ramp_cid)]);
    assert!(app.studio().clip_mix_props(ClipId(ramp_cid)).reverse);
    let peaks_rev = app.studio().clip_peaks(ClipId(ramp_cid), 64);
    let rev_first = peaks_rev
        .first()
        .map_or(0.0, |(lo, hi)| lo.abs().max(hi.abs()));
    let rev_last = peaks_rev
        .last()
        .map_or(0.0, |(lo, hi)| lo.abs().max(hi.abs()));
    assert!(
        rev_first > rev_last * 2.0,
        "reversed ramp peaks should flip ({rev_first} -> {rev_last})"
    );
    app.dispatch_actions(&[V2Action::Undo]);
    assert!(!app.studio().clip_mix_props(ClipId(ramp_cid)).reverse);

    app.dispatch_actions(&[V2Action::NormalizeAudioClip {
        clip_id: ramp_cid,
        target_db: -1.0,
    }]);
    let norm_gain = app.studio().clip_mix_props(ClipId(ramp_cid)).gain_db;
    assert!(
        norm_gain > 5.5 && norm_gain < 9.5,
        "0.40 peak normalized to -1.0 dBFS should gain ~+7.0 dB, got {norm_gain}"
    );
    app.dispatch_actions(&[V2Action::Undo]);
    assert!(app.studio().clip_mix_props(ClipId(ramp_cid)).gain_db.abs() < 0.05);

    let keys_tid = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Keys")
        .expect("Keys track")
        .id;
    let midi_cid = app
        .vm()
        .clips
        .iter()
        .find(|c| c.track_id == keys_tid && c.kind == purloom_features::ClipKindVm::Midi)
        .expect("Keys MIDI clip")
        .id;
    app.dispatch_actions(&[
        V2Action::SelectTrack(keys_tid),
        V2Action::SelectClip(midi_cid),
    ]);
    let orig_notes: Vec<(u64, u8, i64, i64)> = app
        .studio()
        .project()
        .note_clip(ClipId(midi_cid))
        .unwrap()
        .notes()
        .iter()
        .map(|n| (n.id.0, n.key, n.start.0, n.length.0))
        .collect();
    assert!(orig_notes.len() >= 2);
    for n in &mut app.workbench_mut().vm.midi_notes {
        n.selected = true;
    }

    app.dispatch_actions(&[V2Action::TransposeSelectedNotes {
        clip_id: midi_cid,
        semitones: 12,
    }]);
    let transposed_keys: Vec<u8> = app
        .studio()
        .project()
        .note_clip(ClipId(midi_cid))
        .unwrap()
        .notes()
        .iter()
        .map(|n| n.key)
        .collect();
    for ((_, orig_k, _, _), new_k) in orig_notes.iter().zip(transposed_keys.iter()) {
        assert_eq!(*new_k, (*orig_k).saturating_add(12).min(127));
    }
    app.dispatch_actions(&[V2Action::Undo]);

    app.dispatch_actions(&[
        V2Action::AddNote {
            clip_id: midi_cid,
            start_tick: 0,
            length_ticks: 240,
            key: 60,
            velocity: 96,
        },
        V2Action::AddNote {
            clip_id: midi_cid,
            start_tick: 960,
            length_ticks: 240,
            key: 64,
            velocity: 96,
        },
    ]);
    for n in &mut app.workbench_mut().vm.midi_notes {
        n.selected = true;
    }
    app.dispatch_actions(&[V2Action::LegatoNotes { clip_id: midi_cid }]);
    assert!(purloom_core::validate_project(app.studio().project()).is_ok());

    for n in &mut app.workbench_mut().vm.midi_notes {
        n.selected = true;
    }
    app.dispatch_actions(&[V2Action::HumanizeNotes {
        clip_id: midi_cid,
        timing_ticks: 18,
        velocity_delta: 10,
    }]);
    assert!(purloom_core::validate_project(app.studio().project()).is_ok());

    for n in &mut app.workbench_mut().vm.midi_notes {
        n.selected = true;
    }
    let total_len_before: i64 = app
        .studio()
        .project()
        .note_clip(ClipId(midi_cid))
        .unwrap()
        .notes()
        .iter()
        .map(|n| n.length.0)
        .sum();
    app.dispatch_actions(&[V2Action::ScaleNoteTiming {
        clip_id: midi_cid,
        factor: 2.0,
    }]);
    let total_len_after: i64 = app
        .studio()
        .project()
        .note_clip(ClipId(midi_cid))
        .unwrap()
        .notes()
        .iter()
        .map(|n| n.length.0)
        .sum();
    assert!(
        total_len_after > total_len_before,
        "ScaleNoteTiming(2.0) (Half-Speed) must lengthen note durations ({total_len_before} -> {total_len_after})"
    );
    assert!(purloom_core::validate_project(app.studio().project()).is_ok());
}

#[test]
fn fixed_grid_lanes_toggle_and_one_click_parallel_branch_build_real_suite_and_undo() {
    use purloom_features::{actions_menu, device_dock, selection_bar};
    use purloom_ui_core::{InputEvent, Modifiers, PointerButton, WidgetId};

    let mut app = V2HeadlessApp::new_starter(null_services()).unwrap();
    app.dispatch_actions(&[V2Action::AddTrack {
        kind: TrackKindVm::Midi,
        name: Some("GridLanes".to_owned()),
    }]);
    let tid = app.vm().selected_track_id;
    app.dispatch_actions(&[
        V2Action::AddDevice {
            track_id: tid,
            kind: "purloom.wavetable-synth".to_owned(),
        },
        V2Action::AddDevice {
            track_id: tid,
            kind: "purloom.peq".to_owned(),
        },
        V2Action::AddDevice {
            track_id: tid,
            kind: "purloom.gain".to_owned(),
        },
    ]);
    assert_eq!(app.vm().devices.len(), 3);

    for win_w in [1600.0_f32, 2200.0_f32] {
        let regions = purloom_features::compute_shell_regions_for_vm(
            purloom_gfx::Rect::new(0.0, 0.0, win_w, 1080.0),
            &app.workbench().workspace,
            app.vm(),
        );
        let dock_l = device_dock::layout_dock(
            regions.bottom.unwrap(),
            app.vm(),
            &app.workbench().workspace,
        );
        assert_eq!(dock_l.cards.len(), 3);
        assert!((dock_l.cards[0].rect.width - 324.0).abs() < 0.5);
        assert!((dock_l.cards[1].rect.width - 216.0).abs() < 0.5);
        assert!((dock_l.cards[2].rect.width - 108.0).abs() < 0.5);
        assert!((dock_l.cards[0].rect.height - device_dock::GRID_LANE_H).abs() < 1.0);
    }

    let click_widget = |app: &mut V2HeadlessApp, id: WidgetId, t0: f64| {
        let _ = app.tick(1920, 1080, 1.0, 1.0 / 60.0, &[], t0);
        let pos = app
            .workbench()
            .hit_stack()
            .get(id)
            .unwrap_or_else(|| panic!("missing hit region for {id:?}"))
            .rect
            .center();
        let evs = [
            InputEvent::PointerMove {
                pos,
                time: t0 + 0.01,
            },
            InputEvent::PointerDown {
                pos,
                button: PointerButton::Primary,
                mods: Modifiers::default(),
                time: t0 + 0.02,
            },
            InputEvent::PointerUp {
                pos,
                button: PointerButton::Primary,
                time: t0 + 0.04,
            },
        ];
        app.tick(1920, 1080, 1.0, 1.0 / 60.0, &evs, t0 + 0.05)
    };

    click_widget(&mut app, device_dock::ID_DOCK_LANES_TOGGLE, 0.10);
    assert!(
        (app.workbench().workspace.bottom_height - 412.0).abs() < 0.5,
        "clicking the lanes toggle must expand dock to 2-lane height"
    );
    let regions_2x = purloom_features::compute_shell_regions_for_vm(
        purloom_gfx::Rect::new(0.0, 0.0, 1920.0, 1080.0),
        &app.workbench().workspace,
        app.vm(),
    );
    let dock_2x = device_dock::layout_dock(
        regions_2x.bottom.unwrap(),
        app.vm(),
        &app.workbench().workspace,
    );
    assert!(dock_2x.parallel_lane.is_some());
    assert!(
        (dock_2x.cards[0].rect.height - device_dock::GRID_LANE_H).abs() < 1.0,
        "leaf cards must keep fixed 1-lane height even when dock unfolds to 2 lanes"
    );

    click_widget(&mut app, device_dock::ID_DOCK_ADD_PARALLEL_LANE, 0.30);
    app.poll_and_sync(0.36);
    let cont_dev = app
        .vm()
        .devices
        .iter()
        .find(|d| d.container.is_some())
        .expect("clicking the parallel-lane button must create a 2D parallel container");
    assert_eq!(cont_dev.container.as_ref().unwrap().layers.len(), 2);
    assert!(purloom_core::validate_project(app.studio().project()).is_ok());

    let dock_cont = device_dock::layout_dock(
        regions_2x.bottom.unwrap(),
        app.vm(),
        &app.workbench().workspace,
    );
    let cont_card = dock_cont
        .cards
        .iter()
        .find(|c| c.device_id == cont_dev.id)
        .unwrap();
    assert!(
        cont_card.rect.height > 320.0,
        "2D container card must unfold vertically across both lanes in 2-lane mode"
    );

    app.dispatch_actions(&[V2Action::Undo]);
    app.poll_and_sync(0.45);
    assert!(app.vm().devices.iter().all(|d| d.container.is_none()));

    let existing_clip = app.vm().clips.first().cloned().expect("starter clip");
    app.dispatch_actions(&[
        V2Action::SelectTrack(existing_clip.track_id),
        V2Action::SelectClip(existing_clip.id),
    ]);
    click_widget(&mut app, selection_bar::ID_SELBAR_CUSTOMIZE, 0.60);
    assert!(app.workbench().actions_menu_open);
    assert_eq!(
        app.workbench().actions_menu_zone,
        actions_menu::ActionsMenuZone::Arrange
    );
}

#[test]
fn right_sidebar_assistant_reports_selected_track_and_project_without_edits() {
    let mut app = V2HeadlessApp::new_starter(null_services()).unwrap();
    for track in [0, 1] {
        let id = app.vm().tracks[track].id;
        let name = app.vm().tracks[track].name.clone();
        app.dispatch_actions(&[V2Action::SelectTrack(id)]);
        app.dispatch_actions(&[V2Action::RunAssistantPrompt("延迟检查".into())]);
        assert!(app.vm().assistant_response.contains(&name));
        assert!(app.vm().assistant_response.contains("延迟"));
    }
    app.dispatch_actions(&[V2Action::RunAssistantPrompt("工程概览".into())]);
    assert!(app
        .vm()
        .assistant_response
        .contains(&format!("{} 条轨道", app.vm().tracks.len())));
    app.dispatch_actions(&[V2Action::RunAssistantPrompt("混音响度".into())]);
    assert!(app.vm().assistant_response.contains("主总线"));
    app.dispatch_actions(&[V2Action::RunAssistantPrompt("和弦分析".into())]);
    assert!(app.vm().assistant_response.contains("和弦"));
    app.dispatch_actions(&[V2Action::RunAssistantPrompt("帮我生成一段旋律".into())]);
    assert!(app.vm().assistant_response.contains("未识别"));
    assert!(!app.studio().is_dirty());
}

#[test]
fn browser_group_search_reaches_the_live_instrument_catalog() {
    let mut app = V2HeadlessApp::new_starter(null_services()).unwrap();
    app.dispatch_actions(&[V2Action::SetBrowserCategory(BrowserCategory::Devices)]);
    let mut instruments = Vec::new();
    for query in ["乐器", "Instruments", "合成器"] {
        app.dispatch_actions(&[V2Action::SetBrowserQuery(query.into())]);
        let items = &app.vm().browser_items;
        assert!(!items.is_empty());
        assert!(items
            .iter()
            .all(|i| i.category == BrowserCategory::Instruments));
        let keys: Vec<_> = items.iter().map(|i| i.entry_key.clone()).collect();
        if instruments.is_empty() {
            instruments = keys;
        } else {
            assert_eq!(keys, instruments);
        }
    }
    assert!(!app.studio().is_dirty());
}
