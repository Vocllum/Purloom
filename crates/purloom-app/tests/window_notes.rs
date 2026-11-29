mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use purloom_app::studio::PreviewState;
use purloom_app::{ActionId, ActionKey, ActionRegistry, AppAction, Content, Dialog, ViewContext};
use purloom_core::{save_to_string, AssetId, ClipId, Note, Tick, TrackId};
use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui::theme::{SPACE_4, TOAST_BOTTOM_CLEARANCE, TOAST_HEIGHT};
use purloom_ui::views::{browser_preview_rect, NotesTool};
use purloom_ui::{Button, Event, Key, Modifiers, Slider, WidgetId};
use window_rig::{note, path_in, primary, read_wav, shifted, Window, SIZE};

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

fn undo_len(window: &mut Window) -> usize {
    window.wb().history().undo_len()
}

fn note_with_key(window: &mut Window, clip: ClipId, key: u8) -> Note {
    *clip_of(window, clip)
        .notes()
        .iter()
        .find(|note| note.key == key)
        .expect("a note on the expected key")
}

fn tool_buttons(window: &mut Window) -> Vec<(Rect, bool)> {
    window.now += 1.0 / 60.0;
    let scene = window
        .content
        .frame(&mut window.ui, SIZE, window.scale, window.now, &[]);
    let strip = window
        .wb()
        .last_frame()
        .and_then(|frame| frame.notes.as_ref())
        .expect("the note editor is shown")
        .tools_strip;
    let mut buttons: Vec<_> = scene
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::Gradient { rect, bottom, .. }
                if rect.x >= strip.x
                    && rect.y >= strip.y
                    && rect.right() <= strip.right()
                    && rect.bottom() <= strip.bottom() =>
            {
                Some((*rect, bottom.b > bottom.r))
            }
            _ => None,
        })
        .collect();
    buttons.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));
    assert_eq!(buttons.len(), 3, "{buttons:?}");
    buttons
}

fn assert_tool(window: &mut Window, expected: NotesTool) {
    let flags = tool_buttons(window).into_iter().map(|(_, active)| active);
    let expected =
        [NotesTool::Select, NotesTool::Draw, NotesTool::Erase].map(|tool| tool == expected);
    assert_eq!(flags.collect::<Vec<_>>(), expected);
}

fn begin_drag(window: &mut Window, from: Point, to: Point) {
    window.frame(&[
        Event::PointerMoved(from),
        Event::PointerPressed {
            at: from,
            modifiers: Modifiers::default(),
        },
        Event::PointerMoved(to),
    ]);
    assert!(window.ui.is_dragging());
}

fn key_down(key: Key) -> Event {
    Event::Key {
        key,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::default(),
    }
}

fn primary_down(at: Point) -> Event {
    Event::PointerPressed {
        at,
        modifiers: Modifiers::default(),
    }
}

fn secondary_down(at: Point) -> Event {
    Event::ButtonPressed {
        button: Button::Secondary,
        at,
        modifiers: Modifiers::default(),
    }
}

fn secondary_up(at: Point) -> Event {
    Event::ButtonReleased {
        button: Button::Secondary,
        at,
    }
}

fn tool_key_then_right_click(window: &mut Window, key: Key, at: Point) {
    window.frame(&[
        key_down(key),
        Event::PointerMoved(at),
        secondary_down(at),
        secondary_up(at),
    ]);
}

fn open_browser(window: &mut Window) {
    assert!(window.wb().run_menu_item("View", "Browser"));
    window.frame(&[]);
    assert!(window.layout().browser.width > 0.0, "the browser opened");
}

fn preview_button(window: &mut Window, name: &str) -> Point {
    let index = window
        .wb()
        .browser_entries()
        .iter()
        .position(|entry| entry.name == name)
        .unwrap_or_else(|| panic!("no browser row named {name}"));
    let browser = window.layout().browser;
    let body = Rect::new(
        browser.x,
        browser.y + 28.0,
        browser.width,
        (browser.height - 28.0).max(0.0),
    );
    let list_top = body.y + 8.0 + 18.0 + 8.0 + 28.0 + 8.0;
    let list_center = Point::new(body.x + 80.0, list_top + 60.0);
    for _ in 0..20 {
        let scroll = window.wb().browser_scroll();
        let rect = browser_preview_rect(body, index, scroll);
        if rect.y >= list_top && rect.bottom() <= body.bottom() - 164.0 {
            return rect.center();
        }
        let dir = if rect.y < list_top { -4.0 } else { 4.0 };
        window.wheel_at(list_center, dir);
    }
    let scroll = window.wb().browser_scroll();
    browser_preview_rect(body, index, scroll).center()
}

fn asset_named(window: &mut Window, name: &str) -> AssetId {
    let assets = window.wb().project().assets();
    let found = assets.values().find(|asset| asset.rel_path.ends_with(name));
    found.map(|asset| asset.id).expect("an imported asset")
}

fn slider_frame(window: &mut Window, rect: Rect, events: &[Event]) -> Option<f32> {
    window.now += 1.0 / 60.0;
    let area = Rect::new(0.0, 0.0, SIZE.0 as f32, SIZE.1 as f32);
    let Content::Workbench(workbench) = &mut window.content else {
        panic!("expected the workbench");
    };
    window.ui.begin_frame(SIZE.0, SIZE.1, window.now, events);
    workbench.frame(&mut window.ui, area, events);
    let slider = Slider {
        value: 0.5,
        default: 0.5,
        bipolar: false,
        color: Color::rgb(0x8E, 0x9B, 0x88),
    };
    let id = WidgetId::new("test.keeping-slider");
    let reply = window.ui.slider_keeping_focus(id, rect, &slider);
    window.ui.end_frame();
    reply.changed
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
    let close = window.dock_close_point();
    window.click(close);
    assert_eq!(window.wb().detail(), None);
    assert_eq!(window.layout().dock.height, 0.0);
}

