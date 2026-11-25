mod chrome_rig;

use chrome_rig::{at, Rig};
use purloom_gfx::{Point, Rect};
use purloom_ui::views::{
    panel_control_rect, ChipView, ControlPhase, ControlView, DeviceAction, DeviceMode,
    DevicesState, DevicesView, PanelGrid,
};
use purloom_ui::{Event, Modifiers};

const AREA: Rect = Rect::new(0.0, 0.0, 900.0, 300.0);

fn control(label: &str, value: f32) -> ControlView {
    ControlView {
        label: label.to_owned(),
        value,
        default: 0.5,
        display: format!("{value:.2}"),
        bipolar: false,
        available: true,
    }
}

struct Panel {
    rig: Rig,
    state: DevicesState,
    chain: Vec<ChipView>,
    controls: Vec<ControlView>,
    presets: Vec<String>,
    position: (usize, usize),
    empty: Option<String>,
    grid: Option<(u16, Vec<(u16, u16)>)>,
}

impl Panel {
    fn new() -> Self {
        let chip = |id, name: &str, selected| ChipView {
            id,
            name: name.to_owned(),
            enabled: true,
            selected,
        };
        let mut panel = Self {
            rig: Rig::sized((900, 300)),
            state: DevicesState::default(),
            chain: vec![chip(1, "Basic Synth", true), chip(2, "Peak EQ", false)],
            controls: vec![
                control("Cutoff", 0.5),
                control("Attack", 0.2),
                control("Release", 0.7),
            ],
            presets: vec!["Init".to_owned()],
            position: (0, 2),
            empty: None,
            grid: None,
        };
        panel.draw(&[]);
        panel
    }

    fn draw(&mut self, events: &[Event]) -> Vec<DeviceAction> {
        let Self {
            rig,
            state,
            chain,
            controls,
            presets,
            position,
            empty,
            grid,
        } = self;
        let view = DevicesView {
            mode: DeviceMode::Panel,
            graph: None,
            layout: None,
            grid: grid.as_ref().map(|(columns, cells)| PanelGrid {
                columns: *columns,
                cells,
            }),
            can_edit: false,
            color: purloom_ui::theme::TRACK_INSTRUMENTS,
            rack: purloom_ui::WidgetId::new("test rack"),
            chain,
            name: "Basic Synth",
            enabled: true,
            position: *position,
            controls,
            presets,
            empty: empty.as_deref(),
        };
        let (actions, _) = rig.frame(events, |ui| ui.devices_panel(AREA, &view, state));
        actions
    }

    fn knob(&self, index: usize) -> Point {
        let area = Rect::new(0.0, 68.0, AREA.width, AREA.height - 68.0);
        let grid = self.grid.as_ref().map(|(columns, cells)| PanelGrid {
            columns: *columns,
            cells,
        });
        let rect = panel_control_rect(area, grid.as_ref(), self.controls.len(), index);
        at(rect.x + 42.0, rect.y + 35.0)
    }

    fn press(&mut self, point: Point) -> Vec<DeviceAction> {
        self.draw(&[Event::PointerMoved(point)]);
        self.draw(&[Event::PointerPressed {
            at: point,
            modifiers: Modifiers::default(),
        }])
    }

    fn release(&mut self, point: Point) -> Vec<DeviceAction> {
        self.draw(&[Event::PointerReleased { at: point }])
    }

    fn click(&mut self, point: Point) -> Vec<DeviceAction> {
        let mut all = self.press(point);
        all.extend(self.release(point));
        all.extend(self.draw(&[]));
        all
    }
}

fn params(actions: &[DeviceAction]) -> Vec<(usize, ControlPhase, f32)> {
    actions
        .iter()
        .filter_map(|action| match action {
            DeviceAction::Param {
                control,
                phase,
                value,
            } => Some((*control, *phase, *value)),
            _ => None,
        })
        .collect()
}

#[test]
fn dragging_a_knob_up_reports_begin_updates_and_end_with_rising_values() {
    let mut panel = Panel::new();
    let from = panel.knob(0);
    let mut all = panel.press(from);
    for step in 1..=4 {
        let moved = at(from.x, from.y - step as f32 * 10.0);
        let actions = panel.draw(&[Event::PointerMoved(moved)]);
        if let Some(last) = params(&actions).last() {
            panel.controls[0].value = last.2;
        }
        all.extend(actions);
    }
    all.extend(panel.release(at(from.x, from.y - 40.0)));
    let steps = params(&all);
    assert_eq!(
        steps.first().map(|s| s.1),
        Some(ControlPhase::Begin),
        "{steps:?}"
    );
    assert_eq!(
        steps.last().map(|s| s.1),
        Some(ControlPhase::End),
        "{steps:?}"
    );
    assert_eq!(steps[0].2, 0.5);
    assert!(steps.iter().all(|s| s.0 == 0));
    let last = steps.last().unwrap().2;
    assert!(last > 0.6, "{last}");
    let updates = steps.iter().filter(|s| s.1 == ControlPhase::Update).count();
    assert!(updates >= 2, "{steps:?}");
}

