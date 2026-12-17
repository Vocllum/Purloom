mod common;
mod host_common;
mod midi_common;

use std::mem::size_of;
use std::sync::mpsc;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use host_common::{
    apply, clamp_oracle, map_f32, map_i16, map_i32, plan_one, reference, scenario, ScriptedClock,
    SimDriver,
};
use midi_common::*;
use purloom_engine::{
    host_with_midi, offset_in_block, parse_midi, DeviceFormat, DeviceSample, Engine, HostState,
    Instrument, LiveEvent, ManualClock, MidiEvent, MidiParse, MidiPorts, Pump, PumpConfig,
    RenderPlan, Telemetry, MAX_MIDI_EVENTS_PER_CALLBACK, MAX_MIDI_PORTS, MIDI_QUEUE_EVENTS,
};

fn kept(status: u8, a: u8, b: u8) -> MidiParse {
    MidiParse::Event {
        status,
        data: [a, b],
    }
}

struct ParseTable {
    kept: Vec<(Vec<u8>, MidiParse, Option<LiveEvent>)>,
    unsupported: Vec<Vec<u8>>,
    invalid: Vec<Vec<u8>>,
}

fn parse_table() -> ParseTable {
    let mut kept_rows = Vec::new();
    for channel in 0..16_u8 {
        kept_rows.push((
            vec![0x90 | channel, 60, 100],
            kept(0x90 | channel, 60, 100),
            Some(on(channel, 60, 100)),
        ));
        kept_rows.push((
            vec![0x90 | channel, 0, 127],
            kept(0x90 | channel, 0, 127),
            Some(on(channel, 0, 127)),
        ));
        kept_rows.push((
            vec![0x90 | channel, 127, 1],
            kept(0x90 | channel, 127, 1),
            Some(on(channel, 127, 1)),
        ));
        kept_rows.push((
            vec![0x90 | channel, 61, 0],
            kept(0x90 | channel, 61, 0),
            Some(off(channel, 61)),
        ));
        kept_rows.push((
            vec![0x80 | channel, 62, 64],
            kept(0x80 | channel, 62, 64),
            Some(off(channel, 62)),
        ));
        kept_rows.push((
            vec![0x80 | channel, 62, 0],
            kept(0x80 | channel, 62, 0),
            Some(off(channel, 62)),
        ));
        for value in [0_u8, 63, 64, 127] {
            kept_rows.push((
                vec![0xB0 | channel, 64, value],
                kept(0xB0 | channel, 64, value),
                Some(pedal(channel, value >= 64)),
            ));
        }
        for value in [0_u8, 127] {
            kept_rows.push((
                vec![0xB0 | channel, 120, value],
                kept(0xB0 | channel, 120, value),
                Some(LiveEvent::AllSoundOff),
            ));
        }
        kept_rows.push((
            vec![0xB0 | channel, 123, 0],
            kept(0xB0 | channel, 123, 0),
            Some(notes_off(channel)),
        ));
        kept_rows.push((
            vec![0xA0 | channel, 60, 50],
            MidiParse::PolyAftertouch {
                channel,
                pitch: 60,
                pressure: 50,
            },
            None,
        ));
        kept_rows.push((
            vec![0xD0 | channel, 50],
            MidiParse::ChannelAftertouch {
                channel,
                pressure: 50,
            },
            None,
        ));
        kept_rows.push((
            vec![0xE0 | channel, 0, 64],
            MidiParse::PitchBend {
                channel,
                raw: 0,
                normalized: 0.0,
            },
            None,
        ));
        for control in [1_u8, 74] {
            kept_rows.push((
                vec![0xB0 | channel, control, 10],
                MidiParse::ControlChange {
                    channel,
                    control,
                    value: 10,
                },
                None,
            ));
        }
    }
    let mut unsupported = Vec::new();
    for channel in 0..16_u8 {
        unsupported.push(vec![0xC0 | channel, 5]);
        for control in [0_u8, 7, 10, 63, 65, 91, 119, 121, 122, 124, 125, 126, 127] {
            unsupported.push(vec![0xB0 | channel, control, 10]);
        }
    }
    for system in [
        vec![0xF8],
        vec![0xFE],
        vec![0xFF],
        vec![0xF0, 0x7E, 0x7F, 0x09, 0x01, 0xF7],
        vec![0xF1, 0x20],
        vec![0xF2, 1, 2],
        vec![0xF3, 5],
        vec![0xF4],
        vec![0xF5],
        vec![0xF6],
        vec![0xF7],
    ] {
        unsupported.push(system);
    }
    let invalid = vec![
        vec![],
        vec![0x00],
        vec![0x40, 1, 2],
        vec![0x7F],
        vec![0x90],
        vec![0x90, 60],
        vec![0x90, 60, 100, 0],
        vec![0x90, 128, 100],
        vec![0x90, 60, 128],
        vec![0x9F, 255, 255],
        vec![0x80, 60],
        vec![0x8F, 60, 64, 64],
        vec![0xB0, 64],
        vec![0xB0, 64, 127, 0],
        vec![0xB0, 1, 255],
        vec![0xB0, 200, 1],
        vec![0xA0, 1],
        vec![0xC0],
        vec![0xC0, 1, 2],
        vec![0xC0, 0x80],
        vec![0xD0],
        vec![0xD0, 0x81],
        vec![0xE0, 0, 0x80],
    ];
    ParseTable {
        kept: kept_rows,
        unsupported,
        invalid,
    }
}

#[test]
fn every_kind_of_message_is_classified_as_kept_unsupported_or_invalid() {
    let table = parse_table();
    assert_eq!(table.kept.len(), 16 * 18);
    for (bytes, parsed, live) in &table.kept {
        assert_eq!(parse_midi(bytes), *parsed, "{bytes:02X?}");
        let Some((status, data)) = parsed.raw_bytes() else {
            panic!("{bytes:02X?} is in the kept table");
        };
        let event = MidiEvent {
            time_ns: 77,
            status,
            data,
        };
        assert_eq!(event.live(), *live, "{bytes:02X?}");
        assert_eq!(event.parse(), *parsed, "{bytes:02X?}");
    }
    for bytes in &table.unsupported {
        assert_eq!(parse_midi(bytes), MidiParse::Unsupported, "{bytes:02X?}");
    }
    for bytes in &table.invalid {
        assert_eq!(parse_midi(bytes), MidiParse::Invalid, "{bytes:02X?}");
    }
}

