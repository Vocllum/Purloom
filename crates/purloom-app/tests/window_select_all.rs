mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use purloom_app::{ActionId, ActionTrigger, AppAction as A, Dialog};
use purloom_core::{save_to_string, ClipId, NoteId, TrackId};
use purloom_gfx::{Command, Point, Rect};
use purloom_ui::theme::{
    MENU_MIN_WIDTH, MENU_ROW_HEIGHT, MENU_SEPARATOR_HEIGHT, SPACE_3, TEXT_13, TEXT_DISABLED,
    TEXT_PRIMARY,
};
use purloom_ui::{Key, Modifiers, TextSystem, WidgetId};
use window_rig::{note, Window, SIZE};

const BAR: i64 = 3_840;

#[derive(Debug, PartialEq)]
struct Seen {
    note_clips: Vec<ClipId>,
    audio_clips: Vec<ClipId>,
    tracks: Vec<TrackId>,
    notes: Vec<NoteId>,
    steps: usize,
    edits: u64,
    dirty: bool,
    file: String,
}

fn seen(window: &mut Window) -> Seen {
    let notes = window.wb().selected_notes();
    let wb = window.wb();
    let selection = wb.editor().selection();
    Seen {
        note_clips: wb.selected_note_clips(),
        audio_clips: selection.clips.iter().copied().collect(),
        tracks: selection.tracks.iter().copied().collect(),
        notes,
        steps: wb.studio().history().undo_len(),
        edits: wb.studio().edits(),
        dirty: wb.studio().is_dirty(),
        file: save_to_string(wb.project()),
    }
}

fn nothing_selected(seen: &Seen) -> bool {
    seen.note_clips.is_empty()
        && seen.audio_clips.is_empty()
        && seen.tracks.is_empty()
        && seen.notes.is_empty()
}

fn assert_document_untouched(before: &Seen, after: &Seen) {
    assert_eq!(before.steps, after.steps, "an undo step was added");
    assert_eq!(before.edits, after.edits, "an edit was counted");
    assert_eq!(before.dirty, after.dirty, "the dirty flag moved");
    assert_eq!(before.file, after.file, "the project file text changed");
}

fn note_clip_ids(window: &mut Window) -> Vec<ClipId> {
    window.wb().project().note_clips().keys().copied().collect()
}

fn audio_clip_ids(window: &mut Window) -> Vec<ClipId> {
    window.wb().project().clips().keys().copied().collect()
}

fn at_rest(mut window: Window) -> Window {
    window.plain(Key::Escape);
    window.frame(&[]);
    assert_eq!(window.wb().dialog(), Dialog::None);
    assert_eq!(window.wb().detail(), None);
    assert!(window.wb().editor().renaming().is_none());
    let state = seen(&mut window);
    assert!(nothing_selected(&state), "{state:?}");
    window
}

fn note_only(tag: &str) -> Window {
    let mut window = Window::new(tag);
    window.create_project("Notes");
    let lead = window.add_track("Lead");
    window.add_synth(lead);
    let bass = window.add_track("Bass");
    window.add_synth(bass);
    let phrase = vec![note(0, 480, 60), note(960, 480, 64)];
    window.add_phrase(lead, 0, 2 * BAR, phrase);
    window.add_phrase(bass, BAR, BAR, vec![note(0, 480, 36)]);
    let mut window = at_rest(window);
    assert!(audio_clip_ids(&mut window).is_empty());
    assert_eq!(note_clip_ids(&mut window).len(), 2);
    window
}

fn tracks_only(tag: &str) -> Window {
    let mut window = Window::new(tag);
    window.create_project("Bare");
    window.add_track("One");
    window.add_track("Two");
    at_rest(window)
}

fn audio_only(tag: &str) -> Window {
    let mut window = Window::new(tag);
    window.create_project("Audio");
    window.import_three();
    let mut window = at_rest(window);
    assert!(note_clip_ids(&mut window).is_empty());
    assert_eq!(audio_clip_ids(&mut window).len(), 3);
    window
}

fn mixed(tag: &str) -> Window {
    let mut window = Window::new(tag);
    window.create_project("Mixed");
    window.import_three();
    let synth = window.add_track("Synth");
    window.add_synth(synth);
    window.add_phrase(synth, 0, 2 * BAR, vec![note(0, 480, 60)]);
    let mut window = at_rest(window);
    assert_eq!(audio_clip_ids(&mut window).len(), 3);
    assert_eq!(note_clip_ids(&mut window).len(), 1);
    window
}

fn press_select_all_key(window: &mut Window) {
    let mac = cfg!(target_os = "macos");
    let id = ActionId::from_app_action(A::SelectAll).unwrap();
    let chord = window
        .wb()
        .registry()
        .effective_triggers(&id)
        .iter()
        .find_map(|trigger| match trigger {
            ActionTrigger::Key(chord) if !(chord.off_mac && mac) => Some(*chord),
            _ => None,
        })
        .expect("a key bound to Select all");
    let key = chord.key.to_ui_key().expect("Select all UI key");
    let modifiers = Modifiers {
        shift: chord.shift == Some(true),
        control: chord.primary && !mac,
        alt: chord.alt,
        meta: chord.primary && mac,
    };
    window.key(key, modifiers);
}

