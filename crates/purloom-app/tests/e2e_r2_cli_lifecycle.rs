mod e2e_r2_support;

use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::process::Command as Process;

use e2e_r2_support::{
    encode_tone_wav, read_wav_f32, run_purloom_cli, run_purloom_str, without_next_id,
    HeadlessStudio, TempDir,
};
use purloom_app::preferences::{Preferences, PreviewVolumePreference};
use purloom_app::studio::Request;
use purloom_app::{ActionId, ActionRegistry, ActionTrigger, AppAction};
use purloom_audio_io::{import_wav_into, OutputFormat};
use purloom_core::{
    open_project, required_reader, save_atomic, save_to_string, validate_track_name, AssetId,
    AssetStatus, ClipId, Command, DeviceId, EdgeFadeMode, EdgeFades, Error, History,
    InvariantViolation, LanePoint, LoopRange, NewNote, Project, Shape, Target, Tempo, TempoMap,
    Tick, TrackId, TrackKind, MAX_NOTE_KEY, MAX_NOTE_VELOCITY, MAX_TIME,
};
use purloom_engine::{export_project, ExportRange, ExportRate, ExportSettings, ModuleRegistry};

fn create_dir_escape(target: &Path, link: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).expect("create unix dir symlink");
    #[cfg(windows)]
    {
        if std::os::windows::fs::symlink_dir(target, link).is_ok() {
            return;
        }
        let status = Process::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .expect("invoke mklink /J");
        assert!(
            status.status.success(),
            "mklink /J failed: {}",
            String::from_utf8_lossy(&status.stderr)
        );
    }
}

fn try_create_file_symlink(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).expect("create unix file symlink");
        true
    }
    #[cfg(windows)]
    {
        match std::os::windows::fs::symlink_file(target, link) {
            Ok(()) => true,
            Err(err) => {
                if std::env::var_os("PURLOOM_REQUIRE_SYMLINKS").is_some() {
                    panic!("PURLOOM_REQUIRE_SYMLINKS set but symlink_file failed: {err}");
                }
                false
            }
        }
    }
}

#[test]
fn t1_e2_01_cli_version_and_usage() {
    let ver = run_purloom_str(&["--version"], true);
    assert_eq!(ver.code, Some(0));
    assert_eq!(ver.stdout.trim(), "Purloom Studio 0.1.0");
    assert!(ver.stderr.is_empty());

    let bad = run_purloom_str(&["unknown-subcommand"], true);
    assert_eq!(bad.code, Some(2));
    assert!(bad.stderr.contains("usage: purloom"));
}

#[test]
fn t1_e2_02_sample_project_open_and_export_pipeline() {
    let temp = TempDir::new("t1-e2-02");
    let proj_dir = temp.join("sample");
    let res = run_purloom_str(&["sample-project", proj_dir.to_str().unwrap()], true);
    assert_eq!(res.code, Some(0), "stderr: {}", res.stderr);

    let opened = open_project(&proj_dir.join("project.purloom")).expect("open sample project");
    assert!(!opened.asset_statuses.is_empty());
    for (id, status) in &opened.asset_statuses {
        assert_eq!(status, &AssetStatus::Ok, "asset {id:?} not Ok");
    }

    let proj_file = proj_dir.join("project.purloom");
    let wav_a = temp.join("out-a.wav");
    let wav_b = temp.join("out-b.wav");
    for out in [&wav_a, &wav_b] {
        let exp = run_purloom_str(
            &[
                "export",
                proj_file.to_str().unwrap(),
                out.to_str().unwrap(),
                "--rate",
                "48000",
                "--format",
                "24",
                "--dither",
                "none",
            ],
            true,
        );
        assert_eq!(exp.code, Some(0), "export failed: {}", exp.stderr);
    }
    assert_eq!(
        fs::read(&wav_a).unwrap(),
        fs::read(&wav_b).unwrap(),
        "sample-project export must be byte-deterministic"
    );
    let (spec, samples) = read_wav_f32(&wav_a);
    assert_eq!(spec.sample_rate, 48_000);
    assert_eq!(spec.channels, 2);
    let peak = samples.iter().fold(0.0_f32, |m, &s| m.max(s.abs()));
    assert!(peak > 0.01, "expected audible sample export, peak={peak}");
}