#[test]
fn the_note_editor_writes_moves_resizes_and_deletes_notes_and_each_step_undoes() {
    let (mut window, _, clip) = phrase_window("editor-edit");
    open_editor(&mut window, clip);
    assert_tool(&mut window, NotesTool::Draw);
    let step = window.notes_step();
    let created_at = window.notes_point(3_000, 62);
    window.click(created_at);
    let notes = clip_of(&mut window, clip).notes().to_vec();
    assert_eq!(notes.len(), 4, "{notes:?}");
    let made = *notes.iter().find(|n| n.key == 62).expect("the new note");
    assert_eq!(made.start.0 % step, 0);
    assert_eq!(made.length.0, step);
    assert_eq!(made.velocity, 100);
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
    window.click(at);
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
    window.frame(&[Event::PointerMoved(at)]);
    window.frame(&[Event::ButtonPressed {
        button: Button::Secondary,
        at,
        modifiers: Modifiers::default(),
    }]);
    window.frame(&[Event::ButtonReleased {
        button: Button::Secondary,
        at,
    }]);
    window.frame(&[]);
}

#[test]
fn draw_snaps_a_rapid_double_tap_to_one_note_and_right_click_erases_it_in_one_step() {
    let (mut window, _, clip) = phrase_window("draw-double-tap");
    open_editor(&mut window, clip);
    let existing = window.notes_point(100, 60);
    window.click(existing);
    let before = undo_len(&mut window);
    let step = window.notes_step();
    let snapped = (3_000 / step + 1) * step;
    let at = window.notes_point(snapped - step / 4, 62);
    window.double_click(at);
    let made = note_with_key(&mut window, clip, 62);
    assert_eq!(made.start, Tick(snapped));
    assert_eq!(made.length, Tick(480));
    assert_eq!(window.wb().selected_notes(), [made.id]);
    assert_eq!(clip_of(&mut window, clip).notes().len(), 4);
    assert_eq!(undo_len(&mut window), before + 1);

    assert!(window.wb().undo().changed);
    assert_eq!(clip_of(&mut window, clip).notes().len(), 3);
    assert!(window.wb().redo().changed);
    assert_eq!(note_with_key(&mut window, clip, 62), made);

    let hit = window.notes_point(made.start.0 + made.length.0 / 2, made.key);
    right_click(&mut window, hit);
    assert_eq!(clip_of(&mut window, clip).notes().len(), 3);
    assert!(window.wb().selected_notes().is_empty());
    assert_eq!(undo_len(&mut window), before + 2);
    assert!(window.wb().undo().changed);
    assert_eq!(note_with_key(&mut window, clip, 62), made);
}

#[test]
fn draw_uses_the_clicked_length_without_dirtying_the_project_or_persisting_the_preference() {
    let (mut window, track) = synth_window("draw-length-session");
    let clip = window.add_phrase(track, 0, 2 * BAR, vec![note(0, 713, 60)]);
    window.key(Key::S, primary());
    window.settle();
    open_editor(&mut window, clip);
    let before = undo_len(&mut window);
    let original = clip_of(&mut window, clip);
    let saved = save_to_string(window.wb().project());
    let at = window.notes_point(100, 60);
    window.click(at);
    assert_eq!(save_to_string(window.wb().project()), saved);
    assert_eq!(undo_len(&mut window), before);
    assert!(!window.wb().studio().is_dirty());

    let close = window.layout().dock;
    window.click(Point::new(close.right() - 24.0, close.y + 20.0));
    open_editor(&mut window, clip);
    let at = window.notes_point(2_400, 62);
    window.click(at);
    assert_eq!(note_with_key(&mut window, clip, 62).length, Tick(713));
    assert!(window.wb().undo().changed);
    assert_eq!(clip_of(&mut window, clip), original);
    assert!(!window.wb().studio().is_dirty());

    let mut reopened = Window::new("draw-length-reopened");
    reopened.frame(&[Event::FilesDropped(vec![path_in(&window, "Clips")])]);
    reopened.settle();
    open_editor(&mut reopened, clip);
    let at = reopened.notes_point(2_400, 62);
    let step = reopened.notes_step();
    reopened.click(at);
    assert_eq!(note_with_key(&mut reopened, clip, 62).length, Tick(step));
}

#[test]
fn draw_marquee_replaces_selection_with_primary_and_extends_it_with_shift() {
    let (mut window, _, clip) = phrase_window("draw-marquee");
    open_editor(&mut window, clip);
    let before = undo_len(&mut window);
    let existing = window.notes_point(100, 60);
    window.click(existing);
    let from = window.notes_point(800, 65);
    let to = window.notes_point(1_600, 63);
    window.drag_with(from, to, primary());
    let second = note_with_key(&mut window, clip, 64).id;
    assert_eq!(window.wb().selected_notes(), [second]);

    let from = window.notes_point(1_750, 68);
    let to = window.notes_point(2_450, 66);
    window.drag_with(from, to, shifted());
    let third = note_with_key(&mut window, clip, 67).id;
    assert_eq!(window.wb().selected_notes(), [second, third]);
    assert_eq!(undo_len(&mut window), before);
}

