mod chrome_rig;

use chrome_rig::{audio_view, Rig};
use purloom_gfx::{Point, Rect};
use purloom_ui::theme::{CONTROL_COMPACT, SPACE_1, SPACE_2, SPACE_3, TRACK_INSTRUMENTS};
use purloom_ui::timeline::Viewport;
use purloom_ui::views::{
    ArrangementState, AutomationView, DeviceMode, DevicesView, DockAction, DockBody, DockView,
    NoteAction, NotesTool, NotesToolSet, NotesTools, NotesView, PageView, ShellAction, ShellOutput,
    ShellState, ShellView, StartView, StatusView, StripView, WaveLook, KEY_COUNT, KEY_ROW,
};
use purloom_ui::{
    thumb_span, Button, Event, MenuItem, MenuState, Modifiers, PressOutcome, ToastKind, Toasts, Ui,
    WidgetId,
};

const AREA: Rect = Rect::new(0.0, 0.0, 900.0, 400.0);
const SCALE: f64 = 0.1;
const CONTENT: f64 = 19_200.0;
const DIALOG: WidgetId = WidgetId::new("verify.dialog");
const FIELD: WidgetId = WidgetId::new("verify.field");
const MENU: WidgetId = WidgetId::new("verify.menu");

fn notes(shown: NotesToolSet) -> DockBody<'static> {
    DockBody::Notes(NotesView {
        notes: &[],
        clip: (0, 3_840),
        viewport: Viewport {
            left: 0.0,
            scale: SCALE,
        },
        content_ticks: CONTENT,
        meters: &[],
        grid_step: 240,
        playhead: None,
        color: TRACK_INSTRUMENTS,
        hint: None,
        tools: NotesTools {
            tool: NotesTool::Select,
            snap_enabled: true,
            default_length: None,
            shown,
        },
        tool_keys: &[],
    })
}

fn other_docks() -> [(&'static str, DockBody<'static>); 3] {
    [
        (
            "Audio",
            DockBody::Audio(audio_view(&[], &WaveLook::Absent, false)),
        ),
        (
            "Devices",
            DockBody::Devices(DevicesView {
                mode: DeviceMode::Panel,
                graph: None,
                layout: None,
                grid: None,
                can_edit: false,
                color: TRACK_INSTRUMENTS,
                rack: WidgetId::new("verify.rack"),
                chain: &[],
                name: "",
                enabled: false,
                position: (0, 0),
                controls: &[],
                presets: &[],
                empty: None,
            }),
        ),
        (
            "Automation",
            DockBody::Automation(AutomationView {
                targets: &[],
                lane: None,
                viewport: Viewport {
                    left: 0.0,
                    scale: SCALE,
                },
                content_ticks: CONTENT,
                meters: &[],
                grid_step: 240,
                playhead: None,
                color: TRACK_INSTRUMENTS,
            }),
        ),
    ]
}

struct Fixture {
    rig: Rig,
    shell: ShellState,
    arrangement: ArrangementState,
    height: f32,
}

impl Fixture {
    fn new() -> Self {
        Self {
            rig: Rig::sized((AREA.width as u32, AREA.height as u32)),
            shell: ShellState::default(),
            arrangement: ArrangementState::default(),
            height: 190.0,
        }
    }