#[test]
fn t1_e2_03_demo_and_ui_snapshot_headless_cli() {
    let temp = TempDir::new("t1-e2-03");
    let demo_dir = temp.join("demo");
    let demo = run_purloom_str(&["demo", demo_dir.to_str().unwrap()], true);
    assert_eq!(demo.code, Some(0), "demo stderr: {}", demo.stderr);
    assert!(demo_dir.join("living-canvas.wav").is_file());
    assert!(demo_dir.join("living-canvas.png").is_file());
    let (spec, samples) = read_wav_f32(&demo_dir.join("living-canvas.wav"));
    assert_eq!(spec.channels, 2);
    assert!(!samples.is_empty());

    let proj_dir = temp.join("sample");
    let sample = run_purloom_str(&["sample-project", proj_dir.to_str().unwrap()], true);
    assert_eq!(sample.code, Some(0));

    let snap_dir = temp.join("snap");
    let snap = run_purloom_str(
        &[
            "ui-snapshot",
            snap_dir.to_str().unwrap(),
            "--project",
            proj_dir.to_str().unwrap(),
        ],
        true,
    );
    assert_eq!(snap.code, Some(0), "snapshot stderr: {}", snap.stderr);
    let arr_png = fs::read(snap_dir.join("arrangement.png")).expect("arrangement.png");
    assert_eq!(&arr_png[..8], b"\x89PNG\r\n\x1a\n");
}

#[test]
fn t1_e2_04_studio_lifecycle_create_edit_save_reopen_undo() {
    let mut hs = HeadlessStudio::new("t1-e2-04", 48_000);
    let song_dir = hs.temp.join("song");
    hs.studio.request(Request::New {
        folder: song_dir.clone(),
    });
    hs.idle();
    assert!(hs.studio.is_open());

    let src_wav = hs.temp.join("tone.wav");
    fs::write(
        &src_wav,
        encode_tone_wav(48_000, 1, 48_000, OutputFormat::Pcm16, 440.0, 0.4),
    )
    .unwrap();
    let gen = hs.studio.generation();
    hs.studio.import_project_audio(gen, vec![src_wav]);
    hs.idle();

    let asset = *hs.studio.project().assets().keys().next().expect("asset");
    let track = TrackId(
        hs.commit(Command::AddTrack {
            name: "Lead".to_owned(),
        })
        .changes
        .created[0],
    );
    hs.commit(Command::AddClip {
        track,
        asset,
        start: Tick(0),
        source_offset: 0,
        source_frames: 24_000,
    });
    let note_clip = ClipId(
        hs.commit(Command::AddNoteClip {
            track,
            start: Tick(960),
            length: Tick(1_920),
        })
        .changes
        .created[0],
    );
    hs.commit(Command::AddNotes {
        clip: note_clip,
        notes: vec![NewNote {
            start: Tick(0),
            length: Tick(480),
            key: 60,
            velocity: 100,
        }],
    });
    hs.commit(Command::AddLane {
        target: Target::Gain(track),
        points: vec![
            LanePoint {
                tick: Tick(0),
                value: 1.0,
                shape: Shape::Linear,
            },
            LanePoint {
                tick: Tick(1_920),
                value: 0.5,
                shape: Shape::Hold,
            },
        ],
    });

    assert!(hs.studio.is_dirty());
    let before_save = hs.studio.project().snapshot();
    hs.studio.request(Request::Save);
    hs.idle();
    assert!(!hs.studio.is_dirty());

    let reopened = open_project(&song_dir.join("project.purloom")).expect("reopen saved");
    assert_eq!(reopened.project, before_save);

    assert!(hs.studio.undo().changed);
    assert!(hs.studio.is_dirty());
    assert!(hs.studio.redo().changed);
    assert_eq!(hs.studio.project(), &before_save);
}

#[test]
fn t1_e2_05_preferences_and_keymap_persistence_roundtrip() {
    let temp = TempDir::new("t1-e2-05");
    let prefs_path = temp.join("preferences.json");
    let mut prefs = Preferences::default();
    prefs.preview_volume = PreviewVolumePreference::Db(-12.5);
    prefs.set_top_bar_pins(Some(&["Undo".to_owned(), "SaveProject".to_owned()]));
    prefs.save(&prefs_path).expect("save preferences");

    let (loaded, notices) = Preferences::load(&prefs_path);
    assert!(notices.is_empty(), "unexpected notices: {notices:?}");
    assert_eq!(loaded.preview_volume, PreviewVolumePreference::Db(-12.5));
    assert_eq!(
        loaded.top_bar_pins().unwrap(),
        Some(vec!["Undo".to_owned(), "SaveProject".to_owned()])
    );

    let keys_path = temp.join("shortcuts.json");
    let custom: ActionTrigger = "Primary+Shift+S".parse().expect("parse shortcut");
    let save_id = ActionId::from_app_action(AppAction::SaveProject).expect("save_project id");
    let mut reg = ActionRegistry::builtins();
    reg.set_user_triggers(&save_id, vec![custom])
        .expect("set shortcut override");
    reg.save_shortcuts(&keys_path).expect("save shortcuts");
    let reg2 = ActionRegistry::load_shortcuts(&keys_path).expect("load shortcuts");
    assert_eq!(
        reg.effective_triggers(&save_id),
        reg2.effective_triggers(&save_id)
    );
    let loaded_labels = reg2.trigger_labels(&save_id, false);
    assert_eq!(loaded_labels.len(), 1);
}