#[test]
fn draw_shift_inverts_snapping_with_either_snap_setting() {
    let (mut window, _, clip) = phrase_window("draw-invert-snap");
    open_editor(&mut window, clip);
    let step = window.notes_step();
    let snapped = (3_000 / step + 1) * step;
    let off_grid = snapped - step / 4;
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    let at = window.notes_point(off_grid, 62);
    window.click_with(at, shift);
    assert_eq!(note_with_key(&mut window, clip, 62).start, Tick(off_grid));

    assert!(window.wb().run_menu_item("View", "Snap to grid"));
    let at = window.notes_point(off_grid, 63);
    window.click(at);
    assert_eq!(note_with_key(&mut window, clip, 63).start, Tick(off_grid));
    let at = window.notes_point(off_grid, 65);
    window.click_with(at, shift);
    assert_eq!(note_with_key(&mut window, clip, 65).start, Tick(snapped));
}

#[test]
fn draw_drag_commits_at_release_and_closing_the_dock_discards_a_held_note() {
    let (mut window, _, clip) = phrase_window("draw-drag-close");
    open_editor(&mut window, clip);
    let before = undo_len(&mut window);
    let from = window.notes_point(2_880, 61);
    let to = window.notes_point(3_840, 62);
    begin_drag(&mut window, from, to);
    assert_eq!(clip_of(&mut window, clip).notes().len(), 3);
    assert_eq!(undo_len(&mut window), before);
    window.frame(&[Event::PointerReleased { at: to }]);
    assert_eq!(note_with_key(&mut window, clip, 62).start, Tick(3_840));
    assert_eq!(undo_len(&mut window), before + 1);

    let from = window.notes_point(4_800, 63);
    let to = window.notes_point(5_760, 63);
    begin_drag(&mut window, from, to);
    let dock = window.layout().dock;
    window.click(Point::new(dock.right() - 24.0, dock.y + 20.0));
    assert_eq!(window.wb().detail(), None);
    window.frame(&[Event::PointerReleased { at: to }]);
    open_editor(&mut window, clip);
    assert!(!window.ui.is_dragging());
    assert_eq!(clip_of(&mut window, clip).notes().len(), 4);
    assert_eq!(undo_len(&mut window), before + 1);
}

#[test]
fn erase_previews_distinct_hits_and_undoes_the_entire_drag_at_once() {
    let (mut window, track) = synth_window("erase-drag");
    let rows = vec![note(0, 480, 60), note(960, 480, 60), note(1_920, 480, 60)];
    let clip = window.add_phrase(track, 0, 2 * BAR, rows);
    open_editor(&mut window, clip);
    let first = window.notes_point(100, 60);
    let last = window.notes_point(2_100, 60);
    window.click(first);
    window.plain(Key::Digit3);
    let before = undo_len(&mut window);
    let original = clip_of(&mut window, clip);
    begin_drag(&mut window, first, last);
    assert_eq!(clip_of(&mut window, clip), original);
    assert_eq!(undo_len(&mut window), before);
    assert!(window
        .wb()
        .last_frame()
        .unwrap()
        .notes
        .as_ref()
        .unwrap()
        .notes
        .is_empty());
    window.frame(&[Event::Focus(false)]);
    assert_eq!(clip_of(&mut window, clip), original);
    assert_eq!(undo_len(&mut window), before);
    window.frame(&[Event::Focus(true)]);
    begin_drag(&mut window, first, last);
    window.frame(&[
        Event::PointerMoved(first),
        Event::PointerReleased { at: first },
    ]);
    assert!(clip_of(&mut window, clip).notes().is_empty());
    assert_eq!(undo_len(&mut window), before + 1);
    assert!(window.wb().undo().changed);
    assert_eq!(clip_of(&mut window, clip), original);
    assert!(window.wb().redo().changed);
    assert!(clip_of(&mut window, clip).notes().is_empty());
}

#[test]
fn select_button_keeps_empty_single_click_and_double_click_behaviors() {
    let (mut window, _, clip) = phrase_window("select-tool");
    open_editor(&mut window, clip);
    let select = tool_buttons(&mut window)[0].0.center();
    window.click(select);
    assert_tool(&mut window, NotesTool::Select);
    let existing = window.notes_point(100, 60);
    window.click(existing);
    let at = window.notes_point(3_000, 62);
    let before = undo_len(&mut window);
    window.click(at);
    assert!(window.wb().selected_notes().is_empty());
    assert_eq!(undo_len(&mut window), before);
    window.wait(0.5);
    window.double_click(at);
    assert_eq!(clip_of(&mut window, clip).notes().len(), 4);
    assert_eq!(undo_len(&mut window), before + 1);
}

