mod common;
#[path = "common/frozen.rs"]
mod frozen;
#[path = "common/open.rs"]
mod open;

use frozen::Frozen;
use open::open_from_string;

use purloom_core::{save_to_string, Error, InvariantViolation, Project};
use serde_json::{json, Value};

fn component(length: usize) -> String {
    "a".repeat(length)
}

fn path_of(lengths: &[usize]) -> String {
    lengths
        .iter()
        .map(|length| component(*length))
        .collect::<Vec<_>>()
        .join("/")
}

const INVALID_PATHS: &[&str] = &[
    "",
    "/etc/passwd",
    "C:\\x",
    "C:/x",
    "C:x",
    "z:relative.wav",
    "\\\\server\\share\\a.wav",
    "\\a.wav",
    "audio\\a.wav",
    ".",
    "..",
    "./a.wav",
    "../a.wav",
    "audio/./a.wav",
    "audio/../a.wav",
    "audio/.",
    "audio/..",
    "a//b",
    "audio/",
    "audio/a\0.wav",
    "audio/take:one.wav",
    "a.wav:stream",
    "a.wav::$DATA",
    "audio/a.wav:Zone.Identifier",
    ":",
    "a:",
    "CON",
    "con",
    "Con.txt",
    "audio/PRN",
    "audio/aux.wav",
    "NUL.tar.gz",
    "nul",
    "COM0",
    "COM1",
    "com9.wav",
    "LPT0",
    "lpt1",
    "LPT9.txt",
    "COM\u{b9}",
    "COM\u{b2}.wav",
    "COM\u{b3}",
    "LPT\u{b9}",
    "LPT\u{b2}",
    "LPT\u{b3}.wav",
    "CON .txt",
    "audio/con/a.wav",
    "a.",
    "a ",
    "a.wav.",
    "a.wav ",
    "audio/dir./a.wav",
    "audio/dir /a.wav",
    "...",
    "audio/... /a.wav",
    "a<b.wav",
    "a>b.wav",
    "a\"b.wav",
    "a|b.wav",
    "a?b.wav",
    "a*b.wav",
    "<a.wav",
    "a.wav>",
    "audio/*.wav",
    "audio/what?.wav",
    "audio/<dir>/a.wav",
    "audio/\"quoted\"/a.wav",
    "tab\there.wav",
    "new\nline.wav",
    "carriage\rreturn.wav",
    "bell\u{7}.wav",
    "escape\u{1b}[0m.wav",
    "\u{1}a.wav",
    "a\u{1f}.wav",
    "audio/\u{1f}/a.wav",
];

#[test]
fn add_rejects_unsafe_asset_paths_without_mutation() {
    let mut project = Project::new();
    project.add_track("Existing").unwrap();
    let before = Frozen::of(&project);
    for path in INVALID_PATHS {
        assert!(
            matches!(
                project.add_asset(*path, "a".repeat(64), 1, 48_000, 100),
                Err(Error::InvariantViolation(InvariantViolation::AssetPath))
            ),
            "accepted {path:?}"
        );
        before.assert_unchanged(&project);
    }
}

#[test]
fn load_rejects_unsafe_asset_paths_without_mutating_source_project() {
    let mut project = Project::new();
    project
        .add_asset("audio/a.wav", "a".repeat(64), 1, 48_000, 100)
        .unwrap();
    let before = Frozen::of(&project);
    let saved = save_to_string(&project);
    let mut value: Value = serde_json::from_str(&saved).unwrap();
    for path in INVALID_PATHS {
        value["assets"][0]["rel_path"] = json!(path);
        assert!(
            matches!(
                open_from_string(&serde_json::to_string(&value).unwrap()),
                Err(Error::InvariantViolation(InvariantViolation::AssetPath))
            ),
            "accepted {path:?}"
        );
        before.assert_unchanged(&project);
        assert_eq!(save_to_string(&project), saved);
    }
}

#[test]
fn valid_relative_paths_round_trip() {
    for path in [
        "a.wav",
        "audio/takes/a.wav",
        "音频/录音.wav",
        "audio/take one (2).wav",
        "audio/.hidden",
        " leading.wav",
        "a.b.c.wav",
        "CONSOLE.wav",
        "NULL.wav",
        "AUXILIARY",
        "PRNT.wav",
        "COM10.wav",
        "COM.wav",
        "LPT.wav",
        "CON_.wav",
        "audio/conx/a.wav",
        "COM\u{b9}x",
    ] {
        let mut project = Project::new();
        let id = project
            .add_asset(path, "a".repeat(64), 1, 48_000, 100)
            .unwrap();
        let loaded = open_from_string(&save_to_string(&project)).unwrap();
        assert_eq!(loaded.assets()[&id].rel_path, path);
        assert_eq!(loaded, project);
    }
}