#[test]
fn a_kept_message_that_is_not_a_note_pedal_or_panic_message_has_no_live_event() {
    for (status, a, b) in [
        (0xA0, 1, 1),
        (0xB0, 1, 1),
        (0xC0, 1, 0),
        (0xE0, 1, 1),
        (0xF8, 0, 0),
    ] {
        let event = MidiEvent {
            time_ns: 0,
            status,
            data: [a, b],
        };
        assert_eq!(event.live(), None, "{status:#X}");
    }
}

#[test]
fn the_counters_add_up_exactly_for_a_mixed_stream() {
    let table = parse_table();
    let mut rig = stereo_rig(pluck_config(4));
    let mut sender = rig.sender(0);
    let fresh = Telemetry::new();
    assert_eq!(
        [
            fresh.midi_accepted(),
            fresh.midi_dropped(),
            fresh.midi_late(),
            fresh.midi_unsupported(),
            fresh.midi_invalid()
        ],
        [0; 5]
    );
    assert_eq!(rig.telemetry.midi_accepted(), 0);
    for (bytes, _, _) in &table.kept {
        sender.push_raw(bytes);
    }
    assert_eq!(rig.telemetry.midi_accepted(), table.kept.len() as u64);
    assert_eq!(rig.telemetry.midi_unsupported(), 0);
    assert_eq!(rig.telemetry.midi_invalid(), 0);
    for bytes in &table.unsupported {
        sender.push_raw(bytes);
    }
    assert_eq!(
        rig.telemetry.midi_unsupported(),
        table.unsupported.len() as u64
    );
    assert_eq!(rig.telemetry.midi_invalid(), 0);
    for bytes in &table.invalid {
        sender.push_raw(bytes);
    }
    assert_eq!(rig.telemetry.midi_invalid(), table.invalid.len() as u64);
    assert_eq!(rig.telemetry.midi_accepted(), table.kept.len() as u64);
    assert_eq!(rig.telemetry.midi_dropped(), 0);
    assert_eq!(rig.telemetry.midi_late(), 0);
}

#[test]
fn a_midi_event_is_sixteen_bytes_and_the_limits_are_the_documented_ones() {
    assert_eq!(size_of::<MidiEvent>(), 16);
    assert_eq!(MAX_MIDI_PORTS, 8);
    assert_eq!(MIDI_QUEUE_EVENTS, 1_024);
    assert_eq!(MAX_MIDI_EVENTS_PER_CALLBACK, 256);
    let event = MidiEvent {
        time_ns: 1,
        status: 0x90,
        data: [1, 2],
    };
    let copy = event;
    assert_eq!(event, copy);
}

#[test]
fn offset_in_block_follows_a_table() {
    let table: [(u64, u64, usize, u32, usize); 22] = [
        (0, 0, 512, 48_000, 0),
        (5_000, 5_000, 512, 48_000, 0),
        (4_999, 5_000, 512, 48_000, 0),
        (0, 5_000, 512, 48_000, 0),
        (1_000_000, 0, 1_024, 44_100, 44),
        (1_000_000, 0, 1_024, 48_000, 48),
        (1_000_000, 0, 1_024, 96_000, 96),
        (1_000_001, 0, 1_024, 48_000, 48),
        (999_999, 0, 1_024, 48_000, 47),
        (1_000_000, 0, 1, 48_000, 0),
        (u64::MAX, 0, 1, 48_000, 0),
        (100_000_000, 0, 512, 48_000, 511),
        (20_833, 0, 512, 48_000, 0),
        (20_834, 0, 512, 48_000, 1),
        (10_000_000, 1_000, 480, 48_000, 479),
        (10_001_000, 1_000, 480, 48_000, 479),
        (9_999_000, 1_000, 480, 48_000, 479),
        (u64::MAX, 0, 1 << 20, 384_000, (1 << 20) - 1),
        (1_500_000_000, 1_000_000_000, 100_000, 48_000, 24_000),
        (2_000_000_000, 1_000_000_000, 100_000, 44_100, 44_100),
        (5, 0, 0, 48_000, 0),
        (u64::MAX, u64::MAX, 10, 48_000, 0),
    ];
    for (time, previous, frames, rate, expected) in table {
        assert_eq!(
            offset_in_block(time, previous, frames, rate),
            expected,
            "t {time} previous {previous} frames {frames} rate {rate}"
        );
    }
}

#[test]
fn offset_in_block_agrees_with_counting_whole_sample_periods_for_many_delays() {
    for rate in [
        8_000_u32, 11_025, 22_050, 44_100, 48_000, 88_200, 96_000, 192_000, 384_000,
    ] {
        for frames in [1_usize, 2, 3, 64, 480, 1_024, 4_096] {
            let mut previous_offset = 0;
            let mut delay = 0_u64;
            while delay <= 30_000_000 {
                let expected = brute_offset(delay, rate).min(frames - 1);
                let start = 123_456_789_u64;
                let actual = offset_in_block(start + delay, start, frames, rate);
                assert_eq!(
                    actual, expected,
                    "rate {rate} frames {frames} delay {delay}"
                );
                assert!(actual >= previous_offset, "monotonic at delay {delay}");
                assert!(actual < frames);
                previous_offset = actual;
                delay += 104_729;
            }
        }
    }
}

#[test]
fn one_sample_period_is_where_the_offset_steps_up() {
    for rate in [44_100_u32, 48_000, 96_000] {
        for step in 1..=20_u64 {
            let boundary = (step * 1_000_000_000).div_ceil(u64::from(rate));
            assert_eq!(
                offset_in_block(boundary - 1, 0, 4_096, rate),
                step as usize - 1,
                "rate {rate} step {step}"
            );
            assert_eq!(
                offset_in_block(boundary, 0, 4_096, rate),
                step as usize,
                "rate {rate} step {step}"
            );
        }
    }
}

fn assert_bits(label: &str, expected: &[f32], actual: &[f32]) {
    common::assert_same_bits(label, expected, actual);
}

fn timeline_sizes() -> Vec<usize> {
    let mut sizes = vec![480; 8];
    sizes.extend([1_024, 64]);
    sizes.extend([480; 6]);
    sizes
}

