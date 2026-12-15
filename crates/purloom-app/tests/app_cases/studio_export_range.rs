use crate::export_job_common;
use crate::lifecycle_support;
use crate::studio_export_support;

use std::fs;

use purloom_app::lifecycle::project_file;
use purloom_app::studio::StudioEvent;
use purloom_app::{AppAction as A, Applied, ExportRequest};
use purloom_audio_io::{SampleFormat, WavReader};
use purloom_core::{Tick, MAX_TIME};
use purloom_engine::ExportRange;

use export_job_common::partials;
use studio_export_support::{ends, Rig};

const RATE: u32 = 44_100;
const START: i64 = 3_840;
const END: i64 = 11_520;

fn ranged(rig: &Rig, file: &str, start: i64, end: i64) -> ExportRequest {
    ExportRequest {
        range: ExportRange::Ticks(Tick(start)..Tick(end)),
        ..rig.request(file)
    }
}

fn frames_between(rig: &Rig, start: i64, end: i64) -> u64 {
    let map = rig.studio.project().tempo_map().at_rate(RATE).unwrap();
    (map.frame_at(Tick(end)) - map.frame_at(Tick(start))) as u64
}

fn written(path: &std::path::Path) -> (u32, u16, SampleFormat, u64, u64) {
    let length = fs::metadata(path).unwrap().len();
    let spec = WavReader::new(fs::File::open(path).unwrap())
        .unwrap()
        .spec();
    (
        spec.sample_rate,
        spec.channels,
        spec.format,
        spec.frames,
        length,
    )
}

#[test]
fn a_tick_range_in_the_request_reaches_the_engine_and_writes_exactly_those_frames() {
    let mut rig = Rig::new("range-reaches", None);
    let request = ranged(&rig, "loop.wav", START, END);
    let output = request.output.clone();
    let (expected, report) = rig.library(&request);
    let wanted = frames_between(&rig, START, END);
    assert_eq!(report.frames, wanted);
    let whole = rig.library(&rig.request("whole.wav")).1.frames;
    assert!(wanted < whole, "{wanted} {whole}");

    let applied = rig.studio.start_export(request);
    assert_eq!(applied, Applied::default());
    let events = rig.settle();
    let [StudioEvent::ExportFinished(summary)] = events.as_slice() else {
        panic!("{events:?}");
    };
    assert_eq!((summary.rate, summary.frames), (RATE, wanted));
    assert_eq!(fs::read(&output).unwrap(), expected);
    assert_eq!(
        written(&output),
        (RATE, 2, SampleFormat::Int24, wanted, 44 + 6 * wanted)
    );
    assert!(rig.stray().is_empty());
}

#[test]
fn the_whole_arrangement_request_is_unchanged_next_to_a_ranged_one() {
    let mut rig = Rig::new("range-whole", None);
    let whole = rig.request("whole.wav");
    assert_eq!(whole.range, ExportRange::Arrangement);
    let (expected, report) = rig.library(&whole);
    rig.start("whole.wav");
    assert!(matches!(
        rig.settle().as_slice(),
        [StudioEvent::ExportFinished(_)]
    ));
    assert_eq!(fs::read(&whole.output).unwrap(), expected);
    assert_eq!(written(&whole.output).3, report.frames);
    assert!(report.frames > frames_between(&rig, START, END));
}

#[test]
fn a_range_that_is_equal_reversed_negative_or_past_the_timeline_starts_nothing() {
    let mut rig = Rig::new("range-refused", None);
    let project = project_file(&rig.folder);
    let before = fs::read(&project).unwrap();
    let edits = rig.studio.edits();
    let cases = [
        (960, 960),
        (1_920, 960),
        (-1, 960),
        (-960, -1),
        (0, MAX_TIME + 1),
        (MAX_TIME, MAX_TIME),
        (MAX_TIME + 1, MAX_TIME + 2),
    ];
    for (start, end) in cases {
        let request = ranged(&rig, "bad.wav", start, end);
        let applied = rig.studio.start_export(request);
        let message = applied
            .message
            .clone()
            .unwrap_or_else(|| panic!("{start}..{end} started"));
        assert!(message.contains("export range"), "{message}");
        assert!(!applied.changed && applied.deferred.is_none());
        assert!(rig.studio.export_progress().is_none() && !rig.studio.wants_frame());
        assert!(rig.studio.can(A::ExportAudio));
        assert!(rig.studio.take_events().is_empty());
        assert_eq!(fs::read_dir(&rig.out).unwrap().count(), 0, "{start}..{end}");
    }
    assert!(ends(&rig.settle()).is_empty());
    assert_eq!(fs::read(&project).unwrap(), before);
    assert_eq!(rig.studio.edits(), edits);
}