#[test]
fn component_and_total_length_limits_accept_the_boundary_and_reject_one_more() {
    let mut project = Project::new();
    for (valid, invalid) in [
        (path_of(&[255]), path_of(&[256])),
        (path_of(&[1, 255]), path_of(&[1, 256])),
        (
            path_of(&[255, 255, 255, 254, 1]),
            path_of(&[255, 255, 255, 255, 1]),
        ),
        ("音".repeat(85), "音".repeat(86)),
    ] {
        assert!(project
            .add_asset(&valid, "a".repeat(64), 1, 48_000, 100)
            .is_ok());
        let before = Frozen::of(&project);
        assert!(matches!(
            project.add_asset(&invalid, "a".repeat(64), 1, 48_000, 100),
            Err(Error::InvariantViolation(InvariantViolation::AssetPath))
        ));
        before.assert_unchanged(&project);
    }
    assert_eq!(path_of(&[255, 255, 255, 254, 1]).len(), 1_024);
    assert_eq!(path_of(&[255, 255, 255, 255, 1]).len(), 1_025);
    assert_eq!("音".repeat(85).len(), 255);
}

#[test]
fn long_paths_survive_a_save_and_load_and_over_long_ones_are_rejected_on_load() {
    let longest = path_of(&[255, 255, 255, 254, 1]);
    let mut project = Project::new();
    project
        .add_asset(&longest, "a".repeat(64), 1, 48_000, 100)
        .unwrap();
    let saved = save_to_string(&project);
    assert_eq!(open_from_string(&saved).unwrap(), project);
    let mut value: Value = serde_json::from_str(&saved).unwrap();
    value["assets"][0]["rel_path"] = json!(path_of(&[255, 255, 255, 255, 1]));
    assert!(matches!(
        open_from_string(&serde_json::to_string(&value).unwrap()),
        Err(Error::InvariantViolation(InvariantViolation::AssetPath))
    ));
}

#[test]
fn paths_that_differ_only_by_case_are_duplicates_on_add_without_mutation() {
    for (first, second) in [
        ("audio/a.wav", "audio/a.wav"),
        ("audio/a.wav", "Audio/A.WAV"),
        ("Audio/Take.wav", "audio/take.WAV"),
        ("Ä.wav", "ä.wav"),
        ("音频/Z.wav", "音频/z.wav"),
    ] {
        let mut project = Project::new();
        project
            .add_asset(first, "a".repeat(64), 1, 48_000, 100)
            .unwrap();
        let before = Frozen::of(&project);
        assert!(
            matches!(
                project.add_asset(second, "b".repeat(64), 1, 48_000, 100),
                Err(Error::InvariantViolation(
                    InvariantViolation::AssetPathDuplicate
                ))
            ),
            "{first:?} and {second:?}"
        );
        before.assert_unchanged(&project);
    }
}

#[test]
fn different_paths_are_not_duplicates_and_a_removed_path_can_be_added_again() {
    let mut project = Project::new();
    let first = project
        .add_asset("audio/a.wav", "a".repeat(64), 1, 48_000, 100)
        .unwrap();
    for other in [
        "audio/a.wav2",
        "audio/a.wa",
        "audio2/a.wav",
        "a.wav",
        "audio/aa.wav",
    ] {
        project
            .add_asset(other, "b".repeat(64), 1, 48_000, 100)
            .unwrap();
    }
    project
        .apply(purloom_core::Command::RemoveAsset { id: first })
        .unwrap();
    let again = project
        .add_asset("AUDIO/A.WAV", "c".repeat(64), 1, 48_000, 100)
        .unwrap();
    assert_eq!(project.assets()[&again].rel_path, "AUDIO/A.WAV");
}

