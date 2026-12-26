//! Floating `E4 Float` Dual Kawase glass Peek cards (Clip Piano Roll, Device EQ, Crossfade).

#[path = "peek_cards.rs"]
mod cards;

use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui_core::{
    radius, type_scale, CursorIcon, HitRegion, HitStack, InputState, PeekState, PeekTarget, Sense,
    TextAlign, WidgetId, ZLayer, PPQ, SMALL_TARGET_SLOP,
};
use purloom_widgets::{
    draw_float_glass, draw_pill_button, draw_well, FloatGlassOptions, Icon, PaintCtx, PillVariant,
    WidgetState,
};

use crate::arranger::TRACK_HEADER_W;
use crate::piano_roll::{piano_roll_bounds, pitch_label};
use crate::snapshot::{StudioViewModel, ViewMode};

pub const ID_PEEK_HEADER_BASE: WidgetId = WidgetId::named("peek.header");
pub const ID_PEEK_PIN_BASE: WidgetId = WidgetId::named("peek.pin");
pub const ID_PEEK_PROMOTE_BASE: WidgetId = WidgetId::named("peek.promote");
pub const ID_PEEK_CLOSE_BASE: WidgetId = WidgetId::named("peek.close");
pub const ID_PEEK_PREV: WidgetId = WidgetId::named("peek.previous");
pub const ID_PEEK_NEXT: WidgetId = WidgetId::named("peek.next");
pub const ID_PEEK_KNOB_BASE: WidgetId = WidgetId::named("peek.knob");
pub const ID_XFADE_CURVE_EQ: WidgetId = WidgetId::named("peek.xfade.eq");
pub const ID_XFADE_CURVE_LIN: WidgetId = WidgetId::named("peek.xfade.lin");
pub const ID_XFADE_ZERO: WidgetId = WidgetId::named("peek.xfade.zero");

#[derive(Clone, Debug)]
pub struct PeekLayout {
    pub id: u64,
    pub target: PeekTarget,
    pub rect: Rect,
    pub header: Rect,
    pub pin_btn: Rect,
    pub promote_btn: Rect,
    pub close_btn: Rect,
    pub neighbors: [Option<(u64, Rect)>; 2],
    pub knobs: Vec<(u64, Rect)>,
    pub xfade_eq: Option<Rect>,
    pub xfade_lin: Option<Rect>,
    pub xfade_zero: Option<Rect>,
}

pub fn layout_peek(peek: &PeekState, viewport: Rect, vm: &StudioViewModel) -> PeekLayout {
    layout_peek_scaled(peek, viewport, vm, 1.0)
}

