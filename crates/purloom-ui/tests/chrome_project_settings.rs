mod chrome_rig;

use std::sync::Arc;

use chrome_rig::{at, press, Rig};
use purloom_gfx::{Color, Command, Mask, Point, Rect, Scene};
use purloom_ui::theme::{
    ACCENT_RECORD, BORDER_SUBTLE, RADIUS_PANEL, SURFACE_RAISED, TEXT_11, TEXT_12, TEXT_13, TEXT_15,
    TEXT_DISABLED, TEXT_MUTED, TEXT_ON_PRIMARY, TEXT_PRIMARY, TEXT_SECONDARY,
};
use purloom_ui::views::{ProjectSettingsAction, ProjectSettingsState, ProjectSettingsView};
use purloom_ui::{
    Event, ImeEvent, Interaction, Key, Modifiers, TextField, TextStyle, TextSystem, Ui, WidgetId,
};

const ID: WidgetId = WidgetId::new("project-settings");
const LEGACY: &str = "This project uses the original fade: 4.0 ms on every edge.";
const RANGE: &str = "Fade length needs 0 to 50 ms.";
const NUMBER: &str = "Enter a number of milliseconds.";
const SKIP_HELP: &str = "Edges below -72 dBFS are left alone, so hits keep their attack.";
const SKIP_WIDTH: f32 = 408.0;
const SCOPE_WIDTH: f32 = 424.0;
const SCOPE_HELP: &str =
    "Applies to clip edges in the arrangement. Launcher loops use at most 4.0 ms.";

fn view() -> ProjectSettingsView<'static> {
    ProjectSettingsView {
        fades_on: true,
        on_demand: true,
        legacy: None,
        problem: None,
        can_apply: true,
    }
}

fn state(length: &str) -> ProjectSettingsState {
    let mut state = ProjectSettingsState::default();
    state.length = TextField::new(length);
    state
}

struct Dialog {
    rig: Rig,
    state: ProjectSettingsState,
}

impl Dialog {
    fn sized(size: (u32, u32), length: &str) -> Self {
        Self {
            rig: Rig::sized(size),
            state: state(length),
        }
    }

    fn new(length: &str) -> Self {
        Self::sized(chrome_rig::SIZE, length)
    }

    fn frame(
        &mut self,
        view: &ProjectSettingsView,
        events: &[Event],
    ) -> (Option<ProjectSettingsAction>, Scene) {
        let Self { rig, state } = self;
        rig.frame(events, |ui| ui.project_settings_dialog(ID, view, state))
    }

    fn act(
        &mut self,
        view: &ProjectSettingsView,
        events: &[Event],
    ) -> Option<ProjectSettingsAction> {
        self.frame(view, events).0
    }

    fn opened(view: &ProjectSettingsView, length: &str) -> (Self, Scene) {
        let mut dialog = Self::new(length);
        let scene = dialog.frame(view, &[]).1;
        (dialog, scene)
    }

    fn click(&mut self, view: &ProjectSettingsView, to: Point) -> Option<ProjectSettingsAction> {
        self.act(view, &[Event::PointerMoved(to)]);
        let modifiers = Modifiers::default();
        let tap = [
            Event::PointerPressed { at: to, modifiers },
            Event::PointerReleased { at: to },
        ];
        self.act(view, &tap)
    }

    fn wheel(
        &mut self,
        view: &ProjectSettingsView,
        to: Point,
        dy: f32,
        shift: bool,
    ) -> Option<ProjectSettingsAction> {
        let modifiers = Modifiers {
            shift,
            ..Modifiers::default()
        };
        self.act(
            view,
            &[Event::Wheel {
                at: to,
                dx: 0.0,
                dy,
                modifiers,
            }],
        )
    }
}

struct Glyph {
    area: Rect,
    mask: Arc<Mask>,
    color: Color,
    clipped: bool,
}

fn within(inner: Rect, outer: Rect, slack: f32) -> bool {
    inner.x >= outer.x - slack
        && inner.y >= outer.y - slack
        && inner.right() <= outer.right() + slack
        && inner.bottom() <= outer.bottom() + slack
}

