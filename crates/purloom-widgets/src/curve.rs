//! Hardware-display visualizers inside `I1 Well`:
//! - Ladder 24 / Tilt EQ frequency response curve with `100 / 1k / 10k` grid and interactive node.
//! - Poly Synth multi-voice unison oscillator waveform display.

use std::f32::consts::TAU;
use std::sync::Arc;

use purloom_gfx::{
    Color, Command, LineCapStyle, LineJoinStyle, PathData, Point, Rect, StrokeStyle,
};
use purloom_ui_core::{radius, type_scale, TextAlign};

use crate::sheet::draw_well_crafted;
use crate::PaintCtx;

/// Filter topology for [`draw_eq_curve`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FilterMode {
    #[default]
    LowPass24,
    LowPass12,
    BandPass,
    HighPass,
    Tilt,
}

/// Visual specification for [`draw_eq_curve`].
#[derive(Clone, Copy, Debug)]
pub struct EqCurveSpec<'a> {
    pub mode: FilterMode,
    /// Normalized log cutoff frequency (`0.0` = 20 Hz, `1.0` = 20 kHz).
    pub cutoff_norm: f32,
    /// Resonance / Q amount (`0.0..=1.0`).
    pub resonance: f32,
    /// Tilt gain in dB (`-6.0..=+6.0`), used when `mode == FilterMode::Tilt`.
    pub tilt_db: f32,
    /// Track colour (D31: device displays inherit track colour).
    pub accent: Color,
    /// Optional top-left readout (e.g. `"2.40 kHz · Q 18%"`).
    pub header_readout: Option<&'a str>,
    pub show_freq_grid: bool,
}

impl EqCurveSpec<'_> {
    pub fn new(mode: FilterMode, cutoff_norm: f32, resonance: f32, accent: Color) -> Self {
        Self {
            mode,
            cutoff_norm,
            resonance,
            tilt_db: 0.0,
            accent,
            header_readout: None,
            show_freq_grid: true,
        }
    }
}

/// Maps normalized `0..=1` log position to Hz (`20 Hz .. 20 kHz`).
pub fn norm_to_freq_hz(norm: f32) -> f32 {
    20.0 * 1000.0_f32.powf(norm.clamp(0.0, 1.0))
}

/// Maps Hz (`20..20_000`) to normalized `0..=1` log x-position.
pub fn freq_hz_to_norm(hz: f32) -> f32 {
    (hz.clamp(20.0, 20_000.0) / 20.0).log10() / 3.0
}

/// Computes visual filter magnitude in dB (`-24..=+12`) at frequency `hz`.
fn filter_response_db(spec: &EqCurveSpec<'_>, hz: f32) -> f32 {
    let fc = norm_to_freq_hz(spec.cutoff_norm).max(20.0);
    let ratio = (hz / fc).max(1e-4);
    let q = 0.707 + spec.resonance.clamp(0.0, 1.0) * 6.5;

    match spec.mode {
        FilterMode::LowPass12 | FilterMode::LowPass24 => {
            let r2 = ratio * ratio;
            let denom = ((1.0 - r2).powi(2) + (ratio / q).powi(2)).sqrt().max(1e-4);
            let mag = 1.0 / denom;
            let db = 20.0 * mag.log10();
            if spec.mode == FilterMode::LowPass24 && ratio > 1.0 {
                // Steeper 24 dB/oct rolloff past cutoff
                (db * 1.75).clamp(-26.0, 14.0)
            } else {
                db.clamp(-26.0, 14.0)
            }
        }
        FilterMode::HighPass => {
            let r2 = ratio * ratio;
            let denom = ((1.0 - r2).powi(2) + (ratio / q).powi(2)).sqrt().max(1e-4);
            let mag = r2 / denom;
            (20.0 * mag.log10()).clamp(-26.0, 14.0)
        }
        FilterMode::BandPass => {
            let r2 = ratio * ratio;
            let denom = ((1.0 - r2).powi(2) + (ratio / q).powi(2)).sqrt().max(1e-4);
            let mag = (ratio / q.max(0.8)) / denom;
            (20.0 * mag.log10() + spec.resonance * 6.0).clamp(-26.0, 14.0)
        }
        FilterMode::Tilt => {
            let log_pos = ratio.log10();
            let shelf = (log_pos * 1.65).tanh();
            (shelf * spec.tilt_db.clamp(-9.0, 9.0)).clamp(-12.0, 12.0)
        }
    }
}

