use purloom_core::{Addr, Command, Device, DeviceId, ParamKey, Project, TrackId};
use purloom_devices::{Curve, Normalized, ParameterDefinition, Unit};
use purloom_ui::views::{ChipView, ControlPhase, ControlView, DeviceAction};

use super::names::display_text;
use crate::editor::Applied;
use crate::studio::Studio;

const NO_TRACK: &str = "Select a track to see its devices";
const NO_DEVICES: &str = "This track has no devices yet. Choose one in the browser and insert it.";

pub(super) struct Devices {
    pub(super) active: Option<DeviceId>,
    gesture: Option<Addr>,
}

pub(super) struct Shown {
    pub(super) chain: Vec<ChipView>,
    pub(super) name: String,
    pub(super) enabled: bool,
    pub(super) position: (usize, usize),
    pub(super) controls: Vec<ControlView>,
    pub(super) presets: Vec<String>,
    pub(super) empty: Option<String>,
}

pub(super) fn device_name(device: &Device) -> String {
    match &device.inner {
        Some(suite) => display_text(&suite.name),
        None => {
            let kind = device.kind.as_str();
            let short = kind.strip_prefix("purloom.").unwrap_or(kind);
            let mut letters = short.chars();
            letters.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(letters).collect()
            })
        }
    }
}

