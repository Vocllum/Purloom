mod common;

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use common::{sine, Encoding, TestDirectory, WavBuilder};
use purloom_audio_io::{
    import_counts, import_wav, import_wav_into, Error, ImportedWav, WavReader, LEAF_FRAMES,
};
use purloom_core::{hash_file, AssetId, Project, Tick};

fn write(path: &Path, bytes: &[u8]) {
    fs::write(path, bytes).unwrap();
}

fn media_files(project_dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = match fs::read_dir(project_dir.join("media")) {
        Ok(entries) => entries
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect(),
        Err(_) => Vec::new(),
    };
    names.sort();
    names
}

#[test]
fn import_copies_hashes_and_measures_at_the_native_rate() {
    let sources = TestDirectory::new();
    let project_dir = TestDirectory::new();
    let source = sources.path().join("tone.wav");
    let bytes =
        WavBuilder::new(2, 44_100, Encoding::Int16).build(&sine(44_100, 2, 44_100, 440.0, 0.5));
    write(&source, &bytes);

    let imported = import_wav(project_dir.path(), &source).unwrap();

    assert_eq!(imported.rel_path, "media/tone.wav");
    assert_eq!(
        fs::read(project_dir.path().join("media/tone.wav")).unwrap(),
        bytes
    );
    assert_eq!(imported.content_hash, hash_file(&source).unwrap());
    assert_eq!(imported.channels, 2);
    assert_eq!(imported.sample_rate, 44_100);
    assert_eq!(imported.frames, 44_100);
    assert_eq!(imported.pyramid.frames(), 44_100);
    assert_eq!(imported.pyramid.channels(), 2);

    let mut project = Project::new();
    project.apply(imported.add_asset()).unwrap();
    let asset = project.assets().values().next().unwrap();
    assert_eq!(
        (
            asset.rel_path.as_str(),
            asset.content_hash.as_str(),
            asset.channels,
            asset.sample_rate,
            asset.frames
        ),
        (
            "media/tone.wav",
            imported.content_hash.as_str(),
            2,
            44_100,
            44_100
        )
    );
    assert_eq!(media_files(project_dir.path()), ["tone.wav"]);
}

#[test]
fn pyramid_leaves_are_the_true_min_max_of_native_pcm() {
    let sources = TestDirectory::new();
    let project_dir = TestDirectory::new();
    let source = sources.path().join("pcm.wav");
    let bytes =
        WavBuilder::new(1, 48_000, Encoding::Int24).build(&sine(1_000, 1, 48_000, 997.0, 0.9));
    write(&source, &bytes);

    let imported = import_wav(project_dir.path(), &source).unwrap();

    let mut reader = WavReader::new(bytes.as_slice()).unwrap();
    let mut pcm = vec![0.0; 1_000];
    assert_eq!(reader.read_frames(&mut pcm).unwrap(), 1_000);
    let leaves = imported.pyramid.level(0);
    assert_eq!(leaves.len(), 1_000usize.div_ceil(LEAF_FRAMES));
    for (index, leaf) in leaves.iter().enumerate() {
        let bucket = &pcm[index * LEAF_FRAMES..((index + 1) * LEAF_FRAMES).min(1_000)];
        assert_eq!(
            leaf.min,
            bucket.iter().copied().fold(f32::INFINITY, f32::min)
        );
        assert_eq!(
            leaf.max,
            bucket.iter().copied().fold(f32::NEG_INFINITY, f32::max)
        );
    }
}

#[test]
fn reimporting_identical_content_reuses_the_existing_media_file() {
    let sources = TestDirectory::new();
    let project_dir = TestDirectory::new();
    let source = sources.path().join("kick.wav");
    write(
        &source,
        &WavBuilder::new(1, 48_000, Encoding::Int16).build(&[0.5, -0.5]),
    );

    let first = import_wav(project_dir.path(), &source).unwrap();
    let second = import_wav(project_dir.path(), &source).unwrap();

    assert_eq!(first.rel_path, "media/kick.wav");
    assert_eq!(second.rel_path, "media/kick.wav");
    assert_eq!(media_files(project_dir.path()), ["kick.wav"]);
}

#[test]
fn different_content_with_the_same_name_gets_a_numbered_name() {
    let sources = TestDirectory::new();
    let project_dir = TestDirectory::new();
    let builder = WavBuilder::new(1, 48_000, Encoding::Int16);
    for (folder, sample) in [("a", 0.1), ("b", 0.2), ("c", 0.3)] {
        fs::create_dir(sources.path().join(folder)).unwrap();
        write(
            &sources.path().join(folder).join("kick.wav"),
            &builder.build(&[sample]),
        );
    }

    let names: Vec<String> = ["a", "b", "c"]
        .iter()
        .map(|folder| {
            import_wav(
                project_dir.path(),
                &sources.path().join(folder).join("kick.wav"),
            )
            .unwrap()
            .rel_path
        })
        .collect();

    assert_eq!(
        names,
        ["media/kick.wav", "media/kick-2.wav", "media/kick-3.wav"]
    );
    assert_eq!(
        media_files(project_dir.path()),
        ["kick-2.wav", "kick-3.wav", "kick.wav"]
    );
    assert_eq!(
        hash_file(&project_dir.path().join("media/kick-3.wav")).unwrap(),
        hash_file(&sources.path().join("c/kick.wav")).unwrap()
    );
}

