use purloom_canvas::{
    Brush, CanvasError, Gesture, GesturePoint, Harmony, NoteEvent, Scale, Stroke, StrokeId,
};
use purloom_core::{Tick, PPQ};

const EIGHTH: Tick = Tick(PPQ / 2);

fn d_dorian() -> Harmony {
    Harmony::new(2, Scale::Dorian).unwrap()
}

fn gesture(points: &[(i64, f32, f32, u32)]) -> Gesture {
    Gesture::new(
        points
            .iter()
            .map(|&(tick, pitch, pressure, millis)| {
                GesturePoint::new(Tick(tick), pitch, pressure, millis)
            })
            .collect(),
    )
    .unwrap()
}

fn stroke(id: u64, brush: Brush, points: &[(i64, f32, f32, u32)]) -> Stroke {
    Stroke::new(StrokeId(id), brush, gesture(points)).unwrap()
}

fn melody(gate: f32) -> Brush {
    Brush::Melody { step: EIGHTH, gate }
}

fn shape(notes: &[NoteEvent]) -> Vec<(i64, i64, u8)> {
    notes
        .iter()
        .map(|note| (note.start.0, note.length.0, note.pitch))
        .collect()
}

#[test]
fn a_level_melody_stroke_becomes_one_tied_note() {
    let notes =
        stroke(1, melody(0.9), &[(0, 62.2, 0.5, 0), (1_920, 62.4, 0.5, 0)]).interpret(d_dorian());
    assert_eq!(shape(&notes), vec![(0, 1_920 + 432, 62)]);
    assert!((notes[0].velocity - (0.15 + 0.85 * 0.5)).abs() < 1e-6);
}

#[test]
fn a_rising_stroke_walks_up_the_scale_on_the_grid() {
    let harmony = d_dorian();
    let notes = stroke(
        2,
        melody(1.0),
        &[(100, 62.0, 0.8, 0), (3_460, 74.0, 0.8, 0)],
    )
    .interpret(harmony);
    assert!(notes.len() >= 5);
    assert_eq!(notes[0].start, Tick(0));
    assert_eq!(notes[notes.len() - 1].pitch, 74);
    assert!(notes
        .iter()
        .all(|note| harmony.contains(note.pitch) && note.start.0 % EIGHTH.0 == 0));
    assert!(notes
        .windows(2)
        .all(|pair| pair[0].pitch < pair[1].pitch && pair[0].end() <= pair[1].start));
}

#[test]
fn pressing_harder_reattacks_a_held_pitch() {
    let notes = stroke(
        3,
        melody(1.0),
        &[
            (0, 65.0, 0.3, 0),
            (479, 65.0, 0.3, 0),
            (480, 65.0, 0.9, 0),
            (960, 65.0, 0.9, 0),
        ],
    )
    .interpret(d_dorian());
    assert_eq!(shape(&notes), vec![(0, 480, 65), (480, 960, 65)]);
    assert!(notes[1].velocity > notes[0].velocity);
}

#[test]
fn a_fast_flick_articulates_shorter_than_a_slow_brushstroke() {
    let harmony = d_dorian();
    let slow = stroke(
        4,
        melody(1.0),
        &[(0, 60.0, 0.6, 0), (3_840, 72.0, 0.6, 4_000)],
    )
    .interpret(harmony);
    let fast = stroke(
        5,
        melody(1.0),
        &[(0, 60.0, 0.6, 0), (3_840, 72.0, 0.6, 200)],
    )
    .interpret(harmony);
    assert_eq!(slow.len(), fast.len());
    for (legato, staccato) in slow.iter().zip(&fast) {
        assert_eq!(legato.pitch, staccato.pitch);
        assert_eq!(legato.start, staccato.start);
        assert!(staccato.length < legato.length);
    }
    assert_eq!(fast[0].length, Tick(168));
}

#[test]
fn a_single_dab_places_one_note_on_the_nearest_grid_line() {
    let notes = stroke(6, melody(0.5), &[(1_000, 69.3, 1.0, 0)]).interpret(d_dorian());
    assert_eq!(shape(&notes), vec![(960, 240, 69)]);
    assert!((notes[0].velocity - 1.0).abs() < 1e-6);
}

#[test]
fn chord_washes_hold_until_the_root_moves() {
    let notes = stroke(
        7,
        Brush::Chord {
            step: Tick(1_920),
            voices: 3,
        },
        &[
            (0, 48.0, 0.5, 0),
            (3_839, 48.2, 0.5, 0),
            (3_840, 53.0, 0.5, 0),
            (5_760, 53.0, 0.5, 0),
        ],
    )
    .interpret(Harmony::new(0, Scale::Major).unwrap());
    assert_eq!(
        shape(&notes),
        vec![
            (0, 3_840, 48),
            (0, 3_840, 52),
            (0, 3_840, 55),
            (3_840, 3_840, 53),
            (3_840, 3_840, 57),
            (3_840, 3_840, 60),
        ]
    );
    assert!(notes.iter().all(|note| (note.velocity - 0.46).abs() < 1e-6));
}

