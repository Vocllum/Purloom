use crate::lifecycle_support;

use std::fs;
use std::path::{Path, PathBuf};

use lifecycle_support::{import_job, names, pcm16, save_job, wav, Harness, Temp};
use purloom_app::lifecycle::{create_project, import_batch, project_file, MEDIA_DIR};
use purloom_app::lifecycle::{Done, Generation, ImportOutcome, Job};
use purloom_audio_io::ImportedWav;
use purloom_audio_io::OutputFormat::{Pcm16, Pcm24};
use purloom_core::InvariantViolation as Invariant;
use purloom_core::{open_project, AssetStatus, Error, History, Project, Tick};

struct Session {
    temp: Temp,
    folder: PathBuf,
    project: Project,
    history: History,
    harness: Harness,
}

#[derive(Default)]
struct Dropped {
    errors: Vec<String>,
    imported: Vec<String>,
    refused: Option<String>,
    committed: bool,
}

impl Session {
    fn new(name: &str) -> Self {
        let temp = Temp::new(name);
        let folder = temp.join("project");
        let project = create_project(&folder).unwrap();
        Self {
            temp,
            folder,
            project,
            history: History::new(),
            harness: Harness::new(),
        }
    }

    fn source(&self, folder: &str, name: &str, bytes: &[u8]) -> PathBuf {
        let directory = self.temp.join("sources").join(folder);
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join(name), bytes).unwrap();
        directory.join(name)
    }

    fn run(&self, job: Job) -> Done {
        self.harness.submit(job);
        self.harness.one()
    }

    fn import(&self, files: &[PathBuf]) -> Vec<ImportOutcome> {
        let done = self.run(import_job(&self.folder, files, &self.project));
        let Done::Imported {
            generation,
            folder,
            outcomes,
            ..
        } = done
        else {
            panic!("no import")
        };
        assert_eq!((generation, &folder), (Generation(7), &self.folder));
        let sources: Vec<&PathBuf> = outcomes.iter().map(|outcome| &outcome.source).collect();
        assert_eq!(sources, files.iter().collect::<Vec<_>>());
        outcomes
    }

    fn commit(&mut self, outcomes: Vec<ImportOutcome>, start: i64) -> Dropped {
        let mut dropped = Dropped::default();
        let mut wavs = Vec::new();
        for outcome in outcomes {
            match outcome.result {
                Ok(file) => wavs.push(file),
                Err(text) => dropped.errors.push(text),
            }
        }
        for file in &wavs {
            let hint = file.existing.map_or(0, |id| id.0);
            dropped.imported.push(format!("{} {hint}", file.rel_path));
        }
        match import_batch(&self.project, &wavs, Tick(start)) {
            Ok(batch) => {
                if let Some(command) = batch.command {
                    self.history.do_(&mut self.project, command).unwrap();
                    dropped.committed = true;
                }
            }
            Err(error) => dropped.refused = Some(error.to_string()),
        }
        dropped
    }

    fn drop_files(&mut self, files: &[PathBuf]) -> Dropped {
        let outcomes = self.import(files);
        self.commit(outcomes, 0)
    }

    fn shape(&self) -> String {
        let mut tracks = Vec::new();
        for track in self.project.tracks() {
            tracks.push(track.name.as_str());
        }
        let (assets, clips) = (self.project.assets().len(), self.project.clips().len());
        format!(
            "{assets} assets; tracks {}; {clips} clips",
            tracks.join(",")
        )
    }

    fn reopened(&self) -> (Project, Vec<AssetStatus>) {
        let saved = self.run(save_job(2, 0, &self.project, &self.folder));
        assert!(matches!(saved, Done::Saved { result: Ok(()), .. }));
        let opened = open_project(&project_file(&self.folder)).unwrap();
        (
            opened.project,
            opened.asset_statuses.into_values().collect(),
        )
    }
}