#[test]
#[ignore = "R2 target: requires M4 (issues #4 symlink containment & #5 concurrent save rollback fencing)"]
fn t1_e2_06_open_project_symlink_containment_and_save_guard() {
    // Part 1: Issue #4 — Symlink / Windows NTFS Junction Containment
    let temp = TempDir::new("t1-e2-06");
    let proj_dir = temp.join("proj");
    let outside_dir = temp.join("outside");
    fs::create_dir_all(proj_dir.join("media")).unwrap();
    fs::create_dir_all(&outside_dir).unwrap();
    let outside_bytes = encode_tone_wav(4800, 1, 48_000, OutputFormat::Pcm16, 220.0, 0.25);
    let outside_in_dir = outside_dir.join("escape.wav");
    fs::write(&outside_in_dir, &outside_bytes).unwrap();
    let outside_file = temp.join("secret_outside.wav");
    fs::write(&outside_file, &outside_bytes).unwrap();

    create_dir_escape(&outside_dir, &proj_dir.join("media/sub"));
    let has_file_symlink =
        try_create_file_symlink(&outside_file, &proj_dir.join("media/escape.wav"));

    let mut project = Project::new();
    let wrong_hash = "0".repeat(64);
    project
        .apply(Command::AddAsset {
            rel_path: "media/sub/escape.wav".to_owned(),
            content_hash: wrong_hash.clone(),
            channels: 1,
            sample_rate: 48_000,
            frames: 4800,
        })
        .unwrap();
    if has_file_symlink {
        project
            .apply(Command::AddAsset {
                rel_path: "media/escape.wav".to_owned(),
                content_hash: wrong_hash,
                channels: 1,
                sample_rate: 48_000,
                frames: 4800,
            })
            .unwrap();
    }
    let file = proj_dir.join("project.purloom");
    save_atomic(&project, &file).unwrap();

    let opened = open_project(&file).expect("open_project should return status map");
    assert!(!opened.asset_statuses.is_empty());
    for (id, status) in &opened.asset_statuses {
        assert!(
            matches!(status, AssetStatus::Unreadable(_)),
            "issue #4: escape asset {id:?} must be refused as Unreadable, got {status:?}"
        );
        assert_ne!(status, &AssetStatus::HashMismatch);
    }

    // Part 2a: Issue #5 — Concurrent Multi-Thread save_atomic Serialization
    let save_dir = temp.join("concurrent_save");
    fs::create_dir_all(&save_dir).unwrap();
    let save_file = save_dir.join("project.purloom");
    let mut proj_a = Project::new();
    proj_a
        .apply(Command::AddTrack {
            name: "Alpha".to_owned(),
        })
        .unwrap();
    let mut proj_b = Project::new();
    proj_b
        .apply(Command::AddTrack {
            name: "Beta".to_owned(),
        })
        .unwrap();
    proj_b
        .apply(Command::AddTrack {
            name: "Gamma".to_owned(),
        })
        .unwrap();
    save_atomic(&proj_a, &save_file).unwrap();

    std::thread::scope(|s| {
        for tid in 0..4_usize {
            let p_ref = if tid % 2 == 0 { &proj_a } else { &proj_b };
            let target = &save_file;
            s.spawn(move || {
                for _ in 0..6 {
                    save_atomic(p_ref, target).expect("concurrent save_atomic serialized");
                }
            });
        }
    });
    let loaded_main = open_project(&save_file)
        .expect("final file parses cleanly")
        .project;
    assert!(
        loaded_main == proj_a || loaded_main == proj_b,
        "concurrent saves must never tear JSON"
    );
    let bak_file = save_dir.join("project.purloom.bak");
    if bak_file.exists() {
        let loaded_bak = open_project(&bak_file)
            .expect(".bak parses cleanly")
            .project;
        assert!(loaded_bak == proj_a || loaded_bak == proj_b);
    }
    for entry in fs::read_dir(&save_dir).unwrap().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        assert!(
            !name.contains(".tmp") && !name.ends_with(".lock"),
            "leftover temp/lock file after concurrent save: {name}"
        );
    }

    // Part 2b: Pre-existing .lock Symlink & Held-Lock Non-Clobber Fencing
    let lock_path = save_dir.join("project.purloom.lock");
    let outside_lock_target = temp.join("outside_lock_target.txt");
    fs::write(&outside_lock_target, b"keep-outside").unwrap();
    let before_save_bytes = fs::read_to_string(&save_file).unwrap();
    if try_create_file_symlink(&outside_lock_target, &lock_path) {
        let err = save_atomic(&proj_a, &save_file).unwrap_err();
        let _ = fs::remove_file(&lock_path);
        assert!(
            matches!(err, Error::Io(_)),
            "symlinked .lock must be refused, got {err:?}"
        );
        assert_eq!(fs::read(&outside_lock_target).unwrap(), b"keep-outside");
        assert_eq!(fs::read_to_string(&save_file).unwrap(), before_save_bytes);
    }

    fs::write(&lock_path, b"held-by-peer").unwrap();
    let held_err = save_atomic(&proj_a, &save_file).unwrap_err();
    let _ = fs::remove_file(&lock_path);
    assert!(
        matches!(held_err, Error::Io(_)),
        "held .lock must fail cleanly, got {held_err:?}"
    );
    assert_eq!(fs::read_to_string(&save_file).unwrap(), before_save_bytes);
    save_atomic(&proj_b, &save_file).expect("save succeeds once peer lock clears");

    // Part 2c: FileIsNewer Rollback Preservation
    let newer_dir = temp.join("newer_save");
    fs::create_dir_all(&newer_dir).unwrap();
    let newer_file = newer_dir.join("project.purloom");
    let newer_bak = newer_dir.join("project.purloom.bak");
    let newer_json = r#"{"format":"purloom-project","version":99,"min_reader":99,"preferred_sample_rate":48000,"next_id":1,"tempo_map":[],"meter_map":[],"assets":[],"tracks":[],"clips":[]}"#;
    fs::write(&newer_file, newer_json).unwrap();
    fs::write(&newer_bak, b"keep-bak").unwrap();
    let newer_err = save_atomic(&proj_a, &newer_file).unwrap_err();
    assert!(matches!(newer_err, Error::FileIsNewer { .. }));
    assert_eq!(fs::read_to_string(&newer_file).unwrap(), newer_json);
    assert_eq!(fs::read(&newer_bak).unwrap(), b"keep-bak");

    // Part 2d: Studio Mid-Save Edit Dirty-Flag Fencing
    let mut hs = HeadlessStudio::new("t1-e2-06-fence", 48_000);
    let fence_dir = hs.temp.join("fence_song");
    hs.studio.request(Request::New {
        folder: fence_dir.clone(),
    });
    hs.idle();
    hs.commit(Command::AddTrack {
        name: "T1".to_owned(),
    });
    hs.studio.request(Request::Save);
    hs.commit(Command::AddTrack {
        name: "T2".to_owned(),
    });
    hs.idle();
    assert!(
        hs.studio.is_dirty(),
        "issue #5: edit T2 during in-flight Save must preserve dirty flag"
    );
    let after_first_save = open_project(&fence_dir.join("project.purloom"))
        .unwrap()
        .project;
    assert_eq!(after_first_save.tracks().len(), 1);
    hs.studio.request(Request::Save);
    hs.idle();
    assert!(!hs.studio.is_dirty());
    let after_second_save = open_project(&fence_dir.join("project.purloom"))
        .unwrap()
        .project;
    assert_eq!(after_second_save.tracks().len(), 2);
}

