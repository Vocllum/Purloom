use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command as Process;
use std::time::{SystemTime, UNIX_EPOCH};

use purloom_app::{export_command, parse_export_args, ExportArgs, EXPORT_USAGE};
use purloom_audio_io::{
    encode_wav, import_wav, AssetStore, Dither, OutputFormat, WavReader, DEFAULT_BUDGET_BYTES,
};
use purloom_core::{AssetId, Command, History, Project, Tick, TrackId, TrackMix};
use purloom_engine::{export_project, ExportRate, ExportSettings, ModuleRegistry};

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
            "purloom-export-cli-{}-{name}-{nonce}",
            std::process::id()
        ));
        fs::create_dir(&dir).unwrap();
        Self {
            dir,
            project: Project::new(),
            history: History::new(),
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    fn run(&mut self, command: Command) {
        self.history.do_(&mut self.project, command).unwrap();
    }

    fn wav(
        &mut self,
        file: &str,
        seed: usize,
        frames: usize,
        channels: u16,
        rate: u32,
    ) -> (AssetId, String) {
        let samples: Vec<f32> = (0..frames * usize::from(channels))
            .map(|index| (((index + seed * 7) * 37 % 200) as f32 - 100.0) / 400.0)
            .collect();
        let sources = self.dir.join("sources");
        fs::create_dir_all(&sources).unwrap();
        let source = sources.join(file);
        let bytes = encode_wav(
            &samples,
            channels,
            rate,
            OutputFormat::Float32,
            Dither::None,
        );
        fs::write(&source, bytes.unwrap()).unwrap();
        let imported = import_wav(&self.dir, &source).unwrap();
        let id = AssetId(self.project.next_id());
        self.run(imported.add_asset());
        (id, imported.rel_path)
    }

    fn track(&mut self) -> TrackId {
        let id = TrackId(self.project.next_id());
        self.run(Command::AddTrack {
            name: format!("track {}", id.0),
        });
        id
    }

    fn clip(&mut self, track: TrackId, asset: AssetId, start: i64, frames: i64) {
        self.run(Command::AddClip {
            track,
            asset,
            start: Tick(start),
            source_offset: 0,
            source_frames: frames,
        });
    }

    fn mute(&mut self, track: TrackId) {
        self.run(Command::SetTrackMix {
            id: track,
            mix: TrackMix {
                mute: true,
                ..TrackMix::default()
            },
        });
    }

    fn save(&self) -> PathBuf {
        let path = self.path("song.purloom");
        self.project.save_atomic(&path).unwrap();
        path
    }

    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(&self.dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn library_bytes(&self, settings: ExportSettings) -> Vec<u8> {
        let mut store = AssetStore::new(self.dir.clone(), DEFAULT_BUDGET_BYTES);
        let mut bytes = Vec::new();
        export_project(
            &self.project,
            &mut store,
            &ModuleRegistry::builtin(),
            self.project.preferred_sample_rate(),
            &settings,
            &mut bytes,
        )
        .unwrap();
        bytes
    }
}

impl Drop for Scene {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

fn cli(args: &[&str]) -> (u8, String, String) {
    let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = export_command(&args, &mut out, &mut err);
    (
        code,
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    )
}

fn simple(name: &str) -> (Scene, PathBuf) {
    let mut scene = Scene::new(name);
    let (asset, _) = scene.wav("a.wav", 1, 2_400, 2, 48_000);
    let track = scene.track();
    scene.clip(track, asset, 0, 2_400);
    let project = scene.save();
    (scene, project)
}

fn media_file(scene: &Scene, rel_path: &str) -> PathBuf {
    scene.dir.join(rel_path)
}

fn header_bits(bytes: &[u8]) -> u16 {
    u16::from_le_bytes([bytes[34], bytes[35]])
}

fn header_rate(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes[24..28].try_into().unwrap())
}

#[test]
fn a_default_export_writes_the_library_bytes_and_prints_a_summary() {
    let (scene, project) = simple("default");
    let output = scene.path("out.wav");
    let (code, stdout, stderr) = cli(&[text(&project), text(&output)]);
    assert_eq!((code, stderr.as_str()), (0, ""));
    for expected in [
        "exported",
        "48000 Hz",
        "2400 frames",
        "24-bit",
        "0.050 s",
        "clipped 0",
    ] {
        assert!(stdout.contains(expected), "{expected}: {stdout}");
    }
    let written = fs::read(&output).unwrap();
    assert!(written == scene.library_bytes(ExportSettings::default()));
    let spec = WavReader::new(&written[..]).unwrap().spec();
    assert_eq!(
        (spec.channels, spec.sample_rate, spec.frames),
        (2, 48_000, 2_400)
    );
    assert_eq!(
        scene.names(),
        ["media", "out.wav", "song.purloom", "sources"]
    );
}

#[test]
fn options_choose_the_rate_the_format_and_the_dither() {
    let (scene, project) = simple("options");
    let cases: [(&[&str], ExportSettings); 5] = [
        (
            &["--rate", "96000", "--format", "16", "--dither", "none"],
            ExportSettings {
                rate: ExportRate::Hz(96_000),
                format: OutputFormat::Pcm16,
                dither: Some(Dither::None),
                ..ExportSettings::default()
            },
        ),
        (
            &["--format", "16"],
            ExportSettings {
                format: OutputFormat::Pcm16,
                ..ExportSettings::default()
            },
        ),
        (
            &["--format", "f32", "--rate", "44100"],
            ExportSettings {
                rate: ExportRate::Hz(44_100),
                format: OutputFormat::Float32,
                ..ExportSettings::default()
            },
        ),
        (
            &["--dither", "tpdf"],
            ExportSettings {
                dither: Some(Dither::Tpdf),
                ..ExportSettings::default()
            },
        ),
        (
            &["--format", "24", "--dither", "none"],
            ExportSettings {
                dither: Some(Dither::None),
                ..ExportSettings::default()
            },
        ),
    ];
    for (options, settings) in cases {
        let output = scene.path("out.wav");
        let mut args = vec![text(&project), text(&output)];
        args.extend_from_slice(options);
        let (code, _, stderr) = cli(&args);
        assert_eq!((code, stderr.as_str()), (0, ""), "{options:?}");
        let written = fs::read(&output).unwrap();
        let expected = scene.library_bytes(settings.clone());
        assert!(written == expected, "{options:?}");
        let rate = match settings.rate {
            ExportRate::Hz(hz) => hz,
            ExportRate::Current => 48_000,
        };
        assert_eq!(header_rate(&written), rate, "{options:?}");
        let bits = match settings.format {
            OutputFormat::Pcm16 => 16,
            OutputFormat::Pcm24 => 24,
            OutputFormat::Float32 => 32,
        };
        assert_eq!(header_bits(&written), bits, "{options:?}");
        fs::remove_file(&output).unwrap();
    }
}

#[test]
fn options_may_come_before_between_and_after_the_paths() {
    let parsed = |args: &[&str]| {
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        parse_export_args(&args)
    };
    let expected = ExportArgs {
        project: PathBuf::from("p.purloom"),
        output: PathBuf::from("o.wav"),
        rate: ExportRate::Hz(88_200),
        format: OutputFormat::Float32,
        dither: Some(Dither::Tpdf),
        asset_budget_bytes: 65536,
        allow_unavailable: true,
    };
    for order in [
        &[
            "--rate",
            "88200",
            "--format",
            "f32",
            "--dither",
            "tpdf",
            "--allow-unavailable",
            "--budget",
            "65536",
            "p.purloom",
            "o.wav",
        ][..],
        &[
            "p.purloom",
            "--rate",
            "88200",
            "--budget",
            "65536",
            "o.wav",
            "--format",
            "f32",
            "--allow-unavailable",
            "--dither",
            "tpdf",
        ][..],
        &[
            "p.purloom",
            "o.wav",
            "--allow-unavailable",
            "--dither",
            "tpdf",
            "--format",
            "f32",
            "--rate",
            "88200",
            "--budget",
            "65536",
        ][..],
    ] {
        assert_eq!(parsed(order).unwrap(), expected, "{order:?}");
    }
    let defaults = parsed(&["p.purloom", "o.wav"]).unwrap();
    assert_eq!(
        defaults,
        ExportArgs {
            project: PathBuf::from("p.purloom"),
            output: PathBuf::from("o.wav"),
            rate: ExportRate::Current,
            format: OutputFormat::Pcm24,
            dither: None,
            asset_budget_bytes: DEFAULT_BUDGET_BYTES,
            allow_unavailable: false,
        }
    );
}

#[test]
fn bad_arguments_are_usage_errors_that_create_nothing() {
    let (scene, project) = simple("usage");
    let output = scene.path("out.wav");
    let (project, output) = (text(&project), text(&output));
    let cases: Vec<(Vec<&str>, &str)> = vec![
        (vec![], "expected exactly"),
        (vec![project], "expected exactly"),
        (vec![project, output, "extra.wav"], "expected exactly"),
        (vec![project, output, "--rate"], "--rate needs a value"),
        (vec![project, output, "--rate", "abc"], "whole number"),
        (
            vec![project, output, "--rate", "12345"],
            "not an export rate",
        ),
        (vec![project, output, "--rate", "0"], "not an export rate"),
        (
            vec![project, output, "--rate", "22050"],
            "not an export rate",
        ),
        (
            vec![project, output, "--rate", "48000", "--rate", "96000"],
            "given twice",
        ),
        (vec![project, output, "--format", "8"], "16, 24 or f32"),
        (vec![project, output, "--format"], "--format needs a value"),
        (vec![project, output, "--dither", "rpdf"], "none or tpdf"),
        (vec![project, output, "--budget"], "--budget needs a value"),
        (
            vec![project, output, "--budget", "-1"],
            "nonnegative whole number",
        ),
        (
            vec![project, output, "--budget", "1", "--budget", "2"],
            "given twice",
        ),
        (vec![project, output, "--bogus"], "unknown option --bogus"),
    ];
    for (args, message) in cases {
        let (code, stdout, stderr) = cli(&args);
        assert_eq!(code, 2, "{args:?}");
        assert!(stdout.is_empty(), "{args:?}");
        assert!(stderr.contains(message), "{args:?}: {stderr}");
        assert!(stderr.contains(EXPORT_USAGE), "{args:?}: {stderr}");
    }
    assert_eq!(scene.names(), ["media", "song.purloom", "sources"]);
}

#[test]
fn a_missing_or_broken_project_fails_without_touching_the_output() {
    let scene = Scene::new("broken");
    let output = scene.path("out.wav");
    let missing = scene.path("none.purloom");
    let (code, _, stderr) = cli(&[text(&missing), text(&output)]);
    assert_eq!(code, 1);
    assert!(stderr.contains("cannot open"), "{stderr}");
    let garbage = scene.path("garbage.purloom");
    fs::write(&garbage, "this is not a project").unwrap();
    let (code, _, stderr) = cli(&[text(&garbage), text(&output)]);
    assert_eq!(code, 1);
    assert!(stderr.contains("cannot open"), "{stderr}");
    assert_eq!(scene.names(), ["garbage.purloom"]);
}

#[test]
fn a_failed_export_leaves_no_temporary_file_and_keeps_an_existing_output() {
    let mut scene = Scene::new("nothing");
    scene.track();
    let project = scene.save();
    let output = scene.path("out.wav");
    let (code, stdout, stderr) = cli(&[text(&project), text(&output)]);
    assert_eq!(code, 1);
    assert!(stdout.is_empty());
    assert!(stderr.contains("nothing to export"), "{stderr}");
    assert_eq!(scene.names(), ["song.purloom"]);

    fs::write(&output, b"previous export").unwrap();
    let (code, _, _) = cli(&[text(&project), text(&output)]);
    assert_eq!(code, 1);
    assert_eq!(fs::read(&output).unwrap(), b"previous export");
    assert_eq!(scene.names(), ["out.wav", "song.purloom"]);
}

#[test]
fn an_unwritable_destination_fails_without_leaving_a_temporary_file() {
    let (scene, project) = simple("destination");
    let missing_directory = scene.path("no-such-dir").join("out.wav");
    let (code, _, stderr) = cli(&[text(&project), text(&missing_directory)]);
    assert_eq!(code, 1);
    assert!(stderr.contains("cannot create"), "{stderr}");

    let in_the_way = scene.path("out.wav");
    fs::create_dir(&in_the_way).unwrap();
    let (code, _, stderr) = cli(&[text(&project), text(&in_the_way)]);
    assert_eq!(code, 1);
    assert!(stderr.contains("cannot write"), "{stderr}");
    assert_eq!(
        scene.names(),
        ["media", "out.wav", "song.purloom", "sources"]
    );
    assert!(in_the_way.is_dir());
}

#[test]
fn an_audible_asset_budget_failure_preserves_the_output_until_explicitly_allowed() {
    let mut scene = Scene::new("budget");
    let (first, _) = scene.wav("first.wav", 1, 2_400, 2, 48_000);
    let (second, second_path) = scene.wav("second.wav", 2, 2_400, 2, 48_000);
    let track = scene.track();
    scene.clip(track, first, 0, 2_400);
    scene.clip(track, second, 960, 2_400);
    let project = scene.save();
    let output = scene.path("out.wav");
    fs::write(&output, b"previous mix").unwrap();
    let args = [text(&project), text(&output), "--budget", "19200"];

    let (code, stdout, stderr) = cli(&args);
    assert_eq!(code, 1);
    assert!(stdout.is_empty(), "{stdout}");
    assert!(
        stderr.contains("the export asset budget is too small"),
        "{stderr}"
    );
    assert!(
        stderr.contains(&second_path) && stderr.contains("19200"),
        "{stderr}"
    );
    assert_eq!(fs::read(&output).unwrap(), b"previous mix");
    assert_eq!(
        scene.names(),
        ["media", "out.wav", "song.purloom", "sources"]
    );

    let (code, stdout, stderr) = cli(&[args.as_slice(), &["--allow-unavailable"]].concat());
    assert_eq!((code, stderr.as_str()), (0, ""));
    assert!(
        stdout.contains(&second_path) && stdout.contains("19200"),
        "{stdout}"
    );
    let partial = fs::read(&output).unwrap();
    assert_eq!(WavReader::new(&partial[..]).unwrap().spec().frames, 2_400);

    let (code, _, stderr) = cli(&[text(&project), text(&output), "--budget", "38400"]);
    assert_eq!((code, stderr.as_str()), (0, ""));
    assert_eq!(
        fs::read(&output).unwrap(),
        scene.library_bytes(ExportSettings::default())
    );
}

#[test]
fn an_unavailable_asset_fails_unless_allowed_but_the_file_is_written() {
    let mut scene = Scene::new("unavailable");
    let (good, _) = scene.wav("good.wav", 1, 2_400, 2, 48_000);
    let (gone, gone_path) = scene.wav("gone.wav", 2, 2_400, 2, 48_000);
    let (first, second) = (scene.track(), scene.track());
    scene.clip(first, good, 0, 2_400);
    scene.clip(second, gone, 0, 2_400);
    let project = scene.save();
    fs::remove_file(media_file(&scene, &gone_path)).unwrap();
    let output = scene.path("out.wav");

    let (code, stdout, stderr) = cli(&[text(&project), text(&output)]);
    assert_eq!(code, 1);
    assert!(stdout.contains("error: asset #"), "{stdout}");
    assert!(stdout.contains(&gone_path), "{stdout}");
    assert!(stdout.contains("missing"), "{stdout}");
    assert!(!stdout.contains("not audible"), "{stdout}");
    assert!(stderr.contains("1 audible error"), "{stderr}");
    let strict = fs::read(&output).unwrap();
    assert_eq!(WavReader::new(&strict[..]).unwrap().spec().frames, 2_400);

    fs::remove_file(&output).unwrap();
    let (code, stdout, stderr) = cli(&[text(&project), text(&output), "--allow-unavailable"]);
    assert_eq!((code, stderr.as_str()), (0, ""));
    assert!(stdout.contains("error: asset #"), "{stdout}");
    assert!(fs::read(&output).unwrap() == strict);
}

const HOSTILE_PATH: &str = "media/a\u{202e}b.wav";

fn scene_with_hostile_asset(name: &str) -> (Scene, PathBuf) {
    let mut scene = Scene::new(name);
    let (good, _) = scene.wav("good.wav", 1, 2_400, 2, 48_000);
    let bad = AssetId(scene.project.next_id());
    scene.run(Command::AddAsset {
        rel_path: HOSTILE_PATH.to_owned(),
        content_hash: "0".repeat(64),
        channels: 2,
        sample_rate: 48_000,
        frames: 2_400,
    });
    let (first, second) = (scene.track(), scene.track());
    scene.clip(first, good, 0, 2_400);
    scene.clip(second, bad, 0, 2_400);
    let project = scene.save();
    (scene, project)
}

#[test]
fn asset_paths_are_printed_escaped_so_a_hostile_name_cannot_steer_the_terminal() {
    let (scene, project) = scene_with_hostile_asset("escaped");
    let output = scene.path("out.wav");

    let (code, stdout, _) = cli(&[text(&project), text(&output), "--allow-unavailable"]);

    assert_eq!(code, 0, "{stdout}");
    assert!(stdout.contains("\\u{202e}"), "{stdout}");
    assert!(!stdout.contains('\u{202e}'), "{stdout}");
}

#[cfg(unix)]
#[test]
fn the_refusal_to_overwrite_an_audio_file_prints_its_path_escaped() {
    let (scene, project) = scene_with_hostile_asset("escaped-refusal");
    fs::create_dir_all(scene.path("media")).unwrap();
    fs::write(scene.path(HOSTILE_PATH), b"x").unwrap();
    std::os::unix::fs::symlink(scene.path(HOSTILE_PATH), scene.path("plain.wav")).unwrap();

    let (code, _, stderr) = cli(&[text(&project), text(&scene.path("plain.wav"))]);

    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("\\u{202e}"), "{stderr}");
    assert!(!stderr.contains('\u{202e}'), "{stderr}");
}

