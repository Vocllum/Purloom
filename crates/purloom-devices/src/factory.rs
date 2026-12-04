use std::collections::BTreeMap;

use crate::catalog::FactoryPresetSummary;
use crate::{Curve, ParameterDefinition, ParameterError, ParameterId, ParameterSpec, Unit};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Template {
    pub kind: &'static str,
    pub version: u32,
    pub json: &'static str,
}

pub const DRUM_KIT_KIND: &str = "purloom.drum-kit";
pub const FX_LAYER_KIND: &str = "purloom.fx-layer";
pub const INSTRUMENT_LAYER_KIND: &str = "purloom.instrument-layer";
pub const FX_SELECTOR_KIND: &str = "purloom.fx-selector";
pub const NOTE_FX_KIND: &str = "purloom.note-fx";
pub const LFO_KIND: &str = "purloom.lfo";
pub const FOLLOWER_KIND: &str = "purloom.follower";
pub const MACRO_KIND: &str = "purloom.macro";
pub const STEP_KIND: &str = "purloom.step";
pub const RANDOM_KIND: &str = "purloom.random";

pub const TEMPLATES: &[Template] = &[
    Template {
        kind: "purloom.basic-synth",
        version: 1,
        json: include_str!("../factory/basic-synth-1.json"),
    },
    Template {
        kind: "purloom.gain-effect",
        version: 1,
        json: include_str!("../factory/gain-1.json"),
    },
    Template {
        kind: "purloom.peak-eq",
        version: 1,
        json: include_str!("../factory/peak-eq-1.json"),
    },
    Template {
        kind: DRUM_KIT_KIND,
        version: 1,
        json: include_str!("../factory/drum-kit-1.json"),
    },
    Template {
        kind: "purloom.mod-matrix-voice",
        version: 1,
        json: include_str!("../factory/mod-matrix-voice-1.json"),
    },
    Template {
        kind: "purloom.feedback-echo",
        version: 1,
        json: include_str!("../factory/feedback-echo-1.json"),
    },
    Template {
        kind: "purloom.audio-rate-fm",
        version: 1,
        json: include_str!("../factory/audio-rate-fm-1.json"),
    },
    Template {
        kind: "purloom.reverb",
        version: 1,
        json: include_str!("../factory/reverb-1.json"),
    },
    Template {
        kind: "purloom.delay",
        version: 1,
        json: include_str!("../factory/delay-1.json"),
    },
    Template {
        kind: "purloom.compressor",
        version: 1,
        json: include_str!("../factory/compressor-1.json"),
    },
    Template {
        kind: "purloom.chorus",
        version: 1,
        json: include_str!("../factory/chorus-1.json"),
    },
    Template {
        kind: "purloom.wavetable-synth",
        version: 1,
        json: include_str!("../factory/wavetable-synth-1.json"),
    },
    Template {
        kind: "purloom.fm-synth",
        version: 1,
        json: include_str!("../factory/fm-synth-1.json"),
    },
    Template {
        kind: "purloom.drum-machine",
        version: 1,
        json: include_str!("../factory/drum-machine-1.json"),
    },
];

/// Container rack device suite templates (kept separate from `TEMPLATES` to preserve
/// existing 14-item factory catalog stability contracts).
pub const CONTAINER_TEMPLATES: &[Template] = &[
    Template {
        kind: FX_LAYER_KIND,
        version: 1,
        json: include_str!("../factory/fx-layer-1.json"),
    },
    Template {
        kind: INSTRUMENT_LAYER_KIND,
        version: 1,
        json: include_str!("../factory/instrument-layer-1.json"),
    },
    Template {
        kind: FX_SELECTOR_KIND,
        version: 1,
        json: include_str!("../factory/fx-selector-1.json"),
    },
    Template {
        kind: NOTE_FX_KIND,
        version: 1,
        json: include_str!("../factory/note-fx-1.json"),
    },
];

