use crate::export_job_common;

use std::fs;
use std::path::{Path, PathBuf};

use purloom_app::{export_command, ExportEnd, ExportJob, ExportRequest, EXPORT_USAGE};
use purloom_core::{AssetId, Command};
use purloom_engine::ExportRate;

use export_job_common::{partials, request, three_rates, Probe, Scene};

fn cli(project: &Path, output: &Path) -> (u8, String) {
    let args = vec![
        project.to_str().unwrap().to_owned(),
        output.to_str().unwrap().to_owned(),
    ];
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let code = export_command(&args, &mut stdout, &mut stderr);
    (code, String::from_utf8(stderr).unwrap())
}

fn assert_refused_like_the_command_line(scene: &Scene, target: &Path, code: u8) {
    let before = scene.names();
    let probe = Probe::new(None);
    let message = scene
        .start(request(target.to_path_buf()), probe.wake())
        .unwrap_err();
    assert_eq!(probe.holders(), 1, "{message}");
    assert_eq!(probe.wakes(), 0, "{message}");
    let (cli_code, stderr) = cli(&scene.path("song.purloom"), target);
    assert_eq!(cli_code, code, "{stderr}");
    let expected = if code == 2 {
        format!("{message}\n{EXPORT_USAGE}\n")
    } else {
        format!("export failed: {message}\n")
    };
    assert_eq!(stderr, expected);
    assert_eq!(scene.names(), before);
}

fn first_asset_file(scene: &Scene) -> PathBuf {
    scene.path(&scene.project.assets().values().next().unwrap().rel_path)
}

fn folds_case(dir: &Path) -> bool {
    let probe = dir.join("CaseProbe.tmp");
    fs::write(&probe, b"x").unwrap();
    let folds = dir.join("caseprobe.tmp").exists();
    fs::remove_file(&probe).unwrap();
    folds
}

#[test]
fn an_output_that_would_replace_the_project_or_its_audio_is_refused_with_the_command_line_text() {
    let scene = three_rates("refused", 100);
    assert_refused_like_the_command_line(&scene, &scene.path("song.purloom"), 2);
    assert_refused_like_the_command_line(&scene, &first_asset_file(&scene), 2);
}

#[test]
fn case_variants_of_the_project_and_its_audio_are_refused_where_the_filesystem_folds_case() {
    let scene = three_rates("case", 100);
    if !folds_case(&scene.dir) {
        return;
    }
    assert_refused_like_the_command_line(&scene, &scene.path("SONG.PURLOOM"), 2);
    let rel_path = scene
        .project
        .assets()
        .values()
        .next()
        .unwrap()
        .rel_path
        .clone();
    assert_refused_like_the_command_line(&scene, &scene.path(&rel_path.to_uppercase()), 2);
}

#[cfg(unix)]
#[test]
fn a_symlink_to_the_project_or_its_audio_is_refused() {
    let scene = three_rates("symlink", 100);
    std::os::unix::fs::symlink(scene.path("song.purloom"), scene.path("project.wav")).unwrap();
    std::os::unix::fs::symlink(first_asset_file(&scene), scene.path("audio.wav")).unwrap();
    assert_refused_like_the_command_line(&scene, &scene.path("project.wav"), 2);
    assert_refused_like_the_command_line(&scene, &scene.path("audio.wav"), 2);
}

#[test]
fn a_missing_output_folder_is_refused_with_the_command_line_text() {
    let scene = three_rates("missing-folder", 100);
    let target = scene.path("no-such-folder").join("out.wav");
    assert_refused_like_the_command_line(&scene, &target, 1);
}

#[cfg(unix)]
#[test]
fn an_unwritable_output_folder_is_refused_with_the_command_line_text() {
    use std::os::unix::fs::PermissionsExt;

    struct Unlock(PathBuf);
    impl Drop for Unlock {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
        }
    }

    let scene = three_rates("read-only", 100);
    let locked = scene.path("locked");
    fs::create_dir(&locked).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
    let _unlock = Unlock(locked.clone());
    if fs::File::create(locked.join("probe")).is_ok() {
        return;
    }
    assert_refused_like_the_command_line(&scene, &locked.join("out.wav"), 1);
}