#[test]
fn t2_e2_01_cli_hostile_arguments_and_non_utf8() {
    let temp = TempDir::new("t2-e2-01");
    let proj_dir = temp.join("sample");
    assert_eq!(
        run_purloom_str(&["sample-project", proj_dir.to_str().unwrap()], true).code,
        Some(0)
    );

    let proj_file = proj_dir.join("project.purloom");
    let bad_out = temp.join("never_created.wav");
    let bad_rate = run_purloom_str(
        &[
            "export",
            proj_file.to_str().unwrap(),
            bad_out.to_str().unwrap(),
            "--rate",
            "11025",
        ],
        true,
    );
    assert_eq!(bad_rate.code, Some(2));
    assert!(!bad_out.exists());

    let tiny_budget = run_purloom_str(
        &[
            "export",
            proj_file.to_str().unwrap(),
            bad_out.to_str().unwrap(),
            "--budget",
            "1",
        ],
        true,
    );
    assert_eq!(tiny_budget.code, Some(1));
    assert!(!bad_out.exists());

    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        let bad_os = OsString::from_vec(vec![b'b', b'a', b'd', 0xff]);
        let arg0 = OsString::from("export");
        let arg2 = OsString::from(bad_out.as_os_str());
        let res = run_purloom_cli(&[&arg0, &bad_os, &arg2], true);
        assert_eq!(res.code, Some(2));
        assert!(res.stderr.contains("UTF-8"));
    }
    #[cfg(not(unix))]
    {
        let missing = OsString::from("export");
        let res = run_purloom_cli(&[&missing], true);
        assert_eq!(res.code, Some(2));
    }
}

