use std::f32::consts::TAU;
use std::sync::Arc;

use purloom_gfx::{
    Color, Command, LineCapStyle, LineJoinStyle, PathData, Point, Rect, Scene, StrokeStyle,
};

use crate::theme::{AmbientBackdropMode, BackdropKind, Theme};

/// Draws the theme's ambient outer shell backdrop (strictly behind floating islands,
/// never behind waveforms, MIDI notes, or dense text so work focus stays razor-sharp).
///
/// Respects `AmbientBackdropMode::{Off, Static, Calm}`, `reduced_motion`, and `FocusGuard`.
pub fn draw_shell_backdrop(
    scene: &mut Scene,
    rect: Rect,
    theme: &Theme,
    time_sec: f64,
    reduced_motion: bool,
    editing_focus: bool,
) {
    if rect.width <= 0.0 || rect.height <= 0.0 {
        return;
    }
    let spec = theme.backdrop;
    let p = &theme.palette;

    if spec.mode == AmbientBackdropMode::Off {
        scene.push(Command::Rect {
            rect,
            radius: 0.0,
            color: p.shell_base,
        });
        return;
    }

    let animated = spec.mode == AmbientBackdropMode::Calm
        && !(reduced_motion && theme.focus_guard.pause_motion_on_reduced_motion);
    let phase = if animated && time_sec.is_finite() {
        // Gentle meditative drift (~0.055 Hz = 18-second period) so peripheral motion never distracts.
        ((time_sec * 0.055).rem_euclid(1.0) as f32) * TAU
    } else {
        0.0
    };
    let focus_scale = if editing_focus && theme.focus_guard.dim_ambient_while_editing {
        spec.focus_dim.clamp(0.15, 1.0)
    } else {
        1.0
    };
    let intensity = (spec.intensity * focus_scale).clamp(0.0, 1.0);

    // Base atmospheric gradient across outer shell frame.
    scene.push(Command::LinearGradient {
        rect,
        radius: 0.0,
        from: Point::new(rect.x, rect.y),
        to: Point::new(rect.x, rect.bottom()),
        stops: Arc::from([
            (0.0, spec.primary),
            (0.55, p.shell_base),
            (1.0, spec.secondary),
        ]),
    });

    if intensity <= 0.01 {
        return;
    }

    scene.push(Command::PushClip(rect));
    match spec.kind {
        BackdropKind::OceanWaves => draw_ocean_waves(
            scene,
            rect,
            spec.accent_glint,
            spec.secondary,
            phase,
            intensity,
        ),
        BackdropKind::LunarHalo => {
            draw_lunar_halo(scene, rect, spec.accent_glint, phase, intensity)
        }
        BackdropKind::BotanicalMist => {
            draw_botanical_mist(scene, rect, spec.accent_glint, phase, intensity)
        }
        BackdropKind::PaperGrain => draw_paper_skylight(scene, rect, spec.accent_glint, intensity),
        BackdropKind::BrushedMetal => draw_brushed_metal(scene, rect, spec.accent_glint, intensity),
    }
    scene.push(Command::PopClip);
}

