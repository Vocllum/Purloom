use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui::views::{
    ChainAction, ChainOutput, ChannelView, ComponentView, Control, DeviceChainView, DeviceView,
    Edit, ModulatorShape, ModulatorView, ParamView, Target,
};
use purloom_ui::{Event, Modifiers, TextSystem, Ui, KNOB_DRAG_PIXELS};

const AREA: Rect = Rect::new(0.0, 0.0, 1200.0, 520.0);

fn param(label: &str, value: f32) -> ParamView {
    ParamView {
        label: label.to_owned(),
        value,
        default: 0.5,
        bipolar: false,
        modulation: None,
        display: format!("{value:.2}"),
    }
}

fn view(selected_modulator: Option<usize>) -> DeviceChainView {
    DeviceChainView {
        track: "Bass".to_owned(),
        color: Color::rgb(0x8E, 0x9B, 0x88),
        component: Some(ComponentView {
            name: "Night".to_owned(),
            variations: vec!["A".to_owned(), "B".to_owned()],
            selected: 1,
            morph: param("Morph", 0.4),
            macros: vec![param("Tone", 0.6), param("Motion", 0.3)],
        }),
        devices: vec![DeviceView {
            name: "Polysynth".to_owned(),
            kind: "Instrument".to_owned(),
            enabled: true,
            columns: 2,
            params: vec![param("Shape", 0.2), param("Cutoff", 0.5)],
        }],
        modulators: vec![
            ModulatorView {
                name: "LFO 1".to_owned(),
                detail: "Sine".to_owned(),
                shape: ModulatorShape::Sine,
                targets: vec![
                    Target::Param {
                        device: 0,
                        param: 1,
                    },
                    Target::Morph,
                    Target::Param {
                        device: 3,
                        param: 0,
                    },
                ],
            },
            ModulatorView {
                name: "Env 2".to_owned(),
                detail: "ADSR".to_owned(),
                shape: ModulatorShape::Envelope,
                targets: vec![Target::Macro(1)],
            },
        ],
        selected_modulator,
        channel: ChannelView {
            volume: 0.7,
            volume_default: 0.75,
            volume_display: "-4.5 dB".to_owned(),
            pan: param("Pan", 0.5),
            meter_db: [-12.0, -10.0],
        },
    }
}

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
            ended: false
        })]
    );
    let moved = h.frame(&[Event::PointerMoved(Point::new(at.x, at.y - 40.0))]);
    assert_eq!(
        moved.actions,
        vec![ChainAction::Edit(Edit {
            control,
            value: Some(0.5 + 40.0 / KNOB_DRAG_PIXELS),
            began: false,
            ended: false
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
            ended: true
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