#[test]
fn three_eight_second_files_become_three_assets_tracks_and_clips_in_one_undo_step() {
    let mut session = Session::new("three");
    let before = session.project.snapshot();
    #[rustfmt::skip]
    let specs = [("a", 44_100, 1, Pcm16), ("b", 48_000, 2, Pcm24), ("c", 96_000, 2, Pcm16)];
    let mut files = Vec::new();
    for (seed, (name, rate, channels, format)) in (1..).zip(specs) {
        let bytes = wav(8 * rate as usize, channels, rate, format, seed);
        files.push(session.source("in", &format!("{name}.wav"), &bytes));
    }
    let outcomes = session.import(&files);
    let dropped = session.commit(outcomes, 1_920);
    assert!(dropped.errors.is_empty() && dropped.committed);
    let mut natives = Vec::new();
    for asset in session.project.assets().values() {
        let (rate, channels) = (asset.sample_rate, asset.channels);
        natives.push(format!(
            "{} {rate}x{channels}:{}",
            asset.rel_path, asset.frames
        ));
    }
    let expected = [
        "media/a.wav 44100x1:352800",
        "media/b.wav 48000x2:384000",
        "media/c.wav 96000x2:768000",
    ];
    assert_eq!(natives, expected);
    assert_eq!(session.shape(), "3 assets; tracks a,b,c; 3 clips");
    for clip in session.project.clips().values() {
        let end = session.project.clip_end(clip.id).unwrap().0;
        assert_eq!((clip.start.0, clip.source_offset), (1_920, 0));
        assert!((end - (1_920 + 15_360)).abs() <= 1, "{end}");
    }

    assert_eq!(session.history.undo_len(), 1);
    let after = session.project.snapshot();
    assert!(session.history.undo(&mut session.project).unwrap());
    let (now, then) = (&session.project, &before);
    let content = |p: &Project| (p.assets().clone(), p.tracks().to_vec(), p.clips().clone());
    assert_eq!(content(now), content(then));
    assert_eq!(now.next_id(), 10);
    assert_eq!(
        names(&session.folder.join("media")),
        ["a.wav", "b.wav", "c.wav"]
    );
    assert!(session.history.redo(&mut session.project).unwrap());
    assert_eq!(session.project, after);
    let (reopened, statuses) = session.reopened();
    assert_eq!(reopened, session.project);
    assert_eq!(statuses, vec![AssetStatus::Ok; 3]);
}

#[test]
fn equal_content_is_reused_and_different_content_gets_a_numbered_name() {
    let bytes = pcm16(4_800, 48_000, 1);
    let mut alike = Session::new("alike");
    let (x, y) = (
        alike.source("x", "kick.wav", &bytes),
        alike.source("y", "kick.wav", &bytes),
    );
    let dropped = alike.drop_files(&[x.clone(), y.clone()]);
    assert_eq!(dropped.imported, ["media/kick.wav 0", "media/kick.wav 1"]);
    assert_eq!(alike.shape(), "1 assets; tracks kick,kick; 2 clips");

    let mut twice = Session::new("twice");
    twice.drop_files(&[x.clone()]);
    let again = twice.drop_files(&[x.clone(), y, x]);
    assert!(again.errors.is_empty() && again.refused.is_none() && again.committed);
    assert_eq!(again.imported, ["media/kick.wav 1"; 3]);
    assert_eq!(
        twice.shape(),
        "1 assets; tracks kick,kick,kick,kick; 4 clips"
    );
    assert_eq!(names(&twice.folder.join("media")), ["kick.wav"]);
    let other = twice.source("z", "kick.wav", &pcm16(4_800, 48_000, 2));
    assert_eq!(twice.drop_files(&[other]).imported, ["media/kick-2.wav 0"]);

    let mut case = Session::new("case");
    let files = [
        case.source("x", "Kick.wav", &bytes),
        case.source("y", "kick.wav", &bytes),
    ];
    assert_eq!(
        case.drop_files(&files).imported,
        ["media/Kick.wav 0", "media/Kick.wav 1"]
    );
    let other = case.source("z", "KICK.wav", &pcm16(4_800, 48_000, 9));
    assert_eq!(case.drop_files(&[other]).imported, ["media/KICK-2.wav 0"]);
}

#[test]
fn bad_files_and_directories_give_error_texts_that_name_them_and_the_rest_imports() {
    let mut session = Session::new("bad");
    let mut cut = pcm16(4_800, 48_000, 3);
    cut.truncate(cut.len() - 100);
    let folder = session.temp.join("sources/in/folder.wav");
    fs::create_dir_all(&folder).unwrap();
    let files = [
        session.source("in", "good-a.wav", &pcm16(480, 48_000, 1)),
        session.source("in", "notes.wav", b"this is not a wav file, only text"),
        session.source("in", "empty.wav", b""),
        session.source("in", "cut.wav", &cut),
        session.temp.join("sources/in/ghost.wav"),
        folder,
        session.source("in", "good-b.wav", &pcm16(480, 48_000, 2)),
    ];
    let dropped = session.drop_files(&files);
    let texts = &dropped.errors;
    assert_eq!(texts.len(), 5, "{texts:?}");
    assert_eq!(texts[0], "notes.wav: not a WAV file (no RIFF signature)");
    let empty = "empty.wav: not a WAV file: the header ends early (the file is empty or cut off)";
    assert_eq!(texts[1], empty);
    assert_eq!(
        texts[2],
        "cut.wav: the audio data ends early; the file is cut off"
    );
    assert!(
        texts[3].starts_with("ghost.wav: cannot be imported ("),
        "{}",
        texts[3]
    );
    assert_eq!(texts[4], "folder.wav: not a file");
    assert!(dropped.committed);
    assert_eq!(session.shape(), "2 assets; tracks good-a,good-b; 2 clips");
    assert_eq!(
        names(&session.folder.join("media")),
        ["good-a.wav", "good-b.wav"]
    );

    let before = session.project.snapshot();
    let bad_only = session.drop_files(&files[1..6]);
    assert!(!bad_only.committed && bad_only.refused.is_none() && bad_only.errors.len() == 5);
    assert_eq!((&session.project, session.history.undo_len()), (&before, 1));
}

