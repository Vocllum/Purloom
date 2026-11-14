use purloom_gfx::{Command, Point, Rect};
use purloom_ui::views::{ChainAction, ChainOutput, Control, DeviceChainView, Edit};
use purloom_ui::{Event, Modifiers, TextSystem, Ui, KNOB_DRAG_PIXELS};

mod common;
use common::view;

const AREA: Rect = Rect::new(0.0, 0.0, 1200.0, 520.0);

struct Harness {
    ui: Ui,
    now: f64,
    view: DeviceChainView,
}

impl Harness {
    fn new() -> Self {
        Self {
            ui: Ui::new(TextSystem::bundled()),
            now: 0.0,
            view: view(None),
        }
    }

    fn frame(&mut self, events: &[Event]) -> ChainOutput {
        self.now += 0.5;
        self.ui.begin_frame(1200, 520, self.now, events);
        let output = self.ui.device_chain(AREA, &self.view);
        self.ui.end_frame();
        output
    }
}

fn press(at: Point) -> Event {
    Event::PointerPressed {
        at,
        modifiers: Modifiers::default(),
    }
}

fn click(at: Point) -> [Event; 2] {
    [press(at), Event::PointerReleased { at }]
}

fn cell(output: &ChainOutput, control: Control) -> Rect {
    output
        .controls
        .iter()
        .find(|(drawn, _)| *drawn == control)
        .map(|(_, rect)| *rect)
        .unwrap_or_else(|| panic!("{control:?} not drawn"))
}

#[test]
fn the_first_frame_reports_every_part_and_no_actions() {
    let output = Harness::new().frame(&[]);
    assert!(output.actions.is_empty());
    let controls: Vec<Control> = output
        .controls
        .iter()
        .map(|(control, _)| *control)
        .collect();
    assert_eq!(
        controls,
        vec![
            Control::Morph,
            Control::Macro(0),
            Control::Macro(1),
            Control::Param {
                device: 0,
                param: 0
            },
            Control::Param {
                device: 0,
                param: 1
            },
            Control::Pan,
            Control::Volume,
        ]
    );
    assert_eq!(output.variations.len(), 2);
    assert_eq!(output.power_buttons.len(), 1);
    assert_eq!(output.modulators.len(), 2);
    for (control, rect) in &output.controls {
        assert!(
            rect.x >= AREA.x && rect.right() <= AREA.right() && rect.bottom() <= AREA.bottom(),
            "{control:?} at {rect:?}"
        );
    }
    let cutoff = cell(
        &output,
        Control::Param {
            device: 0,
            param: 1,
        },
    );
    for chip in &output.modulators {
        assert!(chip.y > cutoff.bottom());
    }
}

#[test]
fn dragging_a_parameter_knob_brackets_its_edits() {
    let mut h = Harness::new();
    let control = Control::Param {
        device: 0,
        param: 1,
    };
    let rect = cell(&h.frame(&[]), control);
    let at = Point::new(rect.center().x, rect.y + 20.0);
    let began = h.frame(&[press(at)]);
    assert_eq!(
        began.actions,
        vec![ChainAction::Edit(Edit {
            control,
            value: None,
            began: true,
            ended: false,
            cancelled: false
        })]
    );
    let moved = h.frame(&[Event::PointerMoved(Point::new(at.x, at.y - 40.0))]);
    assert_eq!(
        moved.actions,
        vec![ChainAction::Edit(Edit {
            control,
            value: Some(0.5 + 40.0 / KNOB_DRAG_PIXELS),
            began: false,
            ended: false,
            cancelled: false
        })]
    );
    let ended = h.frame(&[Event::PointerReleased {
        at: Point::new(at.x, at.y - 40.0),
    }]);
    assert_eq!(
        ended.actions,
        vec![ChainAction::Edit(Edit {
            control,
            value: None,
            began: false,
            ended: true,
            cancelled: false
        })]
    );
    assert!(h.frame(&[]).actions.is_empty());
}

#[test]
fn clicks_select_variations_toggle_devices_and_select_modulators() {
    let mut h = Harness::new();
    let first = h.frame(&[]);
    let variation = h.frame(&click(first.variations[0].center()));
    assert_eq!(variation.actions, vec![ChainAction::SelectVariation(0)]);
    let power = h.frame(&click(first.power_buttons[0].center()));
    assert_eq!(power.actions, vec![ChainAction::ToggleDevice(0)]);
    let chip = h.frame(&click(first.modulators[1].center()));
    assert_eq!(chip.actions, vec![ChainAction::SelectModulator(1)]);
}