#[test]
fn scatter_is_deterministic_per_stroke_and_heavier_paint_only_adds_drops() {
    let harmony = d_dorian();
    let points = [(0, 72.0, 0.7, 0), (7_680, 76.0, 0.9, 0)];
    let light = stroke(
        8,
        Brush::Scatter {
            density: 1.5,
            spread: 3.0,
        },
        &points,
    );
    let heavy = light
        .with_brush(Brush::Scatter {
            density: 4.0,
            spread: 3.0,
        })
        .unwrap();
    let other = stroke(9, light.brush(), &points);
    let sparse = light.interpret(harmony);
    assert!(!sparse.is_empty());
    assert_eq!(sparse, light.interpret(harmony));
    assert_ne!(sparse, other.interpret(harmony));
    let dense = heavy.interpret(harmony);
    assert!(dense.len() > sparse.len());
    assert!(sparse.iter().all(|drop| dense.contains(drop)));
    assert!(dense
        .iter()
        .all(|drop| harmony.contains(drop.pitch) && drop.length == Tick(240)));
}

#[test]
fn scatter_without_pressure_is_silent() {
    let notes = stroke(
        10,
        Brush::Scatter {
            density: 4.0,
            spread: 2.0,
        },
        &[(0, 70.0, 0.0, 0), (3_840, 70.0, 0.0, 0)],
    )
    .interpret(d_dorian());
    assert!(notes.is_empty());
}

#[test]
fn scatter_spread_widens_the_pitch_cloud_around_the_stroke() {
    let harmony = d_dorian();
    let level = [(0, 72.0, 1.0, 0), (15_360, 72.0, 1.0, 0)];
    let scatter = |spread| {
        stroke(
            12,
            Brush::Scatter {
                density: 4.0,
                spread,
            },
            &level,
        )
        .interpret(harmony)
    };
    let tight = scatter(0.0);
    assert_eq!(tight.len(), 65);
    assert!(tight.iter().all(|drop| drop.pitch == 72));
    let mut pitches: Vec<u8> = scatter(5.0).iter().map(|drop| drop.pitch).collect();
    pitches.sort_unstable();
    pitches.dedup();
    assert!(pitches.len() >= 4, "{pitches:?}");
    assert!(pitches.iter().all(|&pitch| (67..=77).contains(&pitch)));
}

#[test]
fn pulses_accent_the_grid_rather_than_the_stroke_start() {
    let notes = stroke(
        11,
        Brush::Pulse {
            step: Tick(960),
            accent_every: 4,
        },
        &[(1_920, 40.0, 1.0, 0), (7_680, 40.0, 1.0, 0)],
    )
    .interpret(Harmony::new(4, Scale::NaturalMinor).unwrap());
    assert_eq!(notes.len(), 7);
    let accented: Vec<i64> = notes
        .iter()
        .filter(|note| note.velocity > 0.9)
        .map(|note| note.start.0)
        .collect();
    assert_eq!(accented, vec![3_840, 7_680]);
    assert!(notes
        .iter()
        .all(|note| note.length == Tick(480) && note.pitch == 40));
}

#[test]
fn gestures_sort_by_time_and_clamp_their_ranges() {
    let gesture = Gesture::new(vec![
        GesturePoint::new(Tick(500), 200.0, 2.0, 10),
        GesturePoint::new(Tick(100), -3.0, -1.0, 0),
    ])
    .unwrap();
    assert_eq!(gesture.start(), Tick(100));
    assert_eq!(gesture.end(), Tick(500));
    assert_eq!(gesture.points()[0].pitch, 0.0);
    assert_eq!(gesture.points()[1].pressure, 1.0);
    let middle = gesture.sample(Tick(300));
    assert!((middle.pitch - 63.5).abs() < 1e-4);
    assert!((middle.pressure - 0.5).abs() < 1e-6);
    assert!((middle.beats_per_second.unwrap() - 41.666_67).abs() < 1e-3);
    assert_eq!(gesture.sample(Tick(0)).pitch, 0.0);
    assert_eq!(gesture.sample(Tick(9_999)).pitch, 127.0);
    let dab = Gesture::new(vec![GesturePoint::new(Tick(7), 60.0, 0.5, 3)]).unwrap();
    assert_eq!(dab.sample(Tick(100)).beats_per_second, None);
}

#[test]
fn invalid_gestures_and_brushes_are_rejected() {
    assert_eq!(Gesture::new(vec![]), Err(CanvasError::EmptyGesture));
    assert_eq!(
        Gesture::new(vec![GesturePoint::new(Tick(0), f32::NAN, 0.5, 0)]),
        Err(CanvasError::NonFiniteGesture)
    );
    assert_eq!(
        Gesture::new(vec![GesturePoint::new(Tick(-1), 60.0, 0.5, 0)]),
        Err(CanvasError::NegativeTick)
    );
    let dab = gesture(&[(0, 60.0, 0.5, 0)]);
    for brush in [
        Brush::Melody {
            step: Tick(0),
            gate: 0.5,
        },
        melody(0.0),
        melody(1.5),
        melody(f32::NAN),
        Brush::Chord {
            step: EIGHTH,
            voices: 0,
        },
        Brush::Chord {
            step: EIGHTH,
            voices: 7,
        },
        Brush::Scatter {
            density: -1.0,
            spread: 1.0,
        },
        Brush::Scatter {
            density: f32::NAN,
            spread: 1.0,
        },
        Brush::Pulse {
            step: EIGHTH,
            accent_every: 0,
        },
    ] {
        assert_eq!(
            Stroke::new(StrokeId(1), brush, dab.clone()),
            Err(CanvasError::InvalidBrush),
            "{brush:?}"
        );
    }
}