#[test]
fn a_riff_file_of_another_kind_is_named_and_a_wav_without_frames_ends_as_a_notice() {
    let session = Session::new("odd");
    let mut webp = b"RIFF".to_vec();
    webp.extend(4_u32.to_le_bytes());
    webp.extend(b"WEBP");
    let files = [
        session.source("in", "photo.wav", &webp),
        session.source("in", "silence.wav", &pcm16(0, 48_000, 1)),
    ];
    let outcomes = session.import(&files);
    let errors: Vec<Option<&str>> = outcomes
        .iter()
        .map(|outcome| outcome.result.as_ref().err().map(String::as_str))
        .collect();
    let photo = "photo.wav: not a WAV file (a RIFF file of another kind)";
    assert_eq!(errors, [Some(photo), None]);
    let wavs: Vec<ImportedWav> = outcomes
        .into_iter()
        .filter_map(|outcome| outcome.result.ok())
        .collect();
    let batch = import_batch(&session.project, &wavs, Tick(0)).unwrap();
    assert!(batch.command.is_none());
    assert_eq!(batch.notices, ["silence.wav: contains no audio"]);
}

#[cfg(unix)]
#[test]
fn special_sources_are_refused_by_name_and_links_to_files_are_followed() {
    let mut session = Session::new("special");
    let real = session.source("in", "real.wav", &pcm16(480, 48_000, 1));
    let folder = session.temp.join("sources/in/folder");
    fs::create_dir_all(&folder).unwrap();
    let (alias, dir, pipe) = (
        real.with_file_name("alias.wav"),
        real.with_file_name("dir.wav"),
        real.with_file_name("pipe.wav"),
    );
    std::os::unix::fs::symlink(&real, &alias).unwrap();
    std::os::unix::fs::symlink(&folder, &dir).unwrap();
    let made = std::process::Command::new("mkfifo").arg(&pipe).status();
    assert!(made.unwrap().success());
    let dropped = session.drop_files(&[pipe, dir, alias]);
    assert_eq!(
        dropped.errors,
        ["pipe.wav: not a file", "dir.wav: not a file"]
    );
    assert_eq!(dropped.imported, ["media/alias.wav 0"]);
}

#[test]
fn zero_files_change_nothing_and_a_hundred_files_are_one_undo_step() {
    let mut session = Session::new("many");
    let before = session.project.snapshot();
    let dropped = session.drop_files(&[]);
    assert!(dropped.errors.is_empty() && dropped.imported.is_empty() && !dropped.committed);
    assert!(session.project == before && names(&session.folder.join("media")).is_empty());

    let mut files = Vec::new();
    for index in 0..100 {
        files.push(session.source("in", &format!("f{index}.wav"), &pcm16(64, 8_000, index)));
    }
    let dropped = session.drop_files(&files);
    assert!(dropped.errors.is_empty() && dropped.committed);
    let shape = session.shape();
    assert!(
        shape.starts_with("100 assets; tracks f0,f1,f2,") && shape.ends_with(",f99; 100 clips")
    );
    assert_eq!(session.history.undo_len(), 1);
    assert!(session.history.undo(&mut session.project).unwrap());
    assert_eq!(session.shape(), "0 assets; tracks ; 0 clips");
}