/// Core modulator device suite templates wrapping the registered `purloom.*` modulator modules.
pub const MODULATOR_TEMPLATES: &[Template] = &[
    Template {
        kind: LFO_KIND,
        version: 1,
        json: include_str!("../factory/lfo-1.json"),
    },
    Template {
        kind: FOLLOWER_KIND,
        version: 1,
        json: include_str!("../factory/follower-1.json"),
    },
    Template {
        kind: MACRO_KIND,
        version: 1,
        json: include_str!("../factory/macro-1.json"),
    },
    Template {
        kind: STEP_KIND,
        version: 1,
        json: include_str!("../factory/step-1.json"),
    },
    Template {
        kind: RANDOM_KIND,
        version: 1,
        json: include_str!("../factory/random-1.json"),
    },
];

/// Iterates over all factory templates across instruments/effects, containers, and modulators.
pub fn all_templates() -> impl Iterator<Item = &'static Template> {
    TEMPLATES
        .iter()
        .chain(CONTAINER_TEMPLATES.iter())
        .chain(MODULATOR_TEMPLATES.iter())
}

/// Returns the container rack templates (`FX Layer`, `Instrument Layer`, `FX Selector`, `Note FX`).
pub fn container_templates() -> &'static [Template] {
    CONTAINER_TEMPLATES
}

/// Returns the modulator templates (`LFO`, `Envelope Follower`, `Macro`, `Step Sequencer`, `Random`).
pub fn modulator_templates() -> &'static [Template] {
    MODULATOR_TEMPLATES
}

/// Looks up any factory template (`TEMPLATES`, `CONTAINER_TEMPLATES`, `MODULATOR_TEMPLATES`) by device kind.
pub fn template_for_kind(kind: &str) -> Option<&'static Template> {
    all_templates().find(|template| template.kind == kind)
}

/// Rich parameter schema metadata for factory container and modulator devices.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FactoryParamMeta {
    pub device_kind: &'static str,
    pub key: &'static str,
    pub name: &'static str,
    pub unit: Unit,
    pub min: f32,
    pub max: f32,
    pub default_actual: f32,
    pub default_norm: f32,
    pub curve: Curve,
    pub modulatable: bool,
}

impl FactoryParamMeta {
    /// Builds a validated `ParameterSpec` from this factory parameter metadata.
    pub fn to_parameter_spec(&self) -> Result<ParameterSpec, ParameterError> {
        ParameterSpec::new(
            self.min,
            self.max,
            self.default_actual,
            self.curve,
            self.modulatable,
        )
    }

    /// Builds a validated `ParameterDefinition` from this factory parameter metadata.
    pub fn to_parameter_definition(&self) -> Result<ParameterDefinition, ParameterError> {
        let id = ParameterId::new(self.key)?;
        let spec = self.to_parameter_spec()?;
        ParameterDefinition::new(id, self.name, self.unit, spec)
    }
}

