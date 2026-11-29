use purloom_gfx::{Color, Command, Rect};

use super::{meter_fraction, snapped, METER_CEILING_DB};
use crate::layout::tidy;
use crate::{SlotId, TelemetrySlotKind, Ui, WidgetId};

const CLIP_CAP_PX: f32 = 4.0;
const CLIP_GAP_PX: f32 = 2.0;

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

        let bars = channel_bars(meter_rect, spec.orientation);
        let scene = self.scene();

        match spec.reading {
            MeterReading::Idle => {
                if let Some(cap) = clip_rect {
                    scene.push(Command::Outline {
                        rect: cap,
                        radius: 1.0,
                        width: 1.0,
                        color: p.border_subtle,
                    });
                }
                for bar in bars {
                    scene.push(Command::Outline {
                        rect: bar,
                        radius: 1.0,
                        width: 1.0,
                        color: p.border_subtle,
                    });
                }
            }
            MeterReading::Active(channels) => {
                if let Some(cap) = clip_rect {
                    let any_clip = channels.iter().any(|ch| ch.clipped);
                    scene.push(Command::Rect {
                        rect: cap,
                        radius: 1.0,
                        color: if any_clip {
                            c.meter_clip
                        } else {
                            p.shell_inset
                        },
                    });
                }
                let bands: [(f32, Color); 3] = [
                    (-6.0, c.meter_low),
                    (0.0, c.meter_mid),
                    (METER_CEILING_DB, c.meter_high),
                ];
                for (bar, ch) in bars.into_iter().zip(channels) {
                    scene.push(Command::Rect {
                        rect: bar,
                        radius: 1.0,
                        color: p.shell_inset,
                    });

                    // Peak segmented fill
                    let mut drawn = 0.0_f32;
                    for &(until_db, color) in &bands {
                        let reach = meter_fraction(ch.peak_db.min(until_db));
                        if reach > drawn {
                            let fill = segment_rect(bar, spec.orientation, drawn, reach);
                            let color = if ch.rms_db.is_some() {
                                color.with_alpha(0.65)
                            } else {
                                color
                            };
                            scene.push(Command::Rect {
                                rect: fill,
                                radius: 0.0,
                                color,
                            });
                            drawn = reach;
                        }
                    }

                    // RMS inner fill (full opacity) when provided by engine telemetry
                    if let Some(rms_db) = ch.rms_db.filter(|v| v.is_finite()) {
                        let mut rms_drawn = 0.0_f32;
                        for &(until_db, color) in &bands {
                            let reach = meter_fraction(rms_db.min(until_db));
                            if reach > rms_drawn {
                                let fill = segment_rect(bar, spec.orientation, rms_drawn, reach);
                                scene.push(Command::Rect {
                                    rect: fill,
                                    radius: 0.0,
                                    color,
                                });
                                rms_drawn = reach;
                            }
                        }
                    }

                    // Peak hold marker line
                    if let Some(hold_db) = ch.peak_hold_db.filter(|v| v.is_finite()) {
                        let frac = meter_fraction(hold_db);
                        if frac > 0.0 {
                            let hold_color = if hold_db >= 0.0 {
                                c.meter_clip
                            } else if hold_db >= -6.0 {
                                c.meter_mid
                            } else {
                                p.text_primary
                            };
                            let marker = match spec.orientation {
                                MeterOrientation::Vertical => {
                                    let y = (bar.bottom() - frac * bar.height)
                                        .clamp(bar.y, (bar.bottom() - 2.0).max(bar.y));
                                    Rect::new(bar.x, y, bar.width, 2.0_f32.min(bar.height))
                                }
                                MeterOrientation::Horizontal => {
                                    let x = (bar.x + frac * bar.width - 2.0)
                                        .clamp(bar.x, (bar.right() - 2.0).max(bar.x));
                                    Rect::new(x, bar.y, 2.0_f32.min(bar.width), bar.height)
                                }
                            };
                            scene.push(Command::Rect {
                                rect: marker,
                                radius: 0.0,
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

fn segment_rect(bar: Rect, orientation: MeterOrientation, from: f32, to: f32) -> Rect {
    match orientation {
        MeterOrientation::Vertical => {
            let y_top = bar.bottom() - to * bar.height;
            let y_bottom = bar.bottom() - from * bar.height;
            Rect::new(bar.x, y_top, bar.width, (y_bottom - y_top).max(0.0))
        }
        MeterOrientation::Horizontal => Rect::new(
            bar.x + from * bar.width,
            bar.y,
            ((to - from) * bar.width).max(0.0),
            bar.height,
        ),
    }
}