pub(crate) fn layout_peek_scaled(
    peek: &PeekState,
    viewport: Rect,
    vm: &StudioViewModel,
    scale_t: f32,
) -> PeekLayout {
    const PEEK_MARGIN: f32 = 12.0;
    let (raw_w, raw_h) = match peek.target {
        PeekTarget::Clip(_) => (512.0, 290.0),
        PeekTarget::Device(_) => (528.0, 294.0),
        PeekTarget::Crossfade(_) => (284.0, 198.0),
        PeekTarget::Track(_) => (420.0, 240.0),
    };
    let margin_x = if viewport.width >= raw_w + PEEK_MARGIN * 2.0 {
        PEEK_MARGIN
    } else {
        ((viewport.width - 120.0) * 0.5).clamp(0.0, PEEK_MARGIN)
    };
    let margin_y = if viewport.height >= raw_h + PEEK_MARGIN * 2.0 {
        PEEK_MARGIN
    } else {
        ((viewport.height - 90.0) * 0.5).clamp(0.0, PEEK_MARGIN)
    };
    let base_w = raw_w.min((viewport.width - margin_x * 2.0).max(120.0));
    let base_h = raw_h.min((viewport.height - margin_y * 2.0).max(90.0));

    let min_x = viewport.x + margin_x;
    let max_x = (viewport.right() - base_w - margin_x).max(min_x);
    let min_y = viewport.y + margin_y;
    let max_y = (viewport.bottom() - base_h - margin_y).max(min_y);

    let header_clear_x = if matches!(vm.view_mode, ViewMode::Arrange | ViewMode::Mix) {
        let candidate = viewport.x + TRACK_HEADER_W + margin_x;
        if candidate <= max_x {
            candidate
        } else {
            min_x
        }
    } else {
        min_x
    };

    let (base_x, base_y) = match peek.target {
        PeekTarget::Clip(_) => (
            header_clear_x + (max_x - header_clear_x) * 0.65,
            (viewport.y + (viewport.height - base_h) * 0.52).clamp(min_y, max_y),
        ),
        PeekTarget::Device(_) => (
            header_clear_x + (max_x - header_clear_x) * 0.5,
            (viewport.y + (viewport.height - base_h) * 0.5).clamp(min_y, max_y),
        ),
        PeekTarget::Crossfade(_) => (
            (viewport.x + (viewport.width - base_w) * 0.5).clamp(min_x, max_x),
            (viewport.y + (viewport.height - base_h) * 0.25).clamp(min_y, max_y),
        ),
        PeekTarget::Track(_) => (
            header_clear_x + (max_x - header_clear_x) * 0.5,
            (viewport.y + (viewport.height - base_h) * 0.45).clamp(min_y, max_y),
        ),
    };
    let rx = (base_x + peek.offset[0]).clamp(min_x, max_x);
    let ry = (base_y + peek.offset[1]).clamp(min_y, max_y);
    let t = scale_t.clamp(0.0, 1.25);
    let scale = 0.92 + 0.08 * t;
    let w = (base_w * scale)
        .min((viewport.width - margin_x * 2.0).max(120.0))
        .max(120.0);
    let h = (base_h * scale)
        .min((viewport.height - margin_y * 2.0).max(90.0))
        .max(90.0);
    let dst_cx = rx + base_w * 0.5;
    let dst_cy = ry + base_h * 0.5;
    let (cx, cy) = if t < 0.999 && (peek.anchor[2] > 0.0 || peek.anchor[3] > 0.0) {
        let ac_x = peek.anchor[0] + peek.anchor[2] * 0.5;
        let ac_y = peek.anchor[1] + peek.anchor[3] * 0.5;
        let shift = (1.0 - t).clamp(0.0, 1.0) * 0.28;
        (
            dst_cx + (ac_x - dst_cx) * shift,
            dst_cy + (ac_y - dst_cy) * shift,
        )
    } else {
        (dst_cx, dst_cy)
    };
    let max_rect_x = (viewport.right() - w - margin_x).max(min_x);
    let max_rect_y = (viewport.bottom() - h - margin_y).max(min_y);
    let rect = Rect::new(
        (cx - w * 0.5).clamp(min_x, max_rect_x),
        (cy - h * 0.5).clamp(min_y, max_rect_y),
        w,
        h,
    );

    let header = Rect::new(rect.x, rect.y, rect.width, 34.0);
    let close_btn = Rect::new(rect.right() - 28.0, rect.y + 7.0, 20.0, 20.0);
    let pin_btn = Rect::new(close_btn.x - 24.0, rect.y + 7.0, 20.0, 20.0);
    let promote_btn = Rect::new(pin_btn.x - 96.0, rect.y + 6.0, 92.0, 22.0);

    let mut neighbors = [None; 2];
    let mut knobs = Vec::new();
    let (mut xfade_eq, mut xfade_lin, mut xfade_zero) = (None, None, None);
    match peek.target {
        PeekTarget::Device(dev_id) => {
            if let Some(index) = vm.devices.iter().position(|d| d.id == dev_id) {
                let dev = &vm.devices[index];
                if promote_btn.x - rect.x >= 138. {
                    let button = |x| Rect::new(x, rect.y + 5., 24., 24.);
                    neighbors[0] = index
                        .checked_sub(1)
                        .map(|i| (vm.devices[i].id, button(rect.x + 6.)));
                    neighbors[1] = vm
                        .devices
                        .get(index + 1)
                        .map(|d| (d.id, button(promote_btn.x - 28.)));
                }
                let count = dev.params.len();
                if count > 0 {
                    if count <= 8 {
                        let ky = rect.bottom() - 80.0;
                        let kw = (rect.width - 28.0) / count as f32;
                        for (i, p) in dev.params.iter().enumerate() {
                            knobs.push((
                                p.id,
                                Rect::new(rect.x + 14.0 + i as f32 * kw, ky, kw, 68.0),
                            ));
                        }
                    } else {
                        let cols = count.div_ceil(2).clamp(4, 8);
                        let rows = count.div_ceil(cols);
                        let ky = rect.bottom() - (rows as f32 * 46.0 + 10.0);
                        let kw = (rect.width - 28.0) / cols as f32;
                        for (i, p) in dev.params.iter().enumerate() {
                            let row = (i / cols) as f32;
                            let col = (i % cols) as f32;
                            knobs.push((
                                p.id,
                                Rect::new(rect.x + 14.0 + col * kw, ky + row * 46.0, kw, 44.0),
                            ));
                        }
                    }
                }
            }
        }
        PeekTarget::Crossfade(_) => {
            let cy = rect.y + 134.0;
            xfade_eq = Some(Rect::new(rect.right() - 182.0, cy, 102.0, 22.0));
            xfade_lin = Some(Rect::new(rect.right() - 80.0, cy, 68.0, 22.0));
            xfade_zero = Some(Rect::new(rect.right() - 42.0, rect.y + 166.0, 28.0, 16.0));
        }
        _ => {}
    }

    PeekLayout {
        id: peek.id,
        target: peek.target,
        rect,
        header,
        pin_btn,
        promote_btn,
        close_btn,
        neighbors,
        knobs,
        xfade_eq,
        xfade_lin,
        xfade_zero,
    }
}

