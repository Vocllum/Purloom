//! Desk backdrop, `E2 Sheet`, `I1 Well`, `E4 Float` Dual Kawase glass, and Design-Addendum splitters.

use std::sync::Arc;

use purloom_gfx::{Color, Command, LineCapStyle, Mask, PathData, Point, Rect, StrokeStyle};
use purloom_ui_core::{
    ControlCraft, Elevation, Material, Palette, ShadowKind, ThemeCraft, ThemeId,
};

/// Splitter axis orientation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Orientation {
    /// Horizontal divider line separating top and bottom regions (resizes vertically).
    Horizontal,
    /// Vertical divider line separating left and right regions (resizes horizontally).
    Vertical,
}

/// Options controlling `E4 Float` glass materiality (Peek cards, popovers, menus).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FloatGlassOptions {
    pub radius: f32,
    pub border_color: Option<Color>,
    /// Set `true` when stacking a popover over an existing translucent glass surface (Apple §12).
    pub opaque_over_glass: bool,
    pub reduce_transparency: bool,
    pub fill_override: Option<Color>,
    pub min_opacity: f32,
}

impl Default for FloatGlassOptions {
    fn default() -> Self {
        Self {
            radius: purloom_ui_core::radius::FLOAT,
            border_color: None,
            opaque_over_glass: false,
            reduce_transparency: false,
            fill_override: None,
            min_opacity: 0.,
        }
    }
}

impl FloatGlassOptions {
    pub const fn opaque_over_glass(mut self, opaque: bool) -> Self {
        self.opaque_over_glass = opaque;
        self
    }

    pub const fn reduce_transparency(mut self, reduce: bool) -> Self {
        self.reduce_transparency = reduce;
        self
    }
}

/// Paints the living theme desk underlay using an explicit (possibly cross-faded) [`Palette`].
pub fn draw_desk_backdrop_with_palette(
    rect: Rect,
    palette: &Palette,
    craft: &ThemeCraft,
    time_sec: f32,
    grain: Option<&Arc<Mask>>,
    cmds: &mut Vec<Command>,
) {
    if rect.is_empty() {
        return;
    }
    cmds.extend(craft.desk_commands(rect, palette, time_sec, grain));
}

/// Paints the living theme desk underlay via `Command::BackdropShader` (0=Day, 1=Night,
/// 2=Meadow, 3=Tide Ocean) or anodized aluminum brushed desk, plus optional paper/fibre grain.
pub fn draw_desk_backdrop(
    rect: Rect,
    theme: ThemeId,
    craft: &ThemeCraft,
    time_sec: f32,
    grain: Option<&Arc<Mask>>,
    cmds: &mut Vec<Command>,
) {
    draw_desk_backdrop_with_palette(rect, theme.palette(), craft, time_sec, grain, cmds);
}

/// Paints a floating `E2 Sheet` paper pane with drop shadows, rounded corners, and optional
/// brushed-metal material treatment.
pub fn draw_sheet(
    rect: Rect,
    radius: f32,
    fill: Option<Color>,
    palette: &Palette,
    craft: &ThemeCraft,
    cmds: &mut Vec<Command>,
) {
    if rect.is_empty() {
        return;
    }
    let sheet_alpha = craft.sheet_material.sheet_opacity.clamp(0.78, 1.0);
    let r = (radius * craft.sheet_material.corner_radius_scale.clamp(0.0, 2.0)).max(0.0);
    let raw_fill = fill.unwrap_or(palette.sheet);
    let fill = raw_fill.with_alpha((raw_fill.a * sheet_alpha).clamp(0.0, 1.0));
    if craft.brushed.is_some() {
        let layers = Elevation::E2Sheet.layers(palette);
        for l in layers.iter().filter(|l| l.kind == ShadowKind::Drop) {
            cmds.push(Command::Shadow {
                rect,
                radius: r,
                blur: l.blur,
                spread: l.spread,
                offset: l.offset,
                color: l.color,
            });
        }
        cmds.extend(craft.surface_commands(rect, r, fill));
        for l in layers.iter().filter(|l| l.kind == ShadowKind::Inner) {
            cmds.push(Command::InnerShadow {
                rect,
                radius: r,
                blur: l.blur,
                spread: l.spread,
                offset: l.offset,
                color: l.color,
            });
        }
    } else {
        Elevation::E2Sheet.emit(rect, r, fill, palette, cmds);
    }
}