#[test]
fn outputs_without_a_file_name_and_unusable_rates_fail_without_panicking() {
    let scene = three_rates("unusable", 100);
    let before = scene.names();
    for output in ["", ".", "..", "/"] {
        let probe = Probe::new(None);
        let message = scene
            .start(request(output.into()), probe.wake())
            .unwrap_err();
        assert!(
            message.starts_with("cannot create "),
            "{output:?}: {message}"
        );
        assert_eq!(probe.holders(), 1);
    }
    let unusable_rates = [0, 1, 48_001, u32::MAX]
        .map(|hz| (hz, 48_000, ExportRate::Hz(hz)))
        .into_iter()
        .chain([0, 1, 7_999, 192_001, u32::MAX].map(|hz| (hz, hz, ExportRate::Current)));
    for (hz, engine_rate, rate) in unusable_rates {
        let probe = Probe::new(None);
        let unusable = ExportRequest {
            engine_rate,
            rate,
            ..request(scene.path("out.wav"))
        };
        let mut job = scene.start(unusable, probe.wake()).unwrap();
        let (end, _) = probe.watch(&mut job);
        let ExportEnd::Failed(lines) = end else {
            panic!("{hz} {rate:?}: {end:?}");
        };
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].starts_with(&format!("cannot export at {hz} Hz")),
            "{lines:?}"
        );
        assert_eq!(job.poll(), None);
    }
    assert_eq!(scene.names(), before);
}

#[test]
fn an_output_that_is_a_directory_fails_at_the_commit_and_leaves_no_partial_file() {
    let scene = three_rates("in-the-way", 100);
    let output = scene.path("out.wav");
    fs::create_dir(&output).unwrap();
    let before = scene.names();
    let probe = Probe::new(None);
    let mut job = scene.start(request(output.clone()), probe.wake()).unwrap();
    let (end, _) = probe.watch(&mut job);
    let ExportEnd::Failed(lines) = end else {
        panic!("{end:?}");
    };
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].starts_with("cannot write "), "{lines:?}");
    assert!(output.is_dir());
    assert!(partials(&scene.dir).is_empty());
    assert_eq!(scene.names(), before);
}

const NOTHING: &str = "there is nothing to export: no audible clip, or an empty tick range";

fn scene_with_a_missing_file(name: &str, mute_missing: bool) -> (Scene, String) {
    let mut scene = Scene::new(name);
    let (good, _) = scene.wav("good.wav", 1, 2_400, 48_000);
    let (gone, gone_path) = scene.wav("gone.wav", 2, 2_400, 48_000);
    let (first, second) = (scene.track(), scene.track());
    scene.clip(first, good, 2_400);
    scene.clip(second, gone, 2_400);
    if mute_missing {
        scene.mute(second);
    }
    scene.save();
    fs::remove_file(scene.path(&gone_path)).unwrap();
    (scene, gone_path)
}

#[test]
fn nothing_audible_fails_with_the_message_and_the_lines_that_explain_it() {
    let mut scene = Scene::new("silent");
    scene.track();
    scene.save();
    let probe = Probe::new(None);
    let mut job = scene
        .start(request(scene.path("out.wav")), probe.wake())
        .unwrap();
    let (end, _) = probe.watch(&mut job);
    assert_eq!(end, ExportEnd::Failed(vec![NOTHING.to_owned()]));
    assert_eq!(job.poll(), None);
    assert_eq!(scene.names(), ["song.purloom"]);

    let (lost, gone_path) = {
        let mut lost = Scene::new("lost");
        let (gone, gone_path) = lost.wav("gone.wav", 2, 2_400, 48_000);
        let track = lost.track();
        lost.clip(track, gone, 2_400);
        lost.save();
        fs::remove_file(lost.path(&gone_path)).unwrap();
        (lost, gone_path)
    };
    let mut job = lost
        .start(request(lost.path("out.wav")), probe.wake())
        .unwrap();
    let (end, _) = probe.watch(&mut job);
    let ExportEnd::Failed(lines) = end else {
        panic!("{end:?}");
    };
    assert_eq!(lines[0], NOTHING);
    assert!(
        lines[1..]
            .iter()
            .any(|line| line.contains(&gone_path) && line.contains("missing")),
        "{lines:?}"
    );
    assert!(!lost.path("out.wav").exists());
}