fn glyphs(scene: &Scene) -> Vec<Glyph> {
    let mut clips: Vec<Rect> = Vec::new();
    let mut found = Vec::new();
    for command in scene.commands() {
        match command {
            Command::PushClip(rect) => clips.push(*rect),
            Command::PopClip => {
                clips.pop();
            }
            Command::Mask { x, y, mask, color } => {
                let area = Rect::new(
                    *x as f32,
                    *y as f32,
                    mask.width() as f32,
                    mask.height() as f32,
                );
                found.push(Glyph {
                    area,
                    mask: mask.clone(),
                    color: *color,
                    clipped: !clips.iter().all(|clip| within(area, *clip, 1.0)),
                });
            }
            _ => {}
        }
    }
    found
}

#[derive(Clone, Copy)]
struct Text {
    string: &'static str,
    style: TextStyle,
    color: Color,
    wrap: Option<f32>,
}

fn text(string: &'static str, style: TextStyle, color: Color) -> Text {
    Text {
        string,
        style,
        color,
        wrap: None,
    }
}

fn paragraph(string: &'static str, color: Color, wrap: f32) -> Text {
    Text {
        wrap: Some(wrap),
        ..text(string, TEXT_11, color)
    }
}

struct Run {
    area: Rect,
    clipped: bool,
}

impl Run {
    fn centre(&self) -> Point {
        self.area.center()
    }
}

fn placed(system: &mut TextSystem, wanted: Text, origin: Point) -> Vec<(i32, i32, Arc<Mask>)> {
    let layout = system.layout(wanted.string, wanted.style, wanted.wrap);
    let mut scratch = Scene::new(4096, 4096, Color::rgb(0, 0, 0));
    system.draw(&mut scratch, &layout, origin, wanted.color);
    scratch
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::Mask { x, y, mask, .. } => Some((*x, *y, mask.clone())),
            _ => None,
        })
        .collect()
}

fn run_of(system: &mut TextSystem, scene: &Scene, wanted: Text) -> Option<Run> {
    let base = placed(system, wanted, Point::new(0.0, 0.0));
    let (first_x, first_y, first_mask) = base.first().cloned().expect(wanted.string);
    let drawn = glyphs(scene);
    for (start, glyph) in drawn.iter().enumerate() {
        let right_glyph = glyph.mask == first_mask && glyph.color == wanted.color;
        if !right_glyph || start + base.len() > drawn.len() {
            continue;
        }
        let origin = Point::new(
            (glyph.area.x as i32 - first_x) as f32,
            (glyph.area.y as i32 - first_y) as f32,
        );
        let shape = placed(system, wanted, origin);
        let window = &drawn[start..start + shape.len()];
        let same = window.iter().zip(&shape).all(|(seen, (x, y, mask))| {
            seen.area.x as i32 == *x
                && seen.area.y as i32 == *y
                && seen.mask == *mask
                && seen.color == wanted.color
        });
        if !same {
            continue;
        }
        let area = window.iter().fold(window[0].area, |all, glyph| {
            let (x, y) = (all.x.min(glyph.area.x), all.y.min(glyph.area.y));
            let right = all.right().max(glyph.area.right());
            let bottom = all.bottom().max(glyph.area.bottom());
            Rect::new(x, y, right - x, bottom - y)
        });
        return Some(Run {
            area,
            clipped: window.iter().any(|glyph| glyph.clipped),
        });
    }
    None
}

fn drawn(scene: &Scene, wanted: Text) -> Option<Run> {
    run_of(&mut TextSystem::bundled(), scene, wanted)
}

fn must(scene: &Scene, wanted: Text) -> Run {
    drawn(scene, wanted).unwrap_or_else(|| panic!("{:?} was not drawn", wanted.string))
}

fn panel_of(scene: &Scene) -> Rect {
    scene
        .commands()
        .iter()
        .find_map(|command| match command {
            Command::Rect {
                rect,
                radius: RADIUS_PANEL,
                color,
            } if *color == SURFACE_RAISED => Some(*rect),
            _ => None,
        })
        .expect("the dialog panel")
}

fn separators(scene: &Scene) -> Vec<Rect> {
    scene
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::Rect {
                rect,
                radius: 0.0,
                color,
            } if *color == BORDER_SUBTLE && rect.height == 1.0 => Some(*rect),
            _ => None,
        })
        .collect()
}

const TITLE: Text = Text {
    string: "Project Settings",
    style: TEXT_15.medium(),
    color: TEXT_PRIMARY,
    wrap: None,
};

