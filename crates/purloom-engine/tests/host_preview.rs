mod common;
mod host_common;

use std::sync::Arc;

use host_common::{plan_one, pump_on, render_all, Callback};
use purloom_audio_io::Pcm;
use purloom_engine::{
    host_pair, preview_channel, preview_stream, DeviceFormat, DeviceSample, Engine, HostControl,
    HostState, ManualClock, PreviewError, PreviewPhase, Pump, PumpConfig, RenderPlan,
    PREVIEW_IN_FLIGHT,
};

const RAMP: usize = 480;
const FADE_IN: usize = 96;

fn inverse() -> f32 {
    1.0_f32 / 480.0_f32
}

fn rig_with(plan: RenderPlan, format: DeviceFormat, channels: u16) -> (HostControl, Pump) {
    let clock = Arc::new(ManualClock::new(0));
    host_pair(
        common::config(),
        PumpConfig::new(format, channels),
        plan,
        clock,
    )
    .unwrap()
}

fn rig(plan: RenderPlan) -> (HostControl, Pump) {
    rig_with(plan, DeviceFormat::F32, 2)
}

fn level(value: f32, frames: usize) -> Arc<Pcm> {
    common::mono(&vec![value; frames])
}

fn render(pump: &mut Pump, frames: usize) -> Vec<f32> {
    render_all(pump, 2, &[Callback::frames(frames)], 9.0_f32)
}

fn all_zero(samples: &[f32]) -> bool {
    samples.iter().all(|sample| sample.to_bits() == 0)
}

#[test]
fn the_stereo_stream_matches_whole_pcm_through_both_onset_decisions_and_the_end_fade() {
    for first in [[0.0_f32, 1.0 / 8_192.0], [0.0_f32, -0.5]] {
        let frames = 4_096_usize;
        let mut samples = vec![[0.25_f32, -0.125]; frames];
        samples[0] = first;
        samples[1] = [f32::NAN, -0.0];
        let pcm = Arc::new(
            Pcm::new(
                2,
                samples
                    .iter()
                    .flatten()
                    .copied()
                    .collect::<Vec<f32>>()
                    .into_boxed_slice(),
            )
            .unwrap(),
        );
        let (mut whole, mut whole_pump) = rig(RenderPlan::empty());
        whole.preview_start(1, pcm).unwrap();
        let expected = render(&mut whole_pump, frames + 64);

        let (mut control, mut pump) = rig(RenderPlan::empty());
        let (mut writer, stream) = preview_stream(256, frames as u64, first);
        control.preview_start_stream(1, stream).unwrap();
        let mut heard = Vec::new();
        for samples in samples.chunks_exact(128) {
            assert_eq!(writer.write(samples.iter().copied()), 128);
            heard.extend(render(&mut pump, 128));
        }
        heard.extend(render(&mut pump, 64));
        common::assert_same_bits("streaming stereo", &expected, &heard);
        assert_eq!(writer.underrun_frames(), 0);
        assert_eq!(control.preview_phase(1), PreviewPhase::Ended);
    }
}

#[test]
fn an_empty_stream_consumes_the_rest_of_the_block_as_silence_and_retires() {
    let (mut control, mut pump) = rig(RenderPlan::empty());
    let (mut writer, stream) = preview_stream(512, 48_000, [0.5; 2]);
    assert_eq!(writer.write(std::iter::repeat_n([0.5; 2], 512)), 512);
    control.preview_start_stream(1, stream).unwrap();
    let block = render(&mut pump, 1_000);
    assert_eq!(block[2 * 511], 0.5);
    assert!(all_zero(&block[2 * 512..]));
    assert_eq!(writer.underrun_frames(), 488);
    assert_eq!(control.preview_played_frames(1), Some(1_000));
    assert_eq!(control.preview_phase(1), PreviewPhase::Ended);
    assert!(all_zero(&render(&mut pump, 1_000)));
    control.poll();
    assert_eq!(control.previews_in_flight(), 0);
}

