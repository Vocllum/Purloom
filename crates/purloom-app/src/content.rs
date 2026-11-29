use std::path::Path;

use purloom_core::{Command, Device, ModuleKind, ParamKey, Project, SUITE_KIND};
use purloom_devices::{Curve, Normalized, ParameterDefinition, Unit};
use purloom_engine::factory_def;
use purloom_gfx::{Rect, Scene};
use purloom_ui::views::{ChannelView, ComponentView, DeviceChainView, DeviceView, ParamView};
use purloom_ui::{frame_chunks, Event, Ui};

use crate::apply_chain_action;
use crate::device_params;
use crate::lifecycle::Generation;
use crate::studio::{Polled, Services};
use crate::window::WindowArgs;
use crate::workbench::{
    locate, open_workbench, opening_key_can_type, opening_pointer_event, track_color, Workbench,
    WorkbenchError,
};

const MAX_CHUNKS: usize = 16;
const ENTIRE_BATCH: usize = usize::MAX;

#[derive(Default)]
struct FrameInput {
    generation: Option<Generation>,
    stale_ime: bool,
    guarded: usize,
    routed: usize,
}

impl FrameInput {
    fn stale_for(&self, workbench: &Workbench) -> bool {
        self.generation != Some(workbench.studio().generation())
    }
}

pub enum Content {
    DeviceChain(Box<DeviceChainView>),
    Workbench(Box<Workbench>),
}

fn format_param_display(definition: &ParameterDefinition, normalized: f32) -> String {
    let spec = definition.spec();
    let Ok(level) = Normalized::new(normalized) else {
        return String::new();
    };
    let plain = spec.denormalize(level);
    if let Curve::Stepped { .. } = spec.curve() {
        return format!("{}", plain.round() as i64);
    }
    match definition.unit() {
        Unit::Hertz if plain >= 1_000.0 => format!("{:.2} kHz", plain / 1_000.0),
        Unit::Hertz => format!("{plain:.0} Hz"),
        Unit::Seconds if plain < 1.0 => format!("{:.0} ms", plain * 1_000.0),
        Unit::Seconds => format!("{plain:.2} s"),
        Unit::Decibels => format!("{plain:.1} dB"),
        Unit::Percent if spec.max() <= 1.0 => format!("{:.0} %", plain * 100.0),
        Unit::Percent => format!("{plain:.0} %"),
        Unit::Semitones => format!("{plain:+.1} st"),
        Unit::Bipolar => format!("{plain:+.2}"),
        Unit::Beats => format!("{plain:.2} beats"),
        Unit::Ratio | Unit::Unitless | Unit::Any => format!("{plain:.2}"),
    }
}

fn device_view_from_model(project: &Project, device: &Device) -> DeviceView {
    let registry = device_params::registry();
    let name = match &device.inner {
        Some(suite) => suite.name.clone(),
        None => {
            let short = device
                .kind
                .as_str()
                .strip_prefix("purloom.")
                .unwrap_or(device.kind.as_str());
            let mut chars = short.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect()
            })
        }
    };
    let kind = if device.inner.is_some() {
        "Suite".to_owned()
    } else {
        "Device".to_owned()
    };
    let mut params = Vec::new();
    if let Some(suite) = &device.inner {
        for exposed in &suite.exposed {
            let addr = purloom_core::Addr {
                device: device.id,
                key: exposed.key.clone(),
            };
            if let Some((leaf, val)) = device_params::resolve(project, &addr) {
                let leaf_dev = project.device(leaf.device);
                let def = leaf_dev.and_then(|d| {
                    registry
                        .module(d.kind.as_str(), d.module_version)
                        .and_then(|m| m.description.params.get(leaf.key.as_str()))
                });
                let value = val as f32;
                let default = def.map_or(value, |d| d.spec().default_normalized().value());
                let bipolar = def.is_some_and(|d| d.unit() == Unit::Bipolar);
                let display =
                    def.map_or_else(|| format!("{value:.2}"), |d| format_param_display(d, value));
                params.push(ParamView {
                    label: exposed.name.clone(),
                    value,
                    default,
                    bipolar,
                    modulation: None,
                    display,
                });
            }
        }
    } else if let Some(module) = registry.module(device.kind.as_str(), device.module_version) {
        for def in module.description.params.definitions() {
            let default = def.spec().default_normalized().value();
            let value = ParamKey::new(def.id().as_str())
                .ok()
                .and_then(|key| device.params.get(&key).copied())
                .map_or(default, |v| v as f32);
            params.push(ParamView {
                label: def.name().to_owned(),
                value,
                default,
                bipolar: def.unit() == Unit::Bipolar,
                modulation: None,
                display: format_param_display(def, value),
            });
        }
    }
    let columns = (params.len().div_ceil(2)).clamp(2, 4);
    DeviceView {
        name,
        kind,
        enabled: device.enabled,
        columns,
        params,
    }
}