#[test]
fn a_directory_where_an_audio_file_should_be_is_one_unavailable_asset_not_a_failed_open() {
    let mut scene = Scene::new("folder");
    let (good, _) = scene.wav("good.wav", 1, 2_400, 2, 48_000);
    let (blocked, blocked_path) = scene.wav("blocked.wav", 2, 2_400, 2, 48_000);
    let (first, second) = (scene.track(), scene.track());
    scene.clip(first, good, 0, 2_400);
    scene.clip(second, blocked, 0, 2_400);
    let project = scene.save();
    let blocker = media_file(&scene, &blocked_path);
    fs::remove_file(&blocker).unwrap();
    fs::create_dir(&blocker).unwrap();
    let output = scene.path("out.wav");

    let (code, stdout, stderr) = cli(&[text(&project), text(&output), "--allow-unavailable"]);

    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(stdout.contains("error: asset #"), "{stdout}");
    assert!(stdout.contains("cannot be read"), "{stdout}");
    let written = fs::read(&output).unwrap();
    assert_eq!(WavReader::new(&written[..]).unwrap().spec().frames, 2_400);
}

#[test]
fn an_unavailable_asset_on_a_muted_track_is_listed_but_does_not_fail() {
    let mut scene = Scene::new("muted");
    let (good, _) = scene.wav("good.wav", 1, 2_400, 2, 48_000);
    let (gone, gone_path) = scene.wav("gone.wav", 2, 2_400, 2, 48_000);
    let (audible, quiet) = (scene.track(), scene.track());
    scene.clip(audible, good, 0, 2_400);
    scene.clip(quiet, gone, 0, 2_400);
    scene.mute(quiet);
    let project = scene.save();
    fs::remove_file(media_file(&scene, &gone_path)).unwrap();
    let output = scene.path("out.wav");

    let (code, stdout, stderr) = cli(&[text(&project), text(&output)]);
    assert_eq!((code, stderr.as_str()), (0, ""));
    assert!(stdout.contains("error: asset #"), "{stdout}");
    assert!(stdout.contains("(not audible)"), "{stdout}");

    scene.clip(audible, gone, 100, 1_000);
    scene.save();
    let (code, stdout, stderr) = cli(&[text(&project), text(&output)]);
    assert_eq!(code, 1);
    assert!(!stdout.contains("(not audible)"), "{stdout}");
    assert!(stderr.contains("1 audible error"), "{stderr}");
}

