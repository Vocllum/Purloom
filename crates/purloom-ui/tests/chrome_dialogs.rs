mod chrome_rig;

use chrome_rig::{at, press, Rig};
use purloom_gfx::{Command, Rect};
use purloom_ui::theme::{RADIUS_CONTROL, RADIUS_PANEL, SURFACE_RAISED};
use purloom_ui::views::{
    ChooserAction, ChooserEntry, ChooserState, ChooserView, ConfirmButton, ConfirmView, EntryKind,
    ExportAction, ExportState, ExportView, RangeChoice,
};
use purloom_ui::{ButtonKind, Event, Key, Modifiers, Ui, WidgetId};

const ID: WidgetId = WidgetId::new("dialog");

fn buttons() -> [ConfirmButton<'static>; 3] {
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

fn question<'a>(buttons: &'a [ConfirmButton<'static>]) -> ConfirmView<'a> {
    ConfirmView {
        title: "Save changes?",
        body: "Save first?",
        buttons,
        default: 0,
        cancel: 2,
    }
}

fn ask(rig: &mut Rig, events: &[Event]) -> Option<usize> {
    let buttons = buttons();
    let view = question(&buttons);
    rig.frame(events, |ui: &mut Ui| ui.confirm(ID, &view)).0
}

fn opened() -> Rig {
    let mut rig = Rig::new();
    assert_eq!(ask(&mut rig, &[]), None);
    rig
}

#[test]
fn a_question_answers_with_enter_escape_a_letter_or_a_click_outside() {
    let mut rig = opened();
    assert_eq!(ask(&mut rig, &[press(Key::Enter)]), Some(0));
    for (key, expected) in [(Key::Escape, 2), (Key::S, 0), (Key::D, 1), (Key::C, 2)] {
        let mut rig = opened();
        assert_eq!(ask(&mut rig, &[press(key)]), Some(expected), "{key:?}");
    }
    let mut rig = opened();
    assert_eq!(ask(&mut rig, &[press(Key::Q)]), None);
    let shifted = Event::Key {
        key: Key::D,
        pressed: true,
        repeat: false,
        modifiers: Modifiers {
            shift: true,
            ..Modifiers::default()
        },
    };
    assert_eq!(ask(&mut rig, &[shifted]), None);
    let repeated = Event::Key {
        key: Key::Enter,
        pressed: true,
        repeat: true,
        modifiers: Modifiers::default(),
    };
    assert_eq!(ask(&mut rig, &[repeated]), None);
    let outside = at(8.0, 8.0);
    let modifiers = Modifiers::default();
    ask(&mut rig, &[Event::PointerMoved(outside)]);
    let tap = [
        Event::PointerPressed {
            at: outside,
            modifiers,
        },
        Event::PointerReleased { at: outside },
    ];
    assert_eq!(ask(&mut rig, &tap), Some(2));
}

#[test]
fn a_question_answers_with_a_click_on_each_button() {
    for (x, expected) in [(558.0, 0), (678.0, 1), (798.0, 2)] {
        let mut rig = opened();
        let buttons = buttons();
        let view = question(&buttons);
        let chosen = rig.click(at(x, 397.0), |ui| ui.confirm(ID, &view));
        assert_eq!(chosen, Some(expected), "{x}");
    }
}

#[test]
fn a_question_without_buttons_answers_nothing() {
    let mut rig = Rig::new();
    let view = ConfirmView {
        title: "Nothing to press",
        body: "No buttons",
        buttons: &[],
        default: 0,
        cancel: 0,
    };
    for key in [Key::Enter, Key::Escape] {
        let chosen = rig.frame(&[press(key)], |ui| ui.confirm(ID, &view)).0;
        assert_eq!(chosen, None);
    }
}

fn export_view(can_export: bool) -> ExportView<'static> {
    ExportView {
        subtitle: "Song \u{b7} 120 BPM \u{b7} project at 48 kHz",
        ranges: &[
            RangeChoice {
                label: "Whole arrangement",
                enabled: true,
            },
            RangeChoice {
                label: "Loop range",
                enabled: true,
            },
        ],
        range: 0,
        rates: &[
            "Current", "44.1 kHz", "48 kHz", "88.2 kHz", "96 kHz", "192 kHz",
        ],
        rate: 0,
        depths: &["16-bit", "24-bit", "32-bit float"],
        depth: 1,
        dither: false,
        dither_enabled: true,
        problem: None,
        summary: "Whole arrangement",
        footer: "WAV \u{b7} 24-bit \u{b7} 48000 Hz (current)",
        can_export,
    }
}

fn export(
    rig: &mut Rig,
    view: &ExportView,
    state: &mut ExportState,
    events: &[Event],
) -> Option<ExportAction> {
    rig.frame(events, |ui| ui.export_dialog(ID, view, state)).0
}

fn export_click(
    rig: &mut Rig,
    view: &ExportView,
    state: &mut ExportState,
    x: f32,
    y: f32,
) -> Option<ExportAction> {
    export(rig, view, state, &[Event::PointerMoved(at(x, y))]);
    let modifiers = Modifiers::default();
    let tap = [
        Event::PointerPressed {
            at: at(x, y),
            modifiers,
        },
        Event::PointerReleased { at: at(x, y) },
    ];
    export(rig, view, state, &tap)
}

#[test]
fn the_export_dialog_submits_with_enter_in_the_path_field_and_cancels_with_escape() {
    let view = export_view(true);
    let mut state = ExportState::default();
    state.path.edit.set_text("/tmp/mixdown.wav");
    let mut rig = Rig::new();
    assert_eq!(export(&mut rig, &view, &mut state, &[]), None);
    assert_eq!(
        export(&mut rig, &view, &mut state, &[press(Key::Enter)]),
        Some(ExportAction::Submit)
    );
    assert_eq!(
        export(&mut rig, &view, &mut state, &[press(Key::Escape)]),
        Some(ExportAction::Cancel)
    );
    let blocked = export_view(false);
    let mut rig = Rig::new();
    export(&mut rig, &blocked, &mut state, &[]);
    assert_eq!(
        export(&mut rig, &blocked, &mut state, &[press(Key::Enter)]),
        None
    );
}

#[test]
fn the_export_dialog_reports_each_control_it_changes_and_never_the_current_choice() {
    let view = export_view(true);
    let mut state = ExportState::default();
    let mut rig = Rig::new();
    export(&mut rig, &view, &mut state, &[]);
    let (rate_field, depth_field) = ((876.0, 291.0), (876.0, 327.0));
    let rows = [
        (rate_field.0, rate_field.1, None),
        (
            768.0,
            305.0 + 24.0 * 2.0 + 12.0,
            Some(ExportAction::Rate(2)),
        ),
        (rate_field.0, rate_field.1, None),
        (768.0, 305.0 + 12.0, None),
        (depth_field.0, depth_field.1, None),
        (768.0, 341.0 + 12.0, Some(ExportAction::Depth(0))),
        (822.0, 363.0, Some(ExportAction::Dither(true))),
        (958.0, 425.0, Some(ExportAction::Browse)),
        (956.0, 500.0, Some(ExportAction::Submit)),
        (852.0, 500.0, Some(ExportAction::Cancel)),
    ];
    for (x, y, expected) in rows {
        let got = export_click(&mut rig, &view, &mut state, x, y);
        assert_eq!(got, expected, "{x} {y}");
    }
    let off = ExportView {
        dither_enabled: false,
        ..view
    };
    assert_eq!(export_click(&mut rig, &off, &mut state, 822.0, 363.0), None);
}

#[test]
fn the_export_range_dropdown_reports_a_chosen_row_and_not_the_current_or_a_disabled_one() {
    let view = export_view(true);
    let (field, row) = ((296.0, 370.0), |index: f32| 384.0 + 24.0 * index + 12.0);
    let mut state = ExportState::default();
    let mut rig = Rig::new();
    export(&mut rig, &view, &mut state, &[]);
    let steps = [
        (field.0, field.1, None),
        (300.0, row(0.0), None),
        (field.0, field.1, None),
        (300.0, row(1.0), Some(ExportAction::Range(1))),
    ];
    for (x, y, expected) in steps {
        let got = export_click(&mut rig, &view, &mut state, x, y);
        assert_eq!(got, expected, "{x} {y}");
    }
    let unavailable = ExportView {
        ranges: &[
            RangeChoice {
                label: "Whole arrangement",
                enabled: true,
            },
            RangeChoice {
                label: "Loop range",
                enabled: false,
            },
        ],
        ..view
    };
    let mut state = ExportState::default();
    let mut rig = Rig::new();
    export(&mut rig, &unavailable, &mut state, &[]);
    assert_eq!(
        export_click(&mut rig, &unavailable, &mut state, field.0, field.1),
        None
    );
    assert!(state.range_menu.open);
    assert_eq!(
        export_click(&mut rig, &unavailable, &mut state, 300.0, row(1.0)),
        None
    );
    assert!(state.range_menu.open);
    assert_eq!(
        export_click(&mut rig, &unavailable, &mut state, 300.0, row(0.0)),
        None
    );
    assert!(!state.range_menu.open);
}

fn open_range_popup(rig: &mut Rig, view: &ExportView, state: &mut ExportState) {
    export(rig, view, state, &[]);
    assert_eq!(export_click(rig, view, state, 296.0, 370.0), None);
    assert!(state.range_menu.open);
}

fn keys(
    rig: &mut Rig,
    view: &ExportView,
    state: &mut ExportState,
    keys: &[Key],
) -> Option<ExportAction> {
    let mut last = None;
    for key in keys {
        last = export(rig, view, state, &[press(*key)]);
        if last.is_some() {
            break;
        }
    }
    last
}

#[test]
fn enter_in_the_open_range_popup_selects_or_does_nothing_and_never_submits_the_form() {
    let view = export_view(true);
    let whole = RangeChoice {
        label: "Whole arrangement",
        enabled: true,
    };
    let loop_range = RangeChoice {
        label: "Loop range",
        enabled: true,
    };

    let empty = ExportView {
        ranges: &[],
        ..view
    };
    let (mut rig, mut state) = (Rig::new(), ExportState::default());
    open_range_popup(&mut rig, &empty, &mut state);
    assert_eq!(keys(&mut rig, &empty, &mut state, &[Key::Enter]), None);
    assert_eq!(
        keys(&mut rig, &empty, &mut state, &[Key::Down, Key::Enter]),
        None
    );
    assert!(state.range_menu.open);

    let disabled = [
        RangeChoice {
            enabled: false,
            ..whole
        },
        RangeChoice {
            enabled: false,
            ..loop_range
        },
    ];
    let off = ExportView {
        ranges: &disabled,
        ..view
    };
    let (mut rig, mut state) = (Rig::new(), ExportState::default());
    open_range_popup(&mut rig, &off, &mut state);
    assert_eq!(keys(&mut rig, &off, &mut state, &[Key::Enter]), None);
    assert_eq!(
        keys(&mut rig, &off, &mut state, &[Key::Down, Key::Enter]),
        None
    );
    assert!(state.range_menu.open);

    let (mut rig, mut state) = (Rig::new(), ExportState::default());
    open_range_popup(&mut rig, &view, &mut state);
    assert_eq!(keys(&mut rig, &view, &mut state, &[Key::Enter]), None);
    assert!(state.range_menu.open);
    assert_eq!(
        keys(&mut rig, &view, &mut state, &[Key::Down, Key::Enter]),
        None
    );
    assert!(!state.range_menu.open);
    assert_eq!(
        keys(&mut rig, &view, &mut state, &[Key::Enter]),
        Some(ExportAction::Submit)
    );

    let (mut rig, mut state) = (Rig::new(), ExportState::default());
    open_range_popup(&mut rig, &view, &mut state);
    assert_eq!(
        keys(
            &mut rig,
            &view,
            &mut state,
            &[Key::Down, Key::Down, Key::Enter]
        ),
        Some(ExportAction::Range(1))
    );
    assert!(!state.range_menu.open);
    let chosen = ExportView { range: 1, ..view };
    assert_eq!(
        keys(&mut rig, &chosen, &mut state, &[Key::Enter]),
        Some(ExportAction::Submit)
    );
}

#[test]
fn the_keystroke_that_opens_the_export_dialog_does_not_submit_it() {
    let view = export_view(true);
    let mut state = ExportState::default();
    state.path.edit.set_text("/tmp/mixdown.wav");
    let mut rig = Rig::new();
    assert_eq!(
        export(&mut rig, &view, &mut state, &[press(Key::Enter)]),
        None
    );
    assert_eq!(state.path.edit.text(), "/tmp/mixdown.wav");
    assert_eq!(export(&mut rig, &view, &mut state, &[]), None);
    assert_eq!(
        export(&mut rig, &view, &mut state, &[press(Key::Enter)]),
        Some(ExportAction::Submit)
    );
}

fn enter_never_submits_under_a_format_popup(
    field: (f32, f32),
    open: fn(&ExportState) -> bool,
    to_current: &[Key],
) {
    let view = export_view(true);
    let (mut rig, mut state) = (Rig::new(), ExportState::default());
    export(&mut rig, &view, &mut state, &[]);
    assert_eq!(
        export_click(&mut rig, &view, &mut state, field.0, field.1),
        None
    );
    assert!(open(&state));
    assert_eq!(keys(&mut rig, &view, &mut state, &[Key::Enter]), None);
    assert!(open(&state));
    let current = [to_current, &[Key::Enter]].concat();
    assert_eq!(keys(&mut rig, &view, &mut state, &current), None);
    assert!(!open(&state));
    assert_eq!(
        keys(&mut rig, &view, &mut state, &[Key::Enter]),
        Some(ExportAction::Submit)
    );
}

#[test]
fn enter_in_an_open_rate_or_depth_popup_selects_or_does_nothing_and_never_submits_the_form() {
    enter_never_submits_under_a_format_popup(
        (876.0, 291.0),
        |state| state.rate_menu.open,
        &[Key::Down],
    );
    enter_never_submits_under_a_format_popup(
        (876.0, 327.0),
        |state| state.depth_menu.open,
        &[Key::Down, Key::Down],
    );
}

#[test]
fn the_export_dialog_keeps_every_control_inside_a_small_window() {
    let view = export_view(true);
    for size in [(640, 400), (700, 420), (1280, 720), (3840, 2160)] {
        let mut state = ExportState::default();
        let mut rig = Rig::sized(size);
        let (_, scene) = rig.frame(&[], |ui| ui.export_dialog(ID, &view, &mut state));
        let window = Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32);
        let inside = |inner: Rect, outer: Rect| {
            inner.x >= outer.x - 0.5
                && inner.y >= outer.y - 0.5
                && inner.right() <= outer.right() + 0.5
                && inner.bottom() <= outer.bottom() + 0.5
        };
        let panel = scene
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
            .expect("the dialog panel");
        assert!(inside(panel, window), "{size:?}: {panel:?}");
        for command in scene.commands() {
            if let Command::Rect {
                rect,
                radius: RADIUS_CONTROL,
                ..
            } = command
            {
                assert!(inside(*rect, panel), "{size:?}: {rect:?} in {panel:?}");
            }
        }
    }
}

