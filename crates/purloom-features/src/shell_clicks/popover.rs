//! Popover, color picker, menu, right-click context menu, inline numeric entry,
//! and floating peek click handlers.

use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui_core::{
    place_popover, radius, type_scale, AmbientMode, CursorIcon, HitRegion, HitStack, InputState,
    Key, Modifiers, OverlayId, OverlayStack, PeekTarget, Sense, Side, TextAlign, WidgetId,
    WorkspaceMsg, ZLayer, PPQ,
};
use purloom_widgets::field::{
    draw_inline_numeric_edit, parse_numeric_entry, InlineNumericEdit, NumericDomain,
};
use purloom_widgets::{
    db_to_fader_norm, draw_float_glass, fader_norm_to_db, FloatGlassOptions, PaintCtx,
};

use crate::arranger::{self, ArrangerLayout};
use crate::comping;
use crate::device_dock::{self, DockLayout};
use crate::inspector;
use crate::mixer;
use crate::peek::{self, PeekLayout};
use crate::piano_roll::{self, PianoRollLayout};
use crate::shell::dispatch::format_param_readout;
use crate::shell::{
    color_picker_swatch_color, inspector_auto_targets, inspector_output_options, ActivePopover,
    V2Workbench, ADD_DEVICE_MENU_ITEMS, AUTO_MODE_OPTIONS, ENGINE_BUFFER_SIZES,
    ENGINE_SAMPLE_RATES, HYBRID_AUDIO_OPTIONS, HYBRID_MIDI_OPTIONS, ID_COLOR_APPLY_TRACK,
    ID_COLOR_DEFAULT, ID_COLOR_SWATCH_BASE, ID_MENU_ITEM_BASE, ID_PEEK_XFADE_LEN, ID_POPOVER_BG,
    ID_WAV_RATE_ITEM_BASE, INPUT_OPTIONS, THEME_MENU_ITEMS, WAV_MENU_RATES,
};
use crate::snapshot::{
    format_hybrid_input_label, split_hybrid_input_labels, ControlPhase, CrossfadeCurve,
    DeviceParamVm, TrackKindVm, V2Action,
};
use crate::topbar;

// Seam constants for `shell.rs` overlay / hit / paint integration.
#[allow(dead_code)]
pub(crate) const OVL_CONTEXT_MENU: OverlayId = OverlayId(1_000_010);
pub(crate) const ID_CONTEXT_MENU_BG: WidgetId = WidgetId::named("shell.context_menu.bg");
#[allow(dead_code)]
pub(crate) const ID_CONTEXT_MENU_ITEM_BASE: WidgetId = WidgetId::named("shell.context_menu.item");
#[allow(dead_code)]
pub(crate) const ID_INLINE_NUMERIC_EDIT: WidgetId = WidgetId::named("shell.inline_numeric_edit");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LayerCellRef {
    owner_id: u64,
    layer_index: usize,
    gain_node_id: u64,
    stage_index: usize,
    node_id: u64,
}

impl LayerCellRef {
    fn id(self) -> WidgetId {
        device_dock::ID_CONTAINER_CELL_BASE.child((self.owner_id << 24) ^ self.node_id)
    }

    fn resolve(
        self,
        vm: &crate::snapshot::StudioViewModel,
    ) -> Option<(
        &crate::snapshot::DeviceVm,
        &crate::snapshot::ContainerCellVm,
    )> {
        let dev = vm.devices.iter().find(|dev| dev.id == self.owner_id)?;
        let layer = dev.container.as_ref()?.layers.get(self.layer_index)?;
        let cell = layer.cells.get(self.stage_index)?;
        (layer.effect_target == Some(self.gain_node_id) && cell.node_id == self.node_id)
            .then_some((dev, cell))
    }
}

/// Target entity for right-click context menus (`[B5]`).
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ContextTarget {
    InstrumentVoice {
        owner_id: u64,
        target: crate::snapshot::InstrumentVoiceTarget,
    },
    LayerFx {
        owner_id: u64,
        layer_index: usize,
        gain_node_id: u64,
    },
    LayerCell(LayerCellRef),
    DeviceParam {
        device_id: u64,
        param_id: u64,
        param_key: String,
        label: String,
    },
    TrackGain {
        track_id: u64,
    },
    TrackPan {
        track_id: u64,
    },
    SendKnob {
        track_id: u64,
        send_idx: usize,
        send_id: u64,
    },
    Bpm,
    Groove,
    ClipGain {
        clip_id: u64,
        is_comp: bool,
    },
    ClipTranspose {
        clip_id: u64,
    },
    Clip {
        clip_id: u64,
        track_id: u64,
        split_tick: i64,
    },
    Track {
        track_id: u64,
    },
    MidiNote {
        clip_id: u64,
        note_id: u64,
    },
}