#[test]
fn a_note_on_sounds_at_the_frame_the_arrival_time_maps_to_and_equals_an_offline_note_there() {
    let timeline = Timeline::new(common::RATE, 5_000_000, timeline_sizes());
    let total = timeline.total_frames();
    assert_eq!(total, 7_808);
    let events = [
        (1, 2_500_000_u64, bytes_on(0, 60, 100)),
        (3, 1_000_001, bytes_on(0, 67, 80)),
        (5, 9_999_999, bytes_off(0, 60)),
        (7, 5_000_000, bytes_on(0, 67, 0)),
        (9, 10_000_000, bytes_on(2, 72, 90)),
        (10, 1, bytes_off(2, 72)),
        (11, 10_000_000, bytes_on(1, 55, 70)),
        (13, 3_000_000, bytes_off(1, 55)),
    ];
    let messages: Vec<(u64, usize, Vec<u8>)> = events
        .iter()
        .map(|&(callback, delay, bytes)| {
            (
                timeline.callback_start(callback - 1) + delay,
                0,
                bytes.to_vec(),
            )
        })
        .collect();
    let frames: Vec<usize> = messages
        .iter()
        .map(|(time, _, _)| timeline.frame_of(*time).unwrap())
        .collect();
    assert_eq!(
        frames,
        [600, 1_488, 2_879, 3_600, 4_927, 4_928, 5_887, 6_512]
    );

    let config = pluck_config(4);
    let run = sim_run(config, &timeline, &messages);
    let offline_plan = plan_render(
        config,
        vec![track(
            Instrument::Pluck,
            0.5,
            0.0,
            vec![
                note(600, 2_879 - 600, 60, velocity_of(100)),
                note(1_488, 3_600 - 1_488, 67, velocity_of(80)),
                note(4_927, 1, 72, velocity_of(90)),
                note(5_887, 6_512 - 5_887, 55, velocity_of(70)),
            ],
        )],
        total,
    );
    assert!(peak(&offline_plan) > 0.05);
    assert_bits("a plan note at the same frames", &offline_plan, &run.output);
    let live_events = [
        (600, on(0, 60, 100)),
        (1_488, on(0, 67, 80)),
        (2_879, off(0, 60)),
        (3_600, off(0, 67)),
        (4_927, on(2, 72, 90)),
        (4_928, off(2, 72)),
        (5_887, on(1, 55, 70)),
        (6_512, off(1, 55)),
    ];
    assert_bits(
        "process_with at the same frames",
        &live_render(config, total, &live_events),
        &run.output,
    );
    let telemetry = &run.telemetry;
    assert_eq!(telemetry.midi_accepted(), 8);
    assert_eq!(
        [
            telemetry.midi_dropped(),
            telemetry.midi_late(),
            telemetry.midi_unsupported(),
            telemetry.midi_invalid()
        ],
        [0; 4]
    );
    assert_eq!(telemetry.callbacks(), 16);
}

#[test]
fn the_same_events_at_the_same_absolute_frames_sound_the_same_for_every_callback_size() {
    let config = pluck_config(4);
    let total = 15_360;
    let events: Vec<(usize, LiveEvent)> = vec![
        (1_500, on(0, 60, 100)),
        (2_222, on(0, 64, 90)),
        (2_223, pedal(0, true)),
        (3_000, off(0, 60)),
        (3_500, on(0, 60, 50)),
        (4_000, pedal(0, false)),
        (4_200, notes_off(0)),
        (5_000, on(1, 72, 110)),
        (5_000, on(1, 76, 60)),
        (9_000, LiveEvent::AllSoundOff),
        (9_001, on(2, 40, 127)),
        (12_000, off(2, 40)),
    ];
    let expected = live_render(config, total, &events);
    assert!(peak(&expected) > 0.05);
    for size in [1, 64, 480, 1_024] {
        let timeline = Timeline::uniform(common::RATE, 7_000_000, size, total);
        let messages: Vec<(u64, usize, Vec<u8>)> = events
            .iter()
            .map(|&(frame, event)| (timeline.stamp_for(frame), 0, bytes_of(event)))
            .collect();
        let run = sim_run(config, &timeline, &messages);
        assert_bits(&format!("callbacks of {size}"), &expected, &run.output);
        assert_eq!(run.telemetry.midi_accepted(), events.len() as u64);
        assert_eq!(run.telemetry.midi_late(), 0, "callbacks of {size}");
    }
}

#[test]
fn an_irregular_callback_cycle_places_events_where_the_model_says() {
    let config = pluck_config(4);
    let pattern = [480_usize, 481, 479, 480, 1_024, 480, 480, 64, 480];
    let sizes: Vec<usize> = pattern.iter().cycle().take(27).copied().collect();
    let timeline = Timeline::new(common::RATE, 3_000_000, sizes);
    let total = timeline.total_frames();
    let picks = [
        (2_usize, 3_000_000_u64, on(0, 60, 100)),
        (6, 123_456, on(0, 64, 90)),
        (9, 4_000_000, off(0, 60)),
        (13, 9_000_000, on(0, 67, 70)),
        (20, 2_000_000, pedal(0, true)),
        (21, 1, off(0, 64)),
        (25, 5_000_000, notes_off(0)),
    ];
    let mut frames_and_events = Vec::new();
    let mut messages = Vec::new();
    for (callback, delay, event) in picks {
        let time = timeline.callback_start(callback - 1) + delay;
        frames_and_events.push((timeline.frame_of(time).unwrap(), event));
        messages.push((time, 0, bytes_of(event)));
    }
    let run = sim_run(config, &timeline, &messages);
    assert_bits(
        "irregular",
        &live_render(config, total, &frames_and_events),
        &run.output,
    );
    assert_eq!(run.telemetry.midi_late(), 0);
}

#[test]
fn events_stamped_before_the_stream_starts_all_sound_at_its_first_frame_in_order() {
    let config = pluck_config(4);
    let mut rig = stereo_rig(config);
    let mut sender = rig.sender(0);
    send_at(&rig.clock, &mut sender, 5_000_000, &bytes_on(0, 60, 100));
    send_at(&rig.clock, &mut sender, 5_000_100, &bytes_on(0, 64, 90));
    send_at(&rig.clock, &mut sender, 5_000_200, &bytes_off(0, 60));
    let out = rig.render(1_000_000_000, 480);
    let expected = live_render(
        config,
        480,
        &[(0, on(0, 60, 100)), (0, on(0, 64, 90)), (0, off(0, 60))],
    );
    assert!(!is_silent(&expected));
    assert_bits("first callback", &expected, &out);
    assert_eq!(rig.telemetry.midi_late(), 0);
}

