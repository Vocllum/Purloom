use std::cmp::Reverse;

use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui_core::{
    radius, type_scale, CursorIcon, HitRegion, HitStack, InputState, Sense, TextAlign, TextEngine,
    WidgetId, ZLayer,
};
use purloom_widgets::{
    draw_pill_button, pill_ideal_width, Icon, PaintCtx, PillVariant, WidgetState,
};

use crate::arranger::{
    selection_bar_monotonic_budget, ArrangerLayout, ID_BOUNCE, ID_CONSOLIDATE, ID_DEL_CLIP, ID_DUP,
    ID_QUANTIZE, ID_SPLIT, TOOLBAR_COMPACT_W,
};
use crate::snapshot::{ClipKindVm, StudioViewModel};

pub const ID_SELBAR_OPEN_EDITOR: WidgetId = WidgetId::named("selbar.open_editor");
pub const ID_SELBAR_OPEN_FX: WidgetId = WidgetId::named("selbar.open_fx");
pub const ID_SELBAR_LOOP_RANGE: WidgetId = WidgetId::named("selbar.loop_range");
pub const ID_SELBAR_REVERSE: WidgetId = WidgetId::named("selbar.reverse");
pub const ID_SELBAR_NORMALIZE: WidgetId = WidgetId::named("selbar.normalize");
pub const ID_SELBAR_OCTAVE_UP: WidgetId = WidgetId::named("selbar.octave_up");
pub const ID_SELBAR_MORE: WidgetId = WidgetId::named("selbar.more");
pub const ID_SELBAR_CUSTOMIZE: WidgetId = WidgetId::named("selbar.customize");

const PAD_X: f32 = 4.0;
const GAP: f32 = 2.0;
const BTN_H: f32 = 22.0;
const BAR_H: f32 = 28.0;
const BADGE_W: f32 = 32.0;
const BADGE_GAP: f32 = 4.0;
const ICON_BTN_W: f32 = 24.0;
const MORE_BTN_W: f32 = 22.0;
const CUSTOMIZE_W: f32 = 24.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SelectionBarTier {
    IconOnly,
    TextOnly,
    IconAndText,
}

#[derive(Clone, Copy, Debug)]
pub struct SelectionBarButton {
    pub id: WidgetId,
    pub label: &'static str,
    pub icon: Icon,
    pub rect: Rect,
    pub tier: SelectionBarTier,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SelectionBarFoldedItem {
    pub id: WidgetId,
    pub label: &'static str,
    pub icon: Icon,
}

#[derive(Clone, Debug)]
pub struct SelectionBarLayout {
    pub rect: Rect,
    pub inline_in_toolbar: bool,
    pub show_badge: bool,
    pub context_badge: &'static str,
    pub tier: SelectionBarTier,
    pub buttons: Vec<SelectionBarButton>,
    pub folded: Vec<SelectionBarFoldedItem>,
}

impl SelectionBarLayout {
    pub fn more_button_rect(&self) -> Option<Rect> {
        self.buttons
            .iter()
            .find(|b| b.id == ID_SELBAR_MORE)
            .map(|b| b.rect)
    }

    pub fn customize_button_rect(&self) -> Option<Rect> {
        self.buttons
            .iter()
            .find(|b| b.id == ID_SELBAR_CUSTOMIZE)
            .map(|b| b.rect)
    }

    pub fn visible_action_count(&self) -> usize {
        self.buttons
            .iter()
            .filter(|b| b.id != ID_SELBAR_MORE && b.id != ID_SELBAR_CUSTOMIZE)
            .count()
    }
}

fn pin_key_for_button(id: WidgetId) -> Option<&'static str> {
    if id == ID_SPLIT {
        Some("split")
    } else if id == ID_DUP {
        Some("duplicate")
    } else if id == ID_CONSOLIDATE {
        Some("consolidate")
    } else if id == ID_QUANTIZE {
        Some("quantize")
    } else if id == ID_SELBAR_REVERSE {
        Some("reverse")
    } else if id == ID_SELBAR_NORMALIZE {
        Some("normalize")
    } else if id == ID_BOUNCE {
        Some("bounce")
    } else {
        None
    }
}

