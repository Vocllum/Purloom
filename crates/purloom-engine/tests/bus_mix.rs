mod common;

use common::*;
use purloom_engine::{audible, bus_target, Engine, Instrument, PlanNote, PlanTrack, RenderPlan};

fn constant(value: f32, frames: usize) -> Vec<f32> {
    vec![value; frames]
}

fn only(out: &[f32], frame: usize) -> (f32, f32) {
    (out[frame * 2], out[frame * 2 + 1])
}

fn positive_zero(sample: f32) -> bool {
    sample.to_bits() == 0
}

#[test]
fn the_default_mix_is_bit_transparent_for_stereo_sources() {
    let mut rng = Rng::new(11);
    let mut scaled = |frames: usize| -> Vec<f32> {
        (0..frames)
            .map(|_| rng.sample() * 2f32.powi(rng.below(80) as i32 - 40))
            .collect()
    };
    let mut left_source = scaled(300);
    let mut right_source = scaled(300);
    let specials = [
        f32::MAX,
        -f32::MAX,
        f32::MIN_POSITIVE,
        f32::MIN_POSITIVE / 2.0,
        1.0e-45,
        -1.0e-45,
        -0.0,
        0.0,
        1.0,
        -1.0,
    ];
    for (index, special) in specials.into_iter().enumerate() {
        left_source[index] = special;
        right_source[specials.len() - 1 - index] = special;
    }
    let pcm = stereo(&left_source, &right_source);
    let plan = plan(vec![bus(
        1,
        vec![whole(&pcm, 0)],
        bus_target(1.0, 0.0, true),
    )]);
    let out = render(plan, 300, 64);
    let expected = |source: &[f32]| -> Vec<f32> {
        source
            .iter()
            .map(|&sample| {
                if sample == 0.0 || sample.is_subnormal() {
                    0.0
                } else {
                    sample
                }
            })
            .collect()
    };
    assert_same_bits("left", &expected(&left_source), &left(&out));
    assert_same_bits("right", &expected(&right_source), &right(&out));
}

#[test]
fn mono_sources_play_on_both_sides_at_the_bus_gain() {
    let source = noise(100, 5);
    let pcm = mono(&source);
    let out = render(
        plan(vec![bus(1, vec![whole(&pcm, 0)], [0.5, 0.25])]),
        100,
        100,
    );
    let expected_left: Vec<f32> = source.iter().map(|sample| sample * 0.5).collect();
    let expected_right: Vec<f32> = source.iter().map(|sample| sample * 0.25).collect();
    assert_same_bits("left", &expected_left, &left(&out));
    assert_same_bits("right", &expected_right, &right(&out));
}

#[test]
fn gain_and_pan_match_the_closed_form_on_a_constant_source() {
    let pcm = stereo(&constant(0.5, 16), &constant(0.25, 16));
    for gain in [0.0_f64, 0.5, 2.0, 4.0] {
        for pan in [-1.0_f64, 0.0, 1.0] {
            let near = gain as f32;
            let far = 0.0_f32;
            let (multiplier_left, multiplier_right) = match pan {
                p if p < 0.0 => (near, far),
                p if p > 0.0 => (far, near),
                _ => (near, near),
            };
            let target = bus_target(gain, pan, true);
            assert_eq!(
                target,
                [multiplier_left, multiplier_right],
                "gain {gain}, pan {pan}"
            );
            let out = render(plan(vec![bus(1, vec![whole(&pcm, 0)], target)]), 16, 16);
            for frame in 0..16 {
                let (l, r) = only(&out, frame);
                assert_eq!(
                    l.to_bits(),
                    (0.5 * multiplier_left).to_bits(),
                    "gain {gain}, pan {pan}"
                );
                assert_eq!(
                    r.to_bits(),
                    (0.25 * multiplier_right).to_bits(),
                    "gain {gain}, pan {pan}"
                );
            }
        }
    }
}

