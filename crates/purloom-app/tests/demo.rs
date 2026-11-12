use std::path::PathBuf;

use purloom_app::{compile, demo_sketch, encode_wav, paint, write_demo, Layer, Sketch};
use purloom_canvas::{Brush, Gesture, GesturePoint, Harmony, Scale, Stroke, StrokeId};
use purloom_core::{Meter, Tempo, TempoMap, Tick};
use purloom_engine::Instrument;
use purloom_gfx::{rasterize, Color};

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn scratch_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("purloom-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[test]
fn wav_headers_describe_sixteen_bit_stereo() {
    let bytes = encode_wav(&[0.0, 0.5, -1.0, 2.0, f32::NAN, -0.25], 48_000);
    assert_eq!(&bytes[..4], b"RIFF");
    assert_eq!(u32_at(&bytes, 4), 36 + 12);
    assert_eq!(&bytes[8..16], b"WAVEfmt ");
    assert_eq!(u32_at(&bytes, 16), 16);
    assert_eq!(u16_at(&bytes, 20), 1);
    assert_eq!(u16_at(&bytes, 22), 2);
    assert_eq!(u32_at(&bytes, 24), 48_000);
    assert_eq!(u32_at(&bytes, 28), 192_000);
    assert_eq!(u16_at(&bytes, 32), 4);
    assert_eq!(u16_at(&bytes, 34), 16);
    assert_eq!(&bytes[36..40], b"data");
    assert_eq!(u32_at(&bytes, 40), 12);
    let samples: Vec<i16> = bytes[44..]
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    assert_eq!(samples, vec![0, 16_384, -32_768, 32_767, 0, -8_192]);
}

#[test]
fn the_wav_wrapper_rounds_plainly_without_dither() {
    let frames = 4_096;
    let bytes = encode_wav(&vec![0.25; frames * 2], 48_000);
    let samples: Vec<i16> = bytes[44..]
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    assert_eq!(samples.len(), frames * 2);
    assert!(samples.iter().all(|&sample| sample == 8_192));
}

#[test]
#[should_panic(expected = "cannot encode the WAV file")]
fn the_wav_wrapper_refuses_a_partial_frame() {
    encode_wav(&[0.0, 0.5, -0.5], 48_000);
}

#[test]
#[should_panic(expected = "cannot encode the WAV file")]
fn the_wav_wrapper_refuses_a_rate_the_reader_would_refuse() {
    encode_wav(&[0.0, 0.5], 7_999);
}

#[test]
fn compiling_places_notes_on_frames_through_the_tempo_map() {
    let gesture = Gesture::new(vec![GesturePoint::new(Tick(960), 62.0, 1.0, 0)]).unwrap();
    let dab = Stroke::new(
        StrokeId(1),
        Brush::Melody {
            step: Tick(480),
            gate: 1.0,
        },
        gesture,
    )
    .unwrap();
    let sketch = Sketch {
        harmony: Harmony::new(2, Scale::Dorian).unwrap(),
        tempo: TempoMap::new(
            Tempo::from_bpm(120).unwrap(),
            &[(Tick(480), Tempo::from_bpm(60).unwrap())],
        )
        .unwrap(),
        meter: Meter::COMMON,
        bars: 1,
        layers: vec![Layer {
            name: "Lead".into(),
            instrument: Instrument::Bell,
            pigment: Color::rgb(1, 2, 3),
            gain: 0.5,
            pan: 0.25,
            strokes: vec![dab],
        }],
    };
    let plan = compile(&sketch, &sketch.tempo.at_rate(48_000).unwrap()).unwrap();
    let track = &plan.tracks()[0];
    assert_eq!(
        (track.instrument, track.gain, track.pan),
        (Instrument::Bell, 0.5, 0.25)
    );
    let note = track.notes[0];
    assert_eq!(
        (note.start, note.length, note.pitch),
        (12_000 + 24_000, 24_000, 62)
    );
}

#[test]
fn the_demo_sketch_paints_every_layer_inside_its_harmony() {
    let sketch = demo_sketch().unwrap();
    let plan = compile(&sketch, &sketch.tempo.at_rate(48_000).unwrap()).unwrap();
    assert_eq!(plan.tracks().len(), 4);
    for (layer, track) in sketch.layers.iter().zip(plan.tracks()) {
        assert!(!track.notes.is_empty(), "{}", layer.name);
        assert!(track
            .notes
            .iter()
            .all(|note| sketch.harmony.contains(note.pitch)));
    }
    let image = rasterize(&paint(&sketch, 800, 450)).unwrap();
    let background = image.pixel(2, 2).unwrap();
    let painted = (0..800)
        .step_by(7)
        .flat_map(|x| (0..450).step_by(7).map(move |y| (x, y)))
        .filter(|&(x, y)| image.pixel(x, y) != Some(background))
        .count();
    assert!(painted > 1_000, "{painted}");
}

#[test]
fn the_demo_writes_a_playable_wav_and_a_picture_reproducibly() {
    let first_dir = scratch_dir("demo-a");
    let second_dir = scratch_dir("demo-b");
    let report = write_demo(&first_dir).unwrap();
    write_demo(&second_dir).unwrap();

    let wav = std::fs::read(&report.audio).unwrap();
    assert_eq!(&wav[..4], b"RIFF");
    let frames = u32_at(&wav, 40) / 4;
    assert_eq!(frames as usize, (wav.len() - 44) / 4);
    assert!((report.seconds - frames as f32 / 48_000.0).abs() < 1e-3);
    assert!(report.seconds > 20.0, "{}", report.seconds);
    let loudest = wav[44..]
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]).unsigned_abs())
        .max()
        .unwrap();
    assert!((29_000..=29_300).contains(&loudest), "{loudest}");

    let png = std::fs::read(&report.picture).unwrap();
    assert_eq!(&png[1..4], b"PNG");
    assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 1_600);
    assert_eq!(u32::from_be_bytes(png[20..24].try_into().unwrap()), 900);

    for name in ["living-canvas.wav", "living-canvas.png"] {
        assert_eq!(
            std::fs::read(first_dir.join(name)).unwrap(),
            std::fs::read(second_dir.join(name)).unwrap(),
            "{name}"
        );
    }
    assert_eq!(report.notes_per_layer.len(), 4);
    std::fs::remove_dir_all(first_dir).unwrap();
    std::fs::remove_dir_all(second_dir).unwrap();
}