#[test]
fn a_double_click_resets_with_one_instant_value_and_no_gesture() {
    let mut panel = Panel::new();
    panel.controls[1].value = 0.9;
    panel.draw(&[]);
    let point = panel.knob(1);
    panel.draw(&[Event::PointerMoved(point)]);
    let tap = [
        Event::PointerPressed {
            at: point,
            modifiers: Modifiers::default(),
        },
        Event::PointerReleased { at: point },
    ];
    let mut all = panel.draw(&tap);
    all.extend(panel.draw(&tap));
    all.extend(panel.draw(&[]));
    let steps = params(&all);
    let instants: Vec<_> = steps
        .iter()
        .filter(|s| s.1 == ControlPhase::Instant)
        .collect();
    assert_eq!(instants.len(), 1, "{steps:?}");
    assert_eq!((instants[0].0, instants[0].2), (1, 0.5));
    assert!(!steps
        .iter()
        .any(|s| s.1 == ControlPhase::End && s.0 == 1 && s.2 != 0.9));
}

#[test]
fn losing_the_pointer_capture_cancels_the_gesture() {
    let mut panel = Panel::new();
    let from = panel.knob(2);
    let mut all = panel.press(from);
    all.extend(panel.draw(&[Event::PointerMoved(at(from.x, from.y - 25.0))]));
    all.extend(panel.draw(&[Event::Focus(false)]));
    all.extend(panel.draw(&[]));
    let steps = params(&all);
    assert_eq!(
        steps.first().map(|s| s.1),
        Some(ControlPhase::Begin),
        "{steps:?}"
    );
    assert_eq!(
        steps.last().map(|s| s.1),
        Some(ControlPhase::Cancel),
        "{steps:?}"
    );
}

#[test]
fn the_wheel_over_a_knob_is_an_instant_change() {
    let mut panel = Panel::new();
    let point = panel.knob(0);
    panel.draw(&[Event::PointerMoved(point)]);
    let wheel = Event::Wheel {
        at: point,
        dx: 0.0,
        dy: 2.0,
        modifiers: Modifiers::default(),
    };
    let steps = params(&panel.draw(&[wheel]));
    assert_eq!(steps.len(), 1, "{steps:?}");
    assert_eq!(steps[0].1, ControlPhase::Instant);
    assert!(steps[0].2 > 0.5);
}

#[test]
fn the_chain_chips_and_buttons_report_their_actions() {
    let mut panel = Panel::new();
    let chip = at(75.0 + 154.0, 14.0);
    assert_eq!(panel.click(chip), vec![DeviceAction::Select(1)]);
    let tools = Rect::new(0.0, 32.0, AREA.width, 28.0);
    let first = tools.x + (tools.width * 0.28).clamp(120.0, 320.0) + 8.0;
    let center = |offset: f32, width: f32| at(first + offset + width / 2.0, tools.center().y);
    assert_eq!(panel.click(center(0.0, 64.0)), vec![DeviceAction::Bypass]);
    assert!(
        panel.click(center(68.0, 26.0)).is_empty(),
        "the first device cannot move left"
    );
    assert_eq!(
        panel.click(center(98.0, 26.0)),
        vec![DeviceAction::MoveRight]
    );
    assert_eq!(
        panel.click(center(128.0, 84.0)),
        vec![DeviceAction::Duplicate]
    );
    assert_eq!(panel.click(center(312.0, 72.0)), vec![DeviceAction::Remove]);
    assert_eq!(
        panel.click(center(388.0 + 12.0 + 52.0, 48.0)),
        vec![DeviceAction::Preset(0)]
    );
}

#[test]
fn a_missing_target_draws_without_any_action_and_an_empty_chain_shows_its_text() {
    let mut panel = Panel::new();
    panel.controls[0] = ControlView {
        available: false,
        ..control("Cutoff", 0.0)
    };
    panel.draw(&[]);
    let point = panel.knob(0);
    assert!(params(&panel.click(point)).is_empty());
    panel.empty = Some("This track has no devices yet.".to_owned());
    panel.chain.clear();
    panel.controls.clear();
    for _ in 0..2 {
        assert!(panel.draw(&[]).is_empty());
    }
}