fn copy(on: bool, on_demand: bool) -> Vec<Text> {
    let toggle = |on: bool| if on { TEXT_PRIMARY } else { TEXT_SECONDARY };
    let ink = if on { TEXT_SECONDARY } else { TEXT_DISABLED };
    let help = if on { TEXT_MUTED } else { TEXT_DISABLED };
    let mut all = vec![
        TITLE,
        text("Fades", TEXT_12.medium(), TEXT_PRIMARY),
        text("Create fades at clip edges", TEXT_12.medium(), toggle(on)),
        text("Default fade length", TEXT_12, ink),
        text("ms", TEXT_12, ink),
        paragraph(SKIP_HELP, help, SKIP_WIDTH),
        paragraph(SCOPE_HELP, TEXT_MUTED, SCOPE_WIDTH),
        text("Cancel", TEXT_12.medium(), TEXT_PRIMARY),
        text("Apply", TEXT_12.medium(), TEXT_ON_PRIMARY),
    ];
    all.push(if on {
        text(
            "Skip fades on silent edges",
            TEXT_12.medium(),
            toggle(on_demand),
        )
    } else {
        text(
            "Skip fades on silent edges",
            TEXT_12.medium(),
            TEXT_DISABLED,
        )
    });
    all
}

fn copy_of(on: bool, on_demand: bool, string: &str) -> Text {
    copy(on, on_demand)
        .into_iter()
        .find(|wanted| wanted.string == string)
        .unwrap_or_else(|| panic!("{string}"))
}

const LENGTH_TEXT: Text = Text {
    string: "2.0",
    style: TEXT_13,
    color: TEXT_PRIMARY,
    wrap: None,
};
const GREY_ZERO: Text = Text {
    string: "0.0",
    style: TEXT_13,
    color: TEXT_DISABLED,
    wrap: None,
};

#[test]
fn the_default_view_draws_the_copy_verbatim_and_the_legacy_note_comes_and_goes() {
    let (mut dialog, scene) = Dialog::opened(&view(), "2.0");
    let panel = panel_of(&scene);
    for wanted in copy(true, true) {
        must(&scene, wanted);
    }
    must(&scene, LENGTH_TEXT);
    let legacy = text(LEGACY, TEXT_11, TEXT_MUTED);
    assert!(drawn(&scene, legacy).is_none());
    assert!(drawn(
        &scene,
        text(
            "Make Default for New Projects",
            TEXT_12.medium(),
            TEXT_PRIMARY
        )
    )
    .is_none());

    let noted = ProjectSettingsView {
        legacy: Some(LEGACY),
        ..view()
    };
    let (_, with) = dialog.frame(&noted, &[]);
    let (note, field) = (must(&with, legacy), must(&with, LENGTH_TEXT));
    assert!(note.area.bottom() <= field.area.y, "{:?}", note.area);
    assert_eq!(panel_of(&with).height, panel.height + 20.0);
    let (_, without) = dialog.frame(&view(), &[]);
    assert!(drawn(&without, legacy).is_none());
    assert_eq!(panel_of(&without).height, panel.height);

    for message in [RANGE, NUMBER] {
        let problem = ProjectSettingsView {
            problem: Some(message),
            ..view()
        };
        let shown = text(message, TEXT_12, ACCENT_RECORD);
        let (_, scene) = dialog.frame(&problem, &[]);
        let (said, field) = (must(&scene, shown), must(&scene, LENGTH_TEXT));
        assert!(
            said.area.y >= field.area.bottom(),
            "{message} under the length"
        );
        let (_, scene) = dialog.frame(&view(), &[]);
        assert!(drawn(&scene, shown).is_none(), "{message} goes away");
    }
}

#[test]
fn the_two_toggles_report_the_opposite_of_what_they_show() {
    for on_demand in [true, false] {
        let shown = ProjectSettingsView {
            on_demand,
            ..view()
        };
        let (mut dialog, scene) = Dialog::opened(&shown, "2.0");
        let fades_at = must(
            &scene,
            copy_of(true, on_demand, "Create fades at clip edges"),
        )
        .centre();
        let skip_at = must(
            &scene,
            copy_of(true, on_demand, "Skip fades on silent edges"),
        )
        .centre();
        assert_eq!(
            dialog.click(&shown, fades_at),
            Some(ProjectSettingsAction::Fades(false))
        );
        assert_eq!(
            dialog.click(&shown, skip_at),
            Some(ProjectSettingsAction::OnDemand(!on_demand))
        );
    }
    let off = ProjectSettingsView {
        fades_on: false,
        ..view()
    };
    let (mut dialog, scene) = Dialog::opened(&off, "2.0");
    let fades_at = must(&scene, copy_of(false, true, "Create fades at clip edges")).centre();
    assert_eq!(
        dialog.click(&off, fades_at),
        Some(ProjectSettingsAction::Fades(true))
    );
}