#[test]
fn nothing_to_export_still_names_the_unavailable_assets() {
    let mut scene = Scene::new("lost");
    let (gone, gone_path) = scene.wav("gone.wav", 2, 2_400, 2, 48_000);
    let track = scene.track();
    scene.clip(track, gone, 0, 2_400);
    let project = scene.save();
    fs::remove_file(media_file(&scene, &gone_path)).unwrap();
    let output = scene.path("out.wav");
    let (code, _, stderr) = cli(&[text(&project), text(&output)]);
    assert_eq!(code, 1);
    assert!(stderr.contains("nothing to export"), "{stderr}");
    assert!(stderr.contains(&gone_path), "{stderr}");
    assert!(stderr.contains("missing"), "{stderr}");
    assert!(!output.exists());
}

#[test]
fn the_output_may_not_replace_the_project_or_one_of_its_audio_files() {
    let mut scene = Scene::new("clobber");
    let (asset, rel_path) = scene.wav("a.wav", 1, 2_400, 2, 48_000);
    let track = scene.track();
    scene.clip(track, asset, 0, 2_400);
    let project = scene.save();
    let project_bytes = fs::read(&project).unwrap();
    let audio = media_file(&scene, &rel_path);
    let audio_bytes = fs::read(&audio).unwrap();

    let (code, _, stderr) = cli(&[text(&project), text(&project)]);
    assert_eq!(code, 2);
    assert!(stderr.contains("is the project file"), "{stderr}");
    let (code, _, stderr) = cli(&[text(&project), text(&audio)]);
    assert_eq!(code, 2);
    assert!(stderr.contains("is the audio file of asset"), "{stderr}");
    assert_eq!(fs::read(&project).unwrap(), project_bytes);
    assert_eq!(fs::read(&audio).unwrap(), audio_bytes);
    assert!(scene.names().iter().all(|name| !name.ends_with(".partial")));
}

