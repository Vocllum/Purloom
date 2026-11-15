mod common;

use std::fs;

use common::{header_only, sine, Encoding, TestDirectory, WavBuilder};
use purloom_audio_io::{build_pyramid, import_wav, PyramidError};

const CASES: [(u16, u32, Encoding, usize); 5] = [
    (1, 44_100, Encoding::Int16, 13_230),
    (2, 48_000, Encoding::Int24, 48_000),
    (1, 96_000, Encoding::Int16, 57_600),
    (1, 48_000, Encoding::Int16, 1),
    (2, 48_000, Encoding::Int24, 257),
];

#[test]
fn the_built_pyramid_is_the_import_pyramid_for_every_format() {
    for (index, &(channels, rate, encoding, frames)) in CASES.iter().enumerate() {
        let tone = sine(frames, channels, rate, 220.0 + index as f64, 0.8);
        let (sources, project) = (TestDirectory::new(), TestDirectory::new());
        let source = sources.path().join("tone.wav");
        let wav = WavBuilder::new(channels, rate, encoding).build(&tone);
        fs::write(&source, wav).unwrap();
        let imported = import_wav(project.path(), &source).unwrap();
        let stored = project.path().join(&imported.rel_path);
        assert_eq!(imported.pyramid.frames(), frames as u64);
        for path in [stored, source] {
            assert!(build_pyramid(&path).unwrap() == imported.pyramid, "{index}");
        }
    }
}

#[test]
fn unreadable_files_are_errors_and_a_wav_without_frames_is_empty() {
    let dir = TestDirectory::new();
    let tone = sine(1_000, 1, 48_000, 440.0, 0.5);
    let valid = WavBuilder::new(1, 48_000, Encoding::Int16).build(&tone);
    let mut declares_more = WavBuilder::new(1, 48_000, Encoding::Int16);
    declares_more.data_size_override = Some(4_000);
    let files = [
        ("empty.wav", Vec::new()),
        ("text.wav", b"this is not a wav file, only text".to_vec()),
        ("header.wav", valid[..30].to_vec()),
        ("truncated.wav", declares_more.build(&tone)),
        ("no_channels.wav", header_only(0, 48_000)),
        ("too_wide.wav", header_only(129, 48_000)),
    ];
    let mut paths = vec![dir.path().join("missing.wav"), dir.path().to_path_buf()];
    for (name, bytes) in files {
        let path = dir.path().join(name);
        fs::write(&path, bytes).unwrap();
        paths.push(path);
    }
    for path in paths {
        match build_pyramid(&path) {
            Err(PyramidError::Unreadable(reason)) => assert!(!reason.is_empty(), "{path:?}"),
            other => panic!("{path:?}: {other:?}"),
        }
    }
    let silence = WavBuilder::new(2, 44_100, Encoding::Int24).build(&[]);
    let path = dir.path().join("silence.wav");
    fs::write(&path, silence).unwrap();
    assert_eq!(build_pyramid(&path).unwrap_err(), PyramidError::Empty);
}