#[test]
fn rejected_or_truncated_files_leave_no_media_behind() {
    let sources = TestDirectory::new();
    let project_dir = TestDirectory::new();
    let unsupported = sources.path().join("eight.wav");
    let builder = WavBuilder::new(1, 8_000, Encoding::Int16);
    let mut fmt = builder.fmt_chunk();
    fmt[12..14].copy_from_slice(&1u16.to_le_bytes());
    fmt[14..16].copy_from_slice(&8u16.to_le_bytes());
    write(&unsupported, &builder.build_raw(fmt, vec![0x80; 4]));
    let truncated = sources.path().join("short.wav");
    let mut short = WavBuilder::new(1, 44_100, Encoding::Int16);
    short.data_size_override = Some(1_000_000);
    write(&truncated, &short.build(&[0.5; 100]));

    assert!(matches!(
        import_wav(project_dir.path(), &unsupported),
        Err(Error::UnsupportedFormat { .. })
    ));
    assert!(matches!(
        import_wav(project_dir.path(), &truncated),
        Err(Error::Truncated)
    ));
    assert!(media_files(project_dir.path()).is_empty());
}

#[cfg(unix)]
#[test]
fn file_names_that_would_break_portable_paths_are_rewritten() {
    let sources = TestDirectory::new();
    let project_dir = TestDirectory::new();
    let source = sources.path().join("a\\b.wav");
    write(
        &source,
        &WavBuilder::new(1, 48_000, Encoding::Int16).build(&[0.0]),
    );

    let imported = import_wav(project_dir.path(), &source).unwrap();

    assert_eq!(imported.rel_path, "media/a_b.wav");
    Project::new().apply(imported.add_asset()).unwrap();
}

#[test]
fn staging_never_deletes_a_file_it_did_not_create() {
    let sources = TestDirectory::new();
    let project_dir = TestDirectory::new();
    let media = project_dir.path().join("media");
    fs::create_dir(&media).unwrap();
    let foreign: Vec<_> = (0..64)
        .map(|serial| media.join(format!(".import-{}-{serial}.partial", std::process::id())))
        .collect();
    for path in &foreign {
        fs::write(path, b"not ours").unwrap();
    }
    let source = sources.path().join("snare.wav");
    write(
        &source,
        &WavBuilder::new(1, 48_000, Encoding::Int16).build(&[0.25]),
    );

    let imported = import_wav(project_dir.path(), &source).unwrap();

    assert_eq!(imported.rel_path, "media/snare.wav");
    for path in &foreign {
        assert_eq!(fs::read(path).unwrap(), b"not ours", "{}", path.display());
    }
}

#[cfg(unix)]
#[test]
fn file_names_are_made_portable_to_windows() {
    let sources = TestDirectory::new();
    let project_dir = TestDirectory::new();
    let cases = [
        ("a<b>c|d?e*f\"g.wav", "a_b_c_d_e_f_g.wav"),
        ("\u{1}tab\tname.wav", "_tab_name.wav"),
        ("CON.wav", "_CON.wav"),
        ("com1.take.wav", "_com1.take.wav"),
        ("Lpt9 .wav", "_Lpt9 .wav"),
        ("LPT\u{b2}.wav", "_LPT\u{b2}.wav"),
        ("lpt\u{b3}", "_lpt\u{b3}"),
        ("COM\u{b9} .wav", "_COM\u{b9} .wav"),
        ("COM\u{b2}.take.wav", "_COM\u{b2}.take.wav"),
        ("console.wav", "console.wav"),
        ("song.wav. .", "song.wav"),
        ("...", "audio.wav"),
    ];
    for (index, (name, expected)) in cases.iter().enumerate() {
        let source = sources.path().join(name);
        let sample = index as f64 / 16.0;
        write(
            &source,
            &WavBuilder::new(1, 48_000, Encoding::Int16).build(&[sample]),
        );
        let imported = import_wav(project_dir.path(), &source).unwrap();
        assert_eq!(imported.rel_path, format!("media/{expected}"), "{name:?}");
        Project::new().apply(imported.add_asset()).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn numbered_names_stay_within_the_255_byte_component_limit() {
    let sources = TestDirectory::new();
    let project_dir = TestDirectory::new();
    let name = format!("{}é.wav", "a".repeat(249));
    assert_eq!(name.len(), 255);
    let builder = WavBuilder::new(1, 48_000, Encoding::Int16);
    let mut names = Vec::new();
    for (folder, sample) in [("x", 0.1), ("y", 0.2)] {
        fs::create_dir(sources.path().join(folder)).unwrap();
        let source = sources.path().join(folder).join(&name);
        write(&source, &builder.build(&[sample]));
        names.push(import_wav(project_dir.path(), &source).unwrap().rel_path);
    }
    assert_eq!(names[0], format!("media/{name}"));
    let second = names[1].strip_prefix("media/").unwrap();
    assert!(second.len() <= 255, "{} bytes", second.len());
    assert!(second.ends_with("-2.wav"), "{second}");
    assert!(second.starts_with(&"a".repeat(249)));
}

#[test]
fn pyramid_leaves_of_a_44100_hz_file_are_the_min_max_of_its_native_pcm() {
    let sources = TestDirectory::new();
    let project_dir = TestDirectory::new();
    let source = sources.path().join("cd.wav");
    let bytes =
        WavBuilder::new(2, 44_100, Encoding::Int16).build(&sine(10_000, 2, 44_100, 523.0, 0.8));
    write(&source, &bytes);

    let imported = import_wav(project_dir.path(), &source).unwrap();

    let mut reader = WavReader::new(bytes.as_slice()).unwrap();
    let mut pcm = vec![0.0; 10_000 * 2];
    assert_eq!(reader.read_frames(&mut pcm).unwrap(), 10_000);
    let frames = pcm.len() / 2;
    assert_eq!(imported.frames, 10_000);
    assert_eq!(imported.sample_rate, 44_100);
    assert_eq!(imported.pyramid.frames(), frames as u64);
    let leaves = imported.pyramid.level(0);
    assert_eq!(leaves.len(), frames.div_ceil(LEAF_FRAMES) * 2);
    for (index, leaf) in leaves.iter().enumerate() {
        let (bucket, channel) = (index / 2, index % 2);
        let samples = pcm[bucket * LEAF_FRAMES * 2..((bucket + 1) * LEAF_FRAMES).min(frames) * 2]
            .iter()
            .skip(channel)
            .step_by(2)
            .copied();
        let (min, max) = samples.fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), s| {
            (lo.min(s), hi.max(s))
        });
        assert_eq!(
            (leaf.min, leaf.max),
            (min, max),
            "bucket {bucket} channel {channel}"
        );
    }
}