#[test]
fn hostile_values_and_tiny_areas_do_not_panic() {
    let mut panel = Panel::new();
    panel.controls = (0..300)
        .map(|index| ControlView {
            label: "x".repeat(300),
            value: [f32::NAN, f32::INFINITY, -4.0, 9.0, 0.3][index % 5],
            default: f32::NAN,
            display: "y".repeat(100),
            bipolar: index % 2 == 0,
            available: index % 7 != 0,
        })
        .collect();
    panel.chain = (0..200)
        .map(|index| ChipView {
            id: index,
            name: "z".repeat(200),
            enabled: index % 2 == 0,
            selected: index == 3,
        })
        .collect();
    panel.presets = (0..100).map(|index| format!("preset {index}")).collect();
    for _ in 0..3 {
        panel.draw(&[]);
    }
    for (width, height) in [(1_u32, 1_u32), (40, 20), (200, 60)] {
        let mut small = Rig::sized((width, height));
        let view = DevicesView {
            mode: DeviceMode::Panel,
            graph: None,
            layout: None,
            grid: None,
            can_edit: false,
            color: purloom_ui::theme::TRACK_INSTRUMENTS,
            rack: purloom_ui::WidgetId::new("test rack"),
            chain: &panel.chain,
            name: "n",
            enabled: true,
            position: (0, 200),
            controls: &panel.controls,
            presets: &panel.presets,
            empty: None,
        };
        let area = Rect::new(0.0, 0.0, width as f32, height as f32);
        let mut state = DevicesState::default();
        small.frame(&[], |ui| ui.devices_panel(area, &view, &mut state));
    }
}

#[test]
fn a_declared_grid_places_each_control_in_its_cell_and_the_flow_still_serves_narrow_bodies() {
    let mut panel = Panel::new();
    panel.grid = Some((4, vec![(0, 1), (3, 0), (1, 1)]));
    panel.draw(&[]);
    panel.draw(&[]);
    let body = Rect::new(0.0, 68.0, AREA.width, AREA.height - 68.0);
    let grid = PanelGrid {
        columns: 4,
        cells: &[(0, 1), (3, 0), (1, 1)],
    };
    let first = panel_control_rect(body, Some(&grid), 3, 0);
    let second = panel_control_rect(body, Some(&grid), 3, 1);
    assert_eq!((first.x, first.y), (body.x, body.y + 100.0));
    assert_eq!((second.x, second.y), (body.x + 3.0 * 84.0, body.y));

    for control in [1_usize, 0, 2] {
        let point = panel.knob(control);
        let actions = panel.press(point);
        let began = actions.iter().any(|action| {
            matches!(
                action,
                DeviceAction::Param {
                    control: found,
                    phase: ControlPhase::Begin,
                    ..
                } if *found == control
            )
        });
        let moved = panel.draw(&[Event::PointerMoved(at(point.x, point.y + 20.0))]);
        let released = panel.draw(&[Event::PointerReleased {
            at: at(point.x, point.y + 20.0),
        }]);
        let seen: Vec<_> = actions.iter().chain(&moved).chain(&released).collect();
        assert!(
            began
                || seen.iter().any(|action| matches!(
                    action,
                    DeviceAction::Param { control: found, .. } if *found == control
                )),
            "control {control}: {seen:?}"
        );
        assert!(
            seen.iter().all(|action| match action {
                DeviceAction::Param { control: found, .. } => *found == control,
                _ => true,
            }),
            "control {control} drove another one: {seen:?}"
        );
        panel.draw(&[]);
    }

    let narrow = Rect::new(0.0, 0.0, 300.0, 200.0);
    let wide = PanelGrid {
        columns: 4,
        cells: &[(0, 1), (3, 0), (1, 1)],
    };
    for index in 0..3 {
        assert_eq!(
            panel_control_rect(narrow, Some(&wide), 3, index),
            panel_control_rect(narrow, None, 3, index),
            "a grid wider than the body falls back to the flow"
        );
    }
    let short = PanelGrid {
        columns: 4,
        cells: &[(0, 1)],
    };
    assert_eq!(
        panel_control_rect(body, Some(&short), 3, 1),
        panel_control_rect(body, None, 3, 1),
        "cells that do not match the controls are ignored"
    );
}
