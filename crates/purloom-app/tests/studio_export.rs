mod export_job_common;
mod lifecycle_support;
mod studio_export_support;

use std::fs;

use purloom_app::lifecycle::{project_file, MEDIA_DIR};
use purloom_app::studio::{Request, Services, Studio, StudioEvent};
use purloom_app::{
    export_command, AppAction as A, Applied, ExportRequest, ViewContext, EXPORT_USAGE,
};
use purloom_core::{Command, TrackId, TrackMix};
use purloom_engine::{audible_errors, ExportRate};
use purloom_ui::timeline::{GridMode, Viewport};
use purloom_ui::views::{ArrangementAction as Act, ControlPhase};

use export_job_common::{partials, request};
use lifecycle_support::Temp;
use studio_export_support::{ends, Rig, NO_PROJECT, RUNNING};

#[test]
fn an_export_runs_in_the_background_and_ends_with_one_event_equal_to_a_direct_run() {
    let mut rig = Rig::new("finish", None);
    let (expected, report) = rig.library(&rig.request("mix.wav"));
    let edits = rig.studio.edits();
    assert!(rig.studio.can(A::ExportAudio) && !rig.studio.wants_frame());
    assert_eq!(rig.studio.jobs().export, None);

    let output = rig.start("mix.wav");
    assert!(rig.studio.wants_frame() && !rig.studio.can(A::ExportAudio));
    let mut samples = Vec::new();
    let events = rig.until(|studio| {
        let running = studio.export_progress();
        assert_eq!(studio.jobs().export.is_some(), running.is_some());
        assert_eq!(studio.wants_frame(), running.is_some());
        samples.push(running);
        running.is_none()
    });

    let length = fs::metadata(&output).unwrap().len();
    let seen: Vec<_> = samples.iter().flatten().collect();
    assert!(seen
        .windows(2)
        .all(|pair| pair[0].written <= pair[1].written));
    assert!(seen
        .iter()
        .all(|p| p.total.is_none_or(|total| total == length)));
    assert!(seen.iter().all(|p| p.written <= length));
    assert_eq!(events.len(), 1, "{events:?}");
    let StudioEvent::ExportFinished(summary) = &events[0] else {
        panic!("{events:?}");
    };
    assert_eq!(summary.path, output);
    assert_eq!((summary.rate, summary.frames), (report.rate, report.frames));
    assert_eq!(
        summary.seconds,
        report.frames as f64 / f64::from(report.rate)
    );
    assert_eq!(
        (summary.peak, summary.clipped, summary.sanitized),
        (report.peak, report.clipped, report.sanitized)
    );
    assert_eq!(summary.notes.len(), report.diagnostics.len());
    let heard = audible_errors(rig.studio.project(), &report.diagnostics);
    assert_eq!(summary.audible_errors, heard.len());
    assert!(fs::read(&output).unwrap() == expected);
    assert!(rig.stray().is_empty());
    assert!(rig.probe.wakes() >= 1);
    assert!(rig.studio.can(A::ExportAudio) && !rig.studio.wants_frame());
    assert!(rig.until(|_| true).is_empty());
    assert_eq!((rig.studio.edits(), rig.studio.is_dirty()), (edits, false));
}

#[test]
fn a_studio_export_with_a_smaller_asset_budget_keeps_the_existing_file() {
    let mut rig = Rig::quick("budget");
    let request = rig.request("mix.wav");
    let output = request.output.clone();
    fs::write(&output, b"previous mix").unwrap();

    let applied = rig.studio.start_export_with_asset_budget(request, 0);
    assert!(applied.message.is_none(), "{applied:?}");
    let events = rig.settle();
    let [StudioEvent::ExportFailed(lines)] = events.as_slice() else {
        panic!("{events:?}");
    };
    assert!(
        lines.iter().any(|line| line.contains("0-byte asset cache")),
        "{lines:?}"
    );
    assert_eq!(fs::read(&output).unwrap(), b"previous mix");
    assert!(rig.stray().is_empty());

    rig.start("mix.wav");
    assert!(matches!(
        rig.settle().as_slice(),
        [StudioEvent::ExportFinished(_)]
    ));
    assert_ne!(fs::read(&output).unwrap(), b"previous mix");
}

