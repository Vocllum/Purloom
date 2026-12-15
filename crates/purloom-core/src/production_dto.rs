use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::dto::{items, prune_all, retain_keys};
use crate::lanes_dto::{build_target, target_dto, TargetDto, PARAM_TARGET_KEYS, TARGET_KEYS};
use crate::production::{
    ClipMixProps, ClipWarpSpec, CompSettings, CurveLaneExt, ExprBreakpoint, KeySignatureSpec,
    NoteExpression, ProductionMeta, ProjectStudioFlags, SegmentCurve, SurfaceControlDef,
    SurfaceDef, SurfaceWidgetKind, TrackInputSource, TrackIoRoute, TrackOutputDest, TrackUiMeta,
    WarpPin, WarpStretchMode,
};
use crate::{
    ClipId, DeviceId, Error, InvariantViolation, Panel, PanelId, ParamKey, Result, Tick, TrackId,
};

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProductionMetaDto {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) clip_mix: Vec<ClipMixEntryDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) note_expressions: Vec<NoteExpressionEntryDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) curve_lanes: Vec<CurveLaneEntryDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) clip_warps: Vec<ClipWarpEntryDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) device_surfaces: Vec<DeviceSurfaceEntryDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) panel_surfaces: Vec<PanelSurfaceEntryDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) studio_flags: Option<ProjectStudioFlagsDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) track_ui: Vec<TrackUiEntryDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) track_io: Vec<TrackIoEntryDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) clip_colors: Vec<ClipColorEntryDto>,
}