#[test]
fn a_stop_that_finds_the_stream_ring_nearly_drained_still_fades_over_the_whole_ramp() {
    let frames = 48_000_usize;
    let (mut whole, mut whole_pump) = rig(RenderPlan::empty());
    whole.preview_start(1, level(0.5, frames)).unwrap();
    render(&mut whole_pump, 1_000);
    whole.preview_stop(2);
    let expected = render(&mut whole_pump, 1_000);
    assert_eq!(common::left(&expected)[RAMP - 1], 0.5 * inverse());
    assert!(all_zero(&expected[2 * RAMP..]));

    for left in [64_usize, 0] {
        let (mut control, mut pump) = rig(RenderPlan::empty());
        let (mut writer, stream) = preview_stream(1_000 + left, frames as u64, [0.5; 2]);
        let written = writer.write(std::iter::repeat_n([0.5; 2], 1_000 + left));
        assert_eq!(written, 1_000 + left);
        control.preview_start_stream(1, stream).unwrap();
        render(&mut pump, 1_000);
        assert_eq!(writer.buffered_frames(), left);
        control.preview_stop(2);
        let heard = render(&mut pump, 1_000);
        common::assert_same_bits("fade over a drained ring", &expected, &heard);
        assert_eq!(writer.underrun_frames(), (RAMP - left) as u64);
        assert_eq!(control.preview_phase(1), PreviewPhase::Ended);
        control.poll();
        assert_eq!(control.previews_in_flight(), 0);
    }
}

#[test]
fn a_replacement_over_a_nearly_drained_stream_ring_fades_the_old_voice_over_the_whole_ramp() {
    let (mut whole, mut whole_pump) = rig(RenderPlan::empty());
    whole.preview_start(1, level(0.5, 48_000)).unwrap();
    render(&mut whole_pump, 1_000);
    whole.preview_start(2, level(-0.25, 48_000)).unwrap();
    let expected = render(&mut whole_pump, 2_000);
    assert_eq!(common::left(&expected)[RAMP - 1], 0.5 * inverse());

    let (mut control, mut pump) = rig(RenderPlan::empty());
    let (mut writer, stream) = preview_stream(1_064, 48_000, [0.5; 2]);
    assert_eq!(writer.write(std::iter::repeat_n([0.5; 2], 1_064)), 1_064);
    control.preview_start_stream(1, stream).unwrap();
    render(&mut pump, 1_000);
    control.preview_start(2, level(-0.25, 48_000)).unwrap();
    let heard = render(&mut pump, 2_000);
    common::assert_same_bits("replacement over a drained ring", &expected, &heard);
    assert_eq!(writer.underrun_frames(), (RAMP - 64) as u64);
    assert_eq!(control.preview_phase(1), PreviewPhase::Gone);
    assert_eq!(control.preview_phase(2), PreviewPhase::Playing);
}

#[test]
fn a_dry_ring_outside_a_fade_still_ends_the_voice_at_the_first_missing_frame() {
    let (mut control, mut pump) = rig(RenderPlan::empty());
    let (mut writer, stream) = preview_stream(1_064, 48_000, [0.5; 2]);
    assert_eq!(writer.write(std::iter::repeat_n([0.5; 2], 1_064)), 1_064);
    control.preview_start_stream(1, stream).unwrap();
    render(&mut pump, 1_000);
    let block = render(&mut pump, 1_000);
    assert_eq!(block[2 * 63], 0.5);
    assert!(all_zero(&block[2 * 64..]));
    assert_eq!(writer.underrun_frames(), 936);
    assert_eq!(control.preview_phase(1), PreviewPhase::Ended);
}

#[test]
fn only_a_stream_that_runs_dry_outside_a_fade_ends_as_ran_dry() {
    let (mut control, mut pump) = rig(RenderPlan::empty());
    let (mut writer, stream) = preview_stream(1_000, 1_112, [0.5; 2]);
    assert_eq!(writer.write(std::iter::repeat_n([0.5; 2], 1_000)), 1_000);
    control.preview_start_stream(1, stream).unwrap();
    render(&mut pump, 1_000);
    assert_eq!(control.preview_phase(1), PreviewPhase::Playing);
    assert!(!control.preview_ran_dry(1));
    assert!(all_zero(&render(&mut pump, 256)));
    assert_eq!(writer.underrun_frames(), 112);
    assert_eq!(control.preview_played_frames(1), Some(1_112));
    assert_eq!(control.preview_phase(1), PreviewPhase::Ended);
    assert!(control.preview_ran_dry(1));

    let (mut control, mut pump) = rig(RenderPlan::empty());
    let (mut writer, stream) = preview_stream(1_112, 1_112, [0.5; 2]);
    assert_eq!(writer.write(std::iter::repeat_n([0.5; 2], 1_112)), 1_112);
    control.preview_start_stream(1, stream).unwrap();
    render(&mut pump, 1_400);
    assert_eq!(writer.underrun_frames(), 0);
    assert_eq!(control.preview_phase(1), PreviewPhase::Ended);
    assert!(!control.preview_ran_dry(1));

    let (mut control, mut pump) = rig(RenderPlan::empty());
    let (mut writer, stream) = preview_stream(1_064, 48_000, [0.5; 2]);
    assert_eq!(writer.write(std::iter::repeat_n([0.5; 2], 1_064)), 1_064);
    control.preview_start_stream(1, stream).unwrap();
    render(&mut pump, 1_000);
    control.preview_stop(2);
    render(&mut pump, 1_000);
    assert!(writer.underrun_frames() > 0);
    assert_eq!(control.preview_phase(1), PreviewPhase::Ended);
    assert!(!control.preview_ran_dry(1));
}