#[test]
fn a_project_folder_that_is_gone_or_empty_is_never_rebuilt_by_an_import() {
    let session = Session::new("gone");
    let file = session.source("in", "kick.wav", &pcm16(480, 48_000, 1));
    fs::remove_dir_all(&session.folder).unwrap();
    let plain = session.temp.join("plain");
    fs::write(&plain, b"not a folder").unwrap();
    for folder in [session.folder.as_path(), Path::new(""), plain.as_path()] {
        let job = import_job(folder, &[file.clone()], &session.project);
        let Done::Imported { outcomes, .. } = session.run(job) else {
            panic!("no import")
        };
        let texts: Vec<Option<&str>> = outcomes
            .iter()
            .map(|outcome| outcome.result.as_ref().err().map(String::as_str))
            .collect();
        assert_eq!(texts, [Some("kick.wav: the project folder is missing")]);
    }
    let leaked = Path::new(MEDIA_DIR).join("kick.wav");
    let wrote = leaked.exists();
    if wrote {
        fs::remove_file(&leaked).unwrap();
        let _ = fs::remove_dir(MEDIA_DIR);
    }
    assert!(!wrote, "a file was imported into the current folder");
    assert!(!session.folder.exists());
}

#[test]
fn the_sixty_fifth_distinct_rate_fails_the_whole_drop_and_changes_nothing() {
    let mut session = Session::new("rates");
    for index in 0..64_u32 {
        let (path, hash) = (format!("media/r{index}.wav"), format!("{:064x}", index + 1));
        session
            .project
            .add_asset(path, hash, 1, 8_000 + 1_000 * index, 10)
            .unwrap();
    }
    let before = session.project.snapshot();
    let files = [
        session.source("in", "known.wav", &pcm16(480, 48_000, 1)),
        session.source("in", "new.wav", &pcm16(480, 100_000, 2)),
    ];
    let dropped = session.drop_files(&files);
    let refusal = Error::InvariantViolation(Invariant::AssetRateCount).to_string();
    assert!(dropped.errors.is_empty() && !dropped.committed);
    assert_eq!(dropped.refused, Some(refusal));
    assert_eq!((&session.project, session.history.undo_len()), (&before, 0));
    assert_eq!(
        names(&session.folder.join("media")),
        ["known.wav", "new.wav"]
    );
    assert!(session.drop_files(&files[..1]).committed);
}

#[cfg(unix)]
#[test]
fn hostile_names_survive_the_whole_path_and_give_clean_track_names() {
    let long = format!("{}.wav", "n".repeat(251));
    #[rustfmt::skip]
    let cases = [
        ("a\\b.wav", "a_b.wav"), ("a<b>c|d?e*f\"g.wav", "a_b_c_d_e_f_g.wav"),
        ("\u{1}tab\tname.wav", "_tab_name.wav"), ("CON.wav", "_CON.wav"),
        ("com1.take.wav", "_com1.take.wav"), ("Lpt9 .wav", "_Lpt9 .wav"),
        ("LPT\u{b2}.wav", "_LPT\u{b2}.wav"), ("COM\u{b9} .wav", "_COM\u{b9} .wav"),
        ("console.wav", "console.wav"), ("song.wav. .", "song.wav"), ("...", "audio.wav"),
        ("bidi\u{202E}gpj.wav", "bidi\u{202E}gpj.wav"), (" .wav", " .wav"),
        ("line\u{2028}break.wav", "line\u{2028}break.wav"), ("lpt\u{b3}", "_lpt\u{b3}"),
        ("COM\u{b2}.take.wav", "_COM\u{b2}.take.wav"), (long.as_str(), long.as_str()),
    ];
    let mut session = Session::new("hostile");
    let mut files = Vec::new();
    for (seed, (name, _)) in (1..).zip(cases) {
        files.push(session.source("in", name, &pcm16(64, 8_000, seed)));
    }
    let dropped = session.drop_files(&files);
    assert!(
        dropped.errors.is_empty() && dropped.refused.is_none(),
        "{:?}",
        dropped.errors
    );
    let expected: Vec<String> = cases
        .iter()
        .map(|(_, rel)| format!("media/{rel} 0"))
        .collect();
    assert_eq!(dropped.imported, expected);
    let names: Vec<&str> = session
        .project
        .tracks()
        .iter()
        .map(|t| t.name.as_str())
        .collect();
    let picked = [
        names[0], names[10], names[11], names[12], names[13], names[14],
    ];
    let wanted = [
        "a_b",
        "audio",
        "bidi\u{FFFD}gpj",
        "Audio 1",
        "line\u{FFFD}break",
        "_lpt\u{b3}",
    ];
    assert_eq!((picked, names[16]), (wanted, "n".repeat(64).as_str()));
    assert!(names
        .iter()
        .all(|n| !n.chars().any(|c| c.is_control() || c == '\u{202E}')));
    let (reopened, statuses) = session.reopened();
    assert_eq!(reopened, session.project);
    assert!(statuses.iter().all(|status| *status == AssetStatus::Ok));
}