fn edit_title(window: &mut Window) -> Rect {
    let strip = window.layout().strip;
    let mut text = TextSystem::bundled();
    let mut cell = |label: &str| text.layout(label, TEXT_13, None).width() + 2.0 * SPACE_3;
    let (file, edit) = (cell("File"), cell("Edit"));
    Rect::new(strip.x + file, strip.y, edit, strip.height)
}

fn select_all_row(title: Rect) -> Rect {
    let top = title.bottom() + 2.0 * MENU_ROW_HEIGHT + MENU_SEPARATOR_HEIGHT;
    Rect::new(title.x, top, MENU_MIN_WIDTH, MENU_ROW_HEIGHT)
}

fn open_edit_menu(window: &mut Window) -> Rect {
    let title = edit_title(window);
    window.click(title.center());
    select_all_row(title)
}

fn drawn_enabled(window: &mut Window, row: Rect) -> bool {
    window.now += 1.0 / 60.0;
    let scene = window
        .content
        .frame(&mut window.ui, SIZE, window.scale, window.now, &[]);
    let commands = scene.commands();
    let popup_top = row.y - 2.0 * MENU_ROW_HEIGHT - MENU_SEPARATOR_HEIGHT;
    let popup = commands
        .iter()
        .rposition(|command| {
            matches!(command, Command::PushClip(clip)
                if (clip.x - row.x).abs() < 1.0 && (clip.y - popup_top).abs() < 1.0)
        })
        .expect("the Edit menu is drawn open");
    let inks: Vec<_> = commands[popup..]
        .iter()
        .filter_map(|command| match command {
            Command::Mask { y, color, .. }
                if (*y as f32) >= row.y && (*y as f32) < row.bottom() =>
            {
                Some(*color)
            }
            _ => None,
        })
        .collect();
    assert!(!inks.is_empty(), "no text is drawn on the Select all row");
    if inks.iter().all(|ink| *ink == TEXT_DISABLED) {
        return false;
    }
    assert!(inks.contains(&TEXT_PRIMARY), "{inks:?}");
    true
}

fn choose_select_all_in_the_menu(window: &mut Window) -> bool {
    let row = open_edit_menu(window);
    let enabled = drawn_enabled(window, row);
    window.click(Point::new(row.x + 40.0, row.center().y));
    enabled
}

fn first_track_header(window: &mut Window) -> Point {
    let header = window.arrangement().headers[0].1;
    Point::new(header.x + 4.0, header.center().y)
}

#[test]
fn the_select_all_key_takes_every_note_clip_of_a_project_that_has_only_note_clips() {
    let mut window = note_only("select-all-key");
    let ids = note_clip_ids(&mut window);
    let before = seen(&mut window);
    press_select_all_key(&mut window);
    let after = seen(&mut window);
    assert_eq!(after.note_clips, ids);
    assert!(after.audio_clips.is_empty() && after.tracks.is_empty());
    assert_document_untouched(&before, &after);
}

#[test]
fn the_edit_menu_shows_select_all_enabled_in_a_project_that_has_only_note_clips() {
    let mut window = note_only("select-all-enabled");
    let row = open_edit_menu(&mut window);
    assert!(
        drawn_enabled(&mut window, row),
        "Edit > Select all is drawn disabled"
    );
}

#[test]
fn choosing_select_all_in_the_edit_menu_takes_what_its_key_takes_in_a_note_only_project() {
    let mut keyed = note_only("select-all-by-key");
    let ids = note_clip_ids(&mut keyed);
    let keyed_before = seen(&mut keyed);
    press_select_all_key(&mut keyed);
    let by_key = seen(&mut keyed);
    assert_eq!(by_key.note_clips, ids);

    let mut clicked = note_only("select-all-by-menu");
    let clicked_before = seen(&mut clicked);
    let enabled = choose_select_all_in_the_menu(&mut clicked);
    let by_menu = seen(&mut clicked);

    assert_eq!(
        by_menu.note_clips, by_key.note_clips,
        "choosing Edit > Select all did not select what the key selects"
    );
    assert!(enabled, "Edit > Select all is drawn disabled");
    assert_eq!(by_menu.audio_clips, by_key.audio_clips);
    assert_eq!(by_menu.tracks, by_key.tracks);
    assert_eq!(by_menu.notes, by_key.notes);
    assert_document_untouched(&keyed_before, &by_key);
    assert_document_untouched(&clicked_before, &by_menu);
}