#[test]
fn t2_e2_02_sample_project_collision_refusal() {
    let temp = TempDir::new("t2-e2-02");
    let existing_file = temp.join("file.txt");
    fs::write(&existing_file, b"keep-me").unwrap();
    let res1 = run_purloom_str(&["sample-project", existing_file.to_str().unwrap()], true);
    assert_ne!(res1.code, Some(0));
    assert_eq!(fs::read(&existing_file).unwrap(), b"keep-me");

    let occupied = temp.join("occupied");
    fs::create_dir_all(&occupied).unwrap();
    fs::write(occupied.join("project.purloom"), b"existing-project").unwrap();
    let res2 = run_purloom_str(&["sample-project", occupied.to_str().unwrap()], true);
    assert_ne!(res2.code, Some(0));
    assert_eq!(
        fs::read(occupied.join("project.purloom")).unwrap(),
        b"existing-project"
    );

    #[cfg(unix)]
    {
        let dangling_proj = temp.join("dangling_proj");
        fs::create_dir_all(&dangling_proj).unwrap();
        std::os::unix::fs::symlink(
            temp.join("missing_target"),
            dangling_proj.join("project.purloom"),
        )
        .unwrap();
        let res3 = run_purloom_str(&["sample-project", dangling_proj.to_str().unwrap()], true);
        assert_ne!(res3.code, Some(0));
    }
}

#[test]
fn t2_e2_03_track_name_and_reserved_device_name_matrix() {
    let mut project = Project::new();
    let next_before = project.next_id();

    let too_long = "a".repeat(129);
    let invalid_names = [
        "",
        "   ",
        "\t\n",
        too_long.as_str(),
        "bad\u{202E}rlo",
        "bad\u{200B}zwsp",
        "bad\u{FEFF}bom",
        "bad\0nul",
    ];
    for name in invalid_names {
        assert!(
            validate_track_name(name).is_err(),
            "expected validate_track_name to reject {name:?}"
        );
        let err = project
            .apply(Command::AddTrack {
                name: name.to_owned(),
            })
            .unwrap_err();
        assert!(matches!(
            err,
            Error::InvariantViolation(InvariantViolation::TrackName)
        ));
        assert_eq!(project.next_id(), next_before);
    }

    let valid_128 = "音".repeat(128);
    assert!(validate_track_name(&valid_128).is_ok());
    project
        .apply(Command::AddTrack {
            name: valid_128.clone(),
        })
        .expect("128-scalar CJK track name allowed");
    assert_eq!(project.tracks()[0].name, valid_128);

    assert!(purloom_core::is_reserved_device_name("CON"));
    assert!(purloom_core::is_reserved_device_name("nul.wav"));
    assert!(purloom_core::is_reserved_device_name("LPT1"));
}

#[test]
fn t2_e2_04_corrupt_hostile_wav_and_non_regular_file_prevention() {
    let temp = TempDir::new("t2-e2-04");
    let proj_dir = temp.join("proj");
    fs::create_dir_all(&proj_dir).unwrap();
    let project = Project::new();

    let empty = temp.join("empty.wav");
    fs::write(&empty, b"").unwrap();
    assert!(import_wav_into(&proj_dir, &empty, &project).is_err());

    let trunc = temp.join("trunc.wav");
    fs::write(&trunc, b"RIFF\x24\x00\x00\x00WAVE").unwrap();
    assert!(import_wav_into(&proj_dir, &trunc, &project).is_err());

    let dir_as_wav = temp.join("dir.wav");
    fs::create_dir_all(&dir_as_wav).unwrap();
    assert!(import_wav_into(&proj_dir, &dir_as_wav, &project).is_err());

    let weird = purloom_audio_io::encode_wav(
        &[f32::NAN, f32::INFINITY, -0.0, 3.0e38],
        2,
        48_000,
        OutputFormat::Float32,
        purloom_audio_io::Dither::None,
    )
    .unwrap();
    let hostile_wav = temp.join("hostile_f32.wav");
    fs::write(&hostile_wav, weird).unwrap();
    let imported = import_wav_into(&proj_dir, &hostile_wav, &project).expect("import float32");
    assert_eq!(imported.channels, 2);
}

#[test]
fn t2_e2_05_version_guard_and_preferences_bad_backup_exhaustion() {
    let temp = TempDir::new("t2-e2-05");
    let newer_json = r#"{
  "format": "purloom-project",
  "version": 99,
  "min_reader": 99,
  "preferred_sample_rate": 48000,
  "next_id": 1,
  "tempo_map": [],
  "meter_map": [],
  "assets": [],
  "tracks": [],
  "clips": []
}
"#;
    let file = temp.join("future.purloom");
    fs::write(&file, newer_json).unwrap();
    let err = open_project(&file).unwrap_err();
    assert!(
        matches!(err, Error::UnsupportedVersion { version: 99 }),
        "unexpected error: {err:?}"
    );

    let save_err = save_atomic(&Project::new(), &file).unwrap_err();
    assert!(
        matches!(save_err, Error::FileIsNewer { .. }),
        "expected FileIsNewer, got {save_err:?}"
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), newer_json);

    let prefs_path = temp.join("preferences.json");
    fs::write(&prefs_path, b"{not valid json").unwrap();
    for i in 0..10 {
        let backup = if i == 0 {
            temp.join("preferences.json.bad")
        } else {
            temp.join(format!("preferences.json.bad.{i}"))
        };
        fs::write(&backup, b"old-bad").unwrap();
    }
    let (loaded, notices) = Preferences::load(&prefs_path);
    assert_eq!(loaded, Preferences::default());
    assert!(!notices.is_empty());
    let save_res = loaded.save(&prefs_path);
    assert!(
        save_res.is_err(),
        "expected error when .bad..bad.9 backup slots are exhausted"
    );
}