#[test]
fn threads_are_drawn_only_for_the_selected_modulator_and_existing_targets() {
    let ribbons = |selected: Option<usize>| {
        let mut ui = Ui::new(TextSystem::bundled());
        ui.begin_frame(1200, 520, 0.0, &[]);
        ui.device_chain(AREA, &view(selected));
        ui.end_frame()
            .commands()
            .iter()
            .filter(|command| matches!(command, Command::Ribbon { .. }))
            .count()
    };
    assert_eq!(ribbons(None), 0);
    assert_eq!(ribbons(Some(0)), 2);
    assert_eq!(ribbons(Some(1)), 1);
    assert_eq!(ribbons(Some(9)), 0);
}

#[test]
fn a_knob_cut_off_by_its_panel_cannot_be_pressed_through_the_hidden_part() {
    let area = Rect::new(0.0, 0.0, 1200.0, 260.0);
    let view = view(None);
    let mut ui = Ui::new(TextSystem::bundled());
    let mut now = 0.0;
    let mut frame = |events: &[Event]| {
        now += 0.5;
        ui.begin_frame(1200, 260, now, events);
        let output = ui.device_chain(area, &view);
        ui.end_frame();
        output
    };
    let cutoff = Control::Param {
        device: 0,
        param: 1,
    };
    let rect = cell(&frame(&[]), cutoff);
    let hidden = Point::new(rect.center().x, rect.y + 70.0);
    assert!(frame(&[press(hidden)]).actions.is_empty());
    frame(&[Event::PointerReleased { at: hidden }]);
    let shown = frame(&[press(Point::new(rect.center().x, rect.y + 20.0))]);
    assert_eq!(shown.actions.len(), 1);
}

#[test]
fn losing_focus_cancels_a_knob_edit_instead_of_ending_it() {
    let mut h = Harness::new();
    let control = Control::Param {
        device: 0,
        param: 1,
    };
    let rect = cell(&h.frame(&[]), control);
    let at = Point::new(rect.center().x, rect.y + 20.0);
    h.frame(&[
        press(at),
        Event::PointerMoved(Point::new(at.x, at.y - 40.0)),
    ]);
    let lost = h.frame(&[
        Event::PointerMoved(Point::new(at.x, at.y - 80.0)),
        Event::Focus(false),
    ]);
    assert_eq!(
        lost.actions,
        vec![ChainAction::Edit(Edit {
            control,
            value: None,
            began: false,
            ended: false,
            cancelled: true
        })]
    );
    assert!(h.frame(&[Event::PointerReleased { at }]).actions.is_empty());
}

#[test]
fn losing_the_pointer_capture_cancels_a_fader_edit_and_a_later_press_starts_a_new_one() {
    let mut h = Harness::new();
    let at = cell(&h.frame(&[]), Control::Volume).center();
    let edit = |began, ended, cancelled| {
        vec![ChainAction::Edit(Edit {
            control: Control::Volume,
            value: None,
            began,
            ended,
            cancelled,
        })]
    };
    assert_eq!(h.frame(&[press(at)]).actions, edit(true, false, false));
    h.ui.capture_lost();
    assert_eq!(h.frame(&[]).actions, edit(false, false, true));
    assert!(h.frame(&[Event::PointerReleased { at }]).actions.is_empty());
    assert_eq!(h.frame(&[press(at)]).actions, edit(true, false, false));
    let release = h.frame(&[Event::PointerReleased { at }]);
    assert_eq!(release.actions, edit(false, true, false));
}

#[test]
fn pressing_a_second_knob_cancels_the_edit_of_the_first_instead_of_leaving_it_open() {
    let first = Control::Param {
        device: 0,
        param: 0,
    };
    let second = Control::Param {
        device: 0,
        param: 1,
    };
    for (stale, fresh) in [(first, second), (second, first)] {
        let mut h = Harness::new();
        let output = h.frame(&[]);
        let grip = |control| {
            let rect = cell(&output, control);
            Point::new(rect.center().x, rect.y + 20.0)
        };
        let edit = |control, began, ended, cancelled| {
            ChainAction::Edit(Edit {
                control,
                value: None,
                began,
                ended,
                cancelled,
            })
        };
        assert_eq!(
            h.frame(&[press(grip(stale))]).actions,
            vec![edit(stale, true, false, false)]
        );
        let swapped = h.frame(&[press(grip(fresh))]).actions;
        assert_eq!(swapped.len(), 2, "{swapped:?}");
        assert!(
            swapped.contains(&edit(stale, false, false, true)),
            "{swapped:?}"
        );
        assert!(
            swapped.contains(&edit(fresh, true, false, false)),
            "{swapped:?}"
        );
        let release = Event::PointerReleased { at: grip(fresh) };
        assert_eq!(
            h.frame(&[release]).actions,
            vec![edit(fresh, false, true, false)]
        );
        assert!(h.frame(&[]).actions.is_empty());
    }
}
