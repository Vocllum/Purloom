mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use purloom_app::{AppAction, Dialog, Keymap};
use purloom_core::{save_to_string, ClipId, LaneId, LanePoint, NoteId, TrackId};
use purloom_gfx::{Point, Rect};
use purloom_ui::views::browser_volume_rect;
use purloom_ui::{Event, Key, Modifiers, WidgetId};
use window_rig::{note, primary, Window, SIZE};

const BAR: i64 = 3_840;
const QUERY: WidgetId = WidgetId::new("shell.command_bar").child(3);

#[derive(Debug, PartialEq)]
struct State {
    project: String,
    undo: usize,
    redo: usize,
    dirty: bool,
}

#[derive(Debug, PartialEq)]
struct Notices {
    toasts: usize,
    status: Option<String>,
}

fn state(window: &mut Window) -> State {
    State {
        project: save_to_string(window.wb().project()),
        undo: window.wb().history().undo_len(),
        redo: window.wb().history().redo_len(),
        dirty: window.wb().studio().is_dirty(),
    }
}

fn notices(window: &mut Window) -> Notices {
    Notices {
        toasts: window.wb().toast_count(),
        status: window.wb().status_message(),
    }
}

fn key_event(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

fn pressed(at: Point) -> Event {
    Event::PointerPressed {
        at,
        modifiers: Modifiers::default(),
    }
}

fn released(at: Point) -> Event {
    Event::PointerReleased { at }
}

fn hold(window: &mut Window, from: Point, to: Point) {
    let middle = Point::new((from.x + to.x) / 2.0, (from.y + to.y) / 2.0);
    window.frame(&[Event::PointerMoved(from)]);
    window.frame(&[pressed(from)]);
    window.frame(&[Event::PointerMoved(middle)]);
    window.frame(&[Event::PointerMoved(to)]);
    assert!(window.ui.is_dragging());
}

fn complete(window: &mut Window, from: Point, to: Point) {
    hold(window, from, to);
    window.frame(&[released(to)]);
    window.frame(&[]);
}

#[derive(Clone, Copy, Debug)]
enum Open {
    CtrlO,
    Export,
    Close,
}

impl Open {
    fn event(self) -> Option<Event> {
        match self {
            Self::CtrlO => Some(key_event(Key::O, primary())),
            Self::Export => Some(key_event(Key::X, Modifiers::default())),
            Self::Close => None,
        }
    }

    fn expected(self, saved: bool) -> Dialog {
        match (self, saved) {
            (Self::CtrlO, true) => Dialog::Chooser,
            (Self::Export, _) => Dialog::Export,
            _ => Dialog::Question,
        }
    }

    fn run(self, window: &mut Window, saved: bool) {
        match self.event() {
            Some(event) => window.frame(&[event]),
            None => assert!(!window.content.close_requested()),
        }
        window.frame(&[]);
        assert_eq!(window.wb().dialog(), self.expected(saved), "{self:?}");
    }
}

fn bind_export(window: &mut Window) {
    let keymap = Keymap::new(vec![(AppAction::ExportAudio, vec!["X".parse().unwrap()])]).unwrap();
    window.wb().set_keymap(keymap);
}

fn save(window: &mut Window) {
    window.key(Key::S, primary());
    window.settle();
    assert!(!window.wb().studio().is_dirty());
}

fn phrase_window(tag: &str, saved: bool) -> (Window, TrackId, ClipId) {
    let mut window = Window::new(tag);
    window.create_project("Cancel");
    let track = window.add_track("Synth");
    window.add_synth(track);
    let notes = vec![note(0, 480, 60), note(960, 480, 64), note(1_920, 480, 67)];
    let clip = window.add_phrase(track, 0, 2 * BAR, notes);
    window.frame(&[]);
    if saved {
        save(&mut window);
    }
    bind_export(&mut window);
    let center = window.clip_center(clip);
    window.double_click(center);
    window.frame(&[]);
    assert_eq!(window.wb().detail(), Some(clip));
    assert!(window.wb().last_frame().unwrap().notes.is_some());
    (window, track, clip)
}

fn clip_notes(window: &mut Window, clip: ClipId) -> Vec<NoteId> {
    let found = window.wb().project().note_clip(clip).expect("a note clip");
    found.notes().iter().map(|note| note.id).collect()
}

fn chooser_cancel() -> Point {
    Point::new(
        (SIZE.0 as f32 + 700.0) / 2.0 - 16.0 - 152.0 - 12.0 - 64.0,
        (SIZE.1 as f32 + 500.0) / 2.0 - 32.0,
    )
}

struct Stroke {
    from: Point,
    to: Point,
    far: Point,
    fresh: Point,
}

fn stroke(window: &mut Window) -> Stroke {
    Stroke {
        from: window.notes_point(2_880, 61),
        to: window.notes_point(3_840, 62),
        far: window.notes_point(4_800, 63),
        fresh: window.notes_point(5_760, 66),
    }
}

fn assert_first_new_gesture_works(window: &mut Window, clip: ClipId, fresh: Point, label: &str) {
    let before = clip_notes(window, clip);
    let steps = window.wb().history().undo_len();
    window.click(fresh);
    let after = clip_notes(window, clip);
    assert_eq!(
        after.len(),
        before.len() + 1,
        "{label}: one note from the new click"
    );
    let made = *window
        .wb()
        .project()
        .note_clip(clip)
        .unwrap()
        .notes()
        .iter()
        .find(|note| !before.contains(&note.id))
        .expect("the new note");
    assert_eq!(
        made.key, 66,
        "{label}: the note is where the new press landed"
    );
    assert_eq!(window.wb().history().undo_len(), steps + 1, "{label}");
}

#[test]
fn a_draw_stroke_released_in_a_later_frame_after_each_dialog_opens_adds_nothing() {
    for (open, saved) in [
        (Open::CtrlO, true),
        (Open::CtrlO, false),
        (Open::Export, true),
        (Open::Close, false),
    ] {
        let label = format!("{open:?} saved={saved}");
        let (mut window, _, clip) = phrase_window("later-release", saved);
        let strokes = stroke(&mut window);
        let before = state(&mut window);
        hold(&mut window, strokes.from, strokes.to);
        assert!(window.wb().notes_gesture_active(), "{label}");
        open.run(&mut window, saved);
        let noticed = notices(&mut window);
        window.frame(&[Event::PointerMoved(strokes.far)]);
        window.frame(&[released(strokes.far)]);
        window.frame(&[]);
        assert_eq!(state(&mut window), before, "{label}: nothing committed");
        assert_eq!(notices(&mut window), noticed, "{label}: no notice");
        assert!(!window.ui.is_dragging(), "{label}");
        assert!(!window.wb().notes_gesture_active(), "{label}");
        assert_ne!(window.wb().dialog(), Dialog::None, "{label}");
        assert_eq!(clip_notes(&mut window, clip).len(), 3, "{label}");
    }
}

#[test]
fn a_draw_stroke_released_in_the_batch_that_opens_the_dialog_adds_nothing() {
    for (open, saved) in [
        (Open::CtrlO, true),
        (Open::CtrlO, false),
        (Open::Export, true),
    ] {
        let label = format!("{open:?} saved={saved}");
        let (mut window, _, _) = phrase_window("same-batch-release", saved);
        let strokes = stroke(&mut window);
        let before = state(&mut window);
        hold(&mut window, strokes.from, strokes.to);
        let opening = open.event().unwrap();
        window.frame(&[
            opening,
            Event::PointerMoved(strokes.far),
            released(strokes.far),
        ]);
        window.frame(&[]);
        assert_eq!(window.wb().dialog(), open.expected(saved), "{label}");
        assert_eq!(state(&mut window), before, "{label}: nothing committed");
        assert!(!window.ui.is_dragging(), "{label}");
        assert!(!window.wb().notes_gesture_active(), "{label}");
    }
}

#[test]
fn a_release_completed_before_the_dialog_opens_in_the_same_batch_still_commits() {
    let (mut window, _, clip) = phrase_window("release-before-open", true);
    let strokes = stroke(&mut window);
    let before = state(&mut window);
    hold(&mut window, strokes.from, strokes.to);
    window.frame(&[
        Event::PointerMoved(strokes.to),
        released(strokes.to),
        key_event(Key::O, primary()),
    ]);
    window.frame(&[]);
    assert_ne!(window.wb().dialog(), Dialog::None);
    assert_eq!(clip_notes(&mut window, clip).len(), 4);
    assert_eq!(window.wb().history().undo_len(), before.undo + 1);
    assert!(window.wb().studio().is_dirty());
    assert!(!window.ui.is_dragging());
}

#[test]
fn a_release_completed_in_an_earlier_frame_commits_and_the_later_dialog_opens_normally() {
    let (mut window, _, clip) = phrase_window("release-then-open", true);
    let strokes = stroke(&mut window);
    let before = state(&mut window);
    complete(&mut window, strokes.from, strokes.to);
    assert_eq!(clip_notes(&mut window, clip).len(), 4);
    window.frame(&[key_event(Key::O, primary())]);
    window.frame(&[]);
    assert_ne!(window.wb().dialog(), Dialog::None);
    assert_eq!(clip_notes(&mut window, clip).len(), 4);
    assert_eq!(window.wb().history().undo_len(), before.undo + 1);
}

#[test]
fn a_stale_release_after_the_dialog_is_closed_adds_nothing_and_the_first_new_stroke_works() {
    for (open, saved) in [(Open::CtrlO, true), (Open::Export, true)] {
        let label = format!("{open:?}");
        let (mut window, _, clip) = phrase_window("stale-after-close", saved);
        let strokes = stroke(&mut window);
        let before = state(&mut window);
        hold(&mut window, strokes.from, strokes.to);
        open.run(&mut window, saved);
        window.plain(Key::Escape);
        assert_eq!(window.wb().dialog(), Dialog::None, "{label}");
        assert!(!window.ui.is_dragging(), "{label}");
        window.frame(&[Event::PointerMoved(strokes.far)]);
        window.frame(&[released(strokes.far)]);
        window.frame(&[]);
        assert_eq!(
            state(&mut window),
            before,
            "{label}: the old stroke does not come back"
        );
        assert_first_new_gesture_works(&mut window, clip, strokes.fresh, &label);
    }
}

#[test]
fn a_press_on_the_open_dialog_and_a_release_in_the_next_frame_work_normally() {
    let (mut window, _, _) = phrase_window("dialog-button", true);
    let strokes = stroke(&mut window);
    let before = state(&mut window);
    hold(&mut window, strokes.from, strokes.to);
    Open::CtrlO.run(&mut window, true);
    window.frame(&[released(strokes.far)]);
    window.frame(&[]);
    let cancel = chooser_cancel();
    window.press_at(cancel);
    assert!(window.ui.is_dragging());
    assert_eq!(window.wb().dialog(), Dialog::Chooser);
    window.release_at(cancel);
    assert_eq!(window.wb().dialog(), Dialog::None);
    assert_eq!(state(&mut window), before);
}

#[test]
fn the_command_bar_cancels_a_held_stroke_and_the_first_new_stroke_works() {
    let (mut window, _, clip) = phrase_window("command-bar-control", true);
    let strokes = stroke(&mut window);
    let before = state(&mut window);
    hold(&mut window, strokes.from, strokes.to);
    window.frame(&[key_event(Key::K, primary()), released(strokes.far)]);
    window.frame(&[]);
    assert_eq!(window.ui.focused(), Some(QUERY));
    assert!(!window.ui.is_dragging());
    assert_eq!(state(&mut window), before);
    window.plain(Key::Escape);
    window.frame(&[released(strokes.far)]);
    assert_eq!(state(&mut window), before);
    assert_first_new_gesture_works(&mut window, clip, strokes.fresh, "command bar");
}

struct Held {
    window: Window,
    from: Point,
    to: Point,
    far: Point,
    probe: fn(&mut Window) -> String,
}

fn note_probe(window: &mut Window) -> String {
    format!("{:?}|{:?}", state(window), window.wb().selected_notes())
}

fn select_window(tag: &str) -> Window {
    let (mut window, _, _) = phrase_window(tag, true);
    let on_first = window.notes_point(100, 60);
    window.click(on_first);
    window.plain(Key::Digit1);
    save(&mut window);
    window
}

fn marquee(tag: &str) -> Held {
    let mut window = select_window(tag);
    Held {
        from: window.notes_point(700, 70),
        to: window.notes_point(2_500, 62),
        far: window.notes_point(3_200, 58),
        window,
        probe: note_probe,
    }
}

fn move_note(tag: &str) -> Held {
    let mut window = select_window(tag);
    Held {
        from: window.notes_point(1_200, 64),
        to: window.notes_point(2_400, 66),
        far: window.notes_point(3_600, 70),
        window,
        probe: note_probe,
    }
}

fn resize_note(tag: &str) -> Held {
    let mut window = select_window(tag);
    let edge = window.notes_point(960 + 480, 64);
    let edge = Point::new(edge.x - 2.0, edge.y);
    Held {
        from: edge,
        to: Point::new(edge.x + 90.0, edge.y),
        far: Point::new(edge.x + 160.0, edge.y),
        window,
        probe: note_probe,
    }
}

fn clip_move(tag: &str) -> Held {
    let mut window = Window::new(tag);
    window.create_project("Arrange");
    window.import_three();
    window.frame(&[]);
    let first = window.clip_ids()[0];
    let center = window.clip_center(first);
    save(&mut window);
    bind_export(&mut window);
    Held {
        from: center,
        to: Point::new(center.x + 90.0, center.y),
        far: Point::new(center.x + 200.0, center.y),
        window,
        probe: |window| {
            format!(
                "{:?}|{:?}",
                state(window),
                window.wb().selected_note_clips()
            )
        },
    }
}

fn clip_resize(tag: &str) -> Held {
    let mut window = Window::new(tag);
    window.create_project("Arrange");
    window.import_three();
    window.frame(&[]);
    let first = window.clip_ids()[0];
    let rect = window
        .arrangement()
        .clips
        .iter()
        .find(|(clip, _)| *clip == first.0)
        .map(|(_, rect)| *rect)
        .expect("a visible clip");
    save(&mut window);
    bind_export(&mut window);
    let edge = Point::new(rect.right() - 3.0, rect.center().y);
    Held {
        from: edge,
        to: Point::new(edge.x - 60.0, edge.y),
        far: Point::new(edge.x - 120.0, edge.y),
        window,
        probe: |window| state_text(window),
    }
}

fn state_text(window: &mut Window) -> String {
    format!("{:?}", state(window))
}

fn assert_dialogs_cancel(name: &str, make: fn(&str) -> Held) {
    let mut control = make(name);
    let untouched = (control.probe)(&mut control.window);
    complete(&mut control.window, control.from, control.to);
    let finished = (control.probe)(&mut control.window);
    assert_ne!(
        untouched, finished,
        "{name}: completing the stroke changes something"
    );

    for (open, saved) in [(Open::CtrlO, true), (Open::Export, true)] {
        let label = format!("{name} via {open:?}");
        let mut held = make(name);
        let untouched = (held.probe)(&mut held.window);
        hold(&mut held.window, held.from, held.to);
        open.run(&mut held.window, saved);
        let noticed = notices(&mut held.window);
        held.window.frame(&[Event::PointerMoved(held.far)]);
        held.window.frame(&[released(held.far)]);
        held.window.frame(&[]);
        assert_eq!((held.probe)(&mut held.window), untouched, "{label}");
        assert_eq!(notices(&mut held.window), noticed, "{label}: no notice");
        assert!(!held.window.ui.is_dragging(), "{label}");
    }
}

#[test]
fn a_marquee_a_dialog_cancels_selects_nothing() {
    assert_dialogs_cancel("marquee", marquee);
}

#[test]
fn a_note_move_a_dialog_cancels_moves_nothing() {
    assert_dialogs_cancel("note-move", move_note);
}

#[test]
fn a_note_resize_a_dialog_cancels_resizes_nothing() {
    assert_dialogs_cancel("note-resize", resize_note);
}

#[test]
fn an_arrangement_clip_move_a_dialog_cancels_moves_nothing() {
    assert_dialogs_cancel("clip-move", clip_move);
}

#[test]
fn an_arrangement_clip_resize_a_dialog_cancels_resizes_nothing() {
    assert_dialogs_cancel("clip-resize", clip_resize);
}

fn open_browser(window: &mut Window) {
    let band = window.layout().pages;
    window.click(Point::new(band.right() - 12.0 - 42.0, band.center().y));
    assert!(window.layout().browser.width > 0.0, "the browser opened");
}

fn volume_db(window: &mut Window) -> f32 {
    window.wb().studio().preview_volume().db()
}

#[test]
fn a_preview_volume_slider_keeps_the_value_it_applied_and_the_release_pushes_nothing() {
    for open in [Open::CtrlO, Open::Export] {
        let mut window = Window::new("volume-slider");
        window.create_project("Volume");
        window.import_three();
        open_browser(&mut window);
        save(&mut window);
        bind_export(&mut window);
        let area: Rect = browser_volume_rect(window.layout().browser);
        let slider = Point::new(area.x + 28.0 + 8.0 + 70.0, area.center().y);
        let before = state(&mut window);
        assert_eq!(volume_db(&mut window), 0.0);

        hold(&mut window, slider, Point::new(slider.x - 24.0, slider.y));
        let applied = volume_db(&mut window);
        assert!(applied < -1.0, "{open:?}: the drag applied {applied} live");

        open.run(&mut window, true);
        let noticed = notices(&mut window);
        window.frame(&[Event::PointerMoved(Point::new(slider.x - 70.0, slider.y))]);
        window.frame(&[released(Point::new(slider.x - 70.0, slider.y))]);
        window.frame(&[]);
        assert_eq!(
            volume_db(&mut window),
            applied,
            "{open:?}: the release pushed a change"
        );
        assert_eq!(notices(&mut window), noticed, "{open:?}: no notice");
        assert_eq!(state(&mut window), before, "{open:?}");
        assert!(!window.ui.is_dragging(), "{open:?}");
    }
}

fn automation_points(window: &mut Window, lane: LaneId) -> Vec<LanePoint> {
    window
        .wb()
        .project()
        .lane(lane)
        .expect("the lane")
        .points()
        .to_vec()
}

fn automation_window(tag: &str) -> (Window, LaneId) {
    let mut window = Window::new(tag);
    window.create_project("Auto");
    let track = window.add_track("Synth");
    window.add_synth(track);
    window.frame(&[]);
    window.open_automation();
    let targets = window.wb().automation_targets();
    let index = targets
        .iter()
        .position(|(label, _, _)| label.contains("Cutoff"))
        .expect("a cutoff target");
    let at = window.automation_target_point(index);
    window.click(at);
    let canvas = window.automation_rects().canvas;
    window.click(Point::new(canvas.x + 120.0, canvas.center().y));
    window.click(Point::new(canvas.x + 260.0, canvas.center().y - 30.0));
    window.click(Point::new(canvas.x + 400.0, canvas.center().y + 30.0));
    let lane = window
        .wb()
        .studio()
        .automation_targets(track)
        .iter()
        .find(|entry| entry.name.contains("Cutoff"))
        .and_then(|entry| entry.lanes.first().copied())
        .expect("a cutoff lane");
    assert_eq!(automation_points(&mut window, lane).len(), 3);
    save(&mut window);
    bind_export(&mut window);
    (window, lane)
}

fn middle_point(window: &mut Window) -> Point {
    let (tick, unit) = window.wb().automation_points()[1];
    window.automation_point_at(tick, unit)
}

#[test]
fn an_automation_point_drag_a_dialog_cancels_changes_nothing_where_a_completed_drag_would() {
    let (mut control, lane) = automation_window("automation-control");
    let at = middle_point(&mut control);
    let before = automation_points(&mut control, lane);
    complete(&mut control, at, Point::new(at.x + 40.0, at.y - 30.0));
    assert_ne!(
        automation_points(&mut control, lane),
        before,
        "the drag moves the point"
    );

    for open in [Open::CtrlO, Open::Export] {
        let (mut window, lane) = automation_window("automation-held");
        let at = middle_point(&mut window);
        let points = automation_points(&mut window, lane);
        let before = state(&mut window);
        hold(&mut window, at, Point::new(at.x + 40.0, at.y - 30.0));
        open.run(&mut window, true);
        let noticed = notices(&mut window);
        let far = Point::new(at.x + 80.0, at.y - 60.0);
        window.frame(&[Event::PointerMoved(far)]);
        window.frame(&[released(far)]);
        window.frame(&[]);
        assert_eq!(automation_points(&mut window, lane), points, "{open:?}");
        assert_eq!(state(&mut window), before, "{open:?}");
        assert_eq!(notices(&mut window), noticed, "{open:?}: no notice");
        assert!(!window.ui.is_dragging(), "{open:?}");
        assert!(!window.wb().device_gesture_active(), "{open:?}");
    }
}
