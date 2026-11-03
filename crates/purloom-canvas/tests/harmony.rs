use purloom_canvas::{CanvasError, Harmony, Scale};

fn c_major() -> Harmony {
    Harmony::new(0, Scale::Major).unwrap()
}

#[test]
fn snapping_picks_the_nearest_scale_tone_and_ties_round_up() {
    let harmony = c_major();
    for (pitch, expected) in [
        (60.0, 60),
        (60.4, 60),
        (61.0, 62),
        (61.4, 62),
        (63.6, 64),
        (64.5, 65),
        (65.4, 65),
    ] {
        assert_eq!(harmony.snap(pitch), expected, "{pitch}");
    }
}

#[test]
fn snapping_stays_inside_the_midi_range() {
    let harmony = c_major();
    assert_eq!(harmony.snap(-5.0), 0);
    assert_eq!(harmony.snap(130.0), 127);
    assert_eq!(harmony.snap(f32::NAN), 60);
    let f_sharp = Harmony::new(6, Scale::Major).unwrap();
    for pitch in [0.0, 127.0, -40.0, 400.0] {
        let snapped = f_sharp.snap(pitch);
        assert!(f_sharp.contains(snapped) && snapped <= 127, "{pitch}");
    }
}

#[test]
fn every_snapped_pitch_belongs_to_its_scale() {
    for root in 0..12 {
        for scale in Scale::ALL {
            let harmony = Harmony::new(root, scale).unwrap();
            for tenth in 0..1_280 {
                let pitch = tenth as f32 / 10.0;
                let snapped = harmony.snap(pitch);
                assert!(harmony.contains(snapped), "{root} {scale:?} {pitch}");
                assert!((f32::from(snapped) - pitch).abs() <= 3.0);
            }
        }
    }
}

#[test]
fn chords_stack_scale_thirds() {
    let harmony = c_major();
    assert_eq!(harmony.chord(60, 3), vec![60, 64, 67]);
    assert_eq!(harmony.chord(62, 4), vec![62, 65, 69, 72]);
    assert_eq!(harmony.chord(61, 3), vec![60, 64, 67]);
    assert_eq!(harmony.chord(124, 3), vec![124, 127]);
    let a_minor_pentatonic = Harmony::new(9, Scale::MinorPentatonic).unwrap();
    assert_eq!(a_minor_pentatonic.chord(57, 3), vec![57, 62, 67]);
}

#[test]
fn degrees_round_trip_through_pitches() {
    let d_dorian = Harmony::new(2, Scale::Dorian).unwrap();
    for pitch in 0..128_u8 {
        if d_dorian.contains(pitch) {
            let degree = d_dorian.degree_at_or_below(i32::from(pitch));
            assert_eq!(d_dorian.pitch_of_degree(degree), i32::from(pitch));
        }
    }
}

#[test]
fn pitch_classes_above_eleven_are_rejected() {
    assert_eq!(Harmony::new(12, Scale::Major), Err(CanvasError::PitchClass));
    assert_eq!(Harmony::new(11, Scale::Lydian).unwrap().root(), 11);
}