pub fn register_peek_hits(layout: &PeekLayout, hits: &mut HitStack) {
    hits.add(
        HitRegion::new(
            WidgetId::named("peek.body").child(layout.id),
            layout.rect,
            Sense::CLICK,
        )
        .layer(ZLayer::FloatPeek),
    );
    hits.add(
        HitRegion::new(
            ID_PEEK_HEADER_BASE.child(layout.id),
            layout.header,
            Sense::CLICK | Sense::DRAG,
        )
        .layer(ZLayer::FloatPeek)
        .cursor(CursorIcon::Move),
    );
    for (id, neighbor) in [ID_PEEK_PREV, ID_PEEK_NEXT]
        .into_iter()
        .zip(layout.neighbors)
    {
        if let Some((_, rect)) = neighbor {
            hits.add(
                HitRegion::new(id.child(layout.id), rect, Sense::CLICK | Sense::FOCUS)
                    .layer(ZLayer::FloatPeek)
                    .cursor(CursorIcon::Pointer),
            );
        }
    }
    hits.add(
        HitRegion::new(
            ID_PEEK_PROMOTE_BASE.child(layout.id),
            layout.promote_btn,
            Sense::CLICK,
        )
        .layer(ZLayer::FloatPeek)
        .cursor(CursorIcon::Pointer),
    );
    hits.add(
        HitRegion::new(
            ID_PEEK_PIN_BASE.child(layout.id),
            layout.pin_btn,
            Sense::CLICK,
        )
        .layer(ZLayer::FloatPeek)
        .cursor(CursorIcon::Pointer),
    );
    hits.add(
        HitRegion::new(
            ID_PEEK_CLOSE_BASE.child(layout.id),
            layout.close_btn,
            Sense::CLICK,
        )
        .layer(ZLayer::FloatPeek)
        .cursor(CursorIcon::Pointer),
    );
    for &(pid, kr) in &layout.knobs {
        hits.add(
            HitRegion::new(
                ID_PEEK_KNOB_BASE.child(pid),
                kr,
                Sense::CLICK | Sense::DRAG | Sense::FOCUS,
            )
            .layer(ZLayer::FloatPeek)
            .cursor(CursorIcon::ResizeNs)
            .slop(SMALL_TARGET_SLOP),
        );
    }
    if let Some(r) = layout.xfade_eq {
        hits.add(
            HitRegion::new(ID_XFADE_CURVE_EQ, r, Sense::CLICK)
                .layer(ZLayer::FloatPeek)
                .cursor(CursorIcon::Pointer),
        );
    }
    if let Some(r) = layout.xfade_lin {
        hits.add(
            HitRegion::new(ID_XFADE_CURVE_LIN, r, Sense::CLICK)
                .layer(ZLayer::FloatPeek)
                .cursor(CursorIcon::Pointer),
        );
    }
    if let Some(r) = layout.xfade_zero {
        hits.add(
            HitRegion::new(ID_XFADE_ZERO, r, Sense::CLICK)
                .layer(ZLayer::FloatPeek)
                .cursor(CursorIcon::Pointer),
        );
    }
}

