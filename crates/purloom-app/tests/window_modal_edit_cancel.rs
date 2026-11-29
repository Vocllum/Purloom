mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use purloom_app::lifecycle::Choice;
use purloom_app::{sample_chain, ActionId, Content, Dialog};
use purloom_core::{
    open_project, save_to_string, Addr, ClipId, Command, LaneId, LanePoint, NoteId, ParamKey,
    TrackId, TrackMix,
};
use purloom_gfx::{Point, Rect};
use purloom_ui::views::browser_volume_rect;
use purloom_ui::{Event, Key, Modifiers, TextSystem, Ui, WidgetId, KNOB_DRAG_PIXELS};
use window_rig::{note, path_in, primary, Window, SIZE};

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

#[derive(Clone, Copy, Debug, PartialEq)]
enum Open {
    CtrlO,
    Export,
    Close,
    CommandBar,
}

impl Open {
    fn event(self) -> Option<Event> {
        match self {
            Self::CtrlO => Some(key_event(Key::O, primary())),
            Self::Export => Some(key_event(Key::X, Modifiers::default())),
            Self::CommandBar => Some(key_event(Key::K, primary())),
            Self::Close => None,
        }
    }

    fn expected(self) -> Dialog {
        match self {
            Self::CtrlO => Dialog::Chooser,
            Self::Export => Dialog::Export,
            Self::Close => Dialog::Question,
            Self::CommandBar => Dialog::None,
        }
    }

    fn run(self, window: &mut Window) {
        match self.event() {
            Some(event) => window.frame(&[event]),
            None => assert!(!window.content.close_requested()),
        }
        window.frame(&[]);
        assert_eq!(window.wb().dialog(), self.expected(), "{self:?}");
        if self == Self::CommandBar {
            assert_eq!(window.ui.focused(), Some(QUERY), "{self:?}");
        }
    }
}

fn bind_export(window: &mut Window) {
    window
        .wb()
        .set_shortcut_overrides(vec![(
            ActionId::builtin("export_audio"),
            vec!["X".parse().unwrap()],
        )])
        .unwrap();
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
        open.run(&mut window);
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
        assert_eq!(window.wb().dialog(), open.expected(), "{label}");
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
        open.run(&mut window);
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
    Open::CtrlO.run(&mut window);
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
    view: fn(&mut Window) -> String,
}

fn note_view(window: &mut Window) -> String {
    format!("{:?}", window.wb().selected_notes())
}

fn no_view(_: &mut Window) -> String {
    String::new()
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
        from: window.notes_point(700, 66),
        to: window.notes_point(2_500, 59),
        far: window.notes_point(3_200, 58),
        window,
        view: note_view,
    }
}

fn move_note(tag: &str) -> Held {
    let mut window = select_window(tag);
    Held {
        from: window.notes_point(1_200, 64),
        to: window.notes_point(2_400, 66),
        far: window.notes_point(3_600, 70),
        window,
        view: note_view,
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
        view: note_view,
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
        view: no_view,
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
        view: no_view,
    }
}

