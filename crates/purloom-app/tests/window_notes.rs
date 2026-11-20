mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use purloom_core::{ClipId, TrackId};
use purloom_gfx::Point;
use purloom_ui::Key;
use window_rig::{note, path_in, primary, read_wav, Window};

const BAR: i64 = 3_840;

fn phrase_window(tag: &str) -> (Window, TrackId, ClipId) {
    let mut window = Window::new(tag);
    window.create_project("Notes");
    let track = window.add_track("Synth");
    window.add_synth(track);
    let notes = vec![note(0, 480, 60), note(960, 480, 64), note(1_920, 480, 67)];
    let clip = window.add_phrase(track, 0, 2 * BAR, notes);
    window.frame(&[]);
    (window, track, clip)
}

fn clip_of(window: &mut Window, id: ClipId) -> purloom_core::NoteClip {
    window
        .wb()
        .project()
        .note_clip(id)
        .expect("a note clip")
        .clone()
}

fn open_editor(window: &mut Window, clip: ClipId) {
    let center = window.clip_center(clip);
    window.double_click(center);
    window.frame(&[]);
    assert_eq!(window.wb().detail(), Some(clip));
    assert!(window.wb().last_frame().unwrap().notes.is_some());
}

#[test]
fn a_note_clip_is_drawn_in_the_arrangement_and_a_click_selects_it_and_its_track() {
    let (mut window, track, clip) = phrase_window("clip-select");
    let center = window.clip_center(clip);
    window.click(center);
    assert_eq!(window.wb().selected_note_clips(), vec![clip]);
    let tracks = window.wb().editor().selection().tracks.clone();
    assert!(tracks.contains(&track));
    let empty = Point::new(center.x, center.y + 200.0);
    window.click(empty);
    assert!(window.wb().selected_note_clips().is_empty());
}

#[test]
fn dragging_a_note_clip_moves_it_across_tracks_on_the_grid_in_one_undo_step() {
    let (mut window, first, clip) = phrase_window("clip-move");
    let second = window.add_track("Second");
    window.frame(&[]);
    let before = clip_of(&mut window, clip);
    assert_eq!(before.track, first);
    let from = window.clip_center(clip);
    let to = Point::new(from.x + 123.0, from.y + 72.0);
    let steps = window.wb().studio().history().undo_len();
    window.drag(from, to);
    let after = clip_of(&mut window, clip);
    assert_eq!(after.track, second);
    assert!(after.start.0 > 0 && after.start.0 % 15 == 0, "{after:?}");
    assert_eq!(after.length, before.length);
    assert_eq!(after.notes(), before.notes());
    assert_eq!(window.wb().studio().history().undo_len(), steps + 1);
    assert!(window.wb().undo().changed);
    assert_eq!(clip_of(&mut window, clip).track, first);
    assert_eq!(clip_of(&mut window, clip).start, before.start);
}

#[test]
fn the_right_edge_of_a_note_clip_resizes_it() {
    let (mut window, _, clip) = phrase_window("clip-resize");
    let before = clip_of(&mut window, clip);
    let center = window.clip_center(clip);
    let rect = window
        .arrangement()
        .clips
        .iter()
        .find(|(id, _)| *id == clip.0)
        .map(|(_, rect)| *rect)
        .unwrap();
    let edge = Point::new(rect.right() - 2.0, center.y);
    let to = Point::new(edge.x - 150.0, edge.y);
    window.drag(edge, to);
    let after = clip_of(&mut window, clip);
    assert!(after.length.0 < before.length.0, "{after:?}");
    assert_eq!(after.start, before.start);
    assert!(window.wb().undo().changed);
    assert_eq!(clip_of(&mut window, clip).length, before.length);
}

#[test]
fn delete_removes_the_selected_note_clip_but_not_its_track_and_undo_restores_it() {
    let (mut window, track, clip) = phrase_window("clip-delete");
    let center = window.clip_center(clip);
    window.click(center);
    window.plain(Key::Delete);
    assert!(window.wb().project().note_clip(clip).is_none());
    assert!(window.wb().project().tracks().iter().any(|t| t.id == track));
    assert!(window.wb().undo().changed);
    assert_eq!(clip_of(&mut window, clip).notes().len(), 3);
}

