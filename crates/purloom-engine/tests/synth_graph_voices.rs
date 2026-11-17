mod compile_common;
mod instrument_common;
mod synth_graph_common;

use compile_common::bits;
use instrument_common::compiled;
use purloom_core::{Command, DeviceId};
use purloom_engine::{Engine, EngineConfig, GraphStats};
use synth_graph_common::model::heard_envelope;
use synth_graph_common::*;

const RATE: u32 = 48_000;
const STEAL_FADE: i64 = 64;

fn gain_after(synth: &mut Synth) -> DeviceId {
    let track = synth.track;
    synth.studio.device(track, "purloom.gain", 1, false, &[])
}

fn enable(synth: &mut Synth, id: DeviceId) {
    synth
        .studio
        .run(Command::SetDeviceEnabled { id, enabled: true });
}

#[test]
fn a_unity_gain_after_two_synths_reports_nothing_and_changes_no_bit() {
    let mut synth = basic_synth_project();
    let alone = synth.render(RATE, 512);
    instantiate(&mut synth.studio, synth.track);
    let gain = gain_after(&mut synth);
    let both = synth.render(RATE, 512);
    assert_ne!(bits(&both), bits(&alone));
    enable(&mut synth, gain);
    let built = compiled(&synth.studio, RATE);
    assert!(built.diagnostics.is_empty(), "{:?}", built.diagnostics);
    assert_eq!(bits(&synth.render(RATE, 512)), bits(&both));
}

#[test]
fn a_unity_gain_after_the_synth_passes_the_clip_audio_once_however_many_voices_sound() {
    let mut synth = basic_synth_project();
    let frames = RATE as usize * SECONDS;
    let asset = synth
        .studio
        .float("clip.wav", &vec![0.25; frames * 2], 2, RATE);
    synth.studio.clip(synth.track, asset, 0, 0, frames as i64);
    let gain = gain_after(&mut synth);
    let before = synth.render(RATE, 512);
    enable(&mut synth, gain);
    assert_eq!(bits(&synth.render(RATE, 512)), bits(&before));
}

fn stats_after(synth: &Synth, rate: u32) -> GraphStats {
    let plan = compiled(&synth.studio, rate).plan;
    let (mut engine, mut processor) = Engine::new(EngineConfig::new(rate), plan).unwrap();
    engine.play().unwrap();
    processor.process(&mut vec![0.0; rate as usize * SECONDS * 2]);
    processor.graph_stats(synth.track.0).unwrap()
}

#[test]
fn the_stored_voices_reach_the_allocator_and_set_the_steals_and_the_busiest_voices() {
    let table = [
        (Some(1.0), 2, 1),
        (Some(2.0), 1, 2),
        (Some(3.0), 0, 3),
        (Some(4.0), 0, 3),
        (None, 0, 3),
    ];
    for rate in RATES {
        for (voices, steals, busiest) in table {
            let stats = stats_after(&synth_with_voices(voices), rate);
            let found = (stats.steals, stats.max_active_voices);
            assert_eq!(found, (steals, busiest), "{rate} {voices:?}");
            assert_eq!((stats.sanitized, stats.dropped_events), (0, 0));
        }
    }
}

#[test]
fn a_full_table_steals_the_released_voice_and_keeps_the_held_note_sounding() {
    let mut synth = synth_with_voices(Some(2.0));
    synth.envelope_only();
    let params = adsr_actual(&synth.studio.project, synth.suite);
    for rate in RATES {
        let (left, _) = left_right(&synth.render(rate, 512));
        let all = voices(rate);
        let begun = all[2].on + STEAL_FADE;
        let late = Voice {
            on: begun,
            ..all[2]
        };
        let window = begun as usize..left.len();
        let against = |sounding: &[Voice]| {
            let expected = heard_envelope(rate, params, sounding, left.len());
            peak_error(&left[window.clone()], &expected[window.clone()])
        };
        let (worst, peak) = against(&[all[1], late]);
        assert!(peak > 0.5, "rate {rate}: peak {peak}");
        assert!(worst <= 1e-6, "rate {rate}: worst {worst}");
        let (apart, _) = against(&[all[0], late]);
        assert!(
            apart > 0.3,
            "rate {rate}: stealing the held voice is {apart} away"
        );
    }
}

#[test]
fn a_stolen_voice_changes_the_sound_from_the_stealing_note_on_and_not_before() {
    let four = synth_with_voices(Some(4.0)).render(RATE, 512);
    let on = voices(RATE);
    for (stored, note) in [(2.0, 2), (1.0, 1)] {
        let fewer = synth_with_voices(Some(stored)).render(RATE, 512);
        let at = on[note].on as usize * 2;
        assert_eq!(bits(&fewer[..at]), bits(&four[..at]), "{stored}");
        assert_ne!(bits(&fewer[at..]), bits(&four[at..]), "{stored}");
    }
}

#[test]
fn a_seek_releases_the_held_voice_at_the_seek_frame_and_its_tail_follows_the_release() {
    let mut synth = basic_synth_project();
    synth.envelope_only();
    let params = adsr_actual(&synth.studio.project, synth.suite);
    for rate in RATES {
        let held = frame(START + 240, rate) as usize;
        let plan = compiled(&synth.studio, rate).plan;
        let (mut engine, mut processor) = Engine::new(EngineConfig::new(rate), plan).unwrap();
        engine.play().unwrap();
        let mut heard = vec![0.0; (held + rate as usize) * 2];
        processor.process(&mut heard[..held * 2]);
        engine.seek(frame(START + 4_800, rate)).unwrap();
        processor.process(&mut heard[held * 2..]);
        let (left, _) = left_right(&heard);
        let released = Voice {
            off: held as i64,
            ..voices(rate)[0]
        };
        let expected = heard_envelope(rate, params, &[released], left.len());
        let window = held + rate as usize / 10;
        let (worst, peak) = peak_error(&left[..window], &expected[..window]);
        assert!(peak > 0.7, "rate {rate}: peak {peak}");
        assert!(worst <= 1e-6, "rate {rate}: worst {worst}");
        let quiet = held + rate as usize * 2 / 5;
        assert!(left[quiet..].iter().all(|sample| sample.to_bits() == 0));
    }
}