#[test]
fn with_fades_off_the_length_and_the_skip_switch_are_grey_static_text_that_answer_nothing() {
    let off = ProjectSettingsView {
        fades_on: false,
        ..view()
    };
    let (mut dialog, scene) = Dialog::opened(&off, "2.0");
    for wanted in copy(false, true) {
        must(&scene, wanted);
    }
    let grey = must(&scene, GREY_ZERO);
    assert!(
        drawn(&scene, LENGTH_TEXT).is_none(),
        "the buffer is not shown"
    );
    let skip = must(&scene, copy_of(false, true, "Skip fades on silent edges"));
    let label = must(&scene, copy_of(false, true, "Default fade length"));
    assert!(drawn(
        &scene,
        text("Skip fades on silent edges", TEXT_12.medium(), TEXT_PRIMARY)
    )
    .is_none());
    assert_eq!(dialog.rig.ui.focused(), Some(ID));

    for spot in [grey.centre(), skip.centre(), label.centre()] {
        assert_eq!(dialog.click(&off, spot), None, "{spot:?}");
        assert_eq!(dialog.rig.ui.focused(), Some(ID), "{spot:?}");
    }
    for (shift, dy) in [(false, 1.0), (false, -1.0), (true, 1.0), (true, -1.0)] {
        assert_eq!(dialog.wheel(&off, grey.centre(), dy, shift), None);
    }
    let typed = [
        Event::Text("9".to_owned()),
        press(Key::Digit9),
        press(Key::Backspace),
    ];
    assert_eq!(dialog.act(&off, &typed), None);
    assert_eq!(dialog.state.length.edit.text(), "2.0");
    assert_eq!(dialog.rig.ui.focused(), Some(ID));
}

#[test]
fn turning_fades_off_while_the_length_has_the_focus_hands_the_focus_to_the_dialog() {
    let (mut dialog, _) = Dialog::opened(&view(), "2.0");
    assert_eq!(dialog.act(&view(), &[Event::Text("7".to_owned())]), None);
    assert_eq!(dialog.state.length.edit.text(), "7");
    assert!(dialog.rig.ui.focused().is_some_and(|focus| focus != ID));

    let off = ProjectSettingsView {
        fades_on: false,
        ..view()
    };
    assert_eq!(dialog.act(&off, &[]), None);
    assert_eq!(dialog.rig.ui.focused(), Some(ID));
    assert_eq!(dialog.act(&off, &[Event::Text("8".to_owned())]), None);
    assert_eq!(dialog.state.length.edit.text(), "7");
    assert_eq!(dialog.act(&view(), &[Event::Text("5".to_owned())]), None);
    assert_eq!(dialog.state.length.edit.text(), "7");
}

#[test]
fn the_wheel_over_the_length_reports_signed_notches_and_whether_shift_was_held() {
    let (mut dialog, scene) = Dialog::opened(&view(), "2.0");
    let field = must(&scene, LENGTH_TEXT).centre();
    let table = [
        (1.0, false, 1),
        (-1.0, false, -1),
        (1.0, true, 1),
        (-1.0, true, -1),
        (3.0, false, 3),
        (-2.0, true, -2),
    ];
    for (dy, shift, steps) in table {
        assert_eq!(
            dialog.wheel(&view(), field, dy, shift),
            Some(ProjectSettingsAction::Step { steps, fine: shift }),
            "{dy} {shift}"
        );
    }
    assert_eq!(dialog.state.length.edit.text(), "2.0");
}

#[test]
fn shift_is_read_from_the_wheel_over_the_length_and_not_from_one_elsewhere_in_the_frame() {
    let (mut dialog, scene) = Dialog::opened(&view(), "2.0");
    let field = must(&scene, LENGTH_TEXT).centre();
    let title = must(&scene, TITLE).centre();
    let held = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    let wheel = |at: Point, modifiers: Modifiers| Event::Wheel {
        at,
        dx: 0.0,
        dy: 1.0,
        modifiers,
    };
    let frame = [
        wheel(field, held),
        wheel(title, Modifiers::default()),
        Event::PointerMoved(field),
    ];
    assert_eq!(
        dialog.act(&view(), &frame),
        Some(ProjectSettingsAction::Step {
            steps: 1,
            fine: true
        })
    );
}

