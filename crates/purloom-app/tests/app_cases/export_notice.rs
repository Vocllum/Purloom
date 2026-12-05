use std::fs;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use purloom_app::lifecycle::PROJECT_FILE;
use purloom_app::studio::Services;
use purloom_app::{ExportRequest, V2HeadlessApp};
use purloom_audio_io::{Dither, OutputFormat};
use purloom_core::{Command, TrackMix, DEFAULT_PREFERRED_SAMPLE_RATE};
use purloom_engine::{ExportRange, ExportRate, ExportReport};
use purloom_features::V2Action;

use crate::export_job_common::Scene;
use crate::lifecycle_support::Temp;

const RATE: u32 = DEFAULT_PREFERRED_SAMPLE_RATE;
const SECOND: usize = RATE as usize;
const LOUD_HALF_SAMPLES: u64 = SECOND as u64;

fn scene_of(name: &str, first_half: f32, second_half: f32, gain: f32) -> Scene {
    let mut scene = Scene::new(name);
    let mut samples = vec![first_half; SECOND];
    samples.extend(vec![second_half; SECOND]);
    let (asset, _) = scene.wav_samples("level.wav", &samples, RATE);
    let track = scene.track();
    scene.clip(track, asset, SECOND as i64);
    scene.run(Command::SetTrackMix {
        id: track,
        mix: TrackMix {
            gain,
            ..TrackMix::default()
        },
    });
    scene.save();
    fs::rename(scene.path("song.purloom"), scene.path(PROJECT_FILE)).unwrap();
    scene
}

fn request(output: PathBuf, format: OutputFormat, dither: Option<Dither>) -> ExportRequest {
    ExportRequest {
        output,
        engine_rate: RATE,
        rate: ExportRate::Current,
        format,
        dither,
        range: ExportRange::Arrangement,
    }
}

enum Start {
    Studio(OutputFormat),
    MenuAction,
}

fn notice_of_an_export(scene: &Scene, file: &str, start: Start) -> (String, ExportReport) {
    let out = Temp::new("export-notice");
    let output = out.join(file);
    let (format, dither) = match start {
        Start::Studio(format) => (format, None),
        Start::MenuAction => (OutputFormat::Pcm24, Some(Dither::None)),
    };
    let (_bytes, report) = scene.library(&request(output.clone(), format, dither));
    assert_eq!(report.frames, SECOND as u64, "the scene is one second long");

    let mut app = V2HeadlessApp::open_folder(&scene.dir, Services::headless()).unwrap();
    match start {
        Start::Studio(_) => {
            let applied = app
                .studio_mut()
                .start_export(request(output.clone(), format, dither));
            assert!(applied.message.is_none(), "{applied:?}");
        }
        Start::MenuAction => app.dispatch_actions(&[V2Action::ExportWav {
            path: Some(output.clone()),
        }]),
    }

    let begun = Instant::now();
    loop {
        app.poll_and_sync(begun.elapsed().as_secs_f64());
        if let Some(text) = app.notices().iter().find(|text| text.contains(file)) {
            assert!(output.is_file(), "the notice came before the file");
            return (text.clone(), report);
        }
        assert!(
            begun.elapsed() < Duration::from_secs(60),
            "no notice about {file}: {:?} {:?}",
            app.notices(),
            app.last_error()
        );
        thread::sleep(Duration::from_millis(10));
    }
}

fn nearly_all_of_the_loud_half(report: &ExportReport) {
    assert_eq!(report.peak, 2.0);
    assert!(
        report.clipped > LOUD_HALF_SAMPLES - 1_000 && report.clipped <= LOUD_HALF_SAMPLES,
        "{report:?}"
    );
}

#[test]
fn an_overloaded_float_export_reports_its_peak_and_the_samples_over_full_scale() {
    let scene = scene_of("float-over", 0.1, 0.5, 4.0);

    let (notice, report) = notice_of_an_export(
        &scene,
        "loud-float.wav",
        Start::Studio(OutputFormat::Float32),
    );

    nearly_all_of_the_loud_half(&report);
    assert_eq!(
        notice,
        format!(
            "已导出 · 峰值 +6.0 dBFS · {} 个样本超出满刻度（原样保留） · loud-float.wav",
            report.clipped
        )
    );
}

#[test]
fn an_overloaded_16_bit_export_reports_its_peak_and_the_samples_it_flattened() {
    let scene = scene_of("pcm16-over", 0.1, 0.5, 4.0);

    let (notice, report) =
        notice_of_an_export(&scene, "loud-16.wav", Start::Studio(OutputFormat::Pcm16));

    nearly_all_of_the_loud_half(&report);
    assert_eq!(
        notice,
        format!(
            "已导出 · 峰值 +6.0 dBFS · {} 个样本被削平 · loud-16.wav",
            report.clipped
        )
    );
}

#[test]
fn the_export_action_of_the_window_writes_24_bit_and_reports_the_flattened_samples() {
    let scene = scene_of("pcm24-over", 0.1, 0.5, 4.0);

    let (notice, report) = notice_of_an_export(&scene, "loud-24.wav", Start::MenuAction);

    nearly_all_of_the_loud_half(&report);
    assert_eq!(
        notice,
        format!(
            "已导出 · 峰值 +6.0 dBFS · {} 个样本被削平 · loud-24.wav",
            report.clipped
        )
    );
}

#[test]
fn an_export_within_full_scale_reports_only_its_peak() {
    let scene = scene_of("quiet", 0.1, 0.1, 1.0);

    let (float, float_report) = notice_of_an_export(
        &scene,
        "quiet-float.wav",
        Start::Studio(OutputFormat::Float32),
    );
    let (window, window_report) = notice_of_an_export(&scene, "quiet-24.wav", Start::MenuAction);

    assert_eq!((float_report.clipped, window_report.clipped), (0, 0));
    assert_eq!(float, "已导出 · 峰值 -20.0 dBFS · quiet-float.wav");
    assert_eq!(window, "已导出 · 峰值 -20.0 dBFS · quiet-24.wav");
}

#[test]
fn a_silent_export_reports_no_peak_instead_of_minus_infinity() {
    let scene = scene_of("silent", 0.0, 0.0, 1.0);

    let (notice, report) = notice_of_an_export(&scene, "silent.wav", Start::MenuAction);

    assert_eq!((report.peak, report.clipped), (0.0, 0));
    assert_eq!(notice, "已导出 · 峰值 — · silent.wav");
}
