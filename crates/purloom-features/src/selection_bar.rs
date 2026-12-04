use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui_core::{
    radius, type_scale, CursorIcon, HitRegion, HitStack, InputState, Sense, TextAlign, WidgetId,
    ZLayer,
};
use purloom_widgets::{
    draw_float_glass, draw_pill_button, pill_ideal_width, FloatGlassOptions, Icon, PaintCtx,
    PillVariant, WidgetState,
};

use crate::arranger::{
    ArrangerLayout, ID_BOUNCE, ID_CONSOLIDATE, ID_DEL_CLIP, ID_DUP, ID_QUANTIZE, ID_SPLIT,
};
use crate::snapshot::{ClipKindVm, StudioViewModel};

pub const ID_SELBAR_OPEN_EDITOR: WidgetId = WidgetId::named("selbar.open_editor");
pub const ID_SELBAR_OPEN_FX: WidgetId = WidgetId::named("selbar.open_fx");
pub const ID_SELBAR_LOOP_RANGE: WidgetId = WidgetId::named("selbar.loop_range");
pub const ID_SELBAR_REVERSE: WidgetId = WidgetId::named("selbar.reverse");
pub const ID_SELBAR_NORMALIZE: WidgetId = WidgetId::named("selbar.normalize");
pub const ID_SELBAR_OCTAVE_UP: WidgetId = WidgetId::named("selbar.octave_up");
pub const ID_SELBAR_CUSTOMIZE: WidgetId = WidgetId::named("selbar.customize");

const CUSTOMIZE_W: f32 = 24.0;
const MIN_BUTTON_W: f32 = 22.0;

#[derive(Clone, Copy, Debug)]
pub struct SelectionBarButton {
    pub id: WidgetId,
    pub label: &'static str,
    pub icon: Icon,
    pub rect: Rect,
}

#[derive(Clone, Debug)]
pub struct SelectionBarLayout {
    pub rect: Rect,
    pub inline_in_toolbar: bool,
    pub context_badge: &'static str,
    pub buttons: Vec<SelectionBarButton>,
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
    if arr.timeline_rect.width < 200.0 || arr.timeline_rect.height < 64.0 {
        return None;
    }

