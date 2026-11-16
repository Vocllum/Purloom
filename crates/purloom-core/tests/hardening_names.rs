mod common;

use common::TestDirectory;
use purloom_core::{
    open_project, save_to_string, validate_project, validate_track_name, Command, Error, History,
    InvariantViolation, Project, TrackId,
};
use serde_json::Value;

const DIRECTION_AND_ZERO_WIDTH: [u32; 16] = [
    0x061C, 0x200B, 0x200C, 0x200D, 0x200E, 0x200F, 0x202A, 0x202B, 0x202C, 0x202D, 0x202E, 0x2066,
    0x2067, 0x2068, 0x2069, 0xFEFF,
];

const WHITE_SPACE: [u32; 19] = [
    0x20, 0xA0, 0x1680, 0x2000, 0x2001, 0x2002, 0x2003, 0x2004, 0x2005, 0x2006, 0x2007, 0x2008,
    0x2009, 0x200A, 0x2028, 0x2029, 0x202F, 0x205F, 0x3000,
];

fn is_refused(name: &str) -> bool {
    matches!(
        validate_track_name(name),
        Err(Error::InvariantViolation(InvariantViolation::TrackName))
    )
}

fn character(code: u32) -> char {
    char::from_u32(code).expect("a Unicode scalar value")
}

fn embedded(code: u32) -> String {
    format!("a{}b", character(code))
}

fn bad_names() -> Vec<String> {
    let mut names: Vec<String> = ["", " ", "\t", "a\nb", "\u{3000}\u{2003}"]
        .map(str::to_owned)
        .into();
    names.push("x".repeat(129));
    names.extend([0x0, 0x7F, 0x85, 0x200B, 0x202E, 0xFEFF].map(embedded));
    names
}

fn fixture() -> (Project, TrackId) {
    let mut project = Project::new();
    let track = project.add_track("Main").unwrap();
    project.add_track("Second").unwrap();
    (project, track)
}

#[test]
fn ordinary_names_in_every_script_are_accepted() {
    let accepted = [
        "x",
        "Audio 1",
        "  padded  ",
        "Quote \"d\"",
        "back\\slash",
        "音轨 一",
        "ギター",
        "기타",
        "Бас",
        "גיטרה",
        "🎵",
        "🎹 Keys",
        "❤\u{FE0F}",
        "e\u{0301}",
        "a\u{0308}\u{0323}",
        "क्षि",
        "a\u{00A0}b",
        "a\u{3000}b",
        "a\u{2029}b",
        "a\u{2065}b",
        "a\u{E000}b",
        "a\u{FFFF}b",
        "soft\u{00AD}hyphen",
        "a\u{2060}b",
        "a\u{180E}b",
        "a\u{0600}b",
        "🏴\u{E0067}\u{E0062}\u{E0065}\u{E006E}\u{E0067}\u{E007F}",
    ];
    for name in accepted {
        assert!(validate_track_name(name).is_ok(), "{name:?}");
    }
}

#[test]
fn blank_control_direction_and_zero_width_names_are_refused() {
    let refused = [
        "",
        " ",
        "     ",
        "\u{00A0}",
        "\u{3000}\u{2003}",
        "\u{2028}",
        "\t",
        "a\tb",
        "a\nb",
        "a\r\nb",
        "\u{202E}gnp.exe",
        "\u{FEFF}Lead",
        "a\u{200B}b",
        "a\u{200D}b",
        "a\u{2066}b",
    ];
    for name in refused {
        assert!(is_refused(name), "{name:?}");
    }
}

#[test]
fn the_limit_counts_scalar_values_not_bytes_or_grapheme_clusters() {
    for unit in ["a", "ß", "音", "🎵"] {
        assert!(
            validate_track_name(&unit.repeat(128)).is_ok(),
            "{unit} x128"
        );
        assert!(is_refused(&unit.repeat(129)), "{unit} x129");
    }
    let marked = |marks: usize| format!("e{}", "\u{0301}".repeat(marks));
    assert!(validate_track_name(&marked(127)).is_ok());
    assert!(is_refused(&marked(128)));
    assert!(is_refused(&"a".repeat(10_000_000)));
}

#[test]
fn exactly_the_control_and_the_direction_and_zero_width_scalar_values_are_refused() {
    let mut name = String::new();
    let mut refused = 0;
    for code in 0..=0x10FFFF_u32 {
        let Some(scalar) = char::from_u32(code) else {
            continue;
        };
        name.clear();
        name.push(scalar);
        name.push('x');
        let expected = scalar.is_control() || DIRECTION_AND_ZERO_WIDTH.contains(&code);
        assert_eq!(is_refused(&name), expected, "U+{code:04X}");
        refused += usize::from(expected);
    }
    assert_eq!(refused, 65 + 16);
}

#[test]
fn a_blank_name_needs_one_visible_character_and_is_not_trimmed() {
    for code in WHITE_SPACE {
        let space = character(code).to_string();
        assert!(is_refused(&space), "U+{code:04X}");
        assert!(is_refused(&space.repeat(5)), "U+{code:04X} x5");
        assert!(
            validate_track_name(&format!("{space}a{space}")).is_ok(),
            "U+{code:04X}"
        );
    }
}