fn unit_text(definition: &ParameterDefinition, normalized: f64) -> String {
    let spec = definition.spec();
    let Ok(level) = Normalized::new(normalized as f32) else {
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

fn definition_of(studio: &Studio, leaf: &Addr) -> Option<&'static ParameterDefinition> {
    let device = studio.project().device(leaf.device)?;
    let module = studio.graph_module(device.kind.as_str(), device.module_version)?;
    module.params.get(leaf.key.as_str())
}

pub(super) fn control_view(studio: &Studio, addr: &Addr, label: &str) -> ControlView {
    let value = studio.device_param_value(addr);
    let leaf = studio.project().resolve(addr);
    let definition = leaf.as_ref().and_then(|leaf| definition_of(studio, leaf));
    let default = definition.map_or(0.0, |found| found.spec().default_normalized().value());
    let display = match (definition, value) {
        (Some(found), Some(value)) => unit_text(found, value),
        _ => String::new(),
    };
    ControlView {
        label: display_text(label),
        value: value.unwrap_or(0.0) as f32,
        default,
        display,
        bipolar: definition.is_some_and(|found| found.unit() == Unit::Bipolar),
        available: value.is_some() && definition.is_some(),
    }
}

fn panel_addrs(device: &Device) -> Vec<(Option<Addr>, String)> {
    let Some(suite) = &device.inner else {
        return Vec::new();
    };
    let exposed_addr = |key: &ParamKey| Addr {
        device: device.id,
        key: key.clone(),
    };
    let Some(panel) = suite.panels.first() else {
        return suite
            .exposed
            .iter()
            .map(|exposed| (Some(exposed_addr(&exposed.key)), exposed.name.clone()))
            .collect();
    };
    panel
        .bindings
        .iter()
        .map(|binding| {
            let found = suite
                .exposed
                .iter()
                .find(|exposed| exposed.key == binding.exposed);
            match found {
                Some(exposed) => (Some(exposed_addr(&exposed.key)), exposed.name.clone()),
                None => (None, binding.control.clone()),
            }
        })
        .collect()
}

pub(super) fn control_addrs(studio: &Studio, device: &Device) -> Vec<(Option<Addr>, String)> {
    if device.inner.is_some() {
        return panel_addrs(device);
    }
    let Some(module) = studio.graph_module(device.kind.as_str(), device.module_version) else {
        return Vec::new();
    };
    module
        .params
        .definitions()
        .iter()
        .filter_map(|definition| {
            let key = ParamKey::new(definition.id().as_str()).ok()?;
            let addr = Addr {
                device: device.id,
                key,
            };
            Some((Some(addr), definition.name().to_owned()))
        })
        .collect()
}

fn empty(text: &str) -> Shown {
    Shown {
        chain: Vec::new(),
        name: String::new(),
        enabled: true,
        position: (0, 0),
        controls: Vec::new(),
        presets: Vec::new(),
        empty: Some(text.to_owned()),
    }
}

impl Devices {
    pub(super) fn new() -> Self {
        Self {
            active: None,
            gesture: None,
        }
    }

    pub(super) fn reset(&mut self) {
        self.active = None;
        self.gesture = None;
    }

    pub(super) fn active_index(&self, project: &Project, track: TrackId) -> Option<usize> {
        let devices = &project.tracks().iter().find(|t| t.id == track)?.devices;
        let wanted = self.active?;
        devices.iter().position(|device| device.id == wanted)
    }

    pub(super) fn shown(&mut self, studio: &Studio, track: Option<TrackId>) -> Shown {
        let Some(track) = track else {
            return empty(NO_TRACK);
        };
        let project = studio.project();
        let Some(found) = project
            .tracks()
            .iter()
            .find(|candidate| candidate.id == track)
        else {
            return empty(NO_TRACK);
        };
        if found.devices.is_empty() {
            self.active = None;
            return empty(NO_DEVICES);
        }
        let index = self
            .active_index(project, track)
            .unwrap_or_default()
            .min(found.devices.len() - 1);
        let device = &found.devices[index];
        self.active = Some(device.id);
        let chain = found
            .devices
            .iter()
            .enumerate()
            .map(|(position, other)| ChipView {
                name: device_name(other),
                enabled: other.enabled,
                selected: position == index,
            })
            .collect();
        let controls = control_addrs(studio, device)
            .into_iter()
            .map(|(addr, label)| match addr {
                Some(addr) => control_view(studio, &addr, &label),
                None => ControlView {
                    label: display_text(&label),
                    value: 0.0,
                    default: 0.0,
                    display: String::new(),
                    bipolar: false,
                    available: false,
                },
            })
            .collect();
        let presets = device.inner.as_ref().map_or_else(Vec::new, |suite| {
            suite
                .presets
                .iter()
                .map(|preset| display_text(&preset.name))
                .collect()
        });
        Shown {
            chain,
            name: device_name(device),
            enabled: device.enabled,
            position: (index, found.devices.len()),
            controls,
            presets,
            empty: None,
        }
    }

    pub(super) fn act(
        &mut self,
        studio: &mut Studio,
        track: Option<TrackId>,
        action: DeviceAction,
    ) -> Applied {
        let Some(track) = track else {
            return Applied::default();
        };
        let project = studio.project();
        let Some(found) = project
            .tracks()
            .iter()
            .find(|candidate| candidate.id == track)
        else {
            return Applied::default();
        };
        let index = self.active_index(project, track).unwrap_or_default();
        let Some(device) = found.devices.get(index) else {
            return Applied::default();
        };
        let id = device.id;
        match action {
            DeviceAction::Select(position) => {
                if let Some(chosen) = found.devices.get(position) {
                    self.active = Some(chosen.id);
                    self.gesture = None;
                }
                Applied::default()
            }
            DeviceAction::Bypass => studio.commit(Command::SetDeviceEnabled {
                id,
                enabled: !device.enabled,
            }),
            DeviceAction::Duplicate => {
                let applied = studio.commit(Command::DuplicateDevice {
                    id,
                    track,
                    position: index + 1,
                    with_lanes: false,
                });
                if let Some(created) = applied.changes.created.first().filter(|_| applied.changed) {
                    self.active = Some(DeviceId(*created));
                }
                applied
            }
            DeviceAction::Remove => {
                self.active = None;
                studio.commit(Command::RemoveDevice { id })
            }
            DeviceAction::MoveLeft | DeviceAction::MoveRight => {
                let position = if action == DeviceAction::MoveLeft {
                    index.saturating_sub(1)
                } else {
                    index + 1
                };
                studio.commit(Command::MoveDevice {
                    id,
                    track,
                    position,
                })
            }
            DeviceAction::Preset(position) => {
                let preset = device
                    .inner
                    .as_ref()
                    .and_then(|suite| suite.presets.get(position))
                    .map(|preset| preset.id);
                let Some(preset) = preset else {
                    return Applied::default();
                };
                match studio.project().preset_commands(id, preset) {
                    Ok(command) => studio.commit(command),
                    Err(error) => Applied::failed(&error),
                }
            }
            DeviceAction::Param {
                control,
                phase,
                value,
            } => {
                let addrs = control_addrs(studio, device);
                self.param(
                    studio,
                    addrs.get(control).and_then(|(a, _)| a.clone()),
                    phase,
                    value,
                )
            }
        }
    }

    fn param(
        &mut self,
        studio: &mut Studio,
        addr: Option<Addr>,
        phase: ControlPhase,
        value: f32,
    ) -> Applied {
        let value = f64::from(value).clamp(0.0, 1.0);
        match phase {
            ControlPhase::Begin | ControlPhase::Instant => {
                let Some(addr) = addr else {
                    return Applied::default();
                };
                if phase == ControlPhase::Begin {
                    self.gesture = Some(addr.clone());
                }
                studio.edit_device_param(addr, phase, value)
            }
            ControlPhase::Update | ControlPhase::End | ControlPhase::Cancel => {
                let Some(held) = self.gesture.clone() else {
                    return Applied::default();
                };
                if phase != ControlPhase::Update {
                    self.gesture = None;
                }
                studio.edit_device_param(held, phase, value)
            }
        }
    }
}