#[test]
fn half_pan_attenuates_the_far_side_by_the_equal_power_curve() {
    let pcm = mono(&constant(1.0, 8));
    for (pan, far_side_is_left) in [(0.5, true), (-0.5, false)] {
        let out = render(
            plan(vec![bus(
                1,
                vec![whole(&pcm, 0)],
                bus_target(1.0, pan, true),
            )]),
            8,
            8,
        );
        let (l, r) = only(&out, 3);
        let (near, far) = if far_side_is_left { (r, l) } else { (l, r) };
        assert_eq!(near, 1.0);
        let literal = 0.541_196_100_146_197_f64 as f32;
        assert!(far.to_bits().abs_diff(literal.to_bits()) <= 1, "{far}");
    }
}

#[test]
fn gain_is_linear_on_a_sine_source() {
    let sine: Vec<f32> = (0..480)
        .map(|n| (0.5 * (std::f64::consts::TAU * 441.0 * n as f64 / 48_000.0).sin()) as f32)
        .collect();
    let pcm = mono(&sine);
    let at = |gain: f64| {
        left(&render(
            plan(vec![bus(
                1,
                vec![whole(&pcm, 0)],
                bus_target(gain, 0.0, true),
            )]),
            480,
            480,
        ))
    };
    let unit = at(1.0);
    assert_same_bits("unit gain", &sine, &unit);
    for gain in [0.25_f64, 0.3, 0.8, 1.7, 4.0] {
        let target = gain as f32;
        let expected: Vec<f32> = sine.iter().map(|sample| sample * target).collect();
        assert_same_bits(&format!("gain {gain}"), &expected, &at(gain));
    }
    let doubled = at(2.0);
    let halved = at(0.5);
    for ((&one, &two), &half) in unit.iter().zip(&doubled).zip(&halved) {
        assert_eq!(two, one * 2.0);
        assert_eq!(half, one * 0.5);
    }
}

#[test]
fn a_silenced_bus_writes_exactly_positive_zero_over_negative_samples() {
    let pcm = stereo(&constant(-0.75, 32), &constant(-1.0, 32));
    let out = render(
        plan(vec![bus(
            1,
            vec![whole(&pcm, 0)],
            bus_target(1.0, 0.0, false),
        )]),
        32,
        32,
    );
    assert!(out.iter().all(|&sample| positive_zero(sample)));
}

#[test]
fn the_solo_matrix_is_heard_through_the_engine() {
    struct Track {
        gain: f64,
        pan: f64,
        mute: bool,
        solo: bool,
    }
    let tracks = [
        Track {
            gain: 1.0,
            pan: 0.0,
            mute: false,
            solo: false,
        },
        Track {
            gain: 0.5,
            pan: 0.0,
            mute: true,
            solo: true,
        },
        Track {
            gain: 2.0,
            pan: 0.0,
            mute: false,
            solo: true,
        },
        Track {
            gain: 4.0,
            pan: 0.0,
            mute: true,
            solo: false,
        },
    ];
    let sources = [1.0_f32, 2.0, 4.0, 8.0];
    let heard = |tracks: &[Track]| -> Vec<f32> {
        let any_solo = tracks.iter().any(|track| track.solo);
        let pcms: Vec<_> = sources
            .iter()
            .map(|&value| mono(&constant(value, 4)))
            .collect();
        let buses = tracks
            .iter()
            .zip(&pcms)
            .enumerate()
            .map(|(index, (track, pcm))| {
                let target = bus_target(
                    track.gain,
                    track.pan,
                    audible(any_solo, track.solo, track.mute),
                );
                bus(index as u64, vec![whole(pcm, 0)], target)
            })
            .collect();
        left(&render(plan(buses), 4, 4))
    };
    assert_eq!(heard(&tracks)[0], 0.5 * 2.0 + 2.0 * 4.0);
    assert_eq!(heard(&tracks[..1])[0], 1.0);
    assert_eq!(heard(&tracks[3..])[0], 0.0);
    assert!(positive_zero(heard(&tracks[3..])[0]));
    assert_eq!(heard(&tracks[..2])[0], 1.0);
}

#[test]
fn buses_are_summed_in_track_order() {
    let values = [1.0_f32, 1.0e8, -1.0e8];
    let order = |ids: [usize; 3]| -> f32 {
        let buses = ids
            .iter()
            .map(|&index| {
                bus(
                    index as u64,
                    vec![whole(&mono(&[values[index]]), 0)],
                    [1.0, 1.0],
                )
            })
            .collect();
        render(plan(buses), 1, 1)[0]
    };
    assert_eq!(order([0, 1, 2]).to_bits(), 0);
    assert_eq!(order([2, 1, 0]), 1.0);
    assert_eq!(order([1, 2, 0]), 1.0);
}