#[test]
fn a_file_with_the_maximum_128_channels_imports_at_its_native_rate() {
    let sources = TestDirectory::new();
    let project_dir = TestDirectory::new();
    let source = sources.path().join("wide.wav");
    let bytes =
        WavBuilder::new(128, 44_100, Encoding::Int16).build(&sine(4_410, 128, 44_100, 440.0, 0.5));
    write(&source, &bytes);

    let imported = import_wav(project_dir.path(), &source).unwrap();

    assert_eq!(imported.channels, 128);
    assert_eq!(imported.sample_rate, 44_100);
    assert_eq!(imported.frames, 4_410);
    assert_eq!(imported.pyramid.channels(), 128);
    assert_eq!(imported.pyramid.frames(), 4_410);
}

#[test]
fn import_keeps_the_native_rate_and_frame_count_for_every_supported_rate() {
    let sources = TestDirectory::new();
    let project_dir = TestDirectory::new();
    for (index, rate) in [
        8_000, 11_025, 22_050, 44_100, 48_000, 88_200, 96_000, 176_400, 192_000,
    ]
    .into_iter()
    .enumerate()
    {
        let frames = rate as usize / 4 + 3;
        let samples = sine(frames, 2, rate, 440.0, 0.5);
        let bytes = WavBuilder::new(2, rate, Encoding::Float32).build(&samples);
        let source = sources.path().join(format!("rate-{index}.wav"));
        write(&source, &bytes);

        let imported = import_wav(project_dir.path(), &source).unwrap();

        assert_eq!(
            (imported.sample_rate, imported.frames),
            (rate, frames as i64)
        );
        assert_eq!(imported.pyramid.frames(), frames as u64);
        let pcm: Vec<f32> = samples.iter().map(|&value| value as f32).collect();
        for (leaf_index, leaf) in imported.pyramid.level(0).iter().enumerate() {
            let (bucket, channel) = (leaf_index / 2, leaf_index % 2);
            let (min, max) = pcm
                [bucket * LEAF_FRAMES * 2..((bucket + 1) * LEAF_FRAMES).min(frames) * 2]
                .iter()
                .skip(channel)
                .step_by(2)
                .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), &s| {
                    (lo.min(s), hi.max(s))
                });
            assert_eq!(
                (leaf.min, leaf.max),
                (min, max),
                "{rate} Hz leaf {leaf_index}"
            );
        }

        let mut project = Project::new();
        project.apply(imported.add_asset()).unwrap();
        let asset = project.assets().values().next().unwrap();
        assert_eq!((asset.sample_rate, asset.frames), (rate, frames as i64));
        let asset_id = asset.id;
        let track = project.add_track("T").unwrap();
        let clip = project
            .add_clip(track, asset_id, Tick(0), 0, i64::from(rate) / 4)
            .unwrap();
        assert_eq!(project.clip_end(clip), Some(Tick(480)), "{rate} Hz");
    }
}

struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        mixed ^ (mixed >> 31)
    }

    fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }
}

#[cfg(unix)]
const NAME_PIECES: [&str; 32] = [
    "a",
    "B",
    "é",
    "音",
    "😀",
    "\u{301}",
    " ",
    ".",
    "..",
    "<",
    ">",
    ":",
    "\"",
    "|",
    "?",
    "*",
    "\\",
    "\u{1}",
    "\t",
    "\u{7f}",
    "\u{85}",
    "CON",
    "nul",
    "com1",
    "LPT\u{b2}",
    "Aux.",
    "-",
    "_",
    ".wav",
    "-2",
    " .",
    ". ",
];

