use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui_core::{
    radius, type_scale, CursorIcon, Elevation, HitRegion, HitStack, InputState, Sense, TextAlign,
    WidgetId, ZLayer,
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
    pub context_badge: &'static str,
    pub buttons: Vec<SelectionBarButton>,
}

pub fn layout_selection_bar(
    arr: &ArrangerLayout,
    vm: &StudioViewModel,
    range_selection: Option<(u64, f64, f64)>,
) -> Option<SelectionBarLayout> {
    if arr.timeline_rect.width < 200.0 || arr.timeline_rect.height < 64.0 {
        return None;
    }

    let sel_ids = vm.effective_selected_clip_ids();
    let (anchor_rect, badge, specs): (Rect, &'static str, Vec<(WidgetId, &'static str, Icon)>) =
        if let Some((_tid, t0, t1)) = range_selection.filter(|(_, a, b)| (*b - *a).abs() > 1.0) {
            let x0 = arr.viewport.tick_to_x(t0.min(t1)).clamp(arr.timeline_rect.x, arr.timeline_rect.right());
            let x1 = arr.viewport.tick_to_x(t0.max(t1)).clamp(arr.timeline_rect.x, arr.timeline_rect.right());
            let anchor = Rect::new(x0, arr.timeline_rect.y + 8.0, (x1 - x0).max(24.0), 44.0);
            (
                anchor,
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
            let mut min_x = f32::INFINITY;
            let mut min_y = f32::INFINITY;
            let mut max_x = f32::NEG_INFINITY;
            let mut max_y = f32::NEG_INFINITY;
            let mut any_visible = false;
            for &(cid, cr) in &arr.clip_rects {
                if sel_ids.contains(&cid) {
                    min_x = min_x.min(cr.x);
                    min_y = min_y.min(cr.y);
                    max_x = max_x.max(cr.right());
                    max_y = max_y.max(cr.bottom());
                    any_visible = true;
                }
            }
            let anchor = if any_visible {
                Rect::new(min_x, min_y, (max_x - min_x).max(24.0), (max_y - min_y).max(24.0))
            } else {
                Rect::new(arr.timeline_rect.x + 12.0, arr.timeline_rect.y + 8.0, 120.0, 44.0)
            };
            let first_clip = vm.clips.iter().find(|c| sel_ids.contains(&c.id));
            let is_multi = sel_ids.len() > 1;
            let is_midi = first_clip.is_some_and(|c| c.kind == ClipKindVm::Midi);
            if is_multi {
                (
                    anchor,
                    "多片段",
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
                    anchor,
                    "MIDI",
                    vec![
                        (ID_SELBAR_OPEN_EDITOR, "音符", Icon::TrackMidi),
                        (ID_SELBAR_OPEN_FX, "效果", Icon::Synth),
                        (ID_SPLIT, "分割", Icon::Split),
                        (ID_DUP, "复制", Icon::Duplicate),
                        (ID_CONSOLIDATE, "合并", Icon::Consolidate),
                        (ID_QUANTIZE, "量化", Icon::Quantize),
                        (ID_SELBAR_OCTAVE_UP, "+12", Icon::ChevronUp),
                        (ID_BOUNCE, "并轨", Icon::Bounce),
                        (ID_DEL_CLIP, "删除", Icon::Close),
                    ],
                )
            } else {
                (
                    anchor,
                    "音频",
                    vec![
                        (ID_SELBAR_OPEN_EDITOR, "弯曲", Icon::TrackAudio),
                        (ID_SELBAR_OPEN_FX, "效果", Icon::Synth),
                        (ID_SPLIT, "分割", Icon::Split),
                        (ID_DUP, "复制", Icon::Duplicate),
                        (ID_CONSOLIDATE, "合并", Icon::Consolidate),
                        (ID_QUANTIZE, "量化", Icon::Quantize),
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

    let pad_x = 6.0;
    let gap = 3.0;
    let bh = 22.0;
    let bar_h = 30.0;
    let max_bar_w = (arr.timeline_rect.width - 12.0).max(160.0);

    let est_w = |lbl: &str, with_icon: bool| -> f32 {
        let tw: f32 = lbl
            .chars()
            .map(|c| if c.is_ascii() { 7.0 } else { 12.4 })
            .sum();
        if with_icon {
            (14.0 + 12.0 + 4.0 + tw).ceil()
        } else {
            (12.0 + tw).ceil()
        }
    };

    let badge_w = 38.0;
    let sum_with_icons: f32 = specs.iter().map(|(_, l, _)| est_w(l, true)).sum::<f32>()
        + gap * specs.len().saturating_sub(1) as f32
        + pad_x * 2.0
        + badge_w
        + 6.0;
    let use_icons = sum_with_icons <= max_bar_w;

    let mut widths: Vec<f32> = specs.iter().map(|(_, l, _)| est_w(l, use_icons)).collect();
    let mut total_w = pad_x * 2.0
        + badge_w
        + 6.0
        + widths.iter().sum::<f32>()
        + gap * widths.len().saturating_sub(1) as f32;
    if total_w > max_bar_w {
        let avail = (max_bar_w - pad_x * 2.0 - badge_w - 6.0 - gap * widths.len().saturating_sub(1) as f32).max(40.0);
        let raw_sum: f32 = widths.iter().sum::<f32>().max(1.0);
        let scale = avail / raw_sum;
        for w in &mut widths {
            *w = (*w * scale).max(24.0);
        }
        total_w = max_bar_w;
    }

    let safe = arr.timeline_rect.inflate_xy(-6.0, -4.0);
    let desired_x = (anchor_rect.x).clamp(safe.x, (safe.right() - total_w).max(safe.x));
    let below_y = anchor_rect.bottom() + 6.0;
    let above_y = anchor_rect.y - bar_h - 6.0;
    let y = if below_y + bar_h <= safe.bottom() {
        below_y
    } else if above_y >= safe.y {
        above_y
    } else {
        (safe.bottom() - bar_h).max(safe.y)
    };
    let rect = Rect::new(desired_x, y, total_w.min(safe.width), bar_h);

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
    let r = 8.0;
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

    let badge_r = Rect::new(layout.rect.x + 6.0, layout.rect.y + 5.0, 38.0, layout.rect.height - 10.0);
    Elevation::I1Well.emit(badge_r, radius::CONTROL, pal.well, pal, ctx.cmds);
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
        color: pal.line.with_alpha(0.7),
    });

    for b in &layout.buttons {
        let icon_ideal = pill_ideal_width(ctx.text, Some(b.label), true, b.rect.height);
        let text_ideal = pill_ideal_width(ctx.text, Some(b.label), false, b.rect.height);
        let show_lbl = (b.rect.width + 0.5 >= text_ideal || b.rect.width >= 30.0).then_some(b.label);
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