/// Keep-outside priority for responsive folding (higher value stays outside longer;
/// Delete folds strictly last per V-01).
fn keep_priority(id: WidgetId) -> u8 {
    if id == ID_DEL_CLIP {
        100
    } else if id == ID_SELBAR_OPEN_EDITOR || id == ID_SELBAR_LOOP_RANGE {
        90
    } else if id == ID_SPLIT {
        80
    } else if id == ID_DUP {
        70
    } else if id == ID_CONSOLIDATE {
        60
    } else if id == ID_QUANTIZE {
        50
    } else if id == ID_SELBAR_REVERSE {
        40
    } else if id == ID_SELBAR_OCTAVE_UP {
        35
    } else if id == ID_SELBAR_NORMALIZE {
        30
    } else if id == ID_BOUNCE {
        20
    } else {
        10
    }
}

pub fn layout_selection_bar(
    arr: &ArrangerLayout,
    vm: &StudioViewModel,
    range_selection: Option<(u64, f64, f64)>,
) -> Option<SelectionBarLayout> {
    layout_selection_bar_with_pins(arr, vm, range_selection, None)
}

pub fn layout_selection_bar_with_pins(
    arr: &ArrangerLayout,
    vm: &StudioViewModel,
    range_selection: Option<(u64, f64, f64)>,
    pinned_actions: Option<&[String]>,
) -> Option<SelectionBarLayout> {
    let mut text = TextEngine::new();
    layout_selection_bar_measured(arr, vm, range_selection, pinned_actions, &mut text)
}