#[test]
fn a_stream_buffer_has_the_same_capacity_for_a_short_or_very_long_total() {
    for total in [48_000_u64, 2_000_000_000] {
        let (mut writer, stream) = preview_stream(1_024, total, [0.0; 2]);
        assert_eq!(writer.write(std::iter::repeat_n([0.0; 2], 2_048)), 1_024);
        assert_eq!(writer.buffered_frames(), 1_024);
        assert_eq!(stream.total_frames(), total);
    }
}

#[test]
fn an_idle_preview_leaves_every_output_bit_and_every_counter_as_they_were() {
    let config = PumpConfig {
        declick: false,
        ..PumpConfig::new(DeviceFormat::F32, 2)
    };
    let clock = Arc::new(ManualClock::new(0));
    let (mut control, mut with_preview) =
        host_pair(common::config(), config, plan_one(), clock.clone()).unwrap();
    let (mut engine, mut without) = pump_on(plan_one(), config, clock);
    control.play().unwrap();
    engine.play().unwrap();
    let script = [
        Callback::frames(480),
        Callback::ragged(129, 1),
        Callback::frames(4_097),
    ];
    let a = render_all(&mut with_preview, 2, &script, 9.0_f32);
    let b = render_all(&mut without, 2, &script, 9.0_f32);
    common::assert_same_bits("idle preview", &b, &a);
    let (a, b) = (control.telemetry(), without.telemetry());
    assert_eq!(a.position(), b.position());
    assert_eq!(a.clipped(), b.clipped());
    assert_eq!(a.callbacks(), b.callbacks());
    assert_eq!(a.frames(), b.frames());
    assert_eq!(a.output_anchor(), b.output_anchor());
    assert_eq!(a.take_peaks(), b.take_peaks());
    assert_eq!(control.previews_in_flight(), 0);
}

#[test]
fn a_loud_start_fades_in_over_two_ms_and_still_fades_out_over_ten_ms() {
    let (mut control, mut pump) = rig(RenderPlan::empty());
    control.preview_start(1, level(0.5, 3_000)).unwrap();
    let out = render(&mut pump, 4_000);
    let left = common::left(&out);
    assert_eq!(left, common::right(&out));
    assert_eq!(left[0].to_bits(), 0);
    assert!(left[..=FADE_IN].windows(2).all(|pair| pair[0] < pair[1]));
    assert!(left[FADE_IN..=3_000 - RAMP].iter().all(|x| *x == 0.5));
    assert!(left[3_000 - RAMP..3_000]
        .windows(2)
        .all(|pair| pair[0] > pair[1]));
    assert_eq!(left[2_999], 0.5 * inverse());
    assert!(all_zero(&left[3_000..]));
    assert_eq!(control.preview_phase(1), PreviewPhase::Ended);
    control.poll();
    assert_eq!(control.previews_in_flight(), 0);
}

#[test]
fn unity_gain_preserves_the_pcm_and_the_original_end_fade_bit_for_bit() {
    let (mut control, mut pump) = rig(RenderPlan::empty());
    let mut samples = common::noise(2_000, 7);
    samples[0] = 1.0 / 4_096.0;
    control.preview_start(1, common::mono(&samples)).unwrap();
    let expected: Vec<_> = samples
        .iter()
        .enumerate()
        .map(|(frame, sample)| {
            let remaining = samples.len() - frame;
            if remaining >= RAMP {
                *sample
            } else {
                sample * (remaining as f32 * inverse())
            }
        })
        .collect();
    let actual = render(&mut pump, samples.len());
    common::assert_same_bits("left at unity", &expected, &common::left(&actual));
    common::assert_same_bits("right at unity", &expected, &common::right(&actual));
}