#[test]
#[ignore = "R2 target: requires M4 (issue #4 symlink escape variants)"]
fn t2_e2_06_symlink_escape_variants() {
    let temp = TempDir::new("t2-e2-06");
    let proj_dir = temp.join("proj");
    fs::create_dir_all(proj_dir.join("media")).unwrap();
    let outside_dir = temp.join("outside");
    fs::create_dir_all(&outside_dir).unwrap();
    let outside_wav = outside_dir.join("secret.wav");
    fs::write(
        &outside_wav,
        encode_tone_wav(2400, 1, 48_000, OutputFormat::Pcm16, 330.0, 0.2),
    )
    .unwrap();

    create_dir_escape(&outside_dir, &proj_dir.join("media/sub"));
    let has_broken_symlink = try_create_file_symlink(
        &outside_dir.join("missing.wav"),
        &proj_dir.join("media/broken.wav"),
    );

    let mut project = Project::new();
    // 1. Command::AddAsset must reject raw `../` path traversal
    let traversal_err = project
        .apply(Command::AddAsset {
            rel_path: "../outside/secret.wav".to_owned(),
            content_hash: "a".repeat(64),
            channels: 1,
            sample_rate: 48_000,
            frames: 2400,
        })
        .unwrap_err();
    assert!(
        matches!(
            traversal_err,
            Error::InvariantViolation(InvariantViolation::AssetPath)
        ),
        "expected AssetPath error on ../ traversal, got {traversal_err:?}"
    );

    // 2. Subdir symlink / Windows NTFS junction escape must be refused as Unreadable(_)
    project
        .apply(Command::AddAsset {
            rel_path: "media/sub/secret.wav".to_owned(),
            content_hash: "a".repeat(64),
            channels: 1,
            sample_rate: 48_000,
            frames: 2400,
        })
        .unwrap();
    if has_broken_symlink {
        project
            .apply(Command::AddAsset {
                rel_path: "media/broken.wav".to_owned(),
                content_hash: "b".repeat(64),
                channels: 1,
                sample_rate: 48_000,
                frames: 2400,
            })
            .unwrap();
    }
    let file = proj_dir.join("project.purloom");
    save_atomic(&project, &file).unwrap();
    let opened = open_project(&file).expect("open_project");
    assert_eq!(
        opened.asset_statuses.len(),
        if has_broken_symlink { 2 } else { 1 }
    );
    let sub_status = opened.asset_statuses.values().next().unwrap();
    assert!(
        matches!(sub_status, AssetStatus::Unreadable(_)),
        "issue #4: directory symlink/junction escape must be Unreadable(_), got {sub_status:?}"
    );
    for (id, status) in &opened.asset_statuses {
        assert!(
            matches!(status, AssetStatus::Unreadable(_) | AssetStatus::Missing),
            "issue #4: escape asset {id:?} returned {status:?}"
        );
        assert_ne!(status, &AssetStatus::HashMismatch);
    }

    // 3. Hand-crafted raw JSON `../outside/secret.wav` traversal on disk must be rejected by open_project
    let raw_dir = temp.join("raw_traversal");
    fs::create_dir_all(&raw_dir).unwrap();
    let raw_json =
        save_to_string(&project).replace("media/sub/secret.wav", "../outside/secret.wav");
    let raw_file = raw_dir.join("project.purloom");
    fs::write(&raw_file, raw_json).unwrap();
    match open_project(&raw_file) {
        Err(_) => {}
        Ok(raw_opened) => {
            for status in raw_opened.asset_statuses.values() {
                assert!(
                    matches!(status, AssetStatus::Unreadable(_)),
                    "raw ../ traversal must not hash outside file, got {status:?}"
                );
            }
        }
    }
}

struct SplitMix64(u64);
impl SplitMix64 {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: usize) -> usize {
        (self.next_u64() as usize) % bound
    }
}

