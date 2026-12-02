use std::io;
use std::path::Path;

use purloom_app::lifecycle::{
    asset_notice_text, import_error_text, not_a_file_text, open_error_text, save_error_text,
};
use purloom_audio_io::Error as AudioError;
use purloom_core::InvariantViolation as Invariant;
use purloom_core::{AssetId, AssetStatus, Error as CoreError, Project, TrackId};

const HOSTILE: &str = "\u{61C}\u{200B}\u{200C}\u{200D}\u{200E}\u{200F}\u{2028}\u{2029}\
    \u{202A}\u{202B}\u{202C}\u{202D}\u{202E}\u{2066}\u{2067}\u{2068}\u{2069}\u{FEFF}";

fn is_clean(text: &str) -> bool {
    !text.chars().any(|c| c.is_control() || HOSTILE.contains(c))
}

fn disk() -> io::Error {
    io::Error::other("disk on fire")
}

#[test]
fn every_import_error_has_one_row_that_names_the_file() {
    #[rustfmt::skip]
    let errors = [
        AudioError::Io(disk()),
        AudioError::Malformed("header ends early"),
        AudioError::Malformed("missing RIFF signature"),
        AudioError::Malformed("RIFF form is not WAVE"),
        AudioError::Malformed("zero channels"),
        AudioError::UnsupportedFormat { format_tag: 3, bits_per_sample: 64 },
        AudioError::UnsupportedSampleRate { sample_rate: 7_999 },
        AudioError::UnsupportedChannelCount { channels: 129 },
        AudioError::Truncated,
        AudioError::Project(CoreError::Io(disk())),
        AudioError::Project(CoreError::InvariantViolation(Invariant::AssetPath)),
        AudioError::TooLarge,
    ];
    let source = Path::new("/music/kick.wav");
    let texts: Vec<String> = errors
        .iter()
        .map(|e| import_error_text(source, e))
        .collect();
    assert_eq!(
        texts[..11].join("\n"),
        "kick.wav: cannot be imported (disk on fire)\n\
         kick.wav: not a WAV file: the header ends early (the file is empty or cut off)\n\
         kick.wav: not a WAV file (no RIFF signature)\n\
         kick.wav: not a WAV file (a RIFF file of another kind)\n\
         kick.wav: damaged WAV file (zero channels)\n\
         kick.wav: unsupported encoding (format tag 0x0003, 64 bits per sample); use 16, 24 or 32 bit PCM or 32 bit float\n\
         kick.wav: unsupported sample rate 7999 Hz (8000 to 192000 Hz are supported)\n\
         kick.wav: unsupported channel count 129 (1 to 128 are supported)\n\
         kick.wav: the audio data ends early; the file is cut off\n\
         kick.wav: cannot be imported (disk on fire)\n\
         kick.wav: cannot be added to the project (project invariant violated: AssetPath)"
    );
    assert!(
        texts[11].starts_with("kick.wav: cannot be imported ("),
        "{}",
        texts[11]
    );
    assert_eq!(
        not_a_file_text(Path::new("/music/drums")),
        "drums: not a file"
    );
}

#[test]
fn every_project_error_has_one_row_that_names_the_folder() {
    #[rustfmt::skip]
    let errors = [
        CoreError::InvalidFormat { found: "other".to_owned() },
        CoreError::UnsupportedVersion { version: 9 },
        CoreError::FileIsNewer { version: 3 },
        CoreError::Migration { from: 0, reason: "unknown version" },
        CoreError::DuplicateId { id: 7 },
        CoreError::IdNotBelowNextId { id: 9, next_id: 5 },
        CoreError::InvariantViolation(Invariant::AssetPathDuplicate),
        CoreError::InvariantViolation(Invariant::AssetRateCount),
        CoreError::Io(io::Error::from(io::ErrorKind::NotFound)),
        CoreError::Io(disk()),
        CoreError::MissingTrack(TrackId(4)),
    ];
    let folder = Path::new("/projects/song");
    let open: Vec<String> = errors.iter().map(|e| open_error_text(folder, e)).collect();
    let open = open.join("\n");
    assert_eq!(
        open,
        "cannot open \"song\": not a Purloom project (format \"other\")\n\
         cannot open \"song\": the project needs format version 9, which this Purloom cannot read\n\
         cannot open \"song\": the project file has newer format version 3; saving would discard data\n\
         cannot open \"song\": cannot upgrade the project from format version 0 (unknown version)\n\
         cannot open \"song\": the project file is damaged (id 7 is used twice)\n\
         cannot open \"song\": the project file is damaged (id 9 is not below next_id 5)\n\
         cannot open \"song\": project invariant violated: AssetPathDuplicate\n\
         cannot open \"song\": project invariant violated: AssetRateCount (the assets of a project use at most 64 distinct sample rates)\n\
         cannot open \"song\": the project file is missing\n\
         cannot open \"song\": the project file cannot be read or written (disk on fire)\n\
         cannot open \"song\": missing track: 4"
    );
    let save: Vec<String> = errors.iter().map(|e| save_error_text(folder, e)).collect();
    let moved = open.replace("cannot open", "cannot save");
    assert_eq!(
        save.join("\n"),
        moved.replace("file is missing", "folder is missing")
    );
}