#[test]
fn note_tool_shortcuts_are_scoped_to_the_focused_dock_and_leave_text_input_alone() {
    let (mut window, _, clip) = phrase_window("note-tool-focus");
    open_editor(&mut window, clip);
    window.plain(Key::Digit1);
    assert_tool(&mut window, NotesTool::Draw);

    let note = window.notes_point(100, 60);
    window.click(note);
    window.plain(Key::Digit1);
    assert_tool(&mut window, NotesTool::Select);
    window.plain(Key::Digit2);
    assert_tool(&mut window, NotesTool::Draw);
    window.plain(Key::Digit3);
    assert_tool(&mut window, NotesTool::Erase);

    let transport = window.layout().transport;
    let tempo = Point::new(
        transport.x + 450.0,
        transport.y + (transport.height - 1.0) / 2.0,
    );
    window.click(tempo);
    assert!(window.ui.wants_keyboard());
    window.key(Key::A, primary());
    window.frame(&[
        key_down(Key::Digit1),
        Event::Text("1".to_owned()),
        key_down(Key::Digit2),
        Event::Text("2".to_owned()),
        key_down(Key::Digit3),
        Event::Text("3".to_owned()),
        key_down(Key::Enter),
    ]);
    assert_eq!(
        window
            .wb()
            .project()
            .tempo_map()
            .tempo_at(Tick(0))
            .milli_bpm(),
        123_000
    );
    assert_tool(&mut window, NotesTool::Erase);

    let draw = tool_buttons(&mut window)[1].0.center();
    window.click(draw);
    let width_px = f64::from(window.layout().page.width);
    let view = window.wb().view_state();
    let ctx = ViewContext {
        viewport: view.viewport,
        width_px,
        grid: view.grid,
        mac: cfg!(target_os = "macos"),
    };
    let applied = window
        .wb()
        .perform(AppAction::SetNotesTool(NotesTool::Erase), ctx);
    assert!(!applied.changed);
    window.frame(&[
        Event::PointerMoved(note),
        Event::PointerPressed {
            at: note,
            modifiers: Modifiers::default(),
        },
        Event::PointerReleased { at: note },
    ]);
    assert_eq!(clip_of(&mut window, clip).notes().len(), 2);
    assert_tool(&mut window, NotesTool::Erase);
}