#[test]
fn small_wheel_motion_adds_up_to_whole_notches_and_a_turn_around_starts_over() {
    let (mut dialog, scene) = Dialog::opened(&view(), "2.0");
    let field = must(&scene, LENGTH_TEXT).centre();
    let quiet = dialog.wheel(&view(), field, 0.4, false);
    assert_eq!(quiet, None);
    assert_eq!(dialog.wheel(&view(), field, 0.4, false), None);
    assert_eq!(
        dialog.wheel(&view(), field, 0.4, false),
        Some(ProjectSettingsAction::Step {
            steps: 1,
            fine: false
        })
    );
    assert_eq!(dialog.wheel(&view(), field, 0.7, false), None);
    assert_eq!(dialog.wheel(&view(), field, -0.4, false), None);
    assert_eq!(dialog.wheel(&view(), field, f32::NAN, false), None);
    assert_eq!(
        dialog.wheel(&view(), field, -0.7, false),
        Some(ProjectSettingsAction::Step {
            steps: -1,
            fine: false
        })
    );
}

#[test]
fn a_wheel_off_the_length_or_while_it_is_off_is_not_taken() {
    let (mut dialog, scene) = Dialog::opened(&view(), "2.0");
    let label = must(&scene, copy_of(true, true, "Default fade length")).centre();
    let title = must(&scene, TITLE).centre();
    let help = must(&scene, paragraph(SCOPE_HELP, TEXT_MUTED, SCOPE_WIDTH)).centre();
    for spot in [label, title, help, at(4.0, 4.0)] {
        assert_eq!(dialog.wheel(&view(), spot, 2.0, false), None, "{spot:?}");
        assert_eq!(dialog.wheel(&view(), spot, -2.0, true), None, "{spot:?}");
    }
    let field = must(&scene, LENGTH_TEXT).centre();
    let half = dialog.wheel(&view(), field, 0.5, false);
    assert_eq!(half, None);
    assert_eq!(dialog.wheel(&view(), label, 0.3, false), None);
    assert_eq!(
        dialog.wheel(&view(), field, 0.5, false),
        None,
        "the left-over was dropped"
    );
}

#[test]
fn opening_only_opens_the_box_and_the_next_enter_applies() {
    let mut dialog = Dialog::new("2.0");
    assert_eq!(dialog.act(&view(), &[press(Key::Enter)]), None);
    assert_eq!(dialog.state.length.edit.selection(), Some(0..3));
    assert_eq!(dialog.act(&view(), &[Event::Text("5".to_owned())]), None);
    assert_eq!(dialog.state.length.edit.text(), "5");
    assert_eq!(
        dialog.act(&view(), &[press(Key::Enter)]),
        Some(ProjectSettingsAction::Apply)
    );

    let off = ProjectSettingsView {
        fades_on: false,
        ..view()
    };
    let mut dialog = Dialog::new("2.0");
    assert_eq!(dialog.act(&off, &[press(Key::Enter)]), None);
    assert_eq!(dialog.rig.ui.focused(), Some(ID));
    assert_eq!(
        dialog.act(&off, &[press(Key::Enter)]),
        Some(ProjectSettingsAction::Apply)
    );
    assert_eq!(dialog.state.length.edit.text(), "2.0");
}

#[test]
fn the_enter_that_confirms_an_ime_composition_applies_nothing() {
    let (mut dialog, _) = Dialog::opened(&view(), "2.0");
    let composing = Event::Ime(ImeEvent::Preedit {
        text: "ab".to_owned(),
        cursor: None,
    });
    assert_eq!(dialog.act(&view(), &[composing, press(Key::Enter)]), None);
    let commit = Event::Ime(ImeEvent::Commit("5".to_owned()));
    assert_eq!(dialog.act(&view(), &[commit]), None);
    assert_eq!(dialog.state.length.edit.text(), "5");
    assert_eq!(
        dialog.act(&view(), &[press(Key::Enter)]),
        Some(ProjectSettingsAction::Apply)
    );
}

