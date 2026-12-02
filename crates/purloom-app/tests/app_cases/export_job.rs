use crate::export_job_common;

use std::fs;
use std::sync::{Arc, Mutex};
use std::thread;

use purloom_app::{export_command, ExportEnd, ExportProgress, ExportRequest};
use purloom_audio_io::{Dither, OutputFormat};
use purloom_core::{Command, Project, TrackMix};
use purloom_engine::{audible_errors, ExportRange, ExportRate, Subject};

use export_job_common::{partials, request, three_rates, wakes_of_a_full_run, Probe, Scene};

#[test]
fn a_finished_job_writes_the_library_bytes_and_its_summary_is_the_engine_report() {
    let scene = three_rates("matrix", 100);
    let output = scene.path("out.wav");
    let before = scene.names().len();
    for format in [
        OutputFormat::Pcm16,
        OutputFormat::Pcm24,
        OutputFormat::Float32,
    ] {
        for rate in [
            ExportRate::Current,
            ExportRate::Hz(44_100),
            ExportRate::Hz(48_000),
            ExportRate::Hz(88_200),
            ExportRate::Hz(96_000),
            ExportRate::Hz(176_400),
            ExportRate::Hz(192_000),
        ] {
            for dither in [None, Some(Dither::None), Some(Dither::Tpdf)] {
                let request = ExportRequest {
                    rate,
                    format,
                    dither,
                    ..request(output.clone())
                };
                let (expected, report) = scene.library(&request);
                let probe = Probe::new(None);
                let mut job = scene.start(request, probe.wake()).unwrap();
                let (end, _) = probe.watch(&mut job);
                let ExportEnd::Finished(summary) = end else {
                    panic!("{format:?} {rate:?} {dither:?}: {end:?}");
                };
                assert!(
                    fs::read(&output).unwrap() == expected,
                    "{format:?} {rate:?} {dither:?}"
                );
                let length = fs::metadata(&output).unwrap().len();
                assert_eq!(
                    job.progress(),
                    ExportProgress {
                        written: length,
                        total: Some(length)
                    },
                    "{format:?} {rate:?} {dither:?}"
                );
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
                assert_eq!(
                    summary.audible_errors,
                    audible_errors(&scene.project, &report.diagnostics).len()
                );
                assert_eq!(job.poll(), None);
                assert_eq!(job.poll(), None);
                assert!(partials(&scene.dir).is_empty());
                assert_eq!(scene.names().len(), before + 1);
            }
        }
    }
}

#[test]
fn the_command_line_and_a_job_write_the_same_bytes() {
    let scene = three_rates("same", 400);
    let project = scene.path("song.purloom");
    let cases: [(&[&str], ExportRate, OutputFormat, Option<Dither>); 2] = [
        (&[], ExportRate::Current, OutputFormat::Pcm24, None),
        (
            &["--rate", "96000", "--format", "16", "--dither", "tpdf"],
            ExportRate::Hz(96_000),
            OutputFormat::Pcm16,
            Some(Dither::Tpdf),
        ),
    ];
    for (index, (options, rate, format, dither)) in cases.into_iter().enumerate() {
        let from_cli = scene.path(&format!("cli{index}.wav"));
        let mut args = vec![
            project.to_str().unwrap().to_owned(),
            from_cli.to_str().unwrap().to_owned(),
        ];
        args.extend(options.iter().map(|option| (*option).to_owned()));
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        assert_eq!(export_command(&args, &mut stdout, &mut stderr), 0);

        let from_job = scene.path(&format!("job{index}.wav"));
        let request = ExportRequest {
            output: from_job.clone(),
            engine_rate: scene.project.preferred_sample_rate(),
            rate,
            format,
            dither,
            range: ExportRange::Arrangement,
        };
        let probe = Probe::new(None);
        let mut job = scene.start(request, probe.wake()).unwrap();
        let (end, _) = probe.watch(&mut job);
        assert!(matches!(end, ExportEnd::Finished(_)), "{end:?}");
        assert!(fs::read(&from_cli).unwrap() == fs::read(&from_job).unwrap());
    }
}

#[test]
fn the_current_rate_is_the_engine_rate_of_the_request_and_not_the_preferred_rate_of_the_project() {
    let scene = three_rates("engine-rate", 250);
    let output = scene.path("out.wav");
    for engine_rate in [22_050, 32_000, 44_100, 96_000, 192_000] {
        let request = ExportRequest {
            engine_rate,
            rate: ExportRate::Current,
            ..request(output.clone())
        };
        let (expected, report) = scene.library(&request);
        assert_eq!(report.rate, engine_rate);
        let probe = Probe::new(None);
        let mut job = scene.start(request, probe.wake()).unwrap();
        let (end, _) = probe.watch(&mut job);
        let ExportEnd::Finished(summary) = end else {
            panic!("{engine_rate}: {end:?}");
        };
        assert_eq!(summary.rate, engine_rate);
        assert!(fs::read(&output).unwrap() == expected, "{engine_rate}");
    }
}

