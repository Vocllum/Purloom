mod chrome_rig;

use chrome_rig::{audio_view, Rig};
use purloom_gfx::{Point, Rect, Scene};
use purloom_ui::theme::{SPACE_4, TOAST_BOTTOM_CLEARANCE, TOAST_HEIGHT, TRACK_INSTRUMENTS};
use purloom_ui::timeline::Viewport;
use purloom_ui::views::{
    ArrangementState, AutomationView, DeviceMode, DevicesView, DockBody, DockView, NotesTool,
    NotesToolSet, NotesTools, NotesView, PageView, ShellOutput, ShellState, ShellView, StartView,
    StatusView, StripView, WaveLook,
};
use purloom_ui::{Button, Event, MenuItem, MenuState, Modifiers, ToastKind, Toasts, Ui, WidgetId};

const SIZE: (u32, u32) = (368, 400);
const AREA: Rect = Rect::new(0.0, 0.0, 368.0, 400.0);
const BUTTONS: [Button; 3] = [Button::Primary, Button::Secondary, Button::Middle];
const MENU: WidgetId = WidgetId::new("test.header-capture.menu");
const DIALOG: WidgetId = WidgetId::new("test.header-capture.dialog");
const HELD: (bool, bool, bool) = (true, true, false);
const OTHER: (bool, bool, bool) = (true, false, false);
const NONE: (bool, bool, bool) = (false, false, false);
static ABSENT: WaveLook = WaveLook::Absent;

fn notes(tool: NotesTool, shown: NotesToolSet) -> DockBody<'static> {
    DockBody::Notes(NotesView {
        notes: &[],
        clip: (0, 3_840),
        viewport: Viewport {
            left: 0.0,
            scale: 0.1,
        },
        content_ticks: 7_680.0,
        meters: &[],
        grid_step: 240,
        playhead: None,
        color: TRACK_INSTRUMENTS,
        hint: None,
        tools: NotesTools {
            tool,
            snap_enabled: true,
            default_length: None,
            shown,
        },
        tool_keys: &[],
    })
}

fn audio() -> DockBody<'static> {
    DockBody::Audio(audio_view(&[], &ABSENT, false))
}

fn automation() -> DockBody<'static> {
    DockBody::Automation(AutomationView {
        targets: &[],
        lane: None,
        viewport: Viewport {
            left: 0.0,
            scale: 0.1,
        },
        content_ticks: 7_680.0,
        meters: &[],
        grid_step: 240,
        playhead: None,
        color: TRACK_INSTRUMENTS,
    })
}

fn devices() -> DockBody<'static> {
    DockBody::Devices(DevicesView {
        mode: DeviceMode::Panel,
        graph: None,
        layout: None,
        grid: None,
        can_edit: false,
        color: TRACK_INSTRUMENTS,
        rack: WidgetId::new("test.rack"),
        chain: &[],
        name: "",
        enabled: false,
        position: (0, 0),
        controls: &[],
        presets: &[],
        empty: None,
    })
}

fn shell_view(body: DockBody<'static>) -> ShellView<'static> {
    ShellView {
        strip: StripView {
            menus: &[],
            project: "Song",
            dirty: false,
            pins: &[],
        },
        page: PageView::Start(StartView {
            opening: None,
            primary_key: "Ctrl",
        }),
        pages: None,
        inspector: None,
        browser: None,
        transport: None,
        dock: Some(DockView {
            title: "Dock",
            color: TRACK_INSTRUMENTS,
            body,
            height: 220.0,
            expanded: false,
        }),
        status: StatusView {
            project: "Song",
            busy: None,
            progress: None,
            cancelable: false,
            message: None,
            audio: None,
        },
    }
}

fn closed_view() -> ShellView<'static> {
    ShellView {
        dock: None,
        ..shell_view(audio())
    }
}

fn down(button: Button, at: Point) -> Event {
    Event::ButtonPressed {
        button,
        at,
        modifiers: Modifiers::default(),
    }
}

fn up(button: Button, at: Point) -> Event {
    Event::ButtonReleased { button, at }
}

fn item(label: &str) -> MenuItem {
    MenuItem {
        label: label.to_owned(),
        shortcut: None,
        enabled: true,
        checked: None,
        separator_after: false,
    }
}

struct Dock {
    rig: Rig,
    state: ShellState,
    body: DockBody<'static>,
}

struct Places {
    close: Point,
    expand: Point,
    gap: Point,
    tools: Vec<Point>,
    strip: Rect,
    grid: Point,
}

