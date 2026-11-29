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

    pub fn len(&self) -> usize {
        self.points.len()
    }

    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    pub fn start(&self) -> Tick {
        self.points[0].tick
    }

    pub fn end(&self) -> Tick {
        self.points[self.points.len() - 1].tick
    }

    pub fn tick_span(&self) -> (Tick, Tick) {
        (self.start(), self.end())
    }

    pub fn pitch_range(&self) -> (f32, f32) {
        let first = self.points[0].pitch;
        self.points
            .iter()
            .skip(1)
            .fold((first, first), |(lo, hi), point| {
                (lo.min(point.pitch), hi.max(point.pitch))
            })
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
        let span = after.tick.0.abs_diff(before.tick.0);
        let fraction = if span == 0 {
            0.0
        } else {
            (tick.0.abs_diff(before.tick.0) as f64 / span as f64).clamp(0.0, 1.0) as f32
        };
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
    let beats = to.tick.0.abs_diff(from.tick.0) as f64 / PPQ as f64;
    let speed = (beats * 1_000.0 / f64::from(millis)) as f32;
    speed.is_finite().then_some(speed)
}