#[test]
fn an_event_is_late_when_older_than_twice_the_previous_callbacks_budget_and_is_still_applied() {
    struct Row {
        rate: u32,
        previous: usize,
        current: usize,
        age: u64,
        late: bool,
    }
    fn row(rate: u32, previous: usize, current: usize, age: u64, late: bool) -> Row {
        Row {
            rate,
            previous,
            current,
            age,
            late,
        }
    }
    let rows = [
        row(48_000, 480, 480, 0, false),
        row(48_000, 480, 480, 1, false),
        row(48_000, 480, 480, 20_000_000, false),
        row(48_000, 480, 480, 20_000_001, true),
        row(48_000, 480, 480, 100_000_000, true),
        row(48_000, 1, 1, 41_666, false),
        row(48_000, 1, 1, 41_667, true),
        row(48_000, 64, 64, 2_666_666, false),
        row(48_000, 64, 64, 2_666_667, true),
        row(48_000, 1_024, 1_024, 42_666_666, false),
        row(48_000, 1_024, 1_024, 42_666_667, true),
        row(48_000, 480, 4_800, 30_000_000, true),
        row(48_000, 480, 4_800, 20_000_000, false),
        row(48_000, 4_800, 480, 150_000_000, false),
        row(48_000, 4_800, 480, 200_000_000, false),
        row(48_000, 4_800, 480, 200_000_001, true),
        row(44_100, 441, 441, 20_000_000, false),
        row(44_100, 441, 441, 20_000_001, true),
        row(96_000, 960, 960, 20_000_000, false),
        row(96_000, 960, 960, 20_000_001, true),
    ];
    for Row {
        rate,
        previous,
        current,
        age,
        late,
    } in rows
    {
        let config = pluck_config_at(rate, 4);
        let mut rig = stereo_rig(config);
        let mut sender = rig.sender(0);
        let first_start = 1_000_000_000_000_u64;
        rig.render(first_start, previous);
        send_at(
            &rig.clock,
            &mut sender,
            first_start - age,
            &bytes_on(0, 60, 100),
        );
        let second_start = first_start + previous as u64 * NANOS / u64::from(rate);
        let out = rig.render(second_start, current);
        let label = format!("rate {rate} previous {previous} current {current} age {age}");
        assert_eq!(rig.telemetry.midi_late(), u64::from(late), "{label}");
        assert_eq!(rig.telemetry.midi_accepted(), 1, "{label}");
        let expected = live_render(config, current, &[(0, on(0, 60, 100))]);
        assert!(!is_silent(&expected), "{label}");
        assert_bits(&label, &expected, &out);
    }
}

#[test]
fn several_late_events_are_each_counted_and_all_applied_in_time_order() {
    let config = pluck_config(8);
    let mut rig = stereo_rig(config);
    let mut sender = rig.sender(0);
    let s0 = 1_000_000_000_u64;
    rig.render(s0, 480);
    for (age, bytes) in [
        (100_000_000_u64, bytes_on(0, 60, 100)),
        (30_000_000, bytes_on(0, 64, 90)),
        (20_000_000, bytes_on(0, 67, 80)),
        (20_000_001 - 1, bytes_on(0, 71, 70)),
    ] {
        send_at(&rig.clock, &mut sender, s0 - age, &bytes);
    }
    send_at(
        &rig.clock,
        &mut sender,
        s0 + 5_000_000,
        &bytes_on(0, 72, 60),
    );
    let out = rig.render(s0 + 10_000_000, 480);
    assert_eq!(rig.telemetry.midi_late(), 2);
    let expected = live_render(
        config,
        480,
        &[
            (0, on(0, 60, 100)),
            (0, on(0, 64, 90)),
            (0, on(0, 67, 80)),
            (0, on(0, 71, 70)),
            (240, on(0, 72, 60)),
        ],
    );
    assert_bits("late events", &expected, &out);
}

#[test]
fn events_with_the_same_time_on_two_ports_are_applied_in_port_order_whoever_pushed_first() {
    let config = pad_config(4);
    let mut rig = stereo_rig(config);
    let mut low = rig.sender(0);
    let mut high = rig.sender(1);
    let s0 = 1_000_000_000_u64;
    let first = rig.render(s0, 480);
    let t = s0 + 3_000_000;
    send_at(&rig.clock, &mut high, t, &bytes_off(0, 60));
    send_at(&rig.clock, &mut low, t, &bytes_on(0, 60, 100));
    let second = rig.render(s0 + 10_000_000, 480);
    let mut out = first;
    out.extend(second);
    let expected = live_render(config, 960, &[(624, on(0, 60, 100)), (624, off(0, 60))]);
    assert_bits("port 0 before port 1", &expected, &out);
    let reversed = live_render(config, 960, &[(624, off(0, 60)), (624, on(0, 60, 100))]);
    assert_ne!(common::bits(&expected), common::bits(&reversed));
}

#[test]
fn an_older_event_on_a_higher_port_goes_before_a_newer_event_on_a_lower_port() {
    let config = pad_config(4);
    let mut rig = stereo_rig(config);
    let mut low = rig.sender(2);
    let mut high = rig.sender(5);
    let s0 = 1_000_000_000_u64;
    let first = rig.render(s0, 480);
    send_at(&rig.clock, &mut low, s0 + 2_000_000, &bytes_off(0, 60));
    send_at(&rig.clock, &mut high, s0 + 1_000_000, &bytes_on(0, 60, 100));
    let second = rig.render(s0 + 10_000_000, 480);
    let mut out = first;
    out.extend(second);
    let expected = live_render(
        config,
        960,
        &[(480 + 48, on(0, 60, 100)), (480 + 96, off(0, 60))],
    );
    assert_bits("by time, not by port", &expected, &out);
}

#[test]
fn equal_times_on_one_port_keep_their_push_order() {
    let config = pad_config(4);
    let mut rig = stereo_rig(config);
    let mut sender = rig.sender(3);
    let s0 = 1_000_000_000_u64;
    let first = rig.render(s0, 480);
    let t = s0 + 4_000_000;
    send_at(&rig.clock, &mut sender, t, &bytes_on(0, 60, 100));
    send_at(&rig.clock, &mut sender, t, &bytes_off(0, 60));
    send_at(&rig.clock, &mut sender, t, &bytes_on(0, 60, 40));
    let second = rig.render(s0 + 10_000_000, 480);
    let mut out = first;
    out.extend(second);
    let expected = live_render(
        config,
        960,
        &[
            (480 + 192, on(0, 60, 100)),
            (480 + 192, off(0, 60)),
            (480 + 192, on(0, 60, 40)),
        ],
    );
    assert_bits("fifo on equal times", &expected, &out);
}