#[test]
fn saved_global_binding_displaces_the_tool_default_and_shows_one_notice() {
    let (mut window, _, clip) = phrase_window("note-tool-conflict");
    open_editor(&mut window, clip);
    let path = path_in(&window, "shortcuts.json");
    std::fs::write(&path, r#"{"version":1,"bindings":[{"command":"toggle_snap","keys":["1"]},{"command":"notes_tool_select","keys":["4"]}]}"#).unwrap();
    let explicit = ActionRegistry::load_shortcuts(&path).unwrap();
    assert!(explicit
        .effective_triggers(&ActionId::builtin("notes_tool_select"))
        .iter()
        .any(|trigger| matches!(
            trigger,
            purloom_app::ActionTrigger::Key(chord) if chord.key == ActionKey::Digit4
        )));

    std::fs::write(
        &path,
        r#"{"version":1,"bindings":[{"command":"toggle_snap","keys":["1"]}]}"#,
    )
    .unwrap();
    let registry = ActionRegistry::load_shortcuts(&path).unwrap();
    let toasts = window.wb().toast_count();
    window.wb().apply_registry(registry.clone());
    window.wb().apply_registry(registry);
    assert_eq!(window.wb().toast_count(), toasts + 1);

    let at = window.notes_point(100, 60);
    window.click(at);
    let snap = window.wb().editor().snap.enabled;
    window.plain(Key::Digit1);
    assert_eq!(window.wb().editor().snap.enabled, !snap);
    assert_tool(&mut window, NotesTool::Draw);
    window.plain(Key::Digit3);
    assert_tool(&mut window, NotesTool::Erase);

    window.wb().apply_registry(explicit);
    let draw = tool_buttons(&mut window)[1].0.center();
    window.click(draw);
    window.plain(Key::Digit4);
    assert_tool(&mut window, NotesTool::Select);
}

#[test]
fn changing_tools_consumes_the_cancel_of_an_in_progress_velocity_drag_in_both_directions() {
    let (mut window, _, clip) = phrase_window("tool-cancel-velocity");
    open_editor(&mut window, clip);
    let before = undo_len(&mut window);
    let note = note_with_key(&mut window, clip, 60);
    let lane = window
        .wb()
        .last_frame()
        .unwrap()
        .notes
        .as_ref()
        .unwrap()
        .layout
        .lane;
    let x = lane.x + window.wb().notes_viewport().tick_to_px(note.start.0 as f64) + 2.0;
    let from = Point::new(x, lane.center().y);
    let low = Point::new(x, lane.bottom() - 8.0);
    let high = Point::new(x, lane.y + 8.0);

    begin_drag(&mut window, from, low);
    assert_eq!(window.wb().selected_notes(), [note.id]);
    assert!(window.wb().notes_gesture_active());
    window.frame(&[key_down(Key::Digit1), Event::PointerReleased { at: low }]);
    assert_tool(&mut window, NotesTool::Select);
    assert!(!window.ui.is_dragging());
    assert!(!window.wb().notes_gesture_active());
    assert_eq!(note_with_key(&mut window, clip, 60), note);
    assert_eq!(undo_len(&mut window), before);

    window.drag(from, low);
    let lowered = note_with_key(&mut window, clip, 60);
    assert_ne!(lowered.velocity, note.velocity);
    assert_eq!(undo_len(&mut window), before + 1);

    begin_drag(&mut window, from, high);
    assert!(window.wb().notes_gesture_active());
    window.frame(&[key_down(Key::Digit2), Event::PointerReleased { at: high }]);
    assert_tool(&mut window, NotesTool::Draw);
    assert!(!window.ui.is_dragging());
    assert!(!window.wb().notes_gesture_active());
    assert_eq!(note_with_key(&mut window, clip, 60), lowered);
    assert_eq!(undo_len(&mut window), before + 1);

    window.drag(from, high);
    let raised = note_with_key(&mut window, clip, 60);
    assert_ne!(raised.velocity, lowered.velocity);
    assert_eq!(undo_len(&mut window), before + 2);
}

#[test]
fn a_right_press_the_ui_rejects_neither_focuses_the_dock_nor_cancels_an_arrangement_drag() {
    let (mut window, _, clip) = phrase_window("rejected-right-press");
    let second = window.add_track("Second");
    window.frame(&[]);
    open_editor(&mut window, clip);
    let before = undo_len(&mut window);
    let from = window.clip_center(clip);
    let started = Point::new(from.x + 40.0, from.y + 40.0);
    let to = Point::new(from.x + 123.0, from.y + 72.0);
    let inside = window.notes_point(100, 60);
    window.frame(&[Event::PointerMoved(from)]);
    window.frame(&[primary_down(from)]);
    window.frame(&[Event::PointerMoved(started)]);
    window.frame(&[Event::PointerMoved(inside)]);
    window.frame(&[secondary_down(inside)]);
    window.frame(&[key_down(Key::Digit1)]);
    assert!(window.ui.is_dragging());
    window.frame(&[secondary_up(inside)]);
    window.frame(&[Event::PointerMoved(to)]);
    window.frame(&[Event::PointerReleased { at: to }]);
    window.frame(&[]);
    assert_eq!(clip_of(&mut window, clip).track, second);
    assert_eq!(clip_of(&mut window, clip).notes().len(), 3);
    assert_eq!(undo_len(&mut window), before + 1);
    assert_tool(&mut window, NotesTool::Draw);
}

#[test]
fn opening_another_clip_does_not_cancel_the_arrangement_drag_that_press_just_began() {
    let (mut window, track, shown) = phrase_window("clip-switch-drag");
    let other = window.add_phrase(track, 3 * BAR, BAR, vec![note(0, 480, 62)]);
    let second = window.add_track("Second");
    window.frame(&[]);
    open_editor(&mut window, shown);
    let before = undo_len(&mut window);
    let at = window.clip_center(other);
    let to = Point::new(at.x - 123.0, at.y + 72.0);
    window.frame(&[Event::PointerMoved(at)]);
    window.frame(&[
        primary_down(at),
        Event::PointerReleased { at },
        primary_down(at),
    ]);
    assert_eq!(window.wb().detail(), Some(other));
    assert!(window.ui.is_dragging());
    window.frame(&[Event::PointerMoved(to)]);
    window.frame(&[Event::PointerReleased { at: to }]);
    window.frame(&[]);
    assert_eq!(clip_of(&mut window, other).track, second);
    assert_eq!(undo_len(&mut window), before + 1);
    assert_eq!(window.wb().detail(), Some(other));
}

#[test]
fn a_right_click_in_the_batch_of_a_tool_key_goes_to_the_new_tool_and_the_draw_drag_is_dropped() {
    let (mut window, _, clip) = phrase_window("tool-batch-draw");
    open_editor(&mut window, clip);
    let before = undo_len(&mut window);
    let original = clip_of(&mut window, clip);
    let from = window.notes_point(2_880, 61);
    let to = window.notes_point(3_840, 62);
    let first = window.notes_point(100, 60);
    begin_drag(&mut window, from, to);
    tool_key_then_right_click(&mut window, Key::Digit3, first);
    assert_tool(&mut window, NotesTool::Erase);
    assert!(!window.ui.is_dragging());
    let erased = clip_of(&mut window, clip);
    assert_eq!(erased.notes().len(), 2);
    assert!(erased
        .notes()
        .iter()
        .all(|note| note.key != 60 && note.key != 61 && note.key != 62));
    assert_eq!(undo_len(&mut window), before + 1);

    window.plain(Key::Digit2);
    let second = window.notes_point(1_100, 64);
    begin_drag(&mut window, from, to);
    tool_key_then_right_click(&mut window, Key::Digit1, second);
    assert_tool(&mut window, NotesTool::Select);
    assert!(!window.ui.is_dragging());
    assert_eq!(clip_of(&mut window, clip), erased);
    assert_eq!(undo_len(&mut window), before + 1);

    assert!(window.wb().undo().changed);
    assert_eq!(clip_of(&mut window, clip), original);
}

#[test]
fn a_right_click_in_the_batch_of_a_tool_key_goes_to_the_new_tool_after_a_select_drag() {
    let (mut window, _, clip) = phrase_window("tool-batch-select");
    open_editor(&mut window, clip);
    let select = tool_buttons(&mut window)[0].0.center();
    window.click(select);
    assert_tool(&mut window, NotesTool::Select);
    let before = undo_len(&mut window);
    let dragged = note_with_key(&mut window, clip, 60);
    let grab = window.notes_point(240, 60);
    let raised = window.notes_point(240, 66);
    let victim = window.notes_point(1_100, 64);
    begin_drag(&mut window, grab, raised);
    tool_key_then_right_click(&mut window, Key::Digit2, victim);
    assert_tool(&mut window, NotesTool::Draw);
    assert!(!window.ui.is_dragging());
    assert_eq!(note_with_key(&mut window, clip, 60), dragged);
    assert_eq!(clip_of(&mut window, clip).notes().len(), 2);
    assert!(clip_of(&mut window, clip)
        .notes()
        .iter()
        .all(|note| note.key != 64));
    assert_eq!(undo_len(&mut window), before + 1);
}

#[test]
fn a_right_click_the_ui_accepts_erases_the_note_and_gives_the_dock_the_focus() {
    let (mut window, _, clip) = phrase_window("right-click-focus");
    open_editor(&mut window, clip);
    let before = undo_len(&mut window);
    let at = window.notes_point(100, 60);
    right_click(&mut window, at);
    assert_eq!(clip_of(&mut window, clip).notes().len(), 2);
    assert_eq!(undo_len(&mut window), before + 1);
    window.plain(Key::Digit1);
    assert_tool(&mut window, NotesTool::Select);
}

#[test]
fn removing_the_open_clip_cancels_the_note_gesture_the_dock_held() {
    let (mut window, _, clip) = phrase_window("clip-removed-held");
    open_editor(&mut window, clip);
    let from = window.notes_point(2_880, 61);
    let to = window.notes_point(3_840, 62);
    begin_drag(&mut window, from, to);
    window.edit(purloom_core::Command::RemoveNoteClip { id: clip });
    window.frame(&[]);
    assert_eq!(window.wb().detail(), None);
    assert!(!window.ui.is_dragging());
    assert!(!window.wb().notes_gesture_active());
    let steps = undo_len(&mut window);
    window.frame(&[Event::PointerReleased { at: to }]);
    window.frame(&[]);
    assert_eq!(undo_len(&mut window), steps);
    assert!(window.wb().project().note_clip(clip).is_none());
}

fn draw_stroke_held(tag: &str) -> (Window, ClipId, Point, Point) {
    let (mut window, _, clip) = phrase_window(tag);
    open_editor(&mut window, clip);
    let first = note_with_key(&mut window, clip, 60).id;
    let on_first = window.notes_point(100, 60);
    let from = window.notes_point(2_880, 61);
    let to = window.notes_point(3_840, 62);
    let on_second = window.notes_point(1_100, 64);
    window.click(on_first);
    assert_eq!(window.wb().selected_notes(), [first]);
    begin_drag(&mut window, from, to);
    assert!(window.wb().notes_gesture_active());
    (window, clip, on_second, to)
}

#[test]
fn select_picks_the_click_after_the_tool_key_cancels_a_held_draw_stroke() {
    let (mut window, clip, on_second, held_at) = draw_stroke_held("select-stroke-click");
    let before = undo_len(&mut window);
    let second = note_with_key(&mut window, clip, 64).id;
    window.frame(&[
        key_down(Key::Digit1),
        Event::PointerReleased { at: held_at },
        Event::PointerMoved(on_second),
        primary_down(on_second),
        Event::PointerReleased { at: on_second },
    ]);
    assert_tool(&mut window, NotesTool::Select);
    assert!(!window.wb().notes_gesture_active());
    assert_eq!(window.wb().selected_notes(), [second]);
    assert_eq!(clip_of(&mut window, clip).notes().len(), 3);
    assert_eq!(undo_len(&mut window), before);
}

#[test]
fn select_moves_the_drag_after_the_tool_key_cancels_a_held_draw_stroke_as_when_delivered_apart() {
    let (mut batched, clip, on_second, held_at) = draw_stroke_held("select-stroke-drag");
    let (mut apart, apart_clip, apart_on_second, apart_held_at) =
        draw_stroke_held("select-stroke-apart");
    let before = undo_len(&mut batched);
    let second = note_with_key(&mut batched, clip, 64);
    let lifted = batched.notes_point(2_060, 66);
    batched.frame(&[
        key_down(Key::Digit1),
        Event::PointerReleased { at: held_at },
        Event::PointerMoved(on_second),
        primary_down(on_second),
        Event::PointerMoved(lifted),
        Event::PointerReleased { at: lifted },
    ]);
    assert_tool(&mut batched, NotesTool::Select);
    assert!(!batched.wb().notes_gesture_active());
    let moved = *clip_of(&mut batched, clip)
        .notes()
        .iter()
        .find(|note| note.id == second.id)
        .expect("the same note");
    assert_eq!(moved.key, 66);
    assert!(moved.start.0 > second.start.0, "{moved:?}");
    assert_eq!(batched.wb().selected_notes(), [second.id]);
    assert_eq!(undo_len(&mut batched), before + 1);

    let apart_lifted = apart.notes_point(2_060, 66);
    apart.plain(Key::Digit1);
    assert!(!apart.wb().notes_gesture_active());
    apart.frame(&[Event::PointerReleased { at: apart_held_at }]);
    apart.frame(&[
        Event::PointerMoved(apart_on_second),
        primary_down(apart_on_second),
        Event::PointerMoved(apart_lifted),
        Event::PointerReleased { at: apart_lifted },
    ]);
    assert_eq!(clip_of(&mut batched, clip), clip_of(&mut apart, apart_clip));
    assert_eq!(batched.wb().selected_notes(), apart.wb().selected_notes());
    assert_eq!(undo_len(&mut batched), undo_len(&mut apart));

    assert!(batched.wb().undo().changed);
    assert_eq!(note_with_key(&mut batched, clip, 64), second);
}

fn right_button_held_in_draw(tag: &str) -> (Window, ClipId, Point) {
    let (mut window, _, clip) = phrase_window(tag);
    open_editor(&mut window, clip);
    let first = note_with_key(&mut window, clip, 60).id;
    let on_first = window.notes_point(100, 60);
    let blank = window.notes_point(2_880, 61);
    let on_second = window.notes_point(1_100, 64);
    window.click(on_first);
    assert_eq!(window.wb().selected_notes(), [first]);
    window.frame(&[Event::PointerMoved(blank)]);
    window.frame(&[secondary_down(blank)]);
    assert!(window.ui.is_dragging());
    (window, clip, on_second)
}

#[test]
fn select_picks_the_note_a_click_lands_on_in_the_batch_of_the_tool_key() {
    let (mut window, clip, on_second) = right_button_held_in_draw("select-batch-click");
    let before = undo_len(&mut window);
    let second = note_with_key(&mut window, clip, 64).id;
    window.frame(&[
        key_down(Key::Digit1),
        Event::PointerMoved(on_second),
        primary_down(on_second),
        Event::PointerReleased { at: on_second },
    ]);
    assert_tool(&mut window, NotesTool::Select);
    assert_eq!(window.wb().selected_notes(), [second]);
    assert_eq!(undo_len(&mut window), before);
}

#[test]
fn select_moves_the_note_a_drag_lands_on_in_the_batch_of_the_tool_key_as_when_delivered_apart() {
    let (mut batched, clip, on_second) = right_button_held_in_draw("select-batch-drag");
    let (mut apart, apart_clip, apart_on_second) = right_button_held_in_draw("select-apart-drag");
    let before = undo_len(&mut batched);
    let second = note_with_key(&mut batched, clip, 64);
    let lifted = batched.notes_point(2_060, 66);
    batched.frame(&[
        key_down(Key::Digit1),
        Event::PointerMoved(on_second),
        primary_down(on_second),
        Event::PointerMoved(lifted),
        Event::PointerReleased { at: lifted },
    ]);
    assert_tool(&mut batched, NotesTool::Select);
    assert!(!batched.wb().notes_gesture_active());
    let moved = *clip_of(&mut batched, clip)
        .notes()
        .iter()
        .find(|note| note.id == second.id)
        .expect("the same note");
    assert_eq!(moved.key, 66);
    assert!(moved.start.0 > second.start.0, "{moved:?}");
    assert_eq!(batched.wb().selected_notes(), [second.id]);
    assert_eq!(undo_len(&mut batched), before + 1);

    let apart_lifted = apart.notes_point(2_060, 66);
    apart.plain(Key::Digit1);
    apart.frame(&[
        Event::PointerMoved(apart_on_second),
        primary_down(apart_on_second),
        Event::PointerMoved(apart_lifted),
        Event::PointerReleased { at: apart_lifted },
    ]);
    assert_eq!(clip_of(&mut batched, clip), clip_of(&mut apart, apart_clip));
    assert_eq!(batched.wb().selected_notes(), apart.wb().selected_notes());
    assert_eq!(undo_len(&mut batched), undo_len(&mut apart));

    assert!(batched.wb().undo().changed);
    assert_eq!(note_with_key(&mut batched, clip, 64), second);
}

#[test]
fn a_tool_key_cancels_the_right_button_the_piano_roll_accepted_earlier_in_its_batch() {
    let (mut window, _, clip) = phrase_window("accepted-right-then-key");
    open_editor(&mut window, clip);
    let before = undo_len(&mut window);
    let on_first = window.notes_point(100, 60);
    let on_second = window.notes_point(1_100, 64);
    window.frame(&[Event::PointerMoved(on_first)]);
    window.frame(&[
        secondary_down(on_first),
        key_down(Key::Digit3),
        Event::PointerMoved(on_second),
        primary_down(on_second),
        Event::PointerReleased { at: on_second },
    ]);
    assert_tool(&mut window, NotesTool::Erase);
    assert!(!window.ui.is_dragging());
    let left = clip_of(&mut window, clip);
    assert_eq!(left.notes().len(), 1);
    assert_eq!(left.notes()[0].key, 67);
    assert_eq!(undo_len(&mut window), before + 2);
}

#[test]
fn a_tool_key_leaves_a_held_browser_preview_button_alone_while_the_piano_roll_has_the_focus() {
    let mut window = Window::new("tool-key-preview-button");
    window.create_project("Notes");
    let track = window.add_track("Synth");
    window.add_synth(track);
    let clip = window.add_phrase(track, 0, 2 * BAR, vec![note(0, 480, 60)]);
    window.import_three();
    open_browser(&mut window);
    window.audio_ready();
    let ready = window
        .wb()
        .studio()
        .audio()
        .is_some_and(|status| !status.compiling && status.rate.is_some());
    assert!(ready, "the simulated audio device never became ready");
    open_editor(&mut window, clip);
    let on_note = window.notes_point(100, 60);
    window.click(on_note);
    let button = preview_button(&mut window, "tone-48000.wav");
    let sounding = asset_named(&mut window, "tone-48000.wav");
    window.frame(&[Event::PointerMoved(button)]);
    window.frame(&[primary_down(button)]);
    assert!(window.ui.is_dragging());
    assert_eq!(window.wb().studio().preview(), None);
    window.plain(Key::Digit1);
    assert!(window.ui.is_dragging());
    assert_eq!(window.wb().studio().preview(), None);
    window.frame(&[Event::PointerReleased { at: button }]);
    window.frame(&[]);
    assert_tool(&mut window, NotesTool::Select);
    assert_eq!(
        window.wb().studio().preview(),
        Some((sounding, PreviewState::Loading))
    );
}

#[test]
fn a_tool_key_leaves_a_held_focus_keeping_slider_alone_while_the_piano_roll_has_the_focus() {
    let (mut window, _, clip) = phrase_window("tool-key-slider");
    open_editor(&mut window, clip);
    let on_note = window.notes_point(100, 60);
    window.click(on_note);
    let page = window.layout().page;
    let rect = Rect::new(page.x + 8.0, page.y + 8.0, 120.0, 24.0);
    let start = rect.center();
    let end = Point::new(start.x + 25.0, start.y);
    slider_frame(&mut window, rect, &[]);
    slider_frame(&mut window, rect, &[Event::PointerMoved(start)]);
    slider_frame(&mut window, rect, &[primary_down(start)]);
    assert!(window.ui.is_dragging());
    slider_frame(&mut window, rect, &[key_down(Key::Digit1)]);
    let moved = slider_frame(&mut window, rect, &[Event::PointerMoved(end)]);
    assert!(moved.is_some());
    assert!(window.ui.is_dragging());
    slider_frame(&mut window, rect, &[Event::PointerReleased { at: end }]);
    assert_tool(&mut window, NotesTool::Select);
}

#[test]
fn a_dialog_cancels_the_draw_drag_held_through_it_and_a_tool_key_after_it_closes_only_changes_the_tool(
) {
    let (mut window, _, clip) = phrase_window("dialog-closed-draw-drag");
    window.key(Key::S, primary());
    window.settle();
    open_editor(&mut window, clip);
    let before = undo_len(&mut window);
    let original = clip_of(&mut window, clip);
    let saved = save_to_string(window.wb().project());
    let from = window.notes_point(2_880, 61);
    let to = window.notes_point(3_840, 62);
    begin_drag(&mut window, from, to);
    assert!(window.wb().notes_gesture_active());
    window.key(Key::O, primary());
    assert_eq!(window.wb().dialog(), Dialog::Chooser);
    assert!(!window.ui.is_dragging());
    assert!(!window.wb().notes_gesture_active());
    window.plain(Key::Escape);
    assert_eq!(window.wb().dialog(), Dialog::None);
    assert!(!window.ui.is_dragging());
    window.plain(Key::Digit1);
    assert!(!window.wb().notes_gesture_active());
    assert_tool(&mut window, NotesTool::Select);
    window.frame(&[Event::PointerReleased { at: to }]);
    window.frame(&[]);
    assert_eq!(clip_of(&mut window, clip), original);
    assert_eq!(save_to_string(window.wb().project()), saved);
    assert_eq!(undo_len(&mut window), before);
}

#[test]
fn a_press_that_hits_nothing_does_not_hide_the_right_button_accepted_later_in_the_batch() {
    let (mut window, _, clip) = phrase_window("miss-then-right-then-key");
    open_editor(&mut window, clip);
    let before = undo_len(&mut window);
    let pages = window.layout().pages;
    let margin = Point::new(pages.x + 2.0, pages.y + 1.0);
    let on_first = window.notes_point(100, 60);
    let on_second = window.notes_point(1_100, 64);
    window.frame(&[Event::PointerMoved(margin)]);
    window.frame(&[
        primary_down(margin),
        Event::PointerMoved(on_first),
        secondary_down(on_first),
        key_down(Key::Digit3),
        Event::PointerReleased { at: on_first },
        Event::PointerMoved(on_second),
        primary_down(on_second),
        Event::PointerReleased { at: on_second },
    ]);
    assert_tool(&mut window, NotesTool::Erase);
    assert!(!window.ui.is_dragging());
    let left = clip_of(&mut window, clip);
    assert_eq!(left.notes().len(), 1);
    assert_eq!(left.notes()[0].key, 67);
    assert_eq!(undo_len(&mut window), before + 2);
}

#[test]
fn a_tool_key_leaves_a_held_toast_over_the_dock_alone() {
    let (mut window, _, clip) = phrase_window("tool-key-toast");
    open_editor(&mut window, clip);
    let path = path_in(&window, "shortcuts.json");
    std::fs::write(
        &path,
        r#"{"version":1,"bindings":[{"command":"toggle_snap","keys":["1"]}]}"#,
    )
    .unwrap();
    let toasts = window.wb().toast_count();
    window
        .wb()
        .apply_registry(ActionRegistry::load_shortcuts(&path).unwrap());
    assert_eq!(window.wb().toast_count(), toasts + 1);
    let on_note = window.notes_point(100, 60);
    window.click(on_note);
    let page = window.layout().page;
    let toast = Point::new(
        page.right() - SPACE_4 - 8.0,
        SIZE.1 as f32 - TOAST_BOTTOM_CLEARANCE - TOAST_HEIGHT / 2.0,
    );
    assert!(window.layout().dock.contains(toast));
    window.frame(&[Event::PointerMoved(toast)]);
    window.frame(&[primary_down(toast)]);
    assert!(window.ui.is_dragging());
    window.plain(Key::Digit3);
    assert!(window.ui.is_dragging());
    window.frame(&[Event::PointerReleased { at: toast }]);
    assert_eq!(window.wb().toast_count(), toasts);
    assert_tool(&mut window, NotesTool::Erase);
}

#[test]
fn a_pending_erase_cannot_write_to_the_replacement_project_with_the_same_note_ids() {
    let (mut window, _, clip) = phrase_window("erase-generation-old");
    let (mut replacement, _, replacement_clip) = phrase_window("erase-generation-new");
    replacement.key(Key::S, primary());
    replacement.settle();
    let original = clip_of(&mut replacement, replacement_clip);
    assert_eq!(original, clip_of(&mut window, clip));
    window.key(Key::S, primary());
    window.settle();
    open_editor(&mut window, clip);
    let from = window.notes_point(100, 60);
    let to = window.notes_point(2_100, 67);
    window.click(from);
    window.plain(Key::Digit3);
    begin_drag(&mut window, from, to);

    let generation = window.wb().studio().generation();
    window
        .wb()
        .open_in_background(path_in(&replacement, "Notes"));
    let deadline = std::time::Instant::now() + window_rig::WATCHDOG;
    while window.wb().studio().jobs().opening {
        assert!(!window.poll());
        assert!(
            std::time::Instant::now() < deadline,
            "open did not complete"
        );
        std::thread::yield_now();
    }
    assert_ne!(window.wb().studio().generation(), generation);
    window.frame(&[Event::PointerReleased { at: to }]);
    assert_eq!(window.wb().detail(), None);
    open_editor(&mut window, replacement_clip);
    assert!(!window.ui.is_dragging());
    assert_eq!(clip_of(&mut window, replacement_clip), original);
    assert_eq!(undo_len(&mut window), 0);
    assert!(!window.wb().studio().is_dirty());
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
