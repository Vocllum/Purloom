#![cfg(target_os = "linux")]

#[allow(unused_imports)]
mod e2e_r2_support;

use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use e2e_r2_support::{read_wav_f32, HeadlessStudio, TempDir};
use purloom_app::studio::{
    BounceTarget, FreezeOptions, NoticeKind, Request, Services, Studio, StudioEvent,
};
use purloom_app::ExportRequest;
use purloom_audio_io::{encode_wav, Dither, OutputFormat, SampleFormat};
use purloom_core::{SavedInsertFormat, Tick};
use purloom_engine::{ExportRange, ExportRate};
use purloom_plugin_host::{
    resolve_worker_binary, ParamChange, PluginDescriptor, PluginFormat, PluginOpaqueState,
    PluginWorkerSupervisor, SupervisorConfig, WorkerPluginSpec,
};

const RATE: u32 = 48_000;
const FRAMES: usize = 12_000;
const END: Tick = Tick(480);
const SLOT: u64 = 67;
const GAIN: f32 = 0.625;

fn build_fixture(plugins: &TempDir) {
    let source = plugins.join("gain.c");
    fs::write(&source, include_str!("fixtures/clap_gain.c")).unwrap();
    let result = Command::new("cc")
        .args([
            "-std=c11", "-fPIC", "-shared", "-Wall", "-Wextra", "-Werror",
        ])
        .arg(source)
        .arg("-o")
        .arg(plugins.join("Stereo Gain.clap"))
        .output()
        .expect("native CLAP delivery test requires a Linux C11 compiler (cc)");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

fn assert_worker(plugins: &TempDir, op: char) {
    let trace = fs::read_to_string(plugins.join("gain.c.trace")).unwrap();
    let pid = trace
        .lines()
        .rev()
        .find_map(|line| {
            let (tag, pid) = line.split_once(' ')?;
            tag.starts_with(op).then(|| pid.parse::<u32>().unwrap())
        })
        .unwrap_or_else(|| panic!("missing {op} in {trace:?}"));
    assert_ne!(pid, std::process::id(), "{trace:?}");
}

fn config() -> SupervisorConfig {
    let binary =
        resolve_worker_binary(None).expect("build purloom-plugin-worker before native tests");
    SupervisorConfig::default()
        .with_worker_binary(binary)
        .with_process_timeout(Duration::from_secs(5))
}

fn scan(song: &mut HeadlessStudio, plugins: &TempDir) -> PluginDescriptor {
    let [desc]: [PluginDescriptor; 1] = song
        .studio
        .scan_external_plugins(&[plugins.path().to_path_buf()])
        .try_into()
        .unwrap();
    assert_eq!(desc.format, PluginFormat::Clap);
    assert_eq!(desc.path, plugins.join("Stereo Gain.clap"));
    assert_eq!(desc.stable_id, "org.purloom.fixture.stereo-gain");
    assert_worker(plugins, 'I');
    desc
}

fn preset(desc: &PluginDescriptor) -> PluginOpaqueState {
    let mut worker = PluginWorkerSupervisor::spawn(
        config().with_audio_format(RATE, 64),
        WorkerPluginSpec::Clap {
            path: desc.path.clone(),
            stable_id: desc.stable_id.clone(),
        },
    )
    .unwrap();
    let input = [0.5; 128];
    let mut output = [0.; 128];
    assert_eq!(
        worker.process_stereo_block(&input, &mut output, &[]).fault,
        None
    );
    assert_eq!(output, [0.25; 128]);
    let change = ParamChange {
        sample_offset: 0,
        param_id: 7,
        value: GAIN.into(),
    };
    assert_eq!(
        worker
            .process_stereo_block(&input, &mut output, &[change])
            .fault,
        None
    );
    assert_eq!(output, [0.5 * GAIN; 128]);
    let bytes = worker.save_state().unwrap();
    assert_eq!(&bytes[..4], b"GAIN");
    assert_eq!(&bytes[4..], &GAIN.to_ne_bytes());
    PluginOpaqueState::new(desc.format, &desc.stable_id, &desc.version, bytes, 7)
}

fn signal() -> Vec<f32> {
    let mut pcm = vec![0.0; 2 * FRAMES];
    for (i, pair) in pcm.chunks_exact_mut(2).enumerate().take(10_000).skip(2_000) {
        pair[0] = ((i % 41) as f32 - 20.0) / 64.0;
        pair[1] = if i % 127 == 0 { 0.5 } else { -0.125 };
    }
    pcm
}

fn assert_gain(path: &Path, source: &[f32], gain: f32) {
    let (spec, pcm) = read_wav_f32(path);
    assert_eq!(
        (spec.sample_rate, spec.channels, spec.frames, spec.format),
        (RATE, 2, FRAMES as u64, SampleFormat::Float32)
    );
    assert_eq!(pcm.len(), source.len());
    for (i, (&got, &dry)) in pcm.iter().zip(source).enumerate() {
        let expected = dry * gain;
        assert!(
            (got - expected).abs() < 1e-6,
            "{path:?} frame {} channel {}: got {got}, expected {expected}",
            i / 2,
            i % 2
        );
    }
}

fn request(output: &Path) -> ExportRequest {
    ExportRequest {
        output: output.to_owned(),
        engine_rate: RATE,
        rate: ExportRate::Hz(RATE),
        format: OutputFormat::Float32,
        dither: Some(Dither::None),
        range: ExportRange::Ticks(Tick(0)..END),
    }
}

fn export(song: &mut HeadlessStudio, name: &str, source: &[f32], gain: f32) {
    let path = song.temp.join(name);
    let result = song.studio.start_export(request(&path));
    assert!(result.message.is_none(), "{result:?}");
    song.until("render CLAP project", |s| s.export_progress().is_none());
    let events = song.events();
    let report = events
        .iter()
        .find_map(|event| match event {
            StudioEvent::ExportFinished(summary) if summary.path == path => Some(summary),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{events:?}"));
    assert_eq!(report.frames, FRAMES as u64);
    assert_eq!(
        (report.audible_errors, report.clipped, report.sanitized),
        (0, 0, 0)
    );
    assert_gain(&path, source, gain);
}

#[test]
fn saved_insert_clap_recovers_the_live_gain_after_a_partial_snapshot_failure() {
    let plugins = TempDir::new("clap-stereo");
    build_fixture(&plugins);
    let mut song = HeadlessStudio::new("clap-delivery", RATE);
    let folder = song.temp.join("song");
    song.studio.request(Request::New {
        folder: folder.clone(),
    });
    song.idle();
    let source = signal();
    let wav = song.temp.join("stereo.wav");
    fs::write(
        &wav,
        encode_wav(&source, 2, RATE, OutputFormat::Float32, Dither::None).unwrap(),
    )
    .unwrap();
    song.studio.request(Request::Import { files: vec![wav] });
    song.idle();
    assert_eq!(song.studio.project().clips().len(), 1);
    let clip = *song.studio.project().clips().values().next().unwrap();
    let track = clip.track;
    assert_eq!((clip.start, clip.source_frames), (Tick(0), FRAMES as i64));
    song.settle_audio();
    export(&mut song, "dry.wav", &source, 1.0);

    song.studio.configure_plugin_worker(config());
    let desc = scan(&mut song, &plugins);
    let applied = preset(&desc);
    song.studio
        .insert_external_plugin(SLOT, track, desc.clone())
        .unwrap();
    song.settle_audio();
    song.studio
        .save_external_plugin_state(SLOT, applied.clone());
    song.studio.recover_external_plugin(SLOT).unwrap();
    song.settle_audio();
    export(&mut song, "applied.wav", &source, GAIN);
    let trace = plugins.join("gain.c.trace");
    fs::write(&trace, "").unwrap();
    let history = song.studio.history().undo_len();
    song.studio.request_insert_snapshot(SLOT).unwrap();
    song.until("capture CLAP worker", |s| !s.insert_job_pending());
    assert_worker(&plugins, 'S');
    assert!(
        song.studio.saved_insert_connected(track),
        "{:?}",
        song.events()
    );
    let saved = song.studio.project().saved_insert(track).unwrap().clone();
    assert_eq!(saved.slot_id, SLOT);
    assert_eq!(saved.format, SavedInsertFormat::Clap);
    assert_eq!(
        (&saved.stable_id, &saved.version),
        (&desc.stable_id, &desc.version)
    );
    assert_eq!(saved.state.as_ref(), applied.verified_bytes().unwrap());
    assert_eq!(saved.state_hash, applied.blake3_hash);
    assert_eq!(song.studio.history().undo_len(), history + 1);

    let revision = song.studio.revision();
    let fault = plugins.join("gain.c.fail");
    fs::write(&fault, "fail after header").unwrap();
    song.events();
    song.studio.request_insert_snapshot(SLOT).unwrap();
    song.until("reject partial CLAP snapshot", |s| !s.insert_job_pending());
    assert_worker(&plugins, 'F');
    let events = song.events();
    let warned = events.iter().any(|event| {
        matches!(
            event,
            StudioEvent::Notice {
                kind: NoticeKind::Error | NoticeKind::Warning,
                text,
            } if !text.is_empty()
        )
    });
    assert!(warned, "{events:?}");
    assert_eq!(song.studio.project().saved_insert(track), Some(&saved));
    assert_eq!(song.studio.revision(), revision);
    assert_eq!(song.studio.history().undo_len(), history + 1);
    assert!(song.studio.saved_insert_connected(track));
    fs::remove_file(fault).unwrap();
    song.studio.request(Request::Save);
    song.idle();
    assert!(!song.studio.is_dirty());
    drop(song.studio);
    drop(song.playback.borrow_mut().take());

    fs::write(&trace, "").unwrap();
    song.studio = Studio::open_folder(&folder, Services::headless()).unwrap();
    song.idle();
    assert_eq!(song.studio.project().clips().get(&clip.id), Some(&clip));
    assert_eq!(song.studio.project().saved_insert(track), Some(&saved));
    assert!(!song.studio.saved_insert_connected(track));
    assert!(song.studio.external_plugin_status(SLOT).is_none());
    let blocked = song.temp.join("blocked.wav");
    assert!(song
        .studio
        .start_export(request(&blocked))
        .message
        .is_some());
    assert!(song.studio.export_progress().is_none());
    assert!(!blocked.exists());
    song.studio.configure_plugin_worker(config());
    assert!(song
        .studio
        .request_saved_insert_restore(track, desc)
        .is_err());
    assert!(!song.studio.insert_job_pending());
    assert_eq!(fs::read_to_string(&trace).unwrap(), "");

    let local = scan(&mut song, &plugins);
    fs::write(&trace, "").unwrap();
    let history = song.studio.history().undo_len();
    song.studio
        .request_saved_insert_restore(track, local)
        .unwrap();
    song.until("restore scanned CLAP state", |s| !s.insert_job_pending());
    assert_worker(&plugins, 'L');
    assert!(
        song.studio.saved_insert_connected(track),
        "{:?}",
        song.events()
    );
    assert_eq!(song.studio.project().saved_insert(track), Some(&saved));
    assert_eq!(song.studio.history().undo_len(), history);
    assert!(!song.studio.is_dirty());
    export(&mut song, "restored.wav", &source, GAIN);
    let print = song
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
    assert_ne!(print.target_track_id, track);
    assert_eq!((print.replaced_clips, print.frames), (0, FRAMES as i64));
    assert_gain(&folder.join(print.rel_path), &source, GAIN);
    assert_eq!(song.studio.project().clips().get(&clip.id), Some(&clip));
    assert_eq!(song.studio.project().saved_insert(track), Some(&saved));
}

#[test]
fn saved_insert_undo_cannot_label_a_new_default_instance_as_the_saved_preset() {
    undo_reused_slot(true);
}

#[test]
fn saved_insert_undo_cannot_capture_a_slot_already_restored_on_another_track() {
    undo_reused_slot(false);
}

fn undo_reused_slot(same_track: bool) {
    use purloom_app::V2HeadlessApp;
    use purloom_features::V2Action;
    use std::sync::Arc;
    use std::time::Instant;

    fn wait(app: &mut V2HeadlessApp) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            app.poll_and_sync(0.0);
            if !app.studio().insert_job_pending() && app.studio().export_progress().is_none() {
                return;
            }
            assert!(Instant::now() < deadline, "{:?}", app.notices());
            std::thread::yield_now();
        }
    }

    fn render(app: &mut V2HeadlessApp, path: &Path, source: &[f32], gain: f32) {
        let result = app.studio_mut().start_export(request(path));
        assert!(result.message.is_none(), "{result:?}");
        wait(app);
        assert_gain(path, source, gain);
    }

    let plugins = TempDir::new("clap-reused-slot");
    build_fixture(&plugins);
    let mut song = HeadlessStudio::new("clap-preset-history", RATE);
    let folder = song.temp.join("song");
    song.studio.request(Request::New {
        folder: folder.clone(),
    });
    song.idle();
    let source = signal();
    let wav = song.temp.join("input.wav");
    fs::write(
        &wav,
        encode_wav(&source, 2, RATE, OutputFormat::Float32, Dither::None).unwrap(),
    )
    .unwrap();
    song.studio.request(Request::Import { files: vec![wav] });
    song.idle();
    song.settle_audio();
    let track = song.studio.project().clips().values().next().unwrap().track;
    let target = if same_track {
        track
    } else {
        purloom_core::TrackId(
            song.commit(purloom_core::Command::AddTrack {
                name: "Other".into(),
            })
            .changes
            .created[0],
        )
    };
    let slot_id = song.studio.project().next_id();
    song.studio.configure_plugin_worker(config());
    let desc = scan(&mut song, &plugins);
    let applied = preset(&desc);
    song.studio
        .insert_external_plugin(slot_id, track, desc.clone())
        .unwrap();
    song.settle_audio();
    song.studio
        .save_external_plugin_state(slot_id, applied.clone());
    song.studio.recover_external_plugin(slot_id).unwrap();
    song.settle_audio();
    song.studio.request_insert_snapshot(slot_id).unwrap();
    song.until("capture non-default gain", |s| !s.insert_job_pending());
    let saved = song.studio.project().saved_insert(track).unwrap().clone();
    assert_eq!(saved.state.as_ref(), applied.verified_bytes().unwrap());
    song.studio.request(Request::Save);
    song.idle();
    assert!(!song.studio.is_dirty());
    drop(song.studio);
    drop(song.playback.borrow_mut().take());

    let mut app = V2HeadlessApp::open_folder(&folder, Services::headless()).unwrap();
    app.studio_mut().configure_plugin_worker(config());
    app.dispatch_actions(&[V2Action::SelectTrack(track.0)]);
    assert_eq!(app.studio().project().saved_insert(track), Some(&saved));
    app.dispatch_actions(&[V2Action::ForgetSavedInsert {
        track: track.0,
        slot_id,
    }]);
    assert!(app.studio().project().saved_insert(track).is_none());
    let edits = app.studio().history().undo_len();
    app.dispatch_actions(&[V2Action::InsertClapPlugin {
        track_id: target.0,
        uid_or_path: desc.path.to_str().unwrap().to_owned(),
    }]);
    assert_eq!(app.studio().history().undo_len(), edits);
    let instance = Arc::clone(
        app.studio()
            .external_plugin_monitor(slot_id)
            .expect("reassigned local slot"),
    );
    let before_undo = if same_track { 0.5 } else { 1.0 };
    render(
        &mut app,
        &song.temp.join("default.wav"),
        &source,
        before_undo,
    );

    app.dispatch_actions(&[V2Action::Undo]);
    assert_eq!(app.studio().project().saved_insert(track), Some(&saved));
    assert!(!app.studio().saved_insert_connected(track));
    if same_track {
        let card = app.vm().settings.selected_insert.as_ref().unwrap();
        assert!(
            card.saved && !card.connected && !card.can_snapshot,
            "{card:?}"
        );
    }
    let revision = app.studio().revision();
    assert!(app.studio_mut().request_insert_snapshot(slot_id).is_err());
    app.dispatch_actions(&[V2Action::SnapshotExternalInsert {
        track: target.0,
        slot_id,
    }]);
    wait(&mut app);
    assert_eq!(app.studio().revision(), revision);
    assert_eq!(app.studio().project().saved_insert(track), Some(&saved));
    assert!(!app.studio().insert_job_pending());
    assert!(app.studio().can_redo());
    let blocked = song.temp.join("mismatch.wav");
    assert!(app
        .studio_mut()
        .start_export(request(&blocked))
        .message
        .is_some());
    assert!(app.studio().export_progress().is_none());
    assert!(!blocked.exists());

    app.dispatch_actions(&[V2Action::Redo]);
    assert!(app.studio().project().saved_insert(track).is_none());
    render(
        &mut app,
        &song.temp.join("default-again.wav"),
        &source,
        before_undo,
    );
    app.dispatch_actions(&[V2Action::Undo]);
    assert_eq!(app.studio().project().saved_insert(track), Some(&saved));
    assert!(Arc::ptr_eq(
        &instance,
        app.studio().external_plugin_monitor(slot_id).unwrap()
    ));
    app.dispatch_actions(&[V2Action::SelectTrack(track.0)]);
    let selected = app.vm().settings.selected_insert.as_ref().unwrap();
    let conflict = selected
        .conflict
        .as_ref()
        .expect("must resolve before reconnecting");
    assert_eq!(conflict.live_track, target.0);
    assert_eq!(conflict.live_slot, slot_id);
    let epoch = conflict.epoch;
    let revision = conflict.revision;
    let release = |epoch, revision| V2Action::ReleaseInsertConflict {
        track: track.0,
        slot_id,
        live_track: target.0,
        live_slot: slot_id,
        epoch,
        revision,
    };
    app.dispatch_actions(&[release(epoch + 1, revision), release(epoch, revision + 1)]);
    assert!(Arc::ptr_eq(
        &instance,
        app.studio().external_plugin_monitor(slot_id).unwrap()
    ));
    assert!(app.studio_mut().recover_external_plugin(slot_id).is_err());
    app.dispatch_actions(&[release(epoch, revision)]);
    assert!(app.studio().external_plugin_monitor(slot_id).is_none());
    assert_eq!(app.studio().project().saved_insert(track), Some(&saved));
    app.dispatch_actions(&[V2Action::RestoreSavedInsert {
        track: track.0,
        slot_id,
    }]);
    wait(&mut app);
    assert!(
        app.studio().saved_insert_connected(track),
        "{:?}",
        app.notices()
    );
    app.dispatch_actions(&[release(epoch, revision)]);
    assert!(app.studio().saved_insert_connected(track));
    let card = app.vm().settings.selected_insert.as_ref().unwrap();
    assert!(card.saved && card.connected && card.can_snapshot && !card.busy);
    assert_eq!(app.studio().project().saved_insert(track), Some(&saved));
    assert!(app.studio().can_redo());
    render(
        &mut app,
        &song.temp.join("actual-preset.wav"),
        &source,
        GAIN,
    );
}

#[test]
fn saved_insert_crashed_clap_reconnects_only_after_a_successful_current_restore() {
    assert_closed_loop_recovery("crash", purloom_plugin_host::PluginStatus::Crashed);
}

#[test]
fn saved_insert_auto_bypassed_clap_can_reconnect_after_a_process_error() {
    assert_closed_loop_recovery("bad", purloom_plugin_host::PluginStatus::Bypassed);
}

fn assert_closed_loop_recovery(fault: &str, expected: purloom_plugin_host::PluginStatus) {
    use e2e_r2_support::MS;
    use purloom_app::{QueuedV2Dialogs, V2Controller};
    use purloom_features::V2Action;
    use std::sync::Arc;
    use std::time::Instant;

    fn wait(app: &mut V2Controller, now: &mut f64) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            *now += 0.125;
            app.poll_and_sync(*now);
            if !app.studio().insert_job_pending() && app.studio().export_progress().is_none() {
                return;
            }
            assert!(Instant::now() < deadline, "{:?}", app.notices());
            std::thread::yield_now();
        }
    }

    let plugins = TempDir::new("clap-disconnected-worker");
    build_fixture(&plugins);
    let mut song = HeadlessStudio::new("clap-recover-gain", RATE);
    song.studio.request(Request::New {
        folder: song.temp.join("song"),
    });
    song.idle();
    let source = signal();
    let wav = song.temp.join("source.wav");
    fs::write(
        &wav,
        encode_wav(&source, 2, RATE, OutputFormat::Float32, Dither::None).unwrap(),
    )
    .unwrap();
    song.studio.request(Request::Import { files: vec![wav] });
    song.idle();
    song.settle_audio();
    let track = song.studio.project().clips().values().next().unwrap().track;
    song.studio.configure_plugin_worker(config());
    let desc = scan(&mut song, &plugins);
    let applied = preset(&desc);
    song.studio
        .insert_external_plugin(SLOT, track, desc)
        .unwrap();
    song.settle_audio();
    song.studio
        .save_external_plugin_state(SLOT, applied.clone());
    song.studio.recover_external_plugin(SLOT).unwrap();
    song.settle_audio();
    song.studio.request_insert_snapshot(SLOT).unwrap();
    song.until("capture gain before the fault", |s| !s.insert_job_pending());
    let saved = song.studio.project().saved_insert(track).unwrap().clone();
    assert_eq!(saved.state.as_ref(), applied.verified_bytes().unwrap());
    assert_worker(&plugins, 'L');
    let failed = Arc::clone(song.studio.external_plugin_monitor(SLOT).unwrap());
    let generation = failed.generation();
    let port = song.port();
    let mut now = song.now;
    let mut app = V2Controller::new(song.studio, None, true, Box::<QueuedV2Dialogs>::default());
    app.dispatch_actions(&[V2Action::SelectTrack(track.0)]);
    wait(&mut app, &mut now);
    assert!(app.studio().saved_insert_connected(track));

    let trace = plugins.join("gain.c.trace");
    let crash = plugins.join(&format!("gain.c.{fault}"));
    fs::write(&crash, "force processing fault").unwrap();
    app.studio_mut().set_play_start(120.0);
    app.dispatch_actions(&[V2Action::TogglePlay]);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !failed.is_auto_bypassed() {
        port.advance(2 * MS);
        port.render(96);
        now += 0.002;
        app.poll_and_sync(now);
        assert!(
            Instant::now() < deadline,
            "worker fault was not published: {failed:?}, {:?}",
            app.notices()
        );
        std::thread::yield_now();
    }
    assert_worker(&plugins, if fault == "crash" { 'X' } else { 'E' });
    fs::remove_file(crash).unwrap();
    app.dispatch_actions(&[V2Action::Stop]);
    for _ in 0..8 {
        port.advance(10 * MS);
        port.render(480);
        wait(&mut app, &mut now);
        if app.studio().audio().is_some_and(|a| !a.playing) {
            break;
        }
    }
    assert!(
        app.studio().audio().is_some_and(|a| !a.playing),
        "the simulated port must acknowledge stop"
    );
    assert_eq!(failed.status(), expected);
    assert_eq!(failed.fault_count(), 1);

    let still_faulted = |app: &V2Controller| {
        assert!(Arc::ptr_eq(
            &failed,
            app.studio().external_plugin_monitor(SLOT).unwrap()
        ));
        assert_eq!(failed.generation(), generation);
        assert!(failed.is_auto_bypassed());
        assert!(!app.studio().saved_insert_connected(track));
        assert_eq!(app.studio().project().saved_insert(track), Some(&saved));
    };
    let restore = |app: &mut V2Controller| {
        app.dispatch_actions(&[V2Action::RestoreSavedInsert {
            track: track.0,
            slot_id: SLOT,
        }]);
        assert!(app.studio().insert_job_pending(), "{:?}", app.notices());
        still_faulted(app);
    };
    still_faulted(&app);
    let card = app.vm().settings.selected_insert.as_ref().unwrap();
    assert!(
        card.saved && !card.connected && !card.can_snapshot && card.conflict.is_none(),
        "{card:?}"
    );
    assert!(app.studio_mut().request_insert_snapshot(SLOT).is_err());
    let refused = song.temp.join("no-dry.wav");
    assert!(app
        .studio_mut()
        .start_export(request(&refused))
        .message
        .is_some());
    assert!(!refused.exists());

    let reject = plugins.join("gain.c.reject");
    fs::write(&reject, "refuse state").unwrap();
    let revision = app.studio().revision();
    restore(&mut app);
    wait(&mut app, &mut now);
    assert_worker(&plugins, 'R');
    fs::remove_file(reject).unwrap();
    still_faulted(&app);
    assert_eq!(app.studio().revision(), revision);

    fs::write(&trace, "").unwrap();
    restore(&mut app);
    assert!(
        app.studio_mut()
            .commit(purloom_core::Command::RenameTrack {
                id: track,
                name: "Newer edit".into()
            })
            .changed
    );
    wait(&mut app, &mut now);
    assert_worker(&plugins, 'L');
    still_faulted(&app);
    assert_eq!(
        app.studio().project().track(track).unwrap().name,
        "Newer edit"
    );

    fs::write(&trace, "").unwrap();
    let revision = app.studio().revision();
    let edits = app.studio().history().undo_len();
    restore(&mut app);
    wait(&mut app, &mut now);
    assert_worker(&plugins, 'L');
    let healthy = app.studio().external_plugin_monitor(SLOT).unwrap();
    assert!(!Arc::ptr_eq(&failed, healthy));
    assert_eq!(healthy.generation(), generation.next());
    assert_eq!(healthy.status(), purloom_plugin_host::PluginStatus::Ready);
    assert_eq!(healthy.fault_count(), 0);
    assert!(app.studio().saved_insert_connected(track));
    assert_eq!(app.studio().project().saved_insert(track), Some(&saved));
    assert_eq!(app.studio().history().undo_len(), edits);
    assert_eq!(app.studio().revision(), revision);
    let card = app.vm().settings.selected_insert.as_ref().unwrap();
    assert!(
        card.saved && card.connected && card.can_snapshot && card.conflict.is_none(),
        "{card:?}"
    );
    fs::write(&trace, "").unwrap();
    port.advance(10 * MS);
    port.render(480);
    wait(&mut app, &mut now);
    app.studio_mut().request_insert_snapshot(SLOT).unwrap();
    wait(&mut app, &mut now);
    assert_worker(&plugins, 'S');
    assert_eq!(app.studio().project().saved_insert(track), Some(&saved));
    assert_eq!(app.studio().revision(), revision);
    let rendered = song.temp.join("recovered.wav");
    let result = app.studio_mut().start_export(request(&rendered));
    assert!(result.message.is_none(), "{result:?}");
    wait(&mut app, &mut now);
    assert_gain(&rendered, &source, GAIN);
}