#[test]
fn many_events_on_all_ports_are_merged_by_time_then_port_then_arrival() {
    for seed in 1..=6_u64 {
        let config = pad_config(16);
        let mut rig = stereo_rig(config);
        let mut senders: Vec<_> = (0..MAX_MIDI_PORTS).map(|slot| rig.sender(slot)).collect();
        let s0 = 1_000_000_000_u64;
        let first = rig.render(s0, 480);
        let mut rng = common::Rng::new(seed);
        let mut all: Vec<(u64, usize, usize, LiveEvent)> = Vec::new();
        for (port, sender) in senders.iter_mut().enumerate() {
            let mut own: Vec<(u64, LiveEvent)> = (0..20)
                .map(|_| {
                    let time =
                        s0 + 1_000_000 * (1 + rng.below(9) as u64) + 20_000 * rng.below(3) as u64;
                    let channel = rng.below(3) as u8;
                    let pitch = 58 + rng.below(4) as u8;
                    let event = match rng.below(6) {
                        0 | 1 => on(channel, pitch, 1 + rng.below(127) as u8),
                        2 | 3 => off(channel, pitch),
                        4 => pedal(channel, rng.below(2) == 0),
                        _ => notes_off(channel),
                    };
                    (time, event)
                })
                .collect();
            own.sort_by_key(|(time, _)| *time);
            for (index, (time, event)) in own.into_iter().enumerate() {
                send_at(&rig.clock, sender, time, &bytes_of(event));
                all.push((time, port, index, event));
            }
        }
        all.sort_by_key(|&(time, port, index, _)| (time, port, index));
        let expected_events: Vec<(usize, LiveEvent)> = all
            .iter()
            .map(|&(time, _, _, event)| {
                (480 + brute_offset(time - s0, common::RATE).min(479), event)
            })
            .collect();
        let second = rig.render(s0 + 10_000_000, 480);
        let mut out = first;
        out.extend(second);
        assert_bits(
            &format!("seed {seed}"),
            &live_render(config, 960, &expected_events),
            &out,
        );
        assert_eq!(rig.telemetry.midi_accepted(), 160);
        assert_eq!(rig.telemetry.midi_late(), 0);
    }
}

fn distinct_note_ons(count: usize) -> Vec<LiveEvent> {
    (0..count)
        .map(|index| on((index / 100) as u8, 20 + (index % 100) as u8, 100))
        .collect()
}

#[test]
fn at_most_256_events_are_taken_per_callback_and_the_rest_wait_in_order() {
    for count in [255_usize, 256, 257, 300, 700] {
        let config = pad_config(1_024);
        let mut rig = stereo_rig(config);
        let mut sender = rig.sender(0);
        let s0 = 1_000_000_000_u64;
        let events = distinct_note_ons(count);
        for event in &events {
            send_at(&rig.clock, &mut sender, s0 - 1_000, &bytes_of(*event));
        }
        let (_engine, mut processor) = live_processor(config);
        for callback in 0..5_usize {
            let now = s0 + callback as u64 * 64 * NANOS / u64::from(common::RATE);
            let out = rig.render(now, 64);
            let from = (callback * 256).min(count);
            let to = ((callback + 1) * 256).min(count);
            let block: Vec<(usize, LiveEvent)> =
                events[from..to].iter().map(|&event| (0, event)).collect();
            let mut expected = vec![0.0; 64 * 2];
            processor.process_with(&mut expected, &block);
            assert_bits(
                &format!("{count} events, callback {callback}"),
                &expected,
                &out,
            );
        }
        assert_eq!(rig.telemetry.midi_accepted(), count as u64);
        assert_eq!(rig.telemetry.midi_late(), 0);
    }
}

#[test]
fn the_cap_counts_events_over_all_ports_after_merging() {
    let config = pad_config(1_024);
    let mut rig = stereo_rig(config);
    let mut senders: Vec<_> = (0..MAX_MIDI_PORTS).map(|slot| rig.sender(slot)).collect();
    let s0 = 1_000_000_000_u64;
    let events = distinct_note_ons(320);
    for (index, event) in events.iter().enumerate() {
        send_at(
            &rig.clock,
            &mut senders[index / 40],
            s0 - 1_000,
            &bytes_of(*event),
        );
    }
    let (_engine, mut processor) = live_processor(config);
    for callback in 0..2_usize {
        let now = s0 + callback as u64 * 64 * NANOS / u64::from(common::RATE);
        let out = rig.render(now, 64);
        let from = callback * 256;
        let to = (from + 256).min(events.len());
        let block: Vec<(usize, LiveEvent)> =
            events[from..to].iter().map(|&event| (0, event)).collect();
        let mut expected = vec![0.0; 64 * 2];
        processor.process_with(&mut expected, &block);
        assert_bits(&format!("callback {callback}"), &expected, &out);
    }
}

const NON_LIVE_MIDI_MESSAGES: [&[u8]; 4] = [
    &[0xE0, 0, 64],
    &[0xD0, 75],
    &[0xA0, 60, 81],
    &[0xB0, 74, 90],
];

#[test]
fn non_live_messages_count_towards_the_midi_callback_limit() {
    let limit = MAX_MIDI_EVENTS_PER_CALLBACK;
    let config = pluck_config(4);
    let s0 = NANOS;
    let callback_ns = 64 * NANOS / u64::from(common::RATE);
    for count in [limit - 1, limit, 2 * limit] {
        let mut rig = stereo_rig(config);
        let mut sender = rig.sender(0);
        for i in 0..count {
            let message = NON_LIVE_MIDI_MESSAGES[i % NON_LIVE_MIDI_MESSAGES.len()];
            send_at(&rig.clock, &mut sender, s0 - 1_000, message);
        }
        send_at(&rig.clock, &mut sender, s0 - 1_000, &bytes_on(0, 60, 100));
        assert_eq!(rig.telemetry.midi_accepted(), (count + 1) as u64);

        let (_engine, mut processor) = live_processor(config);
        let note_callback = count / limit;
        let note = [(0, on(0, 60, 100))];
        for callback in 0..4 {
            let out = rig.render(s0 + callback as u64 * callback_ns, 64);
            match callback.cmp(&note_callback) {
                std::cmp::Ordering::Less => assert!(
                    is_silent(&out),
                    "note escaped the raw MIDI cap in callback {callback} after {count} expression messages (peak={})",
                    peak(&out)
                ),
                std::cmp::Ordering::Equal => {
                    assert!(peak(&out) > 0.0, "deferred note was not played");
                }
                std::cmp::Ordering::Greater => {}
            }
            let mut expected = [0.0; 128];
            processor.process_with(
                &mut expected,
                if callback == note_callback {
                    &note
                } else {
                    &[]
                },
            );
            assert_bits(
                &format!("{count} expression messages, callback {callback}"),
                &expected,
                &out,
            );
        }
        assert_eq!(rig.telemetry.midi_dropped(), 0);
    }
}