#[test]
fn leading_silence_and_non_finite_first_samples_leave_the_following_attack_intact() {
    for first in [0.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let (mut control, mut pump) = rig(RenderPlan::empty());
        let mut samples = vec![0.5; 2_000];
        samples[0] = first;
        control.preview_start(1, common::mono(&samples)).unwrap();
        let left = common::left(&render(&mut pump, FADE_IN));
        assert_eq!(left[0].to_bits(), 0);
        assert!(left[1..].iter().all(|sample| *sample == 0.5));
    }
}

#[test]
fn a_dc_offset_on_either_channel_triggers_a_fade_at_the_output_rate() {
    for (rate, frames) in [(44_100_u32, 88_usize), (48_000, 96)] {
        for (first_left, first_right) in [(0.5, 0.0), (0.0, -0.5)] {
            let (mut control, mut pump) = host_pair(
                common::config_at(rate),
                PumpConfig::new(DeviceFormat::F32, 2),
                RenderPlan::empty(),
                Arc::new(ManualClock::new(0)),
            )
            .unwrap();
            let (mut left, mut right) = (vec![0.5; 2_000], vec![-0.5; 2_000]);
            left[0] = first_left;
            right[0] = first_right;
            control
                .preview_start(1, common::stereo(&left, &right))
                .unwrap();
            let actual = render(&mut pump, frames + 1);
            assert!(all_zero(&actual[..2]));
            for (index, frame) in actual.chunks_exact(2).enumerate().skip(1) {
                let phase = index as f32 / frames as f32;
                assert_eq!(frame, [0.5 * phase, -0.5 * phase]);
            }
        }
    }
}

#[test]
fn a_stereo_preview_with_both_first_samples_below_the_threshold_starts_at_full_gain() {
    let (mut control, mut pump) = rig(RenderPlan::empty());
    let (mut left, mut right) = (vec![0.5; 2_000], vec![-0.5; 2_000]);
    left[0] = 1.0 / 8_192.0;
    right[0] = -1.0 / 16_384.0;
    control
        .preview_start(1, common::stereo(&left, &right))
        .unwrap();
    common::assert_same_bits(
        "unfaded stereo start",
        &[left[0], right[0], left[1], right[1]],
        &render(&mut pump, 2),
    );
}

#[test]
fn a_preview_channel_queued_before_attachment_uses_the_pumps_rate_for_the_attack() {
    for (rate, frames) in [(44_100_u32, 88_usize), (48_000, 96), (96_000, 192)] {
        let (mut sender, receiver) = preview_channel();
        sender.start(1, level(0.5, 3_000)).unwrap();
        let (_engine, processor) =
            Engine::new(common::config_at(rate), RenderPlan::empty()).unwrap();
        let mut pump = Pump::new(
            processor,
            rate,
            PumpConfig::new(DeviceFormat::F32, 2),
            Arc::new(ManualClock::new(0)),
        )
        .unwrap()
        .with_preview(receiver);
        let left = common::left(&render(&mut pump, frames + 1));
        assert_eq!(left[0].to_bits(), 0);
        assert!(left[1..frames].iter().all(|sample| *sample < 0.5));
        assert_eq!(left[frames].to_bits(), 0.5_f32.to_bits());
    }
}

#[test]
fn a_gain_change_ramps_from_the_current_value_and_reaches_the_exact_target() {
    let (mut control, mut pump) = rig(RenderPlan::empty());
    control.preview_start(1, level(0.5, 6_000)).unwrap();
    assert_eq!(render(&mut pump, 1_000)[1_998], 0.5);
    control.set_preview_gain(0.0);
    let first = common::left(&render(&mut pump, 100));
    let current = first[99];
    assert!(current < 0.5 && current > 0.375);
    control.set_preview_gain(0.75);
    let mut rise = vec![current];
    rise.extend(common::left(&render(&mut pump, 100)));
    control.set_preview_gain(0.75);
    rise.extend(common::left(&render(&mut pump, RAMP - 100)));
    assert!(rise.windows(2).all(|pair| {
        let step = pair[0] - pair[1];
        step > 0.0 && step <= (current - 0.375) / RAMP as f32 + 1e-6
    }));
    assert_eq!(rise[RAMP].to_bits(), 0.375_f32.to_bits());
    assert_eq!(render(&mut pump, 1), [0.375; 2]);
}