impl Dock {
    fn new(body: DockBody<'static>) -> Self {
        Self {
            rig: Rig::sized(SIZE),
            state: ShellState::default(),
            body,
        }
    }

    fn frame_with(
        &mut self,
        events: &[Event],
        extra: impl FnOnce(&mut Ui),
    ) -> (ShellOutput, Scene) {
        let Self { rig, state, body } = self;
        rig.frame(events, |ui| {
            let output = ui.shell(
                AREA,
                &shell_view(*body),
                state,
                &mut ArrangementState::default(),
            );
            extra(ui);
            output
        })
    }

    fn frame(&mut self, events: &[Event]) -> ShellOutput {
        self.frame_with(events, |_| {}).0
    }

    fn places(&mut self) -> Places {
        self.frame(&[]);
        let output = self.frame(&[]);
        let y = output.layout.dock.y + 8.0;
        let centre = |x: f32| Point::new(x + 12.0, y + 12.0);
        let (strip, grid) = match &output.notes {
            Some(notes) => (
                notes.tools_strip,
                Point::new(
                    notes.layout.grid.x + notes.layout.grid.width / 2.0,
                    notes.layout.grid.y + 20.0,
                ),
            ),
            None => (Rect::new(0.0, 0.0, 0.0, 0.0), Point::new(0.0, 0.0)),
        };
        let count = ((strip.width + 4.0) / 28.0).round() as usize;
        Places {
            close: centre(332.0),
            expand: centre(304.0),
            gap: Point::new(strip.x + 26.0, y + 12.0),
            tools: (0..count)
                .map(|index| centre(strip.x + 28.0 * index as f32))
                .collect(),
            strip,
            grid,
        }
    }

    fn observe(&mut self, events: &[Event], body: Option<DockBody<'static>>) -> (bool, bool, bool) {
        let Self { rig, state, .. } = self;
        let mut seen = (false, false);
        rig.frame(events, |ui| {
            let before = ui.notes_dock_has_capture();
            let view = match body {
                Some(body) => shell_view(body),
                None => closed_view(),
            };
            ui.shell(AREA, &view, state, &mut ArrangementState::default());
            seen = (before, ui.notes_dock_has_capture());
        });
        (seen.0, seen.1, self.rig.ui.notes_dock_has_capture())
    }

    fn held(&self) -> (bool, bool, bool) {
        (
            self.rig.ui.is_dragging(),
            self.rig.ui.notes_dock_has_capture(),
            self.rig.ui.notes_grid_or_lane_has_capture(),
        )
    }
}

fn header_spots(places: &Places) -> Vec<(String, Point)> {
    let mut spots = vec![
        ("close".to_owned(), places.close),
        ("expand".to_owned(), places.expand),
        ("the gap of the tool strip".to_owned(), places.gap),
    ];
    spots.extend(
        places
            .tools
            .iter()
            .enumerate()
            .map(|(index, at)| (format!("tool {index}"), *at)),
    );
    spots
}

#[test]
fn the_header_controls_of_a_notes_dock_hold_the_dock_capture_of_any_button() {
    let mut dock = Dock::new(notes(NotesTool::Draw, NotesToolSet::ALL));
    let places = dock.places();
    assert_eq!(places.tools.len(), 3);
    for (name, at) in header_spots(&places) {
        for button in BUTTONS {
            dock.frame(&[down(button, at)]);
            assert_eq!(dock.held(), HELD, "{name} {button:?}");
            dock.frame(&[up(button, at)]);
            assert_eq!(dock.held(), NONE, "{name} {button:?}");
        }
    }
}

#[test]
fn close_and_expand_of_the_other_docks_are_not_the_notes_dock_capture() {
    for (name, body) in [
        ("audio", audio()),
        ("automation", automation()),
        ("devices", devices()),
    ] {
        let mut dock = Dock::new(body);
        let places = dock.places();
        for (control, at) in [("close", places.close), ("expand", places.expand)] {
            for button in BUTTONS {
                dock.frame(&[down(button, at)]);
                assert_eq!(dock.held(), OTHER, "{name} {control} {button:?}");
                dock.frame(&[up(button, at)]);
                assert_eq!(dock.held(), NONE, "{name} {control} {button:?}");
            }
        }
    }
}