#[test]
fn overlapping_clips_are_summed_in_clip_order() {
    let pcms = [mono(&[1.0]), mono(&[1.0e8]), mono(&[-1.0e8])];
    let order = |ids: [usize; 3]| -> f32 {
        let clips = ids.iter().map(|&index| whole(&pcms[index], 0)).collect();
        render(plan(vec![bus(1, clips, [1.0, 1.0])]), 1, 1)[0]
    };
    assert_eq!(order([0, 1, 2]).to_bits(), 0);
    assert_eq!(order([2, 1, 0]), 1.0);
}

#[test]
fn a_clip_plays_its_slice_from_its_start_frame() {
    let pcm = mono(&counting(64));
    let out = render(
        plan(vec![bus(1, vec![clip(&pcm, 10, 7, 20)], [1.0, 1.0])]),
        64,
        7,
    );
    let expected: Vec<f32> = (0..64)
        .map(|frame| {
            if (10..30).contains(&frame) {
                (frame - 10 + 8) as f32
            } else {
                0.0
            }
        })
        .collect();
    assert_same_bits("left", &expected, &left(&out));
    assert_same_bits("right", &expected, &right(&out));

    let both = stereo(
        &counting(64),
        &counting(64).iter().map(|v| -v).collect::<Vec<f32>>(),
    );
    let out = render(
        plan(vec![bus(1, vec![clip(&both, 10, 7, 20)], [1.0, 1.0])]),
        64,
        64,
    );
    let negated: Vec<f32> = expected
        .iter()
        .map(|v| if *v == 0.0 { 0.0 } else { -v })
        .collect();
    assert_same_bits("stereo left", &expected, &left(&out));
    assert_same_bits("stereo right", &negated, &right(&out));
}

#[test]
fn a_clip_starting_on_frame_zero_plays_from_its_first_sample() {
    let pcm = mono(&counting(8));
    let out = render(
        plan(vec![bus(1, vec![clip(&pcm, 0, 3, 4)], [1.0, 1.0])]),
        8,
        8,
    );
    assert_same_bits(
        "left",
        &[4.0, 5.0, 6.0, 7.0, 0.0, 0.0, 0.0, 0.0],
        &left(&out),
    );
}

#[test]
fn neighbouring_slices_of_one_source_join_without_a_gap_or_an_overlap() {
    let pcm = mono(&counting(64));
    let clips = vec![clip(&pcm, 10, 0, 20), clip(&pcm, 30, 20, 10)];
    let out = render(plan(vec![bus(1, clips, [1.0, 1.0])]), 64, 5);
    let expected: Vec<f32> = (0..64)
        .map(|frame| {
            if (10..40).contains(&frame) {
                (frame - 9) as f32
            } else {
                0.0
            }
        })
        .collect();
    assert_same_bits("left", &expected, &left(&out));
}

#[test]
fn nothing_sounds_outside_the_clips_and_silence_is_positive_zero() {
    let pcm = stereo(&constant(-1.0, 4), &constant(-2.0, 4));
    let out = render(
        plan(vec![bus(1, vec![whole(&pcm, 100)], [1.0, 1.0])]),
        120,
        33,
    );
    for frame in (0..100).chain(104..120) {
        let (l, r) = only(&out, frame);
        assert!(positive_zero(l) && positive_zero(r), "frame {frame}");
    }
    assert_eq!(only(&out, 100), (-1.0, -2.0));
    assert_eq!(only(&out, 103), (-1.0, -2.0));
}