#[cfg(unix)]
fn hostile_name(random: &mut SplitMix64) -> String {
    let mut name = String::new();
    if random.below(3) == 0 {
        let filler = ["a", "é", "音", "😀"][random.below(4)];
        let target = 244 + random.below(12);
        while name.len() + filler.len() <= target {
            name.push_str(filler);
        }
        for _ in 0..random.below(3) {
            name.push_str(NAME_PIECES[random.below(NAME_PIECES.len())]);
        }
        while name.len() > 255 {
            name.pop();
        }
    } else {
        for _ in 0..1 + random.below(6) {
            name.push_str(NAME_PIECES[random.below(NAME_PIECES.len())]);
        }
    }
    name
}

#[cfg(unix)]
#[test]
fn every_imported_name_satisfies_the_core_path_rules() {
    let sources = TestDirectory::new();
    let project_dir = TestDirectory::new();
    let builder = WavBuilder::new(1, 48_000, Encoding::Int16);
    let mut random = SplitMix64(0x5EED_1234);
    let mut imports = 0;
    for round in 0..400u32 {
        let name = hostile_name(&mut random);
        for copy in 0..3u32 {
            let folder = sources.path().join(format!("{round}-{copy}"));
            fs::create_dir(&folder).unwrap();
            let source = folder.join(&name);
            let sample = f64::from(round * 3 + copy) / 2_048.0;
            if fs::write(&source, builder.build(&[sample])).is_err() {
                break;
            }
            let imported = import_wav(project_dir.path(), &source).unwrap();
            let accepted = Project::new().apply(imported.add_asset());
            assert!(
                accepted.is_ok(),
                "{name:?} -> {:?}: {accepted:?}",
                imported.rel_path
            );
            let file_name = imported.rel_path.strip_prefix("media/").unwrap();
            assert!(file_name.len() <= 255, "{name:?} -> {file_name:?}");
            let stored = hash_file(&project_dir.path().join(&imported.rel_path)).unwrap();
            assert_eq!(stored, imported.content_hash, "{name:?}");
            imports += 1;
        }
    }
    assert!(imports > 900, "{imports} imports");
}

#[cfg(unix)]
#[test]
fn a_prefixed_device_name_cut_to_255_bytes_never_ends_in_a_dot_or_space() {
    let sources = TestDirectory::new();
    let project_dir = TestDirectory::new();
    let builder = WavBuilder::new(1, 48_000, Encoding::Int16);
    for (index, joint) in [" ", ".", ". ", " ."].into_iter().enumerate() {
        let name = format!("CON.{}{joint}b", "a".repeat(250 - joint.len()));
        assert_eq!(name.len(), 255);
        let folder = sources.path().join(index.to_string());
        fs::create_dir(&folder).unwrap();
        let source = folder.join(&name);
        write(&source, &builder.build(&[index as f64 / 8.0]));
        let imported = import_wav(project_dir.path(), &source).unwrap();
        let file_name = imported.rel_path.strip_prefix("media/").unwrap();
        assert!(file_name.len() <= 255, "{} bytes", file_name.len());
        assert!(!file_name.ends_with(['.', ' ']), "{file_name:?}");
        assert!(file_name.starts_with("_CON."), "{file_name:?}");
        Project::new().apply(imported.add_asset()).unwrap();
    }
}

fn source_of(sources: &TestDirectory, folder: &str, name: &str, sample: f64) -> PathBuf {
    fs::create_dir_all(sources.path().join(folder)).unwrap();
    let source = sources.path().join(folder).join(name);
    write(
        &source,
        &WavBuilder::new(1, 48_000, Encoding::Int16).build(&[sample]),
    );
    source
}

fn import_as(
    sources: &TestDirectory,
    project_dir: &Path,
    folder: &str,
    name: &str,
    sample: f64,
) -> ImportedWav {
    import_wav(project_dir, &source_of(sources, folder, name, sample)).unwrap()
}

#[test]
fn names_that_differ_only_in_case_are_numbered_apart_and_core_accepts_all_of_them() {
    let sources = TestDirectory::new();
    let project_dir = TestDirectory::new();
    let mut project = Project::new();
    let mut rel_paths = Vec::new();
    for (folder, name, sample) in [
        ("a", "Kick.wav", 0.1),
        ("b", "kick.wav", 0.2),
        ("c", "KICK.WAV", 0.3),
    ] {
        let imported = import_as(&sources, project_dir.path(), folder, name, sample);
        project.apply(imported.add_asset()).unwrap();
        rel_paths.push(imported.rel_path);
    }

    assert_eq!(
        rel_paths,
        ["media/Kick.wav", "media/kick-2.wav", "media/KICK-3.WAV"]
    );
    assert_eq!(
        media_files(project_dir.path()),
        ["KICK-3.WAV", "Kick.wav", "kick-2.wav"]
    );
}

#[test]
fn identical_content_under_a_name_that_differs_only_in_case_reuses_the_existing_spelling() {
    let sources = TestDirectory::new();
    let project_dir = TestDirectory::new();
    let rel_paths: Vec<String> = [("a", "Kick.wav"), ("b", "kick.wav"), ("c", "KICK.WAV")]
        .into_iter()
        .map(|(folder, name)| import_as(&sources, project_dir.path(), folder, name, 0.25).rel_path)
        .collect();

    assert_eq!(rel_paths, ["media/Kick.wav"; 3]);
    assert_eq!(media_files(project_dir.path()), ["Kick.wav"]);
}