#[test]
fn every_entry_point_refuses_a_bad_name_and_changes_nothing() {
    for bad in bad_names() {
        let (mut project, track) = fixture();
        let before = project.snapshot();
        let mut history = History::new();
        assert!(project.add_track(bad.clone()).is_err());
        assert_eq!(project, before);
        let commands = [
            Command::AddTrack { name: bad.clone() },
            Command::RenameTrack {
                id: track,
                name: bad.clone(),
            },
            Command::Batch(vec![
                Command::AddTrack {
                    name: "Fine".into(),
                },
                Command::RenameTrack {
                    id: track,
                    name: "Also fine".into(),
                },
                Command::RenameTrack {
                    id: track,
                    name: bad.clone(),
                },
            ]),
        ];
        for command in commands {
            let refusal = project.apply(command.clone()).unwrap_err();
            assert!(
                matches!(
                    refusal,
                    Error::InvariantViolation(InvariantViolation::TrackName)
                ),
                "{bad:?}: {refusal:?}"
            );
            assert!(history.do_(&mut project, command).is_err());
            assert_eq!(project, before, "{bad:?}");
            validate_project(&project).unwrap();
            assert_eq!((history.undo_len(), history.redo_len()), (0, 0));
        }
    }
}

#[test]
fn a_good_rename_still_applies_and_undoes() {
    let (mut project, track) = fixture();
    let before = project.snapshot();
    let mut history = History::new();
    let name = "音轨 🎵".to_owned();
    history
        .do_(
            &mut project,
            Command::RenameTrack {
                id: track,
                name: name.clone(),
            },
        )
        .unwrap();
    assert_eq!(project.tracks()[0].name, name);
    history.undo(&mut project).unwrap();
    assert_eq!(project.tracks(), before.tracks());
}

#[test]
fn a_bad_name_is_reported_before_a_missing_track() {
    let (mut project, _) = fixture();
    let before = project.snapshot();
    let missing = TrackId(u64::MAX);
    for bad in bad_names() {
        let refusal = project
            .apply(Command::RenameTrack {
                id: missing,
                name: bad.clone(),
            })
            .unwrap_err();
        assert!(
            matches!(
                refusal,
                Error::InvariantViolation(InvariantViolation::TrackName)
            ),
            "{bad:?}: {refusal:?}"
        );
    }
    let refusal = project
        .apply(Command::RenameTrack {
            id: missing,
            name: "Fine".into(),
        })
        .unwrap_err();
    assert!(matches!(refusal, Error::MissingTrack(id) if id == missing));
    assert_eq!(project, before);
}

#[test]
fn loading_refuses_a_bad_track_name_and_accepts_the_good_one() {
    let directory = TestDirectory::new();
    let (project, _) = fixture();
    let saved: Value = serde_json::from_str(&save_to_string(&project)).unwrap();
    let load = |name: &str| {
        let mut file = saved.clone();
        file["tracks"][1]["name"] = Value::String(name.to_owned());
        let path = directory.path().join("p.purloom");
        std::fs::write(&path, serde_json::to_string_pretty(&file).unwrap()).unwrap();
        open_project(&path)
    };
    for bad in bad_names() {
        let error = load(&bad).unwrap_err();
        assert!(
            matches!(
                error,
                Error::InvariantViolation(InvariantViolation::TrackName)
            ),
            "{bad:?}: {error:?}"
        );
    }
    let loaded = load(&"音".repeat(128)).unwrap().project;
    assert_eq!(loaded.tracks()[1].name.chars().count(), 128);
}

fn editor_commits(typed: &str) -> Option<&str> {
    let name = typed.trim();
    let hostile = |c: char| {
        c.is_control()
            || matches!(
                c,
                '\u{061C}'
                    | '\u{200B}'..='\u{200F}'
                    | '\u{2029}'
                    | '\u{202A}'..='\u{202E}'
                    | '\u{2066}'..='\u{2069}'
                    | '\u{FEFF}'
            )
    };
    (!name.is_empty() && name.chars().nth(128).is_none() && !name.chars().any(hostile))
        .then_some(name)
}

#[test]
fn every_name_the_editor_can_commit_is_accepted() {
    let mut committed = 0;
    let mut accepted_but_not_committed = Vec::new();
    for code in 0..=0x10FFFF_u32 {
        let Some(scalar) = char::from_u32(code) else {
            continue;
        };
        let typed = format!("a{scalar}b");
        let core_accepts = validate_track_name(&typed).is_ok();
        if editor_commits(&typed).is_some() {
            assert!(core_accepts, "U+{code:04X}");
            committed += 1;
        } else if core_accepts {
            accepted_but_not_committed.push(code);
        }
    }
    assert_eq!(committed, 1_112_064 - 82);
    assert_eq!(accepted_but_not_committed, [0x2029]);
}

#[test]
fn the_editor_commits_trimmed_names_up_to_the_limit_and_core_accepts_them() {
    let typed = [
        "a".to_owned(),
        "  Lead  ".to_owned(),
        "a \u{3000}b".to_owned(),
        "x".repeat(128),
        "音".repeat(128),
        format!("  {}  ", "🎵".repeat(128)),
    ];
    for typed in typed {
        let name = editor_commits(&typed).expect("the editor commits it");
        assert!(validate_track_name(name).is_ok(), "{typed:?}");
    }
    assert!(editor_commits(&"x".repeat(129)).is_none());
    assert!(is_refused(&"x".repeat(129)));
}

#[test]
fn core_stores_a_name_as_given_and_counts_the_padding() {
    let (mut project, track) = fixture();
    let padded = "\u{3000} Lead \u{A0}";
    let added = project.add_track(padded).unwrap();
    let named = |project: &Project, id: TrackId| {
        project
            .tracks()
            .iter()
            .find(|candidate| candidate.id == id)
            .map(|candidate| candidate.name.clone())
    };
    assert_eq!(named(&project, added).as_deref(), Some(padded));
    let renamed = "  Rhythm  ";
    project
        .apply(Command::RenameTrack {
            id: track,
            name: renamed.into(),
        })
        .unwrap();
    assert_eq!(named(&project, track).as_deref(), Some(renamed));
    let full = format!(" {}", "x".repeat(127));
    assert!(project.add_track(full.clone()).is_ok());
    assert!(project.add_track(format!("{full}x")).is_err());
}