#[test]
fn the_command_line_takes_the_current_rate_from_the_preferred_rate_of_its_project() {
    for preferred in [44_100_u32, 96_000] {
        let mut scene = Scene::new("preferred");
        scene.project = Project::with_preferred_sample_rate(preferred).unwrap();
        let (asset, _) = scene.wav("clip.wav", 1, 4_800, 48_000);
        let track = scene.track();
        scene.clip(track, asset, 4_800);
        let output = scene.path("out.wav");
        let args = [scene.save(), output.clone()].map(|path| path.to_str().unwrap().to_owned());
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        assert_eq!(export_command(&args, &mut stdout, &mut stderr), 0);
        let written = fs::read(&output).unwrap();
        let rate = u32::from_le_bytes(written[24..28].try_into().unwrap());
        assert_eq!(rate, preferred);
    }
}

#[test]
fn the_media_root_is_the_folder_of_the_project_and_not_the_folder_of_the_output() {
    let scene = three_rates("elsewhere", 100);
    fs::create_dir(scene.path("exports")).unwrap();
    let from_job = scene.path("exports/job.wav");
    let request = request(from_job.clone());
    let (expected, _) = scene.library(&request);
    let probe = Probe::new(None);
    let mut job = scene.start(request, probe.wake()).unwrap();
    let (end, _) = probe.watch(&mut job);
    assert!(matches!(end, ExportEnd::Finished(_)), "{end:?}");
    assert!(fs::read(&from_job).unwrap() == expected);

    let from_cli = scene.path("exports/cli.wav");
    let mut args = [scene.path("song.purloom"), from_cli.clone()]
        .map(|path| path.to_str().unwrap().to_owned())
        .to_vec();
    args.extend(["--rate", "44100"].map(str::to_owned));
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    assert_eq!(export_command(&args, &mut stdout, &mut stderr), 0);
    assert!(fs::read(&from_cli).unwrap() == expected);
}

fn loud_scene_with_two_missing_files() -> Scene {
    let mut scene = Scene::new("report");
    let samples = [vec![3.0e38_f32; 600], vec![1.5_f32; 2_000]].concat();
    let (loud, _) = scene.wav_samples("loud.wav", &samples, 48_000);
    let track = scene.track();
    scene.run(Command::SetTrackMix {
        id: track,
        mix: TrackMix {
            gain: 4.0,
            ..TrackMix::default()
        },
    });
    scene.clip(track, loud, 1_300);
    let mut lost = Vec::new();
    for index in 0..2 {
        let (asset, rel_path) = scene.wav(&format!("gone{index}.wav"), index + 2, 1_000, 48_000);
        let track = scene.track();
        scene.clip(track, asset, 1_000);
        lost.push(rel_path);
    }
    scene.save();
    for rel_path in &lost {
        fs::remove_file(scene.path(rel_path)).unwrap();
    }
    scene
}

