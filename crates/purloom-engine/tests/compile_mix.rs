mod compile_common;

use compile_common::{
    bits, build, channel, constant_stereo, cosine, render, samples, SplitMix, Studio, BUDGET,
};
use purloom_core::{ClipId, TrackId};
use purloom_engine::{audible, bus_target, DiagnosticKind, Severity, Subject, MAX_OVERLAP};

const RATE: u32 = 48_000;
const FAR_HALF: f32 = 0.541_196_100_146_197_f64 as f32;

fn one_track(left: f32, right: f32, frames: usize, gain: f32, pan: f32) -> Studio {
    let mut studio = Studio::new();
    let asset = studio.float("c.wav", &constant_stereo(left, right, frames), 2, RATE);
    let track = studio.track();
    studio.mix(track, gain, pan, false, false);
    studio.clip(track, asset, 0, 0, frames as i64);
    studio
}

fn ulps(a: f32, b: f32) -> u32 {
    a.to_bits().abs_diff(b.to_bits())
}

#[test]
fn gain_and_pan_on_a_constant_source_are_exact() {
    for gain in [0.0_f32, 0.5, 2.0, 4.0] {
        for pan in [-1.0_f32, 0.0, 1.0] {
            let studio = one_track(0.5, 0.25, 300, gain, pan);
            let out = render(&studio, RATE, 300);
            let (near_l, near_r) = (0.5 * gain, 0.25 * gain);
            let (left, right) = match pan {
                p if p < 0.0 => (near_l, 0.0),
                p if p > 0.0 => (0.0, near_r),
                _ => (near_l, near_r),
            };
            assert_eq!(
                bits(&channel(&out, 0)),
                vec![left.to_bits(); 300],
                "gain {gain} pan {pan} left"
            );
            assert_eq!(
                bits(&channel(&out, 1)),
                vec![right.to_bits(); 300],
                "gain {gain} pan {pan} right"
            );
        }
    }
}

#[test]
fn half_pans_attenuate_the_far_side_to_minus_5_33_db_and_the_sweep_is_monotone() {
    for (pan, far_channel, near_channel) in [(0.5_f32, 0, 1), (-0.5, 1, 0)] {
        let out = render(&one_track(1.0, 1.0, 50, 1.0, pan), RATE, 50);
        for sample in channel(&out, far_channel) {
            assert!(ulps(sample, FAR_HALF) <= 1, "pan {pan}: {sample}");
        }
        assert_eq!(
            bits(&channel(&out, near_channel)),
            vec![1.0_f32.to_bits(); 50]
        );
    }
    let mut previous: Option<(f32, f32)> = None;
    for step in 0..=40 {
        let pan = -1.0 + step as f32 / 20.0;
        let out = render(&one_track(1.0, 1.0, 20, 1.0, pan), RATE, 20);
        let (left, right) = (out[0], out[1]);
        if let Some((before_left, before_right)) = previous {
            assert!(left <= before_left, "pan {pan}: left must not rise");
            assert!(right >= before_right, "pan {pan}: right must not fall");
        }
        let mirror = render(&one_track(1.0, 1.0, 20, 1.0, -pan), RATE, 20);
        assert_eq!(
            (mirror[0].to_bits(), mirror[1].to_bits()),
            (right.to_bits(), left.to_bits())
        );
        assert_eq!(left.max(right), 1.0);
        previous = Some((left, right));
    }
}

#[test]
fn mono_is_copied_the_default_mix_is_transparent_and_gain_is_linear() {
    let mut studio = Studio::new();
    let wave = cosine(2_000, 440.0, 48_000.0, 0.7);
    let mono = studio.float("mono.wav", &wave, 1, RATE);
    let track = studio.track();
    studio.clip(track, mono, 0, 0, 2_000);
    let out = render(&studio, RATE, 2_000);
    assert_eq!(bits(&channel(&out, 0)), bits(&wave));
    assert_eq!(bits(&channel(&out, 1)), bits(&wave));

    let stereo: Vec<f32> = wave
        .iter()
        .zip(&wave)
        .flat_map(|(a, b)| [*a, -*b])
        .collect();
    let mut studio = Studio::new();
    let asset = studio.float("s.wav", &stereo, 2, RATE);
    let track = studio.track();
    studio.clip(track, asset, 0, 0, 2_000);
    assert_eq!(bits(&render(&studio, RATE, 2_000)), bits(&stereo));

    for gain in [0.3_f32, 1.7, 3.9] {
        studio.mix(track, gain, 0.0, false, false);
        let out = render(&studio, RATE, 2_000);
        for (got, source) in out.iter().zip(&stereo) {
            let expected = (f64::from(*source) * f64::from(gain)) as f32;
            assert_eq!(got.to_bits(), (0.0 + expected).to_bits(), "gain {gain}");
        }
    }
}

