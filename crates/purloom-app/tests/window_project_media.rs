mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use lifecycle_support::pcm16;
use purloom_app::studio::{BrowserEntry, BrowserId};
use purloom_app::Dialog;
use purloom_core::{open_project, AssetId, AssetStatus, Project};
use purloom_gfx::Point;
use purloom_ui::Key;
use window_rig::{path_in, primary, Window};

const PROJECT_MEDIA_ROW: f32 = 180.0;
const ARRANGEMENT_IMPORT_ROW: f32 = 132.0;
const SAMPLE_NAME: &str = "field-take.wav";
const MEDIA_PATH: &str = "media/field-take.wav";

fn write_source(window: &Window, location: &str, bytes: &[u8]) -> PathBuf {
    let path = path_in(window, location);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, bytes).unwrap();
    path
}

fn media_files(folder: &Path) -> Vec<PathBuf> {
    match fs::read_dir(folder.join("media")) {
        Ok(entries) => {
            let mut paths: Vec<_> = entries.map(|entry| entry.unwrap().path()).collect();
            paths.sort();
            paths
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Vec::new(),
        Err(error) => panic!("cannot list project media: {error}"),
    }
}

fn pick_audio(window: &mut Window, menu_row: f32, source: &Path) {
    window.menu_item(24.0, menu_row);
    assert_eq!(window.wb().dialog(), Dialog::Chooser);
    window.chooser_goto(source.parent().unwrap());
    window.chooser_row(0);
}

fn filter_browser(window: &mut Window, query: &str) {
    assert!(window.wb().run_menu_item("View", "Browser"));
    window.frame(&[]);
    let browser = window.layout().browser;
    assert!(browser.width > 0.0);
    window.click(Point::new(browser.x + 60.0, browser.y + 48.0));
    window.text(query);
    window.frame(&[]);
}

fn assert_sample(window: &mut Window, id: AssetId) {
    assert_eq!(
        window.wb().browser_entries(),
        [BrowserEntry {
            id: BrowserId::Asset(id),
            name: SAMPLE_NAME.to_owned(),
            detail: MEDIA_PATH.to_owned(),
            status: Some(AssetStatus::Ok),
        }]
    );
}

fn assert_empty_arrangement(project: &Project) {
    assert!(project.tracks().is_empty());
    assert!(project.clips().is_empty());
    assert!(project.note_clips().is_empty());
}

#[test]
fn file_menu_adds_project_media_that_survives_undo_redo_and_reopen() {
    let mut window = Window::new("project-media");
    window.create_project("Song");
    let folder = path_in(&window, "Song");
    let bytes = pcm16(480, 48_000, 1);
    let source = write_source(&window, "private/field-take.wav", &bytes);
    window.audio_ready();

    pick_audio(&mut window, PROJECT_MEDIA_ROW, &source);
    window.chooser_confirm();
    window.settle();
    assert_eq!(window.wb().dialog(), Dialog::None);
    let project = window.wb().project();
    assert_empty_arrangement(project);
    assert_eq!(project.assets().len(), 1);
    let asset = project.assets().values().next().unwrap().clone();
    assert_eq!(asset.rel_path, MEDIA_PATH);
    let copy = folder.join(&asset.rel_path);
    assert_eq!(media_files(&folder).as_slice(), std::slice::from_ref(&copy));
    assert_eq!(fs::read(&copy).unwrap(), bytes);
    assert_eq!(fs::read(&source).unwrap(), bytes);
    assert!(!window.wb().studio().audio().unwrap().playing);
    assert_eq!(window.wb().history().undo_len(), 1);

    filter_browser(&mut window, " FIELD-TAKE ");
    assert_sample(&mut window, asset.id);
    assert!(window.wb().run_menu_item("Edit", "Undo"));
    window.frame(&[]);
    assert!(window.wb().project().assets().is_empty());
    assert!(window.wb().browser_entries().is_empty());
    assert_eq!(window.wb().history().undo_len(), 0);
    assert_eq!(window.wb().history().redo_len(), 1);
    assert_eq!(fs::read(&copy).unwrap(), bytes);
    assert!(window.wb().run_menu_item("Edit", "Redo"));
    window.frame(&[]);
    assert_eq!(window.wb().project().assets().get(&asset.id), Some(&asset));
    assert_empty_arrangement(window.wb().project());
    assert_sample(&mut window, asset.id);

    assert!(window.wb().run_menu_item("File", "Save"));
    window.settle();
    assert!(!window.wb().studio().is_dirty());
    fs::rename(&source, source.with_extension("offline")).unwrap();
    assert!(!source.exists());
    let saved = open_project(&folder.join("project.purloom")).unwrap();
    assert_empty_arrangement(&saved.project);
    assert_eq!(saved.project.assets().get(&asset.id), Some(&asset));
    assert_eq!(saved.asset_statuses.get(&asset.id), Some(&AssetStatus::Ok));

    let mut reopened = Window::new("project-media-reopened");
    reopened.wb().set_start_directory(folder.clone());
    reopened.key(Key::O, primary());
    assert_eq!(reopened.wb().dialog(), Dialog::Chooser);
    reopened.plain(Key::Enter);
    reopened.settle();
    assert_eq!(reopened.wb().folder(), folder.as_path());
    assert!(reopened.wb().project() == &saved.project);
    assert_eq!(fs::read(&copy).unwrap(), bytes);
    filter_browser(&mut reopened, " FIELD-TAKE ");
    assert_sample(&mut reopened, asset.id);
}

#[test]
fn cancelled_and_bad_wavs_leave_project_media_and_history_intact() {
    let mut window = Window::new("project-media-refused");
    window.create_project("Song");
    let folder = path_in(&window, "Song");
    let bytes = pcm16(480, 48_000, 2);
    let source = write_source(&window, "private/field-take.wav", &bytes);
    let bad = write_source(&window, "broken/broken.wav", b"invalid WAV");
    window.add_track("Earlier edit");
    assert!(window.wb().undo().changed);
    let before = window.wb().project().snapshot();

    for (file, confirm) in [(&source, false), (&bad, true)] {
        pick_audio(&mut window, PROJECT_MEDIA_ROW, file);
        if confirm {
            window.chooser_confirm();
            window.settle();
            let (title, lines) = window.wb().report().expect("a failure report");
            assert_eq!(title, "Nothing was imported");
            assert!(lines.iter().any(|line| line.contains("broken.wav")));
            window.plain(Key::Enter);
        } else {
            window.plain(Key::Escape);
            assert_eq!(
                window.wb().status_message().as_deref(),
                Some("Project media import cancelled.")
            );
            assert_eq!(window.wb().studio().jobs().importing, 0);
            window.settle();
        }
        assert_eq!(window.wb().dialog(), Dialog::None);
        assert!(window.wb().project() == &before);
        assert_eq!(window.wb().history().undo_len(), 0);
        assert_eq!(window.wb().history().redo_len(), 1);
        assert!(media_files(&folder).is_empty());
    }
    assert_eq!(fs::read(&source).unwrap(), bytes);
    assert_eq!(fs::read(&bad).unwrap(), b"invalid WAV");

    pick_audio(&mut window, ARRANGEMENT_IMPORT_ROW, &source);
    window.chooser_confirm();
    window.settle();
    let project = window.wb().project();
    assert_eq!(project.tracks().len(), 1);
    assert_eq!(project.clips().len(), 1);
    assert_eq!(project.assets().len(), 1);
    let clip = project.clips().values().next().unwrap();
    assert_eq!(clip.track, project.tracks()[0].id);
    assert_eq!(project.assets()[&clip.asset].rel_path, MEDIA_PATH);
}

#[test]
fn project_media_requires_an_open_project_with_no_replacement_pending() {
    let mut other = Window::new("project-media-open-target");
    other.create_project("Target");
    let folder = path_in(&other, "Target");
    let mut window = Window::new("project-media-closed");
    window.menu_item(24.0, PROJECT_MEDIA_ROW);
    assert_eq!(window.wb().dialog(), Dialog::None);
    window.plain(Key::Escape);

    window.create_project("Song");
    window.wb().open_in_background(folder.clone());
    assert!(window.wb().studio().jobs().opening);
    window.menu_item(24.0, PROJECT_MEDIA_ROW);
    assert_eq!(window.wb().dialog(), Dialog::None);
    window.plain(Key::Escape);
    window.settle();
    assert_eq!(window.wb().folder(), folder.as_path());
}

#[test]
fn a_late_chooser_confirmation_cannot_import_into_a_replacement_project() {
    let mut window = Window::new("project-media-stale");
    window.create_project("Original");
    let original = path_in(&window, "Original");
    let bytes = pcm16(480, 48_000, 3);
    let source = write_source(&window, "private/field-take.wav", &bytes);

    let mut other = Window::new("project-media-stale-target");
    other.create_project("Replacement");
    other.add_track("Original contents of replacement");
    other.key(Key::S, primary());
    other.settle();
    let replacement = path_in(&other, "Replacement");
    let before = other.wb().project().snapshot();

    pick_audio(&mut window, PROJECT_MEDIA_ROW, &source);
    let generation = window.wb().studio().generation();
    window.wb().open_in_background(replacement.clone());
    window.settle();
    assert_ne!(window.wb().studio().generation(), generation);
    assert_eq!(window.wb().folder(), replacement.as_path());
    assert_eq!(window.wb().dialog(), Dialog::Chooser);

    window.chooser_confirm();
    assert_eq!(window.wb().dialog(), Dialog::None);
    assert_eq!(window.wb().studio().jobs().importing, 0);
    assert_eq!(
        window.wb().status_message().as_deref(),
        Some("the project changed before audio could be imported")
    );
    window.settle();
    assert!(window.wb().project() == &before);
    assert_eq!(window.wb().history().undo_len(), 0);
    assert_eq!(window.wb().history().redo_len(), 0);
    assert!(!window.wb().studio().is_dirty());
    assert!(media_files(&replacement).is_empty());
    assert!(media_files(&original).is_empty());
    assert!(
        open_project(&replacement.join("project.purloom"))
            .unwrap()
            .project
            == before
    );
    assert_eq!(fs::read(&source).unwrap(), bytes);
}