#[test]
fn every_asset_status_has_one_row_and_a_bidi_path_is_cleaned() {
    let mut project = Project::new();
    let id = project
        .add_asset("media/kick.wav", "0".repeat(64), 2, 48_000, 100)
        .unwrap();
    let bidi = project
        .add_asset("media/a\u{202E}b.wav", "1".repeat(64), 2, 48_000, 100)
        .unwrap();
    let unreadable = AssetStatus::Unreadable("permission denied".to_owned());
    let statuses = [
        AssetStatus::Ok,
        AssetStatus::Missing,
        AssetStatus::HashMismatch,
        unreadable,
    ];
    let texts: Vec<String> = statuses
        .iter()
        .map(|s| asset_notice_text(&project, id, s))
        .collect();
    assert_eq!(
        texts.join("\n"),
        "media/kick.wav: the audio file is intact\n\
         media/kick.wav: the audio file is missing\n\
         media/kick.wav: the audio file has changed since it was imported\n\
         media/kick.wav: the audio file cannot be read (permission denied)"
    );
    let unknown = asset_notice_text(&project, AssetId(99), &AssetStatus::Missing);
    assert_eq!(unknown, "asset #99: the audio file is missing");
    let cleaned = asset_notice_text(&project, bidi, &AssetStatus::Missing);
    assert_eq!(cleaned, "media/a\u{FFFD}b.wav: the audio file is missing");
}

#[test]
fn hostile_names_never_make_a_multi_line_or_control_character_text() {
    let long = format!("{}.wav", "x".repeat(300));
    let every = format!("x{HOSTILE}y.wav");
    #[rustfmt::skip]
    let names = [
        "bad\nname.wav", "tab\there.wav", "esc\u{1b}[31m.wav", "nul\u{0}x.wav", "bidi\u{202E}gpj.wav",
        "\u{2066}iso\u{2069}.wav", "mark\u{61C}\u{200F}.wav", "zero\u{200B}width\u{FEFF}.wav",
        "lines\u{2028}and\u{2029}paragraphs.wav", "c1\u{85}\u{9b}.wav", &long, &every, "\u{202E}\u{202E}",
    ];
    let reasons = [
        AudioError::Truncated,
        AudioError::Io(io::Error::other("one\ntwo\u{7}\u{202E}")),
    ];
    for name in names {
        let path = Path::new(name);
        let folder = Path::new("/projects").join(name);
        let mut texts = vec![not_a_file_text(path)];
        texts.push(open_error_text(&folder, &CoreError::Io(disk())));
        texts.push(save_error_text(
            &folder,
            &CoreError::FileIsNewer { version: 2 },
        ));
        texts.extend(reasons.iter().map(|error| import_error_text(path, error)));
        for text in texts {
            assert!(is_clean(&text) && text.chars().count() < 400, "{text:?}");
        }
    }
}

#[test]
fn names_and_reasons_are_replaced_and_cut() {
    let text = |name: &str| not_a_file_text(Path::new(name));
    assert_eq!(
        text("bad\nname\u{202E}.wav"),
        "bad\u{FFFD}name\u{FFFD}.wav: not a file"
    );
    let cut = |count: usize, mark: &str| format!("{}\u{2026}: not a file", mark.repeat(count));
    assert_eq!(
        text(&"y".repeat(80)),
        format!("{}: not a file", "y".repeat(80))
    );
    assert_eq!(text(&"y".repeat(81)), cut(79, "y"));
    let wide = "\u{97f3}".repeat(80);
    assert_eq!(text(&wide), format!("{wide}: not a file"));
    assert_eq!(text(&"\u{e9}".repeat(100)), cut(79, "\u{e9}"));
    assert_eq!(text("/"), "/: not a file");
    let reason = |why: &str| {
        let error = AudioError::Io(io::Error::other(why.to_owned()));
        import_error_text(Path::new("k.wav"), &error)
    };
    let long = format!("k.wav: cannot be imported ({}\u{2026})", "z".repeat(199));
    assert_eq!(reason(&"z".repeat(1_000)), long);
    let wide = "\u{97f3}".repeat(200);
    assert_eq!(reason(&wide), format!("k.wav: cannot be imported ({wide})"));
    assert_eq!(
        reason("one\ntwo\u{7}"),
        "k.wav: cannot be imported (one\u{FFFD}two\u{FFFD})"
    );

    let mut project = Project::new();
    let path = format!("media/{}.wav", "y".repeat(100));
    let id = project
        .add_asset(path, "0".repeat(64), 1, 48_000, 1)
        .unwrap();
    let name = format!("media/{}\u{2026}", "y".repeat(73));
    let notice = |status: AssetStatus| asset_notice_text(&project, id, &status);
    assert_eq!(
        notice(AssetStatus::Missing),
        format!("{name}: the audio file is missing")
    );
    let why = AssetStatus::Unreadable(format!("\n{}", "z".repeat(1_000)));
    let reason = format!("\u{FFFD}{}\u{2026}", "z".repeat(198));
    assert_eq!(
        notice(why),
        format!("{name}: the audio file cannot be read ({reason})")
    );
}

#[cfg(unix)]
#[test]
fn a_name_that_is_not_unicode_is_converted_lossily() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let path = Path::new(OsStr::from_bytes(b"bad\xff\xfe.wav"));
    assert_eq!(not_a_file_text(path), "bad\u{FFFD}\u{FFFD}.wav: not a file");
}