#[test]
fn a_header_capture_is_the_notes_dock_only_in_a_frame_that_drew_the_notes_dock() {
    let mut dock = Dock::new(notes(NotesTool::Draw, NotesToolSet::ALL));
    let places = dock.places();
    dock.frame(&[down(Button::Primary, places.close)]);
    assert_eq!(dock.held(), HELD);
    dock.body = audio();
    dock.frame(&[]);
    assert_eq!(dock.held(), OTHER);
    dock.body = notes(NotesTool::Draw, NotesToolSet::ALL);
    dock.frame(&[]);
    assert_eq!(dock.held(), HELD);
    dock.rig.frame(&[], |_| {});
    assert_eq!(dock.held(), OTHER);
    dock.frame(&[up(Button::Primary, places.close)]);
    assert_eq!(dock.held(), NONE);
}

#[test]
fn a_menu_row_a_dialog_and_a_toast_over_the_notes_dock_are_not_its_capture() {
    let mut dock = Dock::new(notes(NotesTool::Draw, NotesToolSet::ALL));
    let places = dock.places();
    let items = [item("Open"), item("Save"), item("Close")];
    let mut menu = MenuState {
        open: true,
        anchor: Rect::new(20.0, 20.0, 60.0, 24.0),
        highlighted: None,
    };
    let row = Point::new(60.0, 56.0);
    for button in BUTTONS {
        let mut draw = |dock: &mut Dock, events: &[Event]| {
            dock.frame_with(events, |ui| {
                let _ = ui.menu(MENU, &items, &mut menu);
            });
        };
        draw(&mut dock, &[]);
        draw(&mut dock, &[]);
        draw(&mut dock, &[down(button, row)]);
        assert_eq!(dock.held(), OTHER, "menu row {button:?}");
        draw(&mut dock, &[up(button, row)]);
        menu = MenuState {
            open: true,
            anchor: Rect::new(20.0, 20.0, 60.0, 24.0),
            highlighted: None,
        };
    }

    let dialog = |dock: &mut Dock, events: &[Event]| {
        dock.frame_with(events, |ui| {
            ui.begin_modal(DIALOG, "Export", (200.0, 120.0));
            ui.end_modal();
        });
    };
    dialog(&mut dock, &[]);
    dialog(&mut dock, &[]);
    for button in BUTTONS {
        dialog(&mut dock, &[down(button, places.close)]);
        assert_eq!(dock.held(), OTHER, "dialog over close {button:?}");
        dialog(&mut dock, &[up(button, places.close)]);
        assert_eq!(dock.held(), NONE, "dialog over close {button:?}");
    }

    let mut toasts = Toasts::default();
    toasts.push("Saved", ToastKind::Info, 0.0);
    let at = Point::new(
        AREA.right() - SPACE_4 - 8.0,
        AREA.bottom() - TOAST_BOTTOM_CLEARANCE - TOAST_HEIGHT / 2.0,
    );
    let mut draw = |dock: &mut Dock, events: &[Event]| {
        dock.frame_with(events, |ui| ui.toasts(&mut toasts));
    };
    draw(&mut dock, &[]);
    draw(&mut dock, &[down(Button::Primary, at)]);
    assert_eq!(dock.held(), OTHER, "toast");
}

#[test]
fn only_the_tools_that_are_shown_have_a_button_to_hold() {
    let mut dock = Dock::new(notes(NotesTool::Select, NotesToolSet::ALL));
    let all = dock.places();
    dock.body = notes(NotesTool::Erase, NotesToolSet::NONE);
    let few = dock.places();
    assert_eq!(few.tools.len(), 1);
    assert_eq!(few.strip.width, 24.0);
    for button in [Button::Primary, Button::Secondary] {
        dock.frame(&[down(button, few.tools[0])]);
        assert_eq!(dock.held(), HELD, "the drawn tool {button:?}");
        dock.frame(&[up(button, few.tools[0])]);
        for hidden in [all.tools[0], all.tools[1]] {
            dock.frame(&[down(button, hidden)]);
            assert_eq!(dock.held(), NONE, "a hidden tool {hidden:?} {button:?}");
            dock.frame(&[up(button, hidden)]);
        }
    }
}

#[test]
fn a_cancelled_header_capture_ends_with_the_next_frame() {
    let mut dock = Dock::new(notes(NotesTool::Draw, NotesToolSet::ALL));
    let places = dock.places();
    for (name, at) in header_spots(&places) {
        dock.frame(&[down(Button::Primary, at)]);
        assert_eq!(dock.held(), HELD, "{name}");
        dock.rig.ui.cancel_capture();
        assert_eq!(dock.held(), HELD, "{name}");
        dock.frame(&[]);
        assert_eq!(dock.held(), NONE, "{name}");
        dock.frame(&[up(Button::Primary, at)]);
    }
}