/// Action identifiers rendered inside a `ZLayer::Popover` context menu (`[B5]`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ContextMenuActionId {
    AddVoice(purloom_widgets::OscWave),
    AppendEffect(&'static str),
    ToggleLayerCell,
    EditLayerParam(&'static str),
    RemoveLayerCell,
    Automate,
    Modulate,
    ResetToDefault,
    CopyValue,
    PasteValue,
    Split,
    Consolidate,
    Bounce,
    Color,
    Delete,
    QuantizeNotes,
    ResetNoteVelocity,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ContextMenuItem {
    pub action: ContextMenuActionId,
    pub label: &'static str,
    pub shortcut: &'static str,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ContextMenuState {
    pub target: ContextTarget,
    pub anchor: Rect,
    pub items: Vec<ContextMenuItem>,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub(crate) struct ContextMenuLayout {
    pub overlay_id: OverlayId,
    pub rect: Rect,
    pub anchor: Rect,
    pub items: Vec<(Rect, ContextMenuItem)>,
    pub layer_label: Option<String>,
}

/// Target control bound to an inline direct keyboard numeric edit session (`[B4]`).
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum NumericEditTarget {
    LayerParam {
        cell: LayerCellRef,
        key: &'static str,
        label: &'static str,
        caption: String,
        initial_norm: f32,
    },
    LayerGain {
        owner_id: u64,
        gain_node_id: u64,
    },
    DeviceParam {
        device_id: u64,
        param_id: u64,
        param_key: String,
        initial_norm: f32,
        address: Option<crate::snapshot::DeviceParamAddress>,
        initial_text: String,
        field: WidgetId,
    },
    Bpm,
    Groove,
    TrackGain {
        track_id: u64,
        field: WidgetId,
    },
    TrackPan {
        track_id: u64,
    },
    SendKnob {
        track_id: u64,
        send_idx: usize,
        send_id: u64,
    },
    ClipGain {
        clip_id: u64,
        is_comp: bool,
    },
    ClipTranspose {
        clip_id: u64,
    },
    ClipFade {
        clip_id: u64,
        is_fade_in: bool,
        is_comp: bool,
    },
    CompXfade,
}

#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct InlineNumericSession {
    pub target: NumericEditTarget,
    pub rect: Rect,
    pub edit: InlineNumericEdit,
}

impl InlineNumericSession {
    pub(crate) fn knob_hint(&self, vm: &crate::StudioViewModel) -> Option<String> {
        let NumericEditTarget::DeviceParam {
            device_id,
            param_id,
            address,
            initial_norm,
            initial_text,
            ..
        } = &self.target
        else {
            return None;
        };
        let unit = vm.device_units.get(&(*device_id, *param_id))?;
        let dev = vm.devices.iter().find(|d| d.id == *device_id)?;
        let p = dev.params.iter().find(|p| p.id == *param_id)?;
        let preview = if *address != Some(unit.address()) || *initial_norm != p.value {
            "参数已变更 · Esc 取消".to_owned()
        } else if self.edit.buffer.trim() == initial_text.trim() {
            format!("{} · Esc 取消", p.readout)
        } else if let Some(n) = self.edit.parsed().and_then(|v| unit.normalize(v)) {
            format!("{} · Enter 确认 · Esc 取消", unit.reading(n))
        } else {
            "检查数值或单位 · Esc 取消".to_owned()
        };
        Some(format!("{} › {} · {preview}", dev.name, p.label))
    }
}

fn color_to_rgba_u8(c: purloom_gfx::Color) -> [u8; 4] {
    [
        (c.r.clamp(0.0, 1.0) * 255.0).round() as u8,
        (c.g.clamp(0.0, 1.0) * 255.0).round() as u8,
        (c.b.clamp(0.0, 1.0) * 255.0).round() as u8,
        (c.a.clamp(0.0, 1.0) * 255.0).round() as u8,
    ]
}

fn param_unit_tag(p: &DeviceParamVm) -> &'static str {
    let u = p.unit.trim().to_ascii_lowercase();
    if !u.is_empty() {
        if u == "khz" {
            return "kHz";
        }
        if u == "hz" {
            return "Hz";
        }
        if u == "db" {
            return "dB";
        }
        if u == "ms" {
            return "ms";
        }
        if u == "s" || u == "sec" {
            return "s";
        }
        if u == "ct" || u == "cents" {
            return "ct";
        }
        if u == "st" || u == "semi" {
            return "st";
        }
        if u.contains(":1") || u == "ratio" {
            return ":1";
        }
        if u == "%" {
            return "%";
        }
    }
    let r = p.readout.trim();
    if r.ends_with("kHz") || r.ends_with("khz") {
        return "kHz";
    }
    if r.ends_with("Hz") || r.ends_with("hz") {
        return "Hz";
    }
    if r.ends_with("dB") || r.ends_with("db") {
        return "dB";
    }
    if r.ends_with("ms") {
        return "ms";
    }
    if r.ends_with(" s") {
        return "s";
    }
    if r.ends_with("ct") {
        return "ct";
    }
    if r.ends_with("st") {
        return "st";
    }
    if r.ends_with(":1") {
        return ":1";
    }
    if r.ends_with('%') {
        return "%";
    }
    let k = p.key.to_ascii_lowercase();
    if k.contains("cutoff") || k.contains("freq") || k.ends_with("_hz") {
        "Hz"
    } else if k.contains("gain")
        || k.contains("level")
        || k.contains("drive")
        || k.contains("threshold")
        || k.contains("makeup")
        || k.contains("knee")
        || k.contains("output")
    {
        "dB"
    } else if k.contains("attack")
        || k.contains("release")
        || k.contains("glide")
        || k.contains("predelay")
        || k.ends_with("_ms")
    {
        "ms"
    } else if k.contains("decay") || k.ends_with("_s") {
        "s"
    } else if k.contains("detune") {
        "ct"
    } else if k.contains("ratio") {
        ":1"
    } else if k == "voices" {
        "voices"
    } else {
        "%"
    }
}

fn device_entry_text(domain: NumericDomain, value: f32) -> String {
    let number = format!("{value:.4}");
    let n = number.trim_end_matches('0').trim_end_matches('.');
    let suffix = match domain {
        NumericDomain::FrequencyHz { .. } => " Hz",
        NumericDomain::Decibels { .. } => " dB",
        NumericDomain::Milliseconds { .. } => " ms",
        NumericDomain::Seconds { .. } => " s",
        NumericDomain::Percent { .. } => "%",
        NumericDomain::Ratio { .. } => ":1",
        NumericDomain::Semitones { .. } => " st",
        NumericDomain::Bpm { .. } => " BPM",
        _ => "",
    };
    format!("{n}{suffix}")
}

fn layer_param_domain(p: &DeviceParamVm, key: &str) -> (NumericDomain, f32, bool) {
    if key == "q" && p.min > 0.0 && p.max > p.min {
        return (
            NumericDomain::Unitless {
                min: p.min,
                max: p.max,
            },
            p.min * (p.max / p.min).powf(p.value),
            true,
        );
    }
    device_param_domain_and_value(p)
}

fn device_param_domain_and_value(p: &DeviceParamVm) -> (NumericDomain, f32, bool) {
    let unit = param_unit_tag(p);
    let t = p.value.clamp(0.0, 1.0);
    let has_real_range =
        p.min.is_finite() && p.max.is_finite() && p.max > p.min && (p.min != 0.0 || p.max != 1.0);
    match unit {
        "Hz" | "kHz" => {
            let is_khz = unit == "kHz" && has_real_range && p.max <= 30.0;
            let (min_hz, max_hz, is_log) = if has_real_range {
                let scale = if is_khz { 1000.0 } else { 1.0 };
                let log = p.min > 0.0 && p.max / p.min >= 10.0;
                (p.min * scale, p.max * scale, log)
            } else {
                (20.0, 20_000.0, true)
            };
            let cur_hz = if is_log && min_hz > 0.0 {
                min_hz * (max_hz / min_hz).powf(t)
            } else {
                min_hz + (max_hz - min_hz) * t
            };
            (
                NumericDomain::FrequencyHz {
                    min: min_hz,
                    max: max_hz,
                },
                cur_hz,
                is_log,
            )
        }
        "dB" => {
            let (min_db, max_db) = if has_real_range {
                (p.min, p.max)
            } else if p.bipolar {
                (-12.0, 12.0)
            } else if p.key.to_ascii_lowercase().contains("drive") {
                (0.0, 24.0)
            } else {
                (-60.0, 6.0)
            };
            let cur_db = if has_real_range {
                min_db + (max_db - min_db) * t
            } else if p.bipolar {
                (t * 2.0 - 1.0) * 12.0
            } else if p.key.to_ascii_lowercase().contains("drive") {
                t * 24.0
            } else {
                fader_norm_to_db(t)
            };
            (
                NumericDomain::Decibels {
                    min: min_db,
                    max: max_db,
                },
                cur_db,
                false,
            )
        }
        "ms" => {
            let (min_ms, max_ms) = if has_real_range {
                (p.min, p.max)
            } else {
                (0.0, 500.0)
            };
            let cur_ms = if has_real_range {
                min_ms + (max_ms - min_ms) * t
            } else {
                t * t * 500.0
            };
            (
                NumericDomain::Milliseconds {
                    min: min_ms,
                    max: max_ms,
                },
                cur_ms,
                false,
            )
        }
        "s" => {
            let (min_s, max_s) = if has_real_range {
                (p.min, p.max)
            } else {
                (0.1, 10.0)
            };
            (
                NumericDomain::Seconds {
                    min: min_s,
                    max: max_s,
                },
                min_s + (max_s - min_s) * t,
                false,
            )
        }
        "ct" => {
            let (min_ct, max_ct) = if has_real_range {
                (p.min, p.max)
            } else if p.bipolar {
                (-50.0, 50.0)
            } else {
                (0.0, 20.0)
            };
            (
                NumericDomain::Cents {
                    min: min_ct,
                    max: max_ct,
                },
                min_ct + (max_ct - min_ct) * t,
                false,
            )
        }
        "st" => {
            let (min_st, max_st) = if has_real_range {
                (p.min, p.max)
            } else {
                (-24.0, 24.0)
            };
            (
                NumericDomain::Semitones {
                    min: min_st,
                    max: max_st,
                },
                min_st + (max_st - min_st) * t,
                false,
            )
        }
        ":1" => {
            let (min_r, max_r) = if has_real_range {
                (p.min, p.max)
            } else {
                (1.0, 20.0)
            };
            (
                NumericDomain::Ratio {
                    min: min_r,
                    max: max_r,
                },
                min_r + (max_r - min_r) * t,
                false,
            )
        }
        "voices" => {
            let (min_v, max_v) = if has_real_range {
                (p.min, p.max)
            } else {
                (1.0, 8.0)
            };
            (
                NumericDomain::Scalar {
                    min: min_v,
                    max: max_v,
                },
                min_v + (max_v - min_v) * t,
                false,
            )
        }
        _ => {
            let (min_p, max_p) = if has_real_range && p.max > 1.5 {
                (p.min, p.max)
            } else {
                (0.0, 100.0)
            };
            (
                NumericDomain::Percent {
                    min: min_p,
                    max: max_p,
                },
                min_p + (max_p - min_p) * t,
                false,
            )
        }
    }
}

#[allow(dead_code)]
fn device_param_value_to_norm(
    p: &DeviceParamVm,
    parsed: f32,
    is_log: bool,
    domain: NumericDomain,
) -> f32 {
    let has_real_range =
        p.min.is_finite() && p.max.is_finite() && p.max > p.min && (p.min != 0.0 || p.max != 1.0);
    match domain {
        NumericDomain::FrequencyHz { min, max } | NumericDomain::Unitless { min, max } => {
            if is_log && min > 0.0 && max > min {
                ((parsed.clamp(min, max) / min).ln() / (max / min).ln()).clamp(0.0, 1.0)
            } else if max > min {
                ((parsed - min) / (max - min)).clamp(0.0, 1.0)
            } else {
                p.value
            }
        }
        NumericDomain::Decibels { min, max } => {
            if !has_real_range && !p.bipolar && !p.key.to_ascii_lowercase().contains("drive") {
                db_to_fader_norm(parsed)
            } else if max > min {
                ((parsed - min) / (max - min)).clamp(0.0, 1.0)
            } else {
                p.value
            }
        }
        NumericDomain::Milliseconds { min, max } if !has_real_range && max > min => {
            (parsed.clamp(min, max) / max).sqrt().clamp(0.0, 1.0)
        }
        NumericDomain::Scalar { min, max }
        | NumericDomain::Percent { min, max }
        | NumericDomain::Milliseconds { min, max }
        | NumericDomain::Seconds { min, max }
        | NumericDomain::Cents { min, max }
        | NumericDomain::Semitones { min, max }
        | NumericDomain::Ratio { min, max }
        | NumericDomain::Bpm { min, max } => {
            if max > min {
                ((parsed - min) / (max - min)).clamp(0.0, 1.0)
            } else {
                p.value
            }
        }
        NumericDomain::Normalized => parsed.clamp(0.0, 1.0),
        NumericDomain::MidiNote => (parsed / 127.0).clamp(0.0, 1.0),
    }
}

/// Computes `ZLayer::Popover` placement for an active right-click context menu (`[B5]`).
#[allow(dead_code)]
pub(crate) fn layout_context_menu(menu: &ContextMenuState, win: Rect) -> ContextMenuLayout {
    let row_h = 26.0;
    let pad = 6.0;
    let width = 186.0_f32;
    let h = pad * 2.0 + (menu.items.len().max(1) as f32) * row_h;
    let placed = place_popover(menu.anchor, (width, h), win, Side::Right, 4.0, 8.0);
    let mut items = Vec::with_capacity(menu.items.len());
    for (idx, &item) in menu.items.iter().enumerate() {
        let ir = Rect::new(
            placed.rect.x + pad,
            placed.rect.y + pad + idx as f32 * row_h,
            placed.rect.width - pad * 2.0,
            row_h,
        );
        items.push((ir, item));
    }
    ContextMenuLayout {
        overlay_id: OVL_CONTEXT_MENU,
        rect: placed.rect,
        anchor: menu.anchor,
        layer_label: match menu.target {
            ContextTarget::InstrumentVoice { .. } => Some("选择波形".to_owned()),
            ContextTarget::LayerFx { layer_index, .. } => {
                Some(format!("L{} 追加", layer_index + 1))
            }
            ContextTarget::LayerCell(cell) => Some(format!(
                "L{} · 第 {} 格",
                cell.layer_index + 1,
                cell.stage_index + 1
            )),
            _ => None,
        },
        items,
    }
}

/// Registers `ZLayer::Popover` hit regions for a context menu so outside clicks dismiss
/// cleanly and clicks on the menu background/disabled items never fall through.
#[allow(dead_code)]
pub(crate) fn register_context_menu_hits(layout: &ContextMenuLayout, hits: &mut HitStack) {
    hits.add(HitRegion::new(ID_CONTEXT_MENU_BG, layout.rect, Sense::CLICK).layer(ZLayer::Popover));
    for (idx, (ir, item)) in layout.items.iter().enumerate() {
        let mut region = HitRegion::new(
            ID_CONTEXT_MENU_ITEM_BASE.child(idx as u64),
            *ir,
            Sense::CLICK | Sense::FOCUS,
        )
        .layer(ZLayer::Popover);
        if item.enabled {
            region = region.cursor(CursorIcon::Pointer);
        }
        hits.add(region);
    }
}

/// Paints a crisp themed `ZLayer::Popover` context menu using `FloatGlass`.
#[allow(dead_code)]
pub(crate) fn paint_context_menu(
    ctx: &mut PaintCtx<'_>,
    layout: &ContextMenuLayout,
    input: &InputState,
    opaque_over_glass: bool,
) {
    let pal = ctx.palette;
    let opts = FloatGlassOptions {
        radius: radius::FLOAT,
        opaque_over_glass,
        reduce_transparency: ctx.reduce_transparency,
        ..FloatGlassOptions::default()
    };
    draw_float_glass(layout.rect, opts, pal, ctx.craft, ctx.cmds);
    for (idx, (ir, item)) in layout.items.iter().enumerate() {
        let wid = ID_CONTEXT_MENU_ITEM_BASE.child(idx as u64);
        let hovered = item.enabled && input.hovered() == Some(wid);
        let focused = item.enabled && layout.layer_label.is_some() && input.focus() == Some(wid);
        let pressed = item.enabled && input.is_pressed(wid);
        if hovered || pressed || focused {
            ctx.cmds.push(Command::RoundedRect {
                rect: *ir,
                radii: [radius::CONTROL; 4],
                fill: if pressed {
                    pal.sheet_3
                } else if hovered {
                    pal.select.with_alpha(0.16)
                } else {
                    Color::TRANSPARENT
                },
                border_width: if focused { 1.0 } else { 0.0 },
                border_color: if focused {
                    pal.select
                } else {
                    Color::TRANSPARENT
                },
            });
        }
        let fg = if item.enabled {
            if matches!(
                item.action,
                ContextMenuActionId::Delete | ContextMenuActionId::RemoveLayerCell
            ) && (hovered || focused)
            {
                pal.record
            } else {
                pal.ink
            }
        } else {
            pal.muted
        };
        let text_w = if item.shortcut.is_empty() {
            ir.width - 16.0
        } else {
            (ir.width * 0.62).max(40.0)
        };
        let label = layout
            .layer_label
            .as_ref()
            .map(|prefix| format!("{prefix} · {}", item.label));
        ctx.text.draw_label(
            label.as_deref().unwrap_or(item.label),
            &type_scale::BODY_12,
            Rect::new(ir.x + 8.0, ir.y, text_w, ir.height),
            TextAlign::Start,
            fg,
            ctx.cmds,
        );
        if !item.shortcut.is_empty() {
            ctx.text.draw_label(
                item.shortcut,
                &type_scale::CAPTION_10,
                Rect::new(
                    ir.x + 8.0 + text_w,
                    ir.y,
                    (ir.width - 16.0 - text_w).max(0.0),
                    ir.height,
                ),
                TextAlign::End,
                pal.muted,
                ctx.cmds,
            );
        }
    }
}

/// Dismisses an active `OVL_CONTEXT_MENU` when clicking outside its rect/anchor.
#[allow(dead_code)]
pub(crate) fn dismiss_context_menu_on_outside_click(
    overlays: &mut OverlayStack,
    pos: Point,
    menu: &mut Option<ContextMenuState>,
) -> bool {
    let closed = overlays.click_outside(pos);
    if closed.contains(&OVL_CONTEXT_MENU) {
        *menu = None;
        true
    } else {
        false
    }
}

/// Registers hit region for an active inline numeric edit field on `ZLayer::Popover`.
#[allow(dead_code)]
pub(crate) fn register_inline_numeric_hits(session: &InlineNumericSession, hits: &mut HitStack) {
    if !session.rect.is_empty() {
        hits.add(
            HitRegion::new(
                ID_INLINE_NUMERIC_EDIT,
                session.rect,
                Sense::CLICK | Sense::FOCUS,
            )
            .layer(ZLayer::Popover)
            .cursor(CursorIcon::Text),
        );
    }
}

/// Paints an active inline numeric edit box over its target parameter rect.
#[allow(dead_code)]
pub(crate) fn paint_inline_numeric_session(ctx: &mut PaintCtx<'_>, session: &InlineNumericSession) {
    draw_inline_numeric_edit(ctx, session.rect, &session.edit);
    if let NumericEditTarget::LayerParam { label, caption, .. } = &session.target {
        let typed = ctx
            .text
            .measure(&session.edit.buffer, &type_scale::READOUT_11)
            .0;
        let available = session.rect.width - typed - 24.0;
        if let Some(text) = [caption.as_str(), *label]
            .into_iter()
            .find(|s| ctx.text.measure(s, &type_scale::CAPTION_10).0 <= available)
        {
            ctx.text.draw_label(
                text,
                &type_scale::CAPTION_10,
                session.rect.inflate_xy(-7.0, -2.0),
                TextAlign::End,
                ctx.palette.muted,
                ctx.cmds,
            );
        }
    }
}

impl V2Workbench {
    /// The badge is visible and keyboard-accessible; secondary + is a shortcut to the same menu.
    fn layer_fx_target(
        id: WidgetId,
        dock: &DockLayout,
        secondary: bool,
    ) -> Option<(ContextTarget, Rect)> {
        for card in &dock.cards {
            let Some(matrix) = &card.container_matrix else {
                continue;
            };
            if id == device_dock::ID_CONTAINER_ADD_LAYER_BASE.child(card.device_id) {
                return Some((
                    ContextTarget::InstrumentVoice {
                        owner_id: card.device_id,
                        target: matrix.voice_target?,
                    },
                    matrix.add_layer_btn,
                ));
            }
            for row in &matrix.rows {
                let Some((badge, gain_node_id)) = row.effect_menu else {
                    continue;
                };
                let layer_index = row.layer_index;
                let owner_id = card.device_id;
                let plus = device_dock::ID_CONTAINER_ADD_STAGE_BASE
                    .child((owner_id << 8) | layer_index as u64);
                if secondary {
                    if let Some(cell) = matrix.cells.iter().find(|cell| {
                        cell.layer_index == layer_index
                            && id
                                == device_dock::ID_CONTAINER_CELL_BASE
                                    .child((owner_id << 24) ^ cell.node_id)
                    }) {
                        return Some((
                            ContextTarget::LayerCell(LayerCellRef {
                                owner_id,
                                layer_index,
                                gain_node_id,
                                stage_index: cell.stage_index,
                                node_id: cell.node_id,
                            }),
                            cell.rect,
                        ));
                    }
                }
                if id == badge || (secondary && id == plus) {
                    let anchor = if id == badge {
                        row.badge_rect
                    } else {
                        row.add_stage_btn
                    };
                    return Some((
                        ContextTarget::LayerFx {
                            owner_id,
                            layer_index,
                            gain_node_id,
                        },
                        anchor,
                    ));
                }
            }
        }
        None
    }

    pub(crate) fn show_layer_effect_menu(
        &mut self,
        id: WidgetId,
        dock: &DockLayout,
        keyboard: bool,
    ) -> bool {
        let Some((target, anchor)) = Self::layer_fx_target(id, dock, keyboard) else {
            return false;
        };
        self.popover = ActivePopover::None;
        self.context_menu = Some(self.build_context_menu(target, anchor, false));
        self.input
            .set_focus(Some(ID_CONTEXT_MENU_ITEM_BASE.child(0)), &mut Vec::new());
        true
    }

    fn layer_menu_origin(target: &ContextTarget) -> Option<(WidgetId, WidgetId)> {
        Some(match *target {
            ContextTarget::InstrumentVoice { owner_id, .. } => {
                let button = device_dock::ID_CONTAINER_ADD_LAYER_BASE.child(owner_id);
                (button, button)
            }
            ContextTarget::LayerFx {
                owner_id,
                gain_node_id,
                ..
            } => {
                let badge =
                    device_dock::ID_CONTAINER_LAYER_FX_BASE.child((owner_id << 24) ^ gain_node_id);
                (badge, badge)
            }
            ContextTarget::LayerCell(cell) => (
                device_dock::ID_CONTAINER_LAYER_FX_BASE
                    .child((cell.owner_id << 24) ^ cell.gain_node_id),
                cell.id(),
            ),
            _ => return None,
        })
    }

    fn finish_layer_menu(&mut self, act: ContextMenuActionId, badge: WidgetId, origin: WidgetId) {
        let next = if self.inline_edit.is_some() {
            ID_INLINE_NUMERIC_EDIT
        } else if act == ContextMenuActionId::RemoveLayerCell {
            badge
        } else {
            origin
        };
        self.input.set_focus(Some(next), &mut Vec::new());
    }

    pub(crate) fn handle_layer_effect_key(
        &mut self,
        key: Key,
        mods: Modifiers,
        actions: &mut Vec<V2Action>,
    ) -> bool {
        let Some(menu) = self.context_menu.as_ref() else {
            return false;
        };
        let Some((badge, origin)) = Self::layer_menu_origin(&menu.target) else {
            return false;
        };
        let id = |idx: usize| ID_CONTEXT_MENU_ITEM_BASE.child(idx as u64);
        let len = menu.items.len();
        let focused = (0..len).find(|&i| self.input.focus() == Some(id(i)));
        match key {
            Key::Up | Key::Down | Key::Tab => {
                let backwards = key == Key::Up || (key == Key::Tab && mods.shift);
                let i = match focused {
                    Some(current) if backwards => (current + len - 1) % len,
                    Some(current) => (current + 1) % len,
                    None if backwards => len - 1,
                    None => 0,
                };
                self.input.set_focus(Some(id(i)), &mut Vec::new());
            }
            Key::Enter | Key::Space => {
                if let Some(i) = focused {
                    let target = menu.target.clone();
                    let act = menu.items[i].action;
                    self.context_menu = None;
                    self.execute_context_menu_action(&target, act, &mut None, actions);
                    self.finish_layer_menu(act, badge, origin);
                }
            }
            Key::Escape => {
                self.context_menu = None;
                self.input.set_focus(Some(origin), &mut Vec::new());
            }
            _ => {}
        }
        true
    }

    pub(crate) fn resolve_press_context_target(
        &self,
        id: WidgetId,
        pos: Point,
        arr_l: &Option<ArrangerLayout>,
        pr_l: &Option<PianoRollLayout>,
        dock_l: &Option<DockLayout>,
    ) -> Option<(ContextTarget, Rect)> {
        if let Some(target) = dock_l
            .as_ref()
            .and_then(|dock| Self::layer_fx_target(id, dock, true))
        {
            return Some(target);
        }
        let hit_rect = |wid: WidgetId| -> Rect {
            self.hits
                .get(wid)
                .map_or_else(|| Rect::new(pos.x, pos.y, 1.0, 1.0), |h| h.rect)
        };

        for dev in &self.vm.devices {
            for p in &dev.params {
                if id == device_dock::ID_DEV_PARAM_BASE.child(p.id)
                    || id == peek::ID_PEEK_KNOB_BASE.child(p.id)
                {
                    let anchor = dock_l
                        .as_ref()
                        .and_then(|dl| {
                            dl.cards
                                .iter()
                                .find(|c| c.device_id == dev.id)
                                .and_then(|c| c.knob_rects.iter().find(|&&(pid, _)| pid == p.id))
                                .map(|&(_, r)| r)
                        })
                        .unwrap_or_else(|| hit_rect(id));
                    return Some((
                        ContextTarget::DeviceParam {
                            device_id: dev.id,
                            param_id: p.id,
                            param_key: p.key.clone(),
                            label: p.label.clone(),
                        },
                        anchor,
                    ));
                }
            }
        }

        if id == topbar::ID_BPM_FIELD {
            return Some((ContextTarget::Bpm, hit_rect(id)));
        }
        if id == topbar::ID_GROOVE || id == inspector::ID_INSP_GROOVE {
            return Some((ContextTarget::Groove, hit_rect(id)));
        }
        if id == inspector::ID_INSP_CLIP_GAIN
            || id == device_dock::ID_CLIP_DOCK_GAIN
            || id == comping::ID_COMP_SCRUB_GAIN
        {
            if let Some(cid) = self.vm.clip_edit_target().map(|c| c.id) {
                return Some((
                    ContextTarget::ClipGain {
                        clip_id: cid,
                        is_comp: id == comping::ID_COMP_SCRUB_GAIN,
                    },
                    hit_rect(id),
                ));
            }
        }
        if id == inspector::ID_INSP_CLIP_TRANSPOSE || id == device_dock::ID_CLIP_DOCK_TRANSPOSE {
            if let Some(cid) = self.vm.clip_edit_target().map(|c| c.id) {
                return Some((ContextTarget::ClipTranspose { clip_id: cid }, hit_rect(id)));
            }
        }

        let sel_tid = self.vm.selected_track_id;
        for (send_idx, s) in self.vm.sends.iter().enumerate() {
            if id == inspector::ID_SEND_KNOB_BASE.child(s.id) {
                return Some((
                    ContextTarget::SendKnob {
                        track_id: sel_tid,
                        send_idx,
                        send_id: s.id,
                    },
                    hit_rect(id),
                ));
            }
        }

        if let Some(mx) = dock_l.as_ref().and_then(|d| d.mixer.as_ref()) {
            for st in &mx.strips {
                if id == mixer::ID_MIX_FADER_BASE.child(st.track_id) {
                    return Some((
                        ContextTarget::TrackGain {
                            track_id: st.track_id,
                        },
                        st.fader_rect,
                    ));
                }
                if id == mixer::ID_MIX_PAN_BASE.child(st.track_id) {
                    return Some((
                        ContextTarget::TrackPan {
                            track_id: st.track_id,
                        },
                        st.pan_rect,
                    ));
                }
                if id == mixer::ID_MIX_FX_BASE.child(st.track_id) {
                    return Some((
                        ContextTarget::SendKnob {
                            track_id: st.track_id,
                            send_idx: 0,
                            send_id: 0,
                        },
                        st.fx_rect.unwrap_or_else(|| hit_rect(id)),
                    ));
                }
                if id == mixer::ID_MIX_ROOM_BASE.child(st.track_id) {
                    return Some((
                        ContextTarget::SendKnob {
                            track_id: st.track_id,
                            send_idx: 1,
                            send_id: 0,
                        },
                        st.room_rect.unwrap_or_else(|| hit_rect(id)),
                    ));
                }
                if id == mixer::ID_MIX_STRIP_BASE.child(st.track_id) {
                    return Some((
                        ContextTarget::Track {
                            track_id: st.track_id,
                        },
                        Rect::new(pos.x, pos.y, 1.0, 1.0),
                    ));
                }
            }
        }

        if let Some(al) = arr_l {
            for row in &al.rows {
                if id == arranger::ID_GAIN_BASE.child(row.track_id) {
                    return Some((
                        ContextTarget::TrackGain {
                            track_id: row.track_id,
                        },
                        row.gain_slider.unwrap_or_else(|| hit_rect(id)),
                    ));
                }
                if id == arranger::ID_TRACK_BASE.child(row.track_id) {
                    return Some((
                        ContextTarget::Track {
                            track_id: row.track_id,
                        },
                        Rect::new(pos.x, pos.y, 1.0, 1.0),
                    ));
                }
            }
        }

        for clip in &self.vm.clips {
            if id == arranger::ID_CLIP_BASE.child(clip.id) {
                return Some((
                    ContextTarget::Clip {
                        clip_id: clip.id,
                        track_id: clip.track_id,
                        split_tick: self.arranger_click_tick(arr_l.as_ref()?, pos.x).round() as i64,
                    },
                    Rect::new(pos.x, pos.y, 1.0, 1.0),
                ));
            }
        }

        for tr in &self.vm.tracks {
            if id == arranger::ID_TRACK_BASE.child(tr.id)
                || id == mixer::ID_MIX_STRIP_BASE.child(tr.id)
            {
                return Some((
                    ContextTarget::Track { track_id: tr.id },
                    Rect::new(pos.x, pos.y, 1.0, 1.0),
                ));
            }
            if id == arranger::ID_GAIN_BASE.child(tr.id) || mixer::gain_value_id(id, tr.id) {
                return Some((ContextTarget::TrackGain { track_id: tr.id }, hit_rect(id)));
            }
        }

        if let Some(pl) = pr_l {
            for &(nid, nr) in &pl.note_rects {
                if id == piano_roll::ID_PR_NOTE_BASE.child(nid) {
                    return Some((
                        ContextTarget::MidiNote {
                            clip_id: self.vm.selected_clip_id,
                            note_id: nid,
                        },
                        nr,
                    ));
                }
            }
        } else {
            for n in &self.vm.midi_notes {
                if id == piano_roll::ID_PR_NOTE_BASE.child(n.id) {
                    return Some((
                        ContextTarget::MidiNote {
                            clip_id: self.vm.selected_clip_id,
                            note_id: n.id,
                        },
                        hit_rect(id),
                    ));
                }
            }
        }

        None
    }

    pub(crate) fn build_context_menu(
        &self,
        target: ContextTarget,
        anchor: Rect,
        has_clipboard: bool,
    ) -> ContextMenuState {
        let items = match &target {
            ContextTarget::InstrumentVoice { .. } => {
                use purloom_widgets::OscWave;
                [
                    (OscWave::Sine, "正弦波"),
                    (OscWave::Triangle, "三角波"),
                    (OscWave::Saw, "锯齿波"),
                    (OscWave::Square, "方波"),
                ]
                .into_iter()
                .map(|(wave, label)| ContextMenuItem {
                    action: ContextMenuActionId::AddVoice(wave),
                    label,
                    shortcut: "",
                    enabled: true,
                })
                .collect()
            }
            ContextTarget::LayerCell(cell) => {
                let resolved = cell.resolve(&self.vm);
                let enabled = resolved.is_some_and(|(_, c)| c.enabled);
                let mut items = vec![ContextMenuItem {
                    action: ContextMenuActionId::ToggleLayerCell,
                    label: if enabled { "旁通" } else { "启用" },
                    shortcut: "",
                    enabled: true,
                }];
                if let Some((dev, c)) = resolved {
                    for control in &c.controls {
                        if c.parameter(dev, control.key).is_some() {
                            items.push(ContextMenuItem {
                                action: ContextMenuActionId::EditLayerParam(control.key),
                                label: control.label,
                                shortcut: "",
                                enabled: true,
                            });
                        }
                    }
                }
                items.push(ContextMenuItem {
                    action: ContextMenuActionId::RemoveLayerCell,
                    label: "移除",
                    shortcut: "",
                    enabled: true,
                });
                items
            }
            ContextTarget::LayerFx { .. } => vec![
                ContextMenuItem {
                    action: ContextMenuActionId::AppendEffect("purloom.lowpass"),
                    label: "低通（转单声道）",
                    shortcut: "",
                    enabled: true,
                },
                ContextMenuItem {
                    action: ContextMenuActionId::AppendEffect("purloom.peq"),
                    label: "均衡 Peak EQ",
                    shortcut: "",
                    enabled: true,
                },
            ],
            ContextTarget::DeviceParam { .. } => vec![
                ContextMenuItem {
                    action: ContextMenuActionId::Automate,
                    label: "Automate",
                    shortcut: "A",
                    enabled: true,
                },
                ContextMenuItem {
                    action: ContextMenuActionId::Modulate,
                    label: "Modulate",
                    shortcut: "Alt+Drag",
                    enabled: true,
                },
                ContextMenuItem {
                    action: ContextMenuActionId::ResetToDefault,
                    label: "Reset to Default",
                    shortcut: "DblClick",
                    enabled: true,
                },
                ContextMenuItem {
                    action: ContextMenuActionId::CopyValue,
                    label: "Copy Value",
                    shortcut: "Ctrl+C",
                    enabled: true,
                },
                ContextMenuItem {
                    action: ContextMenuActionId::PasteValue,
                    label: "Paste Value",
                    shortcut: "Ctrl+V",
                    enabled: has_clipboard,
                },
            ],
            ContextTarget::TrackGain { .. }
            | ContextTarget::TrackPan { .. }
            | ContextTarget::SendKnob { .. }
            | ContextTarget::Bpm
            | ContextTarget::Groove
            | ContextTarget::ClipGain { .. }
            | ContextTarget::ClipTranspose { .. } => vec![
                ContextMenuItem {
                    action: ContextMenuActionId::Automate,
                    label: "Automate",
                    shortcut: "A",
                    enabled: matches!(
                        target,
                        ContextTarget::TrackGain { .. } | ContextTarget::TrackPan { .. }
                    ),
                },
                ContextMenuItem {
                    action: ContextMenuActionId::Modulate,
                    label: "Modulate",
                    shortcut: "",
                    enabled: false,
                },
                ContextMenuItem {
                    action: ContextMenuActionId::ResetToDefault,
                    label: "Reset to Default",
                    shortcut: "DblClick",
                    enabled: true,
                },
                ContextMenuItem {
                    action: ContextMenuActionId::CopyValue,
                    label: "Copy Value",
                    shortcut: "Ctrl+C",
                    enabled: true,
                },
                ContextMenuItem {
                    action: ContextMenuActionId::PasteValue,
                    label: "Paste Value",
                    shortcut: "Ctrl+V",
                    enabled: has_clipboard,
                },
            ],
            ContextTarget::Clip { .. } | ContextTarget::Track { .. } => vec![
                ContextMenuItem {
                    action: ContextMenuActionId::Split,
                    label: "分割",
                    shortcut: "S",
                    enabled: matches!(target, ContextTarget::Clip { .. })
                        || self.vm.selected_clip_id != 0,
                },
                ContextMenuItem {
                    action: ContextMenuActionId::Consolidate,
                    label: "合并片段",
                    shortcut: "Ctrl+J",
                    enabled: !self.vm.clips.is_empty(),
                },
                ContextMenuItem {
                    action: ContextMenuActionId::Bounce,
                    label: "并轨",
                    shortcut: "",
                    enabled: true,
                },
                ContextMenuItem {
                    action: ContextMenuActionId::Color,
                    label: "颜色",
                    shortcut: "",
                    enabled: true,
                },
                ContextMenuItem {
                    action: ContextMenuActionId::Delete,
                    label: "删除",
                    shortcut: "Del",
                    enabled: true,
                },
            ],
            ContextTarget::MidiNote { .. } => vec![
                ContextMenuItem {
                    action: ContextMenuActionId::QuantizeNotes,
                    label: "Quantize",
                    shortcut: "Q",
                    enabled: true,
                },
                ContextMenuItem {
                    action: ContextMenuActionId::ResetNoteVelocity,
                    label: "Reset Velocity",
                    shortcut: "",
                    enabled: true,
                },
                ContextMenuItem {
                    action: ContextMenuActionId::Automate,
                    label: "Automate",
                    shortcut: "",
                    enabled: true,
                },
                ContextMenuItem {
                    action: ContextMenuActionId::Delete,
                    label: "删除",
                    shortcut: "Del",
                    enabled: true,
                },
            ],
        };
        ContextMenuState {
            target,
            anchor,
            items,
        }
    }

    /// Handles right-click (`PointerButton::Secondary`) in `press.rs`: prevents drag initiation,
    /// selects the target entity, closes conflicting transient popups, and prepares the context menu.
    pub(crate) fn handle_secondary_press(
        &mut self,
        id: WidgetId,
        pos: Point,
        arr_l: &Option<ArrangerLayout>,
        pr_l: &Option<PianoRollLayout>,
        dock_l: &Option<DockLayout>,
        actions: &mut Vec<V2Action>,
    ) -> Option<ContextMenuState> {
        if matches!(
            self.popover,
            ActivePopover::ExportMenu | ActivePopover::WavRateMenu
        ) {
            return None;
        }
        self.popover = ActivePopover::None;
        self.vm.color_picker_open = false;

        let (target, anchor) = self.resolve_press_context_target(id, pos, arr_l, pr_l, dock_l)?;
        match &target {
            ContextTarget::DeviceParam { device_id, .. } => {
                if self.vm.selected_device_id != *device_id {
                    self.vm.selected_device_id = *device_id;
                    actions.push(V2Action::SelectDevice(*device_id));
                }
            }
            ContextTarget::Clip {
                clip_id, track_id, ..
            } => {
                let inside = self.vm.effective_selected_clip_ids().contains(clip_id);
                self.vm.selected_clip_id = *clip_id;
                if inside {
                    actions.push(V2Action::SelectClipForCommand(*clip_id));
                } else {
                    self.vm.selected_track_id = *track_id;
                    self.arranger_range = None;
                    actions.push(V2Action::SelectClip(*clip_id));
                }
            }
            ContextTarget::Track { track_id }
            | ContextTarget::TrackGain { track_id }
            | ContextTarget::TrackPan { track_id } => {
                if self.vm.selected_track_id != *track_id {
                    self.vm.selected_track_id = *track_id;
                    actions.push(V2Action::SelectTrack(*track_id));
                }
            }
            ContextTarget::MidiNote { note_id, .. } => {
                for n in &mut self.vm.midi_notes {
                    n.selected = n.id == *note_id;
                }
            }
            _ => {}
        }

        let menu = self.build_context_menu(target, anchor, self.param_clipboard.is_some());
        let summary = menu
            .items
            .iter()
            .filter(|i| i.enabled)
            .map(|i| i.label)
            .collect::<Vec<_>>()
            .join(" / ");
        if !summary.is_empty() {
            self.workspace.hover_hint = Some(format!("右键菜单 · {summary}"));
        }
        Some(menu)
    }

    /// Executes a chosen context menu item on `self.vm` and emits corresponding `V2Action`s.
    #[allow(dead_code)]
    pub(crate) fn execute_context_menu_action(
        &mut self,
        target: &ContextTarget,
        action: ContextMenuActionId,
        clipboard: &mut Option<f32>,
        actions: &mut Vec<V2Action>,
    ) -> bool {
        match action {
            ContextMenuActionId::AddVoice(wave) => {
                let ContextTarget::InstrumentVoice { owner_id, target } = *target else {
                    return false;
                };
                actions.push(V2Action::AddContainerVoice {
                    owner_id,
                    target,
                    wave,
                });
                true
            }
            ContextMenuActionId::EditLayerParam(key) => {
                let ContextTarget::LayerCell(cell) = *target else {
                    return false;
                };
                let Some((dev, c)) = cell.resolve(&self.vm) else {
                    return false;
                };
                let Some(p) = c.parameter(dev, key) else {
                    return false;
                };
                let Some(hit) = self.hits.get(cell.id()) else {
                    return false;
                };
                let (domain, orig, _) = layer_param_domain(p, key);
                let rect = Rect::new(
                    hit.rect.x,
                    hit.rect.y,
                    hit.rect.width.max(88.0),
                    hit.rect.height,
                );
                let label = c
                    .controls
                    .iter()
                    .find(|ctrl| ctrl.key == key)
                    .map_or("", |ctrl| ctrl.label.trim_end_matches('…'));
                self.inline_edit = Some(InlineNumericSession {
                    target: NumericEditTarget::LayerParam {
                        cell,
                        key,
                        label,
                        caption: format!("{} · {label}", c.label),
                        initial_norm: p.value,
                    },
                    rect,
                    edit: InlineNumericEdit::new(format!("{orig:.3}"), orig, domain),
                });
                true
            }
            ContextMenuActionId::ToggleLayerCell | ContextMenuActionId::RemoveLayerCell => {
                let ContextTarget::LayerCell(cell) = *target else {
                    return false;
                };
                if cell.resolve(&self.vm).is_none() {
                    return false;
                }
                let LayerCellRef {
                    owner_id, node_id, ..
                } = cell;
                actions.push(if action == ContextMenuActionId::RemoveLayerCell {
                    V2Action::RemoveContainerCell { owner_id, node_id }
                } else {
                    V2Action::ToggleContainerCellBypass { owner_id, node_id }
                });
                true
            }
            ContextMenuActionId::AppendEffect(module_kind) => {
                let ContextTarget::LayerFx {
                    owner_id,
                    layer_index,
                    gain_node_id,
                } = *target
                else {
                    return false;
                };
                if self
                    .vm
                    .devices
                    .iter()
                    .find(|dev| dev.id == owner_id)
                    .and_then(|dev| dev.container.as_ref())
                    .and_then(|rack| rack.layers.get(layer_index))
                    .is_none_or(|layer| layer.effect_target != Some(gain_node_id))
                {
                    return false;
                }
                actions.push(V2Action::AppendLayerEffect {
                    owner_id,
                    layer_index,
                    gain_node_id,
                    module_kind,
                });
                true
            }
            ContextMenuActionId::Automate => match target {
                ContextTarget::DeviceParam {
                    param_key, label, ..
                } => {
                    let tid = self.vm.selected_track_id;
                    let target_name = if label.is_empty() {
                        param_key.clone()
                    } else {
                        label.clone()
                    };
                    if let Some(tr) = self.vm.tracks.iter_mut().find(|t| t.id == tid) {
                        tr.auto_open = true;
                        tr.auto_label = target_name.clone();
                    }
                    actions.push(V2Action::SelectTrackAutomationTarget {
                        track_id: tid,
                        param: target_name,
                    });
                    true
                }
                ContextTarget::TrackGain { track_id } => {
                    if let Some(tr) = self.vm.tracks.iter_mut().find(|t| t.id == *track_id) {
                        tr.auto_open = true;
                        tr.auto_label = "Volume".to_owned();
                    }
                    actions.push(V2Action::SelectTrackAutomationTarget {
                        track_id: *track_id,
                        param: "Volume".to_owned(),
                    });
                    true
                }
                ContextTarget::TrackPan { track_id } => {
                    if let Some(tr) = self.vm.tracks.iter_mut().find(|t| t.id == *track_id) {
                        tr.auto_open = true;
                        tr.auto_label = "Pan".to_owned();
                    }
                    actions.push(V2Action::SelectTrackAutomationTarget {
                        track_id: *track_id,
                        param: "Pan".to_owned(),
                    });
                    true
                }
                ContextTarget::MidiNote { .. } => {
                    let tid = self.vm.selected_track_id;
                    if let Some(tr) = self
                        .vm
                        .tracks
                        .iter_mut()
                        .find(|t| t.id == tid && !t.auto_open)
                    {
                        tr.auto_open = true;
                        actions.push(V2Action::ToggleTrackAutomation(tid));
                    }
                    true
                }
                _ => false,
            },
            ContextMenuActionId::Modulate => {
                if let ContextTarget::DeviceParam {
                    device_id,
                    param_id,
                    param_key,
                    ..
                } = target
                {
                    let mut next_mod = None;
                    if let Some(dev) = self.vm.devices.iter_mut().find(|d| d.id == *device_id) {
                        if let Some(p) = dev.params.iter_mut().find(|p| p.id == *param_id) {
                            next_mod = if p.mod_range.is_some() {
                                None
                            } else {
                                Some(0.25)
                            };
                            p.mod_range = next_mod;
                        }
                    }
                    actions.push(V2Action::SetDeviceParamModRange {
                        device_id: *device_id,
                        param_id: *param_id,
                        param_key: param_key.clone(),
                        mod_range: next_mod,
                        phase: ControlPhase::End,
                    });
                    true
                } else {
                    false
                }
            }
            ContextMenuActionId::ResetToDefault => match target {
                ContextTarget::DeviceParam {
                    device_id,
                    param_id,
                    param_key,
                    ..
                } => {
                    if let Some(dev) = self.vm.devices.iter_mut().find(|d| d.id == *device_id) {
                        if let Some(p) = dev.params.iter_mut().find(|p| p.id == *param_id) {
                            let def = p.default.clamp(0.0, 1.0);
                            p.value = def;
                            p.readout = format_param_readout(&self.vm.device_units, dev.id, p, def);
                            actions.push(V2Action::SetDeviceParam {
                                device_id: *device_id,
                                param_id: *param_id,
                                param_key: param_key.clone(),
                                value: def,
                                phase: ControlPhase::End,
                            });
                            return true;
                        }
                    }
                    false
                }
                ContextTarget::TrackGain { track_id } => {
                    if let Some(tr) = self.vm.tracks.iter_mut().find(|t| t.id == *track_id) {
                        tr.gain_db = 0.0;
                    }
                    actions.push(V2Action::SetTrackGainDb {
                        track_id: *track_id,
                        db: 0.0,
                        phase: ControlPhase::End,
                    });
                    true
                }
                ContextTarget::TrackPan { track_id } => {
                    if let Some(tr) = self.vm.tracks.iter_mut().find(|t| t.id == *track_id) {
                        tr.pan = 0.0;
                    }
                    actions.push(V2Action::SetTrackPan {
                        track_id: *track_id,
                        pan: 0.0,
                        phase: ControlPhase::End,
                    });
                    true
                }
                ContextTarget::SendKnob {
                    track_id,
                    send_idx,
                    send_id,
                } => {
                    if *send_id != 0 {
                        if let Some(s) = self.vm.sends.iter_mut().find(|s| s.id == *send_id) {
                            s.norm = 0.0;
                            s.db = -60.0;
                        }
                    }
                    if let Some(tr) = self.vm.tracks.iter_mut().find(|t| t.id == *track_id) {
                        if *send_idx == 0 {
                            tr.fx_send = 0.0;
                        } else if *send_idx == 1 {
                            tr.room_send = 0.0;
                        }
                    }
                    actions.push(V2Action::SetSendGainDb {
                        track_id: *track_id,
                        send_idx: *send_idx,
                        db: -60.0,
                        phase: ControlPhase::End,
                    });
                    true
                }
                ContextTarget::Bpm => {
                    self.vm.bpm = 120.0;
                    actions.push(V2Action::SetBpm {
                        bpm: 120.0,
                        phase: ControlPhase::End,
                    });
                    true
                }
                ContextTarget::Groove => {
                    self.vm.groove_pct = 0;
                    actions.push(V2Action::SetGroovePct {
                        pct: 0,
                        phase: ControlPhase::End,
                    });
                    true
                }
                ContextTarget::ClipGain { clip_id, is_comp } => {
                    if *is_comp {
                        self.vm.comp_clip_gain_db = 0.0;
                    }
                    if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == *clip_id) {
                        c.gain_db = 0.0;
                        if *is_comp {
                            actions.push(V2Action::SetCompClipFades {
                                clip_id: *clip_id,
                                gain_db: 0.0,
                                fade_in_ticks: c.fade_in_ticks,
                                fade_out_ticks: c.fade_out_ticks,
                                phase: ControlPhase::End,
                            });
                        } else {
                            actions.push(V2Action::SetClipProperties {
                                clip_id: *clip_id,
                                start_tick: None,
                                length_ticks: None,
                                source_offset_ticks: None,
                                loop_enabled: None,
                                loop_bars: None,
                                gain_db: Some(0.0),
                                transpose: None,
                                phase: ControlPhase::End,
                            });
                        }
                    }
                    true
                }
                ContextTarget::ClipTranspose { clip_id } => {
                    if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == *clip_id) {
                        c.transpose = 0;
                    }
                    actions.push(V2Action::SetClipProperties {
                        clip_id: *clip_id,
                        start_tick: None,
                        length_ticks: None,
                        source_offset_ticks: None,
                        loop_enabled: None,
                        loop_bars: None,
                        gain_db: None,
                        transpose: Some(0),
                        phase: ControlPhase::End,
                    });
                    true
                }
                _ => false,
            },
            ContextMenuActionId::CopyValue => {
                let val = match target {
                    ContextTarget::DeviceParam {
                        device_id,
                        param_id,
                        ..
                    } => self
                        .vm
                        .devices
                        .iter()
                        .find(|d| d.id == *device_id)
                        .and_then(|d| d.params.iter().find(|p| p.id == *param_id))
                        .map(|p| p.value),
                    ContextTarget::TrackGain { track_id } => self
                        .vm
                        .tracks
                        .iter()
                        .find(|t| t.id == *track_id)
                        .map(|t| db_to_fader_norm(t.gain_db)),
                    ContextTarget::TrackPan { track_id } => self
                        .vm
                        .tracks
                        .iter()
                        .find(|t| t.id == *track_id)
                        .map(|t| (t.pan * 0.5 + 0.5).clamp(0.0, 1.0)),
                    ContextTarget::SendKnob {
                        track_id,
                        send_idx,
                        send_id,
                    } => {
                        if *send_id != 0 {
                            self.vm
                                .sends
                                .iter()
                                .find(|s| s.id == *send_id)
                                .map(|s| s.norm)
                        } else {
                            self.vm.tracks.iter().find(|t| t.id == *track_id).map(|t| {
                                if *send_idx == 0 {
                                    t.fx_send
                                } else {
                                    t.room_send
                                }
                            })
                        }
                    }
                    ContextTarget::Bpm => {
                        Some(((self.vm.bpm as f32 - 40.0) / 220.0).clamp(0.0, 1.0))
                    }
                    ContextTarget::Groove => {
                        Some((self.vm.groove_pct as f32 / 100.0).clamp(0.0, 1.0))
                    }
                    ContextTarget::ClipGain { clip_id, .. } => self
                        .vm
                        .clips
                        .iter()
                        .find(|c| c.id == *clip_id)
                        .map(|c| ((c.gain_db + 24.0) / 48.0).clamp(0.0, 1.0)),
                    ContextTarget::ClipTranspose { clip_id } => self
                        .vm
                        .clips
                        .iter()
                        .find(|c| c.id == *clip_id)
                        .map(|c| c.transpose_norm()),
                    _ => None,
                };
                if let Some(v) = val {
                    *clipboard = Some(v);
                    true
                } else {
                    false
                }
            }
            ContextMenuActionId::PasteValue => {
                let Some(norm) = *clipboard else {
                    return false;
                };
                let norm = norm.clamp(0.0, 1.0);
                match target {
                    ContextTarget::DeviceParam {
                        device_id,
                        param_id,
                        param_key,
                        ..
                    } => {
                        if let Some(dev) = self.vm.devices.iter_mut().find(|d| d.id == *device_id) {
                            if let Some(p) = dev.params.iter_mut().find(|p| p.id == *param_id) {
                                p.value = norm;
                                p.readout =
                                    format_param_readout(&self.vm.device_units, dev.id, p, norm);
                                actions.push(V2Action::SetDeviceParam {
                                    device_id: *device_id,
                                    param_id: *param_id,
                                    param_key: param_key.clone(),
                                    value: norm,
                                    phase: ControlPhase::End,
                                });
                                return true;
                            }
                        }
                        false
                    }
                    ContextTarget::TrackGain { track_id } => {
                        let db = fader_norm_to_db(norm);
                        if let Some(tr) = self.vm.tracks.iter_mut().find(|t| t.id == *track_id) {
                            tr.gain_db = db;
                        }
                        actions.push(V2Action::SetTrackGainDb {
                            track_id: *track_id,
                            db,
                            phase: ControlPhase::End,
                        });
                        true
                    }
                    ContextTarget::TrackPan { track_id } => {
                        let pan = (norm * 2.0 - 1.0).clamp(-1.0, 1.0);
                        if let Some(tr) = self.vm.tracks.iter_mut().find(|t| t.id == *track_id) {
                            tr.pan = pan;
                        }
                        actions.push(V2Action::SetTrackPan {
                            track_id: *track_id,
                            pan,
                            phase: ControlPhase::End,
                        });
                        true
                    }
                    ContextTarget::SendKnob {
                        track_id,
                        send_idx,
                        send_id,
                    } => {
                        let db = fader_norm_to_db(norm);
                        if *send_id != 0 {
                            if let Some(s) = self.vm.sends.iter_mut().find(|s| s.id == *send_id) {
                                s.norm = norm;
                                s.db = db;
                            }
                        }
                        if let Some(tr) = self.vm.tracks.iter_mut().find(|t| t.id == *track_id) {
                            if *send_idx == 0 {
                                tr.fx_send = norm;
                            } else if *send_idx == 1 {
                                tr.room_send = norm;
                            }
                        }
                        actions.push(V2Action::SetSendGainDb {
                            track_id: *track_id,
                            send_idx: *send_idx,
                            db,
                            phase: ControlPhase::End,
                        });
                        true
                    }
                    ContextTarget::Bpm => {
                        let bpm = (40.0 + f64::from(norm) * 220.0).clamp(40.0, 260.0);
                        self.vm.bpm = bpm;
                        actions.push(V2Action::SetBpm {
                            bpm,
                            phase: ControlPhase::End,
                        });
                        true
                    }
                    ContextTarget::Groove => {
                        let pct = (norm * 100.0).round().clamp(0.0, 100.0) as u32;
                        self.vm.groove_pct = pct;
                        actions.push(V2Action::SetGroovePct {
                            pct,
                            phase: ControlPhase::End,
                        });
                        true
                    }
                    ContextTarget::ClipGain { clip_id, is_comp } => {
                        let db = (norm * 48.0 - 24.0).clamp(-24.0, 24.0);
                        if *is_comp {
                            self.vm.comp_clip_gain_db = db;
                        }
                        if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == *clip_id) {
                            c.gain_db = db;
                            if *is_comp {
                                actions.push(V2Action::SetCompClipFades {
                                    clip_id: *clip_id,
                                    gain_db: db,
                                    fade_in_ticks: c.fade_in_ticks,
                                    fade_out_ticks: c.fade_out_ticks,
                                    phase: ControlPhase::End,
                                });
                            } else {
                                actions.push(V2Action::SetClipProperties {
                                    clip_id: *clip_id,
                                    start_tick: None,
                                    length_ticks: None,
                                    source_offset_ticks: None,
                                    loop_enabled: None,
                                    loop_bars: None,
                                    gain_db: Some(db),
                                    transpose: None,
                                    phase: ControlPhase::End,
                                });
                            }
                        }
                        true
                    }
                    ContextTarget::ClipTranspose { clip_id } => {
                        let Some(clip) = self.vm.clips.iter().find(|c| c.id == *clip_id) else {
                            return false;
                        };
                        let st = ((norm.clamp(0., 1.) * 2. - 1.) * clip.transpose_limit()).round()
                            as i32;
                        if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == *clip_id) {
                            c.transpose = st;
                        }
                        actions.push(V2Action::SetClipProperties {
                            clip_id: *clip_id,
                            start_tick: None,
                            length_ticks: None,
                            source_offset_ticks: None,
                            loop_enabled: None,
                            loop_bars: None,
                            gain_db: None,
                            transpose: Some(st),
                            phase: ControlPhase::End,
                        });
                        true
                    }
                    _ => false,
                }
            }
            ContextMenuActionId::Split => {
                if let ContextTarget::Clip {
                    clip_id,
                    split_tick,
                    ..
                } = target
                {
                    actions.push(V2Action::SelectClipForCommand(*clip_id));
                    actions.push(V2Action::SplitSelectedAt(*split_tick));
                } else {
                    actions.push(V2Action::SplitSelectedClip);
                }
                true
            }
            ContextMenuActionId::Consolidate => {
                actions.push(V2Action::ConsolidateSelectedClips);
                true
            }
            ContextMenuActionId::Bounce => {
                actions.push(match target {
                    ContextTarget::Track { track_id } => V2Action::BounceWholeTrack(*track_id),
                    _ => V2Action::BounceSelectionOrTrack,
                });
                true
            }
            ContextMenuActionId::Color => {
                match target {
                    ContextTarget::Clip {
                        clip_id, track_id, ..
                    } => {
                        self.vm.selected_clip_id = *clip_id;
                        self.vm.selected_track_id = *track_id;
                        self.vm.color_apply_to_track = false;
                    }
                    ContextTarget::Track { track_id } => {
                        self.vm.selected_track_id = *track_id;
                        self.vm.color_apply_to_track = true;
                    }
                    _ => {}
                }
                self.vm.color_picker_open = true;
                true
            }
            ContextMenuActionId::Delete => match target {
                ContextTarget::Clip { clip_id, .. } => {
                    self.vm.selected_clip_id = *clip_id;
                    actions.push(V2Action::SelectClipForCommand(*clip_id));
                    actions.push(V2Action::DeleteSelectedClip);
                    true
                }
                ContextTarget::Track { track_id } => {
                    self.vm.selected_track_id = *track_id;
                    actions.push(V2Action::SelectTrack(*track_id));
                    actions.push(V2Action::DeleteSelectedTrack);
                    true
                }
                ContextTarget::MidiNote { clip_id, note_id } => {
                    self.vm.midi_notes.retain(|n| n.id != *note_id);
                    self.vm.selected_note_ids.clear();
                    self.input
                        .set_focus(Some(piano_roll::ID_PR_GRID), &mut Vec::new());
                    actions.push(V2Action::RemoveNote {
                        clip_id: *clip_id,
                        note_id: *note_id,
                    });
                    true
                }
                _ => false,
            },
            ContextMenuActionId::QuantizeNotes => {
                let cid = match target {
                    ContextTarget::MidiNote { clip_id, .. } => *clip_id,
                    _ => self.vm.selected_clip_id,
                };
                actions.push(V2Action::QuantizeNotes { clip_id: cid });
                true
            }
            ContextMenuActionId::ResetNoteVelocity => {
                if let ContextTarget::MidiNote { clip_id, note_id } = target {
                    if let Some(n) = self.vm.midi_notes.iter_mut().find(|n| n.id == *note_id) {
                        n.velocity = 100;
                    }
                    actions.push(V2Action::SetNoteVelocity {
                        clip_id: *clip_id,
                        note_id: *note_id,
                        velocity: 100,
                        phase: ControlPhase::End,
                    });
                    true
                } else {
                    false
                }
            }
        }
    }

    #[allow(dead_code)]
    pub(crate) fn handle_context_menu_click(
        &mut self,
        id: WidgetId,
        menu: &mut Option<ContextMenuState>,
        clipboard: &mut Option<f32>,
        actions: &mut Vec<V2Action>,
    ) -> bool {
        let Some(active) = menu.as_ref() else {
            return false;
        };
        if id == ID_CONTEXT_MENU_BG {
            return true;
        }
        for (idx, item) in active.items.iter().enumerate() {
            if id == ID_CONTEXT_MENU_ITEM_BASE.child(idx as u64) {
                if !item.enabled {
                    return true;
                }
                let target = active.target.clone();
                let act = item.action;
                *menu = None;
                self.execute_context_menu_action(&target, act, clipboard, actions);
                if let Some((badge, origin)) = Self::layer_menu_origin(&target) {
                    self.finish_layer_menu(act, badge, origin);
                }
                return true;
            }
        }
        false
    }

    /// A gain belongs to a leaf node inside the rack, not a parameter on the rack itself.
    pub(crate) fn edit_layer_gain(&mut self, id: WidgetId) -> bool {
        let Some(hit) = self.hits.get(id) else {
            return false;
        };
        if hit.rect.width < 24.0 || hit.rect.height < 12.0 {
            return false;
        }
        for dev in &self.vm.devices {
            let Some(rack) = &dev.container else {
                continue;
            };
            for layer in &rack.layers {
                let Some(gain_node_id) = layer.gain_node_id else {
                    continue;
                };
                if id
                    != device_dock::ID_CONTAINER_LAYER_GAIN_BASE
                        .child((dev.id << 24) ^ gain_node_id)
                {
                    continue;
                }
                let db = layer.gain_norm * 144.0 - 120.0;
                let rect = Rect::new(hit.rect.right() - 88.0, hit.rect.y, 88.0, hit.rect.height);
                self.inline_edit = Some(InlineNumericSession {
                    target: NumericEditTarget::LayerGain {
                        owner_id: dev.id,
                        gain_node_id,
                    },
                    rect,
                    edit: InlineNumericEdit::new(
                        format!("{db:.2}"),
                        db,
                        NumericDomain::Decibels {
                            min: -120.0,
                            max: 24.0,
                        },
                    ),
                });
                self.input
                    .set_focus(Some(ID_INLINE_NUMERIC_EDIT), &mut Vec::new());
                return true;
            }
        }
        false
    }

    pub(crate) fn restore_numeric_focus(&mut self, session: &InlineNumericSession) {
        let id = match session.target {
            NumericEditTarget::LayerGain {
                owner_id,
                gain_node_id,
            } => device_dock::ID_CONTAINER_LAYER_GAIN_BASE.child((owner_id << 24) ^ gain_node_id),
            NumericEditTarget::LayerParam { cell, .. } => cell.id(),
            NumericEditTarget::TrackGain { field, .. } => field,
            NumericEditTarget::DeviceParam { field, .. } => {
                self.workspace.hover_hint = None;
                field
            }
            _ => return,
        };
        self.input
            .set_focus(self.hits.get(id).map(|_| id), &mut Vec::new());
    }

    /// Knobs use Ctrl/Cmd-click; numeric fields also accept double-click.
    #[allow(dead_code)]
    pub(crate) fn begin_inline_numeric_edit(
        &self,
        id: WidgetId,
        rect: Rect,
    ) -> Option<InlineNumericSession> {
        for dev in &self.vm.devices {
            for p in &dev.params {
                if id == device_dock::ID_DEV_PARAM_BASE.child(p.id)
                    || id == peek::ID_PEEK_KNOB_BASE.child(p.id)
                {
                    let unit = self.vm.device_units.get(&(dev.id, p.id));
                    let (domain, orig_val) = unit.map_or_else(
                        || {
                            let (domain, value, _) = device_param_domain_and_value(p);
                            (domain, value)
                        },
                        |unit| unit.entry(p.value),
                    );
                    let initial = if unit.is_some() {
                        device_entry_text(domain, orig_val)
                    } else if p.readout.trim().is_empty() {
                        format_param_readout(&self.vm.device_units, dev.id, p, p.value)
                    } else {
                        p.readout.clone()
                    };
                    return Some(InlineNumericSession {
                        target: NumericEditTarget::DeviceParam {
                            device_id: dev.id,
                            param_id: p.id,
                            param_key: p.key.clone(),
                            initial_norm: p.value,
                            address: unit.map(|u| u.address()),
                            initial_text: initial.clone(),
                            field: id,
                        },
                        rect: if rect.height >= 42.0 {
                            Rect::new(rect.x, rect.y + 15., rect.width, rect.height - 15.)
                        } else {
                            rect
                        },
                        edit: InlineNumericEdit::new(initial, orig_val, domain),
                    });
                }
            }
        }
        if id == topbar::ID_BPM_FIELD {
            let bpm = self.vm.bpm as f32;
            return Some(InlineNumericSession {
                target: NumericEditTarget::Bpm,
                rect,
                edit: InlineNumericEdit::new(
                    format!("{:.2}", self.vm.bpm),
                    bpm,
                    NumericDomain::Bpm {
                        min: 40.0,
                        max: 260.0,
                    },
                ),
            });
        }
        if id == topbar::ID_GROOVE || id == inspector::ID_INSP_GROOVE {
            let g = self.vm.groove_pct as f32;
            return Some(InlineNumericSession {
                target: NumericEditTarget::Groove,
                rect,
                edit: InlineNumericEdit::new(
                    format!("{}%", self.vm.groove_pct),
                    g,
                    NumericDomain::DEFAULT_PERCENT,
                ),
            });
        }
        if id == inspector::ID_INSP_CLIP_GAIN
            || id == device_dock::ID_CLIP_DOCK_GAIN
            || id == comping::ID_COMP_SCRUB_GAIN
        {
            let is_comp = id == comping::ID_COMP_SCRUB_GAIN;
            let (cid, cur_db) =
                self.vm
                    .clip_edit_target()
                    .map_or((0, self.vm.comp_clip_gain_db), |c| {
                        let db = if is_comp && self.vm.comp_clip_gain_db.abs() > 1e-4 {
                            self.vm.comp_clip_gain_db
                        } else {
                            c.gain_db
                        };
                        (c.id, db)
                    });
            if cid != 0 || is_comp {
                return Some(InlineNumericSession {
                    target: NumericEditTarget::ClipGain {
                        clip_id: cid,
                        is_comp,
                    },
                    rect,
                    edit: InlineNumericEdit::new(
                        format!("{cur_db:.1} dB"),
                        cur_db,
                        NumericDomain::Decibels {
                            min: -24.0,
                            max: 24.0,
                        },
                    ),
                });
            }
        }
        if id == inspector::ID_INSP_CLIP_TRANSPOSE || id == device_dock::ID_CLIP_DOCK_TRANSPOSE {
            if let Some(c) = self.vm.clip_edit_target() {
                return Some(InlineNumericSession {
                    target: NumericEditTarget::ClipTranspose { clip_id: c.id },
                    rect,
                    edit: InlineNumericEdit::new(
                        format!("{} st", c.transpose),
                        c.transpose as f32,
                        NumericDomain::Semitones {
                            min: -c.transpose_limit(),
                            max: c.transpose_limit(),
                        },
                    ),
                });
            }
        }
        if id == device_dock::ID_CLIP_DOCK_FADE_IN
            || id == device_dock::ID_CLIP_DOCK_FADE_OUT
            || id == comping::ID_COMP_SCRUB_FADE_IN
            || id == comping::ID_COMP_SCRUB_FADE_OUT
        {
            let is_fade_in =
                id == device_dock::ID_CLIP_DOCK_FADE_IN || id == comping::ID_COMP_SCRUB_FADE_IN;
            let is_comp =
                id == comping::ID_COMP_SCRUB_FADE_IN || id == comping::ID_COMP_SCRUB_FADE_OUT;
            let ms_per_tick = 60_000.0 / (self.vm.bpm.max(20.0) * PPQ);
            let (cid, cur_ticks) = self.vm.clip_edit_target().map_or((0, 0.0), |c| {
                (
                    c.id,
                    if is_fade_in {
                        c.fade_in_ticks
                    } else {
                        c.fade_out_ticks
                    },
                )
            });
            let cur_ms = (cur_ticks * ms_per_tick) as f32;
            return Some(InlineNumericSession {
                target: NumericEditTarget::ClipFade {
                    clip_id: cid,
                    is_fade_in,
                    is_comp,
                },
                rect,
                edit: InlineNumericEdit::new(
                    format!("{cur_ms:.1} ms"),
                    cur_ms,
                    NumericDomain::Milliseconds {
                        min: 0.0,
                        max: 2000.0,
                    },
                ),
            });
        }
        if id == comping::ID_COMP_SCRUB_XFADE || id == ID_PEEK_XFADE_LEN {
            return Some(InlineNumericSession {
                target: NumericEditTarget::CompXfade,
                rect,
                edit: InlineNumericEdit::new(
                    format!("{:.1} ms", self.vm.comp_crossfade_ms),
                    self.vm.comp_crossfade_ms,
                    NumericDomain::Milliseconds {
                        min: 0.0,
                        max: 100.0,
                    },
                ),
            });
        }
        let sel_tid = self.vm.selected_track_id;
        for (send_idx, s) in self.vm.sends.iter().enumerate() {
            if id == inspector::ID_SEND_KNOB_BASE.child(s.id) {
                return Some(InlineNumericSession {
                    target: NumericEditTarget::SendKnob {
                        track_id: sel_tid,
                        send_idx,
                        send_id: s.id,
                    },
                    rect,
                    edit: InlineNumericEdit::new(
                        format!("{:.1} dB", s.db),
                        s.db,
                        NumericDomain::Decibels {
                            min: -60.0,
                            max: 6.0,
                        },
                    ),
                });
            }
        }
        for tr in &self.vm.tracks {
            if mixer::gain_control(id, tr.id) {
                return Some(InlineNumericSession {
                    target: NumericEditTarget::TrackGain {
                        track_id: tr.id,
                        field: id,
                    },
                    rect,
                    edit: InlineNumericEdit::new(
                        format!("{:.1} dB", tr.gain_db),
                        tr.gain_db,
                        NumericDomain::Decibels {
                            min: -60.0,
                            max: 6.0,
                        },
                    ),
                });
            }
            if id == mixer::ID_MIX_PAN_BASE.child(tr.id) {
                return Some(InlineNumericSession {
                    target: NumericEditTarget::TrackPan { track_id: tr.id },
                    rect,
                    edit: InlineNumericEdit::new(
                        format!("{:.2}", tr.pan),
                        tr.pan,
                        NumericDomain::Scalar {
                            min: -1.0,
                            max: 1.0,
                        },
                    ),
                });
            }
            if id == mixer::ID_MIX_FX_BASE.child(tr.id) {
                let db = fader_norm_to_db(tr.fx_send);
                return Some(InlineNumericSession {
                    target: NumericEditTarget::SendKnob {
                        track_id: tr.id,
                        send_idx: 0,
                        send_id: 0,
                    },
                    rect,
                    edit: InlineNumericEdit::new(
                        format!("{db:.1} dB"),
                        db,
                        NumericDomain::Decibels {
                            min: -60.0,
                            max: 6.0,
                        },
                    ),
                });
            }
            if id == mixer::ID_MIX_ROOM_BASE.child(tr.id) {
                let db = fader_norm_to_db(tr.room_send);
                return Some(InlineNumericSession {
                    target: NumericEditTarget::SendKnob {
                        track_id: tr.id,
                        send_idx: 1,
                        send_id: 0,
                    },
                    rect,
                    edit: InlineNumericEdit::new(
                        format!("{db:.1} dB"),
                        db,
                        NumericDomain::Decibels {
                            min: -60.0,
                            max: 6.0,
                        },
                    ),
                });
            }
        }
        None
    }

    #[allow(dead_code)]
    pub(crate) fn commit_inline_numeric_edit(
        &mut self,
        session: &InlineNumericSession,
        actions: &mut Vec<V2Action>,
    ) -> bool {
        if let NumericEditTarget::DeviceParam { initial_text, .. } = &session.target {
            if session.edit.buffer.trim() == initial_text.trim() {
                return true;
            }
        }
        let Some(parsed) = parse_numeric_entry(&session.edit.buffer, session.edit.domain) else {
            return false;
        };
        match &session.target {
            NumericEditTarget::LayerParam {
                cell,
                key,
                initial_norm,
                ..
            } => {
                let Some((dev, c)) = cell.resolve(&self.vm) else {
                    return true;
                };
                let Some(p) = c.parameter(dev, key) else {
                    return true;
                };
                let (domain, _, log) = layer_param_domain(p, key);
                if p.value != *initial_norm
                    || domain != session.edit.domain
                    || session.edit.buffer.trim() == format!("{:.3}", session.edit.original_value)
                {
                    return true;
                }
                let value = device_param_value_to_norm(p, parsed, log, domain);
                if (value - p.value).abs() > f32::EPSILON {
                    actions.push(V2Action::SetDeviceParam {
                        device_id: cell.node_id,
                        param_id: 0,
                        param_key: (*key).to_owned(),
                        value,
                        phase: ControlPhase::End,
                    });
                }
                true
            }
            NumericEditTarget::LayerGain {
                owner_id,
                gain_node_id,
            } => {
                let Some(layer) = self
                    .vm
                    .devices
                    .iter_mut()
                    .find(|d| d.id == *owner_id)
                    .and_then(|d| d.container.as_mut())
                    .and_then(|rack| {
                        rack.layers
                            .iter_mut()
                            .find(|l| l.gain_node_id == Some(*gain_node_id))
                    })
                else {
                    return true;
                };
                let value = ((parsed + 120.0) / 144.0).clamp(0.0, 1.0);
                if session.edit.buffer.trim() == format!("{:.2}", session.edit.original_value)
                    || (layer.gain_norm - value).abs() <= f32::EPSILON
                {
                    return true;
                }
                layer.gain_norm = value;
                actions.push(V2Action::SetDeviceParam {
                    device_id: *gain_node_id,
                    param_id: 0,
                    param_key: "gain_db".to_owned(),
                    value,
                    phase: ControlPhase::End,
                });
                true
            }
            NumericEditTarget::DeviceParam {
                device_id,
                param_id,
                param_key,
                initial_norm,
                address,
                ..
            } => {
                let unit = self.vm.device_units.get(&(*device_id, *param_id));
                let Some(p) = self
                    .vm
                    .devices
                    .iter_mut()
                    .find(|d| d.id == *device_id)
                    .and_then(|d| {
                        d.params
                            .iter_mut()
                            .find(|p| p.id == *param_id && p.key == *param_key)
                    })
                else {
                    return true;
                };
                if p.value != *initial_norm || unit.map(|u| u.address()) != *address {
                    return true;
                }
                let norm = if let Some(unit) = unit {
                    let Some(n) = unit.normalize(parsed) else {
                        return false;
                    };
                    n
                } else {
                    let (domain, _, log) = device_param_domain_and_value(p);
                    if domain != session.edit.domain {
                        return true;
                    }
                    device_param_value_to_norm(p, parsed, log, domain)
                };
                if (norm - p.value).abs() > f32::EPSILON {
                    p.value = norm;
                    p.readout = format_param_readout(&self.vm.device_units, *device_id, p, norm);
                    actions.push(V2Action::SetDeviceParam {
                        device_id: *device_id,
                        param_id: *param_id,
                        param_key: param_key.clone(),
                        value: norm,
                        phase: ControlPhase::End,
                    });
                }
                true
            }
            NumericEditTarget::Bpm => {
                let bpm = f64::from(parsed).clamp(40.0, 260.0);
                self.vm.bpm = bpm;
                actions.push(V2Action::SetBpm {
                    bpm,
                    phase: ControlPhase::End,
                });
                true
            }
            NumericEditTarget::Groove => {
                let pct = parsed.round().clamp(0.0, 100.0) as u32;
                self.vm.groove_pct = pct;
                actions.push(V2Action::SetGroovePct {
                    pct,
                    phase: ControlPhase::End,
                });
                true
            }
            NumericEditTarget::TrackGain { track_id, .. } => {
                let db = parsed.clamp(-60.0, 6.0);
                if let Some(tr) = self.vm.tracks.iter_mut().find(|t| t.id == *track_id) {
                    tr.gain_db = db;
                }
                actions.push(V2Action::SetTrackGainDb {
                    track_id: *track_id,
                    db,
                    phase: ControlPhase::End,
                });
                true
            }
            NumericEditTarget::TrackPan { track_id } => {
                let pan = parsed.clamp(-1.0, 1.0);
                if let Some(tr) = self.vm.tracks.iter_mut().find(|t| t.id == *track_id) {
                    tr.pan = pan;
                }
                actions.push(V2Action::SetTrackPan {
                    track_id: *track_id,
                    pan,
                    phase: ControlPhase::End,
                });
                true
            }
            NumericEditTarget::SendKnob {
                track_id,
                send_idx,
                send_id,
            } => {
                let db = parsed.clamp(-60.0, 6.0);
                let norm = db_to_fader_norm(db);
                if *send_id != 0 {
                    if let Some(s) = self.vm.sends.iter_mut().find(|s| s.id == *send_id) {
                        s.db = db;
                        s.norm = norm;
                    }
                }
                if let Some(tr) = self.vm.tracks.iter_mut().find(|t| t.id == *track_id) {
                    if *send_idx == 0 {
                        tr.fx_send = norm;
                    } else if *send_idx == 1 {
                        tr.room_send = norm;
                    }
                }
                actions.push(V2Action::SetSendGainDb {
                    track_id: *track_id,
                    send_idx: *send_idx,
                    db,
                    phase: ControlPhase::End,
                });
                true
            }
            NumericEditTarget::ClipGain { clip_id, is_comp } => {
                let db = parsed.clamp(-24.0, 24.0);
                if *is_comp {
                    self.vm.comp_clip_gain_db = db;
                }
                if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == *clip_id) {
                    c.gain_db = db;
                    if *is_comp {
                        actions.push(V2Action::SetCompClipFades {
                            clip_id: *clip_id,
                            gain_db: db,
                            fade_in_ticks: c.fade_in_ticks,
                            fade_out_ticks: c.fade_out_ticks,
                            phase: ControlPhase::End,
                        });
                    } else {
                        actions.push(V2Action::SetClipProperties {
                            clip_id: *clip_id,
                            start_tick: None,
                            length_ticks: None,
                            source_offset_ticks: None,
                            loop_enabled: None,
                            loop_bars: None,
                            gain_db: Some(db),
                            transpose: None,
                            phase: ControlPhase::End,
                        });
                    }
                }
                true
            }
            NumericEditTarget::ClipTranspose { clip_id } => {
                let Some(clip) = self.vm.clips.iter().find(|c| c.id == *clip_id) else {
                    return false;
                };
                let limit = clip.transpose_limit();
                let st = parsed.round().clamp(-limit, limit) as i32;
                if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == *clip_id) {
                    c.transpose = st;
                }
                actions.push(V2Action::SetClipProperties {
                    clip_id: *clip_id,
                    start_tick: None,
                    length_ticks: None,
                    source_offset_ticks: None,
                    loop_enabled: None,
                    loop_bars: None,
                    gain_db: None,
                    transpose: Some(st),
                    phase: ControlPhase::End,
                });
                true
            }
            NumericEditTarget::ClipFade {
                clip_id,
                is_fade_in,
                is_comp,
            } => {
                let ms = parsed.clamp(0.0, 2000.0);
                let ticks_per_ms = self.vm.bpm.max(20.0) * PPQ / 60_000.0;
                let ticks = f64::from(ms) * ticks_per_ms;
                if *is_comp {
                    if *is_fade_in {
                        self.vm.comp_fade_in_ms = ms;
                    } else {
                        self.vm.comp_fade_out_ms = ms;
                    }
                }
                if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == *clip_id) {
                    if *is_fade_in {
                        c.fade_in_ticks = ticks;
                    } else {
                        c.fade_out_ticks = ticks;
                    }
                    actions.push(V2Action::SetCompClipFades {
                        clip_id: *clip_id,
                        gain_db: c.gain_db,
                        fade_in_ticks: c.fade_in_ticks,
                        fade_out_ticks: c.fade_out_ticks,
                        phase: ControlPhase::End,
                    });
                }
                true
            }
            NumericEditTarget::CompXfade => {
                self.vm.comp_crossfade_ms = parsed.clamp(0.0, 100.0);
                self.emit_comp_settings(actions);
                true
            }
        }
    }

    /// Processes keyboard input while an `InlineNumericSession` is active:
    /// commits on `Enter`, cancels cleanly on `Escape`, and edits buffer on typing/navigation.
    #[allow(dead_code)]
    pub(crate) fn handle_inline_numeric_key(
        &mut self,
        session: &mut Option<InlineNumericSession>,
        key: Key,
        mods: Modifiers,
        actions: &mut Vec<V2Action>,
    ) -> bool {
        let Some(active) = session.as_mut() else {
            return false;
        };
        if (mods.ctrl || mods.meta) && matches!(key, Key::Char('a' | 'A' | '\u{01}')) {
            active.edit.select_all_text();
            return true;
        }
        match key {
            Key::Enter => {
                let snapshot = active.clone();
                if self.commit_inline_numeric_edit(&snapshot, actions) {
                    self.restore_numeric_focus(&snapshot);
                    *session = None;
                }
                true
            }
            Key::Escape => {
                let _ = active.edit.cancel();
                self.restore_numeric_focus(active);
                *session = None;
                true
            }
            Key::Delete => {
                // Platform backspaces often arrive as `Key::Char('\u{8}')`, while `Key::Delete`
                // deletes backward when buffer has focus or forward at end.
                if active.edit.select_all || active.edit.cursor >= active.edit.buffer.len() {
                    active.edit.backspace();
                } else {
                    active.edit.delete_forward();
                }
                true
            }
            Key::Char('\u{8}') => {
                active.edit.backspace();
                true
            }
            Key::Left => {
                active.edit.move_left();
                true
            }
            Key::Right => {
                active.edit.move_right();
                true
            }
            Key::Space => {
                active.edit.push_char(' ');
                true
            }
            Key::Char(c) if !c.is_control() && !mods.ctrl && !mods.alt && !mods.meta => {
                active.edit.push_char(c);
                true
            }
            _ => true,
        }
    }

    pub(super) fn handle_popover_click(
        &mut self,
        id: WidgetId,
        arr_l: &Option<crate::arranger::ArrangerLayout>,
        actions: &mut Vec<V2Action>,
    ) -> bool {
        if id == ID_POPOVER_BG || id == ID_CONTEXT_MENU_BG {
            return true;
        }
        if self.vm.color_picker_open {
            if id == ID_COLOR_APPLY_TRACK {
                self.vm.color_apply_to_track = !self.vm.color_apply_to_track;
                return true;
            }
            if id == ID_COLOR_DEFAULT {
                let tid = self.vm.selected_track_id;
                let cid = self.vm.selected_clip_id;
                if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == cid) {
                    c.custom_color = None;
                }
                if cid != 0 {
                    actions.push(V2Action::SetClipColor {
                        clip_id: cid,
                        custom_color: None,
                    });
                }
                if self.vm.color_apply_to_track && tid != 0 {
                    if let Some(tr) = self.vm.tracks.iter_mut().find(|t| t.id == tid) {
                        tr.custom_color = None;
                    }
                    actions.push(V2Action::SetTrackColor {
                        track_id: tid,
                        hue_index: None,
                        custom_color: None,
                    });
                }
                self.vm.color_picker_open = false;
                return true;
            }
            for i in 0..16 {
                if id == ID_COLOR_SWATCH_BASE.child(i as u64) {
                    let (col, hue) = color_picker_swatch_color(self.workspace.theme, i);
                    let rgba = color_to_rgba_u8(col);
                    let tid = self.vm.selected_track_id;
                    let cid = self.vm.selected_clip_id;
                    if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == cid) {
                        c.custom_color = Some(col);
                        c.hue = hue;
                    }
                    if cid != 0 {
                        actions.push(V2Action::SetClipColor {
                            clip_id: cid,
                            custom_color: Some(rgba),
                        });
                    }
                    if self.vm.color_apply_to_track {
                        if let Some(tr) = self.vm.tracks.iter_mut().find(|t| t.id == tid) {
                            tr.hue = hue;
                            tr.custom_color = Some(col);
                        }
                        for c in self.vm.clips.iter_mut().filter(|c| c.track_id == tid) {
                            c.custom_color = Some(col);
                            c.hue = hue;
                        }
                        if tid != 0 {
                            actions.push(V2Action::SetTrackColor {
                                track_id: tid,
                                hue_index: Some((i % 8) as u8),
                                custom_color: Some(rgba),
                            });
                        }
                    }
                    self.vm.color_picker_open = false;
                    return true;
                }
            }
        }
        if self.popover == ActivePopover::None {
            return false;
        }
        let pop = self.popover;
        match pop {
            ActivePopover::FileMenu => {
                for idx in 0..9_u64 {
                    if id == ID_MENU_ITEM_BASE.child(idx) {
                        self.popover = ActivePopover::None;
                        let act = match idx {
                            0 => V2Action::NewProject { folder: None },
                            1 => V2Action::OpenProject { folder: None },
                            2 => V2Action::Save,
                            3 => V2Action::SaveAs { folder: None },
                            4 => V2Action::ImportAudio { files: Vec::new() },
                            5 => V2Action::ImportMidi { path: None },
                            6 => V2Action::ImportDawproject { path: None },
                            7 => V2Action::Undo,
                            _ => V2Action::Redo,
                        };
                        actions.push(act);
                        return true;
                    }
                }
            }
            ActivePopover::ExportMenu => {
                if id == ID_MENU_ITEM_BASE.child(3) {
                    self.popover = ActivePopover::WavRateMenu;
                    return true;
                }
                for idx in 0..3_u64 {
                    if id == ID_MENU_ITEM_BASE.child(idx) {
                        self.popover = ActivePopover::None;
                        let act = match idx {
                            0 => V2Action::ExportWav { path: None },
                            1 => V2Action::ExportMidi { path: None },
                            _ => V2Action::ExportDawproject { path: None },
                        };
                        actions.push(act);
                        return true;
                    }
                }
            }
            ActivePopover::WavRateMenu => {
                if id == ID_WAV_RATE_ITEM_BASE.child(WAV_MENU_RATES.len() as u64) {
                    self.popover = ActivePopover::ExportMenu;
                    return true;
                }
                for (idx, &sample_rate) in WAV_MENU_RATES.iter().enumerate() {
                    if id == ID_WAV_RATE_ITEM_BASE.child(idx as u64) {
                        self.popover = ActivePopover::None;
                        actions.push(V2Action::ExportWavAtRate {
                            path: None,
                            sample_rate,
                        });
                        return true;
                    }
                }
            }
            ActivePopover::AddTrackMenu => {
                for (idx, kind) in [
                    TrackKindVm::Midi,
                    TrackKindVm::Audio,
                    TrackKindVm::Group,
                    TrackKindVm::Return,
                ]
                .into_iter()
                .enumerate()
                {
                    if id == ID_MENU_ITEM_BASE.child(idx as u64) {
                        self.popover = ActivePopover::None;
                        actions.push(V2Action::AddTrack { kind, name: None });
                        return true;
                    }
                }
            }
            ActivePopover::AddDeviceMenu { target, source } => {
                for (idx, &(_, kind)) in ADD_DEVICE_MENU_ITEMS.iter().enumerate() {
                    if id == ID_MENU_ITEM_BASE.child(idx as u64) {
                        self.popover = ActivePopover::None;
                        self.input.set_focus(Some(source), &mut Vec::new());
                        if crate::snapshot::DeviceGap::capture(&self.vm, target.position)
                            == Some(target)
                        {
                            actions.push(V2Action::InsertDeviceAt {
                                target,
                                kind: kind.to_owned(),
                            });
                        } else {
                            self.show_notice("设备链已变化，请重新选择插入位置", true);
                        }
                        return true;
                    }
                }
            }
            ActivePopover::ThemeMenu => {
                for (idx, &(theme, _, _)) in THEME_MENU_ITEMS.iter().enumerate() {
                    if id == ID_MENU_ITEM_BASE.child(idx as u64) {
                        self.popover = ActivePopover::None;
                        self.switch_theme_animated(theme);
                        actions.push(V2Action::SetTheme(theme));
                        return true;
                    }
                }
            }
            ActivePopover::EngineMenu => {
                for (idx, &sr) in ENGINE_SAMPLE_RATES.iter().enumerate() {
                    if id == ID_MENU_ITEM_BASE.child(idx as u64) {
                        self.popover = ActivePopover::None;
                        actions.push(V2Action::SetAudioSampleRate(sr));
                        return true;
                    }
                }
                let buf_base = ENGINE_SAMPLE_RATES.len();
                for (i, &buf) in ENGINE_BUFFER_SIZES.iter().enumerate() {
                    if id == ID_MENU_ITEM_BASE.child((buf_base + i) as u64) {
                        self.popover = ActivePopover::None;
                        actions.push(V2Action::SetAudioBufferSize(buf));
                        return true;
                    }
                }
                let pref_base = (buf_base + ENGINE_BUFFER_SIZES.len()) as u64;
                if id == ID_MENU_ITEM_BASE.child(pref_base) {
                    let next = match self.workspace.ambient_mode {
                        AmbientMode::Calm => AmbientMode::Static,
                        AmbientMode::Static => AmbientMode::Off,
                        AmbientMode::Off => AmbientMode::Calm,
                    };
                    self.workspace.update(WorkspaceMsg::SetAmbientMode(next));
                    return true;
                }
                if id == ID_MENU_ITEM_BASE.child(pref_base + 1) {
                    let next = !self.workspace.reduced_motion;
                    self.workspace.update(WorkspaceMsg::SetReducedMotion(next));
                    return true;
                }
                if id == ID_MENU_ITEM_BASE.child(pref_base + 2) {
                    let next = !self.workspace.reduce_transparency;
                    self.workspace
                        .update(WorkspaceMsg::SetReduceTransparency(next));
                    return true;
                }
            }
            ActivePopover::DevicePresetMenu(dev_id) => {
                let preset_names: Vec<String> = self
                    .vm
                    .devices
                    .iter()
                    .find(|d| d.id == dev_id)
                    .map(|d| {
                        if d.presets.is_empty() {
                            vec![d.preset.clone()]
                        } else {
                            d.presets.iter().map(|p| p.name.clone()).collect()
                        }
                    })
                    .unwrap_or_default();
                for (idx, preset_name) in preset_names.into_iter().enumerate() {
                    if id == ID_MENU_ITEM_BASE.child(idx as u64) {
                        self.popover = ActivePopover::None;
                        if let Some(dev) = self.vm.devices.iter_mut().find(|d| d.id == dev_id) {
                            dev.preset = preset_name.clone();
                        }
                        actions.push(V2Action::LoadDevicePreset {
                            track_id: self.vm.selected_track_id,
                            device_id: dev_id,
                            preset_name,
                        });
                        return true;
                    }
                }
            }
            ActivePopover::QuantizeMenu => {
                for (idx, &div) in super::SNAP_DIVISIONS.iter().enumerate() {
                    if id == ID_MENU_ITEM_BASE.child(idx as u64) {
                        self.popover = ActivePopover::None;
                        self.vm.snap_label = div.to_owned();
                        actions.push(V2Action::SetSnapDivision(div.to_owned()));
                        return true;
                    }
                }
            }
            ActivePopover::IoInMenu => {
                let tid = self.vm.selected_track_id;
                for (idx, &opt) in INPUT_OPTIONS.iter().enumerate() {
                    if id == ID_MENU_ITEM_BASE.child(idx as u64) {
                        self.popover = ActivePopover::None;
                        if let Some(tr) = self.vm.tracks.iter_mut().find(|t| t.id == tid) {
                            tr.input_label = opt.to_owned();
                        }
                        actions.push(V2Action::SetTrackInput {
                            track_id: tid,
                            input_label: opt.to_owned(),
                        });
                        return true;
                    }
                }
            }
            ActivePopover::IoMidiInMenu => {
                let tid = self.vm.selected_track_id;
                for (idx, &opt) in HYBRID_MIDI_OPTIONS.iter().enumerate() {
                    if id == ID_MENU_ITEM_BASE.child(idx as u64) {
                        self.popover = ActivePopover::None;
                        if let Some(tr) = self.vm.tracks.iter_mut().find(|t| t.id == tid) {
                            let (_, cur_audio) = split_hybrid_input_labels(&tr.input_label);
                            let combined = format_hybrid_input_label(opt, &cur_audio);
                            tr.input_label = combined.clone();
                            actions.push(V2Action::SetTrackInput {
                                track_id: tid,
                                input_label: combined,
                            });
                        }
                        return true;
                    }
                }
            }
            ActivePopover::IoAudioInMenu => {
                let tid = self.vm.selected_track_id;
                for (idx, &opt) in HYBRID_AUDIO_OPTIONS.iter().enumerate() {
                    if id == ID_MENU_ITEM_BASE.child(idx as u64) {
                        self.popover = ActivePopover::None;
                        if let Some(tr) = self.vm.tracks.iter_mut().find(|t| t.id == tid) {
                            let (cur_midi, _) = split_hybrid_input_labels(&tr.input_label);
                            let combined = format_hybrid_input_label(&cur_midi, opt);
                            tr.input_label = combined.clone();
                            actions.push(V2Action::SetTrackInput {
                                track_id: tid,
                                input_label: combined,
                            });
                        }
                        return true;
                    }
                }
            }
            ActivePopover::IoOutMenu => {
                let tid = self.vm.selected_track_id;
                let opts = inspector_output_options(&self.vm);
                for (idx, opt) in opts.into_iter().enumerate() {
                    if id == ID_MENU_ITEM_BASE.child(idx as u64) {
                        self.popover = ActivePopover::None;
                        if let Some(tr) = self.vm.tracks.iter_mut().find(|t| t.id == tid) {
                            tr.routing_label = opt.clone();
                        }
                        actions.push(V2Action::SetTrackOutput {
                            track_id: tid,
                            output_label: opt,
                        });
                        return true;
                    }
                }
            }
            ActivePopover::AutoTargetMenu => {
                let tid = self.vm.selected_track_id;
                let targets = inspector_auto_targets(&self.vm);
                for (idx, param) in targets.into_iter().enumerate() {
                    if id == ID_MENU_ITEM_BASE.child(idx as u64) {
                        self.popover = ActivePopover::None;
                        if let Some(tr) = self.vm.tracks.iter_mut().find(|t| t.id == tid) {
                            tr.auto_label = param.clone();
                            tr.auto_open = true;
                        }
                        actions.push(V2Action::SelectTrackAutomationTarget {
                            track_id: tid,
                            param,
                        });
                        return true;
                    }
                }
            }
            ActivePopover::AutoModeMenu | ActivePopover::TopBarAutoModeMenu => {
                for (idx, &(mode, _, _)) in AUTO_MODE_OPTIONS.iter().enumerate() {
                    if id == ID_MENU_ITEM_BASE.child(idx as u64) {
                        self.popover = ActivePopover::None;
                        self.vm.auto_write_mode = mode;
                        self.vm.automation_arm = mode != topbar::TopBarAutoMode::Read;
                        actions.push(V2Action::SetAutoWriteMode(mode));
                        return true;
                    }
                }
            }
            ActivePopover::SelectionBarMore => {
                for (idx, item) in self.selbar_folded_items.clone().into_iter().enumerate() {
                    if id == ID_MENU_ITEM_BASE.child(idx as u64) {
                        self.popover = ActivePopover::None;
                        self.selbar_more_ctx = None;
                        self.handle_arranger_toolbar_click(
                            item.id,
                            purloom_ui_core::PointerButton::Primary,
                            arr_l,
                            actions,
                        );
                        return true;
                    }
                }
            }
            ActivePopover::None
            | ActivePopover::AddModulatorMenu(_)
            | ActivePopover::PianoNotes { .. } => {}
        }
        false
    }

    pub(super) fn handle_peek_click(
        &mut self,
        id: WidgetId,
        peek_ls: &[PeekLayout],
        actions: &mut Vec<V2Action>,
    ) -> bool {
        if id == peek::ID_XFADE_CURVE_EQ {
            self.vm.comp_curve = CrossfadeCurve::EqualPower;
            self.emit_comp_settings(actions);
            return true;
        }
        if id == peek::ID_XFADE_CURVE_LIN {
            self.vm.comp_curve = CrossfadeCurve::Linear;
            self.emit_comp_settings(actions);
            return true;
        }
        if id == peek::ID_XFADE_ZERO {
            self.vm.comp_zero_cross = !self.vm.comp_zero_cross;
            self.emit_comp_settings(actions);
            return true;
        }
        for pl in peek_ls {
            for (base, neighbor) in [peek::ID_PEEK_PREV, peek::ID_PEEK_NEXT]
                .into_iter()
                .zip(pl.neighbors)
            {
                if id != base.child(pl.id) {
                    continue;
                }
                if let Some((device, _)) = neighbor {
                    if let Some(p) = self
                        .workspace
                        .peeks
                        .iter_mut()
                        .find(|p| p.id == pl.id && p.target == pl.target)
                    {
                        p.target = PeekTarget::Device(device);
                        self.vm.selected_device_id = device;
                        actions.push(V2Action::SelectDevice(device));
                    }
                }
                return true;
            }
            if id == peek::ID_PEEK_CLOSE_BASE.child(pl.id) {
                self.close_peek(pl.id);
                return true;
            }
            if id == peek::ID_PEEK_PIN_BASE.child(pl.id) {
                let cur = self
                    .workspace
                    .peeks
                    .iter()
                    .find(|p| p.id == pl.id)
                    .is_some_and(|p| p.pinned);
                self.workspace.update(WorkspaceMsg::PinPeek(pl.id, !cur));
                return true;
            }
            if id == peek::ID_PEEK_PROMOTE_BASE.child(pl.id) {
                self.workspace.update(WorkspaceMsg::PromotePeek(pl.id));
                if let PeekTarget::Clip(cid) = pl.target {
                    self.open_clip_in_dock(cid, actions);
                }
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use purloom_ui_core::{Dismiss, OverlayEntry, TextEngine, ThemeCraft, ThemeId};

    #[test]
    fn context_menu_param_build_layout_outside_dismiss_and_actions() {
        let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
        let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);

        // Secondary press on Ladder 24 Cutoff knob (id 201) must NOT start drag and must build param menu.
        let knob_r = wb
            .hits
            .get(device_dock::ID_DEV_PARAM_BASE.child(201))
            .expect("Cutoff knob hit")
            .rect;
        let mut actions = Vec::new();
        let menu = wb
            .handle_secondary_press(
                device_dock::ID_DEV_PARAM_BASE.child(201),
                knob_r.center(),
                &None,
                &None,
                &None,
                &mut actions,
            )
            .expect("context menu for device param");
        assert!(wb.drag.is_none());
        let labels: Vec<&str> = menu.items.iter().map(|i| i.label).collect();
        assert_eq!(
            labels,
            vec![
                "Automate",
                "Modulate",
                "Reset to Default",
                "Copy Value",
                "Paste Value"
            ]
        );
        assert!(
            !menu.items[4].enabled,
            "Paste Value disabled until Copy Value"
        );

        // Layout + paint + ZLayer::Popover hit stack + click-outside dismissal.
        let win = Rect::new(0.0, 0.0, 1440.0, 900.0);
        let layout = layout_context_menu(&menu, win);
        let origin = Point::new(layout.rect.x, layout.rect.y);
        assert!(win.contains(origin) && layout.rect.right() <= win.right());
        let mut overlays = OverlayStack::new();
        overlays.open(
            OverlayEntry::new(layout.overlay_id, ZLayer::Popover, layout.rect)
                .anchored(layout.anchor)
                .dismiss(Dismiss::TRANSIENT),
        );
        let mut hits = HitStack::new();
        hits.begin_frame();
        register_context_menu_hits(&layout, &mut hits);
        let bg_hit = hits.hit(Point::new(origin.x + 2.0, origin.y + 2.0), Sense::CLICK);
        assert!(bg_hit.is_some());
        assert_eq!(bg_hit.unwrap().layer, ZLayer::Popover);

        // Clicking inside menu does NOT dismiss; clicking outside dismisses cleanly.
        let mut menu_opt = Some(menu);
        assert!(!dismiss_context_menu_on_outside_click(
            &mut overlays,
            layout.rect.center(),
            &mut menu_opt
        ));
        assert!(menu_opt.is_some());
        assert!(dismiss_context_menu_on_outside_click(
            &mut overlays,
            Point::new(5.0, 5.0),
            &mut menu_opt
        ));
        assert!(menu_opt.is_none());

        // Paint smoke check across theme.
        let theme = ThemeId::Night;
        let craft = ThemeCraft::for_theme(theme);
        let mut te = TextEngine::bundled_only();
        let mut cmds = Vec::new();
        let mut ctx = PaintCtx::new(theme, &craft, &mut te, &mut cmds);
        paint_context_menu(&mut ctx, &layout, &InputState::new(), false);
        assert!(!cmds.is_empty());

        // Execute Copy Value -> Paste Value onto another param, Automate, Modulate, Reset.
        let target = ContextTarget::DeviceParam {
            device_id: wb.vm.devices[1].id,
            param_id: 201,
            param_key: wb.vm.devices[1].params[0].key.clone(),
            label: wb.vm.devices[1].params[0].label.clone(),
        };
        let mut clipboard = None;
        let mut act = Vec::new();
        assert!(wb.execute_context_menu_action(
            &target,
            ContextMenuActionId::CopyValue,
            &mut clipboard,
            &mut act
        ));
        assert!(clipboard.is_some());

        // Toggle Modulate (showcase Cutoff starts modulated, so toggling twice exercises None -> Some).
        let mut mod_act = Vec::new();
        assert!(wb.execute_context_menu_action(
            &target,
            ContextMenuActionId::Modulate,
            &mut clipboard,
            &mut mod_act
        ));
        if wb.vm.devices[1].params[0].mod_range.is_none() {
            assert!(wb.execute_context_menu_action(
                &target,
                ContextMenuActionId::Modulate,
                &mut clipboard,
                &mut mod_act
            ));
        }
        assert!(mod_act.iter().any(|a| matches!(
            a,
            V2Action::SetDeviceParamModRange {
                mod_range: Some(_),
                ..
            }
        )));

        assert!(wb.execute_context_menu_action(
            &target,
            ContextMenuActionId::Automate,
            &mut clipboard,
            &mut act
        ));
        assert!(act
            .iter()
            .any(|a| matches!(a, V2Action::SelectTrackAutomationTarget { .. })));

        assert!(wb.execute_context_menu_action(
            &target,
            ContextMenuActionId::ResetToDefault,
            &mut clipboard,
            &mut act
        ));
        assert!(act
            .iter()
            .any(|a| matches!(a, V2Action::SetDeviceParam { .. })));
    }

    #[test]
    fn context_menu_clip_and_track_items_execute_expected_actions() {
        let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
        let clip = wb.vm.clips[0].clone();
        let target = ContextTarget::Clip {
            clip_id: clip.id,
            track_id: clip.track_id,
            split_tick: 240,
        };
        let menu =
            wb.build_context_menu(target.clone(), Rect::new(200.0, 200.0, 80.0, 40.0), false);
        let labels: Vec<&str> = menu.items.iter().map(|i| i.label).collect();
        assert_eq!(labels, vec!["分割", "合并片段", "并轨", "颜色", "删除"]);

        let mut clip_state = Some(menu);
        let mut cb = None;
        let mut actions = Vec::new();
        // Background click is absorbed without closing or falling through.
        assert!(wb.handle_context_menu_click(
            ID_CONTEXT_MENU_BG,
            &mut clip_state,
            &mut cb,
            &mut actions
        ));
        assert!(clip_state.is_some());
        assert!(actions.is_empty());

        assert!(wb.handle_context_menu_click(
            ID_CONTEXT_MENU_ITEM_BASE.child(0),
            &mut clip_state,
            &mut cb,
            &mut actions
        ));
        assert!(clip_state.is_none());
        assert!(actions.contains(&V2Action::SplitSelectedAt(240)));

        // Color opens clip color picker.
        let mut act2 = Vec::new();
        assert!(wb.execute_context_menu_action(
            &target,
            ContextMenuActionId::Color,
            &mut cb,
            &mut act2
        ));
        assert!(wb.vm.color_picker_open);

        assert!(wb.execute_context_menu_action(
            &target,
            ContextMenuActionId::Bounce,
            &mut cb,
            &mut act2
        ));
        assert!(act2.contains(&V2Action::BounceSelectionOrTrack));

        // Delete emits DeleteSelectedClip.
        assert!(wb.execute_context_menu_action(
            &target,
            ContextMenuActionId::Delete,
            &mut cb,
            &mut act2
        ));
        assert!(act2.contains(&V2Action::DeleteSelectedClip));
    }

    #[test]
    fn inline_numeric_entry_commits_on_enter_and_cancels_on_escape() {
        let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
        let cutoff_id = device_dock::ID_DEV_PARAM_BASE.child(201);
        let orig_val = wb.vm.devices[1].params[0].value;
        let mut session =
            wb.begin_inline_numeric_edit(cutoff_id, Rect::new(10.0, 10.0, 64.0, 22.0));
        assert!(session.is_some());

        let mut actions = Vec::new();
        for ch in ['1', '.', '2', 'k'] {
            assert!(wb.handle_inline_numeric_key(
                &mut session,
                Key::Char(ch),
                Modifiers::default(),
                &mut actions
            ));
        }
        assert!(wb.handle_inline_numeric_key(
            &mut session,
            Key::Enter,
            Modifiers::default(),
            &mut actions
        ));
        assert!(session.is_none());
        assert!(actions.iter().any(|a| matches!(
            a,
            V2Action::SetDeviceParam {
                param_id: 201,
                phase: ControlPhase::End,
                ..
            }
        )));
        assert_eq!(wb.vm.devices[1].params[0].readout, "1.20 kHz");
        assert!((wb.vm.devices[1].params[0].value - orig_val).abs() > 0.01);

        // Esc cancels cleanly with zero emitted actions and leaves track gain untouched.
        let tid = wb.vm.tracks[0].id;
        let fader_id = mixer::ID_MIX_FADER_BASE.child(tid);
        let orig_db = wb.vm.tracks[0].gain_db;
        let mut fader_sess =
            wb.begin_inline_numeric_edit(fader_id, Rect::new(20.0, 20.0, 56.0, 22.0));
        let mut cancel_actions = Vec::new();
        assert!(wb.handle_inline_numeric_key(
            &mut fader_sess,
            Key::Char('-'),
            Modifiers::default(),
            &mut cancel_actions
        ));
        assert!(wb.handle_inline_numeric_key(
            &mut fader_sess,
            Key::Char('6'),
            Modifiers::default(),
            &mut cancel_actions
        ));
        assert!(wb.handle_inline_numeric_key(
            &mut fader_sess,
            Key::Escape,
            Modifiers::default(),
            &mut cancel_actions
        ));
        assert!(fader_sess.is_none());
        assert!(cancel_actions.is_empty());
        assert!((wb.vm.tracks[0].gain_db - orig_db).abs() < 1e-6);
    }
}