fn push_prop_command(project: &mut Project, history: &mut History, rng: &mut SplitMix64) {
    let track = project.tracks().first().map(|t| t.id);
    let clip = project.note_clips().keys().next().copied();
    for _ in 0..32 {
        let choice = rng.below(5);
        let cmd = match choice {
            0 => Command::SetLoopRange(Some(LoopRange {
                start: Tick((rng.below(16) * 240) as i64),
                end: Tick(((rng.below(16) + 1) * 480) as i64),
            })),
            1 => Command::SetTempoMap {
                tempo_map: TempoMap::new(
                    Tempo::from_bpm(80 + (rng.below(100) as u32)).unwrap(),
                    &[],
                )
                .unwrap(),
            },
            2 if track.is_some() => Command::AddNoteClip {
                track: track.unwrap(),
                start: Tick((rng.below(64) * 240) as i64),
                length: Tick(480),
            },
            3 if clip.is_some() => Command::AddNotes {
                clip: clip.unwrap(),
                notes: vec![NewNote {
                    start: Tick((rng.below(4) * 60) as i64),
                    length: Tick(120),
                    key: 48 + (rng.below(36) as u8),
                    velocity: 60 + (rng.below(60) as u8),
                }],
            },
            _ => Command::AddTrack {
                name: format!("Trk-{}", rng.next_u64() % 10_000),
            },
        };
        if history.do_(project, cmd).is_ok() {
            return;
        }
    }
    panic!("failed to push valid property command");
}