/// Paints a crisp `1px` hairline seam between two docked monoplate panes.
/// On dark themes, horizontal seams add a subtle 1px `palette.light` specular below the divider.
pub fn draw_seam(from: Point, to: Point, palette: &Palette, cmds: &mut Vec<Command>) {
    cmds.push(Command::Line {
        from,
        to,
        width: 1.0,
        color: palette.line,
    });
    let is_horizontal = (from.y - to.y).abs() < 0.5;
    if is_horizontal && palette.is_dark() && palette.light.a > 0.001 {
        cmds.push(Command::Line {
            from: Point::new(from.x, from.y + 1.0),
            to: Point::new(to.x, to.y + 1.0),
            width: 1.0,
            color: palette.light,
        });
    }
}

/// Paints a recessed `I1 Well` (numeric fields, readouts, EQ/oscillator displays, fader wells).
pub fn draw_well(
    rect: Rect,
    radius: f32,
    fill: Option<Color>,
    palette: &Palette,
    cmds: &mut Vec<Command>,
) {
    if rect.is_empty() {
        return;
    }
    let fill = fill.unwrap_or(palette.well);
    Elevation::I1Well.emit(rect, radius, fill, palette, cmds);
}

/// Craft-aware recessed `I1 Well`: `Glaze` stays borderless; non-default crafts remain isolated.
pub fn draw_well_crafted(
    rect: Rect,
    radius: f32,
    fill: Option<Color>,
    palette: &Palette,
    craft: &ThemeCraft,
    cmds: &mut Vec<Command>,
) {
    if rect.is_empty() {
        return;
    }
    let base_fill = fill.unwrap_or(palette.well);
    match craft.control_craft {
        ControlCraft::Glaze => {
            Elevation::I1Well.emit(rect, radius, base_fill, palette, cmds);
        }
        ControlCraft::Letterpress => {
            Elevation::I1Well.emit(rect, radius, base_fill, palette, cmds);
            cmds.push(Command::Outline {
                rect,
                radius,
                width: 0.75,
                color: palette.line.with_alpha(0.55),
            });
        }
        ControlCraft::Frost => {
            Elevation::I1Well.emit(
                rect,
                radius,
                base_fill.with_alpha(base_fill.a * 0.74),
                palette,
                cmds,
            );
            cmds.push(Command::Outline {
                rect,
                radius,
                width: 1.0,
                color: palette.light.with_alpha(0.42),
            });
        }
        ControlCraft::Anodized => {
            let dye = craft.brushed.map_or(Color::TRANSPARENT, |metal| metal.dye);
            let streak = craft.brushed.map_or(0.4, |metal| metal.streak * 0.7);
            cmds.push(Command::BrushedMetal {
                rect,
                radius: [radius; 4],
                base: base_fill,
                tint: dye,
                chamfer_light: Color::TRANSPARENT,
                chamfer_shade: palette.shade,
                grain_strength: streak,
            });
            for l in Elevation::I1Well
                .layers(palette)
                .into_iter()
                .filter(|l| l.kind == ShadowKind::Inner)
            {
                cmds.push(Command::InnerShadow {
                    rect,
                    radius,
                    blur: l.blur,
                    spread: l.spread,
                    offset: l.offset,
                    color: l.color,
                });
            }
        }
    }
}

