mod lifecycle_support;
mod playback_sim;
mod record_rig;
mod studio_e2e_support;
mod window_rig;

use std::path::PathBuf;

use playback_sim::range;
use playback_sim::sim::lock;
use playback_sim::MS;
use purloom_app::studio::{RecordingActivity, RecordingError, RecordingPhase, StudioEvent};
use purloom_app::{BackendError, BackendEvent, DeviceListing, Dialog};
use purloom_core::Command;
use purloom_gfx::Point;
use purloom_ui::theme::{SPACE_3, TEXT_13, TOAST_MAX_WIDTH};
use purloom_ui::{Event, Key, Modifiers};
use record_rig::{
    broken_device, frames_of_four, three_devices, Rig, FIRST, INPUT, NATIVE_RATE, RECORD_X, SECOND,
};
use window_rig::{primary, Window, SIZE};

const NO_TRACK: &str = "Select exactly one track to record into.";
const GUIDANCE: &str = "Recording goes to the selected track. Select exactly one track first.";
const READY_RECORD_HERE: &str =
    "Ready. Record adds a take to Record here from Sim Interface, Stereo 1+2.";
const READY_GUIDE: &str = "Ready. Record adds a take to Guide from Sim Interface, Stereo 1+2.";
const LOST: &str = "Recording failed: audio input was interrupted (Lost).";
const DENIED: &str = "Recording did not start: cannot open audio input: permission for the selected input device was denied.";

fn recording_finished(
    rig: &mut Rig,
) -> Vec<Result<purloom_app::studio::RecordedClip, RecordingError>> {
    rig.wb()
        .take_events()
        .into_iter()
        .filter_map(|event| match event {
            StudioEvent::RecordingFinished { result, .. } => Some(result),
            _ => None,
        })
        .collect()
}

fn start_a_take(rig: &mut Rig) {
    rig.select(1);
    rig.click_record();
    assert!(matches!(rig.activity(), RecordingActivity::Active(_)));
    rig.open_start(882);
}

fn broken_only() -> DeviceListing {
    DeviceListing::Devices(vec![broken_device()])
}

#[test]
fn record_without_a_selected_track_says_so_and_starts_nothing() {
    let mut rig = Rig::new();
    rig.window.frame(&[]);
    assert_eq!(
        rig.wb().inspector_note(),
        "Recording goes to the selected track. Select exactly one track first."
    );
    rig.click_record();
    assert!(rig.idle());
    assert_eq!(rig.wb().status_message().as_deref(), Some(NO_TRACK));
    assert_eq!(rig.wb().inspector_note(), NO_TRACK);
    assert_eq!(rig.wb().toast_count(), 1);
    assert_eq!(lock(&rig.input).starts, 0);
}

fn shift_click_row(rig: &mut Rig, row: usize) {
    let at = rig.window.track_header_point(row);
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    rig.window.click_with(at, shift);
}

fn clear_selection(rig: &mut Rig) {
    rig.window.plain(Key::Escape);
    assert_eq!(rig.wb().inspector_selection().0, "No track selected");
}

fn click_tracks_around(rig: &mut Rig, note: &str) {
    rig.select(0);
    assert_eq!(rig.wb().inspector_selection().0, "Guide");
    assert_eq!(rig.wb().inspector_note(), note);
    rig.select(1);
    assert_eq!(rig.wb().inspector_selection().0, "Record here");
    assert_eq!(rig.wb().inspector_note(), note);
    shift_click_row(rig, 0);
    assert_eq!(rig.wb().inspector_selection().0, "2 tracks selected");
    assert_eq!(rig.wb().inspector_note(), note);
    clear_selection(rig);
    assert_eq!(rig.wb().inspector_note(), note);
}