#[test]
fn a_relative_project_path_uses_its_own_folder_as_the_media_root() {
    let (scene, _) = simple("relative");
    let binary = env!("CARGO_BIN_EXE_purloom");
    let output = Process::new(binary)
        .current_dir(&scene.dir)
        .args(["export", "song.purloom", "out.wav", "--format", "16"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let written = fs::read(scene.path("out.wav")).unwrap();
    let expected = scene.library_bytes(ExportSettings {
        format: OutputFormat::Pcm16,
        ..ExportSettings::default()
    });
    assert!(written == expected);
}

#[test]
fn the_binary_reports_usage_and_failures_with_the_documented_exit_codes() {
    let (scene, project) = simple("binary");
    let binary = env!("CARGO_BIN_EXE_purloom");
    let run = |args: &[&str]| Process::new(binary).args(args).output().unwrap();

    let output = scene.path("out.wav");
    let done = run(&["export", text(&project), text(&output)]);
    assert_eq!(done.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&done.stdout).contains("2400 frames"));
    assert!(output.exists());

    let bad_rate = run(&["export", text(&project), text(&output), "--rate", "12345"]);
    assert_eq!(bad_rate.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad_rate.stderr).contains("not an export rate"));

    let no_arguments = run(&["export"]);
    assert_eq!(no_arguments.status.code(), Some(2));

    let missing = scene.path("none.purloom");
    let failed = run(&["export", text(&missing), text(&output)]);
    assert_eq!(failed.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&failed.stderr).contains("cannot open"));

    let unknown = run(&["bounce"]);
    assert_eq!(unknown.status.code(), Some(2));
    let usage = String::from_utf8_lossy(&unknown.stderr);
    assert!(usage.contains("export <project> <out.wav>"), "{usage}");
    assert!(usage.contains("demo <output-dir>"), "{usage}");
}