fn entries(count: usize) -> Vec<ChooserEntry> {
    (0..count)
        .map(|index| ChooserEntry {
            name: format!("entry {index}"),
            kind: if index % 3 == 0 {
                EntryKind::Folder
            } else {
                EntryKind::Audio
            },
            detail: "1.2 MB".to_owned(),
        })
        .collect()
}

struct Picker {
    rig: Rig,
    state: ChooserState,
    entries: Vec<ChooserEntry>,
    selected: Vec<usize>,
    can_go_up: bool,
    enabled: bool,
    name_label: Option<&'static str>,
}

impl Picker {
    fn new(count: usize) -> Self {
        let mut picker = Self {
            rig: Rig::new(),
            state: ChooserState::default(),
            entries: entries(count),
            selected: Vec::new(),
            can_go_up: true,
            enabled: true,
            name_label: None,
        };
        picker.state.path.edit.set_text("/music");
        picker.frame(&[]);
        picker
    }

    fn frame(&mut self, events: &[Event]) -> Option<ChooserAction> {
        let Self {
            rig,
            state,
            entries,
            selected,
            can_go_up,
            enabled,
            name_label,
        } = self;
        let view = ChooserView {
            title: "Open project",
            hint: "Pick one",
            entries,
            selected,
            can_go_up: *can_go_up,
            confirm: "Open",
            confirm_enabled: *enabled,
            problem: None,
            name_label: *name_label,
        };
        rig.frame(events, |ui| ui.file_chooser(ID, &view, state)).0
    }

