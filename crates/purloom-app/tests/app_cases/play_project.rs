use crate::sim;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use purloom_app::{play_project, DeviceSelector, PlayArgs, NOTHING_TO_PLAY};
use purloom_audio_io::{encode_wav, import_wav, Dither, OutputFormat};
use purloom_core::{AssetId, Command, History, Project, Tick, TrackId};
use purloom_engine::ManualClock;
use sim::{Log, Sim, SECOND};

struct Scene {
    dir: PathBuf,
    project: Project,
    history: History,
}

impl Scene {
    fn new(name: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "purloom-play-{}-{name}-{nonce}",
            std::process::id()
        ));
        fs::create_dir(&dir).unwrap();
        Self {
            dir,
            project: Project::new(),
            history: History::new(),
        }
    }

    fn run(&mut self, command: Command) {
        self.history.do_(&mut self.project, command).unwrap();
    }

    fn wav(&mut self, frames: usize, rate: u32) -> (AssetId, String) {
        let samples: Vec<f32> = (0..frames * 2)
            .map(|index| ((index * 37 % 200) as f32 - 100.0) / 400.0)
            .collect();
        let sources = self.dir.join("sources");
        fs::create_dir_all(&sources).unwrap();
        let source = sources.join("tone.wav");
        let bytes = encode_wav(&samples, 2, rate, OutputFormat::Float32, Dither::None);
        fs::write(&source, bytes.unwrap()).unwrap();
        let imported = import_wav(&self.dir, &source).unwrap();
        let id = AssetId(self.project.next_id());
        self.run(imported.add_asset());
        (id, imported.rel_path)
    }

    fn clip(&mut self, asset: AssetId, frames: i64) {
        let track = TrackId(self.project.next_id());
        self.run(Command::AddTrack {
            name: "lead".to_owned(),
        });
        self.run(Command::AddClip {
            track,
            asset,
            start: Tick(0),
            source_offset: 0,
            source_frames: frames,
        });
    }

    fn save(&self) -> PathBuf {
        let path = self.dir.join("song.purloom");
        self.project.save_atomic(&path).unwrap();
        path
    }
}

