mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::fs;
use std::path::{Path, PathBuf};

use purloom_app::lifecycle::project_file;
use purloom_app::studio::StudioEvent;
use purloom_app::Dialog;
use purloom_audio_io::{SampleFormat, WavReader};
use purloom_ui::{Event, Key};
use window_rig::{path_in, primary, read_wav, Window};

const WAV_ONLY: &str = "Only WAV export is available.";
const WAV_EXISTS: &str =
    "Only WAV export is available, and the .wav file already exists. Choose another name.";
const RATE: u32 = 48_000;

fn song(tag: &str) -> (Window, PathBuf, PathBuf) {
    let mut window = Window::new(tag);
    window.create_project("Song");
    let source = path_in(&window, "tone.wav");
    fs::write(&source, lifecycle_support::pcm16(4_800, RATE, 7)).unwrap();
    window.frame(&[Event::FilesDropped(vec![source])]);
    window.settle();
    window.audio_ready();
    let folder = path_in(&window, "Song");
    let asset = &window
        .wb()
        .project()
        .assets()
        .values()
        .next()
        .unwrap()
        .rel_path;
    let media = folder.join(asset);
    window.wait(13.0);
    (window, folder, media)
}

fn open_export(window: &mut Window, path: Option<&Path>) {
    assert_eq!(window.export_through_the_file_menu(), Dialog::Export);
    if let Some(path) = path {
        window.text(&path.to_string_lossy());
    }
}

fn export_ends(window: &mut Window) -> Vec<StudioEvent> {
    window
        .wb()
        .take_events()
        .into_iter()
        .filter(|event| {
            matches!(
                event,
                StudioEvent::ExportFinished(_)
                    | StudioEvent::ExportCancelled
                    | StudioEvent::ExportFailed(_)
            )
        })
        .collect()
}

fn file_names(folder: &Path) -> Vec<String> {
    fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect()
}

fn assert_no_partial(folder: &Path) {
    assert!(file_names(folder)
        .iter()
        .all(|name| !name.ends_with(".partial")));
}

fn assert_finished(window: &mut Window, output: &Path) {
    window.settle();
    let events = export_ends(window);
    let [StudioEvent::ExportFinished(summary)] = events.as_slice() else {
        panic!("expected the export to finish: {events:?}");
    };
    assert_eq!(summary.path, output);
    let (title, lines) = window.wb().report().expect("an export report");
    assert_eq!(title, "Export finished");
    assert_eq!(lines[0], output.to_string_lossy().as_ref());
    let spec = WavReader::new(fs::File::open(output).unwrap())
        .unwrap()
        .spec();
    assert_eq!(
        (spec.sample_rate, spec.channels, spec.format),
        (RATE, 2, SampleFormat::Int24)
    );
    let samples = read_wav(output);
    assert_eq!(samples.len() as u64, 2 * spec.frames);
    assert!(samples.iter().all(|sample| sample.is_finite()));
    assert!(samples.iter().any(|sample| sample.abs() > 0.1));
    let dir = output.parent().unwrap();
    let expected_name = output.file_name().unwrap().to_str().unwrap();
    assert!(file_names(dir).iter().any(|name| name == expected_name));
    assert_no_partial(dir);
}

fn assert_rewritten_export(suffix: &str) {
    let (mut window, folder, _) = song(suffix);
    let output_dir = folder.join("Renders.v1");
    fs::create_dir(&output_dir).unwrap();
    let typed = output_dir.join(format!("mix.{suffix}"));
    let output = output_dir.join("mix.wav");
    open_export(&mut window, Some(&typed));
    let toasts = window.wb().toast_count();
    window.plain(Key::Enter);
    assert_eq!(window.wb().dialog(), Dialog::None);
    assert!(window.wb().studio().jobs().export.is_some());
    assert!(export_ends(&mut window).is_empty());
    let message = window.wb().status_message();
    let added_toast = window.wb().toast_count() == toasts + 1;

    assert_finished(&mut window, &output);
    assert!(!typed.exists());
    assert_eq!(message.as_deref(), Some(WAV_ONLY));
    assert!(added_toast);
}

fn assert_collision(window: &mut Window, typed: &Path) {
    open_export(window, Some(typed));
    window.plain(Key::Enter);
    assert_eq!(window.wb().dialog(), Dialog::Export);
    assert!(window.wb().studio().jobs().export.is_none());
    assert_eq!(window.wb().status_message().as_deref(), Some(WAV_EXISTS));
    assert!(window
        .wb()
        .export_problem()
        .unwrap()
        .contains("Choose another name."));
    assert!(window.wb().report().is_none());
    assert!(export_ends(window).is_empty());
    assert!(!typed.exists());
    assert_no_partial(typed.parent().unwrap());
}