    fn click(&mut self, x: f32, y: f32) -> Option<ChooserAction> {
        self.frame(&[Event::PointerMoved(at(x, y))]);
        let modifiers = Modifiers::default();
        let tap = [
            Event::PointerPressed {
                at: at(x, y),
                modifiers,
            },
            Event::PointerReleased { at: at(x, y) },
        ];
        self.frame(&tap)
    }
}

fn row_center(index: usize) -> (f32, f32) {
    (420.0, 194.0 + 28.0 * index as f32 + 14.0)
}

#[test]
fn a_row_click_picks_and_a_second_click_in_time_opens() {
    let mut picker = Picker::new(12);
    let (x, y) = row_center(2);
    let picked = picker.click(x, y);
    assert!(
        matches!(picked, Some(ChooserAction::Pick { index: 2, .. })),
        "{picked:?}"
    );
    let again = picker.click(x, y);
    assert_eq!(again, Some(ChooserAction::Open(2)));
    let (x, y) = row_center(4);
    assert!(matches!(
        picker.click(x, y),
        Some(ChooserAction::Pick { index: 4, .. })
    ));
}

#[test]
fn the_up_button_the_path_field_and_the_footer_report_their_actions() {
    let mut picker = Picker::new(5);
    assert_eq!(picker.click(324.0, 168.0), Some(ChooserAction::Up));
    picker.can_go_up = false;
    picker.frame(&[]);
    assert_eq!(picker.click(324.0, 168.0), None);
    assert_eq!(picker.click(746.0, 576.0), Some(ChooserAction::Cancel));
    assert_eq!(picker.click(898.0, 576.0), Some(ChooserAction::Confirm));
    picker.enabled = false;
    picker.frame(&[]);
    assert_eq!(picker.click(898.0, 576.0), None);
    assert_eq!(picker.frame(&[press(Key::Enter)]), None);
    picker.enabled = true;
    picker.frame(&[]);
    assert_eq!(
        picker.frame(&[press(Key::Enter)]),
        Some(ChooserAction::Confirm)
    );
    assert_eq!(
        picker.frame(&[press(Key::Escape)]),
        Some(ChooserAction::Cancel)
    );
}