#[test]
fn numbering_skips_numbered_names_taken_in_another_case_and_reuses_by_hash() {
    let sources = TestDirectory::new();
    let project_dir = TestDirectory::new();
    let import = |folder: &str, name: &str, sample: f64| {
        import_as(&sources, project_dir.path(), folder, name, sample).rel_path
    };
    let first = import("a", "kick.wav", 0.1);
    let second = import("b", "KICK-2.wav", 0.2);
    let third = import("c", "Kick.wav", 0.3);
    let again = import("d", "KICK.wav", 0.3);

    assert_eq!(first, "media/kick.wav");
    assert_eq!(second, "media/KICK-2.wav");
    assert_eq!(third, "media/Kick-3.wav");
    assert_eq!(again, "media/Kick-3.wav");
    assert_eq!(
        media_files(project_dir.path()),
        ["KICK-2.wav", "Kick-3.wav", "kick.wav"]
    );
}

#[cfg(unix)]
const TRICKY_NAMES: [&str; 31] = [
    "CON",
    "con.wav",
    "CON .wav",
    "Con  .take.wav",
    "COM\u{b9}",
    "lpt\u{b3}.wav",
    "COM0.wav",
    "LPT0",
    "aux.",
    "nul .wav",
    "CON\u{a0}.wav",
    "CON\u{3000}.wav",
    "console.wav",
    "a\u{7f}b.wav",
    "a\u{85}b.wav",
    "a\u{9f}b.wav",
    "\u{7f}",
    "a:stream",
    "a\"b|c?d*e<f>g.wav",
    "dots...",
    "trailing ",
    "ends. ",
    " lead.wav",
    "\u{a0}.wav",
    "İstanbul.wav",
    "STRASSE.wav",
    "ǅ.wav",
    "é.wav",
    "a\u{301}.wav",
    "😀.wav",
    "audio.wav",
];

#[cfg(unix)]
#[test]
fn the_sanitiser_keeps_every_name_the_validator_accepts_and_fixes_every_other() {
    let sources = TestDirectory::new();
    let builder = WavBuilder::new(1, 48_000, Encoding::Int16);
    for (index, name) in TRICKY_NAMES.iter().enumerate() {
        let project_dir = TestDirectory::new();
        let folder = sources.path().join(index.to_string());
        fs::create_dir(&folder).unwrap();
        let source = folder.join(name);
        write(&source, &builder.build(&[index as f64 / 64.0]));
        let imported = import_wav(project_dir.path(), &source).unwrap();
        let raw_accepted = Project::new()
            .add_asset(format!("media/{name}"), "a".repeat(64), 1, 48_000, 1)
            .is_ok();
        assert!(
            Project::new().apply(imported.add_asset()).is_ok(),
            "{name:?} -> {:?}",
            imported.rel_path
        );
        assert!(
            !raw_accepted || imported.rel_path == format!("media/{name}"),
            "{name:?} was changed to {:?}",
            imported.rel_path
        );
    }
}

fn outcome(imported: &ImportedWav) -> (&str, Option<AssetId>) {
    (imported.rel_path.as_str(), imported.existing)
}

fn recorded(project: &mut Project, rel_path: &str, source: &Path) -> AssetId {
    let hash = hash_file(source).unwrap();
    project.add_asset(rel_path, hash, 1, 48_000, 1).unwrap()
}

#[cfg(unix)]
#[test]
fn a_media_entry_that_is_not_valid_utf8_never_matches_a_candidate() {
    use std::os::unix::ffi::OsStrExt;

    let sources = TestDirectory::new();
    let project_dir = TestDirectory::new();
    let media = project_dir.path().join("media");
    fs::create_dir(&media).unwrap();
    let odd = media.join(std::ffi::OsStr::from_bytes(b"\xff.wav"));
    if fs::write(&odd, b"odd").is_err() {
        return;
    }

    let imported = import_as(&sources, project_dir.path(), "a", "\u{fffd}.wav", 0.25);

    assert_eq!(imported.rel_path, "media/\u{fffd}.wav");
    assert!(media.join("\u{fffd}.wav").is_file());
    assert_eq!(fs::read(&odd).unwrap(), b"odd");
}

#[test]
fn placing_a_name_lists_media_once_and_hashes_only_the_files_it_probes() {
    let sources = TestDirectory::new();
    let project_dir = TestDirectory::new();
    let media = project_dir.path().join("media");
    fs::create_dir(&media).unwrap();
    let builder = WavBuilder::new(1, 48_000, Encoding::Int16);
    for number in 1..=250u32 {
        let name = match number {
            1 => "kick.wav".to_owned(),
            2..=200 => format!("Kick-{number}.WAV"),
            _ => format!("snare-{number}.wav"),
        };
        let bytes = builder.build(&[f64::from(number) / 512.0]);
        write(&media.join(name), &bytes);
    }
    let taken: HashSet<String> = media_files(project_dir.path())
        .iter()
        .map(|name| name.to_lowercase())
        .collect();
    let free = (2..)
        .map(|number| format!("kick-{number}.wav"))
        .find(|name| !taken.contains(name))
        .unwrap();
    let source = source_of(&sources, "new", "kick.wav", 0.9);
    let (listed, hashed) = import_counts();

    let imported = import_wav(project_dir.path(), &source).unwrap();

    let (listings, hashes) = (import_counts().0 - listed, import_counts().1 - hashed);
    assert_eq!(imported.rel_path, format!("media/{free}"));
    assert_eq!(listings, 1);
    assert!(hashes <= 200, "{hashes} hashes for 200 probed files");
}

