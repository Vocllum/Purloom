use std::f32::consts::TAU;

use purloom_canvas::{Brush, Gesture, GesturePoint, Harmony, Scale, Stroke, StrokeId};
use purloom_core::{Meter, Tempo, TempoMap, Tick, SAMPLE_RATE};
use purloom_engine::Instrument;
use purloom_gfx::Color;

use crate::DemoError;

pub struct Layer {
    pub name: String,
    pub instrument: Instrument,
    pub pigment: Color,
    pub gain: f32,
    pub pan: f32,
    pub strokes: Vec<Stroke>,
}

pub struct Sketch {
    pub harmony: Harmony,
    pub tempo: TempoMap,
    pub meter: Meter,
    pub bars: u32,
    pub layers: Vec<Layer>,
}

impl Sketch {
    pub fn length(&self) -> Tick {
        Tick(self.meter.bar().0 * i64::from(self.bars))
    }
}

const BAR: i64 = 3_840;
const CHORD_ROOTS: [f32; 8] = [50.0, 53.0, 48.0, 55.0, 50.0, 53.0, 57.0, 48.0];

fn stroke(id: u64, brush: Brush, points: Vec<GesturePoint>) -> Result<Stroke, DemoError> {
    Ok(Stroke::new(StrokeId(id), brush, Gesture::new(points)?)?)
}

fn held_per_bar(
    roots: impl Fn(usize) -> f32,
    pressure: impl Fn(usize) -> f32,
) -> Vec<GesturePoint> {
    (0..CHORD_ROOTS.len())
        .flat_map(|bar| {
            let start = bar as i64 * BAR;
            let millis = bar as u32 * 2_600;
            [
                GesturePoint::new(Tick(start), roots(bar), pressure(bar), millis),
                GesturePoint::new(
                    Tick(start + BAR - 1),
                    roots(bar),
                    pressure(bar),
                    millis + 2_599,
                ),
            ]
        })
        .collect()
}

fn melody_points() -> Vec<GesturePoint> {
    let mut millis = 0.0_f32;
    (0..=224)
        .map(|index| {
            let tick = BAR + index * 120;
            let phase = TAU * (tick - BAR) as f32 / (2 * BAR) as f32;
            let pitch = 69.0 + 6.0 * phase.sin() + 2.5 * (2.7 * phase).sin();
            let swell = 0.5 - 0.5 * (TAU * (tick - BAR) as f32 / (4 * BAR) as f32).cos();
            let beats_per_second = if (5 * BAR..7 * BAR).contains(&tick) {
                10.0
            } else {
                1.6
            };
            millis += 0.125 / beats_per_second * 1_000.0;
            GesturePoint::new(Tick(tick), pitch, 0.45 + 0.4 * swell, millis as u32)
        })
        .collect()
}

fn rain_points() -> Vec<GesturePoint> {
    (0..=64)
        .map(|index| {
            let tick = 4 * BAR + index * 240;
            let progress = index as f32 / 64.0;
            let pitch = 81.0 + 3.0 * (TAU * progress * 1.5).sin();
            GesturePoint::new(Tick(tick), pitch, 0.35 + 0.55 * progress, index as u32 * 90)
        })
        .collect()
}

pub fn demo_sketch() -> Result<Sketch, DemoError> {
    let wash = stroke(
        1,
        Brush::Chord {
            step: Tick(BAR),
            voices: 4,
        },
        held_per_bar(|bar| CHORD_ROOTS[bar], |bar| 0.45 + 0.04 * bar as f32),
    )?;
    let pulse = stroke(
        2,
        Brush::Pulse {
            step: Tick(960),
            accent_every: 4,
        },
        held_per_bar(|bar| CHORD_ROOTS[bar] - 12.0, |_| 0.75),
    )?;
    let melody = stroke(
        3,
        Brush::Melody {
            step: Tick(480),
            gate: 0.85,
        },
        melody_points(),
    )?;
    let rain = stroke(
        4,
        Brush::Scatter {
            density: 1.6,
            spread: 4.0,
        },
        rain_points(),
    )?;
    let layer = |name: &str, instrument, pigment, gain, pan, stroke| Layer {
        name: name.to_owned(),
        instrument,
        pigment,
        gain,
        pan,
        strokes: vec![stroke],
    };
    Ok(Sketch {
        harmony: Harmony::new(2, Scale::Dorian)?,
        tempo: TempoMap::constant(SAMPLE_RATE, Tempo::from_bpm(92)?)?,
        meter: Meter::COMMON,
        bars: 8,
        layers: vec![
            layer(
                "Wash",
                Instrument::Pad,
                Color::rgb(0x6F, 0x8C, 0x8F),
                0.22,
                0.0,
                wash,
            ),
            layer(
                "Pulse",
                Instrument::Pluck,
                Color::rgb(0x8E, 0x9B, 0x88),
                0.5,
                -0.25,
                pulse,
            ),
            layer(
                "Melody",
                Instrument::Bell,
                Color::rgb(0x9C, 0x8A, 0x64),
                0.32,
                0.15,
                melody,
            ),
            layer(
                "Rain",
                Instrument::Pluck,
                Color::rgb(0x7E, 0x9C, 0xB8),
                0.2,
                0.35,
                rain,
            ),
        ],
    })
}