impl Drop for Scene {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

struct Played {
    code: u8,
    out: String,
    err: String,
    rendered: Vec<f32>,
    sim: Sim,
}

fn play(project: &Path, device: DeviceSelector, mute: bool, seconds: Option<f64>) -> Played {
    let clock = Arc::new(ManualClock::new(0));
    let sim = Sim::new(Arc::clone(&clock), Log::default(), 48_000);
    let args = PlayArgs {
        project: project.to_path_buf(),
        device,
        mute,
        seconds,
    };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let mut rendered = Vec::new();
    let code = play_project(
        &args,
        sim.backend(),
        None,
        clock.clone(),
        &mut out,
        &mut err,
        &mut || {
            clock.advance(SECOND / 10);
            rendered.extend(sim.render(4_800).unwrap_or_default());
        },
    );
    Played {
        code,
        out: String::from_utf8(out).unwrap(),
        err: String::from_utf8(err).unwrap(),
        rendered,
        sim,
    }
}

fn loud(samples: &[f32]) -> bool {
    samples.iter().any(|sample| sample.abs() > 0.01)
}

#[test]
fn a_project_plays_to_the_end_of_its_last_clip_and_stops() {
    let mut scene = Scene::new("end");
    let (asset, _) = scene.wav(24_000, 48_000);
    scene.clip(asset, 24_000);
    let played = play(&scene.save(), DeviceSelector::Default, false, None);
    assert_eq!(played.code, 0, "{}", played.err);
    assert_eq!(played.err, "");
    assert_eq!(
        played.out,
        "48000 Hz | default | 0.000 s | callbacks 0 | xruns 0 | clipped 0 | peak silent\nstopped\n"
    );
    assert_eq!(played.rendered.len(), 5 * 4_800 * 2);
    assert!(loud(&played.rendered));
    assert_eq!(played.sim.live_streams(), 0);
    assert_eq!(played.sim.opens()[0].2.rate, 48_000);
}

#[test]
fn a_time_limit_overrides_the_end_of_the_arrangement() {
    let mut scene = Scene::new("seconds");
    let (asset, _) = scene.wav(24_000, 48_000);
    scene.clip(asset, 24_000);
    let played = play(&scene.save(), DeviceSelector::Default, false, Some(1.0));
    assert_eq!(played.code, 0, "{}", played.err);
    let lines: Vec<&str> = played.out.lines().collect();
    assert_eq!(lines.len(), 3, "{}", played.out);
    assert!(lines[1].starts_with("48000 Hz | default | 1.000 s | callbacks 10 |"));
    assert_eq!(played.rendered.len(), 10 * 4_800 * 2);
    assert!(loud(&played.rendered[..24_000 * 2]));
    assert!(played.rendered[24_000 * 2..]
        .iter()
        .all(|sample| sample.to_bits() == 0));
}

#[test]
fn a_muted_run_of_a_loud_project_writes_nothing_but_exact_zeros() {
    let mut scene = Scene::new("mute");
    let (asset, _) = scene.wav(24_000, 48_000);
    scene.clip(asset, 24_000);
    let played = play(&scene.save(), DeviceSelector::Default, true, Some(1.0));
    assert_eq!(played.code, 0, "{}", played.err);
    assert_eq!(played.rendered.len(), 10 * 4_800 * 2);
    assert!(played.rendered.iter().all(|sample| sample.to_bits() == 0));
    let lines: Vec<&str> = played.out.lines().collect();
    assert!(lines[1].ends_with(" | muted"), "{}", played.out);
    assert!(!lines[1].ends_with("peak silent | muted"), "{}", played.out);
}

#[test]
fn a_project_without_audible_clips_is_refused_unless_a_time_is_given() {
    let scene = Scene::new("empty");
    let path = scene.save();
    let refused = play(&path, DeviceSelector::Default, false, None);
    assert_eq!(refused.code, 1);
    assert_eq!(
        refused.err,
        format!("notice: {NOTHING_TO_PLAY}\nplay failed\n")
    );
    assert!(refused.sim.opens().is_empty());

    let timed = play(&path, DeviceSelector::Default, false, Some(1.0));
    assert_eq!(timed.code, 0, "{}", timed.err);
    assert!(timed.rendered.iter().all(|sample| sample.to_bits() == 0));
    assert_eq!(timed.out.lines().count(), 3);
}

#[test]
fn a_clip_whose_audio_file_is_gone_is_an_audible_error_and_nothing_is_played() {
    let mut scene = Scene::new("missing");
    let (asset, rel_path) = scene.wav(24_000, 48_000);
    scene.clip(asset, 24_000);
    let path = scene.save();
    fs::remove_file(scene.dir.join(&rel_path)).unwrap();
    let played = play(&path, DeviceSelector::Default, false, None);
    assert_eq!(played.code, 1);
    assert!(played.out.is_empty());
    assert!(
        played.err.starts_with("notice: ") && played.err.contains(&rel_path),
        "{}",
        played.err
    );
    assert!(played.err.ends_with("play failed\n"), "{}", played.err);
    assert!(played.sim.opens().is_empty());
}

#[test]
fn a_project_file_that_cannot_be_opened_is_a_failure_before_any_device_is_probed() {
    let scene = Scene::new("nofile");
    let played = play(
        &scene.dir.join("absent.purloom"),
        DeviceSelector::Default,
        false,
        None,
    );
    assert_eq!(played.code, 1);
    assert!(
        played.err.starts_with("play failed: cannot open "),
        "{}",
        played.err
    );
    assert!(played.sim.probes().is_empty());
}

#[test]
fn the_chosen_device_reaches_the_backend() {
    let scene = Scene::new("device");
    let device = DeviceSelector::Id("alsa:hw:CARD=X,DEV=0".to_owned());
    let played = play(&scene.save(), device.clone(), false, Some(0.5));
    assert_eq!(played.code, 0, "{}", played.err);
    assert_eq!(played.sim.probes()[0].1, device);
    assert_eq!(played.sim.opens()[0].1, device);
}

#[test]
fn project_folder_plays_the_same_samples_as_its_explicit_file() {
    let mut scene = Scene::new("现场 01");
    let (asset, _) = scene.wav(9_600, 48_000);
    scene.clip(asset, 9_600);
    let file = scene.dir.join("project.purloom");
    scene.project.save_atomic(&file).unwrap();
    let direct = play(&file, DeviceSelector::Default, false, None);
    assert_eq!(direct.code, 0, "{}", direct.err);
    assert!(loud(&direct.rendered));
    let folder = play(&scene.dir, DeviceSelector::Default, false, None);
    assert_eq!(folder.code, 0, "{}", folder.err);
    assert!(folder.rendered == direct.rendered);
    assert_eq!(folder.sim.live_streams(), 0);
}