pub const CONTAINER_PARAM_META: &[FactoryParamMeta] = &[
    // FX Layer (`purloom.fx-layer`)
    FactoryParamMeta {
        device_kind: FX_LAYER_KIND,
        key: "dry_gain",
        name: "Dry Gain",
        unit: Unit::Decibels,
        min: -120.0,
        max: 24.0,
        default_actual: 0.0,
        default_norm: 0.833_333_3,
        curve: Curve::Linear,
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: FX_LAYER_KIND,
        key: "layer_a_gain",
        name: "Layer A Gain",
        unit: Unit::Decibels,
        min: -120.0,
        max: 24.0,
        default_actual: 0.0,
        default_norm: 0.833_333_3,
        curve: Curve::Linear,
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: FX_LAYER_KIND,
        key: "layer_b_gain",
        name: "Layer B Gain",
        unit: Unit::Decibels,
        min: -120.0,
        max: 24.0,
        default_actual: -12.0,
        default_norm: 0.75,
        curve: Curve::Linear,
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: FX_LAYER_KIND,
        key: "layer_a_freq",
        name: "Layer A Freq",
        unit: Unit::Hertz,
        min: 20.0,
        max: 20_000.0,
        default_actual: 1_000.0,
        default_norm: 0.566_323_34,
        curve: Curve::Exponential,
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: FX_LAYER_KIND,
        key: "layer_b_mix",
        name: "Layer B Mix",
        unit: Unit::Ratio,
        min: 0.0,
        max: 1.0,
        default_actual: 0.5,
        default_norm: 0.5,
        curve: Curve::Linear,
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: FX_LAYER_KIND,
        key: "mix",
        name: "Wet Mix",
        unit: Unit::Ratio,
        min: 0.0,
        max: 1.0,
        default_actual: 0.5,
        default_norm: 0.5,
        curve: Curve::Linear,
        modulatable: true,
    },
    // Instrument Layer (`purloom.instrument-layer`)
    FactoryParamMeta {
        device_kind: INSTRUMENT_LAYER_KIND,
        key: "layer1_gain",
        name: "Layer 1 Gain",
        unit: Unit::Decibels,
        min: -120.0,
        max: 24.0,
        default_actual: 0.0,
        default_norm: 0.833_333_3,
        curve: Curve::Linear,
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: INSTRUMENT_LAYER_KIND,
        key: "layer2_gain",
        name: "Layer 2 Gain",
        unit: Unit::Decibels,
        min: -120.0,
        max: 24.0,
        default_actual: -12.0,
        default_norm: 0.75,
        curve: Curve::Linear,
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: INSTRUMENT_LAYER_KIND,
        key: "layer1_cutoff",
        name: "Layer 1 Cutoff",
        unit: Unit::Hertz,
        min: 20.0,
        max: 20_000.0,
        default_actual: 1_000.0,
        default_norm: 0.566_323_34,
        curve: Curve::Exponential,
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: INSTRUMENT_LAYER_KIND,
        key: "layer2_morph",
        name: "Layer 2 Morph",
        unit: Unit::Unitless,
        min: 0.0,
        max: 1.0,
        default_actual: 0.35,
        default_norm: 0.35,
        curve: Curve::Linear,
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: INSTRUMENT_LAYER_KIND,
        key: "layer1_low_key",
        name: "Layer 1 Low",
        unit: Unit::Unitless,
        min: 0.0,
        max: 127.0,
        default_actual: 0.0,
        default_norm: 0.0,
        curve: Curve::Stepped { levels: 128 },
        modulatable: false,
    },
    FactoryParamMeta {
        device_kind: INSTRUMENT_LAYER_KIND,
        key: "layer1_high_key",
        name: "Layer 1 High",
        unit: Unit::Unitless,
        min: 0.0,
        max: 127.0,
        default_actual: 127.0,
        default_norm: 1.0,
        curve: Curve::Stepped { levels: 128 },
        modulatable: false,
    },
    FactoryParamMeta {
        device_kind: INSTRUMENT_LAYER_KIND,
        key: "layer2_low_key",
        name: "Layer 2 Low",
        unit: Unit::Unitless,
        min: 0.0,
        max: 127.0,
        default_actual: 0.0,
        default_norm: 0.0,
        curve: Curve::Stepped { levels: 128 },
        modulatable: false,
    },
    FactoryParamMeta {
        device_kind: INSTRUMENT_LAYER_KIND,
        key: "layer2_high_key",
        name: "Layer 2 High",
        unit: Unit::Unitless,
        min: 0.0,
        max: 127.0,
        default_actual: 127.0,
        default_norm: 1.0,
        curve: Curve::Stepped { levels: 128 },
        modulatable: false,
    },
    // FX Selector (`purloom.fx-selector`)
    FactoryParamMeta {
        device_kind: FX_SELECTOR_KIND,
        key: "index",
        name: "Index",
        unit: Unit::Unitless,
        min: 0.0,
        max: 1.0,
        default_actual: 0.0,
        default_norm: 0.0,
        curve: Curve::Linear,
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: FX_SELECTOR_KIND,
        key: "chain1_gain",
        name: "Chain 1 Gain",
        unit: Unit::Decibels,
        min: -24.0,
        max: 24.0,
        default_actual: 0.0,
        default_norm: 0.5,
        curve: Curve::Linear,
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: FX_SELECTOR_KIND,
        key: "chain2_mix",
        name: "Chain 2 Mix",
        unit: Unit::Ratio,
        min: 0.0,
        max: 1.0,
        default_actual: 0.5,
        default_norm: 0.5,
        curve: Curve::Linear,
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: FX_SELECTOR_KIND,
        key: "chain3_mix",
        name: "Chain 3 Mix",
        unit: Unit::Ratio,
        min: 0.0,
        max: 1.0,
        default_actual: 0.35,
        default_norm: 0.35,
        curve: Curve::Linear,
        modulatable: true,
    },
    // Note FX (`purloom.note-fx`)
    FactoryParamMeta {
        device_kind: NOTE_FX_KIND,
        key: "low",
        name: "Low Key",
        unit: Unit::Unitless,
        min: 0.0,
        max: 127.0,
        default_actual: 0.0,
        default_norm: 0.0,
        curve: Curve::Stepped { levels: 128 },
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: NOTE_FX_KIND,
        key: "high",
        name: "High Key",
        unit: Unit::Unitless,
        min: 0.0,
        max: 127.0,
        default_actual: 127.0,
        default_norm: 1.0,
        curve: Curve::Stepped { levels: 128 },
        modulatable: true,
    },
];