#[test]
fn typing_a_path_and_pressing_enter_asks_to_go_there() {
    let mut picker = Picker::new(3);
    let modifiers = Modifiers::default();
    let field = at(600.0, 168.0);
    picker.frame(&[Event::PointerMoved(field)]);
    let tap = [
        Event::PointerPressed {
            at: field,
            modifiers,
        },
        Event::PointerReleased { at: field },
    ];
    picker.frame(&tap);
    picker.frame(&tap);
    picker.frame(&[Event::Text("/songs".to_owned())]);
    let sent = picker.frame(&[press(Key::Enter)]);
    assert_eq!(sent, Some(ChooserAction::GoTo("/songs".to_owned())));
}

#[test]
fn a_name_field_takes_the_typing_first_and_enter_in_it_confirms() {
    let mut picker = Picker::new(3);
    picker.name_label = Some("Project name");
    picker.rig = Rig::new();
    assert_eq!(picker.frame(&[]), None);
    picker.frame(&[Event::Text("Song".to_owned())]);
    assert_eq!(picker.state.name.edit.text(), "Song");
    assert_eq!(
        picker.frame(&[press(Key::Enter)]),
        Some(ChooserAction::Confirm)
    );
}

#[test]
fn the_wheel_scrolls_a_long_list_and_rows_follow_the_offset() {
    let mut picker = Picker::new(200);
    let wheel = Event::Wheel {
        at: at(500.0, 300.0),
        dx: 0.0,
        dy: -3.0,
        modifiers: Modifiers::default(),
    };
    picker.frame(&[Event::PointerMoved(at(500.0, 300.0))]);
    picker.frame(&[wheel]);
    assert!(picker.state.scroll.offset > 0.0);
    let (x, y) = row_center(0);
    let picked = picker.click(x, y);
    let Some(ChooserAction::Pick { index, .. }) = picked else {
        panic!("{picked:?}");
    };
    assert!(index > 0);
}