#[test]
fn a_second_start_while_one_runs_is_refused_and_leaves_the_first_alone() {
    let mut rig = Rig::new("second", Some(1));
    let first = rig.start("first.wav");
    rig.probe.reach(1);
    let refused = rig.studio.start_export(rig.request("second.wav"));
    assert_eq!(refused.message.as_deref(), Some(RUNNING));
    assert!(!refused.changed && refused.deferred.is_none());
    assert!(rig.studio.take_events().is_empty());
    assert_eq!(rig.stray().len(), 1);
    rig.probe.release();
    let events = rig.settle();
    let [StudioEvent::ExportFinished(summary)] = events.as_slice() else {
        panic!("{events:?}");
    };
    assert_eq!(summary.path, first);
    assert!(first.is_file() && !rig.out.join("second.wav").exists());
    assert!(rig.stray().is_empty());
}

#[test]
fn nothing_starts_without_a_project() {
    let temp = Temp::new("closed");
    let mut studio = Studio::empty(Services::headless());
    let output = temp.join("mix.wav");
    let applied = studio.start_export(request(output.clone()));
    assert_eq!(applied.message.as_deref(), Some(NO_PROJECT));
    assert!(!applied.changed && applied.deferred.is_none());
    studio.cancel_export();
    assert!(studio.export_progress().is_none() && studio.jobs().export.is_none());
    assert!(!studio.wants_frame() && !studio.can(A::ExportAudio));
    assert!(studio.take_events().is_empty());
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
}

#[test]
fn an_output_that_cannot_be_written_is_refused_with_the_command_lines_text_and_no_job() {
    let mut rig = Rig::new("refuse", None);
    let project = project_file(&rig.folder);
    let media = rig.folder.join(MEDIA_DIR);
    let asset = media.join("kick.wav");
    let dotted = media.join("..").join("project.purloom");
    let missing = rig.out.join("no-such-folder").join("mix.wav");
    let before = (fs::read(&project).unwrap(), fs::read(&asset).unwrap());
    for (output, code, usage) in [
        (&project, 2, true),
        (&asset, 2, true),
        (&dotted, 2, true),
        (&missing, 1, false),
    ] {
        let applied = rig.studio.start_export(request(output.clone()));
        let message = applied.message.expect("the start is refused");
        assert!(!applied.changed && applied.deferred.is_none());
        let args = [project.display().to_string(), output.display().to_string()];
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        assert_eq!(export_command(&args, &mut stdout, &mut stderr), code);
        let tail = if usage {
            format!("{message}\n{EXPORT_USAGE}\n")
        } else {
            format!("export failed: {message}\n")
        };
        assert_eq!(String::from_utf8(stderr).unwrap(), tail);
        assert!(rig.studio.export_progress().is_none() && !rig.studio.wants_frame());
        assert!(rig.studio.can(A::ExportAudio));
    }
    assert!(rig.studio.take_events().is_empty());
    assert_eq!(before.0, fs::read(&project).unwrap());
    assert_eq!(before.1, fs::read(&asset).unwrap());
    assert!(partials(&rig.folder).is_empty() && partials(&media).is_empty());
    assert!(rig.stray().is_empty() && !missing.exists());
    assert!(ends(&rig.settle()).is_empty());
}