#[test]
fn a_cancelled_ranged_export_keeps_the_old_file_and_the_retry_replaces_it() {
    let mut rig = Rig::new("range-cancel", Some(1));
    let request = ranged(&rig, "mix.wav", START, END);
    let output = request.output.clone();
    fs::write(&output, b"previous mix").unwrap();

    let applied = rig.studio.start_export(request.clone());
    assert_eq!(applied, Applied::default());
    rig.probe.reach(1);
    let running = rig.studio.export_progress().expect("the job runs");
    assert!(running.written > 0);
    rig.studio.cancel_export();
    rig.probe.release();
    assert_eq!(rig.settle(), [StudioEvent::ExportCancelled]);
    assert_eq!(fs::read(&output).unwrap(), b"previous mix");
    assert!(rig.stray().is_empty());
    assert!(rig.studio.can(A::ExportAudio) && !rig.studio.wants_frame());

    let applied = rig.studio.start_export(request.clone());
    assert_eq!(applied, Applied::default());
    let events = rig.settle();
    let [StudioEvent::ExportFinished(summary)] = events.as_slice() else {
        panic!("{events:?}");
    };
    assert_eq!(summary.frames, frames_between(&rig, START, END));
    let (expected, _) = rig.library(&request);
    assert_eq!(fs::read(&output).unwrap(), expected);
}

#[test]
fn a_failed_ranged_export_keeps_the_old_file_and_the_retry_replaces_it() {
    let mut rig = Rig::quick("range-budget");
    let request = ranged(&rig, "mix.wav", 24, 168);
    let output = request.output.clone();
    fs::write(&output, b"previous mix").unwrap();

    let applied = rig
        .studio
        .start_export_with_asset_budget(request.clone(), 0);
    assert_eq!(applied, Applied::default());
    let events = rig.settle();
    let [StudioEvent::ExportFailed(lines)] = events.as_slice() else {
        panic!("{events:?}");
    };
    assert!(
        lines.iter().any(|line| line.contains("0-byte asset cache")),
        "{lines:?}"
    );
    assert_eq!(fs::read(&output).unwrap(), b"previous mix");
    assert!(rig.stray().is_empty() && partials(&rig.out).is_empty());

    let applied = rig.studio.start_export(request.clone());
    assert_eq!(applied, Applied::default());
    let events = rig.settle();
    let [StudioEvent::ExportFinished(summary)] = events.as_slice() else {
        panic!("{events:?}");
    };
    assert_eq!(summary.frames, frames_between(&rig, 24, 168));
    let (expected, _) = rig.library(&request);
    assert_eq!(fs::read(&output).unwrap(), expected);
}

#[test]
fn ranged_exports_leave_the_project_history_and_its_file_untouched() {
    let mut rig = Rig::new("range-state", None);
    let project = project_file(&rig.folder);
    let before = fs::read(&project).unwrap();
    let state = |rig: &Rig| {
        let studio = &rig.studio;
        (
            studio.edits(),
            studio.is_dirty(),
            studio.history().undo_len(),
            studio.history().redo_len(),
            studio.project().loop_range(),
        )
    };
    let baseline = state(&rig);
    assert!(!baseline.1);

    for (file, start, end) in [("a.wav", START, END), ("b.wav", 0, 960)] {
        let request = ranged(&rig, file, start, end);
        assert_eq!(rig.studio.start_export(request), Applied::default());
        assert!(matches!(
            rig.settle().as_slice(),
            [StudioEvent::ExportFinished(_)]
        ));
        assert_eq!(state(&rig), baseline);
        assert_eq!(fs::read(&project).unwrap(), before);
    }
    let refused = ranged(&rig, "c.wav", 960, 960);
    assert!(rig.studio.start_export(refused).message.is_some());
    assert_eq!(state(&rig), baseline);
    assert_eq!(fs::read(&project).unwrap(), before);
}