pub fn layout_selection_bar_measured(
    arr: &ArrangerLayout,
    vm: &StudioViewModel,
    range_selection: Option<(u64, f64, f64)>,
    pinned_actions: Option<&[String]>,
    text: &mut TextEngine,
) -> Option<SelectionBarLayout> {
    if arr.toolbar.width < 100.0 || arr.toolbar.height < 24.0 {
        return None;
    }

    let sel_ids = vm.effective_selected_clip_ids();
    let (badge, mut specs): (&'static str, Vec<(WidgetId, &'static str, Icon)>) =
        if range_selection.is_some_and(|(_, a, b)| (b - a).abs() > 1.0) {
            (
                "区间",
                vec![
                    (ID_SELBAR_LOOP_RANGE, "循环", Icon::Loop),
                    (ID_SPLIT, "分割", Icon::Split),
                    (ID_CONSOLIDATE, "合并", Icon::Consolidate),
                    (ID_DUP, "复制", Icon::Duplicate),
                    (ID_QUANTIZE, "量化", Icon::Quantize),
                    (ID_BOUNCE, "并轨", Icon::Bounce),
                    (ID_DEL_CLIP, "删除", Icon::Close),
                ],
            )
        } else if !sel_ids.is_empty() {
            let first_clip = vm.clips.iter().find(|c| sel_ids.contains(&c.id));
            let is_multi = sel_ids.len() > 1;
            let is_midi = first_clip.is_some_and(|c| c.kind == ClipKindVm::Midi);
            if is_multi {
                (
                    "多选",
                    vec![
                        (ID_CONSOLIDATE, "合并", Icon::Consolidate),
                        (ID_DUP, "复制", Icon::Duplicate),
                        (ID_SPLIT, "分割", Icon::Split),
                        (ID_QUANTIZE, "量化", Icon::Quantize),
                        (ID_BOUNCE, "并轨", Icon::Bounce),
                        (ID_DEL_CLIP, "删除", Icon::Close),
                    ],
                )
            } else if is_midi {
                (
                    "MIDI",
                    vec![
                        (ID_SELBAR_OPEN_EDITOR, "编辑", Icon::TrackMidi),
                        (ID_SPLIT, "分割", Icon::Split),
                        (ID_DUP, "复制", Icon::Duplicate),
                        (ID_QUANTIZE, "量化", Icon::Quantize),
                        (ID_SELBAR_OCTAVE_UP, "+12", Icon::ChevronUp),
                        (ID_BOUNCE, "并轨", Icon::Bounce),
                        (ID_DEL_CLIP, "删除", Icon::Close),
                    ],
                )
            } else {
                (
                    "音频",
                    vec![
                        (ID_SELBAR_OPEN_EDITOR, "采样", Icon::TrackAudio),
                        (ID_SPLIT, "分割", Icon::Split),
                        (ID_DUP, "复制", Icon::Duplicate),
                        (ID_SELBAR_REVERSE, "反转", Icon::Reverse),
                        (ID_SELBAR_NORMALIZE, "归一", Icon::Normalize),
                        (ID_BOUNCE, "并轨", Icon::Bounce),
                        (ID_DEL_CLIP, "删除", Icon::Close),
                    ],
                )
            }
        } else {
            return None;
        };

    if let Some(pins) = pinned_actions {
        let any_edit_pin = pins.iter().any(|p| {
            matches!(
                p.as_str(),
                "split"
                    | "duplicate"
                    | "consolidate"
                    | "quantize"
                    | "reverse"
                    | "normalize"
                    | "bounce"
            )
        });
        if any_edit_pin {
            specs.retain(|&(id, _, _)| {
                pin_key_for_button(id).is_none_or(|key| pins.iter().any(|p| p == key))
            });
        }
    }

    let edge_gap = if arr.toolbar.width < TOOLBAR_COMPACT_W {
        4.0
    } else {
        8.0
    };
    let inline_left = [
        arr.launcher_btn.right(),
        arr.grid_btn.right(),
        arr.snap_btn.right(),
        arr.tool_rects[3].right(),
    ]
    .into_iter()
    .fold(arr.toolbar.x + 8.0, f32::max)
        + edge_gap;
    let inline_right = arr.follow_btn.x - edge_gap;
    let physical_avail = (inline_right - inline_left).max(0.0);
    let budget = selection_bar_monotonic_budget(arr.toolbar.width).min(physical_avail);

    let min_no_badge = PAD_X * 2.0 + MORE_BTN_W + GAP + CUSTOMIZE_W;
    if budget < min_no_badge {
        return None;
    }
    let min_with_badge = PAD_X * 2.0 + BADGE_W + BADGE_GAP + MORE_BTN_W + GAP + CUSTOMIZE_W;
    let show_badge = budget >= min_with_badge;
    let budget = if show_badge { budget } else { min_no_badge };
    let chrome_base =
        PAD_X * 2.0 + if show_badge { BADGE_W + BADGE_GAP } else { 0.0 } + CUSTOMIZE_W;

    let n = specs.len();
    let icon_text_widths: Vec<f32> = specs
        .iter()
        .map(|&(_, lbl, _)| (pill_ideal_width(text, Some(lbl), true, BTN_H) + 1.0).ceil())
        .collect();
    let text_only_widths: Vec<f32> = specs
        .iter()
        .map(|&(_, lbl, _)| (pill_ideal_width(text, Some(lbl), false, BTN_H) + 1.0).ceil())
        .collect();

    let total_icon_text = chrome_base + icon_text_widths.iter().sum::<f32>() + n as f32 * GAP;
    let total_text_only = chrome_base + text_only_widths.iter().sum::<f32>() + n as f32 * GAP;
    let total_icon_only = chrome_base + n as f32 * (ICON_BTN_W + GAP);

    let (tier, visible_indices, visible_widths, folded) = if total_icon_text <= budget {
        (
            SelectionBarTier::IconAndText,
            (0..n).collect::<Vec<_>>(),
            icon_text_widths,
            Vec::new(),
        )
    } else if total_text_only <= budget {
        (
            SelectionBarTier::TextOnly,
            (0..n).collect::<Vec<_>>(),
            text_only_widths,
            Vec::new(),
        )
    } else if total_icon_only <= budget {
        (
            SelectionBarTier::IconOnly,
            (0..n).collect::<Vec<_>>(),
            vec![ICON_BTN_W; n],
            Vec::new(),
        )
    } else {
        let more_slot = MORE_BTN_W + GAP;
        let rem = (budget - chrome_base - more_slot).max(0.0);
        let k = ((rem / (ICON_BTN_W + GAP)).floor() as usize).min(n.saturating_sub(1));

        let mut ranked: Vec<usize> = (0..n).collect();
        ranked.sort_by_key(|&i| (Reverse(keep_priority(specs[i].0)), i));
        let mut keep = vec![false; n];
        for &i in ranked.iter().take(k) {
            keep[i] = true;
        }
        let mut vis_idx = Vec::with_capacity(k);
        let mut folded = Vec::with_capacity(n - k);
        for (i, &(id, label, icon)) in specs.iter().enumerate() {
            if keep[i] {
                vis_idx.push(i);
            } else {
                folded.push(SelectionBarFoldedItem { id, label, icon });
            }
        }
        let vis_w = vec![ICON_BTN_W; vis_idx.len()];
        (SelectionBarTier::IconOnly, vis_idx, vis_w, folded)
    };

    let has_more = !folded.is_empty();
    let content_w = visible_widths.iter().sum::<f32>()
        + visible_widths.len() as f32 * GAP
        + if has_more { MORE_BTN_W + GAP } else { 0.0 };
    let total_w = (chrome_base + content_w).min(physical_avail);
    let x = (inline_right - total_w).max(inline_left);
    let rect = Rect::new(x, arr.toolbar.center().y - BAR_H * 0.5, total_w, BAR_H);

    let mut bx = rect.x + PAD_X + if show_badge { BADGE_W + BADGE_GAP } else { 0.0 };
    let by = rect.center().y - BTN_H * 0.5;
    let mut buttons = Vec::with_capacity(visible_indices.len() + 2);
    for (idx, w) in visible_indices.into_iter().zip(visible_widths) {
        let (id, label, icon) = specs[idx];
        buttons.push(SelectionBarButton {
            id,
            label,
            icon,
            rect: Rect::new(bx, by, w, BTN_H),
            tier,
        });
        bx += w + GAP;
    }
    if has_more {
        buttons.push(SelectionBarButton {
            id: ID_SELBAR_MORE,
            label: "更多",
            icon: Icon::DotsHorizontal,
            rect: Rect::new(bx, by, MORE_BTN_W, BTN_H),
            tier: SelectionBarTier::IconOnly,
        });
        bx += MORE_BTN_W + GAP;
    }
    buttons.push(SelectionBarButton {
        id: ID_SELBAR_CUSTOMIZE,
        label: "定制",
        icon: Icon::Pin,
        rect: Rect::new(bx, by, CUSTOMIZE_W, BTN_H),
        tier: SelectionBarTier::IconOnly,
    });

    Some(SelectionBarLayout {
        rect,
        inline_in_toolbar: true,
        show_badge,
        context_badge: badge,
        tier,
        buttons,
        folded,
    })
}