#[test]
fn select_all_stays_disabled_and_idle_while_there_is_nothing_to_select() {
    let mut closed = Window::new("select-all-closed");
    let row = open_edit_menu(&mut closed);
    assert!(!drawn_enabled(&mut closed, row));

    let mut empty = Window::new("select-all-empty");
    empty.create_project("Empty");
    let empty = at_rest(empty);
    for mut window in [empty, tracks_only("select-all-bare")] {
        let before = seen(&mut window);
        press_select_all_key(&mut window);
        let keyed = seen(&mut window);
        assert!(nothing_selected(&keyed), "{keyed:?}");
        assert_document_untouched(&before, &keyed);

        assert!(!choose_select_all_in_the_menu(&mut window));
        window.plain(Key::Escape);
        window.frame(&[]);
        let clicked = seen(&mut window);
        assert!(nothing_selected(&clicked), "{clicked:?}");
        assert_document_untouched(&before, &clicked);
    }
}

#[test]
fn the_edit_menu_takes_every_audio_clip_as_before_in_a_project_without_note_clips() {
    let mut keyed = audio_only("select-all-audio-key");
    let ids = audio_clip_ids(&mut keyed);
    press_select_all_key(&mut keyed);
    let by_key = seen(&mut keyed);
    assert_eq!(by_key.audio_clips, ids);
    assert!(by_key.note_clips.is_empty());

    let mut clicked = audio_only("select-all-audio-menu");
    let before = seen(&mut clicked);
    assert!(choose_select_all_in_the_menu(&mut clicked));
    let by_menu = seen(&mut clicked);
    assert_eq!(by_menu.audio_clips, by_key.audio_clips);
    assert_eq!(by_menu.note_clips, by_key.note_clips);
    assert_eq!(by_menu.tracks, by_key.tracks);
    assert_document_untouched(&before, &by_menu);
}

#[test]
fn the_edit_menu_takes_both_kinds_of_clip_in_a_mixed_project_as_its_key_does() {
    let mut keyed = mixed("select-all-mixed-key");
    press_select_all_key(&mut keyed);
    let by_key = seen(&mut keyed);
    assert_eq!(by_key.audio_clips, audio_clip_ids(&mut keyed));
    assert_eq!(by_key.note_clips, note_clip_ids(&mut keyed));

    let mut clicked = mixed("select-all-mixed-menu");
    let before = seen(&mut clicked);
    assert!(choose_select_all_in_the_menu(&mut clicked));
    let by_menu = seen(&mut clicked);
    assert_eq!(by_menu.audio_clips, by_key.audio_clips);
    assert_eq!(by_menu.note_clips, by_key.note_clips);
    assert_eq!(by_menu.tracks, by_key.tracks);
    assert_document_untouched(&before, &by_menu);
}

#[test]
fn with_tracks_selected_the_menu_and_the_key_both_take_every_track_in_a_note_only_project() {
    let mut keyed = note_only("select-all-tracks-key");
    let at = first_track_header(&mut keyed);
    keyed.click(at);
    assert_eq!(seen(&mut keyed).tracks.len(), 1);
    press_select_all_key(&mut keyed);
    let by_key = seen(&mut keyed);
    assert_eq!(by_key.tracks.len(), 2);

    let mut clicked = note_only("select-all-tracks-menu");
    let at = first_track_header(&mut clicked);
    clicked.click(at);
    let before = seen(&mut clicked);
    assert_eq!(before.tracks.len(), 1);
    assert!(choose_select_all_in_the_menu(&mut clicked));
    let by_menu = seen(&mut clicked);
    assert_eq!(by_menu.tracks, by_key.tracks);
    assert_eq!(by_menu.note_clips, by_key.note_clips);
    assert_eq!(by_menu.audio_clips, by_key.audio_clips);
    assert_document_untouched(&before, &by_menu);
}

#[test]
fn a_focused_text_field_keeps_the_select_all_key_and_a_released_field_gives_it_back() {
    let mut window = note_only("select-all-field");
    let ids = note_clip_ids(&mut window);
    let before = seen(&mut window);
    window.ui.focus(WidgetId::new("rename-field"));
    press_select_all_key(&mut window);
    assert_eq!(seen(&mut window), before);

    window.ui.blur();
    press_select_all_key(&mut window);
    assert_eq!(seen(&mut window).note_clips, ids);
}

#[test]
fn a_focused_piano_roll_takes_its_notes_with_the_key_while_the_menu_row_is_enabled() {
    let mut window = note_only("select-all-roll");
    let lead = note_clip_ids(&mut window)[0];
    let center = window.clip_center(lead);
    window.double_click(center);
    window.frame(&[]);
    assert_eq!(window.wb().detail(), Some(lead));
    let inside = window.notes_point(100, 60);
    window.click(inside);
    assert_eq!(window.wb().selected_notes().len(), 1);

    let before = seen(&mut window);
    press_select_all_key(&mut window);
    let after = seen(&mut window);
    assert_eq!(after.notes.len(), 2, "every note of the open clip");
    assert_eq!(after.note_clips, before.note_clips);
    assert_eq!(after.audio_clips, before.audio_clips);

    let row = open_edit_menu(&mut window);
    assert!(drawn_enabled(&mut window, row));
}