#[test]
fn hostile_entries_and_sizes_draw_without_panicking() {
    let nasty = ["", "a\u{202e}b", &"x".repeat(5000), "\n\t"];
    let list: Vec<ChooserEntry> = nasty
        .iter()
        .map(|name| ChooserEntry {
            name: (*name).to_owned(),
            kind: EntryKind::Other,
            detail: (*name).to_owned(),
        })
        .collect();
    for size in [(0, 0), (1, 1), (320, 200), (640, 400), (3840, 2160)] {
        let mut rig = Rig::sized(size);
        let mut state = ChooserState::default();
        let view = ChooserView {
            title: "x",
            hint: "y",
            entries: &list,
            selected: &[7, 99],
            can_go_up: true,
            confirm: "ok",
            confirm_enabled: true,
            problem: Some("bad"),
            name_label: Some("name"),
        };
        for _ in 0..2 {
            rig.frame(&[Event::PointerMoved(at(10.0, 10.0))], |ui| {
                ui.file_chooser(ID, &view, &mut state)
            });
        }
        let buttons = buttons();
        let confirm = question(&buttons);
        rig.frame(&[], |ui| ui.confirm(ID, &confirm));
        let export = export_view(true);
        let mut form = ExportState::default();
        rig.frame(&[], |ui| ui.export_dialog(ID, &export, &mut form));
    }
}