#[test]
fn a_cancel_in_the_middle_ends_with_one_cancelled_event_and_leaves_no_file() {
    let mut rig = Rig::new("cancel", Some(1));
    let output = rig.start("mix.wav");
    rig.probe.reach(1);
    let running = rig.studio.export_progress().expect("the job runs");
    assert!(running.written > 0);
    assert!(running.total.is_some_and(|total| running.written < total));
    assert_eq!(rig.studio.jobs().export, Some(running));
    rig.studio.cancel_export();
    assert!(rig.studio.take_events().is_empty());
    rig.probe.release();
    assert_eq!(rig.settle(), [StudioEvent::ExportCancelled]);
    assert!(!output.exists() && rig.stray().is_empty());
    assert!(rig.studio.export_progress().is_none() && !rig.studio.wants_frame());
    assert!(rig.studio.can(A::ExportAudio));

    rig.start("mix.wav");
    let events = rig.settle();
    assert!(matches!(
        events.as_slice(),
        [StudioEvent::ExportFinished(_)]
    ));
    let (expected, _) = rig.library(&rig.request("mix.wav"));
    assert!(fs::read(&output).unwrap() == expected);
}

#[test]
fn a_cancel_with_nothing_running_does_nothing_and_a_late_one_changes_no_end() {
    let mut rig = Rig::new("late", None);
    rig.studio.cancel_export();
    let output = rig.start("mix.wav");
    let events = rig.settle();
    assert!(matches!(
        events.as_slice(),
        [StudioEvent::ExportFinished(_)]
    ));
    rig.studio.cancel_export();
    assert!(rig.settle().is_empty() && output.is_file() && rig.stray().is_empty());
}

fn fails_like_the_command_line(rig: &mut Rig) -> Vec<String> {
    let output = rig.start("mix.wav");
    let events = rig.settle();
    let [StudioEvent::ExportFailed(lines)] = events.as_slice() else {
        panic!("{events:?}");
    };
    assert!(
        lines[0].starts_with("there is nothing to export"),
        "{lines:?}"
    );
    let args = [
        project_file(&rig.folder).display().to_string(),
        output.display().to_string(),
    ];
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    assert_eq!(export_command(&args, &mut stdout, &mut stderr), 1);
    let mut printed = String::new();
    for line in &lines[1..] {
        printed.push_str(line);
        printed.push('\n');
    }
    printed.push_str(&format!("export failed: {}\n", lines[0]));
    assert_eq!(String::from_utf8(stderr).unwrap(), printed);
    assert!(!output.exists() && rig.stray().is_empty());
    assert!(rig.studio.export_progress().is_none() && rig.studio.can(A::ExportAudio));
    lines.clone()
}

#[test]
fn a_failed_run_ends_with_one_failed_event_carrying_the_lines_of_the_command_line() {
    fails_like_the_command_line(&mut Rig::silent("failed"));
}

#[test]
fn a_finished_export_carries_the_notes_and_the_audible_errors_of_a_direct_run() {
    let mut rig = Rig::new("notes", None);
    fs::remove_file(rig.folder.join(MEDIA_DIR).join("kick.wav")).unwrap();
    let (expected, report) = rig.library(&rig.request("mix.wav"));
    let heard = audible_errors(rig.studio.project(), &report.diagnostics).len();
    assert!(heard > 0 && !report.diagnostics.is_empty());
    let output = rig.start("mix.wav");
    let events = rig.settle();
    let [StudioEvent::ExportFinished(summary)] = events.as_slice() else {
        panic!("{events:?}");
    };
    assert_eq!(summary.audible_errors, heard);
    assert_eq!(summary.notes.len(), report.diagnostics.len());
    assert!(summary.notes.iter().all(|note| note.contains("kick.wav")));
    assert!(fs::read(&output).unwrap() == expected);
}

#[test]
fn a_silent_project_fails_with_the_message_and_the_lines_that_explain_it() {
    let mut rig = Rig::new("lost", None);
    let media = rig.folder.join(MEDIA_DIR);
    let files: Vec<_> = fs::read_dir(&media)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert!(!files.is_empty());
    files.iter().for_each(|file| fs::remove_file(file).unwrap());
    let lines = fails_like_the_command_line(&mut rig);
    let reasons = &lines[1..];
    assert!(!reasons.is_empty(), "{lines:?}");
    assert!(
        reasons.iter().all(|line| line.contains("missing")),
        "{lines:?}"
    );
}