#[test]
fn a_muted_track_writes_positive_zero_everywhere() {
    let mut studio = one_track(0.5, -0.25, 400, 1.0, 0.3);
    let track = studio.project.tracks()[0].id;
    studio.mix(track, 1.0, 0.3, true, false);
    let out = render(&studio, RATE, 600);
    assert_eq!(bits(&out), vec![0; 1_200]);
}

#[test]
fn the_solo_matrix_follows_the_rule_for_every_combination() {
    const VALUES: [f32; 3] = [0.125, 0.25, 0.5];
    let mut studio = Studio::new();
    let tracks: Vec<TrackId> = VALUES
        .iter()
        .enumerate()
        .map(|(index, &value)| {
            let asset = studio.float(&format!("v{index}.wav"), &vec![value; 100], 1, RATE);
            let track = studio.track();
            studio.clip(track, asset, 0, 0, 100);
            track
        })
        .collect();
    let mut store = studio.store(BUDGET);
    for code in 0..64_u32 {
        let states: Vec<(bool, bool)> = (0..3)
            .map(|index| {
                let state = (code >> (2 * index)) & 3;
                (state & 1 == 1, state & 2 == 2)
            })
            .collect();
        for (track, &(solo, mute)) in tracks.iter().zip(&states) {
            studio.mix(*track, 1.0, 0.0, mute, solo);
        }
        let soloed: Vec<usize> = (0..3).filter(|&index| states[index].0).collect();
        let heard: Vec<usize> = if soloed.is_empty() {
            (0..3).filter(|&index| !states[index].1).collect()
        } else {
            soloed
        };
        let expected = heard
            .iter()
            .fold(0.0_f32, |sum, &index| sum + VALUES[index]);
        let compiled = build(&studio.project, &mut store, RATE);
        assert_eq!(compiled.content_end, if heard.is_empty() { 0 } else { 100 });
        let out = samples(compiled, RATE, 0, 100, 100);
        assert_eq!(
            bits(&out),
            vec![expected.to_bits(); 200],
            "states {states:?}"
        );
    }
}

#[test]
fn bus_ids_and_targets_come_from_the_tracks_and_the_mix_functions() {
    let mut studio = Studio::new();
    let tracks: Vec<TrackId> = (0..4).map(|_| studio.track()).collect();
    let mut random = SplitMix(0x5EED_0003);
    let mut store = studio.store(BUDGET);
    for round in 0..60 {
        let mixes: Vec<(f32, f32, bool, bool)> = tracks
            .iter()
            .map(|_| {
                (
                    random.pick(&[0.0, 0.25, 1.0, 3.5, 4.0]),
                    random.pick(&[-1.0, -0.75, -0.5, 0.0, 0.1, 0.5, 1.0]),
                    random.chance(1, 3),
                    random.chance(1, 4),
                )
            })
            .collect();
        for (track, &(gain, pan, mute, solo)) in tracks.iter().zip(&mixes) {
            studio.mix(*track, gain, pan, mute, solo);
        }
        let any_solo = mixes.iter().any(|mix| mix.3);
        let compiled = build(&studio.project, &mut store, RATE);
        let buses = compiled.plan.buses();
        assert_eq!(buses.len(), 4);
        for (index, &(gain, pan, mute, solo)) in mixes.iter().enumerate() {
            assert_eq!(buses[index].id, tracks[index].0);
            let expected = bus_target(
                f64::from(gain),
                f64::from(pan),
                audible(any_solo, solo, mute),
            );
            assert_eq!(buses[index].target, expected, "round {round} track {index}");
        }
    }
    studio.mix(tracks[0], 0.5, 0.5, false, false);
    studio.mix(tracks[1], 1.0, 0.0, false, false);
    studio.mix(tracks[2], 1.0, 0.0, false, false);
    studio.mix(tracks[3], 1.0, 0.0, false, false);
    let compiled = build(&studio.project, &mut store, RATE);
    assert_eq!(compiled.plan.buses()[0].target, [0.5 * FAR_HALF, 0.5]);
}

