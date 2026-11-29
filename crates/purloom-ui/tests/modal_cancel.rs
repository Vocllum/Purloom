mod chrome_rig;
mod modal_cancel_rig;
mod widget_rig;

use std::fs;
use std::path::Path;

use chrome_rig::{at, Rig};
use modal_cancel_rig::{beyond, down, frame, moved, up, DIALOG};
use purloom_gfx::{Color, Point, Rect};
use purloom_ui::views::{
    ChooserState, ChooserView, ConfirmButton, ConfirmView, ExportState, ExportView,
    ProjectSettingsState, ProjectSettingsView, RangeChoice,
};
use purloom_ui::{
    Axis, Button, ButtonKind, Event, FaderSpec, Interaction, Modifiers, Response, Scroll, Slider,
    Ui, WidgetId,
};
use widget_rig::scroll_at;

const OUTER: WidgetId = WidgetId::new("test.modal-cancel.outer");
const INNER: WidgetId = WidgetId::new("test.modal-cancel.inner");
const BUTTON: WidgetId = WidgetId::new("test.modal-cancel.button");
const BASE: WidgetId = WidgetId::new("test.modal-cancel.base");
const LEVEL: WidgetId = WidgetId::new("test.modal-cancel.level");
const BAR: WidgetId = WidgetId::new("test.modal-cancel.bar");
const PAD: Rect = Rect::new(20.0, 20.0, 100.0, 60.0);
const GRIP: Point = Point::new(50.0, 50.0);
const FADER_TRACK: Rect = Rect::new(0.0, 0.0, 40.0, 140.0);
const SLIDER_TRACK: Rect = Rect::new(0.0, 0.0, 148.0, 28.0);

fn pad(ui: &mut Ui) -> Interaction {
    ui.interact(BASE, PAD)
}

fn held_pad() -> Rig {
    let mut rig = Rig::new();
    frame(&mut rig, &[], false, pad);
    frame(&mut rig, &[down(GRIP)], false, pad);
    let seen = frame(&mut rig, &[moved(at(90.0, 60.0))], false, pad).0;
    assert!(seen.active && rig.ui.is_dragging());
    rig
}

fn shut(rig: &mut Rig) {
    frame(rig, &[], false, pad);
    frame(rig, &[], false, pad);
}

#[test]
fn a_dialog_that_opens_cancels_the_held_control_and_the_release_after_it_does_nothing() {
    let mut rig = held_pad();
    let opening = frame(&mut rig, &[], true, pad).0;
    assert!(opening.active && !opening.cancelled);
    assert!(rig.ui.needs_frame() && rig.ui.is_dragging());
    let far = at(95.0, 65.0);
    let seen = frame(&mut rig, &[moved(far), up(far)], true, pad).0;
    assert!(seen.cancelled && !seen.released && !seen.clicked && !seen.active);
    assert!(!rig.ui.is_dragging() && !rig.ui.needs_frame());
    let later = frame(&mut rig, &[moved(GRIP), up(GRIP)], true, pad).0;
    assert!(!later.cancelled && !later.released && !later.clicked && !later.active);
}

fn assert_the_capture_of_a_button_is_cancelled(button: Button) {
    let held = move |ui: &mut Ui| ui.interact_button(BASE, PAD, button);
    let mut rig = Rig::new();
    frame(&mut rig, &[], false, held);
    let press = Event::ButtonPressed {
        button,
        at: GRIP,
        modifiers: Modifiers::default(),
    };
    frame(&mut rig, &[press], false, held);
    assert!(rig.ui.is_dragging());
    frame(&mut rig, &[], true, held);
    let release = Event::ButtonReleased { button, at: GRIP };
    let seen = frame(&mut rig, &[release], true, held).0;
    assert!(seen.cancelled && !seen.released && !seen.clicked);
    assert!(!rig.ui.is_dragging());
}

#[test]
fn a_dialog_cancels_a_held_primary_button() {
    assert_the_capture_of_a_button_is_cancelled(Button::Primary);
}

#[test]
fn a_dialog_cancels_a_held_secondary_button() {
    assert_the_capture_of_a_button_is_cancelled(Button::Secondary);
}

#[test]
fn a_dialog_cancels_a_held_middle_button() {
    assert_the_capture_of_a_button_is_cancelled(Button::Middle);
}