#[test]
fn control_d_duplicates_a_note_clip_with_its_notes_as_one_undo_step() {
    let (mut window, track, clip) = phrase_window("clip-duplicate");
    let center = window.clip_center(clip);
    window.click(center);
    let undo = window.wb().studio().history().undo_len();
    window.key(Key::D, primary());
    let clips: Vec<_> = window
        .wb()
        .project()
        .track_note_clips(track)
        .cloned()
        .collect();
    assert_eq!(clips.len(), 2, "{clips:?}");
    let copy = clips.iter().find(|c| c.id != clip).unwrap();
    assert_eq!(copy.start.0, 2 * BAR);
    assert_eq!(copy.notes().len(), 3);
    assert_eq!(window.wb().studio().history().undo_len(), undo + 1);
    assert!(window.wb().undo().changed);
    assert_eq!(window.wb().project().track_note_clips(track).count(), 1);
}

#[test]
fn a_double_click_opens_the_note_editor_in_the_dock_and_the_close_button_closes_it() {
    let (mut window, _, clip) = phrase_window("clip-dock");
    open_editor(&mut window, clip);
    let layout = window.layout();
    assert!(layout.dock.height > 0.0);
    let close = Point::new(
        layout.dock.right() - 12.0 - 12.0,
        layout.dock.y + 8.0 + 12.0,
    );
    window.click(close);
    assert_eq!(window.wb().detail(), None);
    assert_eq!(window.layout().dock.height, 0.0);
}

#[test]
fn the_note_editor_writes_moves_resizes_and_deletes_notes_and_each_step_undoes() {
    let (mut window, _, clip) = phrase_window("editor-edit");
    open_editor(&mut window, clip);
    let step = window.notes_step();
    let created_at = window.notes_point(3_000, 62);
    window.double_click(created_at);
    let notes = clip_of(&mut window, clip).notes().to_vec();
    assert_eq!(notes.len(), 4, "{notes:?}");
    let made = *notes.iter().find(|n| n.key == 62).expect("the new note");
    assert_eq!(made.start.0 % step, 0);
    assert_eq!(made.length.0, step);
    assert_eq!(window.wb().selected_notes(), vec![made.id]);

    let grab = window.notes_point(made.start.0 + made.length.0 / 2, 62);
    let to = window.notes_point(made.start.0 + made.length.0 / 2 + 960, 66);
    window.drag(grab, to);
    let moved = *clip_of(&mut window, clip)
        .notes()
        .iter()
        .find(|n| n.id == made.id)
        .expect("the same id");
    assert_eq!(moved.key, 66);
    assert!(moved.start.0 > made.start.0, "{moved:?}");
    assert_eq!(moved.length, made.length);

    let right = window.notes_point(moved.start.0 + moved.length.0, 66);
    let right = Point::new(right.x - 2.0, right.y);
    let wider = window.notes_point(moved.start.0 + moved.length.0 + 960, 66);
    window.drag(right, wider);
    let resized = *clip_of(&mut window, clip)
        .notes()
        .iter()
        .find(|n| n.id == made.id)
        .unwrap();
    assert!(resized.length.0 > moved.length.0, "{resized:?}");
    assert_eq!(resized.start, moved.start);

    window.plain(Key::Delete);
    assert_eq!(clip_of(&mut window, clip).notes().len(), 3);

    let find = |window: &mut Window| {
        clip_of(window, clip)
            .notes()
            .iter()
            .find(|n| n.id == made.id)
            .copied()
    };
    assert!(window.wb().undo().changed);
    assert_eq!(find(&mut window), Some(resized));
    assert!(window.wb().undo().changed);
    assert_eq!(find(&mut window), Some(moved));
    assert!(window.wb().undo().changed);
    assert_eq!(find(&mut window), Some(made));
    assert!(window.wb().undo().changed);
    assert_eq!(find(&mut window), None);
    assert_eq!(clip_of(&mut window, clip).notes().len(), 3);
}

