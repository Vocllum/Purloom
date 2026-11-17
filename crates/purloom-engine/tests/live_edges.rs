mod compile_common;
mod instrument_common;

use compile_common::{channel, Studio};
use instrument_common::{
    add_notes, bits, compiled, filtered_synth, frame_of, note_clip, off, on, on_with, pedal, run,
    silent, start, studio_with, tone, velocity_synth, Gate, Script, RATE,
};
use purloom_core::TrackId;
use purloom_engine::{Engine, EngineConfig, Instrument, LiveConfig, LiveEvent, Processor};

#[derive(Clone, Copy, Debug)]
enum Change {
    Play,
    Stop,
    Seek,
    Wrap,
}

fn armed(studio: &Studio, track: TrackId) -> (Engine, Processor) {
    let (mut engine, processor) = start(studio);
    engine.arm(Some(track.0)).unwrap();
    engine.play().unwrap();
    (engine, processor)
}

#[test]
fn a_note_off_in_the_span_of_its_note_on_acts_one_frame_later() {
    let played = |script: Script| {
        let (studio, tracks) = studio_with(&[0.0]);
        let (_engine, mut processor) = armed(&studio, tracks[0]);
        run(&mut processor, 96_000, &script)
    };
    let together = played(vec![on(100, 60), off(100, 60)]);
    assert!(!silent(&together[..2_000]));
    assert!(silent(&together[2 * 60_000..]));
    let apart = played(vec![on(100, 60), off(101, 60)]);
    assert_eq!(bits(&together), bits(&apart));
    let twice = played(vec![on(0, 60), on(0, 60), off(10_000, 60)]);
    assert!(silent(&twice[2 * 60_000..]));
}

#[test]
fn leaving_a_bus_puts_its_pedal_up_before_its_clip_notes_end() {
    let (mut studio, tracks) = studio_with(&[0.0, 1.0]);
    let clip = note_clip(&mut studio, tracks[0], 0, 3_840);
    add_notes(&mut studio, clip, &[(960, 480, 60, 100)]);
    for next in [None, Some(tracks[1].0)] {
        let (mut engine, mut processor) = armed(&studio, tracks[0]);
        run(&mut processor, 20_000, &vec![pedal(100, true)]);
        engine.arm(next).unwrap();
        let rest = run(&mut processor, 120_000, &Vec::new());
        assert!(!silent(&rest[2 * 8_000..2 * 12_000]));
        assert!(silent(&rest[2 * 100_000..]));
    }
}

#[test]
fn leaving_a_bus_does_not_cut_the_clip_notes_it_is_playing() {
    let (mut studio, tracks) = studio_with(&[0.0, 1.0]);
    let clip = note_clip(&mut studio, tracks[0], 0, 3_840);
    add_notes(&mut studio, clip, &[(0, 1_920, 60, 100)]);
    let rendered = |next: Option<Option<u64>>| {
        let (mut engine, mut processor) = armed(&studio, tracks[0]);
        let mut out = run(&mut processor, 20_000, &Vec::new());
        if let Some(bus) = next {
            engine.arm(bus).unwrap();
        }
        out.extend(run(&mut processor, 60_000, &Vec::new()));
        out
    };
    let steady = rendered(None);
    assert!(!silent(&steady[2 * 30_000..2 * 45_000]));
    assert_eq!(bits(&rendered(Some(None))), bits(&steady));
    assert_eq!(bits(&rendered(Some(Some(tracks[1].0)))), bits(&steady));
}