pub const MODULATOR_PARAM_META: &[FactoryParamMeta] = &[
    // LFO (`purloom.lfo`)
    FactoryParamMeta {
        device_kind: LFO_KIND,
        key: "rate",
        name: "Rate",
        unit: Unit::Hertz,
        min: 0.01,
        max: 50.0,
        default_actual: 1.0,
        default_norm: 0.540_691_1,
        curve: Curve::Exponential,
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: LFO_KIND,
        key: "sync",
        name: "Tempo Sync",
        unit: Unit::Unitless,
        min: 0.0,
        max: 1.0,
        default_actual: 0.0,
        default_norm: 0.0,
        curve: Curve::Stepped { levels: 2 },
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: LFO_KIND,
        key: "beats",
        name: "Cycle Length",
        unit: Unit::Beats,
        min: 0.0625,
        max: 64.0,
        default_actual: 1.0,
        default_norm: 0.4,
        curve: Curve::Exponential,
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: LFO_KIND,
        key: "wave",
        name: "Wave",
        unit: Unit::Unitless,
        min: 0.0,
        max: 4.0,
        default_actual: 0.0,
        default_norm: 0.0,
        curve: Curve::Stepped { levels: 5 },
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: LFO_KIND,
        key: "phase",
        name: "Phase",
        unit: Unit::Unitless,
        min: 0.0,
        max: 1.0,
        default_actual: 0.0,
        default_norm: 0.0,
        curve: Curve::Linear,
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: LFO_KIND,
        key: "polarity",
        name: "Bipolar",
        unit: Unit::Unitless,
        min: 0.0,
        max: 1.0,
        default_actual: 1.0,
        default_norm: 1.0,
        curve: Curve::Stepped { levels: 2 },
        modulatable: true,
    },
    // Envelope Follower (`purloom.follower`)
    FactoryParamMeta {
        device_kind: FOLLOWER_KIND,
        key: "attack",
        name: "Attack",
        unit: Unit::Seconds,
        min: 0.001,
        max: 10.0,
        default_actual: 0.01,
        default_norm: 0.25,
        curve: Curve::Exponential,
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: FOLLOWER_KIND,
        key: "release",
        name: "Release",
        unit: Unit::Seconds,
        min: 0.001,
        max: 10.0,
        default_actual: 0.1,
        default_norm: 0.5,
        curve: Curve::Exponential,
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: FOLLOWER_KIND,
        key: "gain",
        name: "Gain",
        unit: Unit::Ratio,
        min: 0.0,
        max: 16.0,
        default_actual: 1.0,
        default_norm: 0.0625,
        curve: Curve::Linear,
        modulatable: true,
    },
    // Macro (`purloom.macro`)
    FactoryParamMeta {
        device_kind: MACRO_KIND,
        key: "value",
        name: "Value",
        unit: Unit::Bipolar,
        min: -1.0,
        max: 1.0,
        default_actual: 0.0,
        default_norm: 0.5,
        curve: Curve::Linear,
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: MACRO_KIND,
        key: "polarity",
        name: "Bipolar",
        unit: Unit::Unitless,
        min: 0.0,
        max: 1.0,
        default_actual: 1.0,
        default_norm: 1.0,
        curve: Curve::Stepped { levels: 2 },
        modulatable: true,
    },
    // Step Sequencer (`purloom.step`)
    FactoryParamMeta {
        device_kind: STEP_KIND,
        key: "rate",
        name: "Rate",
        unit: Unit::Hertz,
        min: 0.01,
        max: 50.0,
        default_actual: 1.0,
        default_norm: 0.540_691_1,
        curve: Curve::Exponential,
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: STEP_KIND,
        key: "sync",
        name: "Tempo Sync",
        unit: Unit::Unitless,
        min: 0.0,
        max: 1.0,
        default_actual: 1.0,
        default_norm: 1.0,
        curve: Curve::Stepped { levels: 2 },
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: STEP_KIND,
        key: "beats",
        name: "Cycle Length",
        unit: Unit::Beats,
        min: 0.0625,
        max: 64.0,
        default_actual: 1.0,
        default_norm: 0.4,
        curve: Curve::Exponential,
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: STEP_KIND,
        key: "length",
        name: "Length",
        unit: Unit::Unitless,
        min: 1.0,
        max: 64.0,
        default_actual: 16.0,
        default_norm: 0.238_095_24,
        curve: Curve::Stepped { levels: 64 },
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: STEP_KIND,
        key: "glide",
        name: "Glide",
        unit: Unit::Unitless,
        min: 0.0,
        max: 1.0,
        default_actual: 0.0,
        default_norm: 0.0,
        curve: Curve::Linear,
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: STEP_KIND,
        key: "polarity",
        name: "Bipolar",
        unit: Unit::Unitless,
        min: 0.0,
        max: 1.0,
        default_actual: 0.0,
        default_norm: 0.0,
        curve: Curve::Stepped { levels: 2 },
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: STEP_KIND,
        key: "step1",
        name: "Step 1",
        unit: Unit::Unitless,
        min: 0.0,
        max: 1.0,
        default_actual: 1.0,
        default_norm: 1.0,
        curve: Curve::Linear,
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: STEP_KIND,
        key: "step2",
        name: "Step 2",
        unit: Unit::Unitless,
        min: 0.0,
        max: 1.0,
        default_actual: 0.5,
        default_norm: 0.5,
        curve: Curve::Linear,
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: STEP_KIND,
        key: "step3",
        name: "Step 3",
        unit: Unit::Unitless,
        min: 0.0,
        max: 1.0,
        default_actual: 0.75,
        default_norm: 0.75,
        curve: Curve::Linear,
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: STEP_KIND,
        key: "step4",
        name: "Step 4",
        unit: Unit::Unitless,
        min: 0.0,
        max: 1.0,
        default_actual: 0.25,
        default_norm: 0.25,
        curve: Curve::Linear,
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: STEP_KIND,
        key: "step5",
        name: "Step 5",
        unit: Unit::Unitless,
        min: 0.0,
        max: 1.0,
        default_actual: 0.9,
        default_norm: 0.9,
        curve: Curve::Linear,
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: STEP_KIND,
        key: "step6",
        name: "Step 6",
        unit: Unit::Unitless,
        min: 0.0,
        max: 1.0,
        default_actual: 0.4,
        default_norm: 0.4,
        curve: Curve::Linear,
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: STEP_KIND,
        key: "step7",
        name: "Step 7",
        unit: Unit::Unitless,
        min: 0.0,
        max: 1.0,
        default_actual: 0.65,
        default_norm: 0.65,
        curve: Curve::Linear,
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: STEP_KIND,
        key: "step8",
        name: "Step 8",
        unit: Unit::Unitless,
        min: 0.0,
        max: 1.0,
        default_actual: 0.15,
        default_norm: 0.15,
        curve: Curve::Linear,
        modulatable: true,
    },
    // Random (`purloom.random`)
    FactoryParamMeta {
        device_kind: RANDOM_KIND,
        key: "rate",
        name: "Rate",
        unit: Unit::Hertz,
        min: 0.01,
        max: 50.0,
        default_actual: 1.0,
        default_norm: 0.540_691_1,
        curve: Curve::Exponential,
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: RANDOM_KIND,
        key: "sync",
        name: "Tempo Sync",
        unit: Unit::Unitless,
        min: 0.0,
        max: 1.0,
        default_actual: 0.0,
        default_norm: 0.0,
        curve: Curve::Stepped { levels: 2 },
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: RANDOM_KIND,
        key: "beats",
        name: "Cycle Length",
        unit: Unit::Beats,
        min: 0.0625,
        max: 64.0,
        default_actual: 1.0,
        default_norm: 0.4,
        curve: Curve::Exponential,
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: RANDOM_KIND,
        key: "mode",
        name: "Smooth",
        unit: Unit::Unitless,
        min: 0.0,
        max: 1.0,
        default_actual: 0.0,
        default_norm: 0.0,
        curve: Curve::Stepped { levels: 2 },
        modulatable: true,
    },
    FactoryParamMeta {
        device_kind: RANDOM_KIND,
        key: "polarity",
        name: "Bipolar",
        unit: Unit::Unitless,
        min: 0.0,
        max: 1.0,
        default_actual: 1.0,
        default_norm: 1.0,
        curve: Curve::Stepped { levels: 2 },
        modulatable: true,
    },
];