#[test]
fn load_rejects_case_insensitive_duplicate_paths() {
    let mut project = Project::new();
    project
        .add_asset("audio/a.wav", "a".repeat(64), 1, 48_000, 100)
        .unwrap();
    project
        .add_asset("audio/b.wav", "b".repeat(64), 1, 48_000, 100)
        .unwrap();
    let saved = save_to_string(&project);
    for second in ["audio/a.wav", "AUDIO/A.WAV"] {
        let mut value: Value = serde_json::from_str(&saved).unwrap();
        value["assets"][1]["rel_path"] = json!(second);
        assert!(matches!(
            open_from_string(&serde_json::to_string(&value).unwrap()),
            Err(Error::InvariantViolation(
                InvariantViolation::AssetPathDuplicate
            ))
        ));
    }
}

#[test]
fn restoring_a_removed_asset_cannot_collide_with_a_later_path() {
    let mut project = Project::new();
    let first = project
        .add_asset("audio/a.wav", "a".repeat(64), 1, 48_000, 100)
        .unwrap();
    let removed = project
        .apply(purloom_core::Command::RemoveAsset { id: first })
        .unwrap();
    project
        .add_asset("Audio/A.wav", "b".repeat(64), 1, 48_000, 100)
        .unwrap();
    let before = Frozen::of(&project);
    assert!(matches!(
        removed.undo(&mut project),
        Err(Error::InvariantViolation(
            InvariantViolation::AssetPathDuplicate
        ))
    ));
    before.assert_unchanged(&project);
}

fn accepted(path: &str) -> bool {
    Project::new()
        .add_asset(path, "a".repeat(64), 1, 48_000, 100)
        .is_ok()
}

#[test]
fn every_ascii_character_inside_a_name_is_classified_by_the_windows_rules() {
    let forbidden = ['"', '*', ':', '<', '>', '?', '\\', '|'];
    for code in 0_u8..=0x7f {
        let character = char::from(code);
        if character == '/' {
            continue;
        }
        let rejected = character.is_ascii_control() || forbidden.contains(&character);
        let at_end_is_rejected = rejected || matches!(character, '.' | ' ');
        assert_eq!(
            accepted(&format!("a{character}b.wav")),
            !rejected,
            "inside a name: U+{code:04X}"
        );
        assert_eq!(
            accepted(&format!("{character}ab.wav")),
            !rejected,
            "at the start of a name: U+{code:04X}"
        );
        assert_eq!(
            accepted(&format!("ab{character}")),
            !at_end_is_rejected,
            "at the end of a name: U+{code:04X}"
        );
        assert_eq!(
            accepted(&format!("dir{character}x/a.wav")),
            !rejected,
            "inside a directory name: U+{code:04X}"
        );
    }
}

#[test]
fn controls_are_rejected_and_characters_around_them_stay_valid() {
    for character in [
        ' ',
        '!',
        '#',
        '$',
        '%',
        '&',
        '\'',
        '(',
        ')',
        '+',
        ',',
        ';',
        '=',
        '@',
        '[',
        ']',
        '^',
        '_',
        '`',
        '{',
        '}',
        '~',
        '\u{a0}',
        'é',
        '音',
        '\u{1f600}',
    ] {
        assert!(
            accepted(&format!("a{character}b.wav")),
            "U+{:04X}",
            character as u32
        );
    }
    for character in [
        '\u{0}', '\u{1}', '\u{1f}', '\u{7f}', '\u{80}', '\u{85}', '\u{9f}',
    ] {
        assert!(
            !accepted(&format!("a{character}b.wav")),
            "U+{:04X}",
            character as u32
        );
    }
    assert!(accepted("a b.wav"));
    assert!(accepted("my take (2) [final] #3 & more.wav"));
}

#[test]
fn control_characters_in_a_file_are_rejected_even_when_json_escapes_them() {
    let mut project = Project::new();
    project
        .add_asset("audio/a.wav", "a".repeat(64), 1, 48_000, 100)
        .unwrap();
    let saved = save_to_string(&project);
    for escaped in [
        "\\u0000", "\\u0001", "\\u001f", "\\u007f", "\\u0085", "\\u009f", "\\n", "\\t",
    ] {
        let text = saved.replace("audio/a.wav", &format!("audio/a{escaped}.wav"));
        assert!(matches!(
            open_from_string(&text),
            Err(Error::InvariantViolation(InvariantViolation::AssetPath))
        ));
    }
    for allowed in ["\\u0020", "\\u00a0", "\\u00e9"] {
        let text = saved.replace("audio/a.wav", &format!("audio/a{allowed}.wav"));
        assert!(open_from_string(&text).is_ok(), "{allowed}");
    }
}