#[test]
fn a_held_enter_applies_nothing_in_the_field_or_beside_it() {
    let held = Event::Key {
        key: Key::Enter,
        pressed: true,
        repeat: true,
        modifiers: Modifiers::default(),
    };
    for fades_on in [true, false] {
        let shown = ProjectSettingsView { fades_on, ..view() };
        let (mut dialog, _) = Dialog::opened(&shown, "2.0");
        assert_eq!(dialog.act(&shown, &[held.clone()]), None, "{fades_on}");
        assert_eq!(
            dialog.act(&shown, &[press(Key::Enter)]),
            Some(ProjectSettingsAction::Apply),
            "{fades_on}"
        );
    }
}

struct App {
    dialog: Dialog,
    fades_on: bool,
}

impl App {
    fn frame(&mut self, events: &[Event]) -> (Option<ProjectSettingsAction>, bool) {
        let valid = |text: &str| {
            text.parse::<f32>()
                .is_ok_and(|ms| (0.0..=50.0).contains(&ms))
        };
        let before = valid(self.dialog.state.length.edit.text());
        let shown = ProjectSettingsView {
            fades_on: self.fades_on,
            problem: (!before).then_some(RANGE),
            can_apply: before,
            ..view()
        };
        (self.dialog.act(&shown, events), before)
    }

    fn buffer(&self) -> &str {
        self.dialog.state.length.edit.text()
    }
}

#[test]
fn enter_in_the_frame_of_an_edit_applies_with_the_new_buffer_whatever_the_last_can_apply_was() {
    let mut app = App {
        dialog: Dialog::new("2.0"),
        fades_on: true,
    };
    assert_eq!(app.frame(&[]).0, None);

    let edited = [Event::Text("x".to_owned()), press(Key::Enter)];
    let (action, stale) = app.frame(&edited);
    assert!(stale, "the frame was drawn with a valid length");
    assert_eq!(action, Some(ProjectSettingsAction::Apply));
    assert_eq!(app.buffer(), "x");

    let (action, stale) = app.frame(&[press(Key::Backspace)]);
    assert!(!stale, "the app saw the invalid x");
    assert_eq!(action, None);
    assert_eq!(app.buffer(), "");
    let fixed = [Event::Text("3".to_owned()), press(Key::Enter)];
    let (action, stale) = app.frame(&fixed);
    assert!(!stale, "the button was off when Enter came");
    assert_eq!(action, Some(ProjectSettingsAction::Apply));
    assert_eq!(app.buffer(), "3");
    let (_, stale) = app.frame(&[]);
    assert!(stale);
}

#[test]
fn the_apply_button_answers_only_when_the_view_allows_it_and_every_way_out_cancels() {
    let (mut dialog, scene) = Dialog::opened(&view(), "2.0");
    let apply = must(&scene, text("Apply", TEXT_12.medium(), TEXT_ON_PRIMARY)).centre();
    let cancel = must(&scene, text("Cancel", TEXT_12.medium(), TEXT_PRIMARY)).centre();
    assert_eq!(
        dialog.click(&view(), apply),
        Some(ProjectSettingsAction::Apply)
    );
    assert_eq!(
        dialog.click(&view(), cancel),
        Some(ProjectSettingsAction::Cancel)
    );
    let blocked = ProjectSettingsView {
        can_apply: false,
        ..view()
    };
    let (_, scene) = dialog.frame(&blocked, &[]);
    let dim = must(&scene, text("Apply", TEXT_12.medium(), TEXT_DISABLED)).centre();
    assert_eq!(dialog.click(&blocked, dim), None);
    assert_eq!(
        dialog.click(&blocked, cancel),
        Some(ProjectSettingsAction::Cancel)
    );

    let panel = panel_of(&scene);
    let close = at(panel.right() - 12.0 - 12.0, panel.y + 20.0);
    let (mut dialog, _) = Dialog::opened(&view(), "2.0");
    assert_eq!(
        dialog.click(&view(), close),
        Some(ProjectSettingsAction::Cancel)
    );
    let (mut dialog, _) = Dialog::opened(&view(), "2.0");
    assert_eq!(
        dialog.act(&view(), &[press(Key::Escape)]),
        Some(ProjectSettingsAction::Cancel)
    );
    let off = ProjectSettingsView {
        fades_on: false,
        ..view()
    };
    let (mut dialog, _) = Dialog::opened(&off, "2.0");
    assert_eq!(
        dialog.act(&off, &[press(Key::Escape)]),
        Some(ProjectSettingsAction::Cancel)
    );
    let (mut dialog, _) = Dialog::opened(&view(), "2.0");
    assert_eq!(
        dialog.click(&view(), at(8.0, 8.0)),
        Some(ProjectSettingsAction::Cancel)
    );
    let (mut dialog, scene) = Dialog::opened(&view(), "2.0");
    let inside = must(&scene, TITLE).centre();
    assert_eq!(dialog.click(&view(), inside), None);
}