impl ProductionMetaDto {
    pub(crate) fn has_muted_clips(&self) -> bool {
        self.clip_mix.iter().any(|entry| entry.muted)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.clip_mix.is_empty()
            && self.note_expressions.is_empty()
            && self.curve_lanes.is_empty()
            && self.clip_warps.is_empty()
            && self.device_surfaces.is_empty()
            && self.panel_surfaces.is_empty()
            && self.studio_flags.is_none()
            && self.track_ui.is_empty()
            && self.track_io.is_empty()
            && self.clip_colors.is_empty()
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ClipMixEntryDto {
    pub(crate) clip: u64,
    pub(crate) fade_in_ticks: i64,
    pub(crate) fade_out_ticks: i64,
    pub(crate) fade_in_curve: f32,
    pub(crate) fade_out_curve: f32,
    pub(crate) gain_db: f32,
    pub(crate) loop_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) loop_length_ticks: Option<i64>,
    pub(crate) reverse: bool,
    pub(crate) pitch_semitones: f32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) muted: bool,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub(crate) enum SegmentCurveDto {
    #[default]
    Linear,
    Hold,
    Curve {
        tension: f32,
    },
    SCurve {
        tension: f32,
    },
}

fn is_linear_curve(curve: &SegmentCurveDto) -> bool {
    matches!(curve, SegmentCurveDto::Linear)
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ExprBreakpointDto {
    pub(crate) offset_ticks: i64,
    pub(crate) value: f32,
    #[serde(default, skip_serializing_if = "is_linear_curve")]
    pub(crate) curve: SegmentCurveDto,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NoteExpressionEntryDto {
    pub(crate) note: u64,
    pub(crate) release_velocity: u8,
    pub(crate) pitch_bend_cents: f32,
    pub(crate) timbre: f32,
    pub(crate) pressure: f32,
    pub(crate) pan: f32,
    pub(crate) gain_db: f32,
    pub(crate) chance: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) pitch_envelope: Vec<ExprBreakpointDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) pressure_envelope: Vec<ExprBreakpointDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) timbre_envelope: Vec<ExprBreakpointDto>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CurveSegmentEntryDto {
    pub(crate) tick: i64,
    pub(crate) curve: SegmentCurveDto,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CurveLaneEntryDto {
    pub(crate) target: TargetDto,
    pub(crate) segments: Vec<CurveSegmentEntryDto>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WarpStretchModeDto {
    Off,
    Uniform,
    RePitch,
    Beats,
    Monophonic,
    Polyphonic,
    Texture,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WarpPinDto {
    pub(crate) source_frame: u64,
    pub(crate) song_tick: i64,
    pub(crate) locked: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ClipWarpEntryDto {
    pub(crate) clip: u64,
    pub(crate) mode: WarpStretchModeDto,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) pins: Vec<WarpPinDto>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SurfaceWidgetKindDto {
    Knob,
    BipolarKnob,
    VerticalFader,
    Toggle,
    SteppedSelector,
    XyPad,
    Meter,
    Label,
    Divider,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SurfaceControlDto {
    pub(crate) kind: SurfaceWidgetKindDto,
    pub(crate) col: u16,
    pub(crate) row: u16,
    pub(crate) col_span: u16,
    pub(crate) row_span: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) target_param: Option<String>,
    pub(crate) label: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SurfaceDefDto {
    pub(crate) columns: u16,
    pub(crate) rows: u16,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) controls: Vec<SurfaceControlDto>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DeviceSurfaceEntryDto {
    pub(crate) device: u64,
    pub(crate) surface: SurfaceDefDto,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PanelSurfaceEntryDto {
    pub(crate) panel: u64,
    pub(crate) surface: SurfaceDefDto,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct KeySignatureSpecDto {
    pub(crate) root_pitch_class: u8,
    pub(crate) scale_code: u8,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CompSettingsDto {
    pub(crate) crossfade_ms: f32,
    pub(crate) curve: f32,
    pub(crate) zero_cross: bool,
    pub(crate) auto_xfade: bool,
    pub(crate) hide_unused: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectStudioFlagsDto {
    pub(crate) metronome_enabled: bool,
    pub(crate) automation_write_enabled: bool,
    pub(crate) groove_pct: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) key_signature: Option<KeySignatureSpecDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) snap_division: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) grid_division: Option<String>,
    pub(crate) comp_settings: CompSettingsDto,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TrackUiEntryDto {
    pub(crate) track: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) hue_index: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) custom_color: Option<[u8; 4]>,
    pub(crate) folded: bool,
    pub(crate) automation_open: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) active_automation_target: Option<TargetDto>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub(crate) enum TrackInputSourceDto {
    None,
    AllMidi {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel: Option<u8>,
    },
    StereoAudio {
        pair: u16,
    },
    MonoAudio {
        channel: u16,
    },
    TrackOutput {
        track: u64,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub(crate) enum TrackOutputDestDto {
    ParentOrMaster,
    Master,
    Track { track: u64 },
    HardwareStereo { pair: u16 },
    None,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TrackIoEntryDto {
    pub(crate) track: u64,
    pub(crate) input: TrackInputSourceDto,
    pub(crate) output: TrackOutputDestDto,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) sidechain_source: Option<u64>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ClipColorEntryDto {
    pub(crate) clip: u64,
    pub(crate) color: [u8; 4],
}

pub(crate) const PRODUCTION_KEYS: [&str; 10] = [
    "clip_mix",
    "note_expressions",
    "curve_lanes",
    "clip_warps",
    "device_surfaces",
    "panel_surfaces",
    "studio_flags",
    "track_ui",
    "track_io",
    "clip_colors",
];
pub(crate) const STUDIO_FLAGS_KEYS: [&str; 7] = [
    "metronome_enabled",
    "automation_write_enabled",
    "groove_pct",
    "key_signature",
    "snap_division",
    "grid_division",
    "comp_settings",
];
pub(crate) const KEY_SIGNATURE_KEYS: [&str; 2] = ["root_pitch_class", "scale_code"];
pub(crate) const COMP_SETTINGS_KEYS: [&str; 5] = [
    "crossfade_ms",
    "curve",
    "zero_cross",
    "auto_xfade",
    "hide_unused",
];
pub(crate) const TRACK_UI_KEYS: [&str; 6] = [
    "track",
    "hue_index",
    "custom_color",
    "folded",
    "automation_open",
    "active_automation_target",
];
pub(crate) const TRACK_IO_KEYS: [&str; 4] = ["track", "input", "output", "sidechain_source"];
pub(crate) const TRACK_INPUT_KEYS: [&str; 4] = ["kind", "channel", "pair", "track"];
pub(crate) const TRACK_OUTPUT_KEYS: [&str; 3] = ["kind", "track", "pair"];
pub(crate) const CLIP_COLOR_KEYS: [&str; 2] = ["clip", "color"];
pub(crate) const CLIP_MIX_KEYS: [&str; 11] = [
    "clip",
    "fade_in_ticks",
    "fade_out_ticks",
    "fade_in_curve",
    "fade_out_curve",
    "gain_db",
    "loop_enabled",
    "loop_length_ticks",
    "reverse",
    "pitch_semitones",
    "muted",
];
pub(crate) const EXPR_BREAKPOINT_KEYS: [&str; 3] = ["offset_ticks", "value", "curve"];
pub(crate) const NOTE_EXPR_KEYS: [&str; 11] = [
    "note",
    "release_velocity",
    "pitch_bend_cents",
    "timbre",
    "pressure",
    "pan",
    "gain_db",
    "chance",
    "pitch_envelope",
    "pressure_envelope",
    "timbre_envelope",
];
pub(crate) const CURVE_LANE_KEYS: [&str; 2] = ["target", "segments"];
pub(crate) const CURVE_SEGMENT_KEYS: [&str; 2] = ["tick", "curve"];
pub(crate) const SEGMENT_CURVE_KEYS: [&str; 2] = ["kind", "tension"];
pub(crate) const CLIP_WARP_KEYS: [&str; 3] = ["clip", "mode", "pins"];
pub(crate) const WARP_PIN_KEYS: [&str; 3] = ["source_frame", "song_tick", "locked"];
pub(crate) const DEVICE_SURFACE_KEYS: [&str; 2] = ["device", "surface"];
pub(crate) const PANEL_SURFACE_KEYS: [&str; 2] = ["panel", "surface"];
pub(crate) const SURFACE_DEF_KEYS: [&str; 3] = ["columns", "rows", "controls"];
pub(crate) const SURFACE_CONTROL_KEYS: [&str; 7] = [
    "kind",
    "col",
    "row",
    "col_span",
    "row_span",
    "target_param",
    "label",
];

fn prune_segment_curve(value: Option<&mut Value>) {
    if let Some(curve) = value {
        retain_keys(curve, &SEGMENT_CURVE_KEYS);
    }
}

fn prune_breakpoints(value: Option<&mut Value>) {
    for point in items(value) {
        if let Some(map) = retain_keys(point, &EXPR_BREAKPOINT_KEYS) {
            prune_segment_curve(map.get_mut("curve"));
        }
    }
}

fn prune_surface_def(value: Option<&mut Value>) {
    if let Some(surface) = value.and_then(|v| retain_keys(v, &SURFACE_DEF_KEYS)) {
        prune_all(surface.get_mut("controls"), &SURFACE_CONTROL_KEYS);
    }
}

pub(crate) fn prune_production(value: Option<&mut Value>) {
    let Some(prod) = value.and_then(|v| retain_keys(v, &PRODUCTION_KEYS)) else {
        return;
    };
    prune_all(prod.get_mut("clip_mix"), &CLIP_MIX_KEYS);
    for expr in items(prod.get_mut("note_expressions")) {
        if let Some(map) = retain_keys(expr, &NOTE_EXPR_KEYS) {
            prune_breakpoints(map.get_mut("pitch_envelope"));
            prune_breakpoints(map.get_mut("pressure_envelope"));
            prune_breakpoints(map.get_mut("timbre_envelope"));
        }
    }
    for lane in items(prod.get_mut("curve_lanes")) {
        if let Some(map) = retain_keys(lane, &CURVE_LANE_KEYS) {
            if let Some(target) = map
                .get_mut("target")
                .and_then(|v| retain_keys(v, &TARGET_KEYS))
            {
                if let Some(param) = target.get_mut("param") {
                    retain_keys(param, &PARAM_TARGET_KEYS);
                }
            }
            for seg in items(map.get_mut("segments")) {
                if let Some(seg_map) = retain_keys(seg, &CURVE_SEGMENT_KEYS) {
                    prune_segment_curve(seg_map.get_mut("curve"));
                }
            }
        }
    }
    for warp in items(prod.get_mut("clip_warps")) {
        if let Some(map) = retain_keys(warp, &CLIP_WARP_KEYS) {
            prune_all(map.get_mut("pins"), &WARP_PIN_KEYS);
        }
    }
    for entry in items(prod.get_mut("device_surfaces")) {
        if let Some(map) = retain_keys(entry, &DEVICE_SURFACE_KEYS) {
            prune_surface_def(map.get_mut("surface"));
        }
    }
    for entry in items(prod.get_mut("panel_surfaces")) {
        if let Some(map) = retain_keys(entry, &PANEL_SURFACE_KEYS) {
            prune_surface_def(map.get_mut("surface"));
        }
    }
    if let Some(flags) = prod
        .get_mut("studio_flags")
        .and_then(|v| retain_keys(v, &STUDIO_FLAGS_KEYS))
    {
        if let Some(ks) = flags.get_mut("key_signature") {
            retain_keys(ks, &KEY_SIGNATURE_KEYS);
        }
        if let Some(cs) = flags.get_mut("comp_settings") {
            retain_keys(cs, &COMP_SETTINGS_KEYS);
        }
    }
    for entry in items(prod.get_mut("track_ui")) {
        if let Some(map) = retain_keys(entry, &TRACK_UI_KEYS) {
            if let Some(target) = map
                .get_mut("active_automation_target")
                .and_then(|v| retain_keys(v, &TARGET_KEYS))
            {
                if let Some(param) = target.get_mut("param") {
                    retain_keys(param, &PARAM_TARGET_KEYS);
                }
            }
        }
    }
    for entry in items(prod.get_mut("track_io")) {
        if let Some(map) = retain_keys(entry, &TRACK_IO_KEYS) {
            if let Some(input) = map.get_mut("input") {
                retain_keys(input, &TRACK_INPUT_KEYS);
            }
            if let Some(output) = map.get_mut("output") {
                retain_keys(output, &TRACK_OUTPUT_KEYS);
            }
        }
    }
    prune_all(prod.get_mut("clip_colors"), &CLIP_COLOR_KEYS);
}

fn segment_curve_dto(curve: SegmentCurve) -> SegmentCurveDto {
    match curve {
        SegmentCurve::Linear => SegmentCurveDto::Linear,
        SegmentCurve::Hold => SegmentCurveDto::Hold,
        SegmentCurve::Curve { tension } => SegmentCurveDto::Curve { tension },
        SegmentCurve::SCurve { tension } => SegmentCurveDto::SCurve { tension },
    }
}

fn build_segment_curve(dto: SegmentCurveDto) -> Result<SegmentCurve> {
    let curve = match dto {
        SegmentCurveDto::Linear => SegmentCurve::Linear,
        SegmentCurveDto::Hold => SegmentCurve::Hold,
        SegmentCurveDto::Curve { tension } => SegmentCurve::Curve { tension },
        SegmentCurveDto::SCurve { tension } => SegmentCurve::SCurve { tension },
    };
    curve.validate()?;
    Ok(curve)
}

fn breakpoint_dto(point: &ExprBreakpoint) -> ExprBreakpointDto {
    ExprBreakpointDto {
        offset_ticks: point.offset_ticks.0,
        value: point.value,
        curve: segment_curve_dto(point.curve),
    }
}

fn build_breakpoint(dto: ExprBreakpointDto) -> Result<ExprBreakpoint> {
    Ok(ExprBreakpoint {
        offset_ticks: Tick(dto.offset_ticks),
        value: dto.value,
        curve: build_segment_curve(dto.curve)?,
    })
}

fn warp_mode_dto(mode: WarpStretchMode) -> WarpStretchModeDto {
    match mode {
        WarpStretchMode::Off => WarpStretchModeDto::Off,
        WarpStretchMode::Uniform => WarpStretchModeDto::Uniform,
        WarpStretchMode::RePitch => WarpStretchModeDto::RePitch,
        WarpStretchMode::Beats => WarpStretchModeDto::Beats,
        WarpStretchMode::Monophonic => WarpStretchModeDto::Monophonic,
        WarpStretchMode::Polyphonic => WarpStretchModeDto::Polyphonic,
        WarpStretchMode::Texture => WarpStretchModeDto::Texture,
    }
}

fn build_warp_mode(dto: WarpStretchModeDto) -> WarpStretchMode {
    match dto {
        WarpStretchModeDto::Off => WarpStretchMode::Off,
        WarpStretchModeDto::Uniform => WarpStretchMode::Uniform,
        WarpStretchModeDto::RePitch => WarpStretchMode::RePitch,
        WarpStretchModeDto::Beats => WarpStretchMode::Beats,
        WarpStretchModeDto::Monophonic => WarpStretchMode::Monophonic,
        WarpStretchModeDto::Polyphonic => WarpStretchMode::Polyphonic,
        WarpStretchModeDto::Texture => WarpStretchMode::Texture,
    }
}

fn widget_kind_dto(kind: SurfaceWidgetKind) -> SurfaceWidgetKindDto {
    match kind {
        SurfaceWidgetKind::Knob => SurfaceWidgetKindDto::Knob,
        SurfaceWidgetKind::BipolarKnob => SurfaceWidgetKindDto::BipolarKnob,
        SurfaceWidgetKind::VerticalFader => SurfaceWidgetKindDto::VerticalFader,
        SurfaceWidgetKind::Toggle => SurfaceWidgetKindDto::Toggle,
        SurfaceWidgetKind::SteppedSelector => SurfaceWidgetKindDto::SteppedSelector,
        SurfaceWidgetKind::XyPad => SurfaceWidgetKindDto::XyPad,
        SurfaceWidgetKind::Meter => SurfaceWidgetKindDto::Meter,
        SurfaceWidgetKind::Label => SurfaceWidgetKindDto::Label,
        SurfaceWidgetKind::Divider => SurfaceWidgetKindDto::Divider,
    }
}

fn build_widget_kind(dto: SurfaceWidgetKindDto) -> SurfaceWidgetKind {
    match dto {
        SurfaceWidgetKindDto::Knob => SurfaceWidgetKind::Knob,
        SurfaceWidgetKindDto::BipolarKnob => SurfaceWidgetKind::BipolarKnob,
        SurfaceWidgetKindDto::VerticalFader => SurfaceWidgetKind::VerticalFader,
        SurfaceWidgetKindDto::Toggle => SurfaceWidgetKind::Toggle,
        SurfaceWidgetKindDto::SteppedSelector => SurfaceWidgetKind::SteppedSelector,
        SurfaceWidgetKindDto::XyPad => SurfaceWidgetKind::XyPad,
        SurfaceWidgetKindDto::Meter => SurfaceWidgetKind::Meter,
        SurfaceWidgetKindDto::Label => SurfaceWidgetKind::Label,
        SurfaceWidgetKindDto::Divider => SurfaceWidgetKind::Divider,
    }
}

fn surface_dto(surface: &SurfaceDef) -> SurfaceDefDto {
    SurfaceDefDto {
        columns: surface.columns,
        rows: surface.rows,
        controls: surface
            .controls
            .iter()
            .map(|control| SurfaceControlDto {
                kind: widget_kind_dto(control.kind),
                col: control.col,
                row: control.row,
                col_span: control.col_span,
                row_span: control.row_span,
                target_param: control
                    .target_param
                    .as_ref()
                    .map(|key| key.as_str().to_owned()),
                label: control.label.clone(),
            })
            .collect(),
    }
}

fn build_surface(dto: SurfaceDefDto) -> Result<SurfaceDef> {
    let controls = dto
        .controls
        .into_iter()
        .map(|control| {
            Ok(SurfaceControlDef {
                kind: build_widget_kind(control.kind),
                col: control.col,
                row: control.row,
                col_span: control.col_span,
                row_span: control.row_span,
                target_param: control.target_param.map(ParamKey::new).transpose()?,
                label: control.label,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    SurfaceDef::new(dto.columns, dto.rows, controls)
}

pub(crate) fn production_dto(meta: &ProductionMeta) -> Option<ProductionMetaDto> {
    if meta.is_empty() {
        return None;
    }
    Some(ProductionMetaDto {
        clip_mix: meta
            .clip_mix
            .iter()
            .map(|(&clip, props)| ClipMixEntryDto {
                clip: clip.0,
                fade_in_ticks: props.fade_in_ticks.0,
                fade_out_ticks: props.fade_out_ticks.0,
                fade_in_curve: props.fade_in_curve,
                fade_out_curve: props.fade_out_curve,
                gain_db: props.gain_db,
                loop_enabled: props.loop_enabled,
                loop_length_ticks: props.loop_length_ticks.map(|tick| tick.0),
                reverse: props.reverse,
                pitch_semitones: props.pitch_semitones,
                muted: props.muted,
            })
            .collect(),
        note_expressions: meta
            .note_expressions
            .iter()
            .map(|(&note, expr)| NoteExpressionEntryDto {
                note: note.0,
                release_velocity: expr.release_velocity,
                pitch_bend_cents: expr.pitch_bend_cents,
                timbre: expr.timbre,
                pressure: expr.pressure,
                pan: expr.pan,
                gain_db: expr.gain_db,
                chance: expr.chance,
                pitch_envelope: expr.pitch_envelope.iter().map(breakpoint_dto).collect(),
                pressure_envelope: expr.pressure_envelope.iter().map(breakpoint_dto).collect(),
                timbre_envelope: expr.timbre_envelope.iter().map(breakpoint_dto).collect(),
            })
            .collect(),
        curve_lanes: meta
            .curve_lanes
            .iter()
            .map(|(target, ext)| CurveLaneEntryDto {
                target: target_dto(target),
                segments: ext
                    .segments
                    .iter()
                    .map(|(&tick, &curve)| CurveSegmentEntryDto {
                        tick: tick.0,
                        curve: segment_curve_dto(curve),
                    })
                    .collect(),
            })
            .collect(),
        clip_warps: meta
            .clip_warps
            .iter()
            .map(|(&clip, warp)| ClipWarpEntryDto {
                clip: clip.0,
                mode: warp_mode_dto(warp.mode),
                pins: warp
                    .pins
                    .iter()
                    .map(|pin| WarpPinDto {
                        source_frame: pin.source_frame,
                        song_tick: pin.song_tick.0,
                        locked: pin.locked,
                    })
                    .collect(),
            })
            .collect(),
        device_surfaces: meta
            .device_surfaces
            .iter()
            .map(|(&device, surface)| DeviceSurfaceEntryDto {
                device: device.0,
                surface: surface_dto(surface),
            })
            .collect(),
        panel_surfaces: meta
            .panel_surfaces
            .iter()
            .map(|(&panel, surface)| PanelSurfaceEntryDto {
                panel: panel.0,
                surface: surface_dto(surface),
            })
            .collect(),
        studio_flags: (!meta.studio_flags.is_default()).then(|| ProjectStudioFlagsDto {
            metronome_enabled: meta.studio_flags.metronome_enabled,
            automation_write_enabled: meta.studio_flags.automation_write_enabled,
            groove_pct: meta.studio_flags.groove_pct,
            key_signature: meta
                .studio_flags
                .key_signature
                .map(|ks| KeySignatureSpecDto {
                    root_pitch_class: ks.root_pitch_class,
                    scale_code: ks.scale_code,
                }),
            snap_division: meta.studio_flags.snap_division.clone(),
            grid_division: meta.studio_flags.grid_division.clone(),
            comp_settings: CompSettingsDto {
                crossfade_ms: meta.studio_flags.comp_settings.crossfade_ms,
                curve: meta.studio_flags.comp_settings.curve,
                zero_cross: meta.studio_flags.comp_settings.zero_cross,
                auto_xfade: meta.studio_flags.comp_settings.auto_xfade,
                hide_unused: meta.studio_flags.comp_settings.hide_unused,
            },
        }),
        track_ui: meta
            .track_ui
            .iter()
            .filter(|(_, ui)| !ui.is_default())
            .map(|(&track, ui)| TrackUiEntryDto {
                track: track.0,
                hue_index: ui.hue_index,
                custom_color: ui.custom_color,
                folded: ui.folded,
                automation_open: ui.automation_open,
                active_automation_target: ui.active_automation_target.as_ref().map(target_dto),
            })
            .collect(),
        track_io: meta
            .track_io
            .iter()
            .filter(|(_, io)| !io.is_default())
            .map(|(&track, io)| TrackIoEntryDto {
                track: track.0,
                input: match io.input {
                    TrackInputSource::None => TrackInputSourceDto::None,
                    TrackInputSource::AllMidi { channel } => {
                        TrackInputSourceDto::AllMidi { channel }
                    }
                    TrackInputSource::StereoAudio { pair } => {
                        TrackInputSourceDto::StereoAudio { pair }
                    }
                    TrackInputSource::MonoAudio { channel } => {
                        TrackInputSourceDto::MonoAudio { channel }
                    }
                    TrackInputSource::TrackOutput { track } => {
                        TrackInputSourceDto::TrackOutput { track: track.0 }
                    }
                },
                output: match io.output {
                    TrackOutputDest::ParentOrMaster => TrackOutputDestDto::ParentOrMaster,
                    TrackOutputDest::Master => TrackOutputDestDto::Master,
                    TrackOutputDest::Track(t) => TrackOutputDestDto::Track { track: t.0 },
                    TrackOutputDest::HardwareStereo { pair } => {
                        TrackOutputDestDto::HardwareStereo { pair }
                    }
                    TrackOutputDest::None => TrackOutputDestDto::None,
                },
                sidechain_source: io.sidechain_source.map(|t| t.0),
            })
            .collect(),
        clip_colors: meta
            .clip_colors
            .iter()
            .map(|(&clip, &color)| ClipColorEntryDto {
                clip: clip.0,
                color,
            })
            .collect(),
    })
}

pub(crate) fn build_production(dto: Option<ProductionMetaDto>) -> Result<ProductionMeta> {
    let Some(dto) = dto else {
        return Ok(ProductionMeta::default());
    };
    let mut clip_mix = BTreeMap::new();
    for entry in dto.clip_mix {
        let props = ClipMixProps {
            fade_in_ticks: Tick(entry.fade_in_ticks),
            fade_out_ticks: Tick(entry.fade_out_ticks),
            fade_in_curve: entry.fade_in_curve,
            fade_out_curve: entry.fade_out_curve,
            gain_db: entry.gain_db,
            loop_enabled: entry.loop_enabled,
            loop_length_ticks: entry.loop_length_ticks.map(Tick),
            reverse: entry.reverse,
            pitch_semitones: entry.pitch_semitones,
            muted: entry.muted,
        };
        props.validate()?;
        if clip_mix.insert(ClipId(entry.clip), props).is_some() {
            return Err(Error::InvariantViolation(InvariantViolation::ClipMixProps));
        }
    }

    let mut note_expressions = BTreeMap::new();
    for entry in dto.note_expressions {
        let expr = NoteExpression {
            release_velocity: entry.release_velocity,
            pitch_bend_cents: entry.pitch_bend_cents,
            timbre: entry.timbre,
            pressure: entry.pressure,
            pan: entry.pan,
            gain_db: entry.gain_db,
            chance: entry.chance,
            pitch_envelope: entry
                .pitch_envelope
                .into_iter()
                .map(build_breakpoint)
                .collect::<Result<Vec<_>>>()?,
            pressure_envelope: entry
                .pressure_envelope
                .into_iter()
                .map(build_breakpoint)
                .collect::<Result<Vec<_>>>()?,
            timbre_envelope: entry
                .timbre_envelope
                .into_iter()
                .map(build_breakpoint)
                .collect::<Result<Vec<_>>>()?,
        };
        expr.validate()?;
        if note_expressions
            .insert(crate::NoteId(entry.note), expr)
            .is_some()
        {
            return Err(Error::InvariantViolation(
                InvariantViolation::NoteExpression,
            ));
        }
    }

    let mut curve_lanes = BTreeMap::new();
    for entry in dto.curve_lanes {
        let target = build_target(entry.target)?;
        let mut segments = BTreeMap::new();
        for seg in entry.segments {
            let curve = build_segment_curve(seg.curve)?;
            if segments.insert(Tick(seg.tick), curve).is_some() {
                return Err(Error::InvariantViolation(InvariantViolation::SegmentCurve));
            }
        }
        let ext = CurveLaneExt { segments };
        ext.validate()?;
        if !ext.is_empty() && curve_lanes.insert(target, ext).is_some() {
            return Err(Error::InvariantViolation(InvariantViolation::SegmentCurve));
        }
    }

    let mut clip_warps = BTreeMap::new();
    for entry in dto.clip_warps {
        let warp = ClipWarpSpec {
            mode: build_warp_mode(entry.mode),
            pins: entry
                .pins
                .into_iter()
                .map(|pin| WarpPin {
                    source_frame: pin.source_frame,
                    song_tick: Tick(pin.song_tick),
                    locked: pin.locked,
                })
                .collect(),
        };
        warp.validate()?;
        if clip_warps.insert(ClipId(entry.clip), warp).is_some() {
            return Err(Error::InvariantViolation(InvariantViolation::WarpPinOrder));
        }
    }

    let mut device_surfaces = BTreeMap::new();
    for entry in dto.device_surfaces {
        let surface = build_surface(entry.surface)?;
        if device_surfaces
            .insert(DeviceId(entry.device), surface)
            .is_some()
        {
            return Err(Error::InvariantViolation(InvariantViolation::SurfaceDef));
        }
    }

    let mut panel_surfaces = BTreeMap::new();
    for entry in dto.panel_surfaces {
        let surface = build_surface(entry.surface)?;
        if panel_surfaces
            .insert(PanelId(entry.panel), surface)
            .is_some()
        {
            return Err(Error::InvariantViolation(InvariantViolation::SurfaceDef));
        }
    }

    let studio_flags = match dto.studio_flags {
        Some(flags_dto) => ProjectStudioFlags {
            metronome_enabled: flags_dto.metronome_enabled,
            automation_write_enabled: flags_dto.automation_write_enabled,
            groove_pct: flags_dto.groove_pct,
            key_signature: flags_dto.key_signature.map(|ks| KeySignatureSpec {
                root_pitch_class: ks.root_pitch_class,
                scale_code: ks.scale_code,
            }),
            snap_division: flags_dto.snap_division,
            grid_division: flags_dto.grid_division,
            comp_settings: CompSettings {
                crossfade_ms: flags_dto.comp_settings.crossfade_ms,
                curve: flags_dto.comp_settings.curve,
                zero_cross: flags_dto.comp_settings.zero_cross,
                auto_xfade: flags_dto.comp_settings.auto_xfade,
                hide_unused: flags_dto.comp_settings.hide_unused,
            },
        },
        None => ProjectStudioFlags::default(),
    };

    let mut track_ui = BTreeMap::new();
    for entry in dto.track_ui {
        let ui = TrackUiMeta {
            hue_index: entry.hue_index,
            custom_color: entry.custom_color,
            folded: entry.folded,
            automation_open: entry.automation_open,
            active_automation_target: entry
                .active_automation_target
                .map(build_target)
                .transpose()?,
        };
        if !ui.is_default() && track_ui.insert(TrackId(entry.track), ui).is_some() {
            return Err(Error::InvariantViolation(InvariantViolation::StudioState));
        }
    }

    let mut track_io = BTreeMap::new();
    for entry in dto.track_io {
        let io = TrackIoRoute {
            input: match entry.input {
                TrackInputSourceDto::None => TrackInputSource::None,
                TrackInputSourceDto::AllMidi { channel } => TrackInputSource::AllMidi { channel },
                TrackInputSourceDto::StereoAudio { pair } => TrackInputSource::StereoAudio { pair },
                TrackInputSourceDto::MonoAudio { channel } => {
                    TrackInputSource::MonoAudio { channel }
                }
                TrackInputSourceDto::TrackOutput { track } => TrackInputSource::TrackOutput {
                    track: TrackId(track),
                },
            },
            output: match entry.output {
                TrackOutputDestDto::ParentOrMaster => TrackOutputDest::ParentOrMaster,
                TrackOutputDestDto::Master => TrackOutputDest::Master,
                TrackOutputDestDto::Track { track } => TrackOutputDest::Track(TrackId(track)),
                TrackOutputDestDto::HardwareStereo { pair } => {
                    TrackOutputDest::HardwareStereo { pair }
                }
                TrackOutputDestDto::None => TrackOutputDest::None,
            },
            sidechain_source: entry.sidechain_source.map(TrackId),
        };
        io.validate()?;
        if !io.is_default() && track_io.insert(TrackId(entry.track), io).is_some() {
            return Err(Error::InvariantViolation(InvariantViolation::TrackIo));
        }
    }

    let mut clip_colors = BTreeMap::new();
    for entry in dto.clip_colors {
        if clip_colors
            .insert(ClipId(entry.clip), entry.color)
            .is_some()
        {
            return Err(Error::InvariantViolation(InvariantViolation::StudioState));
        }
    }

    let meta = ProductionMeta {
        clip_mix,
        note_expressions,
        curve_lanes,
        clip_warps,
        device_surfaces,
        panel_surfaces,
        studio_flags,
        track_ui,
        track_io,
        clip_colors,
    };
    meta.validate()?;
    Ok(meta)
}

pub(crate) fn surface_from_panel(panel: &Panel) -> Result<Option<SurfaceDef>> {
    let Some(object) = panel.blob.as_object() else {
        return Ok(None);
    };
    if let Some(surface_val) = object.get("surface") {
        let dto: SurfaceDefDto = serde_json::from_value(surface_val.clone())?;
        return build_surface(dto).map(Some);
    }
    let Some(grid) = object.get("grid").and_then(Value::as_object) else {
        return Ok(None);
    };
    if grid.get("v").and_then(Value::as_u64) != Some(1) {
        return Ok(None);
    }
    let Some(columns) = grid
        .get("columns")
        .and_then(Value::as_u64)
        .and_then(|c| u16::try_from(c).ok())
    else {
        return Ok(None);
    };
    let Some(cells) = grid.get("cells").and_then(Value::as_object) else {
        return Ok(None);
    };
    let binding_map: BTreeMap<&str, &ParamKey> = panel
        .bindings
        .iter()
        .map(|binding| (binding.control.as_str(), &binding.exposed))
        .collect();

    let mut controls = Vec::with_capacity(cells.len());
    let mut max_row: u16 = 0;
    for (control_name, cell) in cells {
        let Some(col) = cell
            .get("x")
            .and_then(Value::as_u64)
            .and_then(|x| u16::try_from(x).ok())
        else {
            continue;
        };
        let Some(row) = cell
            .get("y")
            .and_then(Value::as_u64)
            .and_then(|y| u16::try_from(y).ok())
        else {
            continue;
        };
        max_row = max_row.max(row);
        controls.push(SurfaceControlDef {
            kind: SurfaceWidgetKind::Knob,
            col,
            row,
            col_span: 1,
            row_span: 1,
            target_param: binding_map.get(control_name.as_str()).copied().cloned(),
            label: control_name.clone(),
        });
    }
    let rows = max_row.saturating_add(1).max(1);
    SurfaceDef::new(columns, rows, controls).map(Some)
}

pub(crate) fn surface_to_panel_blob(surface: &SurfaceDef) -> Value {
    let dto = surface_dto(surface);
    json!({
        "surface": serde_json::to_value(dto).expect("SurfaceDefDto serialization is infallible"),
    })
}