#[test]
fn a_missing_file_of_a_project_asset_is_recreated_and_the_recorded_hash_decides() {
    let sources = TestDirectory::new();
    let project_dir = TestDirectory::new();
    let kick = source_of(&sources, "a", "kick.wav", 0.1);
    let mut project = Project::new();
    let id = recorded(&mut project, "media/kick.wav", &kick);
    let on_disk = project_dir.path().join("media/kick.wav");
    let (_, hashed) = import_counts();

    for _ in 0..2 {
        let imported = import_wav_into(project_dir.path(), &kick, &project).unwrap();
        assert_eq!(outcome(&imported), ("media/kick.wav", Some(id)));
        assert_eq!(fs::read(&on_disk).unwrap(), fs::read(&kick).unwrap());
    }
    let changed = source_of(&sources, "b", "kick.wav", 0.2);
    fs::copy(&changed, &on_disk).unwrap();
    let imported = import_wav_into(project_dir.path(), &kick, &project).unwrap();

    assert_eq!(outcome(&imported), ("media/kick.wav", Some(id)));
    assert_eq!(fs::read(&on_disk).unwrap(), fs::read(&changed).unwrap());
    assert_eq!(import_counts().1, hashed);
}

#[test]
fn a_project_asset_keeps_its_name_in_any_case_and_other_content_is_numbered_past_it() {
    for recorded_as in ["media/kick.wav", "media/KICK.wav", "Media/kick.wav"] {
        let sources = TestDirectory::new();
        let project_dir = TestDirectory::new();
        let mut project = Project::new();
        let held = source_of(&sources, "a", "kick.wav", 0.1);
        let id = recorded(&mut project, recorded_as, &held);
        let other = source_of(&sources, "b", "kick.wav", 0.2);

        let numbered = import_wav_into(project_dir.path(), &other, &project).unwrap();
        let reused = import_wav_into(project_dir.path(), &held, &project).unwrap();

        assert_eq!(outcome(&numbered), ("media/kick-2.wav", None));
        assert_eq!(outcome(&reused), (recorded_as, Some(id)));
        assert!(project_dir.path().join(recorded_as).is_file());
        project.apply(numbered.add_asset()).unwrap();
    }
}

fn expected_import(
    known: &[(AssetId, String, String)],
    name: &str,
    hash: &str,
) -> (String, Option<AssetId>) {
    if let Some((id, path, _)) = known.iter().find(|(_, _, held)| held == hash) {
        return (path.clone(), Some(*id));
    }
    let (stem, extension) = name.rsplit_once('.').unwrap();
    let suffix = match known.len() {
        0 => String::new(),
        taken => format!("-{}", taken + 1),
    };
    (format!("media/{stem}{suffix}.{extension}"), None)
}

#[test]
fn random_imports_into_one_project_follow_the_model_and_leave_no_orphans() {
    const NAMES: [&str; 4] = ["kick.wav", "Kick.wav", "KICK.WAV", "kIcK.wav"];
    for seed in 0..6 {
        let sources = TestDirectory::new();
        let project_dir = TestDirectory::new();
        let mut random = SplitMix64(0xC0FF_EE00 + seed);
        let mut project = Project::new();
        let mut known: Vec<(AssetId, String, String)> = Vec::new();
        for step in 0..30 {
            if !known.is_empty() && random.below(4) == 0 {
                let victim = &known[random.below(known.len())].1;
                let _ = fs::remove_file(project_dir.path().join(victim));
            }
            let (name, content) = (NAMES[random.below(4)], random.below(10));
            let source = source_of(&sources, &step.to_string(), name, content as f64 / 16.0);
            let hash = hash_file(&source).unwrap();
            let (path, existing) = expected_import(&known, name, &hash);
            let context = format!("seed {seed} step {step}: {name}, content {content}");

            let imported = import_wav_into(project_dir.path(), &source, &project).unwrap();

            assert_eq!(imported.rel_path, path, "{context}");
            assert_eq!(imported.existing, existing, "{context}");
            let stored = hash_file(&project_dir.path().join(&path)).unwrap();
            assert_eq!(stored, hash, "{context}");
            if existing.is_none() {
                known.push((AssetId(project.next_id()), path, hash));
                project.apply(imported.add_asset()).unwrap();
            }
            let held: Vec<&str> = known.iter().map(|(_, path, _)| path.as_str()).collect();
            for file in media_files(project_dir.path()) {
                let path = format!("media/{file}");
                assert!(held.contains(&path.as_str()), "orphan {path}: {context}");
            }
            let folded: HashSet<_> = held.iter().map(|path| path.to_lowercase()).collect();
            let hashes: HashSet<_> = known.iter().map(|(_, _, hash)| hash).collect();
            assert_eq!(folded.len(), known.len(), "{context}");
            assert_eq!(hashes.len(), known.len(), "{context}");
        }
    }
}