#[test]
fn the_lines_that_explain_a_silent_export_are_computed_at_the_rate_of_that_export() {
    let mut scene = Scene::new("silent-rate");
    let (asset, _) = scene.wav("one.wav", 1, 96_000, 96_000);
    let track = scene.track();
    scene.clip(track, asset, 1);
    scene.save();
    for (engine_rate, rate) in [
        (96_000, ExportRate::Hz(44_100)),
        (8_000, ExportRate::Current),
    ] {
        let request = ExportRequest {
            engine_rate,
            rate,
            ..request(scene.path("out.wav"))
        };
        let probe = Probe::new(None);
        let mut job = scene.start(request, probe.wake()).unwrap();
        let (end, _) = probe.watch(&mut job);
        let ExportEnd::Failed(lines) = end else {
            panic!("{rate:?}: {end:?}");
        };
        assert_eq!(lines.len(), 2, "{rate:?}: {lines:?}");
        assert_eq!(lines[0], NOTHING);
        assert!(
            lines[1].contains("shorter than one frame"),
            "{rate:?}: {lines:?}"
        );
    }
    assert_eq!(scene.names(), ["media", "song.purloom", "sources"]);
}

#[test]
fn the_command_line_prints_the_explanation_lines_before_its_failure_line() {
    let mut silent = Scene::new("cli-silent");
    silent.track();
    silent.save();
    let (code, stderr) = cli(&silent.path("song.purloom"), &silent.path("out.wav"));
    assert_eq!((code, stderr), (1, format!("export failed: {NOTHING}\n")));

    let mut lost = Scene::new("cli-lost");
    let (gone, gone_path) = lost.wav("gone.wav", 2, 2_400, 48_000);
    let track = lost.track();
    lost.clip(track, gone, 2_400);
    lost.save();
    fs::remove_file(lost.path(&gone_path)).unwrap();
    let (code, stderr) = cli(&lost.path("song.purloom"), &lost.path("out.wav"));
    assert_eq!(code, 1);
    let (reasons, last) = stderr.trim_end().rsplit_once('\n').expect(&stderr);
    assert_eq!(last, format!("export failed: {NOTHING}"));
    assert!(
        reasons.contains(&gone_path) && reasons.contains("missing"),
        "{stderr}"
    );
}

#[test]
fn audible_errors_do_not_fail_the_job_but_are_counted_and_listed() {
    let (scene, gone_path) = scene_with_a_missing_file("audible", false);
    let output = scene.path("out.wav");
    let probe = Probe::new(None);
    let request = request(output.clone());
    let (expected, _) = scene.library(&request);
    let mut job = scene.start(request, probe.wake()).unwrap();
    let (end, _) = probe.watch(&mut job);
    let ExportEnd::Finished(summary) = end else {
        panic!("{end:?}");
    };
    assert_eq!(summary.audible_errors, 1);
    assert_eq!(summary.notes.len(), 1, "{:?}", summary.notes);
    assert!(summary.notes[0].contains(&gone_path) && summary.notes[0].contains("missing"));
    assert!(fs::read(&output).unwrap() == expected);

    let (muted, _) = scene_with_a_missing_file("muted", true);
    let mut job = muted.start(request_for(&muted), probe.wake()).unwrap();
    let (end, _) = probe.watch(&mut job);
    let ExportEnd::Finished(summary) = end else {
        panic!("{end:?}");
    };
    assert_eq!((summary.audible_errors, summary.notes.len()), (0, 1));
}

fn request_for(scene: &Scene) -> purloom_app::ExportRequest {
    request(scene.path("out.wav"))
}