pub fn register_selection_bar_hits(layout: &SelectionBarLayout, hits: &mut HitStack) {
    for b in &layout.buttons {
        hits.add(
            HitRegion::new(b.id, b.rect, Sense::CLICK | Sense::FOCUS)
                .layer(ZLayer::Dock)
                .cursor(CursorIcon::Pointer),
        );
    }
}

pub fn paint_selection_bar(
    ctx: &mut PaintCtx<'_>,
    layout: &SelectionBarLayout,
    input: &InputState,
    _opaque_over_glass: bool,
) {
    let pal = ctx.palette;
    let r = 7.0;
    ctx.cmds.push(Command::RoundedRect {
        rect: layout.rect,
        radii: [r; 4],
        fill: pal.sheet_2.with_alpha(0.76),
        border_width: 0.75,
        border_color: pal.select.with_alpha(0.28),
    });

    if layout.show_badge {
        let badge_r = Rect::new(
            layout.rect.x + PAD_X,
            layout.rect.y + 4.0,
            BADGE_W,
            layout.rect.height - 8.0,
        );
        ctx.cmds.push(Command::RoundedRect {
            rect: badge_r,
            radii: [radius::CHIP; 4],
            fill: pal
                .select
                .with_alpha(if ctx.is_dark() { 0.20 } else { 0.12 }),
            border_width: 0.0,
            border_color: Color::TRANSPARENT,
        });
        ctx.text.draw_label(
            layout.context_badge,
            &type_scale::CAPTION_10,
            badge_r,
            TextAlign::Center,
            pal.select,
            ctx.cmds,
        );

        let div_x = badge_r.right() + 2.0;
        ctx.cmds.push(Command::Line {
            from: Point::new(div_x, layout.rect.y + 6.0),
            to: Point::new(div_x, layout.rect.bottom() - 6.0),
            width: 1.0,
            color: pal.line.with_alpha(0.55),
        });
    }

    for b in &layout.buttons {
        if b.id == ID_SELBAR_CUSTOMIZE || b.id == ID_SELBAR_MORE {
            draw_pill_button(
                ctx,
                b.rect,
                None,
                Some(b.icon),
                PillVariant::Ghost,
                WidgetState::from_input(b.id, input),
            );
            continue;
        }
        let show_lbl = matches!(
            b.tier,
            SelectionBarTier::TextOnly | SelectionBarTier::IconAndText
        )
        .then_some(b.label);
        let show_icon = matches!(
            b.tier,
            SelectionBarTier::IconOnly | SelectionBarTier::IconAndText
        )
        .then_some(b.icon);
        let variant = if b.id == ID_DEL_CLIP {
            PillVariant::Tinted(pal.record)
        } else {
            PillVariant::Ghost
        };
        draw_pill_button(
            ctx,
            b.rect,
            show_lbl,
            show_icon,
            variant,
            WidgetState::from_input(b.id, input),
        );
    }
}