#[test]
fn recording_is_staged_until_publication_and_rolls_back_without_acceptance() {
    use purloom_audio_io::RecordingWav;

    let folder = TestDirectory::new();
    let mut project = Project::new();
    project
        .add_asset("media/Recording-2.wav", "ab".repeat(32), 1, 44_100, 2)
        .unwrap();
    let media = folder.path().join("media");
    fs::create_dir(&media).unwrap();
    write(&media.join("recording.wav"), b"keep existing media");
    let mut recording = RecordingWav::create(folder.path(), 44_100, 1).unwrap();
    recording.write_frames(&[0.25]).unwrap();
    recording.write_frames(&[-0.25]).unwrap();
    assert_eq!(recording.frames(), 2);
    let pending = recording.finish().unwrap();
    assert!(media_files(folder.path())
        .iter()
        .any(|name| name.ends_with(".partial")));
    let placed = pending.publish(&project).unwrap();
    assert_eq!(placed.wav().rel_path, "media/Recording-3.wav");
    assert_eq!(placed.wav().frames, 2);
    assert_eq!(placed.wav().pyramid.frames(), 2);
    assert_eq!(
        media_files(folder.path()),
        ["Recording-3.wav", "recording.wav"]
    );
    drop(placed);
    assert_eq!(media_files(folder.path()), ["recording.wav"]);
    assert_eq!(
        fs::read(media.join("recording.wav")).unwrap(),
        b"keep existing media"
    );
}

mod recording_recovery {
    use super::{
        fs, media_files, recorded, write, Encoding, Path, PathBuf, Project, TestDirectory,
        WavBuilder,
    };
    use purloom_audio_io::{
        encode_wav, recover_recording_into as recover, Dither, OutputFormat, MAX_CHANNELS,
    };
    use purloom_core::hash_file;

    const NAME: &str = ".recording-42-0.partial";

    fn capture(channels: u16, samples: &[f32]) -> Vec<u8> {
        encode_wav(
            samples,
            channels,
            48_000,
            OutputFormat::Float32,
            Dither::None,
        )
        .unwrap()
    }

    fn staged(folder: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let media = folder.join("media");
        fs::create_dir(&media).unwrap();
        let path = media.join(name);
        write(&path, bytes);
        path
    }

    fn reject(name: &str, bytes: &[u8]) {
        let temp = TestDirectory::new();
        let root = temp.path();
        let src = staged(root, name, bytes);
        let result = recover(root, &src, &Project::new());
        assert!(
            result.is_err(),
            "{name} ({} bytes) was published",
            bytes.len()
        );
        assert_eq!(media_files(root), [name]);
        assert_eq!(fs::read(src).unwrap(), bytes);
    }

    #[test]
    fn recovers_exact_float_frames_from_raw_and_finalized_capture_headers() {
        for channels in [1, 2, 3, MAX_CHANNELS] {
            let width = usize::from(channels);
            let samples: Vec<_> = (0..width * 2)
                .map(|i| match i {
                    0 => -1.25,
                    n if n == width => 1.25,
                    n => n as f32 / 256.0,
                })
                .collect();
            let complete = capture(channels, &samples);
            let mut raw = complete.clone();
            let head = capture(channels, &[]);
            raw[..head.len()].copy_from_slice(&head);
            let mut torn = raw.clone();
            torn.extend_from_slice(&complete[head.len()..head.len() + width * 4 - 1]);
            for input in [&raw, &torn, &complete] {
                let temp = TestDirectory::new();
                let root = temp.path();
                let src = staged(root, NAME, input);
                let mut project = Project::new();
                let wav = recover(root, &src, &project).unwrap();
                let dest = root.join(&wav.rel_path);
                assert!(wav.rel_path.starts_with("media/") && wav.rel_path.ends_with(".wav"));
                assert_eq!(wav.existing, None);
                assert_eq!(
                    (wav.channels, wav.sample_rate, wav.frames),
                    (channels, 48_000, 2)
                );
                assert_eq!(
                    (wav.pyramid.channels(), wav.pyramid.frames()),
                    (channels, 2)
                );
                let peak = wav.pyramid.level(0)[0];
                assert_eq!((peak.min, peak.max), (-1.25, 1.25));
                assert_eq!(fs::read(&dest).unwrap(), complete);
                assert_eq!(wav.content_hash, hash_file(&dest).unwrap());
                project.apply(wav.add_asset()).unwrap();
                assert_eq!(media_files(root).len(), 2);
                write(&dest, b"an independent file");
                assert_eq!(&fs::read(src).unwrap(), input);
            }
        }
    }

    #[test]
    fn only_an_unfinished_capture_may_have_a_torn_last_frame() {
        reject(NAME, &[]);
        for channels in [2, 6] {
            let block = usize::from(channels) * 4;
            let mut raw = capture(channels, &[]);
            reject(NAME, &raw[..raw.len() - 1]);
            reject(NAME, &raw);
            raw.resize(raw.len() + block - 1, 0);
            reject(NAME, &raw);
            let full = capture(channels, &vec![0.25; usize::from(channels) * 2]);
            for n in [1, block] {
                reject(NAME, &full[..full.len() - n]);
                let mut extra = full.clone();
                extra.resize(full.len() + n, 0);
                reject(NAME, &extra);
            }
        }
    }

