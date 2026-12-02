use crate::lifecycle_support;

use std::fs;
use std::path::{Path, PathBuf};

use lifecycle_support::{expected_new_project, names, pcm16, Temp};
use purloom_app::lifecycle::{create_project, open_folder, project_file, project_folder};
use purloom_app::lifecycle::{FileDialogs, LifecycleError as E, ScriptedDialogs};
use purloom_app::lifecycle::{MEDIA_DIR, PROJECT_FILE};
use purloom_audio_io::import_wav;
use purloom_core::{open_project, required_reader, EdgeFadeMode, EdgeFades, Project};

fn assert_new_project(folder: &Path) -> Project {
    assert_eq!(names(folder), [PROJECT_FILE]);
    let opened = open_project(&project_file(folder)).unwrap();
    assert_eq!(opened.project, expected_new_project());
    opened.project
}

#[test]
fn the_names_are_fixed_and_the_importer_agrees() {
    assert_eq!((PROJECT_FILE, MEDIA_DIR), ("project.purloom", "media"));
    assert_eq!(project_file(Path::new("a")), Path::new("a/project.purloom"));
    for (file, folder) in [
        ("a/b/p.purloom", "a/b"),
        ("p.purloom", "."),
        ("/p", "/"),
        ("", "."),
    ] {
        assert_eq!(project_folder(Path::new(file)), Path::new(folder));
    }
    let temp = Temp::new("names");
    let source = temp.join("tone.wav");
    fs::write(&source, pcm16(64, 48_000, 1)).unwrap();
    let imported = import_wav(&temp.join("project"), &source).unwrap();
    assert_eq!(imported.rel_path, format!("{MEDIA_DIR}/tone.wav"));
}

#[test]
fn a_missing_folder_is_created_and_an_empty_one_is_used() {
    let temp = Temp::new("create");
    let missing = temp.join("one/two/three");
    let created = create_project(&missing).unwrap();
    assert_eq!(created, assert_new_project(&missing));
    let empty = temp.join("empty");
    fs::create_dir(&empty).unwrap();
    create_project(&empty).unwrap();
    assert_new_project(&empty);
}

#[test]
fn a_new_project_is_two_milliseconds_on_demand_in_memory_and_on_disk() {
    let temp = Temp::new("new-fades");
    let folder = temp.join("song");
    let created = create_project(&folder).unwrap();
    let wanted = EdgeFades {
        length_us: 2_000,
        mode: EdgeFadeMode::OnDemand,
    };
    assert_eq!(created.edge_fades(), wanted);
    assert_eq!(required_reader(&created), 7);
    assert_eq!(assert_new_project(&folder), created);
    let text = fs::read_to_string(project_file(&folder)).unwrap();
    assert!(
        text.contains("\"version\": 7,\n  \"min_reader\": 7,"),
        "{text}"
    );
    assert!(
        text.contains(
            "\"edge_fades\": {\n    \"length_us\": 2000,\n    \"mode\": \"on_demand\"\n  }"
        ),
        "{text}"
    );
}

#[test]
fn two_new_projects_in_different_folders_are_the_same_bytes() {
    let temp = Temp::new("same-bytes");
    let (first, second) = (temp.join("first"), temp.join("deeper/second"));
    create_project(&first).unwrap();
    create_project(&second).unwrap();
    assert_eq!(
        fs::read(project_file(&first)).unwrap(),
        fs::read(project_file(&second)).unwrap()
    );
}

#[test]
fn create_refuses_what_is_not_an_empty_folder_and_changes_nothing() {
    let temp = Temp::new("refused");
    let busy = temp.join("busy");
    fs::create_dir(&busy).unwrap();
    fs::write(busy.join(".hidden"), b"keep").unwrap();
    assert!(matches!(create_project(&busy), Err(E::NotEmpty(_))));
    assert_eq!(names(&busy), [".hidden"]);

    let file = temp.join("plain");
    fs::write(&file, b"data").unwrap();
    assert!(matches!(create_project(&file), Err(E::NotADirectory(_))));
    assert_eq!(fs::read(&file).unwrap(), b"data");

    let song = temp.join("song");
    create_project(&song).unwrap();
    let before = fs::read(project_file(&song)).unwrap();
    assert!(matches!(create_project(&song), Err(E::ProjectExists(_))));
    assert_eq!(fs::read(project_file(&song)).unwrap(), before);

    let odd = temp.join("odd");
    fs::create_dir_all(odd.join(PROJECT_FILE)).unwrap();
    assert!(matches!(create_project(&odd), Err(E::ProjectExists(_))));
}

