mod compile_common;
mod export_common;
mod instrument_common;

use compile_common::Studio;
use export_common::{export_faded_ok, float_settings};
use instrument_common::{
    add_lane, add_notes, decode_float, lane_point, note_clip, param, set_tempo,
};
use purloom_core::{Command, DeviceId, ModuleKind, ParamKey, Tick, TrackId, SUITE_KIND};
use purloom_engine::{factory_def, ExportRange, ExportSettings, Tail};

fn kit(key: u8, onset: i64) -> (Studio, TrackId, DeviceId) {
    let mut studio = Studio::new();
    set_tempo(&mut studio, 120_000, &[]);
    let track = studio.track();
    let rack = DeviceId(studio.project.next_id());
    let def = factory_def("purloom.drum-machine", 1).unwrap().unwrap();
    studio.run(Command::AddSuiteDevice {
        track,
        position: 0,
        kind: ModuleKind::new(SUITE_KIND).unwrap(),
        module_version: def.suite_version,
        params: Default::default(),
        inner: def.suite,
    });
    let bank = studio
        .project
        .device(rack)
        .unwrap()
        .inner
        .as_ref()
        .unwrap()
        .nodes[0]
        .id;
    let clip = note_clip(&mut studio, track, 0, 64);
    add_notes(&mut studio, clip, &[(onset, 1, key, 127)]);
    (studio, track, bank)
}

fn samples(studio: &Studio, rate: u32, tail: Tail) -> Vec<f32> {
    let settings = ExportSettings {
        tail,
        ..float_settings()
    };
    let (bytes, report) = export_faded_ok(studio, rate, &settings);
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    assert_eq!(report.sanitized, 0);
    decode_float(&bytes)
}

fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0.0_f32, |p, s| p.max(s.abs()))
}

fn crash_tail(rate: u32, automated: bool) {
    let (mut studio, _, bank) = kit(49, 12);
    if automated {
        studio.run(Command::SetDeviceParam {
            id: bank,
            key: ParamKey::new("decay").unwrap(),
            value: 0.0,
        });
        add_lane(
            &mut studio,
            param(bank, "decay"),
            vec![
                lane_point(0, 0.0, true),
                lane_point(6, 1.0, true),
                lane_point(18, 0.0, true),
            ],
        );
    }
    let rate_samples = 2 * rate as usize;
    let reference = samples(&studio, rate, Tail::Frames(6 * u64::from(rate)));
    let auto = samples(&studio, rate, Tail::Auto);
    let dry = samples(&studio, rate, Tail::Frames(0));
    let cutoff = dry.len()
        + if automated {
            3 * rate_samples
        } else {
            3 * rate_samples / 2
        };
    assert!(
        peak(&reference[cutoff..]) > 1.0e-6,
        "test needs a live cymbal past the cutoff"
    );
    assert!(peak(&reference) > 0.01);
    assert!(dry.len() < rate_samples / 10);
    assert!(auto.len() < dry.len() + if automated { 6 } else { 3 } * rate_samples);
    assert!(auto
        .iter()
        .map(|x| x.to_bits())
        .eq(reference[..auto.len()].iter().map(|x| x.to_bits())));
    assert!(dry
        .iter()
        .map(|x| x.to_bits())
        .eq(auto[..dry.len()].iter().map(|x| x.to_bits())));
    let lost = peak(&reference[auto.len()..]);
    assert!(
        lost <= peak(&reference) * 1.0e-6,
        "rate {rate} auto {} frames, dropped peak {lost}, reference peak {}",
        auto.len() / 2,
        peak(&reference)
    );
}

#[test]
fn final_one_shot_survives_note_off_until_silence() {
    for rate in [44_100, 48_000, 192_000] {
        crash_tail(rate, false);
    }
}

#[test]
fn an_automated_decay_does_not_truncate_a_cymbal_struck_at_the_high_value() {
    for rate in [44_100, 48_000, 192_000] {
        crash_tail(rate, true);
    }
}

#[test]
fn cymbal_tail_is_not_added_to_a_range_or_a_muted_track() {
    let (mut studio, track, _) = kit(49, 12);
    let range = ExportSettings {
        range: ExportRange::Ticks(Tick(0)..Tick(40)),
        ..float_settings()
    };
    assert_eq!(export_faded_ok(&studio, 48_000, &range).1.frames, 1_000);
    studio.mix(track, 1.0, 0.0, true, false);
    let base = studio.track();
    let wave = studio.float("guide.wav", &[0.5; 80], 2, 48_000);
    studio.clip(base, wave, 0, 0, 40);
    assert_eq!(samples(&studio, 48_000, Tail::Auto).len(), 80);
}

#[test]
fn the_first_clap_uses_the_tuning_at_its_attack() {
    let (mut studio, _, bank) = kit(39, 0);
    let neutral = samples(&studio, 48_000, Tail::Frames(2048));
    studio.run(Command::SetDeviceParam {
        id: bank,
        key: ParamKey::new("tune").unwrap(),
        value: 1.0,
    });
    let tuned = samples(&studio, 48_000, Tail::Frames(2048));
    assert_ne!(neutral, tuned);
    studio.run(Command::SetDeviceParam {
        id: bank,
        key: ParamKey::new("tune").unwrap(),
        value: 0.5,
    });
    let rack = studio.project.tracks()[0].devices[0].id;
    add_lane(
        &mut studio,
        param(rack, "tune"),
        vec![lane_point(0, 1.0, true)],
    );
    let by_lane = samples(&studio, 48_000, Tail::Frames(2048));
    assert!(
        by_lane
            .iter()
            .map(|x| x.to_bits())
            .eq(tuned.iter().map(|x| x.to_bits())),
        "the first sample used the pre-automation tuning"
    );
}

#[test]
fn short_constant_decay_lanes_do_not_append_the_maximum_possible_tail() {
    let (mut studio, _, bank) = kit(49, 12);
    let rack = studio.project.tracks()[0].devices[0].id;
    studio.run(Command::SetDeviceParam {
        id: bank,
        key: ParamKey::new("decay").unwrap(),
        value: 0.0,
    });
    let short = samples(&studio, 48_000, Tail::Auto);
    add_lane(
        &mut studio,
        param(rack, "decay"),
        vec![lane_point(0, 0.0, true), lane_point(200, 0.0, true)],
    );
    let with_lane = samples(&studio, 48_000, Tail::Auto);
    assert_eq!(
        with_lane.len(),
        short.len(),
        "constant decay must preserve the same export length"
    );
    assert!(with_lane
        .iter()
        .map(|s| s.to_bits())
        .eq(short.iter().map(|s| s.to_bits())));
}