#[test]
#[ignore = "R2 target: requires M4 (issues #12 & #13 history eviction & without_next_id oracle)"]
fn t2_e2_07_history_property_and_save_point_eviction_matrix() {
    // 1. Differential property loop (260 ops) against History::with_limit(6) + without_next_id oracle
    let mut rng = SplitMix64(0x0121_3e2e_a7b8_c9d0);
    let mut project = Project::new();
    let limit = 6_usize;
    let mut history = History::with_limit(limit);
    history
        .do_(
            &mut project,
            Command::AddTrack {
                name: "Base".to_owned(),
            },
        )
        .unwrap();
    let base_track = project.tracks()[0].id;
    history
        .do_(
            &mut project,
            Command::AddNoteClip {
                track: base_track,
                start: Tick(0),
                length: Tick(960),
            },
        )
        .unwrap();
    history.mark_saved();

    let mut snapshots = vec![without_next_id(&save_to_string(&project))];
    let mut cursor = 0_usize;
    let mut saved_cursor: Option<usize> = Some(0);
    let mut prev_next_id = project.next_id();

    for step in 0..260_usize {
        let op = rng.below(10);
        match op {
            0..=4 => {
                push_prop_command(&mut project, &mut history, &mut rng);
                snapshots.truncate(cursor + 1);
                snapshots.push(without_next_id(&save_to_string(&project)));
                cursor += 1;
                if saved_cursor.is_some_and(|s| s > cursor - 1) {
                    saved_cursor = None;
                }
                while snapshots.len() > limit + 1 {
                    snapshots.remove(0);
                    cursor -= 1;
                    saved_cursor = saved_cursor.and_then(|s| s.checked_sub(1));
                }
            }
            5 => {
                // Group of 2 commands
                history.begin_group().unwrap();
                push_prop_command(&mut project, &mut history, &mut rng);
                push_prop_command(&mut project, &mut history, &mut rng);
                history.end_group().unwrap();
                snapshots.truncate(cursor + 1);
                snapshots.push(without_next_id(&save_to_string(&project)));
                cursor += 1;
                if saved_cursor.is_some_and(|s| s > cursor - 1) {
                    saved_cursor = None;
                }
                while snapshots.len() > limit + 1 {
                    snapshots.remove(0);
                    cursor -= 1;
                    saved_cursor = saved_cursor.and_then(|s| s.checked_sub(1));
                }
            }
            6 => {
                // Cancelled group leaves Project and History untouched
                let snap_before = save_to_string(&project);
                history.begin_group().unwrap();
                push_prop_command(&mut project, &mut history, &mut rng);
                history.cancel_group(&mut project).unwrap();
                assert_eq!(
                    without_next_id(&save_to_string(&project)),
                    without_next_id(&snap_before)
                );
            }
            7 if cursor > 0 => {
                assert!(history.undo(&mut project).unwrap());
                cursor -= 1;
            }
            8 if cursor + 1 < snapshots.len() => {
                assert!(history.redo(&mut project).unwrap());
                cursor += 1;
            }
            _ => {
                if step % 17 == 0 {
                    history.mark_saved();
                    saved_cursor = Some(cursor);
                }
            }
        }
        assert!(
            project.next_id() >= prev_next_id,
            "next_id must never decrease"
        );
        prev_next_id = project.next_id();
        assert_eq!(
            without_next_id(&save_to_string(&project)),
            snapshots[cursor],
            "step {step}: undo/redo serialization diverged modulo next_id"
        );
        assert_eq!(
            history.is_dirty(),
            Some(cursor) != saved_cursor,
            "step {step}: dirty state mismatch (cursor={cursor}, saved={saved_cursor:?})"
        );
    }

    // 2. Save-point oldest-retained boundary vs single-entry eviction (entry-limit)
    for exact_limit in [2_usize, 5] {
        let mut p = Project::new();
        let mut h = History::with_limit(exact_limit);
        h.do_(
            &mut p,
            Command::AddTrack {
                name: "S".to_owned(),
            },
        )
        .unwrap();
        h.mark_saved();
        let saved_snap = without_next_id(&save_to_string(&p));
        let mut oldest_after_evict = String::new();

        for i in 0..exact_limit {
            h.do_(
                &mut p,
                Command::SetLoopRange(Some(LoopRange {
                    start: Tick(i as i64 * 10),
                    end: Tick(i as i64 * 10 + 480),
                })),
            )
            .unwrap();
            if i == 0 {
                oldest_after_evict = without_next_id(&save_to_string(&p));
            }
        }
        while h.undo(&mut p).unwrap() {}
        assert!(
            !h.is_dirty(),
            "limit={exact_limit}: save-point at oldest retained boundary must be !is_dirty()"
        );
        assert_eq!(without_next_id(&save_to_string(&p)), saved_snap);

        while h.redo(&mut p).unwrap() {}
        h.do_(
            &mut p,
            Command::SetLoopRange(Some(LoopRange {
                start: Tick(9_000),
                end: Tick(9_480),
            })),
        )
        .unwrap();
        while h.undo(&mut p).unwrap() {}
        assert!(
            h.is_dirty(),
            "limit={exact_limit}: single entry beyond limit must evict save-point"
        );
        assert_eq!(without_next_id(&save_to_string(&p)), oldest_after_evict);
    }

    // 3. Byte-budget eviction + v7/v8/v9 required_reader reversion on undo
    let mut p_budget = Project::new();
    let mut h_budget = History::with_byte_budget(64, 512);
    h_budget
        .do_(
            &mut p_budget,
            Command::AddTrack {
                name: "Budget".to_owned(),
            },
        )
        .unwrap();
    h_budget.mark_saved();
    assert!(!h_budget.is_dirty());
    for i in 0..40_u32 {
        h_budget
            .do_(
                &mut p_budget,
                Command::SetLoopRange(Some(LoopRange {
                    start: Tick(i64::from(i) * 10),
                    end: Tick(i64::from(i) * 10 + 960),
                })),
            )
            .unwrap();
    }
    while h_budget.undo(&mut p_budget).unwrap() {}
    assert!(
        h_budget.is_dirty(),
        "issue #12/#13: byte-budget eviction must leave oldest retained entry dirty"
    );

    let mut p_ver = Project::new();
    let mut h_ver = History::new();
    h_ver
        .do_(
            &mut p_ver,
            Command::AddTrackWithKind {
                name: "V".to_owned(),
                kind: TrackKind::AudioOrInstrument,
                parent_group: None,
            },
        )
        .unwrap();
    let t0 = p_ver.tracks()[0].id;
    let clip_ch = h_ver
        .do_changes(
            &mut p_ver,
            Command::AddNoteClip {
                track: t0,
                start: Tick(0),
                length: Tick(960),
            },
        )
        .unwrap();
    let c0 = ClipId(clip_ch.created[0]);
    let base_reader = required_reader(&p_ver);
    assert!(
        base_reader < 8,
        "non-shared project must require reader < 8, got {base_reader}"
    );
    let before_v_bump = without_next_id(&save_to_string(&p_ver));

    h_ver
        .do_(
            &mut p_ver,
            Command::SetEdgeFades(EdgeFades {
                length_us: 2_500,
                mode: EdgeFadeMode::OnDemand,
            }),
        )
        .unwrap();
    h_ver
        .do_(
            &mut p_ver,
            Command::DuplicateClipLinked {
                id: c0,
                track: t0,
                start: Tick(960),
            },
        )
        .unwrap();
    assert!(required_reader(&p_ver) >= 8);
    h_ver.undo(&mut p_ver).unwrap();
    h_ver.undo(&mut p_ver).unwrap();
    assert_eq!(required_reader(&p_ver), base_reader);
    assert_eq!(without_next_id(&save_to_string(&p_ver)), before_v_bump);

    // Ensure export/compile still deterministic after bounded undo exhaustion
    let temp = TempDir::new("t2-e2-07");
    let mut store = purloom_audio_io::AssetStore::new(temp.path().to_path_buf(), 1 << 20);
    let reg = ModuleRegistry::builtin();
    let mut wav = Vec::new();
    let res = export_project(
        &p_ver,
        &mut store,
        &reg,
        48_000,
        &ExportSettings {
            rate: ExportRate::Hz(48_000),
            format: OutputFormat::Pcm16,
            dither: None,
            range: ExportRange::Arrangement,
            tail: purloom_engine::Tail::Auto,
        },
        &mut wav,
    );
    assert!(res.is_err() || !wav.is_empty());

    let _ = (
        AssetId(0),
        DeviceId(0),
        MAX_NOTE_KEY,
        MAX_NOTE_VELOCITY,
        MAX_TIME,
    );
    let _ = Path::new("project.purloom");
}