fn project_to_device_chain_view(project: &Project) -> DeviceChainView {
    let track = project.tracks().first();
    let track_name = track.map_or_else(|| "Track 1".to_owned(), |t| t.name.clone());
    let color = track.map_or_else(
        || purloom_ui::theme::TRACK_INSTRUMENTS,
        |t| track_color(t.id),
    );
    let devices: Vec<DeviceView> = track
        .map(|t| {
            t.devices
                .iter()
                .map(|device| device_view_from_model(project, device))
                .collect()
        })
        .unwrap_or_default();
    let macros: Vec<ParamView> = devices
        .iter()
        .flat_map(|dev| dev.params.iter().cloned())
        .take(6)
        .collect();
    let component = Some(ComponentView {
        name: track_name.clone(),
        variations: ["A", "B", "C", "D"].map(str::to_owned).to_vec(),
        selected: 0,
        morph: ParamView {
            label: "Morph".to_owned(),
            value: 0.0,
            default: 0.0,
            bipolar: false,
            modulation: None,
            display: "A 0%".to_owned(),
        },
        macros,
    });
    let gain = track.map_or(1.0, |t| t.mix.gain);
    let pan = track.map_or(0.0, |t| t.mix.pan);
    let volume_db = if gain > 1.0e-6 {
        format!("{:.1} dB", 20.0 * gain.log10())
    } else {
        "-inf dB".to_owned()
    };
    let pan_display = if pan.abs() < 0.01 {
        "C".to_owned()
    } else if pan < 0.0 {
        format!("{:.0}L", -pan * 100.0)
    } else {
        format!("{:.0}R", pan * 100.0)
    };
    DeviceChainView {
        track: track_name,
        color,
        component,
        devices,
        modulators: Vec::new(),
        selected_modulator: None,
        channel: ChannelView {
            volume: gain.clamp(0.0, 1.0),
            volume_default: 0.75,
            volume_display: volume_db,
            pan: ParamView {
                label: "Pan".to_owned(),
                value: ((pan + 1.0) * 0.5).clamp(0.0, 1.0),
                default: 0.5,
                bipolar: true,
                modulation: None,
                display: pan_display,
            },
            meter_db: [-90.0, -90.0],
        },
    }
}

fn data_driven_device_chain(folder: Option<&Path>) -> Result<DeviceChainView, WorkbenchError> {
    if let Some(folder) = folder {
        locate(folder)?;
        let workbench = open_workbench(folder)?;
        return Ok(project_to_device_chain_view(workbench.project()));
    }
    let mut project = Project::new();
    let track = project
        .add_track("Instrument 1".to_owned())
        .expect("fresh project accepts track");
    if let Some(Ok(def)) = factory_def("basic_synth", 1) {
        if let Ok(kind) = ModuleKind::new(SUITE_KIND) {
            let _ = project.apply(Command::AddSuiteDevice {
                track,
                position: 0,
                kind,
                module_version: def.suite_version,
                params: Default::default(),
                inner: def.suite,
            });
        }
    }
    if let Ok(kind) = ModuleKind::new("purloom.gain") {
        let position = project
            .tracks()
            .first()
            .map_or(0, |found| found.devices.len());
        let _ = project.apply(Command::AddDevice {
            track,
            position,
            kind,
            module_version: 1,
            enabled: true,
            params: Default::default(),
        });
    }
    Ok(project_to_device_chain_view(&project))
}