fn folder_scene() -> (Scene, PathBuf) {
    let (scene, file) = simple("现场 01");
    let project = scene.path("project.purloom");
    fs::rename(file, &project).unwrap();
    (scene, project)
}

#[test]
fn project_folder_inspect_compiles_the_song_but_respects_an_explicit_file() {
    let (scene, _) = folder_scene();
    let empty = scene.path("another.purloom");
    Project::new().save_atomic(&empty).unwrap();
    let inspect = |path: &Path| {
        let out = Process::new(env!("CARGO_BIN_EXE_purloom"))
            .args(["inspect", text(path), "--json", "--compile"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
    };
    assert_eq!(inspect(&empty)["counts"]["audio_clips"], 0);
    let report = inspect(&scene.dir);
    assert_eq!(report["assets"][0]["status"], "ok");
    assert_eq!(report["compile"]["audible_errors"], 0);
    assert_eq!(report["compile"]["content_end"], 2_400);
}

fn export_folder(json: bool) {
    let (scene, project) = folder_scene();
    let media = scene.path(&scene.project.assets().values().next().unwrap().rel_path);
    let output = scene.path("混音 01.wav");
    let run = |target: &Path, code: i32| {
        let out = Process::new(env!("CARGO_BIN_EXE_purloom"))
            .args(["export", text(&scene.dir), text(target)])
            .args(json.then_some("--json"))
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        if json {
            let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(report["exit_code"], code);
            if code == 0 {
                assert_eq!(report["summary"]["frames"], 2_400);
            } else {
                assert_eq!(report["kind"], "usage");
            }
        }
    };
    let originals = [project, media].map(|p| (fs::read(&p).unwrap(), p));
    let expected = scene.library_bytes(ExportSettings::default());
    run(&output, 0);
    assert!(fs::read(output).unwrap() == expected);
    for (_, path) in &originals {
        run(path, 2);
    }
    for (bytes, path) in originals {
        assert!(fs::read(path).unwrap() == bytes);
    }
}

#[test]
fn project_folder_wav_export_protects_the_song_and_its_media() {
    export_folder(false);
}

#[test]
fn project_folder_json_wav_export_protects_the_song_and_its_media() {
    export_folder(true);
}

fn protect_offline_asset(json: bool, link: Option<&str>) {
    let mut scene = Scene::new("offline-output");
    let (good, good_rel) = scene.wav("good.wav", 1, 2_400, 2, 48_000);
    let (gone, gone_rel) = scene.wav("gone.wav", 2, 2_400, 2, 48_000);
    let (a, b) = (scene.track(), scene.track());
    scene.clip(a, good, 0, 2_400);
    scene.clip(b, gone, 0, 2_400);
    let project = scene.path("project.purloom");
    scene.project.save_atomic(&project).unwrap();
    let originals = [project, scene.path(&good_rel)].map(|p| (fs::read(&p).unwrap(), p));
    let asset = scene.path(&gone_rel);
    fs::remove_file(&asset).unwrap();
    #[cfg(unix)]
    if let Some(target) = link {
        std::os::unix::fs::symlink(target, &asset).unwrap();
    }

    let run = |output: &Path, allow: bool| {
        Process::new(env!("CARGO_BIN_EXE_purloom"))
            .current_dir(&scene.dir)
            .arg("export")
            .arg(&scene.dir)
            .arg(output)
            .args(json.then_some("--json"))
            .args(allow.then_some("--allow-unavailable"))
            .output()
            .unwrap()
    };
    let refuse = |output: &Path, allow: bool| {
        let out = run(output, allow);
        if let Some(target) = link {
            assert_eq!(
                fs::read_link(&asset).ok().as_deref(),
                Some(Path::new(target)),
                "replaced offline link via {output:?}: {out:?}"
            );
        } else {
            assert!(
                matches!(fs::symlink_metadata(&asset), Err(e) if e.kind() == std::io::ErrorKind::NotFound),
                "wrote into missing asset via {output:?}: {out:?}"
            );
        }
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("choose another output"),
            "{out:?}"
        );
        if json {
            let body: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(body["status"], "error");
            assert_eq!(body["kind"], "usage");
            assert_eq!(body["exit_code"], 2);
        }
    };

    let leaf = asset.file_name().unwrap();
    let relative = Path::new(&gone_rel).parent().unwrap();
    refuse(&asset, false);
    refuse(&relative.join(".").join(leaf), true);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(relative, scene.path("alias")).unwrap();
        refuse(&Path::new("alias").join(leaf), true);
    }
    let different = scene.path("mixes");
    fs::create_dir(&different).unwrap();
    let allowed = run(&different.join(leaf), true);
    assert!(allowed.status.success(), "{allowed:?}");
    let bytes = fs::read(different.join(leaf)).unwrap();
    assert_eq!(WavReader::new(&bytes[..]).unwrap().spec().frames, 2_400);
    for (original, path) in originals {
        assert!(fs::read(path).unwrap() == original);
    }
}