/// Returns all parameter metadata entries defined for a container or modulator kind.
pub fn factory_param_meta(kind: &str) -> Vec<&'static FactoryParamMeta> {
    CONTAINER_PARAM_META
        .iter()
        .chain(MODULATOR_PARAM_META.iter())
        .filter(|meta| meta.device_kind == kind)
        .collect()
}

/// Finds parameter metadata for `(kind, key)` in containers or modulators.
pub fn find_factory_param_meta(kind: &str, key: &str) -> Option<&'static FactoryParamMeta> {
    CONTAINER_PARAM_META
        .iter()
        .chain(MODULATOR_PARAM_META.iter())
        .find(|meta| meta.device_kind == kind && meta.key == key)
}

/// Returns parsed factory preset summaries for any container template by `kind`.
pub fn container_presets(kind: &str) -> Vec<FactoryPresetSummary> {
    CONTAINER_TEMPLATES
        .iter()
        .find(|template| template.kind == kind)
        .map(presets_for_template)
        .unwrap_or_default()
}

/// Returns parsed factory preset summaries for any modulator template by `kind`.
pub fn modulator_presets(kind: &str) -> Vec<FactoryPresetSummary> {
    MODULATOR_TEMPLATES
        .iter()
        .find(|template| template.kind == kind)
        .map(presets_for_template)
        .unwrap_or_default()
}

