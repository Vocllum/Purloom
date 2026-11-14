use purloom_gfx::{Color, Command, Point, Rect, RibbonPoint};

use crate::layout::{column, inset, row, split_bottom, split_left, split_right, split_top, Size};
use crate::theme::{
    ACCENT_SELECTION, BORDER_SUBTLE, SPACE_2, SPACE_3, SURFACE_RAISED, TEXT_11, TEXT_12, TEXT_13,
    TEXT_DISABLED, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use crate::{Align, Fader, Knob, Material, Response, Ui, WidgetId};

const HEADER: f32 = 36.0;
const PANEL_HEADER: f32 = 32.0;
const KNOB_WIDTH: f32 = 64.0;
const KNOB_HEIGHT: f32 = 88.0;
const MODULATOR_LANE: f32 = 72.0;
const CHIP_WIDTH: f32 = 176.0;
const STRIP_WIDTH: f32 = 112.0;

#[derive(Clone, Debug, PartialEq)]
pub struct ParamView {
    pub label: String,
    pub value: f32,
    pub default: f32,
    pub bipolar: bool,
    pub modulation: Option<(f32, f32)>,
    pub display: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeviceView {
    pub name: String,
    pub kind: String,
    pub enabled: bool,
    pub columns: usize,
    pub params: Vec<ParamView>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModulatorShape {
    Sine,
    Envelope,
    Random,
    Steps,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Param { device: usize, param: usize },
    Macro(usize),
    Morph,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModulatorView {
    pub name: String,
    pub detail: String,
    pub shape: ModulatorShape,
    pub targets: Vec<Target>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ComponentView {
    pub name: String,
    pub variations: Vec<String>,
    pub selected: usize,
    pub morph: ParamView,
    pub macros: Vec<ParamView>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChannelView {
    pub volume: f32,
    pub volume_default: f32,
    pub volume_display: String,
    pub pan: ParamView,
    pub meter_db: [f32; 2],
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeviceChainView {
    pub track: String,
    pub color: Color,
    pub component: Option<ComponentView>,
    pub devices: Vec<DeviceView>,
    pub modulators: Vec<ModulatorView>,
    pub selected_modulator: Option<usize>,
    pub channel: ChannelView,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Param { device: usize, param: usize },
    Macro(usize),
    Morph,
    Pan,
    Volume,
}

/// One edit gesture on a continuous control; `began` opens an undo group, `ended` commits it and `cancelled` abandons it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Edit {
    pub control: Control,
    pub value: Option<f32>,
    pub began: bool,
    pub ended: bool,
    pub cancelled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ChainAction {
    Edit(Edit),
    SelectVariation(usize),
    ToggleDevice(usize),
    SelectModulator(usize),
}

/// Actions from this frame's input and where each interactive part was drawn.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChainOutput {
    pub actions: Vec<ChainAction>,
    pub controls: Vec<(Control, Rect)>,
    pub variations: Vec<Rect>,
    pub power_buttons: Vec<Rect>,
    pub modulators: Vec<Rect>,
}

impl Target {
    fn control(self) -> Control {
        match self {
            Self::Param { device, param } => Control::Param { device, param },
            Self::Macro(index) => Control::Macro(index),
            Self::Morph => Control::Morph,
        }
    }
}

fn base_id() -> WidgetId {
    WidgetId::new("device-chain")
}

fn control_id(control: Control) -> WidgetId {
    let base = base_id();
    match control {
        Control::Param { device, param } => base.child(1).child(device as u64).child(param as u64),
        Control::Macro(index) => base.child(2).child(index as u64),
        Control::Morph => base.child(3),
        Control::Pan => base.child(4),
        Control::Volume => base.child(5),
    }
}

fn record(output: &mut ChainOutput, control: Control, cell: Rect, response: Response) {
    output.controls.push((control, cell));
    let closed = response.drag_ended || response.drag_cancelled;
    if response.drag_started || closed || response.changed.is_some() {
        output.actions.push(ChainAction::Edit(Edit {
            control,
            value: response.changed,
            began: response.drag_started,
            ended: response.drag_ended,
            cancelled: response.drag_cancelled,
        }));
    }
}

fn below_header(rect: Rect) -> Rect {
    let (_, content) = split_top(rect, PANEL_HEADER);
    inset(content, SPACE_3, SPACE_3)
}

fn centered_knob(area: Rect) -> Rect {
    Rect::new(
        area.center().x - KNOB_WIDTH / 2.0,
        area.y,
        KNOB_WIDTH,
        KNOB_HEIGHT,
    )
}

fn knob_cells(area: Rect, count: usize, columns: usize) -> Vec<Rect> {
    let columns = columns.max(1);
    let rows = count.div_ceil(columns);
    column(area, &vec![Size::Fixed(KNOB_HEIGHT); rows], SPACE_2)
        .into_iter()
        .flat_map(|line| row(line, &vec![Size::Fixed(KNOB_WIDTH); columns], SPACE_2))
        .take(count)
        .collect()
}

fn grid_width(columns: usize) -> f32 {
    let columns = columns.max(1) as f32;
    columns * KNOB_WIDTH + (columns - 1.0) * SPACE_2
}

fn dial_inlet(cell: Rect) -> Point {
    let diameter = cell.width.min(cell.height - 2.0 * TEXT_11.line_height);
    let center = Point::new(cell.center().x.round(), (cell.y + diameter / 2.0).round());
    Point::new(center.x, center.y + diameter / 2.0 - 4.0)
}

impl Ui {
    pub fn device_chain(&mut self, rect: Rect, view: &DeviceChainView) -> ChainOutput {
        let mut output = ChainOutput::default();
        let (header, body) = split_top(rect, HEADER);
        self.chain_header(header, view);

        let body = inset(body, SPACE_3, SPACE_3);
        let (strip, body) = split_right(body, STRIP_WIDTH);
        let (lane, devices_area) = split_bottom(body, MODULATOR_LANE);
        let devices_area = Rect::new(
            devices_area.x,
            devices_area.y,
            devices_area.width - SPACE_3,
            devices_area.height - SPACE_3,
        );

        let mut widths = Vec::new();
        if view.component.is_some() {
            widths.push(Size::Fixed(grid_width(3) + 2.0 * SPACE_3));
        }
        widths.extend(
            view.devices
                .iter()
                .map(|device| Size::Fixed(grid_width(device.columns) + 2.0 * SPACE_3)),
        );
        let mut panels = row(devices_area, &widths, SPACE_3).into_iter();

        if let Some(component) = &view.component {
            let panel = panels.next().unwrap_or(devices_area);
            self.component_panel(panel, component, view.color, &mut output);
        }
        for (index, device) in view.devices.iter().enumerate() {
            let Some(panel) = panels.next() else { break };
            self.device_panel(panel, index, device, view.color, &mut output);
        }

        self.channel_strip(strip, &view.channel, view.color, &mut output);
        self.modulator_lane(lane, view, &mut output);

        let selected = view
            .selected_modulator
            .and_then(|index| Some((view.modulators.get(index)?, *output.modulators.get(index)?)));
        if let Some((modulator, chip)) = selected {
            let from = Point::new(chip.center().x, chip.y);
            for target in &modulator.targets {
                let drawn = output
                    .controls
                    .iter()
                    .find(|(control, _)| *control == target.control());
                if let Some((_, cell)) = drawn {
                    thread(self, from, dial_inlet(*cell), view.color);
                }
            }
        }
        output
    }

    fn chain_header(&mut self, rect: Rect, view: &DeviceChainView) {
        let scene = self.scene();
        scene.push(Command::Rect {
            rect,
            radius: 0.0,
            color: SURFACE_RAISED,
        });
        let (bottom, _) = split_bottom(rect, 1.0);
        scene.push(Command::Rect {
            rect: bottom,
            radius: 0.0,
            color: BORDER_SUBTLE,
        });
        let content = inset(rect, SPACE_3, 0.0);
        let (swatch, rest) = split_left(content, 3.0);
        self.scene().push(Command::Rect {
            rect: inset(swatch, 0.0, 10.0),
            radius: 1.5,
            color: view.color,
        });
        let (name, rest) = split_left(rest, 120.0);
        self.label(
            inset(name, SPACE_2, 0.0),
            &view.track,
            TEXT_13.medium(),
            TEXT_PRIMARY,
            Align::Start,
        );
        self.label(rest, "Device chain", TEXT_12, TEXT_MUTED, Align::Start);
    }

    fn panel_header(
        &mut self,
        rect: Rect,
        title: &str,
        kind: &str,
        power: Option<(WidgetId, bool)>,
    ) -> Option<(Rect, bool)> {
        let (header, _) = split_top(rect, PANEL_HEADER);
        let content = inset(header, SPACE_3, 0.0);
        let (button, content) = match power {
            Some((id, on)) => {
                let (dot, rest) = split_left(content, 16.0);
                let hit = Rect::new(dot.x - 4.0, dot.y + 4.0, 20.0, PANEL_HEADER - 8.0);
                let clicked = self.interact(id, hit).clicked;
                self.scene().push(Command::Circle {
                    center: Point::new(dot.x + 5.0, dot.center().y),
                    radius: 4.0,
                    color: if on { ACCENT_SELECTION } else { TEXT_DISABLED },
                });
                (Some((hit, clicked)), rest)
            }
            None => (None, content),
        };
        let kind_width = if kind.is_empty() {
            0.0
        } else {
            self.text().layout(kind, TEXT_11, None).width().ceil() + SPACE_2
        };
        let (kind_rect, title_rect) = split_right(content, kind_width.min(content.width / 2.0));
        self.label(
            title_rect,
            title,
            TEXT_13.medium(),
            TEXT_PRIMARY,
            Align::Start,
        );
        self.label(kind_rect, kind, TEXT_11, TEXT_MUTED, Align::End);
        self.scene().push(Command::Rect {
            rect: Rect::new(rect.x, rect.y + PANEL_HEADER, rect.width, 1.0),
            radius: 0.0,
            color: BORDER_SUBTLE,
        });
        button
    }

    fn param_knob(
        &mut self,
        cell: Rect,
        control: Control,
        param: &ParamView,
        color: Color,
        output: &mut ChainOutput,
    ) {
        let response = self.knob(
            control_id(control),
            cell,
            &Knob {
                label: &param.label,
                value: param.value,
                default: param.default,
                bipolar: param.bipolar,
                modulation: param.modulation,
                display: &param.display,
                color,
            },
        );
        record(output, control, cell, response);
    }

    fn component_panel(
        &mut self,
        rect: Rect,
        component: &ComponentView,
        color: Color,
        output: &mut ChainOutput,
    ) {
        self.panel(rect, Material::Base);
        self.panel_header(rect, &component.name, "Component", None);
        let (variation_row, rest) = split_top(below_header(rect), 24.0);
        let chips = row(
            variation_row,
            &vec![Size::Fill(1.0); component.variations.len()],
            4.0,
        );
        for (index, (chip, name)) in chips.into_iter().zip(&component.variations).enumerate() {
            let id = base_id().child(6).child(index as u64);
            output.variations.push(chip);
            if self
                .toggle(id, chip, name, index == component.selected)
                .clicked
            {
                output.actions.push(ChainAction::SelectVariation(index));
            }
        }
        let (_, rest) = split_top(rest, SPACE_2);
        let (morph_row, macro_area) = split_top(rest, KNOB_HEIGHT);
        self.param_knob(
            centered_knob(morph_row),
            Control::Morph,
            &component.morph,
            color,
            output,
        );
        let (_, macro_area) = split_top(macro_area, SPACE_2);
        for (index, (cell, param)) in knob_cells(macro_area, component.macros.len(), 3)
            .into_iter()
            .zip(&component.macros)
            .enumerate()
        {
            self.param_knob(cell, Control::Macro(index), param, color, output);
        }
    }

    fn device_panel(
        &mut self,
        rect: Rect,
        index: usize,
        device: &DeviceView,
        color: Color,
        output: &mut ChainOutput,
    ) {
        self.panel(rect, Material::Base);
        let power = base_id().child(7).child(index as u64);
        let header = self.panel_header(
            rect,
            &device.name,
            &device.kind,
            Some((power, device.enabled)),
        );
        if let Some((hit, clicked)) = header {
            output.power_buttons.push(hit);
            if clicked {
                output.actions.push(ChainAction::ToggleDevice(index));
            }
        }
        let content = below_header(rect);
        let tint = if device.enabled { color } else { TEXT_DISABLED };
        self.push_clip(content);
        for (param, (cell, view)) in knob_cells(content, device.params.len(), device.columns)
            .into_iter()
            .zip(&device.params)
            .enumerate()
        {
            let control = Control::Param {
                device: index,
                param,
            };
            self.param_knob(cell, control, view, tint, output);
        }
        self.pop_clip();
    }

    fn channel_strip(
        &mut self,
        rect: Rect,
        channel: &ChannelView,
        color: Color,
        output: &mut ChainOutput,
    ) {
        self.panel(rect, Material::Base);
        self.panel_header(rect, "Channel", "", None);
        let (pan_row, rest) = split_top(below_header(rect), KNOB_HEIGHT);
        self.param_knob(
            centered_knob(pan_row),
            Control::Pan,
            &channel.pan,
            color,
            output,
        );
        let (_, rest) = split_top(rest, SPACE_2);
        let (fader_area, meter_area) = split_left(rest, rest.width - 22.0);
        let response = self.fader(
            control_id(Control::Volume),
            fader_area,
            &Fader {
                value: channel.volume,
                default: channel.volume_default,
                display: &channel.volume_display,
                color,
            },
        );
        record(output, Control::Volume, fader_area, response);
        let meter = Rect::new(
            meter_area.x + 6.0,
            meter_area.y + 6.0,
            12.0,
            meter_area.height - TEXT_11.line_height - 16.0,
        );
        self.meter(meter, channel.meter_db);
    }

    fn modulator_lane(&mut self, rect: Rect, view: &DeviceChainView, output: &mut ChainOutput) {
        self.panel(
            Rect::new(rect.x, rect.y, rect.width - SPACE_3, rect.height),
            Material::Recessed,
        );
        let content = inset(rect, SPACE_2, SPACE_2);
        let (title, content) = split_left(content, 92.0);
        self.label(
            inset(title, SPACE_2, 0.0),
            "Modulators",
            TEXT_11.medium(),
            TEXT_MUTED,
            Align::Start,
        );
        let chips = row(
            content,
            &vec![Size::Fixed(CHIP_WIDTH); view.modulators.len()],
            SPACE_2,
        );
        for (index, (chip, modulator)) in chips.into_iter().zip(&view.modulators).enumerate() {
            let id = base_id().child(8).child(index as u64);
            output.modulators.push(chip);
            let interaction = self.interact(id, chip);
            if interaction.clicked {
                output.actions.push(ChainAction::SelectModulator(index));
            }
            let selected = view.selected_modulator == Some(index);
            self.panel(chip, Material::Raised);
            if selected || interaction.hovered {
                self.scene().push(Command::Outline {
                    rect: chip,
                    radius: 4.0,
                    width: if selected { 2.0 } else { 1.0 },
                    color: if selected { view.color } else { BORDER_SUBTLE },
                });
            }
            let inner = inset(chip, SPACE_2, 6.0);
            let (glyph, text) = split_left(inner, 44.0);
            let stroke = if selected { view.color } else { TEXT_SECONDARY };
            shape_glyph(self, inset(glyph, 2.0, 8.0), modulator.shape, stroke);
            let (name_row, detail_row) = split_top(inset(text, SPACE_2, 2.0), TEXT_12.line_height);
            self.label(
                name_row,
                &modulator.name,
                TEXT_12.medium(),
                TEXT_PRIMARY,
                Align::Start,
            );
            let detail = format!("{} \u{2192} {}", modulator.detail, modulator.targets.len());
            self.label(
                detail_row,
                &detail,
                TEXT_11.mono(),
                TEXT_SECONDARY,
                Align::Start,
            );
        }
    }
}

fn shape_glyph(ui: &mut Ui, rect: Rect, shape: ModulatorShape, color: Color) {
    let samples = 24;
    let points: Vec<Point> = (0..=samples)
        .map(|step| {
            let t = step as f32 / samples as f32;
            let level = match shape {
                ModulatorShape::Sine => 0.5 - 0.5 * (t * std::f32::consts::TAU).sin(),
                ModulatorShape::Envelope => {
                    if t < 0.15 {
                        1.0 - t / 0.15
                    } else if t < 0.4 {
                        0.35 * (t - 0.15) / 0.25
                    } else if t < 0.8 {
                        0.35
                    } else {
                        0.35 + 0.65 * (t - 0.8) / 0.2
                    }
                }
                ModulatorShape::Random => {
                    [0.3, 0.8, 0.1, 0.6, 0.45, 0.9][((t * 5.999) as usize).min(5)]
                }
                ModulatorShape::Steps => [0.7, 0.2, 0.5, 0.9][((t * 3.999) as usize).min(3)],
            };
            Point::new(rect.x + t * rect.width, rect.y + level * rect.height)
        })
        .collect();
    let scene = ui.scene();
    for pair in points.windows(2) {
        scene.push(Command::Line {
            from: pair[0],
            to: pair[1],
            width: 1.5,
            color,
        });
    }
}

fn thread(ui: &mut Ui, from: Point, to: Point, color: Color) {
    let lift = ((from.y - to.y) * 0.5).max(24.0);
    let (c1, c2) = (
        Point::new(from.x, from.y - lift),
        Point::new(to.x, to.y + lift),
    );
    let points: Vec<RibbonPoint> = (0..=32)
        .map(|step| {
            let t = step as f32 / 32.0;
            let u = 1.0 - t;
            let x = u * u * u * from.x
                + 3.0 * u * u * t * c1.x
                + 3.0 * u * t * t * c2.x
                + t * t * t * to.x;
            let y = u * u * u * from.y
                + 3.0 * u * u * t * c1.y
                + 3.0 * u * t * t * c2.y
                + t * t * t * to.y;
            RibbonPoint {
                at: Point::new(x, y),
                width: 1.5,
            }
        })
        .collect();
    let scene = ui.scene();
    scene.push(Command::Ribbon {
        points,
        color: color.with_alpha(0.55),
    });
    for (center, radius) in [(from, 3.0), (to, 2.5)] {
        scene.push(Command::Circle {
            center,
            radius,
            color,
        });
    }
}