fn temporary_clap_reload_requires_the_original_pin(revoked: bool) {
    use purloom_core::{Command as Edit, TrackId};
    use std::sync::Arc;

    let plugins = TempDir::new("temporary-pin-fixture");
    build_fixture(&plugins);
    let mut song = HeadlessStudio::new("temporary-pin-project", RATE);
    song.studio.request(Request::New {
        folder: song.temp.join("song"),
    });
    song.idle();
    let track = TrackId(
        song.commit(Edit::AddTrack {
            name: "First".into(),
        })
        .changes
        .created[0],
    );
    song.settle_audio();
    song.studio.configure_plugin_worker(config());
    let desc = scan(&mut song, &plugins);
    song.studio
        .insert_external_plugin(SLOT, track, desc.clone())
        .unwrap();
    song.settle_audio();
    assert!(song.studio.project().saved_insert(track).is_none());
    let live = Arc::clone(song.studio.external_plugin_monitor(SLOT).unwrap());
    let generation = live.generation();
    let revision = song.studio.revision();
    let original = plugins.join("original.bin");
    let trace = plugins.join("gain.c.trace");
    if revoked {
        assert!(song.studio.scan_external_plugins(&[]).is_empty());
    } else {
        fs::rename(&desc.path, &original).unwrap();
        let mut bytes = fs::read(&original).unwrap();
        bytes.extend_from_slice(b"changed after temporary insert");
        fs::write(&desc.path, bytes).unwrap();
        fs::write(&trace, "").unwrap();
        assert_eq!(scan(&mut song, &plugins), desc);
    }

    fs::write(&trace, "").unwrap();
    let result = song.studio.recover_external_plugin(SLOT);
    let calls = fs::read_to_string(&trace).unwrap();
    assert!(calls.is_empty(), "unexpected worker calls: {calls:?}");
    assert!(result.is_err(), "a temporary slot must retain its pin");
    assert!(Arc::ptr_eq(
        &live,
        song.studio.external_plugin_monitor(SLOT).unwrap()
    ));
    assert_eq!(live.generation(), generation);
    assert_eq!(song.studio.revision(), revision);
    assert!(song.studio.project().saved_insert(track).is_none());

    if !revoked {
        fs::rename(original, &desc.path).unwrap();
    }
    assert_eq!(
        song.studio
            .scan_external_plugins(&[plugins.path().to_owned()])
            .as_slice(),
        std::slice::from_ref(&desc)
    );
    fs::write(&trace, "").unwrap();
    let (fence, _) = song.studio.recover_external_plugin(SLOT).unwrap();
    assert_worker(&plugins, 'I');
    assert_eq!(fence.worker_generation, generation.next());
}

#[test]
fn temporary_clap_reload_rejects_revoked_scan_before_initialization() {
    temporary_clap_reload_requires_the_original_pin(true);
}

#[test]
fn temporary_clap_reload_rejects_another_binary_with_the_same_descriptor() {
    temporary_clap_reload_requires_the_original_pin(false);
}