#[test]
fn seeking_into_the_middle_of_a_clip_needs_no_resynchronisation() {
    let pcm = mono(&counting(64));
    let build = || plan(vec![bus(1, vec![clip(&pcm, 10, 7, 30)], [1.0, 1.0])]);
    let out = render_with(build(), 30, 30, |engine| engine.seek(13).unwrap());
    let expected: Vec<f32> = (13..43)
        .map(|position| {
            if (13..40).contains(&position) {
                (position - 10 + 8) as f32
            } else {
                0.0
            }
        })
        .collect();
    assert_same_bits("left", &expected, &left(&out));
    let late = render_with(build(), 4, 4, |engine| engine.seek(39).unwrap());
    assert_same_bits(
        "last frame of the clip",
        &[(39 - 10 + 8) as f32, 0.0, 0.0, 0.0],
        &left(&late),
    );
    let past = render_with(build(), 4, 4, |engine| engine.seek(40).unwrap());
    assert!(past.iter().all(|&sample| positive_zero(sample)));
}

fn clip_value(position: i64) -> f32 {
    if (10..40).contains(&position) {
        (position - 10 + 8) as f32
    } else {
        0.0
    }
}

#[test]
fn a_loop_restarts_the_clips_from_the_timeline_position() {
    let pcm = mono(&counting(64));
    let build = || plan(vec![bus(1, vec![clip(&pcm, 10, 7, 30)], [1.0, 1.0])]);
    let expected: Vec<f32> = (0..100_i64)
        .map(|frame| {
            let position = if frame < 30 {
                frame
            } else {
                12 + (frame - 30) % 18
            };
            clip_value(position)
        })
        .collect();
    for block in [1, 7, 18, 64, 100] {
        let out = render_with(build(), 100, block, |engine| {
            engine.set_loop(Some(12..30)).unwrap()
        });
        assert_same_bits(&format!("block {block}"), &expected, &left(&out));
        assert_same_bits(&format!("block {block}, right"), &expected, &right(&out));
    }
}

#[test]
fn the_playhead_wraps_only_when_it_walks_into_the_loop_end() {
    let pcm = mono(&counting(300));
    let build = || plan(vec![bus(1, vec![whole(&pcm, 0)], [1.0, 1.0])]);
    let value = |position: i64| (position + 1) as f32;
    let run = |seek: Option<i64>| -> Vec<f32> {
        left(&render_with(build(), 130, 13, |engine| {
            engine.set_loop(Some(20..50)).unwrap();
            if let Some(frame) = seek {
                engine.seek(frame).unwrap();
            }
        }))
    };
    let wrapped: Vec<f32> = (0..130_i64)
        .map(|frame| {
            value(if frame < 50 {
                frame
            } else {
                20 + (frame - 50) % 30
            })
        })
        .collect();
    assert_same_bits("from the start", &wrapped, &run(None));
    let forward =
        |start: i64| -> Vec<f32> { (0..130_i64).map(|frame| value(start + frame)).collect() };
    assert_same_bits("seek after the end", &forward(60), &run(Some(60)));
    assert_same_bits("seek to the end", &forward(50), &run(Some(50)));
    let into_end: Vec<f32> = (0..130_i64)
        .map(|frame| value(if frame < 1 { 49 } else { 20 + (frame - 1) % 30 }))
        .collect();
    assert_same_bits("seek one frame before the end", &into_end, &run(Some(49)));
}

#[test]
fn a_stopped_transport_reads_no_clips_but_the_device_tail_rings_on() {
    let pcm = mono(&constant(1.0, 64));
    let plan = plan(vec![bus_with(
        1,
        vec![whole(&pcm, 0)],
        vec![Box::new(Feedback::new(0.5))],
        [1.0, 1.0],
    )]);
    let (mut engine, mut processor) = Engine::new(config(), plan).unwrap();
    engine.play().unwrap();
    let mut block = vec![0.0; 8];
    processor.process(&mut block);
    engine.stop().unwrap();
    let mut stopped = vec![0.0; 12];
    processor.process(&mut stopped);
    engine.play().unwrap();
    let mut resumed = vec![0.0; 8];
    processor.process(&mut resumed);

    let mut state = 0.0_f64;
    let mut run = |input: f64, frames: usize| -> Vec<f32> {
        (0..frames)
            .map(|_| {
                state = input + 0.5 * state;
                state as f32
            })
            .collect()
    };
    assert_same_bits(
        "playing",
        &run(1.0, 4).iter().flat_map(|&v| [v, v]).collect::<Vec<_>>(),
        &block,
    );
    assert_same_bits(
        "stopped",
        &run(0.0, 6).iter().flat_map(|&v| [v, v]).collect::<Vec<_>>(),
        &stopped,
    );
    assert_same_bits(
        "resumed",
        &run(1.0, 4).iter().flat_map(|&v| [v, v]).collect::<Vec<_>>(),
        &resumed,
    );
    assert_eq!(processor.position(), 8);
}

