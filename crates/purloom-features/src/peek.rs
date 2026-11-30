//! Floating `E4 Float` Dual Kawase glass Peek cards (Clip Piano Roll, Device EQ, Crossfade).

#[path = "peek_cards.rs"]
mod cards;

use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui_core::{
    radius, type_scale, ClipHue, CursorIcon, HitRegion, HitStack, InputState, PeekState,
    PeekTarget, Sense, TextAlign, WidgetId, ZLayer,
};
use purloom_widgets::{
    draw_float_glass, draw_pill_button, draw_well, FloatGlassOptions, Icon, PaintCtx, PillVariant,
    WidgetState,
};

use crate::snapshot::StudioViewModel;

pub const ID_PEEK_HEADER_BASE: WidgetId = WidgetId::named("peek.header");
pub const ID_PEEK_PIN_BASE: WidgetId = WidgetId::named("peek.pin");
pub const ID_PEEK_PROMOTE_BASE: WidgetId = WidgetId::named("peek.promote");
pub const ID_PEEK_CLOSE_BASE: WidgetId = WidgetId::named("peek.close");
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
    pub knobs: Vec<(u64, Rect)>,
    pub xfade_eq: Option<Rect>,
    pub xfade_lin: Option<Rect>,
    pub xfade_zero: Option<Rect>,
}

pub fn layout_peek(peek: &PeekState, viewport: Rect, vm: &StudioViewModel) -> PeekLayout {
    let (w, h) = match peek.target {
        PeekTarget::Clip(_) => (512.0, 290.0),
        PeekTarget::Device(_) => (528.0, 294.0),
        PeekTarget::Crossfade(_) => (284.0, 198.0),
        PeekTarget::Track(_) => (420.0, 240.0),
    };
    let (base_x, base_y) = match peek.target {
        PeekTarget::Clip(_) => (
            viewport.x + viewport.width * 0.56,
            viewport.y + viewport.height * 0.45,
        ),
        PeekTarget::Device(_) => (
            viewport.x + (viewport.width - w) * 0.48,
            viewport.y + viewport.height * 0.27,
        ),
        PeekTarget::Crossfade(_) => (
            viewport.x + viewport.width * 0.385,
            viewport.y + viewport.height * 0.195,
        ),
        PeekTarget::Track(_) => (
            viewport.x + (viewport.width - w) * 0.5,
            viewport.y + viewport.height * 0.35,
        ),
    };
    let rx = (base_x + peek.offset[0]).clamp(
        viewport.x + 12.0,
        (viewport.right() - w - 12.0).max(viewport.x + 12.0),
    );
    let ry = (base_y + peek.offset[1]).clamp(
        viewport.y + 56.0,
        (viewport.bottom() - h - 40.0).max(viewport.y + 56.0),
    );
    let rect = Rect::new(rx, ry, w, h);

    let header = Rect::new(rect.x, rect.y, rect.width, 34.0);
    let close_btn = Rect::new(rect.right() - 28.0, rect.y + 7.0, 20.0, 20.0);
    let pin_btn = Rect::new(close_btn.x - 24.0, rect.y + 7.0, 20.0, 20.0);
    let promote_btn = Rect::new(pin_btn.x - 96.0, rect.y + 6.0, 92.0, 22.0);

    let mut knobs = Vec::new();
    let (mut xfade_eq, mut xfade_lin, mut xfade_zero) = (None, None, None);
    match peek.target {
        PeekTarget::Device(dev_id) => {
            if let Some(dev) = vm
                .devices
                .iter()
                .find(|d| d.id == dev_id)
                .or_else(|| vm.devices.get(1))
            {
                let ky = rect.bottom() - 80.0;
                let kw = (rect.width - 28.0) / dev.params.len().max(1) as f32;
                for (i, p) in dev.params.iter().enumerate() {
                    knobs.push((p.id, Rect::new(rect.x + 14.0 + i as f32 * kw, ky, kw, 68.0)));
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
            .slop(4.0),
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
    let opts = FloatGlassOptions {
        radius: radius::FLOAT,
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
    let r = layout.rect;
    let tcol = ClipHue::Ochre.color(ctx.theme);

    ctx.cmds.push(Command::Circle {
        center: Point::new(r.x + 16.0, layout.header.center().y),
        radius: 3.5,
        color: tcol,
    });
    ctx.text.draw_label(
        "Chorus chords",
        &type_scale::LABEL_13,
        Rect::new(r.x + 26.0, r.y, 112.0, layout.header.height),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    ctx.text.draw_label(
        "Keys · 25–33 小节",
        &type_scale::SMALL_10_5,
        Rect::new(r.x + 128.0, r.y, 118.0, layout.header.height),
        TextAlign::Start,
        pal.muted,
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

    let row_h = grid.height / 25.0;
    let beat_w = (grid.width - 24.0) / 32.0;
    let gx = grid.x + 24.0;
    for b in 0..8 {
        let bx = gx + b as f32 * 4.0 * beat_w;
        ctx.cmds.push(Command::Line {
            from: Point::new(bx, grid.y),
            to: Point::new(bx, grid.bottom()),
            width: 0.75,
            color: pal.line.with_alpha(0.55),
        });
    }
    ctx.cmds.push(Command::Rect {
        rect: Rect::new(grid.x, grid.y, grid.width, row_h * 2.0),
        radius: 0.0,
        color: pal.record.with_alpha(0.08),
    });
    ctx.cmds.push(Command::Rect {
        rect: Rect::new(grid.x, grid.y + row_h * 11.0, grid.width, row_h * 2.0),
        radius: 0.0,
        color: pal.record.with_alpha(0.07),
    });
    for (p, lbl) in [(74, "D5"), (62, "D4"), (50, "D3")] {
        ctx.text.draw_label(
            lbl,
            &type_scale::CAPTION_10,
            Rect::new(grid.x + 4.0, grid.y + (74 - p) as f32 * row_h, 20.0, 12.0),
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
    }
    for note in &vm.midi_notes {
        if !(50..=74).contains(&note.pitch) {
            continue;
        }
        let nr = Rect::new(
            gx + note.start_beat * beat_w,
            grid.y + (74 - note.pitch) as f32 * row_h,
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
    let ph_x = gx + 17.0 * beat_w;
    ctx.cmds.push(Command::Line {
        from: Point::new(ph_x, grid.y),
        to: Point::new(ph_x, grid.bottom()),
        width: 1.25,
        color: pal.playhead,
    });
    ctx.cmds.push(Command::PopClip);

    ctx.text.draw_label(
        "已选 4 · 力度 89–102 · B\u{266D}4 A4 F4 A4 · B\u{266D}maj7",
        &type_scale::CAPTION_10,
        Rect::new(r.x + 14.0, r.bottom() - 26.0, r.width - 28.0, 18.0),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );
}