#[test]
fn delivery_parallel_progress_is_cancellable_before_replacing_the_previous_master() {
    let mut rig = Rig::new("dag-progress", Some(1));
    rig.studio.set_dag_workers(3);
    let output = rig.out.join("master.wav");
    fs::write(&output, b"previous mix").unwrap();
    rig.start("master.wav");
    rig.probe.reach(1);
    let progress = rig.studio.export_progress().unwrap();
    rig.studio.cancel_export();
    rig.probe.release();
    let events = rig.settle();
    assert!(
        progress.total.is_some_and(|all| progress.written > 0 && progress.written < all),
        "the first wake must be progress while cancellation can still save the previous mix: {progress:?}"
    );
    assert_eq!(events, [StudioEvent::ExportCancelled]);
    assert_eq!(fs::read(output).unwrap(), b"previous mix");
    assert!(rig.stray().is_empty());
}

#[test]
fn n3y_dag_cycle_keeps_the_pending_export_and_current_preferences() {
    use purloom_app::studio::{Services, Studio};
    use purloom_app::{QueuedV2Dialogs, V2Controller};
    use purloom_features::V2Action;

    let mut rig = Rig::new("dag-settings-export", None);
    let output = rig.out.join("master.wav");
    let expected = rig.library(&rig.request("master.wav")).0;
    rig.start("master.wav");
    let studio = std::mem::replace(&mut rig.studio, Studio::empty(Services::headless()));
    let mut app = V2Controller::new(studio, None, true, Box::<QueuedV2Dialogs>::default());
    assert!(app.studio().export_progress().is_some());
    let workers = app.studio().dag_workers();
    app.dispatch_actions(&[V2Action::CycleDagWorkers]);
    assert_eq!(app.studio().dag_workers(), workers, "{:?}", app.notices());
    assert!(app.studio().export_progress().is_some());
    std::mem::swap(app.studio_mut(), &mut rig.studio);
    assert!(matches!(
        rig.settle().as_slice(),
        [StudioEvent::ExportFinished(_)]
    ));
    assert_eq!(fs::read(output).unwrap(), expected);
}

fn process_worker(rig: &mut Rig, index: usize, spec: purloom_engine::WorkerPluginSpec) {
    use purloom_engine::{make_mock_descriptor, PluginFormat};
    let id = (index as u64) + 1;
    let stable_id = format!("delivery.{id}");
    let descriptor = make_mock_descriptor(id, &stable_id, PluginFormat::Clap, 0);
    let track = rig.studio.project().tracks()[index].id;
    rig.studio.set_plugin_worker_spec(stable_id, spec);
    rig.studio
        .insert_external_plugin(id, track, descriptor)
        .unwrap();
}

fn delivery_samples(bytes: &[u8]) -> Vec<f32> {
    let mut wav = WavReader::new(std::io::Cursor::new(bytes)).unwrap();
    assert_eq!(wav.spec().channels, 2);
    let mut chunk = [0.0; 1024];
    let mut output = Vec::new();
    loop {
        let frames = wav.read_frames(&mut chunk).unwrap();
        if frames == 0 {
            return output;
        }
        output.extend_from_slice(&chunk[..frames * 2]);
    }
}