fn assert_dialogs_cancel(name: &str, make: fn(&str) -> Held) {
    let mut control = make(name);
    let untouched = (
        state(&mut control.window),
        (control.view)(&mut control.window),
    );
    complete(&mut control.window, control.from, control.to);
    let finished = (
        state(&mut control.window),
        (control.view)(&mut control.window),
    );
    assert_ne!(
        untouched, finished,
        "{name}: completing the stroke changes something"
    );

    for open in [Open::CtrlO, Open::Export] {
        let label = format!("{name} via {open:?}");
        let mut held = make(name);
        let edit = state(&mut held.window);
        hold(&mut held.window, held.from, held.to);
        let view = (held.view)(&mut held.window);
        open.run(&mut held.window);
        let noticed = notices(&mut held.window);
        held.window.frame(&[Event::PointerMoved(held.far)]);
        held.window.frame(&[released(held.far)]);
        held.window.frame(&[]);
        assert_eq!(state(&mut held.window), edit, "{label}: nothing committed");
        assert_eq!((held.view)(&mut held.window), view, "{label}: view");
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
    assert!(window.wb().run_menu_item("View", "Browser"));
    window.frame(&[]);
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

        open.run(&mut window);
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
        open.run(&mut window);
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

#[derive(Debug, PartialEq)]
struct Ended {
    steps: usize,
    redo: usize,
    dirty: bool,
}

struct Live {
    window: Window,
    from: Point,
    to: Point,
    far: Point,
    fresh: Point,
    read: fn(&mut Window) -> String,
}

fn gain_of(window: &mut Window) -> String {
    format!("{:?}", window.wb().project().tracks()[0].mix.gain)
}

fn pan_of(window: &mut Window) -> String {
    format!("{:?}", window.wb().project().tracks()[0].mix.pan)
}

fn cutoff_of(window: &mut Window) -> String {
    let device = window.wb().project().tracks()[0].devices[0].id;
    let key = ParamKey::new("cutoff").unwrap();
    let value = window
        .wb()
        .studio()
        .device_param_value(&Addr { device, key });
    format!("{value:?}")
}

fn seed_redo(window: &mut Window) {
    let track = window.wb().project().tracks()[0].clone();
    let mix = TrackMix {
        mute: true,
        ..track.mix
    };
    window.edit(Command::SetTrackMix { id: track.id, mix });
    assert!(window.wb().undo().changed);
    window.frame(&[]);
    assert_eq!(window.wb().history().redo_len(), 1);
}

fn mixer_window(tag: &str) -> Window {
    let mut window = Window::new(tag);
    window.create_project("Mix");
    window.import_three();
    window.frame(&[]);
    window.click_page(1);
    assert!(window.wb().mixer_open());
    seed_redo(&mut window);
    save(&mut window);
    bind_export(&mut window);
    window
}

fn fader(tag: &str) -> Live {
    let mut window = mixer_window(tag);
    let from = window.strip_point(0, "fader");
    Live {
        to: Point::new(from.x, from.y - 40.0),
        far: Point::new(from.x, from.y + 40.0),
        fresh: Point::new(from.x, from.y + 30.0),
        read: gain_of,
        from,
        window,
    }
}

fn pan(tag: &str) -> Live {
    let mut window = mixer_window(tag);
    let from = window.strip_point(0, "pan");
    Live {
        to: Point::new(from.x + 20.0, from.y),
        far: Point::new(from.x - 20.0, from.y),
        fresh: Point::new(from.x - 15.0, from.y),
        read: pan_of,
        from,
        window,
    }
}

fn knob(tag: &str) -> Live {
    let mut window = Window::new(tag);
    window.create_project("Rack");
    let track = window.add_track("Synth");
    window.add_synth(track);
    let notes = vec![note(0, 960, 60), note(960, 960, 64), note(1_920, 960, 67)];
    window.add_phrase(track, 0, 2 * BAR, notes);
    window.open_devices();
    seed_redo(&mut window);
    save(&mut window);
    bind_export(&mut window);
    let from = window.knob_center(0);
    Live {
        to: Point::new(from.x, from.y - 40.0),
        far: Point::new(from.x, from.y + 40.0),
        fresh: Point::new(from.x, from.y + 30.0),
        read: cutoff_of,
        from,
        window,
    }
}

fn released_normally(name: &str, make: fn(&str) -> Live) -> Ended {
    let mut normal = make(&format!("{name}-normal"));
    let rest = (normal.read)(&mut normal.window);
    let untouched = state(&mut normal.window);
    assert_eq!((untouched.redo, untouched.dirty), (1, false), "{name}");
    hold(&mut normal.window, normal.from, normal.to);
    normal.window.frame(&[released(normal.to)]);
    normal.window.frame(&[]);
    assert_ne!((normal.read)(&mut normal.window), rest, "{name}");
    let ended = state(&mut normal.window);
    assert_eq!(ended.undo, untouched.undo + 1, "{name}");
    Ended {
        steps: ended.undo,
        redo: ended.redo,
        dirty: ended.dirty,
    }
}

fn close_modal(window: &mut Window, open: Open) {
    window.plain(Key::Escape);
    assert_eq!(window.wb().dialog(), Dialog::None, "{open:?}");
    assert_ne!(window.ui.focused(), Some(QUERY), "{open:?}");
}

fn assert_modal_ends_the_live_gesture(name: &str, make: fn(&str) -> Live, open: Open) {
    let label = format!("{name} via {open:?}");
    let tag = format!("{name}-{open:?}");
    let normal = released_normally(&tag, make);
    let mut live = make(&tag);
    let rest = (live.read)(&mut live.window);
    let before = state(&mut live.window);
    let quiet = notices(&mut live.window);
    assert_eq!(before.undo + 1, normal.steps, "{label}");

    hold(&mut live.window, live.from, live.to);
    let applied = (live.read)(&mut live.window);
    let held = state(&mut live.window);
    assert_ne!(
        applied, rest,
        "{label}: the drag wrote its value while held"
    );
    assert_ne!(held.project, before.project, "{label}");
    assert_eq!(held.undo, before.undo + 1, "{label}: one open group");
    assert!(held.dirty, "{label}");
    assert!(live.window.wb().studio().editor().busy(), "{label}");

    open.run(&mut live.window);
    assert_eq!(
        state(&mut live.window),
        held,
        "{label}: the open wrote nothing"
    );
    assert_eq!(
        (live.read)(&mut live.window),
        applied,
        "{label}: value kept"
    );
    assert!(
        !live.window.wb().studio().editor().busy(),
        "{label}: the group ended"
    );
    assert!(!live.window.ui.is_dragging(), "{label}");
    assert_eq!(notices(&mut live.window), quiet, "{label}: no prompt");

    live.window.frame(&[Event::PointerMoved(live.far)]);
    live.window.frame(&[released(live.far)]);
    live.window.frame(&[]);
    assert_eq!(state(&mut live.window), held, "{label}: the old release");
    assert_eq!((live.read)(&mut live.window), applied, "{label}");

    close_modal(&mut live.window, open);
    live.window.frame(&[Event::PointerMoved(live.far)]);
    live.window.frame(&[released(live.far)]);
    live.window.frame(&[]);
    assert_eq!(state(&mut live.window), held, "{label}: a move after close");
    assert_eq!((live.read)(&mut live.window), applied, "{label}");
    assert_eq!(notices(&mut live.window), quiet, "{label}");

    let kept = Ended {
        steps: held.undo,
        redo: held.redo,
        dirty: held.dirty,
    };
    assert_eq!(kept, normal, "{label}: the history of a normal release");

    assert!(live.window.wb().undo().changed, "{label}");
    assert_eq!(state(&mut live.window).project, before.project, "{label}");
    assert_eq!((live.read)(&mut live.window), rest, "{label}: undo");
    assert!(live.window.wb().redo().changed, "{label}");
    assert_eq!(state(&mut live.window), held, "{label}: redo");
    assert_eq!((live.read)(&mut live.window), applied, "{label}: redo");

    live.window.drag(live.from, live.fresh);
    assert_ne!((live.read)(&mut live.window), applied, "{label}: new drag");
    let after = state(&mut live.window);
    assert_eq!(
        after.undo,
        held.undo + 1,
        "{label}: one step for the new drag"
    );
    assert_eq!(after.redo, 0, "{label}");
}

#[test]
fn a_mixer_fader_held_when_a_modal_opens_keeps_its_gain_as_one_history_step() {
    for open in [Open::CtrlO, Open::CommandBar, Open::Export] {
        assert_modal_ends_the_live_gesture("fader", fader, open);
    }
}

#[test]
fn a_mixer_pan_held_when_a_modal_opens_keeps_its_value_as_one_history_step() {
    for open in [Open::CtrlO, Open::CommandBar, Open::Export] {
        assert_modal_ends_the_live_gesture("pan", pan, open);
    }
}

#[test]
fn a_device_knob_held_when_a_modal_opens_keeps_its_value_as_one_history_step() {
    for open in [Open::CtrlO, Open::CommandBar, Open::Export] {
        assert_modal_ends_the_live_gesture("knob", knob, open);
    }
}

#[test]
fn a_release_before_the_open_ends_the_gesture_at_its_own_value_and_a_release_after_it_changes_nothing(
) {
    for (name, make) in [("fader", fader as fn(&str) -> Live), ("knob", knob)] {
        let mut early = make(&format!("{name}-release-first"));
        let rest = (early.read)(&mut early.window);
        let before = state(&mut early.window);
        hold(&mut early.window, early.from, early.to);
        let applied = (early.read)(&mut early.window);
        early.window.frame(&[
            Event::PointerMoved(early.far),
            released(early.far),
            key_event(Key::O, primary()),
        ]);
        early.window.frame(&[]);
        assert_eq!(early.window.wb().dialog(), Dialog::Chooser, "{name}");
        let released_at = (early.read)(&mut early.window);
        assert_ne!(released_at, applied, "{name}: the release moved it");
        assert_ne!(released_at, rest, "{name}");
        let after = state(&mut early.window);
        assert_eq!(after.undo, before.undo + 1, "{name}");
        assert_eq!((after.redo, after.dirty), (0, true), "{name}");
        assert!(!early.window.wb().studio().editor().busy(), "{name}");

        let mut late = make(&format!("{name}-open-first"));
        hold(&mut late.window, late.from, late.to);
        let held = state(&mut late.window);
        late.window.frame(&[
            key_event(Key::O, primary()),
            Event::PointerMoved(late.far),
            released(late.far),
        ]);
        late.window.frame(&[]);
        assert_eq!(late.window.wb().dialog(), Dialog::Chooser, "{name}");
        assert_eq!(
            (late.read)(&mut late.window),
            applied,
            "{name}: the held value"
        );
        assert_eq!(state(&mut late.window), held, "{name}");
        assert!(!late.window.wb().studio().editor().busy(), "{name}");
    }
}

#[test]
fn a_live_control_pressed_without_a_change_leaves_no_history_step_when_a_modal_opens() {
    let controls = [
        ("fader", fader as fn(&str) -> Live, false),
        ("pan", pan, true),
        ("knob", knob, true),
    ];
    for (name, make, plain_release_is_empty) in controls {
        if plain_release_is_empty {
            let mut normal = make(&format!("{name}-empty-normal"));
            let before = state(&mut normal.window);
            normal.window.press_at(normal.from);
            assert!(normal.window.wb().studio().editor().busy(), "{name}");
            normal.window.release_at(normal.from);
            assert_eq!(state(&mut normal.window), before, "{name}: plain release");
        }

        for open in [Open::CtrlO, Open::CommandBar] {
            let label = format!("{name} via {open:?}");
            let mut live = make(&format!("{name}-empty-{open:?}"));
            let rest = (live.read)(&mut live.window);
            let before = state(&mut live.window);
            let quiet = notices(&mut live.window);
            live.window.press_at(live.from);
            assert!(live.window.ui.is_dragging(), "{label}");
            assert!(live.window.wb().studio().editor().busy(), "{label}");
            assert_eq!(state(&mut live.window), before, "{label}: nothing written");

            open.run(&mut live.window);
            assert!(!live.window.wb().studio().editor().busy(), "{label}");
            assert_eq!(
                state(&mut live.window),
                before,
                "{label}: no step, still clean"
            );
            live.window.frame(&[Event::PointerMoved(live.far)]);
            live.window.frame(&[released(live.far)]);
            live.window.frame(&[]);
            close_modal(&mut live.window, open);
            live.window.frame(&[Event::PointerMoved(live.far)]);
            live.window.frame(&[released(live.far)]);
            live.window.frame(&[]);
            assert_eq!(state(&mut live.window), before, "{label}: after the close");
            assert_eq!((live.read)(&mut live.window), rest, "{label}");
            assert_eq!(notices(&mut live.window), quiet, "{label}");

            live.window.drag(live.from, live.fresh);
            assert_ne!((live.read)(&mut live.window), rest, "{label}: new drag");
            assert_eq!(state(&mut live.window).undo, before.undo + 1, "{label}");
        }
    }
}

#[test]
fn a_close_request_during_a_live_edit_asks_the_usual_question_over_the_kept_step() {
    for (name, make) in [("fader", fader as fn(&str) -> Live), ("knob", knob)] {
        let mut live = make(&format!("{name}-close"));
        let rest = (live.read)(&mut live.window);
        let before = state(&mut live.window);
        let quiet = notices(&mut live.window);
        hold(&mut live.window, live.from, live.to);
        let applied = (live.read)(&mut live.window);
        let held = state(&mut live.window);
        Open::Close.run(&mut live.window);
        assert_eq!(state(&mut live.window), held, "{name}");
        assert_eq!((live.read)(&mut live.window), applied, "{name}");
        assert!(!live.window.wb().studio().editor().busy(), "{name}");
        live.window.frame(&[Event::PointerMoved(live.far)]);
        live.window.frame(&[released(live.far)]);
        live.window.frame(&[]);
        assert_eq!(state(&mut live.window), held, "{name}: the old release");
        assert_eq!(notices(&mut live.window), quiet, "{name}");

        live.window.wb().answer(Choice::Cancel);
        live.window.frame(&[]);
        assert_eq!(live.window.wb().dialog(), Dialog::None, "{name}");
        assert!(live.window.wb().undo().changed, "{name}");
        assert_eq!(state(&mut live.window).project, before.project, "{name}");
        assert_eq!((live.read)(&mut live.window), rest, "{name}");
    }
}

fn two_projects(tag: &str) -> (Window, String) {
    let mut window = Window::new(tag);
    window.create_project("Other");
    window.add_track("Alt");
    save(&mut window);
    let other = save_to_string(window.wb().project());
    window.create_project("Mix");
    window.import_three();
    window.frame(&[]);
    window.click_page(1);
    assert!(window.wb().mixer_open());
    save(&mut window);
    bind_export(&mut window);
    let folder = path_in(&window, "Other");
    window.wb().set_start_directory(folder);
    (window, other)
}

fn saved_gain(window: &Window) -> f32 {
    let file = path_in(window, "Mix/project.purloom");
    let reopened = open_project(&file)
        .expect("the old project is on disk")
        .project;
    reopened.tracks()[0].mix.gain
}

#[test]
fn opening_another_project_after_a_modal_ended_a_live_edit_leaves_the_step_with_the_old_project() {
    for choice in [Choice::Save, Choice::Discard] {
        let tag = format!("swap-{choice:?}");
        let (mut window, other) = two_projects(&tag);
        let start = saved_gain(&window);
        let from = window.strip_point(0, "fader");
        hold(&mut window, from, Point::new(from.x, from.y - 40.0));
        let applied = gain_of(&mut window);
        assert_ne!(applied, format!("{start:?}"), "{choice:?}");
        let quiet = notices(&mut window);

        Open::CtrlO.run(&mut window);
        window.plain(Key::Enter);
        window.frame(&[]);
        assert_eq!(window.wb().dialog(), Dialog::Question, "{choice:?}");
        assert_eq!(
            gain_of(&mut window),
            applied,
            "{choice:?}: kept for the question"
        );
        assert!(!window.wb().studio().editor().busy(), "{choice:?}");
        assert_eq!(notices(&mut window), quiet, "{choice:?}");

        window.wb().answer(choice);
        window.settle();
        assert!(window.wb().folder().ends_with("Other"), "{choice:?}");
        assert_eq!(save_to_string(window.wb().project()), other, "{choice:?}");
        assert_eq!(window.wb().history().undo_len(), 0, "{choice:?}");
        assert_eq!(window.wb().history().redo_len(), 0, "{choice:?}");
        assert!(!window.wb().studio().is_dirty(), "{choice:?}");
        assert!(!window.wb().studio().editor().busy(), "{choice:?}");
        let expected = match choice {
            Choice::Save => applied.clone(),
            _ => format!("{start:?}"),
        };
        assert_eq!(format!("{:?}", saved_gain(&window)), expected, "{choice:?}");
        window.frame(&[Event::PointerMoved(from)]);
        window.frame(&[released(from)]);
        window.frame(&[]);
        assert_eq!(
            window.wb().history().undo_len(),
            0,
            "{choice:?}: the old release"
        );
        assert_eq!(save_to_string(window.wb().project()), other, "{choice:?}");
    }
}

#[test]
fn a_press_held_without_a_change_when_the_project_is_replaced_leaves_the_new_history_alone() {
    let (mut window, other) = two_projects("replace-empty");
    let from = window.strip_point(0, "fader");
    window.press_at(from);
    assert!(window.wb().studio().editor().busy());
    let folder = path_in(&window, "Other");
    window.frame(&[Event::FilesDropped(vec![folder])]);
    window.settle();
    assert!(window.wb().folder().ends_with("Other"));
    assert_eq!(save_to_string(window.wb().project()), other);
    assert!(!window.wb().studio().editor().busy());
    window.frame(&[Event::PointerMoved(Point::new(from.x, from.y + 40.0))]);
    window.frame(&[released(from)]);
    window.frame(&[]);
    assert_eq!(window.wb().history().undo_len(), 0);
    assert_eq!(window.wb().history().redo_len(), 0);
    assert!(!window.wb().studio().is_dirty());
    assert_eq!(save_to_string(window.wb().project()), other);
}

#[test]
fn a_previewing_drag_has_written_nothing_to_the_project_while_it_is_held() {
    let makers = [
        ("marquee", marquee as fn(&str) -> Held),
        ("note-move", move_note),
        ("note-resize", resize_note),
        ("clip-move", clip_move),
        ("clip-resize", clip_resize),
    ];
    for (name, make) in makers {
        let mut held = make(&format!("{name}-preview"));
        let untouched = state(&mut held.window);
        hold(&mut held.window, held.from, held.to);
        assert_eq!(state(&mut held.window), untouched, "{name}: held");
        held.window.frame(&[released(held.to)]);
        held.window.frame(&[]);
        assert!(!held.window.ui.is_dragging(), "{name}");
    }

    let (mut window, _, clip) = phrase_window("draw-preview", true);
    let strokes = stroke(&mut window);
    let untouched = state(&mut window);
    hold(&mut window, strokes.from, strokes.to);
    assert_eq!(state(&mut window), untouched, "draw: held");
    assert_eq!(clip_notes(&mut window, clip).len(), 3, "draw: held");
    window.frame(&[released(strokes.to)]);
    window.frame(&[]);
    assert_eq!(
        clip_notes(&mut window, clip).len(),
        4,
        "draw: the release writes"
    );
    assert_eq!(window.wb().history().undo_len(), untouched.undo + 1);
}

#[test]
fn an_automation_point_drag_writes_only_at_its_end_in_one_step() {
    let (mut window, lane) = automation_window("automation-phases");
    let at = middle_point(&mut window);
    let points = automation_points(&mut window, lane);
    let untouched = state(&mut window);
    let to = Point::new(at.x + 40.0, at.y - 30.0);
    hold(&mut window, at, to);
    assert_eq!(automation_points(&mut window, lane), points, "held");
    assert_eq!(state(&mut window), untouched, "held: project and history");
    window.frame(&[released(to)]);
    window.frame(&[]);
    assert_ne!(automation_points(&mut window, lane), points, "End writes");
    assert_eq!(window.wb().history().undo_len(), untouched.undo + 1);
}

#[test]
fn a_standalone_chain_view_keeps_the_value_a_knob_applied_when_its_capture_is_cancelled() {
    let size = (1_200_u32, 520_u32);
    let area = Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32);
    let rect = {
        let mut probe = Ui::new(TextSystem::bundled());
        probe.begin_frame(size.0, size.1, 0.0, &[]);
        let mut model = sample_chain();
        let view = purloom_ui::views::DeviceRackView {
            owner: &model.owner,
            epoch: model.epoch,
            color: model.color,
            rack: model.rack,
            cards: &model.cards,
            modulators: &model.modulators,
            insert_caret: None,
            empty: None,
        };
        let output = probe.device_rack(area, &view, &mut model.state);
        probe.end_frame();
        let card = output.cards[0].card;
        Rect::new(
            card.x + 8.0 + purloom_ui::views::KNOB_CELL_WIDTH,
            card.y + 32.0 + 22.0 + 4.0,
            purloom_ui::views::KNOB_CELL_WIDTH,
            purloom_ui::views::KNOB_CELL_HEIGHT,
        )
    };
    let at = Point::new(rect.center().x, rect.y + 20.0);
    let to = Point::new(at.x, at.y - 40.0);
    let mut ui = Ui::new(TextSystem::bundled());
    let mut content = Content::DeviceChain(Box::new(sample_chain()));
    let mut now = 0.0;
    let mut frame = |content: &mut Content, ui: &mut Ui, events: &[Event]| {
        now += 0.5;
        let _ = content.frame(ui, size, 1.0, now, events);
    };
    let value = |content: &Content| match content {
        Content::DeviceChain(view) => view.cards[0].controls[1].value,
        Content::Workbench(_) => unreachable!(),
    };
    frame(&mut content, &mut ui, &[Event::PointerMoved(at)]);
    let start = value(&content);
    frame(&mut content, &mut ui, &[pressed(at)]);
    frame(&mut content, &mut ui, &[Event::PointerMoved(to)]);
    let applied = value(&content);
    assert_eq!(applied, start + 40.0 / KNOB_DRAG_PIXELS);
    ui.cancel_capture();
    frame(&mut content, &mut ui, &[]);
    assert!(!ui.is_dragging());
    assert_eq!(
        value(&content),
        applied,
        "the cancel keeps the applied value"
    );
    frame(&mut content, &mut ui, &[Event::PointerMoved(at)]);
    frame(&mut content, &mut ui, &[released(at)]);
    assert_eq!(value(&content), applied, "the old release changes nothing");
}