fn fresh_picker(name_label: Option<&'static str>) -> Picker {
    let mut picker = Picker::new(3);
    picker.name_label = name_label;
    picker.rig = Rig::new();
    picker
}

#[test]
fn the_keystroke_that_opens_a_chooser_does_not_confirm_it_and_the_next_enter_does() {
    for name_label in [Some("Project name"), None] {
        let mut picker = fresh_picker(name_label);
        picker.state.name.edit.set_text("Song");
        assert_eq!(
            picker.frame(&[press(Key::Enter)]),
            None,
            "{name_label:?} opening"
        );
        assert_eq!(picker.frame(&[]), None);
        assert_eq!(
            picker.frame(&[press(Key::Enter)]),
            Some(ChooserAction::Confirm),
            "{name_label:?} after opening"
        );
    }
}

fn quit_menu_item() -> [purloom_ui::MenuItem; 1] {
    [purloom_ui::MenuItem {
        label: "Quit".to_owned(),
        shortcut: None,
        enabled: true,
        checked: None,
        separator_after: false,
    }]
}

fn menu_then_ask(
    rig: &mut Rig,
    menu: &mut purloom_ui::MenuState,
    events: &[Event],
) -> (Option<usize>, Option<usize>) {
    let items = quit_menu_item();
    let buttons = buttons();
    let view = question(&buttons);
    rig.frame(events, |ui| {
        let picked = ui.menu(ID.child(1), &items, menu).chosen;
        let answer = (picked.is_some() || !menu.open).then(|| ui.confirm(ID, &view));
        (picked, answer.flatten())
    })
    .0
}

#[test]
fn an_enter_that_a_menu_row_just_spent_does_not_answer_the_question_it_opened() {
    let mut rig = Rig::new();
    let mut menu = purloom_ui::MenuState {
        open: true,
        anchor: Rect::new(10.0, 10.0, 0.0, 0.0),
        highlighted: Some(0),
    };
    assert_eq!(menu_then_ask(&mut rig, &mut menu, &[]), (None, None));
    assert_eq!(
        menu_then_ask(&mut rig, &mut menu, &[press(Key::Enter)]),
        (Some(0), None)
    );
    assert!(!menu.open);
    assert_eq!(ask(&mut rig, &[]), None);
    assert_eq!(ask(&mut rig, &[press(Key::Enter)]), Some(0));
}

#[test]
fn a_question_opened_by_a_spent_enter_still_answers_to_a_click_on_the_next_frame() {
    let mut rig = Rig::new();
    let mut menu = purloom_ui::MenuState {
        open: true,
        anchor: Rect::new(10.0, 10.0, 0.0, 0.0),
        highlighted: Some(0),
    };
    menu_then_ask(&mut rig, &mut menu, &[]);
    assert_eq!(
        menu_then_ask(&mut rig, &mut menu, &[press(Key::Enter)]),
        (Some(0), None)
    );
    let buttons = buttons();
    let view = question(&buttons);
    let chosen = rig.click(at(798.0, 397.0), |ui| ui.confirm(ID, &view));
    assert_eq!(chosen, Some(2));
}

#[test]
fn an_enter_nobody_spent_answers_a_question_on_its_first_frame() {
    let mut rig = Rig::new();
    assert_eq!(ask(&mut rig, &[press(Key::Enter)]), Some(0));
}