    let sel_ids = vm.effective_selected_clip_ids();
    let (badge, mut specs): (&'static str, Vec<(WidgetId, &'static str, Icon)>) =
        if range_selection.is_some_and(|(_, a, b)| (b - a).abs() > 1.0) {
            (
                "区间",
                vec![
                    (ID_SELBAR_LOOP_RANGE, "循环", Icon::Loop),
                    (ID_SPLIT, "切分", Icon::Split),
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
                        (ID_SELBAR_NORMALIZE, "归一", Icon::Bounce),
                        (ID_BOUNCE, "并轨", Icon::Export),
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
    specs.push((ID_SELBAR_CUSTOMIZE, "定制", Icon::Pin));

    let inline_left = [
        arr.launcher_btn.right(),
        arr.grid_btn.right(),
        arr.snap_btn.right(),
        arr.tool_rects[3].right(),
    ]
    .into_iter()
    .fold(arr.toolbar.x + 8.0, f32::max)
        + 10.0;
    let inline_right = arr.follow_btn.x - 8.0;
    let inline_avail = inline_right - inline_left;

    let pad_x = 5.0;
    let gap = 3.0;
    let bh = 22.0;
    let bar_h = 28.0;
    let badge_w = 36.0;
    let chrome_w = pad_x * 2.0 + badge_w + 6.0 + gap * specs.len().saturating_sub(1) as f32;
    let min_total_w = chrome_w
        + specs
            .iter()
            .map(|&(id, _, _)| {
                if id == ID_SELBAR_CUSTOMIZE {
                    CUSTOMIZE_W
                } else {
                    MIN_BUTTON_W
                }
            })
            .sum::<f32>();
    let inline_in_toolbar = inline_avail >= 240.0 && inline_avail >= min_total_w;
    let max_bar_w = if inline_in_toolbar {
        inline_avail
    } else {
        (arr.ruler_rect.width - 16.0).max(160.0)
    };

    let est_w = |id: WidgetId, lbl: &str, with_icon: bool| -> f32 {
        if id == ID_SELBAR_CUSTOMIZE {
            return CUSTOMIZE_W;
        }
        let tw: f32 = lbl
            .chars()
            .map(|c| if c.is_ascii() { 6.8 } else { 12.2 })
            .sum();
        if with_icon {
            (12.0 + 12.0 + 4.0 + tw).ceil()
        } else {
            (11.0 + tw).ceil()
        }
    };

    let sum_with_icons: f32 = specs
        .iter()
        .map(|&(id, l, _)| est_w(id, l, true))
        .sum::<f32>()
        + gap * specs.len().saturating_sub(1) as f32
        + pad_x * 2.0
        + badge_w
        + 6.0;
    let use_icons = sum_with_icons <= max_bar_w;

    let mut widths: Vec<f32> = specs
        .iter()
        .map(|&(id, l, _)| est_w(id, l, use_icons))
        .collect();
    let mut total_w = pad_x * 2.0
        + badge_w
        + 6.0
        + widths.iter().sum::<f32>()
        + gap * widths.len().saturating_sub(1) as f32;
    if total_w > max_bar_w {
        let flex: Vec<usize> = specs
            .iter()
            .enumerate()
            .filter(|&(_, &(id, _, _))| id != ID_SELBAR_CUSTOMIZE)
            .map(|(i, _)| i)
            .collect();
        let flex_avail = max_bar_w - chrome_w - CUSTOMIZE_W;
        let est_sum: f32 = flex.iter().map(|&i| widths[i]).sum();
        let min_sum = MIN_BUTTON_W * flex.len() as f32;
        let squeeze = ((flex_avail - min_sum) / (est_sum - min_sum).max(1.0)).clamp(0.0, 1.0);
        for i in flex {
            widths[i] = MIN_BUTTON_W + (widths[i] - MIN_BUTTON_W) * squeeze;
        }
        total_w = max_bar_w;
    }

    let rect = if inline_in_toolbar {
        let w = total_w.min(inline_avail);
        let x = (inline_right - w).max(inline_left);
        Rect::new(x, arr.toolbar.center().y - bar_h * 0.5, w, bar_h)
    } else {
        let w = total_w.min((arr.ruler_rect.width - 12.0).max(120.0));
        let x = (arr.ruler_rect.right() - w - 6.0).max(arr.ruler_rect.x + 6.0);
        Rect::new(x, arr.ruler_rect.y + 6.0, w, bar_h)
    };

    let mut bx = rect.x + pad_x + badge_w + 6.0;
    let by = rect.center().y - bh * 0.5;
    let mut buttons = Vec::with_capacity(specs.len());
    for ((id, label, icon), w) in specs.into_iter().zip(widths) {
        if bx + w > rect.right() - pad_x + 0.5 {
            break;
        }
        buttons.push(SelectionBarButton {
            id,
            label,
            icon,
            rect: Rect::new(bx, by, w, bh),
        });
        bx += w + gap;
    }

    Some(SelectionBarLayout {
        rect,
        inline_in_toolbar,
        context_badge: badge,
        buttons,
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
    opaque_over_glass: bool,
) {
    let pal = ctx.palette;
    let r = 7.0;
    if layout.inline_in_toolbar {
        ctx.cmds.push(Command::RoundedRect {
            rect: layout.rect,
            radii: [r; 4],
            fill: pal.sheet_2.with_alpha(0.76),
            border_width: 0.75,
            border_color: pal.select.with_alpha(0.28),
        });
    } else {
        draw_float_glass(
            layout.rect,
            FloatGlassOptions {
                radius: r,
                opaque_over_glass,
                reduce_transparency: ctx.reduce_transparency,
                ..FloatGlassOptions::default()
            },
            pal,
            ctx.craft,
            ctx.cmds,
        );
    }

    let badge_r = Rect::new(
        layout.rect.x + 5.0,
        layout.rect.y + 4.0,
        36.0,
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

    let div_x = badge_r.right() + 3.0;
    ctx.cmds.push(Command::Line {
        from: Point::new(div_x, layout.rect.y + 6.0),
        to: Point::new(div_x, layout.rect.bottom() - 6.0),
        width: 1.0,
        color: pal.line.with_alpha(0.55),
    });

    for b in &layout.buttons {
        if b.id == ID_SELBAR_CUSTOMIZE {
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
        let icon_ideal = pill_ideal_width(ctx.text, Some(b.label), true, b.rect.height);
        let (label_w, _) = ctx.text.measure(b.label, &type_scale::LABEL_12);
        let label_pad = 6.0_f32.min(b.rect.width * 0.15);
        let show_lbl = (b.rect.width - label_pad * 2.0 >= label_w + 1.0).then_some(b.label);
        let show_icon = (b.rect.width + 0.5 >= icon_ideal || show_lbl.is_none()).then_some(b.icon);
        let variant = if b.id == ID_DEL_CLIP {
            PillVariant::Tinted(Color::rgb(0xC8, 0x43, 0x35))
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
