use purloom_engine::{
    render_offline, Engine, EngineConfig, Instrument, PlanError, PlanNote, PlanTrack, RenderPlan,
};

const RATE: u32 = 48_000;

fn note(start: i64, length: i64, pitch: u8, velocity: f32) -> PlanNote {
    PlanNote {
        start,
        length,
        pitch,
        velocity,
    }
}

fn track(instrument: Instrument, pan: f32, notes: Vec<PlanNote>) -> PlanTrack {
    PlanTrack {
        instrument,
        gain: 1.0,
        pan,
        notes,
    }
}

fn plan(tracks: Vec<PlanTrack>) -> RenderPlan {
    RenderPlan::new(tracks).unwrap()
}

fn render(plan: RenderPlan, frames: usize) -> Vec<f32> {
    render_offline(EngineConfig::new(RATE), plan, frames).unwrap()
}

fn render_in_blocks(plan: RenderPlan, frames: usize, block: usize) -> Vec<f32> {
    let (mut engine, mut processor) = Engine::new(EngineConfig::new(RATE), plan).unwrap();
    engine.play().unwrap();
    let mut out = vec![0.0; frames * 2];
    for chunk in out.chunks_mut(block * 2) {
        processor.process(chunk);
    }
    out
}

fn left(out: &[f32]) -> Vec<f32> {
    out.iter().step_by(2).copied().collect()
}

fn right(out: &[f32]) -> Vec<f32> {
    out.iter().skip(1).step_by(2).copied().collect()
}

fn peak(samples: &[f32]) -> f32 {
    samples
        .iter()
        .fold(0.0, |peak, sample| peak.max(sample.abs()))
}

fn energy(samples: &[f32]) -> f64 {
    samples
        .iter()
        .map(|&sample| f64::from(sample).powi(2))
        .sum()
}

fn frequency(pitch: u8) -> f32 {
    440.0 * ((f32::from(pitch) - 69.0) / 12.0).exp2()
}

fn tone_power(samples: &[f32], frequency: f32) -> f64 {
    let omega = std::f64::consts::TAU * f64::from(frequency) / f64::from(RATE);
    let (re, im) = samples
        .iter()
        .enumerate()
        .fold((0.0, 0.0), |(re, im), (index, &sample)| {
            let phase = omega * index as f64;
            let sample = f64::from(sample);
            (re + sample * phase.cos(), im - sample * phase.sin())
        });
    (re * re + im * im) / (samples.len() as f64).powi(2)
}

#[test]
fn an_empty_plan_renders_silence() {
    assert!(render(RenderPlan::empty(), 4_800)
        .iter()
        .all(|&sample| sample == 0.0));
}

#[test]
fn notes_begin_on_their_exact_frame_for_any_block_size() {
    let make = || {
        plan(vec![
            track(Instrument::Bell, 0.0, vec![note(1_000, 2_400, 72, 0.9)]),
            track(Instrument::Pluck, -0.4, vec![note(1_537, 4_800, 57, 0.7)]),
            track(Instrument::Pad, 0.5, vec![note(3_001, 9_600, 64, 0.6)]),
        ])
    };
    let reference = render_in_blocks(make(), 24_000, 4_096);
    for block in [1, 63, 480, 1_024] {
        assert!(
            render_in_blocks(make(), 24_000, block) == reference,
            "block {block}"
        );
    }
    let mono = left(&reference);
    assert!(mono[..1_000].iter().all(|&sample| sample == 0.0));
    assert!(mono[1_000..1_004].iter().any(|&sample| sample != 0.0));
}

#[test]
fn velocity_scales_amplitude_linearly() {
    let pad = |velocity| {
        render(
            plan(vec![track(
                Instrument::Pad,
                0.0,
                vec![note(0, 24_000, 60, velocity)],
            )]),
            24_000,
        )
    };
    let loud = pad(1.0);
    let soft = pad(0.5);
    assert!(peak(&loud) > 0.1);
    assert!(loud
        .iter()
        .zip(&soft)
        .all(|(loud, soft)| (loud * 0.5 - soft).abs() <= 1e-6));
}

#[test]
fn pan_follows_an_equal_power_law() {
    let bell = |pan| {
        render(
            plan(vec![track(
                Instrument::Bell,
                pan,
                vec![note(0, 4_800, 69, 1.0)],
            )]),
            9_600,
        )
    };
    let hard_left = bell(-1.0);
    assert!(right(&hard_left).iter().all(|&sample| sample == 0.0));
    assert!(peak(&left(&hard_left)) > 0.1);
    let hard_right = bell(1.0);
    assert!(left(&hard_right).iter().all(|&sample| sample == 0.0));
    let centre = bell(0.0);
    assert_eq!(left(&centre), right(&centre));
    let tilted = bell(0.3);
    let ratio = (energy(&left(&tilted)) + energy(&right(&tilted))) / energy(&left(&hard_left));
    assert!((ratio - 1.0).abs() < 1e-4, "{ratio}");
}

fn estimate_frequency(samples: &[f32], expected: f32) -> f32 {
    let period = RATE as f32 / expected;
    let correlation = |lag: usize| {
        let pairs = samples.len() - lag;
        let sum: f64 = samples
            .iter()
            .zip(&samples[lag..])
            .map(|(&a, &b)| f64::from(a) * f64::from(b))
            .sum();
        sum / pairs as f64
    };
    let lowest = (period * 0.8) as usize;
    let highest = (period * 1.25) as usize;
    let best = (lowest..=highest)
        .max_by(|&a, &b| correlation(a).total_cmp(&correlation(b)))
        .unwrap();
    let (before, at, after) = (
        correlation(best - 1),
        correlation(best),
        correlation(best + 1),
    );
    let offset = 0.5 * (before - after) / (before - 2.0 * at + after);
    RATE as f32 / (best as f64 + offset) as f32
}

