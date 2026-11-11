mod common;

use std::fs;
use std::path::Path;

use common::{sine, Encoding, TestDirectory, WavBuilder};
use purloom_audio_io::{
    import_wav, project_frames, resample_to_project_rate, Error, WavReader, LEAF_FRAMES,
};
use purloom_core::{hash_file, Project};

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
fn import_copies_hashes_and_measures_at_the_project_rate() {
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
    assert_eq!(imported.source_rate, 44_100);
    assert_eq!(imported.frames, 48_000);
    assert_eq!(imported.frames as u64, project_frames(44_100, 44_100));
    assert_eq!(imported.pyramid.frames(), 48_000);
    assert_eq!(imported.pyramid.channels(), 2);

    let mut project = Project::new();
    project.apply(imported.add_asset()).unwrap();
    let asset = project.assets().values().next().unwrap();
    assert_eq!(
        (
            asset.rel_path.as_str(),
            asset.content_hash.as_str(),
            asset.channels,
            asset.frames
        ),
        ("media/tone.wav", imported.content_hash.as_str(), 2, 48_000)
    );
    assert_eq!(media_files(project_dir.path()), ["tone.wav"]);
}

#[test]
fn pyramid_leaves_are_the_true_min_max_of_project_rate_pcm() {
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
fn pyramid_leaves_of_a_resampled_file_are_the_min_max_of_the_resampled_pcm() {
    let sources = TestDirectory::new();
    let project_dir = TestDirectory::new();
    let source = sources.path().join("cd.wav");
    let bytes =
        WavBuilder::new(2, 44_100, Encoding::Int16).build(&sine(10_000, 2, 44_100, 523.0, 0.8));
    write(&source, &bytes);

    let imported = import_wav(project_dir.path(), &source).unwrap();

    let mut reader = WavReader::new(bytes.as_slice()).unwrap();
    let mut pcm = Vec::new();
    resample_to_project_rate(&mut reader, |chunk| {
        pcm.extend_from_slice(chunk);
        Ok(())
    })
    .unwrap();
    let frames = pcm.len() / 2;
    assert_eq!(frames as u64, project_frames(10_000, 44_100));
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
fn a_file_with_the_maximum_128_channels_imports_and_resamples() {
    let sources = TestDirectory::new();
    let project_dir = TestDirectory::new();
    let source = sources.path().join("wide.wav");
    let bytes =
        WavBuilder::new(128, 44_100, Encoding::Int16).build(&sine(4_410, 128, 44_100, 440.0, 0.5));
    write(&source, &bytes);

    let imported = import_wav(project_dir.path(), &source).unwrap();

    assert_eq!(imported.channels, 128);
    assert_eq!(imported.frames as u64, project_frames(4_410, 44_100));
    assert_eq!(imported.pyramid.channels(), 128);
}