const UNDER_BUTTON: WidgetId = WidgetId::new("under-button");
const UNDER_FIELD: WidgetId = WidgetId::new("under-field");
const UNDER_BUTTON_AREA: Rect = Rect::new(20.0, 20.0, 120.0, 40.0);
const UNDER_FIELD_AREA: Rect = Rect::new(20.0, 80.0, 120.0, 28.0);

#[derive(Default)]
struct Under {
    button: Interaction,
    free: bool,
    focus_below: bool,
    wants: bool,
}

fn over_the_workbench(
    rig: &mut Rig,
    shown: Option<&ProjectSettingsView>,
    state: &mut ProjectSettingsState,
    below: &mut TextField,
    events: &[Event],
) -> Under {
    rig.frame(events, |ui: &mut Ui| {
        let button = ui.interact(UNDER_BUTTON, UNDER_BUTTON_AREA);
        ui.text_field(UNDER_FIELD, UNDER_FIELD_AREA, below);
        if let Some(shown) = shown {
            ui.project_settings_dialog(ID, shown, state);
        }
        Under {
            button,
            free: (0..ui.events().len()).any(|index| ui.keyboard_free_at(index)),
            focus_below: ui.has_focus(UNDER_FIELD),
            wants: ui.wants_keyboard(),
        }
    })
    .0
}

#[test]
fn an_open_dialog_owns_the_pointer_the_wheel_and_every_key_over_the_workbench() {
    for fades_on in [true, false] {
        let shown = ProjectSettingsView { fades_on, ..view() };
        let mut rig = Rig::new();
        let mut state = state("2.0");
        let mut below = TextField::new("abc");
        over_the_workbench(&mut rig, None, &mut state, &mut below, &[]);
        rig.ui.focus(UNDER_FIELD);
        assert!(over_the_workbench(&mut rig, None, &mut state, &mut below, &[]).focus_below);

        let mut play = |events: &[Event]| {
            over_the_workbench(&mut rig, Some(&shown), &mut state, &mut below, events)
        };
        let seen = play(&[]);
        assert!(!seen.focus_below && seen.wants, "{fades_on}");
        let keys = [
            press(Key::Digit3),
            Event::Text("3".to_owned()),
            press(Key::Digit5),
            Event::Text("5".to_owned()),
            press(Key::Backspace),
        ];
        let seen = play(&keys);
        assert!(!seen.free, "no key is free for the workbench ({fades_on})");
        assert!(!seen.focus_below);

        let modifiers = Modifiers::default();
        for spot in [at(50.0, 40.0), at(50.0, 94.0)] {
            let quiet = |hit: &Interaction| {
                !(hit.hovered || hit.pressed || hit.clicked || hit.wheel != 0.0)
            };
            let wheel = Event::Wheel {
                at: spot,
                dx: 0.0,
                dy: 2.0,
                modifiers,
            };
            let seen = play(&[Event::PointerMoved(spot), wheel]);
            assert!(quiet(&seen.button), "{spot:?}");
            let tap = [
                Event::PointerPressed {
                    at: spot,
                    modifiers,
                },
                Event::PointerReleased { at: spot },
            ];
            let seen = play(&tap);
            assert!(quiet(&seen.button), "{spot:?}");
            assert!(!seen.focus_below, "{spot:?}");
        }
        assert_eq!(below.edit.text(), "abc", "{fades_on}");
        let typed = if fades_on { "3" } else { "2.0" };
        assert_eq!(state.length.edit.text(), typed, "{fades_on}");
    }
}