#[test]
fn a_refusal_for_a_missing_target_gives_way_to_the_selected_track_and_recording_then_works() {
    let mut rig = Rig::new();
    rig.window.frame(&[]);
    rig.click_record();
    assert!(rig.idle());
    assert_eq!(rig.wb().inspector_note(), NO_TRACK);
    assert_eq!(rig.wb().status_message().as_deref(), Some(NO_TRACK));
    assert_eq!(lock(&rig.input).starts, 0);
    rig.select(1);
    assert_eq!(rig.wb().inspector_selection().0, "Record here");
    assert_eq!(rig.wb().inspector_note(), READY_RECORD_HERE);
    assert_eq!(rig.wb().status_message().as_deref(), Some(NO_TRACK));
    assert_eq!(rig.wb().toast_count(), 1);
    rig.click_record();
    let RecordingActivity::Active(status) = rig.activity() else {
        panic!("a take should be running");
    };
    assert_eq!(status.track, rig.tracks[1]);
    rig.open_start(882);
    rig.click_record();
    rig.finish_capture();
    rig.until(|window| window.wb().studio().recording_activity() == RecordingActivity::Idle);
    let target = rig.tracks[1];
    let project = rig.wb().project();
    assert_eq!(project.clips().len(), 1);
    assert_eq!(project.clips().values().next().unwrap().track, target);
}

#[test]
fn a_refusal_for_two_selected_tracks_stays_while_there_is_no_single_target() {
    let mut rig = Rig::new();
    rig.select(1);
    shift_click_row(&mut rig, 0);
    assert_eq!(rig.wb().inspector_selection().0, "2 tracks selected");
    rig.click_record();
    assert!(rig.idle());
    assert_eq!(rig.wb().inspector_note(), NO_TRACK);
    clear_selection(&mut rig);
    assert_eq!(rig.wb().inspector_note(), NO_TRACK);
    shift_click_row(&mut rig, 0);
    assert_eq!(rig.wb().inspector_selection().0, "2 tracks selected");
    assert_eq!(rig.wb().inspector_note(), NO_TRACK);
    rig.select(0);
    assert_eq!(rig.wb().inspector_note(), READY_GUIDE);
    assert_eq!(lock(&rig.input).starts, 0);
}

#[test]
fn a_refusal_that_gave_way_does_not_come_back_when_the_selection_is_cleared_again() {
    let mut rig = Rig::new();
    rig.window.frame(&[]);
    rig.click_record();
    assert_eq!(rig.wb().inspector_note(), NO_TRACK);
    rig.select(1);
    assert_eq!(rig.wb().inspector_note(), READY_RECORD_HERE);
    clear_selection(&mut rig);
    assert_eq!(rig.wb().inspector_note(), GUIDANCE);
    shift_click_row(&mut rig, 0);
    assert_eq!(rig.wb().inspector_selection().0, "2 tracks selected");
    assert_eq!(rig.wb().inspector_note(), GUIDANCE);
}

#[test]
fn a_refusal_that_gave_way_while_the_inspector_was_hidden_is_gone_when_it_returns() {
    let mut rig = Rig::new();
    rig.window.frame(&[]);
    rig.click_record();
    assert_eq!(rig.wb().inspector_note(), NO_TRACK);
    rig.window.hide_inspector();
    assert_eq!(inspector_width(&mut rig), 0.0);
    rig.select(1);
    assert_eq!(rig.wb().inspector_selection().0, "Record here");
    assert_eq!(
        rig.wb().inspector_note(),
        "Inputs not listed yet. Choose View > Inspector."
    );
    menu_toggle(&mut rig, SIZE, "Inspector");
    assert!(inspector_width(&mut rig) > 0.0);
    assert_eq!(rig.wb().inspector_note(), READY_RECORD_HERE);
}

#[test]
fn once_a_track_is_selected_a_missing_input_is_named_instead_of_ready() {
    for (listing, gap) in input_gaps() {
        let mut rig = Rig::new();
        lock(&rig.input).listing = Some(listing);
        rig.window.frame(&[]);
        rig.click_record();
        assert_eq!(rig.wb().inspector_note(), NO_TRACK, "{gap}");
        rig.select(1);
        assert_eq!(rig.wb().inspector_selection().0, "Record here", "{gap}");
        assert_eq!(rig.wb().inspector_note(), gap);
        rig.click_record();
        assert!(rig.idle(), "{gap}");
        assert_eq!(rig.wb().status_message().as_deref(), Some(gap));
        assert_eq!(lock(&rig.input).starts, 0, "{gap}");
    }
}