pub fn open_content(args: &WindowArgs) -> Result<Content, WorkbenchError> {
    open_content_with(args, Services::headless)
}

pub(crate) fn open_content_with(
    args: &WindowArgs,
    services: impl FnOnce() -> Services,
) -> Result<Content, WorkbenchError> {
    if args.device_chain {
        return Ok(Content::DeviceChain(Box::new(data_driven_device_chain(
            args.folder.as_deref(),
        )?)));
    }
    let mut workbench = Workbench::blank(services());
    if let Some(folder) = &args.folder {
        locate(folder)?;
        workbench.open_in_background(folder.clone());
    }
    Ok(Content::Workbench(Box::new(workbench)))
}

impl Content {
    pub fn title(&self) -> String {
        match self {
            Self::DeviceChain(_) => crate::workbench::window_title(None),
            Self::Workbench(workbench) => workbench.title(),
        }
    }

    pub fn loading(&self) -> bool {
        matches!(self, Self::Workbench(workbench)
            if workbench.pending_waveforms() > 0 || workbench.studio().wants_frame())
    }

    pub fn wants_frame(&self) -> bool {
        self.loading() || matches!(self, Self::Workbench(workbench) if workbench.animating())
    }

    pub fn poll(&mut self, now: f64) -> Polled {
        match self {
            Self::DeviceChain(_) => Polled::default(),
            Self::Workbench(workbench) => workbench.poll(now),
        }
    }

    pub fn close_requested(&mut self) -> bool {
        match self {
            Self::DeviceChain(_) => true,
            Self::Workbench(workbench) => workbench.request_close(),
        }
    }

    pub fn draw(&mut self, ui: &mut Ui, area: Rect, events: &[Event]) {
        self.paint(ui, area, events);
    }

    fn paint(&mut self, ui: &mut Ui, area: Rect, events: &[Event]) -> bool {
        match self {
            Self::DeviceChain(view) => {
                let output = ui.device_chain(area, view);
                let changed = !output.actions.is_empty();
                for action in output.actions {
                    apply_chain_action(view, action);
                }
                changed
            }
            Self::Workbench(workbench) => workbench.frame(ui, area, events).changed,
        }
    }

    fn command_bar_key(&self, event: &Event, input: &FrameInput) -> bool {
        matches!(self, Self::Workbench(workbench)
            if !input.stale_for(workbench) && workbench.is_command_bar_shortcut(event))
    }

    fn paint_frame(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        size: (u32, u32),
        now: f64,
        events: &[Event],
        input: &mut FrameInput,
    ) -> (Scene, bool) {
        let mut open = false;
        if let Self::Workbench(workbench) = self {
            workbench.sync_ui_theme(ui);
            if let Some(opening) = workbench.prepare_input_frame(ui, area) {
                input.stale_ime = true;
                input.guarded = if opening { ENTIRE_BATCH } else { 0 };
            }
            open = workbench.command_bar_open();
        }
        let first = input.routed;
        input.routed += events.len();
        let filtered;
        let events: &[Event] = if input.stale_ime || (open && first < input.guarded) {
            filtered = events
                .iter()
                .enumerate()
                .filter(|(index, event)| {
                    !((input.stale_ime && matches!(event, Event::Ime(_)))
                        || (open && first + index < input.guarded && opening_pointer_event(event)))
                })
                .map(|(_, event)| event.clone())
                .collect::<Vec<_>>();
            &filtered
        } else {
            events
        };
        let kept;
        let events: &[Event] = match self {
            Self::Workbench(workbench) if input.stale_for(workbench) => {
                kept = workbench.discard_frame_input(events);
                &kept
            }
            _ => events,
        };
        ui.begin_frame(size.0, size.1, now, events);
        let changed = self.paint(ui, area, events);
        (ui.end_frame(), changed)
    }