/// Paints an `E4 Float` glass surface (floating Peek card, popover, context menu):
/// outer E4 drop shadows -> rounded Dual Kawase `Backdrop::Blur` (when material uses glass
/// and not stacked over glass) -> translucent fill -> crisp border -> top specular sheen.
pub fn draw_float_glass(
    rect: Rect,
    opts: FloatGlassOptions,
    palette: &Palette,
    craft: &ThemeCraft,
    cmds: &mut Vec<Command>,
) {
    if rect.is_empty() {
        return;
    }
    let layers = Elevation::E4Float.layers(palette);
    let use_blur = !opts.opaque_over_glass && !opts.reduce_transparency;
    let backdrop = if use_blur {
        Elevation::E4Float.backdrop(craft)
    } else {
        None
    };

    // For translucent glass cards, blur the pristine un-shadowed backdrop FIRST, then clip
    // outer drop shadows strictly outside `rect` so shadow fills never darken the glass interior.
    if let Some(backdrop) = backdrop {
        cmds.push(Command::PushRoundedClip {
            rect,
            radius: opts.radius,
        });
        cmds.push(Command::PushLayer {
            bounds: rect,
            opacity: 1.0,
            backdrop: Some(backdrop),
        });
        cmds.push(Command::PopLayer);
        cmds.push(Command::PopClip);

        let pad = 48.0;
        let outer = rect.inflate(pad);
        let exterior_strips = [
            Rect::new(outer.x, outer.y, outer.width, pad),
            Rect::new(outer.x, rect.bottom(), outer.width, pad),
            Rect::new(outer.x, rect.y, pad, rect.height),
            Rect::new(rect.right(), rect.y, pad, rect.height),
        ];
        for strip in exterior_strips {
            cmds.push(Command::PushClip(strip));
            for l in layers.iter().filter(|l| l.kind == ShadowKind::Drop) {
                cmds.push(Command::Shadow {
                    rect,
                    radius: opts.radius,
                    blur: l.blur,
                    spread: l.spread,
                    offset: l.offset,
                    color: l.color,
                });
            }
            cmds.push(Command::PopClip);
        }
    } else {
        for l in layers.iter().filter(|l| l.kind == ShadowKind::Drop) {
            cmds.push(Command::Shadow {
                rect,
                radius: opts.radius,
                blur: l.blur,
                spread: l.spread,
                offset: l.offset,
                color: l.color,
            });
        }
    }

    let base_fill = opts.fill_override.unwrap_or(palette.raised);
    let border = opts.border_color.unwrap_or(palette.line_strong);
    let tide_border = opts
        .border_color
        .unwrap_or_else(|| palette.line_strong.mix(palette.select, 0.22));
    if backdrop.is_some() {
        // Dark smoked glass (`MoonlitGlass`, Night) keeps dark `NIGHT.raised` at ~0.72 so
        // blurred clips show through softly without any light frosted tint.
        // Sea-glass (`TideGlass`, Tide) keeps high frosted opacity (>= 0.93) over strong
        // backdrop blur so waveforms behind Crossfade Peek never hurt body text legibility.
        let (alpha, glass_border) = match craft.material {
            Material::MoonlitGlass => ((craft.float_opacity - 0.14).clamp(0.68, 0.86), border),
            Material::TideGlass => (craft.float_opacity.clamp(0.93, 0.98), tide_border),
            _ => ((craft.float_opacity - 0.05).clamp(0.76, 0.94), border),
        };
        cmds.push(Command::RoundedRect {
            rect,
            radii: [opts.radius; 4],
            fill: base_fill.with_alpha(alpha.max(opts.min_opacity).min(1.)),
            border_width: 1.0,
            border_color: glass_border,
        });
        if craft.material == Material::TideGlass {
            let inner_rim = rect.inflate(-1.0);
            if !inner_rim.is_empty() {
                cmds.push(Command::Outline {
                    rect: inner_rim,
                    radius: (opts.radius - 1.0).max(0.0),
                    width: 1.0,
                    color: palette.light.with_alpha(0.72),
                });
            }
        }
    } else {
        let fill = base_fill.with_alpha(1.0);
        if craft.brushed.is_some() && opts.fill_override.is_none() {
            cmds.extend(craft.surface_commands(rect, opts.radius, fill));
            cmds.push(Command::Outline {
                rect,
                radius: opts.radius,
                width: 1.0,
                color: border.with_alpha(border.a * 0.65),
            });
        } else if craft.material == Material::TideGlass {
            cmds.push(Command::RoundedRect {
                rect,
                radii: [opts.radius; 4],
                fill,
                border_width: 1.0,
                border_color: tide_border,
            });
            let inner_rim = rect.inflate(-1.0);
            if !inner_rim.is_empty() {
                cmds.push(Command::Outline {
                    rect: inner_rim,
                    radius: (opts.radius - 1.0).max(0.0),
                    width: 1.0,
                    color: palette.light.with_alpha(0.72),
                });
            }
        } else {
            cmds.push(Command::RoundedRect {
                rect,
                radii: [opts.radius; 4],
                fill,
                border_width: 1.0,
                border_color: border,
            });
        }
    }
    for l in layers.iter().filter(|l| l.kind == ShadowKind::Inner) {
        cmds.push(Command::InnerShadow {
            rect,
            radius: opts.radius,
            blur: l.blur,
            spread: l.spread,
            offset: l.offset,
            color: l.color,
        });
    }
}