struct Stack {
    studio: Studio,
    track: TrackId,
    asset: purloom_core::AssetId,
}

fn stack(value: f32, frames: usize) -> Stack {
    let mut studio = Studio::new();
    let asset = studio.float("layer.wav", &vec![value; frames], 1, RATE);
    let track = studio.track();
    Stack {
        studio,
        track,
        asset,
    }
}

fn dropped(compiled: &purloom_engine::Compiled) -> Vec<ClipId> {
    compiled
        .diagnostics
        .iter()
        .map(|diagnostic| {
            assert_eq!(diagnostic.severity, Severity::Error);
            assert_eq!(diagnostic.kind, DiagnosticKind::OverlapDepthExceeded);
            let Subject::Clip(id) = diagnostic.subject else {
                panic!("{diagnostic:?}");
            };
            id
        })
        .collect()
}

#[test]
fn sixteen_layers_sum_and_a_seventeenth_is_dropped_whole() {
    assert_eq!(MAX_OVERLAP, 16);
    let mut stack = stack(0.0625, 1_000);
    let ids: Vec<ClipId> = (0..17)
        .map(|_| stack.studio.clip(stack.track, stack.asset, 0, 0, 1_000))
        .collect();
    let mut store = stack.studio.store(BUDGET);
    let compiled = build(&stack.studio.project, &mut store, RATE);
    assert_eq!(dropped(&compiled), [ids[16]]);
    assert_eq!(compiled.plan.buses()[0].clips.len(), 16);
    assert_eq!(compiled.content_end, 1_000);
    let out = samples(compiled, RATE, 0, 1_000, 1_000);
    assert_eq!(bits(&out), vec![1.0_f32.to_bits(); 2_000]);
}

#[test]
fn layers_are_admitted_in_start_tick_then_id_order() {
    let mut stack = stack(0.0625, 40_000);
    let same_start: Vec<ClipId> = (0..16)
        .map(|_| stack.studio.clip(stack.track, stack.asset, 960, 0, 10_000))
        .collect();
    stack.studio.clip(stack.track, stack.asset, 0, 0, 30_000);
    let mut store = stack.studio.store(BUDGET);
    let compiled = build(&stack.studio.project, &mut store, RATE);
    assert_eq!(dropped(&compiled), [same_start[15]]);
    let kept: Vec<usize> = compiled.plan.buses()[0]
        .clips
        .iter()
        .map(|clip| clip.frames as usize)
        .collect();
    assert_eq!(kept.len(), 16);
    assert!(kept.contains(&30_000));
}

#[test]
fn dropped_layers_do_not_count_and_touching_layers_do_not_overlap() {
    let mut stack = stack(0.0625, 10_000);
    let (track, asset) = (stack.track, stack.asset);
    for _ in 0..15 {
        stack.studio.clip(track, asset, 0, 0, 5_000);
    }
    stack.studio.clip(track, asset, 0, 0, 1_000);
    let blocked = stack.studio.clip(track, asset, 4, 0, 6_000);
    stack.studio.clip(track, asset, 80, 0, 100);
    let one_too_many = stack.studio.clip(track, asset, 81, 0, 100);
    stack.studio.clip(track, asset, 200, 0, 100);
    let mut store = stack.studio.store(BUDGET);
    let compiled = build(&stack.studio.project, &mut store, RATE);
    assert_eq!(dropped(&compiled), [blocked, one_too_many]);
    assert_eq!(compiled.plan.buses()[0].clips.len(), 15 + 1 + 2);
}

#[test]
fn clips_that_end_where_another_starts_do_not_stack() {
    let mut stack = stack(0.0625, 100);
    let (track, asset) = (stack.track, stack.asset);
    for _ in 0..16 {
        stack.studio.clip(track, asset, 0, 0, 100);
    }
    stack.studio.clip(track, asset, 4, 0, 100);
    let mut store = stack.studio.store(BUDGET);
    let compiled = build(&stack.studio.project, &mut store, RATE);
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );
    assert_eq!(compiled.plan.buses()[0].clips.len(), 17);
    assert_eq!(compiled.content_end, 200);
    let out = samples(compiled, RATE, 0, 200, 200);
    assert_eq!(out[0], 1.0);
    assert_eq!(out[199 * 2 - 1], 0.0625);
}