#[test]
fn an_empty_path_is_refused_instead_of_meaning_the_current_folder() {
    let created = create_project(Path::new(""));
    let leaked = Path::new(PROJECT_FILE).exists();
    if leaked {
        fs::remove_file(PROJECT_FILE).unwrap();
    }
    assert!(
        !leaked,
        "a project file was written into the current folder"
    );
    assert!(matches!(created, Err(E::NotADirectory(_))));

    let temp = Temp::new("empty-open");
    create_project(temp.path()).unwrap();
    let home = std::env::current_dir().unwrap();
    std::env::set_current_dir(temp.path()).unwrap();
    let opened = open_folder(Path::new(""));
    std::env::set_current_dir(home).unwrap();
    assert!(matches!(opened, Err(E::NoProjectFile(_))), "{opened:?}");
}

#[test]
fn open_folder_returns_the_file_or_says_what_is_wrong() {
    let temp = Temp::new("open");
    let song = temp.join("song");
    create_project(&song).unwrap();
    assert_eq!(open_folder(&song).unwrap(), song.join(PROJECT_FILE));
    assert!(matches!(open_folder(temp.path()), Err(E::NoProjectFile(_))));
    assert!(matches!(
        open_folder(&temp.join("absent")),
        Err(E::NoProjectFile(_))
    ));
    let plain = temp.join("plain");
    fs::write(&plain, b"x").unwrap();
    assert!(matches!(open_folder(&plain), Err(E::NoProjectFile(_))));
    let odd = temp.join("odd");
    fs::create_dir_all(odd.join(PROJECT_FILE)).unwrap();
    assert!(matches!(open_folder(&odd), Err(E::NotARegularFile(path)) if path == odd));
}

#[test]
fn every_error_has_one_line_that_names_the_folder() {
    let folder = || PathBuf::from("/projects/bad\u{202E}name");
    let io = || std::io::Error::other("disk on fire");
    #[rustfmt::skip]
    let errors = [
        E::NotADirectory(folder()), E::LinkToFile(folder()), E::NotEmpty(folder()),
        E::ProjectExists(folder()), E::NoProjectFile(folder()),
        E::NotARegularFile(folder()), E::ParentOfMissing(folder()),
        E::Io { path: folder(), source: io() },
        E::Save { folder: folder(), source: purloom_core::Error::FileIsNewer { version: 2 } },
    ];
    let texts: Vec<String> = errors.iter().map(ToString::to_string).collect();
    let name = "bad\u{FFFD}name";
    assert_eq!(
        texts.join("\n"),
        format!(
            "\"{name}\" is not a folder\n\
             \"{name}\" is a link that does not lead to a folder\n\
             \"{name}\" is not empty; choose an empty folder\n\
             \"{name}\" already holds a project; open it instead\n\
             \"{name}\" holds no project.purloom file\n\
             the project.purloom in \"{name}\" is not a regular file\n\
             \"{name}\" cannot be created: \"..\" follows a folder that does not exist\n\
             cannot use \"{name}\": disk on fire\n\
             cannot save \"{name}\": the project file has newer format version 2; saving would discard data"
        )
    );
}

#[test]
fn scripted_dialogs_answer_in_order_then_cancel() {
    let mut scripted = ScriptedDialogs::default();
    scripted.queue_new_folder(Some(PathBuf::from("a")));
    scripted.queue_open_folder(Some(PathBuf::from("b")));
    scripted.queue_audio_files(vec![PathBuf::from("c"), PathBuf::from("d")]);
    let dialogs: &mut dyn FileDialogs = &mut scripted;
    assert_eq!(dialogs.pick_new_folder(), Some(PathBuf::from("a")));
    assert_eq!(dialogs.pick_open_folder(), Some(PathBuf::from("b")));
    assert_eq!(
        (dialogs.pick_new_folder(), dialogs.pick_open_folder()),
        (None, None)
    );
    assert_eq!(
        dialogs.pick_audio_files(),
        [PathBuf::from("c"), PathBuf::from("d")]
    );
    assert!(dialogs.pick_audio_files().is_empty());
}

#[cfg(unix)]
mod unix {
    use std::fs;
    use std::os::unix::fs::{symlink, PermissionsExt};
    use std::path::Path;
    use std::process::Command;

    use super::{assert_new_project, names, Temp};
    use purloom_app::lifecycle::{create_project, open_folder, project_file};
    use purloom_app::lifecycle::{LifecycleError as E, PROJECT_FILE};

    fn lock(path: &Path) -> bool {
        fs::set_permissions(path, fs::Permissions::from_mode(0o555)).unwrap();
        let writable = fs::write(path.join("probe"), b"x").is_ok();
        let _ = fs::remove_file(path.join("probe"));
        !writable
    }