#[test]
fn the_chain_runs_in_order_and_before_the_fader() {
    let pcm = mono(&[0.4, 0.2, 2.0]);
    let render_chain = |chain: Vec<Box<dyn purloom_devices::StereoEffect>>, target: [f32; 2]| {
        left(&render(
            plan(vec![bus_with(1, vec![whole(&pcm, 0)], chain, target)]),
            3,
            3,
        ))
    };
    let clip_then_scale = render_chain(
        vec![Box::new(HardClip(0.5)), Box::new(Scale(2.0))],
        [1.0, 1.0],
    );
    assert_same_bits("clip then scale", &[0.8, 0.4, 1.0], &clip_then_scale);
    let scale_then_clip = render_chain(
        vec![Box::new(Scale(2.0)), Box::new(HardClip(0.5))],
        [1.0, 1.0],
    );
    assert_same_bits("scale then clip", &[0.5, 0.4, 0.5], &scale_then_clip);
    let pre_fader = render_chain(vec![Box::new(HardClip(0.5))], [0.25, 0.25]);
    assert_same_bits("pre-fader", &[0.1, 0.05, 0.125], &pre_fader);
}

#[test]
fn an_empty_plan_and_idle_buses_render_positive_zero() {
    let pcm = mono(&[1.0]);
    let out = render(
        plan(vec![
            bus(1, Vec::new(), [1.0, 1.0]),
            bus(2, vec![whole(&pcm, 50)], [1.0, 1.0]),
        ]),
        40,
        40,
    );
    assert!(out.iter().all(|&sample| positive_zero(sample)));
    let empty = render(plan(Vec::new()), 16, 16);
    assert!(empty.iter().all(|&sample| positive_zero(sample)));
}

#[test]
fn notes_and_buses_share_one_output() {
    let track = || PlanTrack {
        instrument: Instrument::Pluck,
        gain: 0.8,
        pan: -0.3,
        notes: vec![PlanNote {
            start: 5,
            length: 600,
            pitch: 60,
            velocity: 0.9,
        }],
    };
    let pcm = mono(&noise(400, 9));
    let buses = || vec![bus(1, vec![whole(&pcm, 20)], [0.7, 0.4])];
    let notes_only = render(RenderPlan::new(vec![track()]).unwrap(), 400, 100);
    let buses_only = render(plan(buses()), 400, 100);
    let both = render(
        RenderPlan::new(vec![track()])
            .unwrap()
            .with_buses(RATE, buses())
            .unwrap(),
        400,
        100,
    );
    let expected: Vec<f32> = notes_only
        .iter()
        .zip(&buses_only)
        .map(|(note, audio)| note + audio)
        .collect();
    assert_same_bits("sum", &expected, &both);
    assert!(notes_only.iter().any(|&sample| sample != 0.0));
}

#[test]
fn a_plan_reports_its_rate_buses_and_end() {
    let pcm = mono(&counting(100));
    let notes = RenderPlan::new(vec![PlanTrack {
        instrument: Instrument::Bell,
        gain: 1.0,
        pan: 0.0,
        notes: vec![PlanNote {
            start: 0,
            length: 90,
            pitch: 60,
            velocity: 0.5,
        }],
    }])
    .unwrap();
    assert_eq!(
        (notes.rate(), notes.buses().len(), notes.end()),
        (None, 0, 90)
    );
    let with_audio = notes
        .with_buses(
            44_100,
            vec![bus(9, vec![clip(&pcm, 50, 0, 100)], [1.0, 1.0])],
        )
        .unwrap();
    assert_eq!(with_audio.rate(), Some(44_100));
    assert_eq!(with_audio.buses().len(), 1);
    assert_eq!(with_audio.buses()[0].id, 9);
    assert_eq!(with_audio.end(), 150);
    assert_eq!(
        plan(vec![bus(1, vec![whole(&pcm, 7)], [1.0, 1.0])]).end(),
        107
    );
}