#[test]
fn delivery_replays_each_hosted_insert_with_a_fresh_process_in_serial_and_parallel_exports() {
    use purloom_audio_io::OutputFormat;
    use purloom_engine::{PluginStatus, WorkerPluginSpec};
    let mut rig = Rig::quick("plugin-master");
    let mut request = rig.request("master.wav");
    request.format = OutputFormat::Float32;
    let expected = delivery_samples(&rig.library(&request).0);
    assert!(expected.iter().any(|x| x.abs() > 0.01));
    for index in 0..rig.studio.project().tracks().len() {
        process_worker(&mut rig, index, WorkerPluginSpec::Gain(0.5));
    }
    for workers in [1, 3] {
        rig.studio.set_dag_workers(workers);
        assert_eq!(rig.studio.start_export(request.clone()), Applied::default());
        let events = rig.settle();
        assert!(
            matches!(events.as_slice(), [StudioEvent::ExportFinished(_)]),
            "{events:?}"
        );
        let actual = delivery_samples(&fs::read(&request.output).unwrap());
        assert_eq!(expected.len(), actual.len());
        let error = expected
            .iter()
            .zip(&actual)
            .map(|(dry, wet)| (dry * 0.5 - wet).abs())
            .fold(0.0f32, f32::max);
        assert!(
            error < 1e-6,
            "published dry signal instead of the hosted mix, peak error {error}, workers={workers}"
        );
        assert_eq!(
            rig.studio.external_plugin_status(1),
            Some(PluginStatus::Ready)
        );
    }
}

#[test]
fn delivery_worker_fault_must_not_turn_into_a_successful_dry_master() {
    use purloom_engine::{PluginStatus, WorkerPluginSpec};
    let mut rig = Rig::quick("fault-master");
    process_worker(&mut rig, 0, WorkerPluginSpec::EmitNanOnBlock(1));
    let output = rig.out.join("master.wav");
    fs::write(&output, b"previous mix").unwrap();
    rig.start("master.wav");
    let events = rig.settle();
    assert!(
        matches!(events.as_slice(), [StudioEvent::ExportFailed(errors)] if errors.iter().any(|e| e.contains("delivery.1"))),
        "{events:?}"
    );
    assert_eq!(fs::read(output).unwrap(), b"previous mix");
    assert!(rig.stray().is_empty());
    assert_eq!(
        rig.studio.external_plugin_status(1),
        Some(PluginStatus::Ready)
    );
}

#[test]
fn delivery_matches_the_committed_plugin_state_not_a_pending_preset_or_later_override() {
    use purloom_audio_io::OutputFormat;
    use purloom_engine::{PluginFormat, PluginOpaqueState, WorkerPluginSpec};
    let mut rig = Rig::quick("applied-preset");
    let mut request = rig.request("master.wav");
    request.format = OutputFormat::Float32;
    let expected = delivery_samples(&rig.library(&request).0);
    for index in 0..rig.studio.project().tracks().len() {
        process_worker(&mut rig, index, WorkerPluginSpec::Gain(1.0));
        let id = index as u64 + 1;
        let key = format!("delivery.{id}");
        let preset = |gain: f32, revision| {
            PluginOpaqueState::new(
                PluginFormat::Clap,
                key.clone(),
                "1.0.0",
                gain.to_le_bytes().to_vec(),
                revision,
            )
        };
        rig.studio.save_external_plugin_state(id, preset(0.25, 12));
        rig.studio.recover_external_plugin(id).unwrap();
        rig.studio.save_external_plugin_state(id, preset(0.75, 13));
        rig.studio
            .set_plugin_worker_spec(key, WorkerPluginSpec::Gain(0.0));
    }
    assert_eq!(rig.studio.start_export(request.clone()), Applied::default());
    let events = rig.settle();
    assert!(
        matches!(events.as_slice(), [StudioEvent::ExportFinished(_)]),
        "{events:?}"
    );
    let actual = delivery_samples(&fs::read(request.output).unwrap());
    assert_eq!(expected.len(), actual.len());
    assert!(expected
        .iter()
        .zip(&actual)
        .all(|(dry, wet)| (dry * 0.25 - wet).abs() < 1e-6));
}