#[test]
fn a_header_press_is_not_a_tool_change_capture_but_a_grid_press_is_both() {
    let mut dock = Dock::new(notes(NotesTool::Draw, NotesToolSet::ALL));
    let places = dock.places();
    for button in BUTTONS {
        for (name, at) in header_spots(&places) {
            dock.frame(&[down(button, at)]);
            let (dragging, _, tool_change) = dock.held();
            assert!(dragging && !tool_change, "{name} {button:?}");
            dock.frame(&[up(button, at)]);
        }
        dock.frame(&[down(button, places.grid)]);
        assert_eq!(dock.held(), (true, true, true), "grid {button:?}");
        dock.frame(&[up(button, places.grid)]);
        assert_eq!(dock.held(), NONE, "grid {button:?}");
    }
}

#[test]
fn a_header_hold_survives_a_frame_without_a_dock_and_is_the_notes_dock_again_when_redrawn() {
    let mut dock = Dock::new(notes(NotesTool::Draw, NotesToolSet::ALL));
    let places = dock.places();
    let body = Some(notes(NotesTool::Draw, NotesToolSet::ALL));
    for (name, at) in [
        ("close", places.close),
        ("expand", places.expand),
        ("a tool", places.tools[1]),
    ] {
        let pressed = dock.observe(&[down(Button::Primary, at)], body);
        assert_eq!(pressed, (false, true, true), "{name} pressed");
        let without = dock.observe(&[], None);
        assert_eq!(without, (false, false, false), "{name} without a Dock");
        assert_eq!(dock.rig.ui.captured_button(), Some(Button::Primary));
        let redrawn = dock.observe(&[], body);
        assert_eq!(redrawn, (false, true, true), "{name} redrawn");
        let again = dock.observe(&[], body);
        assert_eq!(again, (false, true, true), "{name} redrawn again");
        dock.frame(&[up(Button::Primary, at)]);
        assert_eq!(dock.held(), NONE, "{name} released");
    }
}

#[test]
fn a_tool_hidden_while_held_stays_the_dock_capture_until_it_is_released() {
    let mut dock = Dock::new(notes(NotesTool::Select, NotesToolSet::ALL));
    let places = dock.places();
    let erase = places.tools[2];
    let hidden = Some(notes(NotesTool::Select, NotesToolSet::NONE));
    for button in [Button::Primary, Button::Secondary] {
        dock.body = notes(NotesTool::Select, NotesToolSet::ALL);
        dock.frame(&[]);
        dock.frame(&[down(button, erase)]);
        assert_eq!(dock.held(), HELD, "{button:?} pressed");
        dock.body = notes(NotesTool::Select, NotesToolSet::NONE);
        assert_eq!(dock.observe(&[], hidden), (false, true, true), "{button:?}");
        assert_eq!(dock.observe(&[], hidden), (false, true, true), "{button:?}");
        let strip = dock.frame(&[]).notes.expect("the notes output").tools_strip;
        assert_eq!(strip.width, 24.0, "{button:?} the Erase button is gone");
        assert_eq!(dock.held(), HELD, "{button:?} hidden");
        let released = dock.frame(&[up(button, erase)]);
        assert!(
            released.actions.is_empty(),
            "{button:?} {:?}",
            released.actions
        );
        assert_eq!(dock.held(), NONE, "{button:?} released");
    }
}

#[test]
fn the_dock_header_ids_are_the_documented_children_of_the_dock_root() {
    let root = WidgetId::new("shell.dock");
    let spot = Rect::new(100.0, 100.0, 60.0, 24.0);
    let cases = [
        ("the tool strip", root.child(0), true),
        ("close", root.child(1), true),
        ("expand", root.child(2), true),
        ("the first tool", root.child(3), true),
        ("the second tool", root.child(4), true),
        ("the third tool", root.child(5), true),
        ("the id after the tools", root.child(6), false),
        ("the id after that", root.child(7), false),
        ("the Dock root itself", root, false),
    ];
    let mut dock = Dock::new(notes(NotesTool::Draw, NotesToolSet::ALL));
    dock.places();
    for (name, probe, owned) in cases {
        let draw = |dock: &mut Dock, events: &[Event]| {
            dock.frame_with(events, |ui| {
                ui.begin_overlay();
                ui.interact(probe, spot);
                ui.end_overlay();
            });
        };
        draw(&mut dock, &[]);
        draw(&mut dock, &[down(Button::Primary, spot.center())]);
        assert_eq!(dock.held(), (true, owned, false), "{name}");
        draw(&mut dock, &[up(Button::Primary, spot.center())]);
        assert_eq!(dock.held(), NONE, "{name} released");
    }
}