/// Draws a Ladder 24 / Tilt EQ frequency response visualizer inside an `I1 Well`.
/// Returns the screen-space center of the interactive cutoff/resonance node dot.
pub fn draw_eq_curve(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    spec: &EqCurveSpec<'_>,
    node_hovered: bool,
    node_dragging: bool,
) -> Point {
    if rect.is_empty() {
        return Point::new(0.0, 0.0);
    }
    let pal = ctx.palette;
    let r = radius::CONTROL;
    draw_well_crafted(rect, r, None, pal, ctx.craft, ctx.cmds);
    ctx.cmds.push(Command::PushRoundedClip { rect, radius: r });

    let pad_top = if spec.header_readout.is_some() {
        18.0
    } else {
        8.0
    };
    let pad_bot = if spec.show_freq_grid { 15.0 } else { 6.0 };
    let plot = Rect::new(
        rect.x + 2.0,
        rect.y + pad_top,
        (rect.width - 4.0).max(4.0),
        (rect.height - pad_top - pad_bot).max(8.0),
    );
    let db_to_y = |db: f32| {
        // +12 dB at top, 0 dB at ~36% from top, -24 dB at bottom
        let t = (12.0 - db.clamp(-24.0, 12.0)) / 36.0;
        plot.y + t * plot.height
    };

    // 1. Reference 0 dB line + 100 / 1k / 10k log frequency grid
    let zero_y = db_to_y(0.0);
    ctx.cmds.push(Command::Line {
        from: Point::new(rect.x, zero_y),
        to: Point::new(rect.right(), zero_y),
        width: 0.75,
        color: pal.line.with_alpha(0.55),
    });

    if spec.show_freq_grid {
        let show_labels = rect.width >= 96.0;
        let mut last_label_right = f32::NEG_INFINITY;
        for &(hz, label) in &[(100.0, "100"), (1_000.0, "1k"), (10_000.0, "10k")] {
            let x = plot.x + freq_hz_to_norm(hz) * plot.width;
            ctx.cmds.push(Command::Line {
                from: Point::new(x, rect.y + 2.0),
                to: Point::new(x, rect.bottom() - 2.0),
                width: 0.75,
                color: pal.line.with_alpha(0.45),
            });
            if show_labels {
                let tw = ctx.text.measure(label, &type_scale::CAPTION_10).0;
                let (lr, align, actual_left, actual_right) = if x + 26.0 > plot.right() {
                    let lr = Rect::new((x - 27.0).max(plot.x), rect.bottom() - 14.0, 24.0, 12.0);
                    let right = lr.right();
                    let left = (right - tw).max(lr.x);
                    (lr, TextAlign::End, left, right)
                } else {
                    let lr = Rect::new(
                        x + 3.0,
                        rect.bottom() - 14.0,
                        (plot.right() - (x + 3.0)).clamp(0.0, 28.0),
                        12.0,
                    );
                    let left = lr.x;
                    let right = (left + tw).min(lr.right());
                    (lr, TextAlign::Start, left, right)
                };
                if lr.width >= tw
                    && actual_left >= last_label_right + 3.0
                    && actual_right <= plot.right() + 0.01
                {
                    ctx.text.draw_label(
                        label,
                        &type_scale::CAPTION_10,
                        lr,
                        align,
                        pal.muted,
                        ctx.cmds,
                    );
                    last_label_right = actual_right;
                }
            }
        }
    }

    // 2. Frequency response filled area + stroked path
    const SAMPLES: usize = 64;
    let mut stroke_path = PathData::new();
    let mut fill_path = PathData::new();
    let bottom_y = rect.bottom();

    for i in 0..=SAMPLES {
        let t = i as f32 / SAMPLES as f32;
        let x = plot.x + t * plot.width;
        let db = filter_response_db(spec, norm_to_freq_hz(t));
        let y = db_to_y(db);
        let pt = Point::new(x, y);
        if i == 0 {
            stroke_path.move_to(pt);
            fill_path.move_to(Point::new(x, bottom_y));
            fill_path.line_to(pt);
        } else {
            stroke_path.line_to(pt);
            fill_path.line_to(pt);
        }
    }
    fill_path.line_to(Point::new(plot.right(), bottom_y));
    fill_path.close();

    ctx.cmds.push(Command::Path {
        path: Arc::new(fill_path),
        fill: Some(spec.accent.with_alpha(0.16)),
        stroke: None,
    });
    let mut line_style = StrokeStyle::new(1.75, spec.accent);
    line_style.cap = LineCapStyle::Round;
    line_style.join = LineJoinStyle::Round;
    ctx.cmds.push(Command::Path {
        path: Arc::new(stroke_path),
        fill: None,
        stroke: Some(line_style),
    });

    // 3. Interactive cutoff/resonance node dot
    let node_x = plot.x + spec.cutoff_norm.clamp(0.0, 1.0) * plot.width;
    let node_db = filter_response_db(spec, norm_to_freq_hz(spec.cutoff_norm));
    let node = Point::new(node_x, db_to_y(node_db));
    if node_hovered || node_dragging {
        ctx.cmds.push(Command::Circle {
            center: node,
            radius: if node_dragging { 9.0 } else { 7.5 },
            color: spec.accent.with_alpha(0.24),
        });
    }
    let dot_r = if node_dragging { 4.2 } else { 3.6 };
    ctx.cmds.push(Command::Circle {
        center: node,
        radius: dot_r,
        color: pal.raised,
    });
    ctx.cmds.push(Command::Arc {
        center: node,
        radius: dot_r,
        start: 0.0,
        sweep: TAU,
        width: 1.75,
        color: if node_dragging {
            pal.select
        } else {
            spec.accent
        },
    });

    // 4. Optional header readout
    if let Some(readout) = spec.header_readout {
        let rr = Rect::new(
            rect.x + 8.0,
            rect.y + 3.0,
            (rect.width - 16.0).max(0.0),
            14.0,
        );
        ctx.text.draw_label(
            readout,
            &type_scale::MONO_10_5,
            rr,
            TextAlign::Start,
            pal.sub,
            ctx.cmds,
        );
    }

    ctx.cmds.push(Command::PopClip);
    node
}

