use purloom_core::{Tick, PPQ};

use crate::CanvasError;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GesturePoint {
    pub tick: Tick,
    pub pitch: f32,
    pub pressure: f32,
    pub millis: u32,
}

impl GesturePoint {
    pub fn new(tick: Tick, pitch: f32, pressure: f32, millis: u32) -> Self {
        Self {
            tick,
            pitch,
            pressure,
            millis,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GestureSample {
    pub pitch: f32,
    pub pressure: f32,
    pub beats_per_second: Option<f32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Gesture {
    points: Vec<GesturePoint>,
}

impl Gesture {
    /// Orders points by tick, keeping drawing order for equal ticks, and clamps pitch and pressure.
    pub fn new(mut points: Vec<GesturePoint>) -> Result<Self, CanvasError> {
        if points.is_empty() {
            return Err(CanvasError::EmptyGesture);
        }
        for point in &mut points {
            if !point.pitch.is_finite() || !point.pressure.is_finite() {
                return Err(CanvasError::NonFiniteGesture);
            }
            if point.tick.0 < 0 {
                return Err(CanvasError::NegativeTick);
            }
            point.pitch = point.pitch.clamp(0.0, 127.0);
            point.pressure = point.pressure.clamp(0.0, 1.0);
        }
        points.sort_by_key(|point| point.tick);
        Ok(Self { points })
    }

    pub fn points(&self) -> &[GesturePoint] {
        &self.points
    }

    pub fn start(&self) -> Tick {
        self.points[0].tick
    }

    pub fn end(&self) -> Tick {
        self.points[self.points.len() - 1].tick
    }

    /// Interpolates between neighbouring points and holds the end values outside the stroke.
    pub fn sample(&self, tick: Tick) -> GestureSample {
        let points = &self.points;
        let last = points.len() - 1;
        let next = points.partition_point(|point| point.tick <= tick);
        if next == 0 || next > last {
            let (held, neighbour) = if next == 0 {
                (0, 1.min(last))
            } else {
                (last, last.saturating_sub(1))
            };
            return GestureSample {
                pitch: points[held].pitch,
                pressure: points[held].pressure,
                beats_per_second: hand_speed(&points[neighbour], &points[held]),
            };
        }
        let before = &points[next - 1];
        let after = &points[next];
        let fraction = (tick.0 - before.tick.0) as f32 / (after.tick.0 - before.tick.0) as f32;
        GestureSample {
            pitch: before.pitch + (after.pitch - before.pitch) * fraction,
            pressure: before.pressure + (after.pressure - before.pressure) * fraction,
            beats_per_second: hand_speed(before, after),
        }
    }
}

fn hand_speed(from: &GesturePoint, to: &GesturePoint) -> Option<f32> {
    let millis = from.millis.abs_diff(to.millis);
    if millis == 0 {
        return None;
    }
    let beats = (to.tick.0 - from.tick.0).abs() as f32 / PPQ as f32;
    Some(beats * 1_000.0 / millis as f32)
}
