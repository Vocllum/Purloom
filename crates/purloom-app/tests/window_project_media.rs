mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use lifecycle_support::{expected_new_project, pcm16};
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
    window.click(Point::new(browser.x + 60.0, browser.y + 28.0 + 48.0));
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

fn post_dispatch_window(tag: &str) -> (Window, std::sync::mpsc::Receiver<()>) {
    use purloom_app::studio::Services;
    use purloom_app::{Content, Workbench};
    use std::sync::{mpsc, Arc};

    let (sender, results) = mpsc::channel();
    let mut services = Services::headless();
    services.wake = Arc::new(move || {
        let _ = sender.send(());
    });
    let mut window = Window::new(tag);
    window.content = Content::Workbench(Box::new(Workbench::blank(services)));
    window.wb().load_waveforms(|| {});
    let start = path_in(&window, "");
    window.wb().set_start_directory(start);
    window.create_project("Original");
    window.wb().take_events();
    (window, results)
}

fn dispatch_fresh_project_media(window: &mut Window) -> Vec<u8> {
    let bytes = pcm16(480, 48_000, 24);
    let source = write_source(window, "private/field-take.wav", &bytes);
    assert!(media_files(window.wb().folder()).is_empty());
    pick_audio(window, PROJECT_MEDIA_ROW, &source);
    window.chooser_confirm();
    assert_eq!(window.wb().dialog(), Dialog::None);
    assert_eq!(window.wb().studio().jobs().importing, 1);
    bytes
}

fn assert_clean_media_switch_project(window: &mut Window, folder: &Path, before: &Project) {
    let workbench = window.wb();
    assert_eq!(workbench.folder(), folder);
    assert_eq!(workbench.project(), before);
    assert!(workbench.project().assets().is_empty());
    assert_eq!(workbench.studio().edits(), 0);
    assert_eq!(workbench.history().undo_len(), 0);
    assert_eq!(workbench.history().redo_len(), 0);
    assert!(!workbench.studio().is_dirty());
}

fn assert_unadopted_project_media_copy(folder: &Path, before: &Project, bytes: &[u8]) {
    let copy = folder.join(MEDIA_PATH);
    assert_eq!(media_files(folder), [copy.clone()]);
    assert!(fs::symlink_metadata(&copy).unwrap().is_file());
    assert_eq!(fs::read(&copy).unwrap(), bytes);
    let saved = open_project(&folder.join("project.purloom")).unwrap();
    assert_eq!(&saved.project, before);
    assert!(saved.project.assets().is_empty());
}

#[test]
fn opening_another_project_after_media_dispatch_leaves_the_copy_only_in_the_original() {
    use purloom_app::lifecycle::create_project;
    use purloom_app::studio::StudioEvent;

    let (mut window, results) = post_dispatch_window("project-media-dispatched-open");
    let original = path_in(&window, "Original");
    let original_before = window.wb().project().snapshot();
    let generation = window.wb().studio().generation();
    let replacement = path_in(&window, "Replacement");
    let replacement_before = create_project(&replacement).unwrap();
    let kept_bytes = pcm16(960, 44_100, 25);
    let kept = write_source(&window, "Replacement/media/keep.wav", &kept_bytes);
    let replacement_media = media_files(&replacement);
    assert_eq!(replacement_media, [kept.clone()]);

    let bytes = dispatch_fresh_project_media(&mut window);
    assert_clean_media_switch_project(&mut window, &original, &original_before);
    window.wb().open_in_background(replacement.clone());
    assert!(window.wb().studio().jobs().opening);
    assert_eq!(window.wb().studio().jobs().importing, 1);
    assert_eq!(window.wb().studio().generation(), generation);
    results
        .recv_timeout(window_rig::WATCHDOG)
        .expect("the original import did not return");
    window.settle();

    assert_eq!(window.wb().studio().jobs().importing, 0);
    assert_ne!(window.wb().studio().generation(), generation);
    assert_clean_media_switch_project(&mut window, &replacement, &replacement_before);
    assert!(window
        .wb()
        .take_events()
        .contains(&StudioEvent::ImportFinished {
            added: 0,
            skipped: 1,
        }));
    let saved = open_project(&replacement.join("project.purloom")).unwrap();
    assert_eq!(saved.project, replacement_before);
    assert_eq!(media_files(&replacement), replacement_media);
    assert_eq!(fs::read(&kept).unwrap(), kept_bytes);
    assert_unadopted_project_media_copy(&original, &original_before, &bytes);
}

#[test]
fn creating_another_project_after_media_dispatch_leaves_the_copy_only_in_the_original() {
    use purloom_app::studio::{Request, StudioEvent};

    let (mut window, results) = post_dispatch_window("project-media-dispatched-new");
    let original = path_in(&window, "Original");
    let original_before = window.wb().project().snapshot();
    let generation = window.wb().studio().generation();
    let replacement = path_in(&window, "Replacement");
    assert!(!replacement.exists());

    let bytes = dispatch_fresh_project_media(&mut window);
    assert_clean_media_switch_project(&mut window, &original, &original_before);
    let created = window.wb().request(Request::New {
        folder: replacement.clone(),
    });
    assert_eq!(created.message, None);
    assert_ne!(window.wb().studio().generation(), generation);
    let replacement_before = expected_new_project();
    assert_clean_media_switch_project(&mut window, &replacement, &replacement_before);
    assert!(media_files(&replacement).is_empty());
    results
        .recv_timeout(window_rig::WATCHDOG)
        .expect("the stale original import did not return");
    window.settle();

    assert_eq!(window.wb().studio().jobs().importing, 0);
    assert_clean_media_switch_project(&mut window, &replacement, &replacement_before);
    assert!(!window
        .wb()
        .take_events()
        .iter()
        .any(|event| matches!(event, StudioEvent::ImportFinished { .. })));
    let saved = open_project(&replacement.join("project.purloom")).unwrap();
    assert_eq!(saved.project, replacement_before);
    assert!(media_files(&replacement).is_empty());
    assert_unadopted_project_media_copy(&original, &original_before, &bytes);
}