/// Paints a panel splitter handle.
///
/// Splitters remain completely invisible during normal editing (including passive hover, where the
/// cursor alone switches to `ResizeEw`/`ResizeNs` over the `8px` seam slop). Visible grip pills
/// paint ONLY while actively dragging or when `layout_edit_mode` / `Alt` is held.
pub fn draw_splitter(
    rect: Rect,
    orientation: Orientation,
    _hovered: bool,
    active: bool,
    layout_edit_mode: bool,
    palette: &Palette,
    cmds: &mut Vec<Command>,
) {
    if rect.is_empty() || (!active && !layout_edit_mode) {
        return;
    }
    let center = rect.center();
    let (grip_color, line_alpha) = if active {
        (palette.select, 0.45)
    } else {
        (palette.line_strong, 0.24)
    };

    match orientation {
        Orientation::Vertical => {
            cmds.push(Command::Line {
                from: Point::new(center.x, rect.y + 8.0),
                to: Point::new(center.x, rect.bottom() - 8.0),
                width: 1.0,
                color: grip_color.with_alpha(line_alpha),
            });
            let pill_h = (rect.height * 0.22).clamp(24.0, 48.0);
            let pill = Rect::new(center.x - 1.5, center.y - pill_h * 0.5, 3.0, pill_h);
            cmds.push(Command::Rect {
                rect: pill,
                radius: 1.5,
                color: grip_color,
            });
        }
        Orientation::Horizontal => {
            cmds.push(Command::Line {
                from: Point::new(rect.x + 8.0, center.y),
                to: Point::new(rect.right() - 8.0, center.y),
                width: 1.0,
                color: grip_color.with_alpha(line_alpha),
            });
            let pill_w = (rect.width * 0.14).clamp(28.0, 56.0);
            let pill = Rect::new(center.x - pill_w * 0.5, center.y - 1.5, pill_w, 3.0);
            cmds.push(Command::Rect {
                rect: pill,
                radius: 1.5,
                color: grip_color,
            });
        }
    }
}

