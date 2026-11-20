mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use purloom_app::{content_of, export_end, Dialog};
use purloom_core::{
    ChangeSet, ClipId, Command, History, LauncherSlot, NewNote, Project, Tick, TrackId,
};
use purloom_ui::Key;
use window_rig::{note, path_in, read_wav, Window};

fn run(project: &mut Project, command: Command) -> ChangeSet {
    History::new().do_changes(project, command).unwrap()
}

fn track_and_asset(project: &mut Project) -> (TrackId, u64) {
    let track = TrackId(
        run(
            project,
            Command::AddTrack {
                name: "T".to_owned(),
            },
        )
        .created[0],
    );
    let add = Command::AddAsset {
        rel_path: "media/a.wav".to_owned(),
        content_hash: "00".repeat(32),
        channels: 1,
        sample_rate: 48_000,
        frames: 48_000,
    };
    (track, run(project, add).created[0])
}

fn audio_clip(project: &mut Project, track: TrackId, asset: u64, start: i64) {
    let add = Command::AddClip {
        track,
        asset: purloom_core::AssetId(asset),
        start: Tick(start),
        source_offset: 0,
        source_frames: 48_000,
    };
    run(project, add);
}

fn phrase(project: &mut Project, track: TrackId, (start, length): (i64, i64), notes: Vec<NewNote>) {
    let add = Command::AddNoteClip {
        track,
        start: Tick(start),
        length: Tick(length),
    };
    let clip = ClipId(run(project, add).created[0]);
    if !notes.is_empty() {
        run(project, Command::AddNotes { clip, notes });
    }
}

#[test]
fn a_note_only_project_exports_through_the_file_menu_and_the_file_sounds() {
    let mut window = Window::new("note-export");
    window.create_project("Notes");
    let track = window.add_track("Synth");
    window.add_synth(track);
    window.add_phrase(track, 0, 1_920, vec![note(0, 960, 60)]);
    window.audio_ready();
    assert!(window.wb().project().clips().is_empty());
    assert_eq!(window.export_through_the_file_menu(), Dialog::Export);
    let (title, lines) = window.finish_export();
    assert_eq!(title, "Export finished");
    assert!(lines[0].ends_with("mixdown.wav"), "{lines:?}");
    assert!(lines[1].contains("48000 Hz"), "{lines:?}");
    let samples = read_wav(&path_in(&window, "Notes/mixdown.wav"));
    assert!(samples.len() > 2 * 48_000 / 2, "{}", samples.len());
    let peak = samples
        .iter()
        .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
    assert!(peak > 0.05, "{peak}");
}

#[test]
fn the_export_range_takes_the_later_end_of_audio_clips_and_sounding_note_clips() {
    let mut project = Project::new();
    let (track, asset) = track_and_asset(&mut project);
    assert_eq!(export_end(&project), None);
    audio_clip(&mut project, track, asset, 0);
    let audio_end = export_end(&project).unwrap();
    phrase(&mut project, track, (0, 960), vec![note(0, 240, 60)]);
    assert_eq!(export_end(&project), Some(audio_end));
    phrase(
        &mut project,
        track,
        (audio_end.0, 7_680),
        vec![note(480, 240, 62)],
    );
    assert_eq!(export_end(&project), Some(Tick(audio_end.0 + 720)));
}

#[test]
fn a_long_clip_with_one_short_note_ends_the_export_at_the_note_while_the_viewport_keeps_the_clip() {
    let mut project = Project::new();
    let (track, _) = track_and_asset(&mut project);
    let bars = 64 * 3_840;
    phrase(&mut project, track, (0, bars), vec![note(0, 480, 60)]);
    assert_eq!(export_end(&project), Some(Tick(480)));
    assert_eq!(content_of(&project), bars as f64);
    phrase(
        &mut project,
        track,
        (bars, bars),
        vec![note(bars - 240, 4_000, 62)],
    );
    assert_eq!(export_end(&project), Some(Tick(2 * bars)));
    phrase(
        &mut project,
        track,
        (2 * bars, bars),
        vec![note(100, 80, 64)],
    );
    assert_eq!(export_end(&project), Some(Tick(2 * bars + 180)));
}

#[test]
fn the_export_dialog_and_the_file_follow_the_last_note_not_the_end_of_a_long_clip() {
    let mut window = Window::new("long-clip-export");
    window.create_project("Long");
    let track = window.add_track("Synth");
    window.add_synth(track);
    let bars = 64 * 3_840;
    window.add_phrase(track, 0, bars, vec![note(0, 480, 60)]);
    window.audio_ready();
    assert_eq!(window.export_through_the_file_menu(), Dialog::Export);
    let summary = window
        .wb()
        .export_summary()
        .expect("an export dialog")
        .to_owned();
    assert!(summary.contains("about 0:00 plus"), "{summary}");
    assert!(!summary.contains("about 2:"), "{summary}");
    let (title, _) = window.finish_export();
    assert_eq!(title, "Export finished");
    let samples = read_wav(&path_in(&window, "Long/mixdown.wav"));
    let frames = samples.len() / 2;
    assert!(frames > 48_000 / 8, "{frames}");
    assert!(frames < 48_000 * 10, "{frames}");
}

#[test]
fn a_note_clip_without_a_sounding_note_adds_nothing_to_export() {
    let mut project = Project::new();
    let (track, _) = track_and_asset(&mut project);
    phrase(&mut project, track, (0, 3_840), Vec::new());
    assert_eq!(export_end(&project), None);
    phrase(&mut project, track, (3_840, 960), vec![note(960, 240, 60)]);
    assert_eq!(export_end(&project), None);
    phrase(&mut project, track, (7_680, 960), vec![note(959, 240, 60)]);
    assert_eq!(export_end(&project), Some(Tick(8_640)));
}

#[test]
fn the_arrangement_viewport_reaches_the_end_of_a_note_clip_even_without_notes() {
    let mut project = Project::new();
    let (track, _) = track_and_asset(&mut project);
    let floor = content_of(&project);
    phrase(&mut project, track, (100_000, 20_000), Vec::new());
    assert!(content_of(&project) > floor);
    assert_eq!(content_of(&project), 120_000.0);
}

#[test]
fn an_empty_project_and_a_launcher_only_project_still_have_nothing_to_export() {
    let mut window = Window::new("nothing-to-export");
    window.create_project("Empty");
    assert_eq!(window.export_through_the_file_menu(), Dialog::Export);
    window.plain(Key::Enter);
    assert_eq!(window.wb().dialog(), Dialog::Export);
    assert!(window.wb().studio().jobs().export.is_none());
    window.plain(Key::Escape);
    assert_eq!(window.wb().dialog(), Dialog::None);

    let track = window.add_track("Synth");
    window.add_synth(track);
    let clip = window.add_phrase(track, 0, 1_920, vec![note(0, 960, 60)]);
    let slot = LauncherSlot { track, scene: 0 };
    window.edit(Command::CopyToLauncher { clip, slot });
    window.edit(Command::RemoveNoteClip { id: clip });
    assert!(window.wb().project().launcher_slots().contains_key(&slot));
    assert_eq!(export_end(window.wb().project()), None);
    assert_eq!(window.export_through_the_file_menu(), Dialog::Export);
    window.plain(Key::Enter);
    assert_eq!(window.wb().dialog(), Dialog::Export);
    assert!(window.wb().studio().jobs().export.is_none());
    assert!(!path_in(&window, "Empty/mixdown.wav").exists());
}