#[test]
fn the_first_click_after_the_dialog_closes_is_an_ordinary_click() {
    let mut rig = held_pad();
    frame(&mut rig, &[], true, pad);
    frame(&mut rig, &[moved(GRIP), up(GRIP)], true, pad);
    shut(&mut rig);
    let pressed = frame(&mut rig, &[down(GRIP)], false, pad).0;
    assert!(pressed.pressed && pressed.active && !pressed.cancelled);
    let clicked = frame(&mut rig, &[up(GRIP)], false, pad).0;
    assert!(clicked.released && clicked.clicked && !clicked.cancelled);
}

#[test]
fn a_dialog_that_opens_again_cancels_a_later_drag() {
    let mut rig = held_pad();
    frame(&mut rig, &[], true, pad);
    frame(&mut rig, &[up(GRIP)], true, pad);
    shut(&mut rig);
    frame(&mut rig, &[down(GRIP)], false, pad);
    frame(&mut rig, &[moved(at(90.0, 60.0))], false, pad);
    assert!(rig.ui.is_dragging());
    frame(&mut rig, &[], true, pad);
    let seen = frame(&mut rig, &[up(at(90.0, 60.0))], true, pad).0;
    assert!(seen.cancelled && !seen.released && !seen.clicked);
}

#[test]
fn a_press_in_the_frame_the_dialog_opens_is_cancelled_by_the_next_frame() {
    let mut rig = Rig::new();
    frame(&mut rig, &[], false, pad);
    let opening = frame(&mut rig, &[down(GRIP)], true, pad).0;
    assert!(opening.pressed && opening.active);
    assert!(rig.ui.needs_frame());
    let seen = frame(&mut rig, &[up(GRIP)], true, pad).0;
    assert!(seen.cancelled && !seen.released && !seen.clicked);
    assert!(!rig.ui.is_dragging() && !rig.ui.needs_frame());
}

#[test]
fn a_release_in_the_frame_the_dialog_opens_still_ends_the_control_drawn_before_it() {
    let mut rig = held_pad();
    let seen = frame(&mut rig, &[up(at(90.0, 60.0))], true, pad).0;
    assert!(seen.released && seen.clicked && !seen.cancelled);
    assert!(!rig.ui.is_dragging() && !rig.ui.needs_frame());
}

#[test]
fn a_dialog_that_opens_over_an_idle_ui_asks_for_no_frame() {
    let mut rig = Rig::new();
    frame(&mut rig, &[], false, pad);
    assert!(!rig.ui.needs_frame());
    for _ in 0..3 {
        frame(&mut rig, &[], true, pad);
        assert!(!rig.ui.needs_frame() && !rig.ui.is_dragging());
    }
}

fn question_buttons() -> [ConfirmButton<'static>; 3] {
    [
        ConfirmButton {
            label: "Save",
            kind: ButtonKind::Primary,
        },
        ConfirmButton {
            label: "Don't save",
            kind: ButtonKind::Plain,
        },
        ConfirmButton {
            label: "Cancel",
            kind: ButtonKind::Plain,
        },
    ]
}

#[test]
fn a_press_on_a_button_of_an_open_dialog_lives_through_its_frames_and_clicks() {
    let buttons = question_buttons();
    let view = ConfirmView {
        title: "Save changes?",
        body: "Save first?",
        buttons: &buttons,
        default: 0,
        cancel: 2,
    };
    let mut rig = Rig::new();
    let ask = |rig: &mut Rig, events: &[Event]| rig.frame(events, |ui| ui.confirm(DIALOG, &view)).0;
    assert_eq!(ask(&mut rig, &[]), None);
    assert_eq!(ask(&mut rig, &[]), None);
    let save = at(558.0, 397.0);
    ask(&mut rig, &[moved(save)]);
    assert_eq!(ask(&mut rig, &[down(save)]), None);
    assert!(rig.ui.is_dragging());
    assert_eq!(ask(&mut rig, &[]), None);
    assert!(rig.ui.is_dragging());
    assert_eq!(ask(&mut rig, &[up(save)]), Some(0));
}

fn outer_with_button(ui: &mut Ui, inner: bool) -> (Rect, Interaction) {
    let content = ui.begin_modal(OUTER, "Outer", (300.0, 200.0));
    let button = Rect::new(content.x, content.y, 80.0, 24.0);
    let seen = ui.interact(BUTTON, button);
    if inner {
        ui.begin_modal(INNER, "Inner", (120.0, 80.0));
        ui.end_modal();
    }
    ui.end_modal();
    (button, seen)
}