#[test]
fn the_summary_repeats_every_count_and_every_note_of_the_engine_report_in_order() {
    let scene = loud_scene_with_two_missing_files();
    let output = scene.path("out.wav");
    let request = ExportRequest {
        rate: ExportRate::Hz(48_000),
        ..request(output.clone())
    };
    let (expected, report) = scene.library(&request);
    assert!(report.clipped > 0 && report.sanitized > 0 && report.clipped != report.sanitized);
    let named: Vec<String> = report
        .diagnostics
        .iter()
        .map(|diagnostic| match diagnostic.subject {
            Subject::Asset(id) => scene.project.assets()[&id].rel_path.clone(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(named.len(), 2);
    assert_ne!(named[0], named[1]);
    let probe = Probe::new(None);
    let mut job = scene.start(request, probe.wake()).unwrap();
    let (end, _) = probe.watch(&mut job);
    let ExportEnd::Finished(summary) = end else {
        panic!("{end:?}");
    };
    assert!(fs::read(&output).unwrap() == expected);
    assert_eq!(
        (summary.peak, summary.clipped, summary.sanitized),
        (report.peak, report.clipped, report.sanitized)
    );
    assert_eq!(summary.notes.len(), 2, "{:?}", summary.notes);
    assert!(summary.notes[0].contains(&named[0]), "{:?}", summary.notes);
    assert!(summary.notes[1].contains(&named[1]), "{:?}", summary.notes);
    assert_eq!(
        summary.audible_errors,
        audible_errors(&scene.project, &report.diagnostics).len()
    );
    assert_eq!(summary.audible_errors, 2);
}

#[test]
fn progress_counts_wav_bytes_and_reaches_the_file_length() {
    let scene = three_rates("progress", 6_000);
    let output = scene.path("out.wav");
    let probe = Probe::new(None);
    let mut job = scene.start(request(output.clone()), probe.wake()).unwrap();
    let (end, samples) = probe.watch(&mut job);
    assert!(matches!(end, ExportEnd::Finished(_)), "{end:?}");
    let length = fs::metadata(&output).unwrap().len();
    assert!(samples
        .windows(2)
        .all(|pair| pair[0].written <= pair[1].written));
    assert!(samples
        .iter()
        .all(|sample| sample.written == 0 || sample.total.is_some()));
    assert!(samples
        .iter()
        .all(|sample| sample.total.is_none_or(|total| sample.written <= total)));
    let last = job.progress();
    assert_eq!((last.written, last.total), (length, Some(length)));
    drop(job);
    assert_eq!(probe.wakes(), 64 + 1);
}

#[test]
fn cancelling_in_the_middle_ends_cancelled_once_and_stops_rendering() {
    let scene = three_rates("middle", 6_000);
    let output = scene.path("out.wav");
    let before = scene.names();
    let middle = wakes_of_a_full_run() / 2;
    let probe = Probe::new(Some(middle));
    let mut job = scene.start(request(output.clone()), probe.wake()).unwrap();
    probe.reach(middle);
    let at = job.progress();
    assert!(at.written > 0 && at.written < at.total.unwrap(), "{at:?}");
    job.cancel();
    probe.release();
    let (end, _) = probe.watch(&mut job);
    assert_eq!(end, ExportEnd::Cancelled);
    assert_eq!(job.poll(), None);
    assert_eq!(job.poll(), None);
    drop(job);
    assert_eq!(probe.wakes(), middle + 1);
    assert_eq!(scene.names(), before);
}

#[test]
fn a_cancel_after_the_last_block_discards_the_file_and_reports_cancelled() {
    let scene = three_rates("last", 6_000);
    let output = scene.path("out.wav");
    let before = scene.names();
    let last = wakes_of_a_full_run() - 1;
    let probe = Probe::new(Some(last));
    let mut job = scene.start(request(output.clone()), probe.wake()).unwrap();
    probe.reach(last);
    let at = job.progress();
    assert_eq!(Some(at.written), at.total);
    job.cancel();
    probe.release();
    let (end, _) = probe.watch(&mut job);
    assert_eq!(end, ExportEnd::Cancelled);
    assert_eq!(job.poll(), None);
    assert_eq!(scene.names(), before);
}

#[test]
fn a_cancel_after_the_commit_is_too_late_and_the_finished_file_stays() {
    let scene = three_rates("late", 6_000);
    let output = scene.path("out.wav");
    let request = request(output.clone());
    let (expected, _) = scene.library(&request);
    let after_the_end = wakes_of_a_full_run();
    let probe = Probe::new(Some(after_the_end));
    let mut job = scene.start(request, probe.wake()).unwrap();
    probe.reach(after_the_end);
    assert!(fs::read(&output).unwrap() == expected);
    job.cancel();
    probe.release();
    let (end, _) = probe.watch(&mut job);
    assert!(matches!(end, ExportEnd::Finished(_)), "{end:?}");
    drop(job);
    assert!(fs::read(&output).unwrap() == expected);
    assert!(partials(&scene.dir).is_empty());
}

#[test]
fn a_cancelled_job_keeps_the_file_that_was_already_there() {
    let scene = three_rates("keep", 6_000);
    let output = scene.path("out.wav");
    fs::write(&output, b"previous export").unwrap();
    let probe = Probe::new(Some(1));
    let mut job = scene.start(request(output.clone()), probe.wake()).unwrap();
    probe.reach(1);
    job.cancel();
    probe.release();
    let (end, _) = probe.watch(&mut job);
    assert_eq!(end, ExportEnd::Cancelled);
    assert_eq!(fs::read(&output).unwrap(), b"previous export");
    assert!(partials(&scene.dir).is_empty());
}

#[test]
fn the_render_runs_on_a_thread_named_purloom_export() {
    let scene = three_rates("thread-name", 100);
    let probe = Probe::new(None);
    let names = Arc::new(Mutex::new(Vec::new()));
    let wake: Arc<dyn Fn() + Send + Sync> = {
        let (inner, names) = (probe.wake(), Arc::clone(&names));
        Arc::new(move || {
            names
                .lock()
                .unwrap()
                .push(thread::current().name().map(str::to_owned));
            inner();
        })
    };
    let mut job = scene.start(request(scene.path("out.wav")), wake).unwrap();
    let (end, _) = probe.watch(&mut job);
    assert!(matches!(end, ExportEnd::Finished(_)), "{end:?}");
    drop(job);
    let names = names.lock().unwrap();
    assert!(!names.is_empty());
    assert!(
        names
            .iter()
            .all(|name| name.as_deref() == Some("purloom-export")),
        "{names:?}"
    );
}