    fn frame_with<R>(
        &mut self,
        events: &[Event],
        body: Option<DockBody<'_>>,
        after: impl FnOnce(&mut Ui) -> R,
    ) -> (ShellOutput, bool, R) {
        let view = ShellView {
            strip: StripView {
                menus: &[],
                project: "Fixture",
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
            dock: body.map(|body| DockView {
                title: "Clip",
                color: TRACK_INSTRUMENTS,
                body,
                height: self.height,
                expanded: false,
            }),
            status: StatusView {
                project: "Fixture",
                busy: None,
                progress: None,
                cancelable: false,
                message: None,
                audio: None,
            },
        };
        let state = &mut self.shell;
        let arrangement = &mut self.arrangement;
        self.rig
            .frame(events, |ui| {
                let pre_draw = ui.notes_dock_has_capture();
                let output = ui.shell(AREA, &view, state, arrangement);
                (output, pre_draw, after(ui))
            })
            .0
    }

    fn frame(&mut self, events: &[Event], body: Option<DockBody<'_>>) -> ShellOutput {
        self.frame_with(events, body, |_| ()).0
    }

    fn ui(&self) -> &Ui {
        &self.rig.ui
    }
}

fn close(output: &ShellOutput) -> Point {
    let dock = output.layout.dock;
    Point::new(
        dock.right() - SPACE_3 - CONTROL_COMPACT / 2.0,
        dock.y + SPACE_2 + CONTROL_COMPACT / 2.0,
    )
}

fn expand(output: &ShellOutput) -> Point {
    let point = close(output);
    Point::new(point.x - CONTROL_COMPACT - SPACE_1, point.y)
}

fn tool_cell(strip: Rect, index: usize) -> Point {
    Point::new(
        strip.x + (CONTROL_COMPACT + SPACE_1) * index as f32 + CONTROL_COMPACT / 2.0,
        strip.center().y,
    )
}

fn tool_gap(strip: Rect) -> Point {
    Point::new(strip.x + CONTROL_COMPACT + SPACE_1 / 2.0, strip.center().y)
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

#[test]
fn every_header_control_owns_the_hold_but_not_the_release() {
    let mut fixture = Fixture::new();
    let body = Some(notes(NotesToolSet::ALL));
    let output = fixture.frame(&[], body);
    let strip = output.notes.as_ref().unwrap().tools_strip;
    let header = [
        (close(&output), Button::Primary, DockAction::Close),
        (expand(&output), Button::Primary, DockAction::Expand),
        (
            tool_gap(strip),
            Button::Secondary,
            DockAction::Notes(NoteAction::CustomizeTools { anchor: strip }),
        ),
    ];
    let tools = NotesTool::ALL.into_iter().enumerate().map(|(index, tool)| {
        (
            tool_cell(strip, index),
            Button::Primary,
            DockAction::Notes(NoteAction::SetTool { tool }),
        )
    });
    let mut ownership = Vec::new();
    for (point, button, action) in header.into_iter().chain(tools) {
        let pressed = fixture.frame(&[down(button, point)], body);
        assert!(pressed.actions.is_empty(), "{action:?}");
        assert_eq!(fixture.ui().captured_button(), Some(button), "{action:?}");
        assert!(!fixture.ui().notes_grid_or_lane_has_capture(), "{action:?}");
        let held = fixture.ui().notes_dock_has_capture();
        let released = fixture.frame(&[up(button, point)], body);
        assert_eq!(released.actions, [ShellAction::Dock(action)]);
        assert_eq!(fixture.ui().captured_button(), None);
        ownership.push((action, held, fixture.ui().notes_dock_has_capture()));
    }
    assert!(
        ownership
            .iter()
            .all(|(_, held, released)| *held && !released),
        "{ownership:?}"
    );
}

#[test]
fn header_coordinates_do_not_claim_the_other_three_docks() {
    let mut fixture = Fixture::new();
    let shown = fixture.frame(&[], Some(notes(NotesToolSet::ALL)));
    let strip = shown.notes.as_ref().unwrap().tools_strip;
    let blank = [
        tool_cell(strip, 0),
        tool_cell(strip, 1),
        tool_cell(strip, 2),
        tool_gap(strip),
    ];
    for (name, body) in other_docks() {
        fixture.frame(&[], Some(body));
        for (point, expects_capture) in [(close(&shown), true), (expand(&shown), true)]
            .into_iter()
            .chain(blank.map(|point| (point, false)))
        {
            fixture.frame(&[down(Button::Primary, point)], Some(body));
            assert_eq!(
                fixture.ui().is_dragging(),
                expects_capture,
                "{name} {point:?}"
            );
            assert!(!fixture.ui().notes_dock_has_capture(), "{name} {point:?}");
            fixture.frame(&[up(Button::Primary, point)], Some(body));
        }
    }
}

#[test]
fn menu_row_at_the_close_position_is_not_a_notes_capture() {
    let mut fixture = Fixture::new();
    let body = Some(notes(NotesToolSet::ALL));
    let point = close(&fixture.frame(&[], body));
    let items = [MenuItem {
        label: "Overlay item".into(),
        shortcut: None,
        enabled: true,
        checked: None,
        separator_after: false,
    }];
    let mut menu = MenuState {
        open: true,
        anchor: Rect::new(point.x - 10.0, point.y - 9.0, 10.0, 0.0),
        highlighted: None,
    };
    for (events, expected) in [
        ([down(Button::Primary, point)], None),
        ([up(Button::Primary, point)], Some(0)),
    ] {
        if expected.is_none() {
            fixture.frame_with(&[], body, |ui| ui.menu(MENU, &items, &mut menu));
        }
        let (output, _, response) =
            fixture.frame_with(&events, body, |ui| ui.menu(MENU, &items, &mut menu));
        assert_eq!(response.chosen, expected);
        assert!(!response.dismissed);
        assert!(output.actions.is_empty());
        assert_eq!(fixture.ui().is_dragging(), expected.is_none());
        assert!(!fixture.ui().notes_dock_has_capture());
    }
}

#[test]
fn dialog_field_at_the_expand_position_is_not_a_notes_capture() {
    let mut fixture = Fixture::new();
    let body = Some(notes(NotesToolSet::ALL));
    let point = expand(&fixture.frame(&[], body));
    let draw = |ui: &mut Ui| {
        let rect = ui.begin_modal(DIALOG, "Overlay", (900.0, 380.0));
        assert!(rect.contains(point));
        let hit = ui.interact(FIELD, rect);
        assert!(!ui.end_modal());
        hit
    };
    fixture.frame_with(&[], body, draw);
    let (output, _, hit) = fixture.frame_with(&[down(Button::Primary, point)], body, draw);
    assert!(hit.pressed && hit.active);
    assert!(output.actions.is_empty());
    assert_eq!(fixture.ui().captured_button(), Some(Button::Primary));
    assert!(!fixture.ui().notes_dock_has_capture());
    let (output, _, hit) = fixture.frame_with(&[up(Button::Primary, point)], body, draw);
    assert!(hit.clicked);
    assert!(output.actions.is_empty());
    assert_eq!(fixture.ui().captured_button(), None);
}

#[test]
fn toast_at_the_close_position_is_not_a_notes_capture() {
    let mut fixture = Fixture::new();
    fixture.height = 56.0;
    let body = Some(notes(NotesToolSet::ALL));
    let point = close(&fixture.frame(&[], body));
    let mut toasts = Toasts::default();
    toasts.push(
        "Overlay above the Dock close button",
        ToastKind::Info,
        fixture.ui().now(),
    );
    fixture.frame_with(&[], body, |ui| ui.toasts(&mut toasts));
    let (output, _, ()) = fixture.frame_with(&[down(Button::Primary, point)], body, |ui| {
        ui.toasts(&mut toasts)
    });
    assert!(output.actions.is_empty());
    assert_eq!(fixture.ui().captured_button(), Some(Button::Primary));
    assert!(!fixture.ui().notes_dock_has_capture());
    let (output, _, ()) = fixture.frame_with(&[up(Button::Primary, point)], body, |ui| {
        ui.toasts(&mut toasts)
    });
    assert!(output.actions.is_empty());
    assert!(toasts.is_empty());
    assert_eq!(fixture.ui().captured_button(), None);
}

#[test]
fn settled_hidden_tools_leave_no_capture_at_the_vacated_positions() {
    let mut fixture = Fixture::new();
    let output = fixture.frame(&[], Some(notes(NotesToolSet::ALL)));
    let original = output.notes.unwrap().tools_strip;
    let body = Some(notes(NotesToolSet::NONE));
    let visible = fixture.frame(&[], body).notes.unwrap().tools_strip;
    assert_eq!(visible.width, CONTROL_COMPACT);
    assert_eq!(visible.right(), original.right());
    for button in [Button::Primary, Button::Secondary, Button::Middle] {
        for point in [
            tool_cell(original, 0),
            tool_cell(original, 1),
            tool_gap(original),
        ] {
            let output = fixture.frame(&[down(button, point)], body);
            assert!(output.actions.is_empty());
            assert_eq!(fixture.ui().captured_button(), None, "{button:?} {point:?}");
            assert!(!fixture.ui().notes_dock_has_capture());
            fixture.frame(&[up(button, point)], body);
        }
    }
    let point = visible.center();
    fixture.frame(&[down(Button::Primary, point)], body);
    assert_eq!(fixture.ui().captured_button(), Some(Button::Primary));
    let held = fixture.ui().notes_dock_has_capture();
    let release = fixture.frame(&[up(Button::Primary, point)], body);
    assert_eq!(
        release.actions,
        [ShellAction::Dock(DockAction::Notes(NoteAction::SetTool {
            tool: NotesTool::Select
        }))]
    );
    assert!(!fixture.ui().notes_dock_has_capture());
    assert!(held, "the active Select button is still drawn");
}

#[test]
fn notes_ownership_is_reset_on_begin_and_survives_end_until_next_begin() {
    let mut fixture = Fixture::new();
    let body = Some(notes(NotesToolSet::ALL));
    let point = expand(&fixture.frame(&[], body));
    let mut observations = Vec::new();
    for (events, draw) in [
        (&[down(Button::Primary, point)][..], body),
        (&[][..], Some(other_docks()[0].1)),
        (&[][..], None),
        (&[][..], body),
    ] {
        let (_, before_draw, after_draw) =
            fixture.frame_with(events, draw, |ui| ui.notes_dock_has_capture());
        observations.push((
            before_draw,
            after_draw,
            fixture.ui().notes_dock_has_capture(),
        ));
        assert_eq!(fixture.ui().captured_button(), Some(Button::Primary));
    }
    fixture.frame(&[up(Button::Primary, point)], body);
    assert_eq!(fixture.ui().captured_button(), None);
    assert!(!fixture.ui().notes_dock_has_capture());
    assert_eq!(
        observations,
        [
            (false, true, true),
            (false, false, false),
            (false, false, false),
            (false, true, true)
        ]
    );
}

#[test]
fn existing_grid_lane_and_scrollbar_capture_flags_stay_distinct() {
    let mut fixture = Fixture::new();
    let body = Some(notes(NotesToolSet::ALL));
    let layout = fixture.frame(&[], body).notes.unwrap().layout;
    let (vstart, vlen) = thumb_span(
        KEY_COUNT as f32 * KEY_ROW,
        layout.grid.height,
        0.0,
        layout.vbar.height,
    );
    let (hstart, hlen) = thumb_span(
        (CONTENT * SCALE) as f32,
        layout.grid.width,
        0.0,
        layout.hbar.width,
    );
    for (point, grid_or_lane) in [
        (layout.grid.center(), true),
        (layout.lane.center(), true),
        (
            Point::new(layout.vbar.center().x, layout.vbar.y + vstart + vlen / 2.0),
            false,
        ),
        (
            Point::new(layout.hbar.x + hstart + hlen / 2.0, layout.hbar.center().y),
            false,
        ),
    ] {
        fixture.frame(&[down(Button::Primary, point)], body);
        assert_eq!(
            fixture.ui().captured_button(),
            Some(Button::Primary),
            "{point:?}"
        );
        assert!(fixture.ui().notes_dock_has_capture(), "{point:?}");
        assert_eq!(
            fixture.ui().notes_grid_or_lane_has_capture(),
            grid_or_lane,
            "{point:?}"
        );
        fixture.frame(&[up(Button::Primary, point)], body);
        assert_eq!(fixture.ui().captured_button(), None);
        assert!(
            !fixture.ui().notes_dock_has_capture()
                && !fixture.ui().notes_grid_or_lane_has_capture()
        );
    }
}

#[test]
fn closing_does_not_leave_capture_on_the_action_or_the_first_closed_frame() {
    let mut fixture = Fixture::new();
    let body = Some(notes(NotesToolSet::ALL));
    let point = close(&fixture.frame(&[], body));
    fixture.frame(&[down(Button::Primary, point)], body);
    let held = fixture.ui().notes_dock_has_capture();
    let output = fixture.frame(&[up(Button::Primary, point)], body);
    assert_eq!(output.actions, [ShellAction::Dock(DockAction::Close)]);
    assert_eq!(fixture.ui().captured_button(), None);
    assert!(!fixture.ui().notes_dock_has_capture());
    fixture.frame(&[], None);
    assert_eq!(fixture.ui().captured_button(), None);
    assert!(!fixture.ui().notes_dock_has_capture());
    assert!(held, "the close press must be owned before it is released");
}

#[test]
fn duplicate_and_other_button_presses_follow_existing_same_frame_arbitration() {
    let mut fixture = Fixture::new();
    let body = Some(notes(NotesToolSet::ALL));
    let point = expand(&fixture.frame(&[], body));
    fixture.frame(
        &[down(Button::Secondary, point), down(Button::Primary, point)],
        body,
    );
    assert_eq!(fixture.ui().captured_button(), Some(Button::Secondary));
    assert_eq!(
        fixture.ui().primary_presses()[0].outcome,
        PressOutcome::Rejected
    );
    let secondary_owned = fixture.ui().notes_dock_has_capture();
    fixture.frame(&[up(Button::Primary, point)], body);
    assert_eq!(fixture.ui().captured_button(), Some(Button::Secondary));
    fixture.frame(&[up(Button::Secondary, point)], body);
    fixture.frame(
        &[down(Button::Primary, point), down(Button::Primary, point)],
        body,
    );
    let presses = fixture.ui().primary_presses();
    assert_eq!(presses.len(), 2);
    assert!(matches!(
        presses[0].outcome,
        PressOutcome::Accepted {
            target: Some(_),
            ..
        }
    ));
    assert_eq!(presses[1].outcome, PressOutcome::Rejected);
    assert_eq!(fixture.ui().captured_button(), None);
    assert!(!fixture.ui().notes_dock_has_capture());
    assert!(
        secondary_owned,
        "the rejected primary press must not disown the secondary hold"
    );
}

#[test]
fn loss_and_focus_handoff_do_not_look_like_a_live_header_hold() {
    let mut fixture = Fixture::new();
    let body = Some(notes(NotesToolSet::ALL));
    let shown = fixture.frame(&[], body);
    let point = close(&shown);
    fixture.frame_with(&[], body, |ui| ui.focus(FIELD));
    let (output, _, focus) = fixture.frame_with(
        &[Event::PointerMoved(point), down(Button::Primary, point)],
        body,
        |ui| (ui.focused(), ui.keyboard_free_at(0), ui.keyboard_free_at(1)),
    );
    assert!(output.actions.is_empty());
    assert_eq!(focus, (None, false, true));
    let held = fixture.ui().notes_dock_has_capture();
    let output = fixture.frame(
        &[
            Event::Focus(false),
            down(Button::Primary, point),
            up(Button::Primary, point),
        ],
        body,
    );
    assert!(output.actions.is_empty());
    assert_eq!(
        fixture.ui().primary_presses()[0].outcome,
        PressOutcome::Rejected
    );
    assert_eq!(fixture.ui().captured_button(), None);
    assert!(!fixture.ui().notes_dock_has_capture());
    fixture.frame(&[down(Button::Primary, point)], body);
    let reacquired = fixture.ui().notes_dock_has_capture();
    fixture.rig.ui.cancel_capture();
    fixture.frame(&[], body);
    assert_eq!(fixture.ui().captured_button(), None);
    assert!(!fixture.ui().notes_dock_has_capture());
    assert!(
        held && reacquired,
        "accepted header presses on either side of the loss must be owned"
    );
}

#[test]
fn observe_header_identity_when_the_owner_or_visibility_changes_mid_hold() {
    let mut fixture = Fixture::new();
    let body = Some(notes(NotesToolSet::ALL));
    let audio = Some(other_docks()[0].1);
    let point = close(&fixture.frame(&[], audio));
    fixture.frame(&[down(Button::Primary, point)], audio);
    assert!(!fixture.ui().notes_dock_has_capture());
    let (_, _, after_switch) = fixture.frame_with(&[], body, |ui| ui.notes_dock_has_capture());
    assert_eq!(fixture.ui().captured_button(), Some(Button::Primary));
    fixture.frame(&[up(Button::Primary, Point::new(0.0, 0.0))], body);
    let strip = fixture.frame(&[], body).notes.unwrap().tools_strip;
    fixture.frame(&[down(Button::Primary, tool_cell(strip, 2))], body);
    let hidden = Some(notes(NotesToolSet::NONE));
    let (_, _, after_hiding) = fixture.frame_with(&[], hidden, |ui| ui.notes_dock_has_capture());
    assert_eq!(fixture.ui().captured_button(), Some(Button::Primary));
    let (_, _, after_settling) = fixture.frame_with(&[], hidden, |ui| ui.notes_dock_has_capture());
    let output = fixture.frame(&[up(Button::Primary, tool_cell(strip, 2))], hidden);
    assert!(output.actions.is_empty());
    assert_eq!(fixture.ui().captured_button(), None);
    assert!(!fixture.ui().notes_dock_has_capture());
    println!("mid-hold: Audio CLOSE → Notes={after_switch}; held Erase → hidden={after_hiding}; still hidden={after_settling}");
}