#[test]
fn project_folder_protects_offline_missing_asset() {
    protect_offline_asset(false, None);
}

#[test]
fn project_folder_protects_offline_missing_asset_json() {
    protect_offline_asset(true, None);
}

#[cfg(unix)]
#[test]
fn project_folder_protects_offline_dangling_asset_link() {
    protect_offline_asset(false, Some("../external/take.wav"));
}

#[cfg(unix)]
#[test]
fn project_folder_protects_offline_dangling_asset_link_json() {
    protect_offline_asset(true, Some("../external/take.wav"));
}

fn saved_insert_project(tag: &str) -> (Scene, TrackId, TrackId) {
    use purloom_core::{SavedInsert, SavedInsertFormat};
    use purloom_engine::{PluginFormat, PluginOpaqueState};
    let mut scene = Scene::new(tag);
    let (asset, _) = scene.wav("loop.wav", 1, 2400, 2, 48_000);
    let wet = scene.track();
    let dry = scene.track();
    scene.clip(wet, asset, 0, 2400);
    scene.clip(dry, asset, 0, 2400);
    let opaque = PluginOpaqueState::new(
        PluginFormat::Clap,
        "test.local.echo",
        "1.0.0",
        vec![1, 2, 3, 4],
        1,
    );
    scene.run(Command::SetSavedInsert {
        track: wet,
        insert: Some(SavedInsert {
            slot_id: 917,
            format: SavedInsertFormat::Clap,
            stable_id: opaque.plugin_id,
            name: "Echo".into(),
            version: opaque.version,
            binary_hash: [0x51; 32],
            state: opaque.blob,
            state_hash: opaque.blake3_hash,
        }),
    });
    scene
        .project
        .save_atomic(scene.path("project.purloom"))
        .unwrap();
    (scene, wet, dry)
}