/// Parses `"presets":[...]` from an embedded factory suite JSON template without external JSON deps.
pub fn presets_for_template(template: &Template) -> Vec<FactoryPresetSummary> {
    let Some(array_slice) = find_presets_array(template.json) else {
        return Vec::new();
    };
    let mut presets = Vec::new();
    for obj in top_level_objects(array_slice) {
        let Some(name) = extract_json_string_field(obj, "name") else {
            continue;
        };
        let Some(values_obj) = extract_json_object_field(obj, "values") else {
            continue;
        };
        let values = parse_number_map(values_obj);
        presets.push(FactoryPresetSummary { name, values });
    }
    presets
}

fn find_presets_array(json: &str) -> Option<&str> {
    let marker = "\"presets\"";
    let mut search_from = 0usize;
    while let Some(rel) = json[search_from..].find(marker) {
        let pos = search_from + rel + marker.len();
        let rest = json[pos..].trim_start();
        if let Some(after_colon) = rest.strip_prefix(':') {
            let trimmed = after_colon.trim_start();
            if trimmed.starts_with('[') {
                return extract_balanced(trimmed, b'[', b']');
            }
        }
        search_from = pos;
    }
    None
}

fn extract_balanced(input: &str, open: u8, close: u8) -> Option<&str> {
    let bytes = input.as_bytes();
    if bytes.first().copied() != Some(open) {
        return None;
    }
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for (idx, &byte) in bytes.iter().enumerate() {
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
            continue;
        }
        if byte == b'"' {
            in_string = true;
        } else if byte == open {
            depth += 1;
        } else if byte == close {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Some(&input[1..idx]);
            }
        }
    }
    None
}