#[test]
fn plucked_strings_are_in_tune() {
    for pitch in [45_u8, 57, 69, 81] {
        let out = render(
            plan(vec![track(
                Instrument::Pluck,
                0.0,
                vec![note(0, 24_000, pitch, 1.0)],
            )]),
            24_000,
        );
        let expected = 440.0 * ((f32::from(pitch) - 69.0) / 12.0).exp2();
        let measured = estimate_frequency(&left(&out)[2_400..14_400], expected);
        let cents = 1_200.0 * (measured / expected).log2();
        assert!(
            cents.abs() < 3.0,
            "pitch {pitch}: {measured} Hz, {cents} cents"
        );
    }
}

#[test]
fn released_notes_fade_to_silence_and_free_their_voices() {
    let (mut engine, mut processor) = Engine::new(
        EngineConfig::new(RATE),
        plan(vec![
            track(Instrument::Pluck, 0.0, vec![note(0, 480, 60, 1.0)]),
            track(Instrument::Pad, 0.0, vec![note(0, 4_800, 64, 1.0)]),
            track(Instrument::Bell, 0.0, vec![note(0, 4_800, 67, 1.0)]),
        ]),
    )
    .unwrap();
    engine.play().unwrap();
    let mut block = vec![0.0; 2 * 480];
    processor.process(&mut block);
    assert_eq!(processor.active_voices(), 3);
    for _ in 0..500 {
        processor.process(&mut block);
    }
    assert_eq!(processor.active_voices(), 0);
    processor.process(&mut block);
    assert!(block.iter().all(|&sample| sample == 0.0));
}

#[test]
fn a_full_voice_pool_steals_instead_of_growing() {
    let config = EngineConfig {
        voices: 4,
        ..EngineConfig::new(RATE)
    };
    let notes = (0..10)
        .map(|index| note(index * 10, 48_000, 60 + index as u8, 1.0))
        .collect();
    let (mut engine, mut processor) =
        Engine::new(config, plan(vec![track(Instrument::Pad, 0.0, notes)])).unwrap();
    engine.play().unwrap();
    let mut block = vec![0.0; 2 * 480];
    processor.process(&mut block);
    assert_eq!(processor.notes_started(), 10);
    assert_eq!(processor.active_voices(), 4);
}

#[test]
fn a_full_pool_steals_a_released_voice_before_an_older_held_one() {
    let config = EngineConfig {
        voices: 2,
        ..EngineConfig::new(RATE)
    };
    let notes = vec![
        note(0, 48_000, 48, 1.0),
        note(100, 2_400, 84, 1.0),
        note(4_800, 48_000, 60, 1.0),
    ];
    let (mut engine, mut processor) =
        Engine::new(config, plan(vec![track(Instrument::Pad, 0.0, notes)])).unwrap();
    engine.play().unwrap();
    let mut out = vec![0.0; 2 * 14_400];
    processor.process(&mut out);
    assert_eq!(processor.notes_started(), 3);
    let after = &left(&out)[6_000..];
    let held = tone_power(after, frequency(48));
    let released = tone_power(after, frequency(84));
    assert!(held > 100.0 * released, "held {held}, released {released}");
}

#[test]
fn a_note_releases_exactly_after_its_length() {
    let pluck = |length| {
        left(&render(
            plan(vec![track(
                Instrument::Pluck,
                0.0,
                vec![note(100, length, 60, 1.0)],
            )]),
            4_000,
        ))
    };
    let short = pluck(1_000);
    let long = pluck(3_000);
    let first_difference = short.iter().zip(&long).position(|(a, b)| a != b);
    assert_eq!(first_difference, Some(1_100));
}

#[test]
fn plans_sort_notes_and_report_their_end() {
    let plan = plan(vec![
        track(
            Instrument::Bell,
            0.0,
            vec![note(900, 100, 60, 0.5), note(0, 2_000, 62, 0.5)],
        ),
        track(Instrument::Pad, 0.0, vec![note(1_500, 1_000, 64, 0.5)]),
    ]);
    let starts: Vec<i64> = plan.tracks()[0]
        .notes
        .iter()
        .map(|note| note.start)
        .collect();
    assert_eq!(starts, vec![0, 900]);
    assert_eq!(plan.end(), 2_500);
    assert_eq!(RenderPlan::empty().end(), 0);
}

#[test]
fn plans_reject_out_of_range_tracks_and_notes() {
    let with_track = |gain: f32, pan: f32, notes| {
        RenderPlan::new(vec![PlanTrack {
            instrument: Instrument::Pluck,
            gain,
            pan,
            notes,
        }])
        .err()
    };
    assert_eq!(with_track(f32::NAN, 0.0, vec![]), Some(PlanError::Gain));
    assert_eq!(with_track(-0.5, 0.0, vec![]), Some(PlanError::Gain));
    assert_eq!(with_track(1.0, 1.5, vec![]), Some(PlanError::Pan));
    assert_eq!(with_track(1.0, f32::NAN, vec![]), Some(PlanError::Pan));
    for (bad, error) in [
        (note(-1, 10, 60, 0.5), PlanError::NoteStart),
        (note(0, 0, 60, 0.5), PlanError::NoteLength),
        (note(0, 10, 60, 1.5), PlanError::Velocity),
        (note(0, 10, 60, f32::NAN), PlanError::Velocity),
        (note(0, 10, 128, 0.5), PlanError::Pitch),
    ] {
        assert_eq!(with_track(1.0, 0.0, vec![bad]), Some(error), "{bad:?}");
    }
}