#[test]
fn delivery_compensates_insert_latency_through_the_last_frame_of_a_range_and_full_master() {
    use purloom_audio_io::OutputFormat;
    use purloom_engine::WorkerPluginSpec;
    let mut rig = Rig::quick("latency-master");
    process_worker(&mut rig, 0, WorkerPluginSpec::DelayLatency(73));
    for mut request in [
        ranged(&rig, "region.wav", 24, 168),
        rig.request("master.wav"),
    ] {
        request.format = OutputFormat::Float32;
        let expected = delivery_samples(&rig.library(&request).0);
        assert!(expected.iter().any(|sample| sample.abs() > 0.01));
        assert_eq!(rig.studio.start_export(request.clone()), Applied::default());
        let events = rig.settle();
        assert!(
            matches!(events.as_slice(), [StudioEvent::ExportFinished(_)]),
            "{events:?}"
        );
        let actual = delivery_samples(&fs::read(&request.output).unwrap());
        assert_eq!(expected.len(), actual.len(), "{:?}", request.range);
        let error = expected
            .iter()
            .zip(&actual)
            .map(|(dry, wet)| (dry - wet).abs())
            .fold(0.0f32, f32::max);
        assert!(
            error < 1e-6,
            "offline mix delayed or last frames lost: {:?}, max delta {error}",
            request.range
        );
    }
}

#[test]
fn delivery_output_rebuild_keeps_the_audible_preset_until_explicit_recovery() {
    use crate::e2e_r2_support::{HeadlessStudio, MS};
    use purloom_app::studio::Request;
    use purloom_app::{PlaybackPort, PlaybackState};
    use purloom_audio_io::{encode_wav, import_wav_into, Dither, OutputFormat};
    use purloom_core::{Command, TrackId};
    use purloom_engine::{
        make_mock_descriptor, ExportRate, PluginFormat, PluginOpaqueState, SupervisorConfig,
        WorkerPluginSpec,
    };
    use std::time::{Duration, Instant};
    let rate = 48_000;
    let mut song = HeadlessStudio::new("rebuild-applied-state", rate);
    let folder = song.temp.join("song");
    song.studio.request(Request::New {
        folder: folder.clone(),
    });
    song.idle();
    let path = song.temp.join("pulse.wav");
    let mut signal = vec![0f32; 4096];
    signal[1024] = 0.5;
    fs::write(
        &path,
        encode_wav(&signal, 1, rate, OutputFormat::Float32, Dither::None).unwrap(),
    )
    .unwrap();
    let imp = import_wav_into(&folder, &path, song.studio.project()).unwrap();
    song.commit(imp.add_asset());
    let asset = *song.studio.project().assets().keys().next().unwrap();
    let track = TrackId(
        song.commit(Command::AddTrack { name: "Wet".into() })
            .changes
            .created[0],
    );
    song.commit(Command::AddClip {
        track,
        asset,
        start: Tick(0),
        source_offset: 0,
        source_frames: 4096,
    });
    // A fresh output can queue another graph build after the first callback.
    // Pump the simulated device and its debounce clock until the swap is drained.
    let settle = |song: &mut HeadlessStudio| {
        let port = song.port();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            port.advance(60 * MS);
            song.poll();
            if song
                .studio
                .audio()
                .is_some_and(|s| s.state == PlaybackState::Running)
                && !port.live.borrow().restart_pending()
            {
                port.render(512);
                song.poll();
                if song
                    .studio
                    .audio()
                    .is_some_and(|s| s.state == PlaybackState::Running && !s.compiling)
                {
                    break;
                }
            }
            assert!(Instant::now() < deadline, "output did not settle");
            std::thread::yield_now();
        }
    };
    settle(&mut song);
    let key = "delivery.rebuild";
    let slot = 71;
    let preset = |gain: f32, revision| {
        PluginOpaqueState::new(
            PluginFormat::Clap,
            key.to_owned(),
            "1.0.0",
            gain.to_le_bytes().to_vec(),
            revision,
        )
    };
    song.studio
        .set_plugin_worker_spec(key, WorkerPluginSpec::Gain(1.0));
    song.studio
        .save_external_plugin_state(slot, preset(0.25, 12));
    song.studio
        .insert_external_plugin(
            slot,
            track,
            make_mock_descriptor(slot, key, PluginFormat::Clap, 0),
        )
        .unwrap();
    let capture = |song: &mut HeadlessStudio, name: &str| {
        let output = song.temp.join(name);
        let request = ExportRequest {
            output: output.clone(),
            engine_rate: rate,
            rate: ExportRate::Current,
            format: OutputFormat::Float32,
            dither: Some(Dither::None),
            range: ExportRange::Arrangement,
        };
        assert_eq!(song.studio.start_export(request), Applied::default());
        let deadline = Instant::now() + Duration::from_secs(8);
        while song.studio.export_progress().is_some() {
            song.poll();
            assert!(Instant::now() < deadline, "export stalled: {name}");
            std::thread::yield_now();
        }
        let events = song.events();
        assert!(
            events
                .iter()
                .any(|e| matches!(e,StudioEvent::ExportFinished(f) if f.path == output)),
            "{events:?}"
        );
        delivery_samples(&fs::read(output).unwrap())
    };
    let loaded = capture(&mut song, "loaded.wav");
    assert!((loaded[2048] - 0.125).abs() < 1e-6);
    song.studio
        .save_external_plugin_state(slot, preset(0.75, 13));
    song.port().advance(1200 * MS);
    assert!(song.studio.restart_audio().message.is_none());
    settle(&mut song);
    assert_eq!(song.studio.external_plugin_generation(slot).unwrap().0, 2);
    let after = capture(&mut song, "after.wav");
    assert_eq!(loaded.len(), after.len());
    assert_eq!(
        after[2048], loaded[2048],
        "device rebuild silently applied a pending preset"
    );
    assert!(loaded.iter().zip(&after).all(|(x, y)| x == y));
    song.studio.recover_external_plugin(slot).unwrap();
    assert_eq!(song.studio.external_plugin_generation(slot).unwrap().0, 3);
    let changed = capture(&mut song, "requested.wav");
    assert!((changed[2048] - loaded[2048] * 3.0).abs() < 1e-6);

    // A bad pending worker configuration or spec must not replace the applied
    // instance, either on a second device rebuild or on failed explicit recovery.
    song.studio.configure_plugin_worker(
        SupervisorConfig::default().with_worker_binary(song.temp.join("missing-pending-worker")),
    );
    song.studio
        .set_plugin_worker_spec(key, WorkerPluginSpec::EmitNanOnBlock(1));
    song.port().advance(1200 * MS);
    assert!(song.studio.restart_audio().message.is_none());
    settle(&mut song);
    assert_eq!(song.studio.external_plugin_generation(slot).unwrap().0, 4);
    assert!(song.studio.recover_external_plugin(slot).is_err());
    assert_eq!(song.studio.external_plugin_generation(slot).unwrap().0, 4);
    let retained = capture(&mut song, "retained.wav");
    assert_eq!(changed.len(), retained.len());
    assert!(changed.iter().zip(retained).all(|(x, y)| *x == y));
}