#[test]
fn a_studio_dropped_during_an_export_leaves_no_thread_and_no_partial_file() {
    let mut rig = Rig::new("dropped", None);
    let (expected, _) = rig.library(&rig.request("mix.wav"));
    let output = rig.start("mix.wav");
    rig.probe.reach(1);
    let Rig {
        studio, probe, out, ..
    } = rig;
    drop(studio);
    assert_eq!(probe.holders(), 1);
    assert!(partials(&out).is_empty());
    assert!(fs::read(&output).map_or(true, |bytes| bytes == expected));
}

fn mute(rig: &mut Rig, track: TrackId) {
    let mix = TrackMix {
        mute: true,
        ..TrackMix::default()
    };
    assert!(
        rig.studio
            .commit(Command::SetTrackMix { id: track, mix })
            .changed
    );
}

#[test]
fn the_export_is_a_snapshot_of_the_live_project_taken_when_it_starts() {
    let mut rig = Rig::new("snapshot", Some(1));
    let tracks: Vec<TrackId> = rig.studio.project().tracks().iter().map(|t| t.id).collect();
    mute(&mut rig, tracks[0]);
    let request = rig.request("mix.wav");
    let (expected, _) = rig.library(&request);
    let output = rig.start("mix.wav");
    rig.probe.reach(1);
    mute(&mut rig, tracks[1]);
    assert!(rig.library(&request).0 != expected);
    rig.probe.release();
    let events = rig.settle();
    assert!(matches!(
        events.as_slice(),
        [StudioEvent::ExportFinished(_)]
    ));
    assert!(fs::read(&output).unwrap() == expected);
    assert!(rig.studio.is_dirty());
}

fn context() -> ViewContext {
    ViewContext {
        viewport: Viewport {
            left: 0.0,
            scale: 4.0,
        },
        width_px: 1_200.0,
        grid: GridMode {
            adaptive: false,
            step: 15,
        },
        mac: false,
    }
}

type Control = fn(ControlPhase) -> Act;

fn gain(phase: ControlPhase) -> Act {
    Act::SetGain {
        track: 0,
        gain: 0.25,
        phase,
    }
}

fn pan(phase: ControlPhase) -> Act {
    Act::SetPan {
        track: 0,
        pan: 1.0,
        phase,
    }
}

#[test]
fn a_fader_or_pan_held_at_the_start_is_exported_as_held_and_a_later_cancel_leaves_the_file_alone() {
    let controls: [(&str, Control); 2] = [("gain", gain), ("pan", pan)];
    for (name, control) in controls {
        let mut rig = Rig::new(&format!("held-{name}"), Some(1));
        let request = rig.request("mix.wav");
        let (plain, _) = rig.library(&request);
        let begun = rig.studio.apply(control(ControlPhase::Begin), context());
        assert!(!begun.changed && begun.message.is_none(), "{name}");
        let moved = rig.studio.apply(control(ControlPhase::Update), context());
        assert!(moved.changed && moved.message.is_none(), "{name}");
        let (held, _) = rig.library(&request);
        assert!(held != plain, "{name}");
        assert!(rig.studio.can(A::ExportAudio));

        let output = rig.start("mix.wav");
        rig.probe.reach(1);
        let cancelled = rig.studio.apply(control(ControlPhase::Cancel), context());
        assert!(cancelled.changed && cancelled.message.is_none(), "{name}");
        assert!(rig.library(&request).0 == plain, "{name}");
        rig.probe.release();
        let events = rig.settle();
        assert!(
            matches!(events.as_slice(), [StudioEvent::ExportFinished(_)]),
            "{name}: {events:?}"
        );
        assert!(fs::read(&output).unwrap() == held, "{name}");
    }
}