#[test]
fn arming_a_bus_with_a_graph_ends_the_demo_voices_that_are_held() {
    let live = LiveConfig {
        instrument: Instrument::Pad,
        ..LiveConfig::default()
    };
    let config = EngineConfig {
        live,
        ..EngineConfig::new(RATE)
    };
    let (studio, tracks) = studio_with(&[0.0]);
    let (mut engine, mut processor) = Engine::new(config, compiled(&studio, RATE).plan).unwrap();
    engine.play().unwrap();
    let held = run(&mut processor, 30_000, &vec![on(0, 60)]);
    assert!(!silent(&held[2 * 25_000..]));
    assert_eq!(processor.active_voices(), 1);
    engine.arm(Some(tracks[0].0)).unwrap();
    let after = run(&mut processor, 240_000, &Vec::new());
    assert!(silent(&after[2 * 200_000..]));
    assert_eq!(processor.active_voices(), 0);
}

#[test]
fn arming_an_id_without_a_graph_bus_leaves_the_held_demo_voices_to_their_note_off() {
    let live = LiveConfig {
        instrument: Instrument::Pad,
        ..LiveConfig::default()
    };
    let config = EngineConfig {
        live,
        ..EngineConfig::new(RATE)
    };
    let (mut studio, _) = studio_with(&[0.0]);
    let plain = studio.track();
    for target in [plain.0, 999_999] {
        let (mut engine, mut processor) =
            Engine::new(config, compiled(&studio, RATE).plan).unwrap();
        engine.play().unwrap();
        run(&mut processor, 30_000, &vec![on(0, 60)]);
        engine.arm(Some(target)).unwrap();
        let held = run(&mut processor, 240_000, &Vec::new());
        assert!(!silent(&held[2 * 200_000..]), "{target}");
        assert_eq!(processor.active_voices(), 1);
        let ended = run(&mut processor, 240_000, &vec![off(0, 60)]);
        assert!(silent(&ended[2 * 200_000..]), "{target}");
        assert_eq!(processor.active_voices(), 0);
    }
}

#[test]
fn clip_and_live_events_in_one_span_reach_the_graph_in_frame_order() {
    let rendered = |clip_notes: &[Gate], script: Script| {
        let (mut studio, tracks) = studio_with(&[0.0]);
        let clip = note_clip(&mut studio, tracks[0], 0, 3_840);
        add_notes(&mut studio, clip, clip_notes);
        let (_engine, mut processor) = armed(&studio, tracks[0]);
        run(&mut processor, 60_000, &script)
    };
    let all_in_a_clip = [
        (960, 481, 60, 100),
        (1_440, 3, 64, 90),
        (1_442, 960, 67, 80),
    ];
    let expected = rendered(&all_in_a_clip, Vec::new());
    let beside_the_clip = [all_in_a_clip[0], all_in_a_clip[2]];
    let live: Script = vec![on_with(36_000, 64, 90), off(36_075, 64)];
    let mixed = rendered(&beside_the_clip, live);
    assert!(!silent(&expected[2 * 36_100..]));
    assert_eq!(bits(&mixed), bits(&expected));
}

#[test]
fn live_velocity_is_the_midi_value_over_127() {
    let mut studio = Studio::new();
    let track = studio.track();
    velocity_synth(&mut studio, track);
    let notes = [
        (1_000, 7_000, 69, 100),
        (13_000, 19_000, 57, 127),
        (25_000, 31_000, 81, 1),
    ];
    let script: Script = notes
        .iter()
        .flat_map(|&(from, to, key, velocity)| [on_with(from, key, velocity), off(to, key)])
        .collect();
    let (_engine, mut processor) = armed(&studio, track);
    let left = channel(&run(&mut processor, 36_000, &script), 0);
    for (from, to, key, velocity) in notes {
        let gain = f64::from(velocity) / 127.0;
        for (n, &heard) in left.iter().enumerate().take(to - 100).skip(from + 100) {
            let wanted = tone(key, gain, n as i64 - from as i64, RATE);
            assert!((f64::from(heard) - wanted).abs() <= 1e-3, "{key} {n}");
        }
    }
}