#[test]
fn an_idle_gain_starts_at_its_clamped_target() {
    let (mut control, mut pump) = rig(RenderPlan::empty());
    control.set_preview_gain(-2.0);
    control.preview_start(1, level(0.5, 3_000)).unwrap();
    assert!(all_zero(&render(&mut pump, 1_000)));
    assert_eq!(control.preview_played_frames(1), Some(1_000));
    control.set_preview_gain(2.0);
    let out = common::left(&render(&mut pump, RAMP));
    assert!(out[..RAMP - 1].iter().all(|sample| *sample < 0.5));
    assert_eq!(out[RAMP - 1].to_bits(), 0.5_f32.to_bits());
}

#[test]
fn non_finite_gain_updates_leave_the_last_finite_target_in_place() {
    for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let (mut control, mut pump) = rig(RenderPlan::empty());
        control.set_preview_gain(0.5);
        control.set_preview_gain(invalid);
        control.preview_start(1, level(0.5, 3_000)).unwrap();
        let left = common::left(&render(&mut pump, 1_000));
        common::assert_same_bits(
            "gain after invalid update",
            &[0.25; 1_000 - FADE_IN],
            &left[FADE_IN..],
        );
    }
}

#[test]
fn a_muted_replacement_starts_silent_when_the_old_preview_ends_during_the_gain_ramp() {
    let (mut control, mut pump) = rig(RenderPlan::empty());
    control.preview_start(1, level(0.5, 1_001)).unwrap();
    render(&mut pump, 1_000);
    assert_eq!(control.preview_played_frames(1), Some(1_000));
    control.set_preview_gain(0.0);
    control.preview_start(2, level(0.5, 3_000)).unwrap();

    let out = render(&mut pump, 1_000);
    assert_eq!(out[..2], [0.5 * (inverse() * (1.0 - inverse())); 2]);
    assert!(all_zero(&out[2..]));
    assert_eq!(control.preview_phase(2), PreviewPhase::Playing);
    assert_eq!(control.preview_played_frames(2), Some(999));
    assert!(all_zero(&render(&mut pump, 2_001)));
    assert_eq!(control.preview_phase(2), PreviewPhase::Ended);
    assert_eq!(control.preview_played_frames(2), Some(3_000));
}

#[test]
fn muted_preview_progress_counts_every_staged_frame_and_stops_at_the_end() {
    let (mut control, mut pump) = rig_with(RenderPlan::empty(), DeviceFormat::F32, 1);
    control.set_preview_gain(0.0);
    control.preview_start(1, level(0.5, 5_000)).unwrap();
    assert_eq!(control.preview_played_frames(1), Some(0));
    for (size, played) in [(3_000, 3_000), (4_000, 5_000), (500, 5_000)] {
        let mut out = vec![9.0_f32; size];
        pump.render(&mut out);
        assert!(all_zero(&out));
        assert_eq!(control.preview_played_frames(1), Some(played));
    }
    assert_eq!(control.preview_phase(1), PreviewPhase::Ended);
    control.poll();
    assert_eq!(control.preview_played_frames(1), Some(5_000));
    control.preview_start(2, level(0.5, 3_000)).unwrap();
    assert_eq!(control.preview_played_frames(1), None);
    assert_eq!(control.preview_played_frames(2), Some(0));
}

#[test]
fn a_stereo_pcm_keeps_its_two_sides_apart() {
    let (mut control, mut pump) = rig(RenderPlan::empty());
    let frames = 2_000;
    let pcm = common::stereo(&vec![0.25; frames], &vec![-0.5; frames]);
    control.preview_start(1, pcm).unwrap();
    let out = render(&mut pump, 1_000);
    let (left, right) = (common::left(&out), common::right(&out));
    assert!(left[RAMP..1_000].iter().all(|x| *x == 0.25));
    assert!(right[RAMP..1_000].iter().all(|x| *x == -0.5));
}

#[test]
fn stop_ends_the_voice_with_a_ramp_and_no_step() {
    let (mut control, mut pump) = rig(RenderPlan::empty());
    control.preview_start(1, level(0.5, 48_000)).unwrap();
    let before = render(&mut pump, 1_000);
    assert_eq!(common::left(&before)[999], 0.5);
    control.preview_stop(2);
    let out = render(&mut pump, 1_000);
    let left = common::left(&out);
    assert_eq!(left[0], 0.5);
    assert!(left[..RAMP].windows(2).all(|pair| pair[0] > pair[1]));
    let step = left
        .windows(2)
        .map(|p| (p[1] - p[0]).abs())
        .fold(0.0, f32::max);
    assert!(step <= 0.002, "{step}");
    assert!(all_zero(&left[RAMP..]));
    assert_eq!(control.preview_phase(1), PreviewPhase::Ended);
    control.poll();
    assert_eq!(control.previews_in_flight(), 0);
}