#[test]
fn a_typed_mp3_name_exports_wav_with_a_format_notice() {
    assert_rewritten_export("mp3");
}

#[test]
fn a_typed_flac_name_exports_wav_with_a_format_notice() {
    assert_rewritten_export("flac");
}

#[test]
fn changing_the_extension_cannot_replace_a_file_and_the_name_can_still_be_edited() {
    let (mut window, folder, _) = song("existing-wav");
    let old = folder.join("mix.wav");
    fs::write(&old, b"older export").unwrap();
    assert_collision(&mut window, &folder.join("mix.mp3"));
    assert_eq!(fs::read(&old).unwrap(), b"older export");

    let output = folder.join("another.wav");
    window.key(Key::A, primary());
    window.text(&output.to_string_lossy());
    window.plain(Key::Enter);
    assert_finished(&mut window, &output);
    assert_eq!(fs::read(old).unwrap(), b"older export");
}

#[test]
fn changing_the_extension_cannot_replace_a_directory() {
    let (mut window, folder, _) = song("existing-wav-directory");
    let dir = folder.join("mix.wav");
    fs::create_dir(&dir).unwrap();
    let child = dir.join("keep");
    fs::write(&child, b"directory contents").unwrap();
    assert_collision(&mut window, &folder.join("mix.flac"));
    assert_eq!(fs::read(child).unwrap(), b"directory contents");
}

#[cfg(unix)]
#[test]
fn changing_the_extension_cannot_replace_a_dangling_symlink() {
    let (mut window, folder, _) = song("existing-wav-link");
    let alias = folder.join("mix.wav");
    let missing = folder.join("missing.wav");
    std::os::unix::fs::symlink(&missing, &alias).unwrap();
    assert_collision(&mut window, &folder.join("mix.flac"));
    assert_eq!(fs::read_link(alias).unwrap(), missing);
    assert!(!missing.exists());
}

#[test]
fn default_bare_and_wav_names_export_without_a_format_notice() {
    let (mut window, folder, _) = song("wav-names");
    let old = folder.join("normal.wav");
    fs::write(&old, b"older export").unwrap();
    for (typed, expected) in [
        (None, "mixdown.wav"),
        (Some("bare"), "bare.wav"),
        (Some("normal.wav"), "normal.wav"),
        (Some("upper.WAV"), "upper.WAV"),
        (Some("mixed.WaV"), "mixed.WaV"),
    ] {
        let typed = typed.map(|name| folder.join(name));
        open_export(&mut window, typed.as_deref());
        let toasts = window.wb().toast_count();
        window.plain(Key::Enter);
        assert_eq!(window.wb().dialog(), Dialog::None);
        assert_eq!(window.wb().toast_count(), toasts);
        assert_ne!(window.wb().status_message().as_deref(), Some(WAV_ONLY));
        assert_finished(&mut window, &folder.join(expected));
        window.plain(Key::Enter);
        assert_eq!(window.wb().dialog(), Dialog::None);
    }
    assert!(!folder.join("bare").exists());
}

#[test]
fn cancelling_after_editing_the_path_leaves_existing_files_untouched() {
    let (mut window, folder, _) = song("cancel-name");
    let typed = folder.join("mix.flac");
    let output = folder.join("mix.wav");
    fs::write(&typed, b"other file").unwrap();
    fs::write(&output, b"older export").unwrap();
    open_export(&mut window, Some(&typed));
    let toasts = window.wb().toast_count();
    window.plain(Key::Escape);
    assert_eq!(window.wb().dialog(), Dialog::None);
    assert!(window.wb().studio().jobs().export.is_none());
    assert!(export_ends(&mut window).is_empty());
    assert_eq!(window.wb().toast_count(), toasts);
    assert_ne!(window.wb().status_message().as_deref(), Some(WAV_ONLY));
    assert_eq!(fs::read(typed).unwrap(), b"other file");
    assert_eq!(fs::read(output).unwrap(), b"older export");
    assert_no_partial(&folder);
}

#[test]
fn a_refused_path_shows_its_problem_without_the_format_notice() {
    let (mut window, folder, _) = song("refused-name");
    let missing = folder.join("missing");
    let typed = missing.join("mix.mp3");
    open_export(&mut window, Some(&typed));
    let toasts = window.wb().toast_count();
    window.plain(Key::Enter);
    assert_eq!(window.wb().dialog(), Dialog::Export);
    let problem = window.wb().export_problem().expect("a refused path");
    assert!(problem.starts_with("cannot create file:"), "{problem}");
    assert!(problem.ends_with("mix.wav)"), "{problem}");
    assert!(window.wb().studio().jobs().export.is_none());
    assert!(export_ends(&mut window).is_empty());
    assert_eq!(window.wb().toast_count(), toasts);
    assert_ne!(window.wb().status_message().as_deref(), Some(WAV_ONLY));
    assert!(!missing.exists());
    assert_no_partial(&folder);
}