    #[test]
    fn rejects_other_wav_layouts_and_inconsistent_capture_fields() {
        for encoding in [Encoding::Int16, Encoding::Float32] {
            reject(
                NAME,
                &WavBuilder::new(1, 48_000, encoding).build(&[0.5, 0.25]),
            );
        }
        for channels in [2, 4] {
            let head = capture(channels, &[]);
            let size = head.len();
            let complete = capture(channels, &vec![0.25; usize::from(channels)]);
            for pos in [4, size - 12, size - 4] {
                for value in [0, u32::MAX] {
                    let mut bad = complete.clone();
                    bad[pos..pos + 4].copy_from_slice(&value.to_le_bytes());
                    reject(NAME, &bad);
                }
            }
            for pos in [
                0,
                8,
                12,
                16,
                20,
                28,
                32,
                34,
                36,
                size - 21,
                size - 16,
                size - 8,
            ] {
                let mut bad = complete.clone();
                bad[..size].copy_from_slice(&head);
                bad[pos] ^= 1;
                reject(NAME, &bad);
            }
        }
    }

    #[test]
    fn never_converts_nonfinite_capture_data_into_silent_frames() {
        let head = capture(2, &[]);
        for value in [f32::INFINITY, f32::NEG_INFINITY, f32::NAN] {
            let mut bad = capture(2, &[0.25, -0.25, 0.5, 0.0]);
            bad[head.len() + 12..].copy_from_slice(&value.to_le_bytes());
            reject(NAME, &bad);
            bad[..head.len()].copy_from_slice(&head);
            reject(NAME, &bad);
        }
    }

    #[test]
    fn requires_an_exact_recording_stage_name_and_bounded_decimal_ids() {
        let valid = capture(1, &[0.5]);
        for name in [
            ".import-42-0.partial",
            "recording-42-0.partial",
            ".recording-42.partial",
            ".recording--42.partial",
            ".recording-42-.partial",
            ".recording-+42-0.partial",
            ".recording-42-+0.partial",
            ".recording-42-0-1.partial",
            ".recording-42-0.partial.wav",
            ".recording-4294967296-0.partial",
            ".recording-42-18446744073709551616.partial",
        ] {
            reject(name, &valid);
        }
    }

    fn first_recovery(root: &Path) -> (PathBuf, PathBuf) {
        let src = staged(root, NAME, &capture(1, &[0.25]));
        let first = recover(root, &src, &Project::new()).unwrap();
        (src, root.join(first.rel_path))
    }

    #[test]
    fn retries_preserve_existing_files_even_when_asset_hash_matches_but_disk_is_bad() {
        let temp = TestDirectory::new();
        let root = temp.path();
        let (src, first) = first_recovery(root);
        let mut project = Project::new();
        let rel = first
            .strip_prefix(root)
            .unwrap()
            .to_str()
            .unwrap()
            .replace('\\', "/");
        recorded(&mut project, &rel, &src);
        write(&first, b"keep my damaged copy");
        let a = recover(root, &src, &project).unwrap();
        let b = recover(root, &src, &project).unwrap();
        assert_ne!(a.rel_path, b.rel_path);
        for wav in [&a, &b] {
            assert_eq!(wav.existing, None);
            assert_eq!(
                fs::read(root.join(&wav.rel_path)).unwrap(),
                capture(1, &[0.25])
            );
            project.apply(wav.add_asset()).unwrap();
        }
        assert_eq!(fs::read(first).unwrap(), b"keep my damaged copy");
        assert_eq!(media_files(root).len(), 4);
    }

    #[test]
    fn recovery_does_not_repair_or_reuse_a_missing_asset_with_the_same_hash() {
        let temp = TestDirectory::new();
        let root = temp.path();
        let (src, first) = first_recovery(root);
        let mut project = Project::new();
        let held = format!(
            "media/{}",
            first.file_name().unwrap().to_str().unwrap().to_uppercase()
        );
        recorded(&mut project, &held, &src);
        fs::rename(&first, root.join("aside.wav")).unwrap();
        let wav = recover(root, &src, &project).unwrap();
        assert_eq!(wav.existing, None);
        assert!(!first.exists() && !root.join(&held).exists());
        assert_eq!(
            fs::read(root.join(&wav.rel_path)).unwrap(),
            capture(1, &[0.25])
        );
        project.apply(wav.add_asset()).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn symlink_sources_are_rejected_and_colliding_destination_links_are_skipped() {
        use std::os::unix::fs::symlink;
        let temp = TestDirectory::new();
        let root = temp.path();
        let (src, first) = first_recovery(root);
        let outside = root.join("outside.wav");
        fs::rename(&first, &outside).unwrap();
        symlink(&outside, &first).unwrap();
        let wav = recover(root, &src, &Project::new()).unwrap();
        let dest = root.join(wav.rel_path);
        assert_ne!(dest, first);
        assert!(fs::symlink_metadata(&dest).unwrap().is_file());
        assert_eq!(fs::read_link(first).unwrap(), outside);
        assert_eq!(fs::read(&outside).unwrap(), capture(1, &[0.25]));
        fs::rename(&src, root.join("saved.partial")).unwrap();
        symlink(&outside, &src).unwrap();
        let before = media_files(root);
        assert!(recover(root, &src, &Project::new()).is_err());
        assert_eq!(media_files(root), before);
        assert_eq!(fs::read_link(src).unwrap(), outside);
        assert_eq!(fs::read(outside).unwrap(), capture(1, &[0.25]));
    }
}