#[test]
fn a_newer_start_replaces_the_voice_after_its_ramp_and_hands_the_old_audio_back() {
    let (mut control, mut pump) = rig(RenderPlan::empty());
    control.preview_start(1, level(0.5, 48_000)).unwrap();
    render(&mut pump, 1_000);
    control.preview_start(2, level(-0.25, 48_000)).unwrap();
    assert_eq!(control.previews_in_flight(), 2);
    let left = common::left(&render(&mut pump, 2_000));
    assert_eq!(left[0], 0.5);
    assert_eq!(left[RAMP - 1], 0.5 * inverse());
    assert_eq!(left[RAMP].to_bits(), 0);
    assert_eq!(left[RAMP + FADE_IN], -0.25);
    assert_eq!(control.preview_phase(1), PreviewPhase::Gone);
    assert_eq!(control.preview_phase(2), PreviewPhase::Playing);
    control.poll();
    assert_eq!(control.previews_in_flight(), 1);
}

#[test]
fn a_start_overtaken_before_the_callback_never_sounds() {
    let (mut control, mut pump) = rig(RenderPlan::empty());
    control.preview_start(1, level(0.5, 48_000)).unwrap();
    control.preview_start(2, level(0.125, 48_000)).unwrap();
    let left = common::left(&render(&mut pump, 1_000));
    assert!(left[RAMP..].iter().all(|x| *x == 0.125));
    assert_eq!(control.preview_phase(2), PreviewPhase::Playing);
    control.poll();
    assert_eq!(control.previews_in_flight(), 1);
}

#[test]
fn stop_clears_a_full_start_queue_without_one_sample_sounding() {
    let (mut control, mut pump) = rig(RenderPlan::empty());
    let pcm = level(0.5, 48_000);
    for request in 1..=PREVIEW_IN_FLIGHT as u64 {
        control.preview_start(request, Arc::clone(&pcm)).unwrap();
    }
    let refused = PREVIEW_IN_FLIGHT as u64 + 1;
    assert_eq!(
        control.preview_start(refused, Arc::clone(&pcm)),
        Err(PreviewError::Busy)
    );
    control.preview_stop(refused);
    assert!(all_zero(&render(&mut pump, 1_000)));
    assert_eq!(
        control.preview_phase(PREVIEW_IN_FLIGHT as u64),
        PreviewPhase::Ended
    );
    assert_eq!(control.previews_in_flight(), PREVIEW_IN_FLIGHT);
    control.poll();
    assert_eq!(control.previews_in_flight(), 0);
}

#[test]
fn a_start_may_reuse_the_id_of_the_stop_that_cleared_the_way() {
    let (mut control, mut pump) = rig(RenderPlan::empty());
    control.preview_start(1, level(0.5, 48_000)).unwrap();
    render(&mut pump, 1_000);
    control.preview_stop(2);
    control.preview_start(2, level(0.25, 48_000)).unwrap();
    let left = common::left(&render(&mut pump, 2_000));
    assert_eq!(left[2 * RAMP - 1], 0.25 * 1.0);
    assert_eq!(control.preview_phase(2), PreviewPhase::Playing);
}

#[test]
fn requests_must_not_go_backwards_and_an_old_stop_changes_nothing() {
    let (mut control, mut pump) = rig(RenderPlan::empty());
    let pcm = level(0.5, 48_000);
    assert_eq!(
        control.preview_start(0, Arc::clone(&pcm)),
        Err(PreviewError::Request)
    );
    control.preview_start(3, Arc::clone(&pcm)).unwrap();
    for stale in [3, 2] {
        assert_eq!(
            control.preview_start(stale, Arc::clone(&pcm)),
            Err(PreviewError::Request)
        );
    }
    control.preview_stop(2);
    let left = common::left(&render(&mut pump, 1_000));
    assert!(left[RAMP..].iter().all(|x| *x == 0.5));
    assert_eq!(control.preview_phase(3), PreviewPhase::Playing);
    assert_eq!(control.preview_phase(2), PreviewPhase::Gone);
}