/// Paints the Figma dashed Lake outline shown around dock headers during `layout_edit_mode`.
pub fn draw_layout_edit_outline(
    rect: Rect,
    radius: f32,
    palette: &Palette,
    cmds: &mut Vec<Command>,
) {
    if rect.is_empty() {
        return;
    }
    let r = radius.min(rect.width * 0.5).min(rect.height * 0.5).max(0.0);
    let (x0, y0, x1, y1) = (rect.x, rect.y, rect.right(), rect.bottom());
    let mut path = PathData::new();
    path.move_to(Point::new(x0 + r, y0));
    path.line_to(Point::new(x1 - r, y0));
    path.quad_to(Point::new(x1, y0), Point::new(x1, y0 + r));
    path.line_to(Point::new(x1, y1 - r));
    path.quad_to(Point::new(x1, y1), Point::new(x1 - r, y1));
    path.line_to(Point::new(x0 + r, y1));
    path.quad_to(Point::new(x0, y1), Point::new(x0, y1 - r));
    path.line_to(Point::new(x0, y0 + r));
    path.quad_to(Point::new(x0, y0), Point::new(x0 + r, y0));
    path.close();

    let mut stroke = StrokeStyle::new(1.25, palette.select.with_alpha(0.75));
    stroke.cap = LineCapStyle::Round;
    stroke.dash = Some(Arc::from([4.0_f32, 3.0_f32]));
    cmds.push(Command::Path {
        path: Arc::new(path),
        fill: Some(palette.select.with_alpha(0.05)),
        stroke: Some(stroke),
    });
}

#[cfg(test)]
mod tests {
    use purloom_gfx::Backdrop;
    use purloom_ui_core::tokens::{NIGHT, TIDE};

    use super::*;

    #[test]
    #[allow(clippy::assertions_on_constants)]
    fn tide_sea_glass_frames_and_night_smoked_glass_hold_invariants() {
        let rect = Rect::new(40.0, 40.0, 284.0, 198.0);
        let tide = ThemeId::Tide;
        let tide_craft = ThemeCraft::for_theme(tide);

        let mut float_cmds = Vec::new();
        draw_float_glass(
            rect,
            FloatGlassOptions::default(),
            tide.palette(),
            &tide_craft,
            &mut float_cmds,
        );
        assert!(float_cmds.iter().any(|c| matches!(
            c,
            Command::PushLayer {
                backdrop: Some(Backdrop::Blur { radius }),
                ..
            } if *radius >= 18.0
        )));
        assert!(float_cmds.iter().any(|c| matches!(
            c,
            Command::RoundedRect { fill, .. }
                if fill.a >= 0.93
                    && (fill.r - TIDE.raised.r).abs() < 1e-4
                    && (fill.g - TIDE.raised.g).abs() < 1e-4
                    && (fill.b - TIDE.raised.b).abs() < 1e-4
        )));
        assert!(float_cmds.iter().any(|c| matches!(
            c,
            Command::Outline { rect: r, width, .. }
                if (*width - 1.0).abs() < 1e-4 && r.x > rect.x && r.right() < rect.right()
        )));

        let mut sheet_cmds = Vec::new();
        let sheet_r = purloom_ui_core::radius::SHEET;
        draw_sheet(
            rect,
            sheet_r,
            None,
            tide.palette(),
            &tide_craft,
            &mut sheet_cmds,
        );
        assert_eq!(
            sheet_cmds
                .iter()
                .filter(|c| matches!(c, Command::Shadow { .. }))
                .count(),
            2,
            "E2Sheet must emit two drop shadow layers"
        );
        assert!(sheet_cmds.iter().any(|c| matches!(
            c,
            Command::RoundedRect { radii, .. } if (radii[0] - sheet_r).abs() < 1e-4
        )));

        let night = ThemeId::Night;
        let night_craft = ThemeCraft::for_theme(night);
        let mut night_cmds = Vec::new();
        draw_float_glass(
            rect,
            FloatGlassOptions::default(),
            night.palette(),
            &night_craft,
            &mut night_cmds,
        );
        assert!(night_cmds.iter().any(|c| matches!(
            c,
            Command::RoundedRect { fill, .. }
                if (0.68..=0.86).contains(&fill.a)
                    && (fill.r - NIGHT.raised.r).abs() < 1e-4
                    && (fill.g - NIGHT.raised.g).abs() < 1e-4
                    && (fill.b - NIGHT.raised.b).abs() < 1e-4
        )));
        assert!(
            NIGHT.ink.r > 0.85 && NIGHT.ink.g > 0.85 && NIGHT.ink.b > 0.85,
            "NIGHT ink must remain high-contrast"
        );
    }
}