#[test]
fn an_inner_dialog_cancels_the_capture_of_a_control_of_the_outer_one() {
    let mut rig = Rig::new();
    rig.frame(&[], |ui| outer_with_button(ui, false));
    let (button, _) = rig.frame(&[], |ui| outer_with_button(ui, false)).0;
    let center = button.center();
    rig.frame(&[down(center)], |ui| outer_with_button(ui, false));
    assert!(rig.ui.is_dragging());
    let (_, opening) = rig.frame(&[], |ui| outer_with_button(ui, true)).0;
    assert!(opening.active && !opening.cancelled);
    assert!(rig.ui.needs_frame());
    let (_, seen) = rig.frame(&[up(center)], |ui| outer_with_button(ui, true)).0;
    assert!(seen.cancelled && !seen.released && !seen.clicked);
    assert!(!rig.ui.is_dragging() && !rig.ui.needs_frame());
}

fn fader(ui: &mut Ui) -> Response {
    let fader = FaderSpec::new(-24.0, Color::rgb(0x8E, 0x9B, 0x88));
    let response = ui.fader(LEVEL, FADER_TRACK, &fader);
    Response {
        changed: response.changed_db,
        ..response.base
    }
}

fn slider(ui: &mut Ui) -> Response {
    let slider = Slider {
        value: 0.2,
        default: 1.0,
        bipolar: false,
        color: Color::rgb(0x8E, 0x9B, 0x88),
    };
    ui.slider(LEVEL, SLIDER_TRACK, &slider)
}

fn assert_a_held_level_is_cancelled_without_a_value(
    draw: fn(&mut Ui) -> Response,
    grab: Point,
    drag: Point,
) {
    let mut rig = Rig::new();
    frame(&mut rig, &[], false, draw);
    frame(&mut rig, &[down(grab)], false, draw);
    let moving = frame(&mut rig, &[moved(drag)], false, draw).0;
    assert!(moving.active && moving.changed.is_some());
    frame(&mut rig, &[], true, draw);
    let far = beyond(drag);
    let seen = frame(&mut rig, &[moved(far), up(far)], true, draw).0;
    assert!(seen.drag_cancelled && !seen.drag_ended && !seen.clicked && !seen.active);
    assert_eq!(seen.changed, None);
    assert!(!rig.ui.is_dragging());
}

#[test]
fn a_dialog_cancels_a_held_fader_without_a_new_value() {
    assert_a_held_level_is_cancelled_without_a_value(fader, at(20.0, 100.0), at(20.0, 70.0));
}

#[test]
fn a_dialog_cancels_a_held_slider_without_a_new_value() {
    assert_a_held_level_is_cancelled_without_a_value(slider, at(74.0, 14.0), at(104.0, 14.0));
}

#[test]
fn a_dialog_puts_a_scrollbar_back_where_its_drag_began() {
    let mut scroll = scroll_at(100.0);
    let track = Rect::new(0.0, 0.0, 12.0, 200.0);
    let mut bar = |rig: &mut Rig, events: &[Event], open: bool| {
        frame(rig, events, open, |ui| {
            ui.scrollbar(BAR, track, Axis::Vertical, 1000.0, 200.0, &mut scroll)
        })
        .0
    };
    let mut rig = Rig::new();
    bar(&mut rig, &[], false);
    let grab = at(6.0, 40.0);
    bar(&mut rig, &[down(grab)], false);
    let dragged = bar(&mut rig, &[moved(at(6.0, 80.0))], false);
    assert!(dragged.active && dragged.changed.is_some_and(|offset| offset > 100.0));
    bar(&mut rig, &[], true);
    let seen = bar(&mut rig, &[moved(at(6.0, 120.0)), up(at(6.0, 120.0))], true);
    assert!(seen.drag_cancelled && !seen.drag_ended && !seen.active);
    assert_eq!(seen.changed, Some(100.0));
    assert!(!rig.ui.is_dragging());
}

#[derive(Clone, Copy, Debug)]
enum Site {
    Chooser,
    Confirm,
    Export,
    ProjectSettings,
    DeviceReport,
}

const SITES: [(Site, &str); 5] = [
    (Site::Chooser, "views/dialogs/chooser.rs"),
    (Site::Confirm, "views/dialogs/confirm.rs"),
    (Site::Export, "views/dialogs/export.rs"),
    (Site::ProjectSettings, "views/dialogs/project_settings.rs"),
    (Site::DeviceReport, "views/devices.rs"),
];

#[derive(Default)]
struct Forms {
    chooser: ChooserState,
    export: ExportState,
    settings: ProjectSettingsState,
    report: Scroll,
}