#[test]
fn the_raw_midi_cap_spans_ports_and_retains_the_next_note_in_merge_order() {
    let config = pluck_config(4);
    let mut rig = stereo_rig(config);
    let mut low = rig.sender(2);
    let mut high = rig.sender(5);
    let half = MAX_MIDI_EVENTS_PER_CALLBACK / 2;
    let s0 = NANOS;
    for i in 0..half {
        let t = s0 - 100_000 + i as u64 * 200;
        send_at(&rig.clock, &mut low, t + 100, NON_LIVE_MIDI_MESSAGES[0]);
        if i + 1 < half {
            send_at(&rig.clock, &mut high, t, NON_LIVE_MIDI_MESSAGES[3]);
        }
    }
    send_at(&rig.clock, &mut high, s0 - 11, &bytes_on(0, 60, 100));
    send_at(&rig.clock, &mut low, s0 - 10, &bytes_on(0, 64, 80));
    assert_eq!(rig.telemetry.midi_accepted(), (2 * half + 1) as u64);

    let (_engine, mut processor) = live_processor(config);
    for (callback, event) in [on(0, 60, 100), on(0, 64, 80)].into_iter().enumerate() {
        let now = s0 + callback as u64 * 64 * NANOS / u64::from(common::RATE);
        let mut expected = [0.0; 128];
        processor.process_with(&mut expected, &[(0, event)]);
        let out = rig.render(now, 64);
        assert!(peak(&out) > 0.0, "callback {callback} lost its note");
        assert_bits(
            &format!("cross-port raw MIDI cap, callback {callback}"),
            &expected,
            &out,
        );
    }
    assert_eq!(rig.telemetry.midi_dropped(), 0);
}

#[test]
fn a_full_queue_drops_the_newest_events_counts_them_and_keeps_the_oldest() {
    let config = pad_config(4);
    let mut rig = stereo_rig(config);
    let mut sender = rig.sender(0);
    let s0 = 1_000_000_000_u64;
    rig.clock.set(s0 - 1_000);
    for _ in 0..MIDI_QUEUE_EVENTS {
        sender.push_raw(&bytes_on(0, 60, 100));
    }
    assert_eq!(rig.telemetry.midi_accepted(), 1_024);
    assert_eq!(rig.telemetry.midi_dropped(), 0);
    sender.push_raw(&bytes_off(0, 60));
    for _ in 0..5 {
        sender.push_raw(&bytes_on(0, 62, 100));
    }
    assert_eq!(rig.telemetry.midi_accepted(), 1_024);
    assert_eq!(rig.telemetry.midi_dropped(), 6);

    let (_engine, mut processor) = live_processor(config);
    let mut output = Vec::new();
    let mut expected = Vec::new();
    for callback in 0..100_u64 {
        output.extend(rig.render(s0 + callback * 10_000_000, 480));
        let block: Vec<(usize, LiveEvent)> = if callback < 4 {
            (0..256).map(|_| (0, on(0, 60, 100))).collect()
        } else {
            Vec::new()
        };
        let mut chunk = vec![0.0; 480 * 2];
        processor.process_with(&mut chunk, &block);
        expected.extend(chunk);
    }
    assert_bits("the first 1024 events survive", &expected, &output);
    assert!(
        peak(&output[output.len() - 960..]) > 0.1,
        "the dropped note off left the note sounding"
    );
    assert_eq!(rig.telemetry.midi_accepted(), 1_024);
    assert_eq!(rig.telemetry.midi_dropped(), 6);
}

#[test]
fn pushing_into_a_full_queue_never_waits() {
    let mut rig = stereo_rig(pad_config(4));
    let mut sender = rig.sender(0);
    rig.clock.set(10);
    let (done, finished) = mpsc::channel();
    let pusher = thread::spawn(move || {
        for _ in 0..10_000 {
            sender.push_raw(&bytes_on(0, 60, 100));
        }
        done.send(()).unwrap();
        sender
    });
    finished
        .recv_timeout(Duration::from_secs(20))
        .expect("push_raw waited on a full queue");
    let mut sender = pusher.join().unwrap();
    assert_eq!(rig.telemetry.midi_accepted(), 1_024);
    assert_eq!(rig.telemetry.midi_dropped(), 10_000 - 1_024);
    assert!(!sender.all_notes_off());
    assert_eq!(rig.telemetry.midi_dropped(), 10_000 - 1_024 + 16);
}

#[test]
fn ports_are_taken_and_returned_by_slot_and_only_to_their_own_slot() {
    let mut rig = stereo_rig(pad_config(4));
    assert!(rig.ports.take_sender(MAX_MIDI_PORTS).is_none());
    assert!(rig.ports.take_sender(usize::MAX).is_none());
    let first = rig.ports.take_sender(0).unwrap();
    assert_eq!(first.slot(), 0);
    assert!(rig.ports.take_sender(0).is_none());
    let second = rig.ports.take_sender(1).unwrap();
    assert_eq!(second.slot(), 1);
    let first = rig.ports.return_sender(1, first).unwrap_err();
    assert_eq!(first.slot(), 0);
    let first = rig.ports.return_sender(MAX_MIDI_PORTS, first).unwrap_err();
    let mut first = {
        assert!(rig.ports.return_sender(0, first).is_ok());
        rig.ports.take_sender(0).unwrap()
    };
    let occupied = rig.ports.take_sender(2).unwrap();
    let again = rig.ports.return_sender(2, occupied);
    assert!(again.is_ok());
    let intruder = rig.ports.take_sender(3).unwrap();
    assert!(rig.ports.return_sender(2, intruder).is_err());
    let s0 = 1_000_000_000_u64;
    send_at(&rig.clock, &mut first, s0 - 10, &bytes_on(0, 60, 100));
    let out = rig.render(s0, 100);
    assert_bits(
        "a returned and retaken sender still feeds its queue",
        &live_render(pad_config(4), 100, &[(0, on(0, 60, 100))]),
        &out,
    );
    drop(second);
}