#[test]
fn notes_print_hostile_asset_names_escaped() {
    let mut scene = Scene::new("hostile");
    let (good, _) = scene.wav("good.wav", 1, 2_400, 48_000);
    let bad = AssetId(scene.project.next_id());
    scene.run(Command::AddAsset {
        rel_path: "media/a\u{202e}b.wav".to_owned(),
        content_hash: "0".repeat(64),
        channels: 2,
        sample_rate: 48_000,
        frames: 2_400,
    });
    let (first, second) = (scene.track(), scene.track());
    scene.clip(first, good, 2_400);
    scene.clip(second, bad, 2_400);
    scene.save();
    let probe = Probe::new(None);
    let mut job = scene.start(request_for(&scene), probe.wake()).unwrap();
    let (end, _) = probe.watch(&mut job);
    let ExportEnd::Finished(summary) = end else {
        panic!("{end:?}");
    };
    let notes = summary.notes.join("\n");
    assert!(notes.contains("\\u{202e}"), "{notes}");
    assert!(!notes.contains('\u{202e}'), "{notes}");
}

#[test]
fn a_wake_that_panics_on_every_call_neither_fails_the_job_nor_changes_its_file() {
    let scene = three_rates("wake-panic", 2_000);
    let output = scene.path("out.wav");
    let request = request(output.clone());
    let (expected, report) = scene.library(&request);
    let probe = Probe::panicking();
    let mut job = scene.start(request, probe.wake()).unwrap();
    let (end, _) = probe.watch(&mut job);
    let ExportEnd::Finished(summary) = end else {
        panic!("{end:?}");
    };
    assert_eq!(summary.frames, report.frames);
    assert!(fs::read(&output).unwrap() == expected);
    drop(job);
    assert!(probe.wakes() > 1);
}

struct WorkingDirectory(PathBuf);

impl Drop for WorkingDirectory {
    fn drop(&mut self) {
        std::env::set_current_dir(&self.0).unwrap();
    }
}

#[test]
fn relative_paths_are_pinned_when_the_job_starts_and_survive_a_change_of_directory() {
    let scene = three_rates("relative", 2_000);
    let (expected, _) = scene.library(&request(scene.path("out.wav")));
    let _back = WorkingDirectory(std::env::current_dir().unwrap());
    std::env::set_current_dir(&scene.dir).unwrap();
    let probe = Probe::new(Some(1));
    let mut job = ExportJob::start(
        scene.project.snapshot(),
        "song.purloom".into(),
        request("out.wav".into()),
        probe.wake(),
    )
    .unwrap();
    probe.reach(1);
    std::env::set_current_dir(std::env::temp_dir()).unwrap();
    probe.release();
    let (end, _) = probe.watch(&mut job);
    let ExportEnd::Finished(summary) = end else {
        panic!("{end:?}");
    };
    assert_eq!(summary.path, Path::new("out.wav"));
    assert!(fs::read(scene.path("out.wav")).unwrap() == expected);
    assert!(partials(&scene.dir).is_empty());
}

#[test]
fn dropping_a_running_job_joins_its_thread_and_leaves_no_partial_file() {
    let scene = three_rates("drop", 6_000);
    let probe = Probe::new(None);
    let job = scene
        .start(request(scene.path("out.wav")), probe.wake())
        .unwrap();
    probe.reach(1);
    drop(job);
    assert_eq!(probe.holders(), 1);
    assert!(partials(&scene.dir).is_empty());
}

#[test]
fn fifty_jobs_started_and_cancelled_in_a_row_leave_no_thread_and_no_file() {
    let scene = three_rates("fifty", 400);
    let before = scene.names();
    for round in 0..50 {
        let output = scene.path(&format!("out{round}.wav"));
        let probe = Probe::new(Some(1));
        let mut job = scene.start(request(output), probe.wake()).unwrap();
        probe.reach(1);
        job.cancel();
        probe.release();
        if round % 2 == 0 {
            let (end, _) = probe.watch(&mut job);
            assert_eq!(end, ExportEnd::Cancelled, "round {round}");
        }
        drop(job);
        assert_eq!(probe.holders(), 1, "round {round}");
        assert_eq!(scene.names(), before, "round {round}");
    }
}