#[test]
fn saved_insert_cannot_be_waived_as_unavailable_media_in_plain_or_json_wav_export() {
    let (scene, _, _) = saved_insert_project("offline-saved-insert-cli");
    let target = scene.path("approved.wav");
    fs::write(&target, b"approved master").unwrap();
    let before = scene.names();
    for json in [false, true] {
        for allow in [false, true] {
            let out = Process::new(env!("CARGO_BIN_EXE_purloom"))
                .args(["export", text(&scene.dir), text(&target)])
                .args(json.then_some("--json"))
                .args(allow.then_some("--allow-unavailable"))
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(1), "{out:?}");
            if json {
                let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
                assert_eq!(report["exit_code"], 1);
                assert!(
                    report.get("summary").is_none() && report.to_string().contains("917"),
                    "{report}"
                );
            } else {
                assert!(
                    String::from_utf8_lossy(&out.stderr).contains("917"),
                    "{out:?}"
                );
            }
            assert_eq!(fs::read(&target).unwrap(), b"approved master");
            assert_eq!(scene.names(), before);
        }
    }
}

#[test]
fn saved_insert_after_reopen_blocks_dry_master_and_wet_print_not_unrelated_track() {
    use purloom_app::studio::{BounceTarget, FreezeOptions, Services, Studio};
    let (scene, wet, dry) = saved_insert_project("offline-saved-insert-studio");
    let mut studio = Studio::open_folder(&scene.dir, Services::headless()).unwrap();
    let snapshot = studio.project().snapshot();
    assert!(snapshot.saved_insert(wet).is_some());
    let target = scene.path("master.wav");
    let result = studio.start_export(crate::export_job_common::request(target.clone()));
    assert!(
        result.message.is_some() && studio.export_progress().is_none(),
        "{result:?}"
    );
    assert!(!target.exists());
    let print = |s: &mut Studio, track| {
        s.bounce_range_in_place(
            track,
            Tick(0),
            Tick(80),
            BounceTarget::NewAudioTrack { name: None },
            FreezeOptions::default()
                .with_sample_rate(48_000)
                .with_tail_seconds(0.0),
        )
    };
    let media = || fs::read_dir(scene.path("media")).unwrap().count();
    let count = media();
    let undo = studio.history().undo_len();
    assert!(print(&mut studio, wet).is_err());
    assert_eq!(studio.project(), &snapshot);
    assert_eq!(studio.history().undo_len(), undo);
    assert_eq!(media(), count);
    let report = print(&mut studio, dry).unwrap();
    assert_eq!(report.source_track_id, dry);
    assert!(report.peak > 0.1, "{report:?}");
    assert_eq!(
        studio.project().saved_insert(wet),
        snapshot.saved_insert(wet)
    );
    // An explicitly lossy interchange is not a promise to deliver the plug-in sound.
    studio.export_ump_events(false).unwrap();
    studio
        .export_dawproject(&scene.path("exchange.dawproject"))
        .unwrap();
}