#[test]
fn a_save_and_an_import_in_flight_neither_block_an_export_nor_change_it() {
    let mut rig = Rig::new("flights", Some(1));
    let (expected, _) = rig.library(&rig.request("mix.wav"));
    let assets = rig.studio.project().assets().len();
    let output = rig.start("mix.wav");
    rig.probe.reach(1);
    let inputs = rig.temp.join("in");
    fs::create_dir(&inputs).unwrap();
    let files: Vec<_> = (0..2_u64)
        .map(|seed| {
            let path = inputs.join(format!("new{seed}.wav"));
            fs::write(&path, lifecycle_support::pcm16(4_410, 44_100, seed)).unwrap();
            path
        })
        .collect();
    assert_eq!(rig.studio.request(Request::Save), Applied::default());
    assert_eq!(
        rig.studio.request(Request::Import { files }),
        Applied::default()
    );
    let jobs = rig.studio.jobs();
    assert!(jobs.saving && jobs.importing == 1 && jobs.export.is_some());
    rig.probe.release();
    let events = rig.settle();
    let added = StudioEvent::ImportFinished {
        added: 2,
        skipped: 0,
    };
    assert_eq!(events.iter().filter(|event| **event == added).count(), 1);
    assert_eq!(
        events
            .iter()
            .filter(|event| **event == StudioEvent::Saved)
            .count(),
        1
    );
    assert!(matches!(
        ends(&events).as_slice(),
        [StudioEvent::ExportFinished(_)]
    ));
    assert_eq!(rig.studio.project().assets().len(), assets + 2);
    assert!(fs::read(&output).unwrap() == expected);
}

#[test]
fn an_export_starts_while_a_save_or_an_import_is_in_flight() {
    let mut rig = Rig::new("start-in-flight", None);
    let (expected, _) = rig.library(&rig.request("mix.wav"));
    assert_eq!(rig.studio.request(Request::Save), Applied::default());
    assert!(rig.studio.jobs().saving && rig.studio.can(A::ExportAudio));
    let saved = rig.start("saved.wav");
    let events = rig.settle();
    assert!(events.contains(&StudioEvent::Saved));
    assert!(matches!(
        ends(&events).as_slice(),
        [StudioEvent::ExportFinished(_)]
    ));

    let inputs = rig.temp.join("in");
    fs::create_dir(&inputs).unwrap();
    let file = inputs.join("new.wav");
    fs::write(&file, lifecycle_support::pcm16(4_410, 44_100, 7)).unwrap();
    let request = Request::Import { files: vec![file] };
    assert_eq!(rig.studio.request(request), Applied::default());
    assert_eq!(rig.studio.jobs().importing, 1);
    assert!(rig.studio.can(A::ExportAudio));
    let imported = rig.start("imported.wav");
    let events = rig.settle();
    let added = StudioEvent::ImportFinished {
        added: 1,
        skipped: 0,
    };
    assert!(events.contains(&added));
    assert!(matches!(
        ends(&events).as_slice(),
        [StudioEvent::ExportFinished(_)]
    ));
    assert!(fs::read(&saved).unwrap() == expected);
    assert!(fs::read(&imported).unwrap() == expected);
}

#[test]
fn a_running_export_asks_for_frames_and_sets_no_wake_time() {
    let mut rig = Rig::new("frames", Some(1));
    rig.start("mix.wav");
    rig.probe.reach(1);
    let polled = rig.studio.poll(1.0);
    assert!(polled.wants_frame && polled.wake_at.is_none() && !polled.exit);
    rig.probe.release();
    assert!(matches!(
        ends(&rig.settle()).as_slice(),
        [StudioEvent::ExportFinished(_)]
    ));
}

#[test]
fn the_engine_rate_of_the_request_reaches_the_job_unchanged() {
    let mut rig = Rig::quick("engine-rate");
    for engine_rate in [22_050, 96_000] {
        let request = ExportRequest {
            engine_rate,
            rate: ExportRate::Current,
            ..rig.request("mix.wav")
        };
        let (expected, report) = rig.library(&request);
        assert_eq!(report.rate, engine_rate);
        let output = request.output.clone();
        assert_eq!(rig.studio.start_export(request), Applied::default());
        let events = rig.settle();
        let [StudioEvent::ExportFinished(summary)] = events.as_slice() else {
            panic!("{engine_rate}: {events:?}");
        };
        assert_eq!(summary.rate, engine_rate);
        assert!(fs::read(&output).unwrap() == expected, "{engine_rate}");
    }
}