/// Oscillator wave shape for [`draw_osc_display`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OscWave {
    #[default]
    Saw,
    Square,
    Triangle,
    Sine,
}

/// Visual specification for [`draw_osc_display`] (Poly Synth unison oscillator).
#[derive(Clone, Copy, Debug)]
pub struct OscDisplaySpec<'a> {
    pub wave: OscWave,
    /// Unison detune spread (`0.0..=1.0`), controlling phase-fan width of ghost voices.
    pub detune_norm: f32,
    /// Number of active unison voices (`1..=8`).
    pub voices: u8,
    pub accent: Color,
    pub header_readout: Option<&'a str>,
}

fn eval_wave(wave: OscWave, phase: f32) -> f32 {
    let p = phase.rem_euclid(1.0);
    match wave {
        OscWave::Saw => 2.0 * p - 1.0,
        OscWave::Square => {
            if p < 0.5 {
                0.88
            } else {
                -0.88
            }
        }
        OscWave::Triangle => 1.0 - 4.0 * (p - 0.5).abs(),
        OscWave::Sine => (p * TAU).sin(),
    }
}

/// Draws a Poly Synth unison oscillator waveform inside an `I1 Well`.
pub fn draw_osc_display(ctx: &mut PaintCtx<'_>, rect: Rect, spec: &OscDisplaySpec<'_>) {
    if rect.is_empty() {
        return;
    }
    let pal = ctx.palette;
    let r = radius::CONTROL;
    draw_well_crafted(rect, r, None, pal, ctx.craft, ctx.cmds);
    ctx.cmds.push(Command::PushRoundedClip { rect, radius: r });

    let top_pad = if spec.header_readout.is_some() {
        18.0
    } else {
        8.0
    };
    let plot = Rect::new(
        rect.x + 6.0,
        rect.y + top_pad,
        (rect.width - 12.0).max(4.0),
        (rect.height - top_pad - 8.0).max(8.0),
    );
    let mid_y = plot.center().y;
    let amp = plot.height * 0.42;

    // Subtle center axis
    ctx.cmds.push(Command::Line {
        from: Point::new(rect.x, mid_y),
        to: Point::new(rect.right(), mid_y),
        width: 0.75,
        color: pal.line.with_alpha(0.5),
    });

    // Layered unison ghost voices + primary wave
    let layers = spec.voices.clamp(1, 5) as usize;
    let detune = spec.detune_norm.clamp(0.0, 1.0);
    let cycles = 3.5_f32;
    let samples = 72usize;

    for layer in 0..layers {
        let is_primary = layer == layers - 1;
        let offset_idx = if layers == 1 {
            0.0
        } else {
            (layer as f32 / (layers - 1) as f32) - 0.5
        };
        let phase_shift = if is_primary {
            0.0
        } else {
            offset_idx * (0.14 + detune * 0.28)
        };
        let mut path = PathData::new();
        for i in 0..=samples {
            let t = i as f32 / samples as f32;
            let x = plot.x + t * plot.width;
            let y = mid_y - eval_wave(spec.wave, t * cycles + phase_shift) * amp;
            if i == 0 {
                path.move_to(Point::new(x, y));
            } else {
                path.line_to(Point::new(x, y));
            }
        }
        let color = if is_primary {
            spec.accent
        } else {
            spec.accent.with_alpha(0.18 + 0.08 * layer as f32)
        };
        let mut st = StrokeStyle::new(if is_primary { 1.65 } else { 1.0 }, color);
        st.cap = LineCapStyle::Round;
        st.join = LineJoinStyle::Round;
        ctx.cmds.push(Command::Path {
            path: Arc::new(path),
            fill: None,
            stroke: Some(st),
        });
    }

    if let Some(readout) = spec.header_readout {
        let rr = Rect::new(
            rect.x + 8.0,
            rect.y + 3.0,
            (rect.width - 16.0).max(0.0),
            14.0,
        );
        ctx.text.draw_label(
            readout,
            &type_scale::MONO_10_5,
            rr,
            TextAlign::Start,
            pal.sub,
            ctx.cmds,
        );
    }

    ctx.cmds.push(Command::PopClip);
}