#[test]
fn a_lost_input_keeps_its_reason_while_tracks_are_clicked_and_cleared() {
    let mut rig = Rig::new();
    start_a_take(&mut rig);
    let sink = lock(&rig.input).running.as_ref().unwrap().1.clone();
    sink(BackendEvent::Lost);
    rig.until(|window| window.wb().studio().recording_activity() == RecordingActivity::Idle);
    rig.assert_nothing_kept();
    assert_eq!(rig.wb().inspector_note(), LOST);
    click_tracks_around(&mut rig, LOST);
    assert_eq!(rig.wb().status_message().as_deref(), Some(LOST));
}

#[test]
fn an_input_that_cannot_open_keeps_its_reason_while_tracks_are_clicked_and_cleared() {
    let mut rig = Rig::new();
    lock(&rig.input).fail = Some(BackendError::Permission);
    rig.select(1);
    rig.click_record();
    assert!(rig.idle());
    assert_eq!(rig.wb().inspector_note(), DENIED);
    click_tracks_around(&mut rig, DENIED);
    assert_eq!(rig.wb().status_message().as_deref(), Some(DENIED));
    rig.assert_nothing_kept();
}

#[test]
fn a_refusal_does_not_follow_the_user_into_another_project() {
    let mut rig = Rig::new();
    let start = rig.window.temp.path().to_path_buf();
    rig.wb().set_start_directory(start);
    rig.window.frame(&[]);
    rig.click_record();
    assert_eq!(rig.wb().inspector_note(), NO_TRACK);
    rig.window.create_project("Fresh");
    rig.window.frame(&[]);
    assert_eq!(rig.wb().inspector_selection().0, "No track selected");
    assert_eq!(rig.wb().inspector_note(), GUIDANCE);
}

