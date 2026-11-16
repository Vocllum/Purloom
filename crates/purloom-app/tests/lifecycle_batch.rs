use purloom_app::lifecycle::import_batch;
use purloom_audio_io::{ImportedWav, PyramidBuilder};
use purloom_core::InvariantViolation as Invariant;
use purloom_core::{AssetId, Command, Error, History, Project, Tick};

fn wav(path: &str, hash: u64, rate: u32, frames: i64, hint: Option<u64>) -> ImportedWav {
    ImportedWav {
        rel_path: path.to_owned(),
        content_hash: format!("{hash:064x}"),
        channels: 2,
        sample_rate: rate,
        frames,
        pyramid: PyramidBuilder::new(2).finish(),
        existing: hint.map(AssetId),
    }
}

fn kick(path: &str, hint: Option<u64>) -> ImportedWav {
    wav(path, 0xa, 48_000, 100, hint)
}

fn describe(project: &Project) -> String {
    let mut words = Vec::new();
    for asset in project.assets().values() {
        words.push(format!("asset {} {}", asset.id.0, asset.rel_path));
    }
    for track in project.tracks() {
        words.push(format!("track {} {}", track.id.0, track.name));
    }
    for clip in project.clips().values() {
        let (id, track, asset) = (clip.id.0, clip.track.0, clip.asset.0);
        let (start, frames) = (clip.start.0, clip.source_frames);
        words.push(format!("clip {id} {track} {asset} {start} {frames}"));
    }
    words.join("; ")
}

struct Live {
    project: Project,
    history: History,
}

impl Live {
    fn new(tracks: &[&str]) -> Self {
        let mut live = Self {
            project: Project::new(),
            history: History::new(),
        };
        for name in tracks {
            let command = Command::AddTrack {
                name: (*name).to_owned(),
            };
            live.history.do_(&mut live.project, command).unwrap();
        }
        live
    }

    fn commit(&mut self, files: &[ImportedWav], start: i64) {
        let batch = import_batch(&self.project, files, Tick(start)).unwrap();
        self.history
            .do_(&mut self.project, batch.command.unwrap())
            .unwrap();
    }

    fn applied(&self, files: &[ImportedWav], start: i64) -> String {
        let mut copy = Self {
            project: self.project.snapshot(),
            history: History::new(),
        };
        copy.commit(files, start);
        describe(&copy.project)
    }
}

#[test]
fn one_file_is_an_asset_a_track_and_a_clip_in_one_undo_step() {
    let mut live = Live::new(&[]);
    let empty = import_batch(&live.project, &[], Tick(0)).unwrap();
    assert_eq!((empty.command, empty.notices), (None, Vec::new()));
    live.commit(&[kick("media/kick.wav", None)], 480);
    let expected = "asset 1 media/kick.wav; track 2 kick; clip 3 2 1 480 100";
    assert_eq!(describe(&live.project), expected);
    assert_eq!((live.history.undo_len(), live.project.next_id()), (1, 4));
    assert!(live.history.undo(&mut live.project).unwrap());
    assert_eq!(
        (describe(&live.project), live.project.next_id()),
        (String::new(), 4)
    );
    assert!(live.history.redo(&mut live.project).unwrap());
    assert_eq!(describe(&live.project), expected);
}

#[test]
fn a_live_asset_is_reused_by_path_and_hash_never_by_the_hint() {
    let mut live = Live::new(&[]);
    live.commit(&[kick("media/kick.wav", None)], 0);
    let heads = "asset 1 media/kick.wav; track 2 kick; track 4 ";
    for (path, hint, name) in [
        ("kick", None, "kick"),
        ("kick", Some(1), "kick"),
        ("kick", Some(777), "kick"),
        ("KICK", None, "KICK"),
    ] {
        let text = live.applied(&[kick(&format!("media/{path}.wav"), hint)], 0);
        assert!(text.starts_with(heads), "{text}");
        assert!(
            text.ends_with(&format!("{name}; clip 3 2 1 0 100; clip 5 4 1 0 100")),
            "{text}"
        );
    }
    let other = wav("media/other.wav", 0xb, 48_000, 50, Some(1));
    let text = live.applied(&[other], 0);
    assert!(
        text.starts_with("asset 1 media/kick.wav; asset 4 media/other.wav"),
        "{text}"
    );
    let copies = [
        kick("media/copy.wav", Some(1)),
        kick("media/again.wav", None),
    ];
    let text = live.applied(&copies, 0);
    let assets = "asset 1 media/kick.wav; asset 4 media/copy.wav; asset 7 media/again.wav; ";
    assert!(text.starts_with(assets), "{text}");
}