fn hold_notes_then_disconnect(disconnect: bool) -> (Vec<f32>, u64, bool) {
    let config = pad_config(8);
    let mut rig = stereo_rig(config);
    let mut sender = rig.sender(0);
    let s0 = 1_000_000_000_u64;
    for bytes in [
        bytes_on(0, 60, 100),
        bytes_on(1, 64, 90),
        bytes_pedal(1, 127),
        bytes_off(1, 64),
        bytes_on(15, 67, 80),
        bytes_pedal(0, 127),
    ] {
        send_at(&rig.clock, &mut sender, s0 - 10, &bytes);
    }
    let mut output = rig.render(s0, 480);
    let mut all_queued = true;
    if disconnect {
        rig.clock.set(s0 + 5_000_000);
        all_queued = sender.all_notes_off();
    }
    for callback in 1..400_u64 {
        output.extend(rig.render(s0 + callback * 10_000_000, 480));
    }
    (output, rig.telemetry.midi_accepted(), all_queued)
}

#[test]
fn the_disconnect_call_queues_all_notes_off_and_leaves_no_stuck_note() {
    let (held, held_accepted, _) = hold_notes_then_disconnect(false);
    assert_eq!(held_accepted, 6);
    let last_half_second = &held[held.len() - 48_000..];
    assert!(
        peak(last_half_second) > 0.1,
        "without the call the notes keep sounding"
    );
    let (released, accepted, all_queued) = hold_notes_then_disconnect(true);
    assert!(all_queued);
    assert_eq!(accepted, 6 + 16);
    assert!(peak(&released[..9_600]) > 0.01);
    assert!(
        is_silent(&released[released.len() - 48_000..]),
        "a voice outlived the disconnect"
    );
}

#[test]
fn the_disconnect_call_reaches_every_channel_and_lifts_the_pedals() {
    for channel in 0..16_u8 {
        let config = pad_config(4);
        let mut rig = stereo_rig(config);
        let mut sender = rig.sender(0);
        let s0 = 1_000_000_000_u64;
        send_at(&rig.clock, &mut sender, s0 - 10, &bytes_pedal(channel, 127));
        send_at(
            &rig.clock,
            &mut sender,
            s0 - 10,
            &bytes_on(channel, 60, 100),
        );
        send_at(&rig.clock, &mut sender, s0 - 10, &bytes_off(channel, 60));
        let mut output = rig.render(s0, 480);
        rig.clock.set(s0 + 1_000_000);
        assert!(sender.all_notes_off());
        for callback in 1..300_u64 {
            output.extend(rig.render(s0 + callback * 10_000_000, 480));
        }
        assert!(peak(&output) > 0.01, "channel {channel}");
        assert!(
            is_silent(&output[output.len() - 48_000..]),
            "channel {channel} kept a sustained voice"
        );
        send_at(
            &rig.clock,
            &mut sender,
            s0 + 4_000_000_000,
            &bytes_on(channel, 62, 100),
        );
        send_at(
            &rig.clock,
            &mut sender,
            s0 + 4_000_000_000,
            &bytes_off(channel, 62),
        );
        rig.render(s0 + 4_000_000_000, 480);
        let tail = rig.render(s0 + 4_010_000_000, 480);
        let expected = live_render(
            config,
            960,
            &[(479, on(channel, 62, 100)), (479, off(channel, 62))],
        );
        assert_bits(
            &format!("channel {channel} pedal is up"),
            &expected[960..],
            &tail,
        );
    }
}

#[test]
fn the_disconnect_call_reports_what_did_not_fit() {
    let mut rig = stereo_rig(pad_config(4));
    let mut sender = rig.sender(0);
    rig.clock.set(5);
    for _ in 0..(MIDI_QUEUE_EVENTS - 20) {
        sender.push_raw(&bytes_on(0, 60, 100));
    }
    assert!(sender.all_notes_off());
    assert_eq!(rig.telemetry.midi_accepted(), 1_024 - 4);
    assert!(!sender.all_notes_off());
    assert_eq!(rig.telemetry.midi_accepted(), 1_024);
    assert_eq!(rig.telemetry.midi_dropped(), 12);
}

#[test]
fn a_disconnect_that_finds_the_queue_full_still_silences_every_voice_after_the_backlog_has_played()
{
    let mut rig = stereo_rig(pad_config(8));
    let mut sender = rig.sender(0);
    let s0 = 1_000_000_000_u64;
    for bytes in [
        bytes_on(0, 60, 100),
        bytes_on(15, 67, 80),
        bytes_pedal(1, 127),
    ] {
        send_at(&rig.clock, &mut sender, s0 - 10, &bytes);
    }
    let mut output = rig.render(s0, 480);
    for _ in 0..MIDI_QUEUE_EVENTS {
        send_at(&rig.clock, &mut sender, s0 + 1_000, &bytes_on(2, 70, 100));
    }
    rig.clock.set(s0 + 5_000_000);
    assert!(!sender.all_notes_off());
    assert_eq!(rig.telemetry.midi_dropped(), 16);
    for callback in 1..400_u64 {
        output.extend(rig.render(s0 + callback * 10_000_000, 480));
    }
    assert!(peak(&output[..9_600]) > 0.01);
    assert!(
        is_silent(&output[output.len() - 48_000..]),
        "a voice outlived the disconnect"
    );
}

#[test]
fn ports_made_with_the_host_share_the_clock_and_telemetry_of_its_pump() {
    let clock = Arc::new(ManualClock::new(0));
    let (control, mut pump, mut ports) = host_with_midi(
        pluck_config(4),
        PumpConfig::new(DeviceFormat::F32, 2),
        RenderPlan::empty(),
        clock.clone(),
    )
    .unwrap();
    let mut sender = ports.take_sender(0).unwrap();
    send_at(&clock, &mut sender, 50_000_000, &bytes_on(0, 60, 100));
    assert_eq!(control.telemetry().midi_accepted(), 1);
    clock.set(10_000_000);
    let mut out = vec![0.0_f32; 960];
    pump.render(&mut out);
    assert!(is_silent(&out));
    clock.set(60_000_000);
    pump.render(&mut out);
    pump.render(&mut out);
    assert!(peak(&out) > 0.0);
}

#[test]
fn a_disconnect_that_fits_lets_the_voices_release_instead_of_cutting_them() {
    let mut rig = stereo_rig(pad_config(4));
    let mut sender = rig.sender(0);
    let s0 = 1_000_000_000_u64;
    send_at(&rig.clock, &mut sender, s0 - 10, &bytes_on(0, 60, 100));
    rig.render(s0, 480);
    rig.clock.set(s0 + 5_000_000);
    assert!(sender.all_notes_off());
    let released = rig.render(s0 + 10_000_000, 480);
    assert!(peak(&released[480..]) > 0.0);
}