    fn settle_tool_change(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        size: (u32, u32),
        now: f64,
        input: &mut FrameInput,
    ) {
        let pending = match self {
            Self::Workbench(workbench) => workbench.tool_change_pending(),
            Self::DeviceChain(_) => false,
        };
        if pending {
            let _ = self.paint_frame(ui, area, size, now, &[], input);
        }
    }

    pub fn frame(
        &mut self,
        ui: &mut Ui,
        size: (u32, u32),
        scale: f32,
        now: f64,
        events: &[Event],
    ) -> Scene {
        ui.set_scale(scale);
        let area = Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32);
        let (queued, guarded, generation) = match self {
            Self::Workbench(workbench) => {
                if workbench.take_drop_capture() {
                    ui.cancel_capture();
                }
                let queued = workbench.take_backlog();
                let guarded = workbench.take_backlog_guard().min(queued.len());
                (queued, guarded, Some(workbench.studio().generation()))
            }
            Self::DeviceChain(_) => (Vec::new(), 0, None),
        };
        let all: Vec<Event> = queued.into_iter().chain(events.iter().cloned()).collect();
        let (chunks, rest) = match self {
            Self::Workbench(_) => frame_chunks(&all, MAX_CHUNKS),
            Self::DeviceChain(_) => (vec![&all[..]], &[][..]),
        };
        if let Self::Workbench(workbench) = self {
            workbench.keep_backlog(rest.to_vec());
        }
        let mut input = FrameInput {
            generation,
            guarded,
            ..FrameInput::default()
        };
        let mut paired_text = false;
        let mut frame = None;
        for mut chunk in chunks {
            if std::mem::take(&mut paired_text) && matches!(chunk.first(), Some(Event::Text(_))) {
                chunk = &chunk[1..];
                input.routed += 1;
            }
            self.settle_tool_change(ui, area, size, now, &mut input);
            if let Some((key, prefix)) = chunk
                .split_last()
                .filter(|(key, _)| self.command_bar_key(key, &input))
            {
                let closing =
                    matches!(self, Self::Workbench(workbench) if workbench.command_bar_closing());
                if !prefix.is_empty() || closing {
                    let _ = self.paint_frame(ui, area, size, now, prefix, &mut input);
                    chunk = std::slice::from_ref(key);
                }
                if self.command_bar_key(key, &input) {
                    self.settle_tool_change(ui, area, size, now, &mut input);
                    if let Self::Workbench(workbench) = self {
                        workbench.open_command_bar();
                    }
                    paired_text = opening_key_can_type(key);
                    frame = None;
                    input.routed += 1;
                    continue;
                }
            }
            frame = Some(self.paint_frame(ui, area, size, now, chunk, &mut input));
            if let Self::Workbench(workbench) = self {
                paired_text = workbench.take_command_bar_text_pair();
            }
        }
        if paired_text {
            if let Self::Workbench(workbench) = self {
                workbench.consume_command_bar_text();
            }
        }
        let (drawn, changed) =
            frame.unwrap_or_else(|| self.paint_frame(ui, area, size, now, &[], &mut input));
        let scene = if changed {
            self.paint_frame(ui, area, size, now, &[], &mut input).0
        } else {
            drawn
        };
        if let Self::Workbench(workbench) = self {
            workbench.guard_backlog(input.guarded.saturating_sub(input.routed));
        }
        scene
    }
}