pub fn paint_peek(
    ctx: &mut PaintCtx<'_>,
    layout: &PeekLayout,
    peek: &PeekState,
    vm: &StudioViewModel,
    input: &InputState,
) {
    let dark = ctx.is_dark();
    let opts = FloatGlassOptions {
        radius: radius::FLOAT,
        border_color: dark.then_some(ctx.palette.line_strong),
        fill_override: dark.then_some(ctx.palette.raised),
        min_opacity: if matches!(layout.target, PeekTarget::Device(_)) {
            if dark {
                0.95
            } else {
                0.94
            }
        } else {
            0.
        },
        reduce_transparency: ctx.reduce_transparency,
        ..FloatGlassOptions::default()
    };
    draw_float_glass(layout.rect, opts, ctx.palette, ctx.craft, ctx.cmds);
    ctx.cmds.push(Command::PushRoundedClip {
        rect: layout.rect,
        radius: radius::FLOAT,
    });

    match layout.target {
        PeekTarget::Clip(_) | PeekTarget::Track(_) => paint_clip_peek(ctx, layout, peek, vm, input),
        PeekTarget::Device(dev_id) => {
            cards::paint_device_peek(ctx, layout, peek, dev_id, vm, input)
        }
        PeekTarget::Crossfade(_) => cards::paint_crossfade_peek(ctx, layout, vm, input),
    }
    ctx.cmds.push(Command::PopClip);
}