fn format_scenario<T: DeviceSample>(
    format: DeviceFormat,
    channels: u16,
    stage_frames: usize,
    poison: T,
) -> Vec<T> {
    let pump_config = PumpConfig {
        stage_frames,
        ..PumpConfig::new(format, channels)
    };
    let mut rig = midi_rig(pluck_config(4), RenderPlan::empty(), pump_config);
    let mut sender = rig.sender(0);
    let s0 = 1_000_000_000_u64;
    for (time, bytes) in [
        (s0 + 2_500_000, bytes_on(0, 60, 100)),
        (s0 + 9_900_000, bytes_on(0, 64, 90)),
        (s0 + 14_000_000, bytes_off(0, 60)),
        (s0 + 29_999_999, bytes_pedal(0, 127)),
    ] {
        send_at(&rig.clock, &mut sender, time, &bytes);
    }
    let mut output = Vec::new();
    for callback in 0..4_u64 {
        rig.clock.set(s0 + callback * 10_000_000);
        let mut buffer = vec![poison; 480 * usize::from(channels)];
        rig.pump.render(&mut buffer);
        output.extend(buffer);
    }
    output
}

#[test]
fn staged_and_converted_pumps_place_events_on_the_same_frames_as_the_direct_stereo_pump() {
    let events = [
        (480 + 120, on(0, 60, 100)),
        (480 + 475, on(0, 64, 90)),
        (960 + 192, off(0, 60)),
        (1_440 + 479, pedal(0, true)),
    ];
    let direct = format_scenario(DeviceFormat::F32, 2, 4_096, 0.25_f32);
    assert_bits(
        "the direct path",
        &live_render(pluck_config(4), 1_920, &events),
        &direct,
    );
    let clamped = clamp_oracle(&direct);
    for stage in [1_usize, 7, 64, 100, 480, 1_000] {
        let mono = format_scenario(DeviceFormat::F32, 1, stage, 0.25_f32);
        assert_bits(
            &format!("mono, stage {stage}"),
            &map_f32(&clamped, 1),
            &mono,
        );
        let six = format_scenario(DeviceFormat::F32, 6, stage, 0.25_f32);
        assert_bits(
            &format!("six channels, stage {stage}"),
            &map_f32(&clamped, 6),
            &six,
        );
        let sixteen = format_scenario(DeviceFormat::I16, 2, stage, 4_321_i16);
        assert_eq!(
            sixteen,
            map_i16(&clamped, 2, 0),
            "i16 stereo, stage {stage}"
        );
        let wide = format_scenario(DeviceFormat::I32, 3, stage, 99_i32);
        assert_eq!(
            wide,
            map_i32(&clamped, 3),
            "i32 three channels, stage {stage}"
        );
    }
}

#[test]
fn a_faulted_pump_leaves_its_midi_queues_alone() {
    let mut rig = stereo_rig(pad_config(4));
    let mut sender = rig.sender(0);
    rig.clock.set(1_000);
    rig.pump.render(&mut [0_i16; 64]);
    assert_eq!(rig.telemetry.state(), HostState::Faulted);
    for _ in 0..1_100 {
        sender.push_raw(&bytes_on(0, 60, 100));
    }
    assert_eq!(rig.telemetry.midi_accepted(), 1_024);
    assert_eq!(rig.telemetry.midi_dropped(), 76);
    for callback in 0..10_u64 {
        let out = rig.render(2_000 + callback * 1_000, 64);
        assert!(is_silent(&out));
    }
    for _ in 0..100 {
        sender.push_raw(&bytes_on(0, 60, 100));
    }
    assert_eq!(rig.telemetry.midi_accepted(), 1_024);
    assert_eq!(rig.telemetry.midi_dropped(), 176);
}

#[test]
fn a_callback_shorter_than_one_frame_takes_no_event() {
    let config = pluck_config(4);
    let mut rig = stereo_rig(config);
    let mut sender = rig.sender(0);
    send_at(&rig.clock, &mut sender, 100, &bytes_on(0, 60, 100));
    rig.clock.set(5_000);
    let mut nothing = [0.7_f32];
    rig.pump.render(&mut nothing);
    assert_eq!(nothing, [0.0]);
    assert_eq!(rig.telemetry.callbacks(), 0);
    let out = rig.render(1_000_000_000, 480);
    assert_bits(
        "the event is still there",
        &live_render(config, 480, &[(0, on(0, 60, 100))]),
        &out,
    );
}

#[test]
fn a_pump_with_midi_attached_and_idle_is_the_pump_without_it() {
    let expected = reference(&scenario());
    let rig = midi_rig(
        common::config(),
        plan_one(),
        PumpConfig::new(DeviceFormat::F32, 2),
    );
    let MidiRig {
        mut engine,
        pump,
        ports,
        telemetry,
        clock,
    } = rig;
    let driver = SimDriver::start(pump, 2, common::RATE, 0.3333_f32, Some(clock), None);
    let mut stream = Vec::new();
    for phase in scenario() {
        apply(&mut engine, &phase.edits);
        stream.extend(driver.run(&host_common::cycle(&[481], phase.frames)).output);
    }
    assert_bits("idle midi", &expected.stream, &stream);
    assert_eq!(telemetry.midi_accepted(), 0);
    drop(driver.finish());
    drop(ports);
}

#[test]
fn a_pump_with_midi_reads_the_clock_twice_per_callback_whatever_the_queues_hold() {
    let config = pluck_config(4);
    let clock = Arc::new(ScriptedClock::new(vec![
        100, 200, 5_000_000, 5_000_010, 15_000_000, 15_000_010, 25_000_000, 25_000_010,
    ]));
    let (_engine, processor) = Engine::new(config, RenderPlan::empty()).unwrap();
    let pump = Pump::new(
        processor,
        config.sample_rate,
        PumpConfig::new(DeviceFormat::F32, 2),
        clock.clone(),
    )
    .unwrap();
    let (mut ports, consumers) = MidiPorts::new(clock.clone(), pump.telemetry());
    let mut pump = pump.with_midi(consumers);
    let mut sender = ports.take_sender(0).unwrap();
    sender.push_raw(&bytes_on(0, 60, 100));
    sender.push_raw(&bytes_off(0, 60));
    assert_eq!(clock.reads(), 2);
    let mut first = vec![0.0_f32; 480 * 2];
    pump.render(&mut first);
    assert_eq!(clock.reads(), 4);
    let mut second = vec![0.0_f32; 480 * 2];
    pump.render(&mut second);
    assert_eq!(clock.reads(), 6);
    pump.render(&mut second);
    assert_eq!(clock.reads(), 8);
    assert_bits(
        "both events at the first frame",
        &live_render(config, 480, &[(0, on(0, 60, 100)), (0, off(0, 60))]),
        &first,
    );
}