#[test]
fn a_preview_sounds_next_to_a_playing_project_and_while_the_project_is_stopped() {
    let (mut with, mut with_pump) = rig(plan_one());
    let (mut reference, mut reference_pump) = rig(plan_one());
    with.play().unwrap();
    reference.play().unwrap();
    with.preview_start(1, level(0.25, 6_000)).unwrap();
    let mixed = render(&mut with_pump, 6_000);
    let alone = render(&mut reference_pump, 6_000);
    for (index, (m, a)) in mixed.iter().zip(&alone).enumerate() {
        let frame = index / 2;
        if (RAMP..=6_000 - RAMP).contains(&frame) {
            assert_eq!(*m, (a + 0.25_f32).clamp(-1.0, 1.0), "sample {index}");
        }
    }
    assert!(alone.iter().any(|sample| sample.abs() > 0.05));

    let (mut stopped, mut stopped_pump) = rig(plan_one());
    stopped.preview_start(1, level(0.25, 3_000)).unwrap();
    let out = render(&mut stopped_pump, 2_000);
    assert!(out[2 * RAMP..2 * 2_000].iter().all(|x| *x == 0.25));
    assert!(!stopped.telemetry().is_playing());
}

#[test]
fn the_project_meters_the_clip_count_and_the_clock_do_not_see_the_preview() {
    let (mut with, mut with_pump) = rig(plan_one());
    let (mut reference, mut reference_pump) = rig(plan_one());
    with.play().unwrap();
    reference.play().unwrap();
    with.preview_start(1, level(1.0, 6_000)).unwrap();
    let mut mixed = render(&mut with_pump, 2_000);
    let mut alone = render(&mut reference_pump, 2_000);
    with.set_preview_gain(0.0);
    mixed.extend(render(&mut with_pump, 4_000));
    alone.extend(render(&mut reference_pump, 4_000));
    assert!(mixed.iter().all(|sample| sample.abs() <= 1.0));
    assert_eq!(&alone[2 * (2_000 + RAMP)..], &mixed[2 * (2_000 + RAMP)..]);
    let (a, b) = (with.telemetry(), reference.telemetry());
    assert_eq!(a.clipped(), b.clipped());
    assert_eq!(a.take_peaks(), b.take_peaks());
    assert_eq!(a.position(), b.position());
    assert_eq!(a.callbacks(), b.callbacks());
    assert_eq!(a.frames(), b.frames());
    assert_eq!(a.output_anchor(), b.output_anchor());
    assert_eq!(with.bus_peaks(), reference.bus_peaks());
}

fn staged_meters_ignore_the_preview<T: DeviceSample + PartialEq + std::fmt::Debug>(
    format: DeviceFormat,
    channels: u16,
    poison: T,
) {
    let (mut with, mut with_pump) = rig_with(plan_one(), format, channels);
    let (mut reference, mut reference_pump) = rig_with(plan_one(), format, channels);
    with.play().unwrap();
    reference.play().unwrap();
    with.set_preview_gain(0.5);
    with.preview_start(1, level(1.0, 6_000)).unwrap();
    let script = [Callback::frames(2_000), Callback::frames(4_000)];
    let channels = usize::from(channels);
    let mixed = render_all(&mut with_pump, channels, &script, poison);
    let alone = render_all(&mut reference_pump, channels, &script, poison);
    assert_ne!(mixed, alone, "the preview is audible");
    let (a, b) = (with.telemetry(), reference.telemetry());
    assert_eq!(a.clipped(), b.clipped());
    assert_eq!(a.take_peaks(), b.take_peaks());
    assert_eq!(a.position(), b.position());
    assert_eq!(a.callbacks(), b.callbacks());
    assert_eq!(a.frames(), b.frames());
    assert_eq!(a.output_anchor(), b.output_anchor());
    assert_eq!(with.bus_peaks(), reference.bus_peaks());
}

#[test]
fn the_staged_paths_mix_after_the_project_meters_and_clamp_too() {
    staged_meters_ignore_the_preview(DeviceFormat::I16, 2, 7_i16);
    staged_meters_ignore_the_preview(DeviceFormat::I16, 1, 7_i16);
}