#[test]
fn every_text_stays_readable_and_every_control_clickable_in_the_smallest_window() {
    let noted = ProjectSettingsView {
        legacy: Some(LEGACY),
        problem: Some(RANGE),
        ..view()
    };
    for size in [(640, 400), (700, 420), (1280, 720)] {
        let mut dialog = Dialog::sized(size, "2.0");
        let window = Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32);
        let scene = dialog.frame(&noted, &[]).1;
        let panel = panel_of(&scene);
        assert!(within(panel, window, 0.5), "{size:?}: {panel:?}");
        let footer = separators(&scene).last().copied().expect("the footer rule");
        let mut all = copy(true, true);
        all.extend([
            text(LEGACY, TEXT_11, TEXT_MUTED),
            text(RANGE, TEXT_12, ACCENT_RECORD),
            LENGTH_TEXT,
        ]);
        let mut seen: Vec<(&str, Run)> = Vec::new();
        for wanted in &all {
            let run = must(&scene, *wanted);
            assert!(!run.clipped, "{size:?}: {} is cut", wanted.string);
            assert!(within(run.area, panel, 1.0), "{size:?}: {}", wanted.string);
            let buttons = ["Cancel", "Apply"].contains(&wanted.string);
            let fits = if buttons {
                run.area.y >= footer.y
            } else {
                run.area.bottom() <= footer.y
            };
            assert!(fits, "{size:?}: {} against the footer", wanted.string);
            seen.push((wanted.string, run));
        }
        for (index, (name, run)) in seen.iter().enumerate() {
            for (other, rival) in &seen[index + 1..] {
                let apart = run.area.right() <= rival.area.x
                    || rival.area.right() <= run.area.x
                    || run.area.bottom() <= rival.area.y
                    || rival.area.bottom() <= run.area.y;
                assert!(apart, "{size:?}: {name} runs into {other}");
            }
        }
        let by = |name: &str| &seen.iter().find(|(shown, _)| *shown == name).unwrap().1;
        let clicks = [
            (
                "Create fades at clip edges",
                Some(ProjectSettingsAction::Fades(false)),
            ),
            (
                "Skip fades on silent edges",
                Some(ProjectSettingsAction::OnDemand(false)),
            ),
            ("Apply", Some(ProjectSettingsAction::Apply)),
            ("Cancel", Some(ProjectSettingsAction::Cancel)),
            (SKIP_HELP, None),
            (SCOPE_HELP, None),
            (LEGACY, None),
            (RANGE, None),
            ("Default fade length", None),
            ("Project Settings", None),
        ];
        for (name, expected) in clicks {
            let mut dialog = Dialog::sized(size, "2.0");
            dialog.act(&noted, &[]);
            let got = dialog.click(&noted, by(name).centre());
            assert_eq!(got, expected, "{size:?}: click on {name}");
        }
        let mut dialog = Dialog::sized(size, "2.0");
        dialog.act(&noted, &[]);
        let spot = by("2.0").centre();
        assert_eq!(dialog.click(&noted, spot), None);
        assert_eq!(
            dialog.wheel(&noted, spot, 1.0, false),
            Some(ProjectSettingsAction::Step {
                steps: 1,
                fine: false
            }),
            "{size:?}: the wheel on the length"
        );
        let close = at(panel.right() - 24.0, panel.y + 20.0);
        let mut dialog = Dialog::sized(size, "2.0");
        dialog.act(&noted, &[]);
        assert_eq!(
            dialog.click(&noted, close),
            Some(ProjectSettingsAction::Cancel),
            "{size:?}: close"
        );
    }
}

#[test]
fn the_copy_is_not_cut_short_at_the_nominal_size() {
    let noted = ProjectSettingsView {
        legacy: Some(LEGACY),
        problem: Some(NUMBER),
        ..view()
    };
    let (_, scene) = Dialog::opened(&noted, "2.0");
    let mut system = TextSystem::bundled();
    let toggle = 216.0 - 2.0 * 12.0;
    for label in ["Create fades at clip edges", "Skip fades on silent edges"] {
        let width = system.layout(label, TEXT_12.medium(), None).width();
        assert!(width <= toggle, "{label}: {width}");
    }
    let width = system.layout(SKIP_HELP, TEXT_11, None).width();
    assert!(width <= 480.0 - 32.0 - 24.0 - 16.0, "{width}");
    let lines = system
        .layout(SCOPE_HELP, TEXT_11, Some(480.0 - 32.0 - 24.0))
        .height();
    assert!(lines <= 2.0 * TEXT_11.line_height, "{lines}");
    for wanted in copy(true, true) {
        assert!(!must(&scene, wanted).clipped, "{}", wanted.string);
    }
}