#[test]
fn a_path_with_a_file_in_place_of_its_parent_is_refused() {
    let (mut window, folder, _) = song("bad-export-parent");
    let parent = folder.join("parent");
    fs::write(&parent, b"not a directory").unwrap();
    open_export(&mut window, Some(&parent.join("mix.wav")));
    window.plain(Key::Enter);
    assert_eq!(window.wb().dialog(), Dialog::Export);
    let problem = window.wb().export_problem().unwrap().to_owned();
    assert!(problem.starts_with("cannot create file:"), "{problem}");
    assert!(problem.ends_with("mix.wav)"), "{problem}");
    window.plain(Key::Escape);

    open_export(&mut window, Some(&parent.join("mix.mp3")));
    window.plain(Key::Enter);
    assert_eq!(window.wb().dialog(), Dialog::Export);
    assert_eq!(window.wb().export_problem(), Some(problem.as_str()));
    assert_ne!(window.wb().status_message().as_deref(), Some(WAV_ONLY));
    assert_ne!(window.wb().status_message().as_deref(), Some(WAV_EXISTS));
    assert!(window.wb().studio().jobs().export.is_none());
    assert!(export_ends(&mut window).is_empty());
    assert_eq!(fs::read(parent).unwrap(), b"not a directory");
    assert_no_partial(&folder);
}

#[test]
fn a_failed_render_has_no_success_report_and_leaves_existing_files_untouched() {
    let (mut window, folder, media) = song("failed-export");
    let typed = folder.join("mix.flac");
    let project = project_file(&folder);
    let project_bytes = fs::read(&project).unwrap();
    fs::write(&typed, b"other file").unwrap();
    fs::remove_file(media).unwrap();
    open_export(&mut window, Some(&typed));
    window.plain(Key::Enter);
    assert_eq!(window.wb().dialog(), Dialog::None);
    assert_eq!(window.wb().status_message().as_deref(), Some(WAV_ONLY));
    window.settle();
    assert!(matches!(
        export_ends(&mut window).as_slice(),
        [StudioEvent::ExportFailed(_)]
    ));
    let (title, _) = window.wb().report().expect("an export report");
    assert_eq!(title, "Export failed");
    assert_eq!(fs::read(typed).unwrap(), b"other file");
    assert_eq!(fs::read(project).unwrap(), project_bytes);
    assert!(!folder.join("mix.wav").exists());
    assert_no_partial(&folder);
}

#[test]
fn export_to_an_in_use_wav_is_refused_without_changing_it() {
    let (mut window, _, media) = song("protected-media");
    let bytes = fs::read(&media).unwrap();
    open_export(&mut window, Some(&media));
    window.plain(Key::Enter);
    assert_eq!(window.wb().dialog(), Dialog::Export);
    let problem = window.wb().export_problem().expect("a protected input");
    assert!(problem.contains("is the audio file of asset"), "{problem}");
    assert!(window.wb().studio().jobs().export.is_none());
    assert!(export_ends(&mut window).is_empty());
    assert_eq!(fs::read(&media).unwrap(), bytes);
    assert_no_partial(media.parent().unwrap());

    window.plain(Key::Escape);
    assert_collision(&mut window, &media.with_extension("mp3"));
    assert_eq!(fs::read(&media).unwrap(), bytes);
}

#[cfg(unix)]
#[test]
fn a_wav_name_pointing_to_the_project_is_refused_without_changing_it() {
    let (mut window, folder, _) = song("protected-project");
    let project = project_file(&folder);
    let bytes = fs::read(&project).unwrap();
    let alias = folder.join("project-alias.wav");
    std::os::unix::fs::symlink(&project, &alias).unwrap();
    open_export(&mut window, Some(&alias));
    window.plain(Key::Enter);
    assert_eq!(window.wb().dialog(), Dialog::Export);
    let problem = window.wb().export_problem().expect("a protected project");
    assert!(problem.contains("is the project file"), "{problem}");
    assert!(window.wb().studio().jobs().export.is_none());
    assert!(export_ends(&mut window).is_empty());
    assert_eq!(fs::read(&project).unwrap(), bytes);
    assert_eq!(fs::read_link(&alias).unwrap(), project);
    assert_no_partial(&folder);

    window.plain(Key::Escape);
    assert_collision(&mut window, &alias.with_extension("flac"));
    assert_eq!(fs::read(&project).unwrap(), bytes);
    assert_eq!(fs::read_link(&alias).unwrap(), project);
}