#[test]
fn interchange_loss_tracks_only_active_hosted_slots() {
    use purloom_engine::WorkerPluginSpec;
    use purloom_interchange::{LossDomain, LossSeverity};
    let mut rig = Rig::new("hosted-interchange", None);
    for index in 0..2 {
        process_worker(&mut rig, index, WorkerPluginSpec::Gain(0.5));
    }
    let targets: Vec<_> = rig.studio.project().tracks()[..2]
        .iter()
        .enumerate()
        .map(|(i, track)| format!("Track[{}].HostedPlugin[{}]", track.id.0, i + 1))
        .collect();
    for report in [
        rig.studio
            .export_smf(&rig.out.join("take.mid"), &Default::default())
            .unwrap(),
        rig.studio
            .export_ump(&rig.out.join("take.ump"), false)
            .unwrap(),
        rig.studio.export_ump_events(true).unwrap().1,
        rig.studio
            .export_dawproject(&rig.out.join("take.dawproject"))
            .unwrap(),
    ] {
        let lost: Vec<_> = report
            .items_in_domain(LossDomain::PluginState)
            .into_iter()
            .filter(|item| item.severity == LossSeverity::Dropped)
            .map(|item| item.source_locator.as_str())
            .collect();
        assert_eq!(lost, targets);
    }
    assert!(rig.studio.remove_external_plugin(1));
    let (_, after) = rig.studio.export_ump_events(false).unwrap();
    let items = after.items_in_domain(LossDomain::PluginState);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].source_locator, targets[1]);
    assert!(rig.studio.remove_external_plugin(2));
    let (_, cleared) = rig.studio.export_ump_events(false).unwrap();
    assert!(cleared.items_in_domain(LossDomain::PluginState).is_empty());
}