fn top_level_objects(slice: &str) -> Vec<&str> {
    let bytes = slice.as_bytes();
    let mut objects = Vec::new();
    let mut start: Option<usize> = None;
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for (idx, &byte) in bytes.iter().enumerate() {
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
            continue;
        }
        if byte == b'"' {
            in_string = true;
        } else if byte == b'{' {
            if depth == 0 {
                start = Some(idx);
            }
            depth += 1;
        } else if byte == b'}' && depth > 0 {
            depth -= 1;
            if depth == 0 {
                if let Some(s) = start.take() {
                    objects.push(&slice[s..=idx]);
                }
            }
        }
    }
    objects
}

fn find_top_level_field<'a>(obj: &'a str, key: &str) -> Option<&'a str> {
    let inner = extract_balanced(obj.trim(), b'{', b'}')?;
    let bytes = inner.as_bytes();
    let mut idx = 0usize;
    let mut depth = 0usize;
    while idx < bytes.len() {
        match bytes[idx] {
            b'{' | b'[' => {
                depth += 1;
                idx += 1;
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                idx += 1;
            }
            b'"' if depth == 0 => {
                let (parsed, next_idx) = parse_json_string(&inner[idx..])?;
                let after = inner[idx + next_idx..].trim_start();
                if parsed == key {
                    if let Some(val) = after.strip_prefix(':') {
                        return Some(val.trim_start());
                    }
                }
                idx += next_idx;
            }
            b'"' => {
                let (_, next_idx) = parse_json_string(&inner[idx..])?;
                idx += next_idx;
            }
            _ => idx += 1,
        }
    }
    None
}

fn extract_json_string_field(obj: &str, key: &str) -> Option<String> {
    let rest = find_top_level_field(obj, key)?;
    let (value, _) = parse_json_string(rest)?;
    Some(value)
}

fn extract_json_object_field<'a>(obj: &'a str, key: &str) -> Option<&'a str> {
    let rest = find_top_level_field(obj, key)?;
    let inner = extract_balanced(rest, b'{', b'}')?;
    let total = inner.len() + 2;
    Some(&rest[..total])
}

fn parse_json_string(input: &str) -> Option<(String, usize)> {
    let bytes = input.as_bytes();
    if bytes.first().copied() != Some(b'"') {
        return None;
    }
    let mut out = String::new();
    let mut idx = 1usize;
    while idx < bytes.len() {
        let byte = bytes[idx];
        if byte == b'"' {
            return Some((out, idx + 1));
        }
        if byte == b'\\' {
            idx += 1;
            let esc = *bytes.get(idx)?;
            match esc {
                b'"' => out.push('"'),
                b'\\' => out.push('\\'),
                b'/' => out.push('/'),
                b'n' => out.push('\n'),
                b'r' => out.push('\r'),
                b't' => out.push('\t'),
                other => out.push(other as char),
            }
            idx += 1;
        } else {
            let ch = input[idx..].chars().next()?;
            out.push(ch);
            idx += ch.len_utf8();
        }
    }
    None
}