fn draw_ocean_waves(
    scene: &mut Scene,
    rect: Rect,
    glint: Color,
    deep: Color,
    phase: f32,
    intensity: f32,
) {
    // Upper coastal skylight caustic wash visible through the floating header & island gutters.
    let top_wash = Rect::new(rect.x, rect.y, rect.width, (rect.height * 0.42).max(160.0));
    scene.push(Command::LinearGradient {
        rect: top_wash,
        radius: 0.0,
        from: Point::new(rect.x + rect.width * 0.20, rect.y),
        to: Point::new(rect.x + rect.width * 0.55, top_wash.bottom()),
        stops: Arc::from([
            (0.0, glint.with_alpha(0.24 * intensity)),
            (0.45, glint.with_alpha(0.09 * intensity)),
            (1.0, glint.with_alpha(0.0)),
        ]),
    });

    // Four layered cubic-Bezier sea-swell ribbons spanning header, mid-gutters, and lower horizon.
    let bands: [(f32, f32, f32, f32, f32); 4] = [
        (0.07, 14.0, 1.0, 0.16, 0.34),
        (0.32, 22.0, -0.7, 0.18, 0.26),
        (0.62, 28.0, 1.3, 0.22, 0.22),
        (0.84, 20.0, -1.1, 0.26, 0.18),
    ];

    let steps = 8_usize;
    for (idx, &(y_frac, amp, speed, fill_alpha, rim_alpha)) in bands.iter().enumerate() {
        let base_y = rect.y + rect.height * y_frac;
        let drift = phase * speed + (idx as f32) * 1.15;
        let mut fill_path = PathData::new();
        let mut rim_path = PathData::new();

        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let x = rect.x + rect.width * t;
            let wave = (t * TAU * 1.35 + drift).sin() * amp
                + (t * TAU * 2.7 - drift * 0.6).cos() * (amp * 0.35);
            let y = base_y + wave;
            if i == 0 {
                fill_path.move_to(Point::new(x, y));
                rim_path.move_to(Point::new(x, y));
            } else {
                let prev_t = (i - 1) as f32 / steps as f32;
                let prev_x = rect.x + rect.width * prev_t;
                let prev_wave = (prev_t * TAU * 1.35 + drift).sin() * amp
                    + (prev_t * TAU * 2.7 - drift * 0.6).cos() * (amp * 0.35);
                let prev_y = base_y + prev_wave;
                let mid_x = (prev_x + x) * 0.5;
                fill_path.cubic_to(
                    Point::new(mid_x, prev_y),
                    Point::new(mid_x, y),
                    Point::new(x, y),
                );
                rim_path.cubic_to(
                    Point::new(mid_x, prev_y),
                    Point::new(mid_x, y),
                    Point::new(x, y),
                );
            }
        }
        fill_path.line_to(Point::new(rect.right(), rect.bottom()));
        fill_path.line_to(Point::new(rect.x, rect.bottom()));
        fill_path.close();

        let body_color = deep.mix(glint, 0.22 + (idx as f32) * 0.05);
        scene.push(Command::Path {
            path: Arc::new(fill_path),
            fill: Some(body_color.with_alpha(fill_alpha * intensity)),
            stroke: None,
        });
        scene.push(Command::Path {
            path: Arc::new(rim_path),
            fill: None,
            stroke: Some(StrokeStyle {
                width: 1.25,
                cap: LineCapStyle::Round,
                join: LineJoinStyle::Round,
                dash: None,
                color: glint.with_alpha(rim_alpha * intensity),
            }),
        });
    }
}

fn draw_lunar_halo(scene: &mut Scene, rect: Rect, glint: Color, phase: f32, intensity: f32) {
    let shift = phase.sin() * (rect.width * 0.04);
    let cx = rect.x + rect.width * 0.5 + shift;
    let cy = rect.y - rect.height * 0.08;
    for (radius_frac, alpha) in [(0.42_f32, 0.055_f32), (0.24, 0.075), (0.12, 0.06)] {
        scene.push(Command::Circle {
            center: Point::new(cx, cy),
            radius: rect.width.max(rect.height) * radius_frac,
            color: glint.with_alpha(alpha * intensity),
        });
    }
}

fn draw_botanical_mist(scene: &mut Scene, rect: Rect, glint: Color, phase: f32, intensity: f32) {
    let drift = phase.sin() * 14.0;
    let mut hill = PathData::new();
    let y0 = rect.y + rect.height * 0.72;
    hill.move_to(Point::new(rect.x, y0 + drift * 0.4));
    hill.cubic_to(
        Point::new(rect.x + rect.width * 0.32, y0 - 44.0 + drift),
        Point::new(rect.x + rect.width * 0.68, y0 + 38.0 - drift),
        Point::new(rect.right(), y0 - 18.0),
    );
    hill.line_to(Point::new(rect.right(), rect.bottom()));
    hill.line_to(Point::new(rect.x, rect.bottom()));
    hill.close();
    scene.push(Command::Path {
        path: Arc::new(hill),
        fill: Some(glint.with_alpha(0.08 * intensity)),
        stroke: None,
    });
}

fn draw_paper_skylight(scene: &mut Scene, rect: Rect, glint: Color, intensity: f32) {
    let skylight = Rect::new(rect.x, rect.y, rect.width, (rect.height * 0.28).max(80.0));
    scene.push(Command::LinearGradient {
        rect: skylight,
        radius: 0.0,
        from: Point::new(rect.x, rect.y),
        to: Point::new(rect.x, skylight.bottom()),
        stops: Arc::from([
            (0.0, glint.with_alpha(0.32 * intensity)),
            (1.0, glint.with_alpha(0.0)),
        ]),
    });
}

fn draw_brushed_metal(scene: &mut Scene, rect: Rect, glint: Color, intensity: f32) {
    // Diagonal satin machined sheen ready for future opt-in Anodized Aluminum themes.
    scene.push(Command::LinearGradient {
        rect,
        radius: 0.0,
        from: Point::new(rect.x, rect.y),
        to: Point::new(rect.right(), rect.bottom()),
        stops: Arc::from([
            (0.0, glint.with_alpha(0.14 * intensity)),
            (0.38, glint.with_alpha(0.02 * intensity)),
            (0.62, glint.with_alpha(0.10 * intensity)),
            (1.0, glint.with_alpha(0.0)),
        ]),
    });
}