#[test]
fn a_refused_start_changes_nothing_about_what_sounds_and_leaves_its_id_free() {
    let (mut control, mut pump) = rig(RenderPlan::empty());
    let pcm = level(0.5, 48_000);
    for request in 1..=PREVIEW_IN_FLIGHT as u64 {
        control.preview_start(request, Arc::clone(&pcm)).unwrap();
    }
    let refused = PREVIEW_IN_FLIGHT as u64 + 1;
    assert_eq!(
        control.preview_start(refused, Arc::clone(&pcm)),
        Err(PreviewError::Busy)
    );
    let left = common::left(&render(&mut pump, 1_000));
    assert!(left[RAMP..].iter().all(|x| *x == 0.5));
    assert_eq!(
        control.preview_phase(PREVIEW_IN_FLIGHT as u64),
        PreviewPhase::Playing
    );
    control.poll();
    assert_eq!(control.previews_in_flight(), 1);
    control.preview_start(refused, Arc::clone(&pcm)).unwrap();
}

#[test]
fn a_muted_pump_stays_exactly_silent_while_the_preview_cursor_keeps_moving() {
    let (mut control, mut pump) = rig(RenderPlan::empty());
    control.set_muted(true);
    control.preview_start(1, level(0.5, 2_000)).unwrap();
    assert!(all_zero(&render(&mut pump, 3_000)));
    assert_eq!(control.preview_phase(1), PreviewPhase::Ended);
    control.set_muted(false);
    control.preview_start(2, level(0.5, 2_000)).unwrap();
    let left = common::left(&render(&mut pump, 1_000));
    assert!(left[RAMP..].iter().all(|x| *x == 0.5));
}

#[test]
fn a_faulted_pump_never_takes_a_start_and_stays_silent() {
    let (mut control, mut pump) = rig(RenderPlan::empty());
    pump.render(&mut [0_i16; 8]);
    assert_eq!(control.telemetry().state(), HostState::Faulted);
    control.preview_start(1, level(0.5, 2_000)).unwrap();
    assert!(all_zero(&render(&mut pump, 1_000)));
    assert_eq!(control.preview_phase(1), PreviewPhase::Queued);
}

#[test]
fn the_preview_passes_through_the_device_format_and_channel_boundary() {
    let steady = RAMP..2_000;

    let (mut control, mut pump) = rig_with(RenderPlan::empty(), DeviceFormat::F32, 1);
    control.preview_start(1, level(0.25, 3_000)).unwrap();
    let mono = render_all(&mut pump, 1, &[Callback::frames(3_000)], 9.0_f32);
    assert!(mono[steady.clone()].iter().all(|x| *x == 0.25));

    let (mut control, mut pump) = rig_with(RenderPlan::empty(), DeviceFormat::F32, 6);
    control.preview_start(1, level(0.25, 3_000)).unwrap();
    let six = render_all(&mut pump, 6, &[Callback::frames(3_000)], 9.0_f32);
    for frame in six.chunks_exact(6).skip(RAMP).take(1_500) {
        assert_eq!(frame, [0.25, 0.25, 0.0, 0.0, 0.0, 0.0]);
    }

    let (mut control, mut pump) = rig_with(RenderPlan::empty(), DeviceFormat::I32, 2);
    control.preview_start(1, level(0.25, 3_000)).unwrap();
    let wide = render_all(&mut pump, 2, &[Callback::frames(3_000)], 7_i32);
    assert!(wide[2 * RAMP..2 * 2_000]
        .iter()
        .all(|code| *code == 536_870_912));

    let (mut control, mut pump) = rig_with(RenderPlan::empty(), DeviceFormat::I16, 2);
    control.preview_start(1, level(0.25, 3_000)).unwrap();
    let narrow = render_all(&mut pump, 2, &[Callback::frames(3_000)], 7_i16);
    assert!(narrow[2 * RAMP..2 * 2_000]
        .iter()
        .all(|code| (i32::from(*code) - 8_192).abs() <= 1));
}

#[test]
fn non_finite_samples_in_the_audio_sound_as_silence() {
    let (mut control, mut pump) = rig(RenderPlan::empty());
    let mut samples = vec![0.5_f32; 2_000];
    samples[1_000] = f32::NAN;
    samples[1_001] = f32::INFINITY;
    samples[1_002] = f32::NEG_INFINITY;
    control.preview_start(1, common::mono(&samples)).unwrap();
    let left = common::left(&render(&mut pump, 2_000));
    assert!(left.iter().all(|x| x.is_finite() && x.abs() <= 1.0));
    assert_eq!(left[999], 0.5);
    assert_eq!(left[1_000..1_003], [0.0, 0.0, 0.0]);
    assert_eq!(left[1_003], 0.5);
}