#[test]
fn notes_written_in_the_editor_sound_in_the_export() {
    let mut window = Window::new("editor-sound");
    window.create_project("Sound");
    let track = window.add_track("Synth");
    window.add_synth(track);
    let clip = window.add_phrase(track, 0, 2 * BAR, Vec::new());
    window.frame(&[]);
    open_editor(&mut window, clip);
    let at = window.notes_point(480, 64);
    window.double_click(at);
    assert_eq!(clip_of(&mut window, clip).notes().len(), 1);
    window.audio_ready();
    assert_eq!(
        window.export_through_the_file_menu(),
        purloom_app::Dialog::Export
    );
    let (title, _) = window.finish_export();
    assert_eq!(title, "Export finished");
    let samples = read_wav(&path_in(&window, "Sound/mixdown.wav"));
    let peak = samples
        .iter()
        .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
    assert!(peak > 0.05, "{peak}");
}

fn right_click(window: &mut Window, at: Point) {
    window.frame(&[purloom_ui::Event::PointerMoved(at)]);
    window.frame(&[purloom_ui::Event::ButtonPressed {
        button: purloom_ui::Button::Secondary,
        at,
        modifiers: purloom_ui::Modifiers::default(),
    }]);
    window.frame(&[purloom_ui::Event::ButtonReleased {
        button: purloom_ui::Button::Secondary,
        at,
    }]);
    window.frame(&[]);
}

fn synth_window(tag: &str) -> (Window, TrackId) {
    let mut window = Window::new(tag);
    window.create_project("Clips");
    let track = window.add_track("Synth");
    window.add_synth(track);
    window.frame(&[]);
    (window, track)
}

#[test]
fn the_empty_area_menu_adds_a_note_clip_on_that_track_opens_it_and_undo_removes_it() {
    let (mut window, track) = synth_window("clip-add-context");
    let layout = window.arrangement().layout;
    let header = window.arrangement().headers[0].1;
    let at = Point::new(layout.rows.x + 360.0, header.center().y);
    let steps = window.wb().studio().history().undo_len();
    right_click(&mut window, at);
    window.click(Point::new(at.x + 40.0, at.y + 9.0 + 12.0));

    let clips: Vec<_> = window
        .wb()
        .project()
        .note_clips()
        .values()
        .cloned()
        .collect();
    assert_eq!(clips.len(), 1, "{clips:?}");
    let made = &clips[0];
    assert_eq!(made.track, track);
    assert_eq!(made.length.0, BAR);
    assert!(made.notes().is_empty());
    assert_eq!(window.wb().studio().history().undo_len(), steps + 1);
    assert_eq!(window.wb().selected_note_clips(), vec![made.id]);
    assert_eq!(window.wb().detail(), Some(made.id));
    assert!(window.wb().last_frame().unwrap().notes.is_some());
    let viewport = window.wb().view_state().viewport;
    let expected = viewport.px_to_tick(f64::from(at.x - layout.rows.x)) as i64;
    assert!(
        (made.start.0 - expected).abs() <= BAR / 2,
        "{} near {expected}",
        made.start.0
    );

    assert!(window.wb().undo().changed);
    assert!(window.wb().project().note_clips().is_empty());
    assert!(window.wb().redo().changed);
    assert_eq!(window.wb().project().note_clips().len(), 1);
}

#[test]
fn the_add_menu_command_puts_a_note_clip_at_the_start_marker_on_the_current_track() {
    let (mut window, track) = synth_window("clip-add-menu");
    window.select_track_row(0);
    let steps = window.wb().studio().history().undo_len();
    assert!(window.wb().run_menu_item("Add", "Note clip"));
    window.frame(&[]);
    let clips: Vec<_> = window
        .wb()
        .project()
        .note_clips()
        .values()
        .cloned()
        .collect();
    assert_eq!(clips.len(), 1);
    assert_eq!(clips[0].track, track);
    assert_eq!(clips[0].start.0, 0);
    assert_eq!(window.wb().studio().history().undo_len(), steps + 1);
    assert_eq!(window.wb().detail(), Some(clips[0].id));

    let center = window.clip_center(clips[0].id);
    window.double_click(center);
    assert!(window.wb().last_frame().unwrap().notes.is_some());
}

#[test]
fn adding_a_note_clip_without_any_track_says_why() {
    let mut window = Window::new("clip-add-none");
    window.create_project("Empty");
    assert!(window.wb().run_menu_item("Add", "Note clip"));
    window.frame(&[]);
    assert!(window.wb().project().note_clips().is_empty());
    let said = window.wb().status_message().unwrap_or_default();
    assert!(said.contains("Add a track"), "{said:?}");
}