fn input_gaps() -> [(DeviceListing, &'static str); 4] {
    [
        (
            DeviceListing::NotBuilt,
            "This build has no audio input, so it cannot record.",
        ),
        (
            DeviceListing::Unavailable("host failed".to_owned()),
            "Audio input is unavailable: host failed",
        ),
        (
            DeviceListing::Devices(Vec::new()),
            "No audio input device was found. Connect one and press Refresh.",
        ),
        (
            broken_only(),
            "No audio input can record (Broken Interface: no usable stream format).",
        ),
    ]
}

#[test]
fn record_without_a_usable_input_gives_the_reason_for_each_kind_of_listing() {
    for (listing, reason) in input_gaps() {
        let mut rig = Rig::new();
        lock(&rig.input).listing = Some(listing);
        rig.select(1);
        assert_eq!(rig.wb().inspector_note(), reason);
        rig.click_record();
        assert!(rig.idle(), "{reason}");
        assert_eq!(rig.wb().status_message().as_deref(), Some(reason));
        assert_eq!(rig.wb().toast_count(), 1, "{reason}");
        assert_eq!(lock(&rig.input).starts, 0, "{reason}");
    }
}

#[test]
fn a_build_without_an_input_backend_is_told_so() {
    let mut rig = Rig::without_input();
    rig.select(1);
    rig.click_record();
    assert!(rig.idle());
    assert_eq!(
        rig.wb().status_message().as_deref(),
        Some("This build has no audio input, so it cannot record.")
    );
}

#[test]
fn a_take_from_the_transport_lands_on_the_selected_track_and_reports_itself() {
    let mut rig = Rig::new();
    rig.select(1);
    assert_eq!(
        rig.wb().recording_input_text(),
        ("Sim Interface".to_owned(), "Stereo 1+2".to_owned())
    );
    assert_eq!(
        rig.wb().inspector_note(),
        "Ready. Record adds a take to Record here from Sim Interface, Stereo 1+2."
    );
    rig.click_record();
    let RecordingActivity::Active(status) = rig.activity() else {
        panic!("a take should be running");
    };
    assert_eq!(status.track, rig.tracks[1]);
    assert_eq!(status.phase, RecordingPhase::Starting);
    assert_eq!(
        rig.wb().inspector_note(),
        "Starting. Waiting for the first audio for Record here."
    );
    rig.open_start(882);
    let RecordingActivity::Active(status) = rig.activity() else {
        panic!("a take should be running");
    };
    assert_eq!(
        (status.phase, status.sample_rate),
        (RecordingPhase::Recording, NATIVE_RATE)
    );
    assert_eq!(
        rig.wb().inspector_note(),
        "Recording to Record here. Stop keeps the take; Discard drops it."
    );
    rig.click_record();
    assert_eq!(
        rig.wb().inspector_note(),
        "Saving the take to Record here. Discard still drops it."
    );
    rig.finish_capture();
    rig.until(|window| window.wb().studio().recording_activity() == RecordingActivity::Idle);
    let finished = recording_finished(&mut rig);
    assert_eq!(finished.len(), 1, "{finished:?}");
    let take = finished[0].as_ref().unwrap();
    let target = rig.tracks[1];
    let project = rig.wb().project();
    assert_eq!(project.clips().len(), 1);
    let clip = project.clips().values().next().unwrap();
    assert_eq!((clip.track, clip.id), (target, take.clip));
    let asset = &project.assets()[&clip.asset];
    assert_eq!((asset.channels, asset.sample_rate), (2, NATIVE_RATE));
    assert_eq!(rig.media(), ["Recording.wav"]);
    assert_eq!(
        lock(&rig.input).opened,
        [(INPUT.to_owned(), NATIVE_RATE, 4)]
    );
    assert!(rig.wb().studio().is_dirty());
    let note = rig.wb().status_message().unwrap();
    assert!(
        note.starts_with("Recorded 0.") && note.ends_with("s on Record here"),
        "{note}"
    );
    assert_eq!(rig.wb().toast_count(), 1);
}

#[test]
fn a_kept_take_is_saved_and_comes_back_when_the_project_is_opened_again() {
    let mut rig = Rig::new();
    start_a_take(&mut rig);
    rig.click_record();
    rig.finish_capture();
    rig.until(|window| window.wb().studio().recording_activity() == RecordingActivity::Idle);
    assert!(rig.wb().studio().is_dirty());
    rig.window.key(Key::S, primary());
    rig.until(|window| !window.wb().studio().is_dirty());
    let folder = rig.scene.dir.clone();
    let mut reopened = Window::new("record-reopen");
    reopened.frame(&[purloom_ui::Event::FilesDropped(vec![folder])]);
    reopened.settle();
    assert!(reopened.wb().studio().is_open());
    let project = reopened.wb().project();
    assert_eq!((project.clips().len(), project.assets().len()), (1, 1));
    let clip = project.clips().values().next().unwrap();
    assert_eq!(clip.track, rig.tracks[1]);
    reopened.select_track_row(1);
    let (title, detail) = reopened.wb().inspector_selection();
    assert_eq!(title, "Record here");
    assert!(detail.ends_with("1 clip"), "{detail}");
    assert_eq!(rig.media(), ["Recording.wav"]);
}

#[test]
fn the_inspector_choice_of_channels_decides_what_is_recorded() {
    let mut rig = Rig::new();
    rig.select(1);
    let field = rig.inspector_channels_field();
    rig.window.click(field);
    let row = rig.popup_row(field, 4);
    rig.window.click(row);
    assert_eq!(rig.wb().recording_input_text().1, "Mono 3");
    rig.click_record();
    rig.open_start(882);
    rig.click_record();
    rig.finish_capture();
    rig.until(|window| window.wb().studio().recording_activity() == RecordingActivity::Idle);
    let project = rig.wb().project();
    let clip = project.clips().values().next().unwrap();
    assert_eq!(project.assets()[&clip.asset].channels, 1);
}

#[test]
fn a_device_that_cannot_record_is_listed_but_cannot_be_picked_and_a_usable_one_is_recorded_from() {
    let mut rig = Rig::new();
    lock(&rig.input).listing = Some(three_devices());
    rig.select(1);
    let field = rig.inspector_device_field();
    rig.window.click(field);
    let broken = rig.popup_row(field, 2);
    rig.window.click(broken);
    assert_eq!(rig.wb().recording_input_text().0, "Sim Interface");
    let second = rig.popup_row(field, 1);
    rig.window.click(second);
    assert_eq!(
        rig.wb().recording_input_text(),
        ("Second Interface".to_owned(), "Stereo 1+2".to_owned())
    );
    rig.click_record();
    rig.open_start(882);
    assert_eq!(lock(&rig.input).opened[0].0, SECOND);
    rig.click_discard();
    rig.until(|window| window.wb().studio().recording_activity() == RecordingActivity::Idle);
    rig.assert_nothing_kept();
}

#[test]
fn the_inspector_names_the_selection_and_its_color_in_words() {
    let mut rig = Rig::new();
    rig.window.frame(&[]);
    assert_eq!(
        rig.wb().inspector_selection(),
        (
            "No track selected".to_owned(),
            "Click a track name to select it".to_owned()
        )
    );
    rig.select(1);
    let (title, detail) = rig.wb().inspector_selection();
    assert_eq!(title, "Record here");
    let palette = [
        "Blue", "Olive", "Ochre", "Orange", "Violet", "Teal", "Green", "Red",
    ];
    let words: Vec<&str> = detail.split(" \u{b7} ").collect();
    assert!(
        palette.contains(&words[0]) && words[1] == "0 clips",
        "{detail}"
    );
    let second = rig.window.track_header_point(0);
    let shift = purloom_ui::Modifiers {
        shift: true,
        ..purloom_ui::Modifiers::default()
    };
    rig.window.click_with(second, shift);
    assert_eq!(
        rig.wb().inspector_selection(),
        (
            "2 tracks selected".to_owned(),
            "Recording needs exactly one track".to_owned()
        )
    );
    rig.click_record();
    assert_eq!(rig.wb().status_message().as_deref(), Some(NO_TRACK));
    assert!(rig.idle());
}

#[test]
fn discard_drops_the_take_and_leaves_no_file_behind() {
    let mut rig = Rig::new();
    start_a_take(&mut rig);
    rig.click_discard();
    rig.until(|window| window.wb().studio().recording_activity() == RecordingActivity::Idle);
    rig.assert_nothing_kept();
    let finished = recording_finished(&mut rig);
    assert_eq!(finished, vec![Err(RecordingError::Cancelled)]);
    assert_eq!(
        rig.wb().status_message().as_deref(),
        Some("Recording discarded")
    );
}

#[test]
fn an_input_that_cannot_open_is_explained_and_the_inputs_are_listed_again() {
    let mut rig = Rig::new();
    lock(&rig.input).fail = Some(BackendError::Permission);
    rig.select(1);
    let listed = lock(&rig.input).lists;
    rig.click_record();
    let reason = DENIED;
    assert!(rig.idle());
    assert_eq!(rig.wb().status_message().as_deref(), Some(reason));
    assert_eq!(rig.wb().inspector_note(), reason);
    assert_eq!(lock(&rig.input).lists, listed + 1);
    rig.assert_nothing_kept();
    let refresh = rig.inspector_refresh_button();
    rig.window.click(refresh);
    assert!(rig.wb().inspector_note().starts_with("Ready."));
}

#[test]
fn an_input_lost_in_the_middle_of_a_take_is_explained_and_nothing_is_kept() {
    let mut rig = Rig::new();
    start_a_take(&mut rig);
    let sink = lock(&rig.input).running.as_ref().unwrap().1.clone();
    sink(BackendEvent::Lost);
    rig.until(|window| window.wb().studio().recording_activity() == RecordingActivity::Idle);
    rig.assert_nothing_kept();
    let reason = LOST;
    assert_eq!(rig.wb().status_message().as_deref(), Some(reason));
    assert_eq!(rig.wb().inspector_note(), reason);
}

#[test]
fn the_arranger_loop_blocks_recording_with_its_reason() {
    let mut rig = Rig::new();
    rig.select(1);
    let command = Command::SetLoopRange(Some(range(0, 3_840)));
    assert!(rig.wb().commit(command).changed);
    let looping = rig.transport_point(228.0);
    rig.window.click(looping);
    assert_eq!(
        rig.wb().inspector_note(),
        "Turn off the Arranger Loop to record audio."
    );
    rig.click_record();
    assert!(rig.idle());
    assert_eq!(
        rig.wb().status_message().as_deref(),
        Some("Recording did not start: turn off the Arranger Loop before recording audio.")
    );
}

#[test]
fn a_new_project_waits_until_the_running_take_is_kept_or_dropped() {
    let mut rig = Rig::new();
    start_a_take(&mut rig);
    rig.window.key(Key::N, primary());
    assert_eq!(rig.wb().dialog(), Dialog::Recording);
    rig.window.plain(Key::Escape);
    assert_eq!(rig.wb().dialog(), Dialog::None);
    assert!(matches!(rig.activity(), RecordingActivity::Active(_)));
    rig.window.key(Key::N, primary());
    assert_eq!(rig.wb().dialog(), Dialog::Recording);
    rig.window.plain(Key::Enter);
    assert_eq!(rig.wb().dialog(), Dialog::None);
    assert!(matches!(
        rig.activity(),
        RecordingActivity::Active(status) if status.phase == RecordingPhase::Stopping
    ));
    rig.pump();
    assert_eq!(rig.wb().dialog(), Dialog::None);
    assert!(!rig.idle());
    rig.finish_capture();
    rig.until(|window| window.wb().dialog() == Dialog::Chooser);
    assert!(rig.idle());
    assert_eq!(rig.wb().project().clips().len(), 1);
}

#[test]
fn a_new_project_waits_for_the_cleanup_of_a_take_that_is_discarded_while_it_is_being_saved() {
    let mut rig = Rig::new();
    start_a_take(&mut rig);
    rig.click_record();
    rig.finish_capture();
    rig.poll_until_phase(RecordingPhase::Finalizing);
    rig.click_discard();
    assert_eq!(rig.activity(), RecordingActivity::Discarding);
    rig.window.key(Key::N, primary());
    assert_eq!(rig.wb().dialog(), Dialog::None);
    assert_eq!(rig.activity(), RecordingActivity::Discarding);
    rig.until(|window| window.wb().dialog() == Dialog::Chooser);
    assert!(rig.idle());
    rig.assert_nothing_kept();
    assert_eq!(
        recording_finished(&mut rig),
        vec![Err(RecordingError::Cancelled)]
    );
}

#[test]
fn a_new_project_after_discarding_a_take_waits_for_the_cleanup_and_keeps_nothing() {
    let mut rig = Rig::new();
    start_a_take(&mut rig);
    rig.window.key(Key::N, primary());
    assert_eq!(rig.wb().dialog(), Dialog::Recording);
    rig.window.plain(Key::D);
    rig.until(|window| window.wb().dialog() == Dialog::Chooser);
    assert!(rig.idle());
    rig.assert_nothing_kept();
}

#[test]
fn closing_the_window_waits_for_the_running_take_and_then_asks_about_the_changes() {
    let mut rig = Rig::new();
    start_a_take(&mut rig);
    assert!(!rig.window.content.close_requested());
    assert_eq!(rig.wb().dialog(), Dialog::Recording);
    rig.window.plain(Key::Enter);
    rig.pump();
    assert_eq!(rig.wb().dialog(), Dialog::None);
    assert!(!rig.idle());
    rig.finish_capture();
    rig.until(|window| window.wb().dialog() == Dialog::Question);
    assert!(rig.idle());
    assert_eq!(rig.wb().project().clips().len(), 1);
    rig.window.plain(Key::D);
    assert!(rig.window.poll());
}

#[test]
fn closing_the_window_without_a_take_is_not_held_back() {
    let mut rig = Rig::new();
    rig.select(1);
    assert!(rig.window.content.close_requested());
    assert_eq!(rig.wb().dialog(), Dialog::None);
}

const NO_DEVICE: &str = "No audio input device was found. Connect one and press Refresh.";
const NARROW: (u32, u32) = (700, 500);
const BROWSER_OPEN_SMALL: (u32, u32) = (1_000, 600);

fn click_in(rig: &mut Rig, size: (u32, u32), at: Point) {
    let modifiers = Modifiers::default();
    rig.window.frame_in(size, &[Event::PointerMoved(at)]);
    let press = [
        Event::PointerPressed { at, modifiers },
        Event::PointerReleased { at },
    ];
    rig.window.frame_in(size, &press);
    rig.window.frame_in(size, &[]);
}

fn record_in(rig: &mut Rig, size: (u32, u32)) {
    rig.window.frame_in(size, &[]);
    let at = rig.transport_point(RECORD_X);
    click_in(rig, size, at);
}

fn menu_toggle(rig: &mut Rig, size: (u32, u32), item: &str) {
    assert!(rig.wb().run_menu_item("View", item));
    rig.window.frame_in(size, &[]);
}

fn inspector_width(rig: &mut Rig) -> f32 {
    rig.window.layout().inspector.width
}

fn refused_without_a_device(size: (u32, u32), browser: bool, inspector: bool) -> Rig {
    let mut rig = Rig::new();
    lock(&rig.input).listing = Some(DeviceListing::Devices(Vec::new()));
    rig.select(1);
    if browser {
        menu_toggle(&mut rig, size, "Browser");
    }
    if !inspector {
        menu_toggle(&mut rig, size, "Inspector");
    }
    record_in(&mut rig, size);
    assert!(rig.idle());
    assert_eq!(lock(&rig.input).starts, 0);
    assert_eq!(rig.wb().toast_count(), 1);
    rig
}

fn said(rig: &mut Rig) -> String {
    let text = rig.wb().status_message().expect("a status note");
    assert_eq!(rig.wb().inspector_note(), text);
    let limit = TOAST_MAX_WIDTH - 2.0 * SPACE_3;
    let width = rig.window.ui.text().layout(&text, TEXT_13, None).width();
    assert!(
        width <= limit,
        "{text:?} is {width} px wide, a toast shows {limit}"
    );
    text
}

fn follow_up_reaches_the_refresh_button(rig: &mut Rig, size: (u32, u32)) {
    rig.window.frame_in(size, &[]);
    assert!(inspector_width(rig) > 0.0);
    assert_eq!(rig.wb().inspector_note(), NO_DEVICE);
    let listed = lock(&rig.input).lists;
    let at = rig.inspector_refresh_button();
    click_in(rig, size, at);
    assert_eq!(lock(&rig.input).lists, listed + 1);
}

#[test]
fn a_window_too_narrow_for_the_inspector_is_told_to_widen_and_widening_brings_it_back() {
    let mut rig = refused_without_a_device(NARROW, false, true);
    assert_eq!(inspector_width(&mut rig), 0.0);
    assert_eq!(
        said(&mut rig),
        "No audio input. Widen the window to show the Inspector."
    );
    rig.window.frame_in(SIZE, &[]);
    follow_up_reaches_the_refresh_button(&mut rig, SIZE);
}

#[test]
fn the_threshold_between_hidden_and_shown_decides_which_text_is_given() {
    for (size, browser, shown) in [
        ((719, 500), false, false),
        ((720, 500), false, true),
        ((1_279, 600), true, false),
        ((1_280, 600), true, true),
    ] {
        let mut rig = refused_without_a_device(size, browser, true);
        assert_eq!(inspector_width(&mut rig) > 0.0, shown, "{size:?}");
        let text = said(&mut rig);
        assert_eq!(text == NO_DEVICE, shown, "{size:?}: {text}");
    }
}

#[test]
fn an_open_browser_that_hides_the_inspector_is_to_be_closed_when_closing_it_helps() {
    let mut rig = refused_without_a_device(BROWSER_OPEN_SMALL, true, true);
    assert_eq!(inspector_width(&mut rig), 0.0);
    assert!(rig.window.layout().browser.width > 0.0);
    assert_eq!(
        said(&mut rig),
        "No audio input. Close the Browser to show the Inspector."
    );
    menu_toggle(&mut rig, BROWSER_OPEN_SMALL, "Browser");
    follow_up_reaches_the_refresh_button(&mut rig, BROWSER_OPEN_SMALL);
}

#[test]
fn closing_the_browser_is_not_advised_when_the_window_would_still_be_too_narrow() {
    let size = (700, 500);
    let mut rig = refused_without_a_device(size, true, true);
    assert_eq!(
        said(&mut rig),
        "No audio input. Widen the window to show the Inspector."
    );
    menu_toggle(&mut rig, size, "Browser");
    assert_eq!(inspector_width(&mut rig), 0.0);
    follow_up_reaches_the_refresh_button(&mut rig, SIZE);
}

#[test]
fn an_inspector_that_was_closed_on_purpose_is_to_be_opened_from_the_view_menu() {
    let mut rig = refused_without_a_device(SIZE, false, false);
    assert_eq!(inspector_width(&mut rig), 0.0);
    assert_eq!(said(&mut rig), "No audio input. Choose View > Inspector.");
    menu_toggle(&mut rig, SIZE, "Inspector");
    follow_up_reaches_the_refresh_button(&mut rig, SIZE);
}

#[test]
fn a_closed_inspector_in_a_small_window_gets_both_steps_in_the_order_they_work() {
    let mut rig = refused_without_a_device(BROWSER_OPEN_SMALL, true, false);
    assert_eq!(
        said(&mut rig),
        "No audio input. Close the Browser, then choose View > Inspector."
    );
    menu_toggle(&mut rig, BROWSER_OPEN_SMALL, "Browser");
    menu_toggle(&mut rig, BROWSER_OPEN_SMALL, "Inspector");
    follow_up_reaches_the_refresh_button(&mut rig, BROWSER_OPEN_SMALL);

    let mut rig = refused_without_a_device((640, 400), false, false);
    assert_eq!(
        said(&mut rig),
        "No audio input. Widen the window, then choose View > Inspector."
    );
    rig.window.frame_in(SIZE, &[]);
    menu_toggle(&mut rig, SIZE, "Inspector");
    follow_up_reaches_the_refresh_button(&mut rig, SIZE);
}

#[test]
fn a_refusal_shown_while_the_inspector_was_hidden_reads_normally_once_it_is_back() {
    let mut rig = refused_without_a_device(NARROW, false, true);
    assert_ne!(rig.wb().inspector_note(), NO_DEVICE);
    rig.window.frame_in(SIZE, &[]);
    assert_eq!(rig.wb().inspector_note(), NO_DEVICE);
    rig.window.frame_in(NARROW, &[]);
    assert_ne!(rig.wb().inspector_note(), NO_DEVICE);
}

#[test]
fn a_lost_input_in_a_narrow_window_keeps_its_own_reason() {
    let mut rig = Rig::new();
    rig.select(1);
    record_in(&mut rig, NARROW);
    assert!(matches!(rig.activity(), RecordingActivity::Active(_)));
    rig.open_start(882);
    rig.window.frame_in(NARROW, &[]);
    assert_eq!(inspector_width(&mut rig), 0.0);
    let sink = lock(&rig.input).running.as_ref().unwrap().1.clone();
    sink(BackendEvent::Lost);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !rig.idle() {
        assert!(std::time::Instant::now() < deadline, "the take never ended");
        rig.window.poll();
        rig.window.frame_in(NARROW, &[]);
        std::thread::yield_now();
    }
    rig.assert_nothing_kept();
    let reason = LOST;
    assert_eq!(rig.wb().status_message().as_deref(), Some(reason));
    assert_eq!(rig.wb().inspector_note(), reason);
}

fn picture(rig: &mut Rig, name: &str, size: (u32, u32), scale: f32) {
    let dir = std::env::var_os("PURLOOM_REVIEW_DIR").map_or_else(
        || std::env::temp_dir().join("purloom-review"),
        PathBuf::from,
    );
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(name), rig.window.picture(size, scale)).unwrap();
}

