use purloom_canvas::NoteEvent;
use purloom_core::{Tick, PPQ};
use purloom_gfx::{Color, Command, Point, Rect, RibbonPoint, Scene};

use crate::Sketch;

const BACKGROUND: Color = Color::rgb(0x0E, 0x0E, 0x10);
const SCALE_LANE: Color = Color::rgb(0x14, 0x16, 0x19);
const ROOT_LANE: Color = Color::rgb(0x1A, 0x1D, 0x21);
const BEAT_LINE: Color = Color::rgb(0x18, 0x19, 0x1C);
const BAR_LINE: Color = Color::rgb(0x22, 0x23, 0x27);
const PLAYHEAD: Color = Color::rgb(0xE0, 0xA0, 0x63);
const WHITE: Color = Color::rgb(0xFF, 0xFF, 0xFF);
const MARGIN_X: f32 = 48.0;
const MARGIN_Y: f32 = 56.0;

struct Frame {
    left: f32,
    top: f32,
    width: f32,
    height: f32,
    length: f32,
    lowest: i32,
    highest: i32,
}

impl Frame {
    fn x(&self, tick: Tick) -> f32 {
        self.left + self.width * tick.0 as f32 / self.length
    }

    fn row(&self) -> f32 {
        self.height / (self.highest - self.lowest + 1) as f32
    }

    fn y(&self, pitch: f32) -> f32 {
        self.top + (self.highest as f32 - pitch + 0.5) * self.row()
    }
}

fn pitch_range(sketch: &Sketch, notes: &[(usize, NoteEvent)]) -> (i32, i32) {
    let gestures = sketch
        .layers
        .iter()
        .flat_map(|layer| &layer.strokes)
        .flat_map(|stroke| stroke.gesture().points())
        .map(|point| point.pitch.round() as i32);
    let pitches = notes
        .iter()
        .map(|(_, note)| i32::from(note.pitch))
        .chain(gestures);
    let (low, high) = pitches.fold((127, 0), |(low, high), pitch| {
        (low.min(pitch), high.max(pitch))
    });
    if low > high {
        (48, 72)
    } else {
        (low - 2, high + 2)
    }
}

pub fn paint(sketch: &Sketch, width: u32, height: u32) -> Scene {
    let notes: Vec<(usize, NoteEvent)> = sketch
        .layers
        .iter()
        .enumerate()
        .flat_map(|(index, layer)| {
            layer
                .strokes
                .iter()
                .flat_map(|stroke| stroke.interpret(sketch.harmony))
                .map(move |note| (index, note))
        })
        .collect();
    let (lowest, highest) = pitch_range(sketch, &notes);
    let frame = Frame {
        left: MARGIN_X,
        top: MARGIN_Y,
        width: width as f32 - 2.0 * MARGIN_X,
        height: height as f32 - 2.0 * MARGIN_Y,
        length: sketch.length().0.max(1) as f32,
        lowest,
        highest,
    };
    let mut scene = Scene::new(width, height, BACKGROUND);
    paint_lanes(&mut scene, sketch, &frame);
    paint_grid(&mut scene, sketch, &frame);
    for (index, note) in &notes {
        let pigment = sketch.layers[*index].pigment;
        let x = frame.x(note.start);
        scene.push(Command::Rect {
            rect: Rect::new(
                x,
                frame.y(f32::from(note.pitch)) - frame.row() * 0.35,
                (frame.x(note.end()) - x).max(2.0),
                frame.row() * 0.7,
            ),
            radius: 3.0,
            color: pigment
                .mix(WHITE, 0.2)
                .with_alpha(0.35 + 0.6 * note.velocity),
        });
    }
    for layer in &sketch.layers {
        for stroke in &layer.strokes {
            let points = stroke
                .gesture()
                .points()
                .iter()
                .map(|point| RibbonPoint {
                    at: Point::new(frame.x(point.tick), frame.y(point.pitch)),
                    width: 4.0 + 14.0 * point.pressure,
                })
                .collect();
            scene.push(Command::Ribbon {
                points,
                color: layer.pigment.with_alpha(0.42),
            });
        }
    }
    let playhead = frame.x(Tick(sketch.meter.bar().0 * 4 + PPQ * 2));
    scene.push(Command::Line {
        from: Point::new(playhead, frame.top - 12.0),
        to: Point::new(playhead, frame.top + frame.height + 12.0),
        width: 2.0,
        color: PLAYHEAD,
    });
    scene
}

fn paint_lanes(scene: &mut Scene, sketch: &Sketch, frame: &Frame) {
    for pitch in frame.lowest..=frame.highest {
        let Ok(midi) = u8::try_from(pitch) else {
            continue;
        };
        if !sketch.harmony.contains(midi) {
            continue;
        }
        let is_root = i32::from(midi % 12) == i32::from(sketch.harmony.root());
        scene.push(Command::Rect {
            rect: Rect::new(
                frame.left,
                frame.y(pitch as f32) - frame.row() * 0.5 + 0.5,
                frame.width,
                frame.row() - 1.0,
            ),
            radius: 0.0,
            color: if is_root { ROOT_LANE } else { SCALE_LANE },
        });
    }
}

fn paint_grid(scene: &mut Scene, sketch: &Sketch, frame: &Frame) {
    let beat = sketch.meter.beat();
    let bar = sketch.meter.bar();
    let mut tick = Tick::ZERO;
    while tick <= sketch.length() {
        let on_bar = tick.0 % bar.0 == 0;
        let x = frame.x(tick);
        scene.push(Command::Line {
            from: Point::new(x, frame.top),
            to: Point::new(x, frame.top + frame.height),
            width: if on_bar { 1.5 } else { 1.0 },
            color: if on_bar { BAR_LINE } else { BEAT_LINE },
        });
        tick = tick + beat;
    }
}