fn paint_clip_peek(
    ctx: &mut PaintCtx<'_>,
    layout: &PeekLayout,
    peek: &PeekState,
    vm: &StudioViewModel,
    input: &InputState,
) {
    let pal = ctx.palette;
    let secondary_ink = if ctx.is_dark() { pal.sub } else { pal.muted };
    let r = layout.rect;
    let clip = match layout.target {
        PeekTarget::Clip(cid) => vm.clips.iter().find(|c| c.id == cid),
        _ => None,
    }
    .or_else(|| vm.selected_clip());
    let track = clip
        .and_then(|c| vm.tracks.iter().find(|t| t.id == c.track_id))
        .or_else(|| vm.selected_track());
    let tcol = clip
        .map(|c| c.color(ctx.theme))
        .unwrap_or_else(|| vm.track_color(vm.selected_track_id, ctx.theme));

    ctx.cmds.push(Command::Circle {
        center: Point::new(r.x + 16.0, layout.header.center().y),
        radius: 3.5,
        color: tcol,
    });
    let clip_title = clip.map_or("未选择片段", |c| c.title.as_str());
    ctx.text.draw_label(
        clip_title,
        &type_scale::LABEL_13,
        Rect::new(r.x + 26.0, r.y, 100.0, layout.header.height),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    let bar_ticks = vm.bar_ticks();
    let sub_lbl = if let Some(c) = clip {
        let s_bar = (c.start_tick / bar_ticks).floor() as u32 + 1;
        let e_bar = ((c.start_tick + c.length_ticks) / bar_ticks)
            .ceil()
            .max(f64::from(s_bar)) as u32;
        let tr_name = track.map_or("轨道", |t| t.name.as_str());
        format!("{tr_name} · {s_bar}–{e_bar} 小节")
    } else {
        track.map_or("—".to_owned(), |t| t.name.clone())
    };
    let sub_x = r.x + 132.0;
    let sub_w = (layout.promote_btn.x - sub_x - 6.0).max(40.0);
    ctx.text.draw_label(
        &sub_lbl,
        &type_scale::SMALL_10_5,
        Rect::new(sub_x, r.y, sub_w, layout.header.height),
        TextAlign::Start,
        secondary_ink,
        ctx.cmds,
    );
    draw_pill_button(
        ctx,
        layout.promote_btn,
        Some("在编辑中打开 ›"),
        None,
        PillVariant::Neutral,
        WidgetState::from_input(ID_PEEK_PROMOTE_BASE.child(layout.id), input),
    );
    draw_pill_button(
        ctx,
        layout.pin_btn,
        None,
        Some(Icon::Pin),
        PillVariant::Ghost,
        WidgetState::from_input(ID_PEEK_PIN_BASE.child(layout.id), input).active(peek.pinned),
    );
    draw_pill_button(
        ctx,
        layout.close_btn,
        None,
        Some(Icon::Close),
        PillVariant::Ghost,
        WidgetState::from_input(ID_PEEK_CLOSE_BASE.child(layout.id), input),
    );

    let grid = Rect::new(
        r.x + 12.0,
        layout.header.bottom() + 4.0,
        r.width - 24.0,
        r.height - 72.0,
    );
    draw_well(grid, radius::CONTROL, Some(pal.canvas), pal, ctx.cmds);
    ctx.cmds.push(Command::PushRoundedClip {
        rect: grid,
        radius: radius::CONTROL,
    });

    let (p_min, p_max, clip_start_beat, clip_beats) = piano_roll_bounds(vm);
    let rows = (p_max - p_min + 1).max(1) as f32;
    let row_h = grid.height / rows;
    let beat_w = (grid.width - 24.0) / clip_beats.max(1.0);
    let gx = grid.x + 24.0;
    let bar_q = (bar_ticks / PPQ) as f32;
    let num_bars = (clip_beats / bar_q).ceil().max(1.0) as u32;
    for b in 0..num_bars {
        let bx = gx + b as f32 * bar_q * beat_w;
        ctx.cmds.push(Command::Line {
            from: Point::new(bx, grid.y),
            to: Point::new(bx, grid.bottom()),
            width: 0.75,
            color: pal.line.with_alpha(0.55),
        });
    }
    for p in [p_max, (p_min + p_max) / 2, p_min] {
        if let Some(lbl) = pitch_label(p) {
            ctx.text.draw_label(
                &lbl,
                &type_scale::CAPTION_10,
                Rect::new(
                    grid.x + 4.0,
                    grid.y + (p_max - p) as f32 * row_h,
                    20.0,
                    12.0,
                ),
                TextAlign::Start,
                secondary_ink,
                ctx.cmds,
            );
        }
    }
    for note in &vm.midi_notes {
        if !(p_min..=p_max).contains(&note.pitch) {
            continue;
        }
        let nr = Rect::new(
            gx + note.start_beat * beat_w,
            grid.y + (p_max - note.pitch) as f32 * row_h,
            (note.len_beats * beat_w).max(4.0),
            (row_h - 1.0).max(3.5),
        );
        ctx.cmds.push(Command::RoundedRect {
            rect: nr,
            radii: [2.0; 4],
            fill: tcol,
            border_width: if note.selected { 1.25 } else { 0.0 },
            border_color: if note.selected {
                pal.select
            } else {
                Color::TRANSPARENT
            },
        });
    }
    let ph_beats = (vm.playhead_tick / PPQ) as f32 - clip_start_beat;
    if ph_beats >= 0.0 && ph_beats <= clip_beats {
        let ph_x = gx + ph_beats * beat_w;
        ctx.cmds.push(Command::Line {
            from: Point::new(ph_x, grid.y),
            to: Point::new(ph_x, grid.bottom()),
            width: 1.25,
            color: pal.playhead,
        });
    }
    ctx.cmds.push(Command::PopClip);

    let sel_cnt = vm.midi_notes.iter().filter(|n| n.selected).count();
    let stats_notes: Vec<_> = if sel_cnt > 0 {
        vm.midi_notes.iter().filter(|n| n.selected).collect()
    } else {
        vm.midi_notes.iter().collect()
    };
    let footer_lbl = if stats_notes.is_empty() {
        "0 个音符".to_owned()
    } else {
        let vmin = stats_notes.iter().map(|n| n.velocity).min().unwrap_or(0);
        let vmax = stats_notes.iter().map(|n| n.velocity).max().unwrap_or(0);
        if sel_cnt > 0 {
            format!(
                "已选 {} · {} 个音符 · 力度 {}–{}",
                sel_cnt,
                vm.midi_notes.len(),
                vmin,
                vmax
            )
        } else {
            format!("{} 个音符 · 力度 {}–{}", vm.midi_notes.len(), vmin, vmax)
        }
    };
    ctx.text.draw_label(
        &footer_lbl,
        &type_scale::CAPTION_10,
        Rect::new(r.x + 14.0, r.bottom() - 26.0, r.width - 28.0, 18.0),
        TextAlign::Start,
        secondary_ink,
        ctx.cmds,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use purloom_ui_core::{TextEngine, ThemeCraft, ThemeId};

    fn rel_luminance(c: Color) -> f32 {
        let lin = |v: f32| {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
    }

    fn contrast_ratio(a: Color, b: Color) -> f32 {
        let la = rel_luminance(a);
        let lb = rel_luminance(b);
        let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn peek_clamps_default_and_extreme_drag_offsets_inside_safe_bounds() {
        let vm = crate::snapshot::test_fixture_vm();
        // Arranger center pane at 1440x900 (2160x1350 @ 1.5x)
        let center = Rect::new(288.0, 56.0, 844.0, 496.0);
        for target in [
            PeekTarget::Clip(vm.selected_clip_id),
            PeekTarget::Device(vm.selected_device_id),
            PeekTarget::Crossfade(1),
            PeekTarget::Track(vm.selected_track_id),
        ] {
            for offset in [
                [0.0, 0.0],
                [-5000.0, -5000.0],
                [5000.0, 5000.0],
                [5000.0, -5000.0],
                [-5000.0, 5000.0],
            ] {
                let mut peek = PeekState::new(1, target, [0.0; 4]);
                peek.offset = offset;
                let pl = layout_peek_scaled(&peek, center, &vm, 1.0);
                assert!(
                    pl.rect.x >= center.x + 12.0 - 0.01
                        && pl.rect.right() <= center.right() - 12.0 + 0.01
                        && pl.rect.y >= center.y + 12.0 - 0.01
                        && pl.rect.bottom() <= center.bottom() - 12.0 + 0.01,
                    "peek {target:?} offset={offset:?} overflowed center: {:?} vs {:?}",
                    pl.rect,
                    center
                );
                if offset == [0.0, 0.0]
                    && matches!(
                        target,
                        PeekTarget::Clip(_) | PeekTarget::Device(_) | PeekTarget::Track(_)
                    )
                {
                    assert!(
                        pl.rect.x >= center.x + TRACK_HEADER_W + 12.0 - 0.01,
                        "default {target:?} peek covered track headers: {:?} vs header_right={}",
                        pl.rect,
                        center.x + TRACK_HEADER_W
                    );
                }
            }
        }
    }

    #[test]
    fn night_peek_uses_dark_smoked_glass_and_high_contrast_ink() {
        let night = ThemeId::Night;
        let pal = night.palette();
        let craft = ThemeCraft::for_theme(night);
        let vm = crate::snapshot::test_fixture_vm();
        let center = Rect::new(288.0, 56.0, 844.0, 356.0);
        let peek = PeekState::new(1, PeekTarget::Device(vm.selected_device_id), [0.0; 4]);
        let layout = layout_peek_scaled(&peek, center, &vm, 1.0);

        let mut text = TextEngine::bundled_only();
        let mut cmds = Vec::new();
        let input = InputState::new();
        let mut ctx = PaintCtx::with_palette(night, pal, &craft, &mut text, &mut cmds);
        paint_peek(&mut ctx, &layout, &peek, &vm, &input);

        let glass_fill = cmds.iter().find_map(|c| match c {
            Command::RoundedRect { rect, fill, .. } if (*rect == layout.rect) && fill.a > 0.5 => {
                Some(*fill)
            }
            _ => None,
        });
        let fill = glass_fill.expect("Night peek must emit smoked glass RoundedRect");
        assert!(
            rel_luminance(fill) < 0.08,
            "Night peek glass fill must be dark smoked glass, got {fill:?}"
        );
        assert!(
            contrast_ratio(pal.ink, pal.raised) >= 7.0,
            "Night peek primary ink contrast must be >= 7:1"
        );
        assert!(
            contrast_ratio(pal.sub, pal.raised) >= 7.0,
            "Night peek secondary ink contrast must be >= 7:1"
        );
    }
}