#[test]
#[ignore = "writes review pictures to PURLOOM_REVIEW_DIR or the temp folder"]
fn review_recording_pictures() {
    let mut rig = Rig::new();
    picture(&mut rig, "20-record-no-track.png", SIZE, 1.0);
    rig.select(1);
    picture(&mut rig, "21-record-ready.png", SIZE, 1.0);
    rig.click_record();
    rig.output.render(480).unwrap();
    rig.clock.set(FIRST + 10 * MS);
    rig.feed(FIRST - 10 * MS, &frames_of_four(100_000));
    rig.pump();
    rig.pump();
    picture(&mut rig, "22-record-running.png", SIZE, 1.0);
    picture(&mut rig, "22b-record-running-small.png", (640, 400), 1.0);
    rig.window.key(Key::N, primary());
    picture(&mut rig, "23-record-gate.png", SIZE, 1.0);
    rig.window.plain(Key::Escape);
    rig.click_record();
    picture(&mut rig, "24-record-stopping.png", SIZE, 1.0);
    rig.finish_capture();
    rig.until(|window| window.wb().studio().recording_activity() == RecordingActivity::Idle);
    picture(&mut rig, "25-record-kept.png", SIZE, 1.0);
    assert_eq!(rig.window.export_through_the_file_menu(), Dialog::Export);
    picture(&mut rig, "26-export.png", SIZE, 1.0);
    picture(&mut rig, "27-export-small.png", (640, 400), 1.0);
    picture(&mut rig, "28-export-scale2.png", SIZE, 2.0);
    rig.window.plain(Key::Escape);
    let mut failing = Rig::new();
    lock(&failing.input).fail = Some(BackendError::Permission);
    failing.select(1);
    failing.click_record();
    picture(&mut failing, "29-record-failed.png", SIZE, 1.0);
}