fn export_view() -> ExportView<'static> {
    ExportView {
        subtitle: "Song",
        ranges: &[RangeChoice {
            label: "Whole arrangement",
            enabled: true,
        }],
        range: 0,
        rates: &["Current", "48 kHz"],
        rate: 0,
        depths: &["16-bit", "24-bit"],
        depth: 1,
        dither: false,
        dither_enabled: true,
        problem: None,
        summary: "Whole arrangement",
        footer: "WAV",
        can_export: true,
    }
}

fn open_site(ui: &mut Ui, site: Site, forms: &mut Forms) {
    match site {
        Site::Chooser => {
            let view = ChooserView {
                title: "Open project",
                hint: "Pick one",
                entries: &[],
                selected: &[],
                can_go_up: false,
                confirm: "Open",
                confirm_enabled: false,
                problem: None,
                name_label: None,
            };
            ui.file_chooser(DIALOG, &view, &mut forms.chooser);
        }
        Site::Confirm => {
            let buttons = question_buttons();
            let view = ConfirmView {
                title: "Save changes?",
                body: "Save first?",
                buttons: &buttons,
                default: 0,
                cancel: 2,
            };
            ui.confirm(DIALOG, &view);
        }
        Site::Export => {
            ui.export_dialog(DIALOG, &export_view(), &mut forms.export);
        }
        Site::ProjectSettings => {
            let view = ProjectSettingsView {
                fades_on: true,
                on_demand: true,
                legacy: None,
                problem: None,
                can_apply: true,
            };
            ui.project_settings_dialog(DIALOG, &view, &mut forms.settings);
        }
        Site::DeviceReport => {
            ui.device_replacement_report(
                DIALOG,
                "Replaced",
                "Nothing was lost.",
                &mut forms.report,
            );
        }
    }
}

fn assert_a_dialog_cancels_a_held_control_when_it_opens(site: Site) {
    let mut rig = Rig::new();
    let mut forms = Forms::default();
    let mut draw = |rig: &mut Rig, events: &[Event], open: bool| {
        rig.frame(events, |ui| {
            let seen = pad(ui);
            if open {
                open_site(ui, site, &mut forms);
            }
            seen
        })
        .0
    };
    draw(&mut rig, &[], false);
    draw(&mut rig, &[down(GRIP)], false);
    let held = draw(&mut rig, &[moved(at(90.0, 60.0))], false);
    assert!(held.active && rig.ui.is_dragging());
    draw(&mut rig, &[], true);
    assert!(rig.ui.needs_frame());
    let far = at(95.0, 65.0);
    let seen = draw(&mut rig, &[moved(far), up(far)], true);
    assert!(seen.cancelled && !seen.released && !seen.clicked && !seen.active);
    assert!(!rig.ui.is_dragging() && !rig.ui.needs_frame());
}

#[test]
fn the_file_chooser_cancels_a_held_control_when_it_opens() {
    assert_a_dialog_cancels_a_held_control_when_it_opens(Site::Chooser);
}

#[test]
fn the_confirm_dialog_cancels_a_held_control_when_it_opens() {
    assert_a_dialog_cancels_a_held_control_when_it_opens(Site::Confirm);
}

#[test]
fn the_export_dialog_cancels_a_held_control_when_it_opens() {
    assert_a_dialog_cancels_a_held_control_when_it_opens(Site::Export);
}

#[test]
fn the_project_settings_dialog_cancels_a_held_control_when_it_opens() {
    assert_a_dialog_cancels_a_held_control_when_it_opens(Site::ProjectSettings);
}

#[test]
fn the_device_replacement_report_cancels_a_held_control_when_it_opens() {
    assert_a_dialog_cancels_a_held_control_when_it_opens(Site::DeviceReport);
}

fn sources_calling_begin_modal(dir: &Path, root: &Path, found: &mut Vec<String>) {
    for entry in fs::read_dir(dir).expect("the source directory is readable") {
        let path = entry.expect("the entry is readable").path();
        if path.is_dir() {
            sources_calling_begin_modal(&path, root, found);
        } else if path.extension().is_some_and(|extension| extension == "rs")
            && fs::read_to_string(&path)
                .expect("the source is readable")
                .contains(".begin_modal(")
        {
            let relative = path
                .strip_prefix(root)
                .expect("inside the source directory");
            found.push(relative.to_string_lossy().replace('\\', "/"));
        }
    }
}

#[test]
fn every_source_that_calls_begin_modal_is_in_the_list_of_dialogs_above() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = Vec::new();
    sources_calling_begin_modal(&root, &root, &mut found);
    found.sort();
    let mut listed: Vec<String> = SITES.iter().map(|(_, file)| (*file).to_owned()).collect();
    listed.sort();
    assert_eq!(found, listed);
}