#[test]
fn a_hint_made_stale_by_an_undo_and_files_that_share_a_path_are_handled() {
    let mut live = Live::new(&[]);
    live.commit(&[kick("media/kick.wav", Some(9))], 0);
    assert!(live.history.undo(&mut live.project).unwrap());
    let stale = live.applied(&[kick("media/kick.wav", Some(1))], 0);
    assert_eq!(
        stale,
        "asset 4 media/kick.wav; track 5 kick; clip 6 5 4 0 100"
    );
    let alike = [
        kick("media/kick.wav", None),
        kick("media/kick.wav", Some(77)),
        kick("media/KICK.wav", None),
    ];
    let expected = "asset 4 media/kick.wav; track 5 kick; track 7 kick; track 9 KICK; \
                    clip 6 5 4 0 100; clip 8 7 4 0 100; clip 10 9 4 0 100";
    assert_eq!(live.applied(&alike, 0), expected);
}

#[test]
fn a_refusal_of_core_fails_the_whole_batch_with_its_text_and_changes_nothing() {
    let mut live = Live::new(&[]);
    live.commit(&[kick("media/kick.wav", None)], 0);
    for index in 0..64_u32 {
        let (path, hash) = (
            format!("media/r{index}.wav"),
            format!("{:064x}", 100 + index),
        );
        live.project
            .add_asset(path, hash, 1, 8_000 + 1_000 * index, 10)
            .unwrap();
    }
    let before = live.project.snapshot();
    let fresh = wav("media/fresh.wav", 0xc, 48_000, 10, None);
    #[rustfmt::skip]
    let cases = [
        ("media/kick.wav", 0xb, 48_000, 0, Invariant::AssetPathDuplicate),
        ("media/new-rate.wav", 0xd, 100_000, 0, Invariant::AssetRateCount),
        ("media/late.wav", 0xe, 48_000, -1, Invariant::ClipStart),
        ("media/late.wav", 0xe, 48_000, i64::MAX, Invariant::ClipStart),
    ];
    for (path, hash, rate, start, invariant) in cases {
        let files = [fresh.clone(), wav(path, hash, rate, 10, None)];
        let error = import_batch(&live.project, &files, Tick(start)).unwrap_err();
        assert_eq!(error.0, Error::InvariantViolation(invariant).to_string());
    }
    assert_eq!(live.project, before);
    assert!(import_batch(&live.project, &[fresh], Tick(0))
        .unwrap()
        .command
        .is_some());
}

#[test]
fn files_without_frames_are_skipped_with_a_notice() {
    let live = Live::new(&[]);
    let files = [
        wav("media/silence.wav", 1, 48_000, 0, None),
        kick("media/kick.wav", None),
        wav("media/broken.wav", 3, 48_000, -5, None),
    ];
    let batch = import_batch(&live.project, &files, Tick(0)).unwrap();
    let notices = [
        "silence.wav: contains no audio",
        "broken.wav: contains no audio",
    ];
    assert_eq!(batch.notices, notices);
    let expected = "asset 1 media/kick.wav; track 2 kick; clip 3 2 1 0 100";
    assert_eq!(live.applied(&files, 0), expected);
    let only_empty = import_batch(&live.project, &files[..1], Tick(0)).unwrap();
    assert_eq!((only_empty.command, only_empty.notices.len()), (None, 1));
}

fn names_after(live_tracks: &[&str], paths: &[&str]) -> Vec<String> {
    let mut live = Live::new(live_tracks);
    let mut files = Vec::new();
    for (hash, path) in (1..).zip(paths) {
        files.push(wav(path, hash, 48_000, 10, None));
    }
    live.commit(&files, 0);
    live.project
        .tracks()
        .iter()
        .map(|track| track.name.clone())
        .collect()
}

#[test]
fn track_names_are_the_clean_stem_cut_to_64_and_blank_names_become_audio_n() {
    let long = format!("media/{}.wav", "n".repeat(100));
    let paths = [
        "media/a\u{202E}b\u{2066}c.wav",
        &long,
        "media/two.dots.wav",
        "media/ .wav",
    ];
    let cleaned = [
        "a\u{FFFD}b\u{FFFD}c",
        &"n".repeat(64),
        "two.dots",
        "Audio 1",
    ];
    assert_eq!(names_after(&[], &paths), cleaned);
    let paths = ["media/Audio 4.wav", "media/ .wav", "media/  .wav"];
    let expected = ["Audio 1", "Audio 3", "Audio 4", "Audio 2", "Audio 5"];
    assert_eq!(names_after(&["Audio 1", "Audio 3"], &paths), expected);
}