fn parse_number_map(obj: &str) -> BTreeMap<String, f32> {
    let mut map = BTreeMap::new();
    let Some(inner) = extract_balanced(obj.trim(), b'{', b'}') else {
        return map;
    };
    let bytes = inner.as_bytes();
    let mut idx = 0usize;
    while idx < bytes.len() {
        if bytes[idx] != b'"' {
            idx += 1;
            continue;
        }
        let Some((key, consumed)) = parse_json_string(&inner[idx..]) else {
            break;
        };
        idx += consumed;
        while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
            idx += 1;
        }
        if bytes.get(idx).copied() != Some(b':') {
            continue;
        }
        idx += 1;
        while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
            idx += 1;
        }
        let num_start = idx;
        while idx < bytes.len()
            && !matches!(bytes[idx], b',' | b'}' | b']')
            && !bytes[idx].is_ascii_whitespace()
        {
            idx += 1;
        }
        if let Ok(value) = inner[num_start..idx].parse::<f32>() {
            map.insert(key, value);
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ModuleRegistry;

    #[test]
    fn existing_templates_count_remains_14_and_new_tables_complete() {
        assert_eq!(TEMPLATES.len(), 14);
        assert_eq!(CONTAINER_TEMPLATES.len(), 4);
        assert_eq!(MODULATOR_TEMPLATES.len(), 5);
        assert_eq!(all_templates().count(), 23);

        for kind in [
            FX_LAYER_KIND,
            INSTRUMENT_LAYER_KIND,
            FX_SELECTOR_KIND,
            NOTE_FX_KIND,
            LFO_KIND,
            FOLLOWER_KIND,
            MACRO_KIND,
            STEP_KIND,
            RANDOM_KIND,
        ] {
            let tpl = template_for_kind(kind).expect("template must exist");
            assert_eq!(tpl.kind, kind);
            assert_eq!(tpl.version, 1);
            assert!(tpl.json.contains("\"format\":\"purloom-suite\""));
            assert!(tpl.json.contains("\"version\":1"));
            let origin_marker = format!("\"origin\":{{\"kind\":\"{kind}\",\"version\":1}}");
            assert!(
                tpl.json.contains(&origin_marker),
                "missing origin for {kind}"
            );
        }
    }

    #[test]
    fn container_and_modulator_presets_are_populated_and_normalized() {
        for template in CONTAINER_TEMPLATES.iter().chain(MODULATOR_TEMPLATES.iter()) {
            let presets = presets_for_template(template);
            assert!(
                presets.len() >= 4,
                "{} should ship at least 4 factory presets",
                template.kind
            );
            let metas = factory_param_meta(template.kind);
            assert!(
                !metas.is_empty(),
                "{} must define FactoryParamMeta entries",
                template.kind
            );
            for preset in &presets {
                assert!(!preset.name.is_empty());
                for (key, &value) in &preset.values {
                    assert!(
                        value.is_finite() && (0.0..=1.0).contains(&value),
                        "preset '{}' in {} param '{}' out of normalized bounds: {}",
                        preset.name,
                        template.kind,
                        key,
                        value
                    );
                    assert!(
                        metas.iter().any(|meta| meta.key == key),
                        "preset '{}' in {} references undocumented param '{}'",
                        preset.name,
                        template.kind,
                        key
                    );
                }
            }
        }
    }

    #[test]
    fn factory_param_meta_matches_parameter_specs_and_registry() {
        let registry = ModuleRegistry::builtin();
        for kind in [LFO_KIND, FOLLOWER_KIND, MACRO_KIND, STEP_KIND, RANDOM_KIND] {
            let module = registry
                .module(kind, 1)
                .expect("modulator module kind must exist in builtin registry");
            for meta in factory_param_meta(kind) {
                let def = meta
                    .to_parameter_definition()
                    .expect("FactoryParamMeta must produce valid ParameterDefinition");
                let spec = def.spec();
                assert!(spec.min() < spec.max());
                assert!((spec.min()..=spec.max()).contains(&spec.default_value()));
                assert!((0.0..=1.0).contains(&meta.default_norm));
                assert!((spec.default_normalized().value() - meta.default_norm).abs() < 1e-3);
                let leaf_param = module
                    .description
                    .params
                    .get(meta.key)
                    .expect("modulator FactoryParamMeta key must exist on builtin leaf");
                assert_eq!(leaf_param.unit(), meta.unit);
                assert_eq!(leaf_param.spec().curve(), meta.curve);
            }
        }
        for meta in CONTAINER_PARAM_META {
            let def = meta
                .to_parameter_definition()
                .expect("container FactoryParamMeta must produce valid ParameterDefinition");
            let spec = def.spec();
            assert!(spec.min() < spec.max());
            assert!((spec.min()..=spec.max()).contains(&meta.default_actual));
            assert!((0.0..=1.0).contains(&meta.default_norm));
        }
        for leaf in [
            "purloom.peq",
            "purloom.gain",
            "purloom.chorus",
            "purloom.delay",
            "purloom.keyfilter",
            "purloom.note",
            "purloom.osc",
            "purloom.lowpass",
            "purloom.adsr",
            "purloom.vca",
            "purloom.stereo-voice-sum",
            "purloom.wavetable-osc",
            "purloom.audio-math",
        ] {
            assert!(
                registry.module(leaf, 1).is_some(),
                "container template leaf module '{leaf}' must exist in builtin registry"
            );
        }
    }
}