#[test]
fn transport_changes_empty_the_key_filter_of_the_notes_they_cut() {
    let mut studio = Studio::new();
    let track = studio.track();
    filtered_synth(&mut studio, track, 0.0, 127.0);
    let clip = note_clip(&mut studio, track, 0, 14_000);
    let gates: Vec<Gate> = (0..132)
        .map(|n| (100 * (n + 1), 80, 60 + (n % 12) as u8, 100))
        .collect();
    add_notes(&mut studio, clip, &gates);
    let (mut engine, mut processor) = start(&studio);
    let before = |note: i64| frame_of(100 * (note + 1), RATE, &[(0, 120_000)]) - 100;
    let mut block = vec![0.0; 2 * 1_200];
    for note in 0..130 {
        engine.seek(before(note)).unwrap();
        engine.play().unwrap();
        processor.process(&mut block);
        engine.stop().unwrap();
        processor.process(&mut block[..2 * 64]);
    }
    let stopped = run(&mut processor, 48_000, &Vec::new());
    assert!(silent(&stopped[2 * 20_000..]));
    engine.seek(before(131)).unwrap();
    engine.play().unwrap();
    let heard = run(&mut processor, 3_000, &Vec::new());
    assert!(silent(&heard[..2 * 90]));
    assert!(!silent(&heard[2 * 300..]));
}

#[test]
fn each_transport_change_empties_a_full_key_filter() {
    for change in [Change::Play, Change::Stop, Change::Seek, Change::Wrap] {
        let mut studio = Studio::new();
        let track = studio.track();
        filtered_synth(&mut studio, track, 0.0, 127.0);
        let (mut engine, mut processor) = start(&studio);
        engine.arm(Some(track.0)).unwrap();
        if !matches!(change, Change::Play) {
            engine.play().unwrap();
        }
        if matches!(change, Change::Wrap) {
            engine.set_loop(Some(0..6_000)).unwrap();
        }
        let held: Script = (0..128).map(|pitch| on(0, pitch)).collect();
        run(&mut processor, 3_000, &held);
        match change {
            Change::Play => engine.play().unwrap(),
            Change::Stop => engine.stop().unwrap(),
            Change::Seek => engine.seek(1_000).unwrap(),
            Change::Wrap => {}
        }
        let settled = run(&mut processor, 40_000, &Vec::new());
        assert!(silent(&settled[2 * 32_000..]), "{change:?}");
        let key = LiveEvent::NoteOn {
            channel: 1,
            pitch: 60,
            velocity: 100,
        };
        let heard = run(&mut processor, 6_000, &vec![(0, key)]);
        assert!(!silent(&heard[2 * 1_000..2 * 2_500]), "{change:?}");
    }
}

#[test]
fn a_stop_lets_the_held_notes_ring_out_instead_of_cutting_them() {
    let (studio, tracks) = studio_with(&[0.0]);
    let (mut engine, mut processor) = armed(&studio, tracks[0]);
    let held = run(&mut processor, 12_000, &vec![on(0, 60)]);
    assert!(!silent(&held[2 * 8_000..]));
    engine.stop().unwrap();
    let after = run(&mut processor, 40_000, &Vec::new());
    assert!(!silent(&after[2 * 1_000..2 * 3_000]));
    assert!(silent(&after[2 * 30_000..]));
}

#[test]
fn leaving_a_bus_ends_a_key_that_started_in_the_same_call_one_frame_later() {
    let (studio, tracks) = studio_with(&[0.0, 1.0]);
    let (mut engine, mut processor) = armed(&studio, tracks[0]);
    let mut left = run(&mut processor, 1_000, &vec![on(1_000, 60)]);
    engine.arm(Some(tracks[1].0)).unwrap();
    left.extend(run(&mut processor, 60_000, &Vec::new()));
    let (_reference_engine, mut reference) = armed(&studio, tracks[0]);
    let script: Script = vec![on(1_000, 60), off(1_001, 60)];
    let expected = run(&mut reference, 61_000, &script);
    assert!(!silent(&expected[2 * 1_100..2 * 2_000]));
    assert!(silent(&expected[2 * 40_000..]));
    assert_eq!(bits(&left), bits(&expected));
}
