use purloom_gfx::{Color, Command, Point, Rect};

use super::{meter_fraction, snapped};
use crate::layout::tidy;
use crate::{SlotId, TelemetrySlotKind, Ui, WidgetId};

const CLIP_CAP_PX: f32 = 4.0;
const CLIP_GAP_PX: f32 = 2.0;
const LED_CELL_PX: f32 = 2.5;
const LED_GAP_PX: f32 = 1.0;
const WELL_RADIUS: f32 = 2.0;

/// Real telemetry reading for one audio channel (never synthesized or faked).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChannelMeterReading {
    pub peak_db: f32,
    pub rms_db: Option<f32>,
    pub peak_hold_db: Option<f32>,
    pub clipped: bool,
}

impl Default for ChannelMeterReading {
    fn default() -> Self {
        Self {
            peak_db: f32::NEG_INFINITY,
            rms_db: None,
            peak_hold_db: None,
            clipped: false,
        }
    }
}

/// Stereo telemetry state: `Idle` draws outlined empty slots (no reading != measured silence).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum MeterReading {
    #[default]
    Idle,
    Active([ChannelMeterReading; 2]),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MeterOrientation {
    #[default]
    Vertical,
    Horizontal,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LevelMeterSpec {
    pub reading: MeterReading,
    pub orientation: MeterOrientation,
    pub show_clip_latch: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LevelMeterResponse {
    pub clip_cleared: bool,
}

fn channel_bars(rect: Rect, orientation: MeterOrientation) -> [Rect; 2] {
    let rect = snapped(tidy(rect));
    match orientation {
        MeterOrientation::Vertical => {
            let width = ((rect.width - 2.0) / 2.0).floor().max(1.0);
            [0.0, 1.0].map(|ch| Rect::new(rect.x + ch * (width + 2.0), rect.y, width, rect.height))
        }
        MeterOrientation::Horizontal => {
            let height = ((rect.height - 2.0) / 2.0).floor().max(1.0);
            [0.0, 1.0].map(|ch| Rect::new(rect.x, rect.y + ch * (height + 2.0), rect.width, height))
        }
    }
}

impl Ui {
    /// Registers a high-frequency meter slot and draws real telemetry readings (Peak + RMS + Hold + Clip latch).
    pub fn meter_slot(
        &mut self,
        slot: SlotId,
        id: Option<WidgetId>,
        rect: Rect,
        spec: &LevelMeterSpec,
    ) -> LevelMeterResponse {
        let kind = match spec.orientation {
            MeterOrientation::Vertical => TelemetrySlotKind::MeterVertical,
            MeterOrientation::Horizontal => TelemetrySlotKind::MeterHorizontal,
        };
        self.register_telemetry_slot(slot, tidy(rect), kind);
        self.level_meter(id, rect, spec)
    }

    /// Theme-aware stereo level meter driven strictly by real telemetry values (zero fake activity).
    pub fn level_meter(
        &mut self,
        id: Option<WidgetId>,
        rect: Rect,
        spec: &LevelMeterSpec,
    ) -> LevelMeterResponse {
        let rect = snapped(tidy(rect));
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return LevelMeterResponse::default();
        }
        let p = self.theme().palette;
        let c = self.theme().components;

        let (clip_rect, meter_rect) = if spec.show_clip_latch {
            match spec.orientation {
                MeterOrientation::Vertical if rect.height > CLIP_CAP_PX + CLIP_GAP_PX + 2.0 => (
                    Some(Rect::new(rect.x, rect.y, rect.width, CLIP_CAP_PX)),
                    Rect::new(
                        rect.x,
                        rect.y + CLIP_CAP_PX + CLIP_GAP_PX,
                        rect.width,
                        rect.height - CLIP_CAP_PX - CLIP_GAP_PX,
                    ),
                ),
                MeterOrientation::Horizontal if rect.width > CLIP_CAP_PX + CLIP_GAP_PX + 2.0 => (
                    Some(Rect::new(
                        rect.right() - CLIP_CAP_PX,
                        rect.y,
                        CLIP_CAP_PX,
                        rect.height,
                    )),
                    Rect::new(
                        rect.x,
                        rect.y,
                        rect.width - CLIP_CAP_PX - CLIP_GAP_PX,
                        rect.height,
                    ),
                ),
                _ => (None, rect),
            }
        } else {
            (None, rect)
        };

        let mut clip_cleared = false;
        if let (Some(widget_id), Some(cap)) = (id, clip_rect) {
            if self.interact(widget_id, cap).clicked {
                clip_cleared = true;
            }
        }

        let dark = self.theme().is_dark();
        let bars = channel_bars(meter_rect, spec.orientation);
        let scene = self.scene();

        match spec.reading {
            MeterReading::Idle => {
                // Strictly outlines only on Idle so real-telemetry honesty tests hold.
                if let Some(cap) = clip_rect {
                    scene.push(Command::Outline {
                        rect: cap,
                        radius: WELL_RADIUS,
                        width: 1.0,
                        color: p.border_subtle.with_alpha(0.85),
                    });
                }
                for bar in bars {
                    scene.push(Command::Outline {
                        rect: bar,
                        radius: WELL_RADIUS,
                        width: 1.0,
                        color: p.border_subtle.with_alpha(0.85),
                    });
                }
            }
            MeterReading::Active(channels) => {
                let well_fill = if dark {
                    p.shell_inset.mix(p.shadow, 0.42)
                } else {
                    p.shell_inset.mix(p.text_primary, 0.08)
                };
                let well_rim = p.border_subtle.with_alpha(if dark { 0.58 } else { 0.65 });
                let unlit_led = if dark {
                    p.border_subtle.with_alpha(0.22)
                } else {
                    p.border_strong.with_alpha(0.18)
                };

                if let Some(cap) = clip_rect {
                    let any_clip = channels.iter().any(|ch| ch.clipped);
                    if any_clip {
                        scene.push(Command::Shadow {
                            rect: cap,
                            radius: WELL_RADIUS,
                            blur: 5.0,
                            spread: 0.5,
                            offset: Point::new(0.0, 0.0),
                            color: c.meter_clip.with_alpha(0.55),
                        });
                        scene.push(Command::Rect {
                            rect: cap,
                            radius: WELL_RADIUS,
                            color: c.meter_clip,
                        });
                    } else {
                        scene.push(Command::Rect {
                            rect: cap,
                            radius: WELL_RADIUS,
                            color: well_fill,
                        });
                        scene.push(Command::Outline {
                            rect: cap,
                            radius: WELL_RADIUS,
                            width: 1.0,
                            color: well_rim,
                        });
                    }
                }

                let mid_frac = meter_fraction(-6.0);
                let high_frac = meter_fraction(0.0);

                for (bar, ch) in bars.into_iter().zip(channels) {
                    scene.push(Command::Rect {
                        rect: bar,
                        radius: WELL_RADIUS,
                        color: well_fill,
                    });
                    scene.push(Command::Outline {
                        rect: bar,
                        radius: WELL_RADIUS,
                        width: 1.0,
                        color: well_rim,
                    });

                    let peak_frac = meter_fraction(ch.peak_db);
                    let rms_frac = ch.rms_db.filter(|v| v.is_finite()).map(meter_fraction);
                    let has_rms = rms_frac.is_some();

                    let (span, pad_cross) = match spec.orientation {
                        MeterOrientation::Vertical => (
                            (bar.height - 2.0).max(0.0),
                            if bar.width >= 4.0 { 1.0 } else { 0.0 },
                        ),
                        MeterOrientation::Horizontal => (
                            (bar.width - 2.0).max(0.0),
                            if bar.height >= 4.0 { 1.0 } else { 0.0 },
                        ),
                    };

                    if span >= 2.0 {
                        let step = LED_CELL_PX + LED_GAP_PX;
                        let count = ((span + LED_GAP_PX) / step).floor().max(1.0) as usize;
                        for idx in 0..count {
                            let offset = idx as f32 * step;
                            let cell_len = LED_CELL_PX.min((span - offset).max(0.0));
                            if cell_len < 0.75 {
                                break;
                            }
                            let cell_start = offset / span;
                            let cell_mid = ((offset + cell_len * 0.5) / span).clamp(0.0, 1.0);
                            let cell_rect = match spec.orientation {
                                MeterOrientation::Vertical => Rect::new(
                                    bar.x + pad_cross,
                                    bar.bottom() - 1.0 - offset - cell_len,
                                    (bar.width - pad_cross * 2.0).max(1.0),
                                    cell_len,
                                ),
                                MeterOrientation::Horizontal => Rect::new(
                                    bar.x + 1.0 + offset,
                                    bar.y + pad_cross,
                                    cell_len,
                                    (bar.height - pad_cross * 2.0).max(1.0),
                                ),
                            };

                            let color = if let Some(rf) = rms_frac.filter(|&rf| cell_start < rf) {
                                let _ = rf;
                                led_gradient_color(
                                    cell_mid,
                                    mid_frac,
                                    high_frac,
                                    c.meter_low,
                                    c.meter_mid,
                                    c.meter_high,
                                )
                            } else if cell_start < peak_frac {
                                let base = led_gradient_color(
                                    cell_mid,
                                    mid_frac,
                                    high_frac,
                                    c.meter_low,
                                    c.meter_mid,
                                    c.meter_high,
                                );
                                if has_rms {
                                    base.with_alpha(0.56)
                                } else {
                                    base
                                }
                            } else {
                                unlit_led
                            };
                            scene.push(Command::Rect {
                                rect: cell_rect,
                                radius: 0.75,
                                color,
                            });
                        }
                    }

                    // Crisp floating peak-hold tick
                    if let Some(hold_db) = ch.peak_hold_db.filter(|v| v.is_finite()) {
                        let frac = meter_fraction(hold_db);
                        if frac > 0.0 {
                            let hold_color = if hold_db >= 0.0 {
                                c.meter_clip
                            } else if hold_db >= -6.0 {
                                c.meter_mid
                            } else {
                                c.meter_low.mix(p.highlight, if dark { 0.45 } else { 0.20 })
                            };
                            let marker = match spec.orientation {
                                MeterOrientation::Vertical => {
                                    let y = (bar.bottom() - frac * bar.height)
                                        .clamp(bar.y, (bar.bottom() - 2.0).max(bar.y));
                                    Rect::new(
                                        bar.x + pad_cross,
                                        y,
                                        (bar.width - pad_cross * 2.0).max(1.0),
                                        2.0_f32.min(bar.height),
                                    )
                                }
                                MeterOrientation::Horizontal => {
                                    let x = (bar.x + frac * bar.width - 2.0)
                                        .clamp(bar.x, (bar.right() - 2.0).max(bar.x));
                                    Rect::new(
                                        x,
                                        bar.y + pad_cross,
                                        2.0_f32.min(bar.width),
                                        (bar.height - pad_cross * 2.0).max(1.0),
                                    )
                                }
                            };
                            scene.push(Command::Rect {
                                rect: marker,
                                radius: 0.5,
                                color: hold_color,
                            });
                        }
                    }
                }
            }
        }

        LevelMeterResponse { clip_cleared }
    }
}

fn led_gradient_color(
    frac: f32,
    mid_frac: f32,
    high_frac: f32,
    low: Color,
    mid: Color,
    high: Color,
) -> Color {
    let low_blend_start = (mid_frac * 0.80).max(0.0);
    let mid_blend_start = (mid_frac + (high_frac - mid_frac) * 0.55).min(high_frac);
    if frac <= low_blend_start {
        low
    } else if frac < mid_frac {
        let t =
            ((frac - low_blend_start) / (mid_frac - low_blend_start).max(1.0e-4)).clamp(0.0, 1.0);
        low.mix(mid, t)
    } else if frac <= mid_blend_start {
        mid
    } else if frac < high_frac {
        let t =
            ((frac - mid_blend_start) / (high_frac - mid_blend_start).max(1.0e-4)).clamp(0.0, 1.0);
        mid.mix(high, t)
    } else {
        high
    }
}