    fn untouched(folder: &Path) {
        assert!(folder.is_dir(), "{folder:?} was removed");
        assert!(names(folder).is_empty(), "{:?}", names(folder));
    }

    #[test]
    fn a_link_to_a_file_is_refused_and_a_link_to_a_folder_is_used() {
        let temp = Temp::new("links");
        let file = temp.join("plain");
        fs::write(&file, b"data").unwrap();
        let (to_file, dangling) = (temp.join("to-file"), temp.join("dangling"));
        symlink(&file, &to_file).unwrap();
        symlink(temp.join("nowhere"), &dangling).unwrap();
        assert!(matches!(create_project(&to_file), Err(E::LinkToFile(_))));
        assert!(matches!(create_project(&dangling), Err(E::LinkToFile(_))));
        assert_eq!(fs::read(&file).unwrap(), b"data");
        let (target, through) = (temp.join("target"), temp.join("through"));
        fs::create_dir(&target).unwrap();
        symlink(&target, &through).unwrap();
        create_project(&through).unwrap();
        assert_new_project(&target);
        let linked = temp.join("linked");
        fs::create_dir(&linked).unwrap();
        symlink(project_file(&target), project_file(&linked)).unwrap();
        assert_eq!(open_folder(&linked).unwrap(), project_file(&linked));
    }

    #[test]
    fn a_failure_removes_only_what_the_call_made() {
        let temp = Temp::new("failures");
        let base = temp.join("base");
        fs::create_dir(&base).unwrap();
        let too_long = base.join("made").join("deeper").join("n".repeat(300));
        assert!(matches!(create_project(&too_long), Err(E::Io { .. })));
        untouched(&base);

        let parent = temp.join("locked-parent");
        fs::create_dir(&parent).unwrap();
        if lock(&parent) {
            assert!(matches!(
                create_project(&parent.join("new/child")),
                Err(E::Io { .. })
            ));
            untouched(&parent);
        }
        let folder = temp.join("locked-folder");
        fs::create_dir(&folder).unwrap();
        if lock(&folder) {
            let error = create_project(&folder).err().unwrap();
            assert!(matches!(error, E::Save { .. }), "{error:?}");
            assert!(error
                .to_string()
                .starts_with("cannot save \"locked-folder\":"));
            untouched(&folder);
        }
    }

    #[test]
    fn a_parent_segment_is_refused_after_a_missing_folder_and_resolved_after_an_existing_one() {
        let temp = Temp::new("dotdot");
        let song = temp.join("song");
        create_project(&song).unwrap();
        let kept = fs::read(project_file(&song)).unwrap();
        let busy = temp.join("busy");
        fs::create_dir(&busy).unwrap();
        fs::write(busy.join(".hidden"), b"keep").unwrap();
        for base in [&song, &busy] {
            let folders = [
                base.join("new").join(".."),
                base.join("new").join("..").join("child"),
            ];
            for folder in folders {
                let error = create_project(&folder).err().unwrap();
                assert!(matches!(error, E::ParentOfMissing(_)), "{error:?}");
            }
        }
        let through = song.join("..");
        let full = create_project(&through.join("busy")).err().unwrap();
        assert!(matches!(full, E::NotEmpty(_)), "{full:?}");
        let held = create_project(&through.join("song")).err().unwrap();
        assert!(matches!(held, E::ProjectExists(_)), "{held:?}");
        create_project(&through.join("fresh")).unwrap();
        assert_new_project(&temp.join("fresh"));
        assert_eq!(fs::read(project_file(&song)).unwrap(), kept);
        assert_eq!(names(&song), [PROJECT_FILE]);
        assert_eq!(names(&busy), [".hidden"]);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_save_that_fails_after_the_folders_were_made_removes_all_of_them() {
        let limit = if cfg!(target_os = "macos") {
            1_023
        } else {
            4_095
        };
        let temp = Temp::new("deep");
        let mut folder = fs::canonicalize(temp.path()).unwrap().join("a");
        while folder.as_os_str().len() < limit {
            let room = limit - folder.as_os_str().len() - 1;
            folder.push("d".repeat(if room > 201 { 200 } else { room }));
        }
        let error = create_project(&folder).err().unwrap();
        assert!(matches!(error, E::Save { .. }), "{error:?}");
        untouched(temp.path());
    }

    #[test]
    fn a_fifo_named_like_the_project_file_is_refused_without_blocking() {
        let temp = Temp::new("fifo");
        let made = Command::new("mkfifo")
            .arg(temp.join("project.purloom"))
            .status();
        assert!(made.unwrap().success());
        assert!(matches!(
            open_folder(temp.path()),
            Err(E::NotARegularFile(_))
        ));
    }
}
