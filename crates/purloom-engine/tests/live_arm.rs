mod compile_common;
mod instrument_common;

use std::alloc::{GlobalAlloc, Layout, System};

use compile_common::Studio;
use instrument_common::{
    add_lane, add_notes, bits, compiled, hand_synth, lane_point, note_clip, off, on, param, run,
    silent, start, studio_with, unit, Script, RATE,
};
use purloom_core::Target;
use purloom_engine::{Engine, EngineConfig, LiveEvent, RenderPlan, LIVE_NOTE_BIT};

struct CountingAllocator;

#[cfg(windows)]
extern "system" {
    fn GetCurrentThreadId() -> u32;
}

#[inline]
fn current_tid() -> u32 {
    #[cfg(windows)]
    {
        // SAFETY: Win32 GetCurrentThreadId reads the TEB directly with zero allocations or TLS init.
        unsafe { GetCurrentThreadId() }
    }
    #[cfg(not(windows))]
    {
        1
    }
}

const MAX_TRACKED_THREADS: usize = 512;
static THREAD_TIDS: [std::sync::atomic::AtomicU32; MAX_TRACKED_THREADS] =
    [const { std::sync::atomic::AtomicU32::new(0) }; MAX_TRACKED_THREADS];
static THREAD_COUNTS: [std::sync::atomic::AtomicUsize; MAX_TRACKED_THREADS] =
    [const { std::sync::atomic::AtomicUsize::new(0) }; MAX_TRACKED_THREADS];

#[inline]
fn thread_slot() -> Option<&'static std::sync::atomic::AtomicUsize> {
    let tid = current_tid();
    let start = (tid as usize).wrapping_mul(2_654_435_761) & (MAX_TRACKED_THREADS - 1);
    for step in 0..MAX_TRACKED_THREADS {
        let idx = (start + step) & (MAX_TRACKED_THREADS - 1);
        let owner = THREAD_TIDS[idx].load(std::sync::atomic::Ordering::Relaxed);
        if owner == tid {
            return Some(&THREAD_COUNTS[idx]);
        }
        if owner == 0
            && THREAD_TIDS[idx]
                .compare_exchange(
                    0,
                    tid,
                    std::sync::atomic::Ordering::Relaxed,
                    std::sync::atomic::Ordering::Relaxed,
                )
                .is_ok()
        {
            return Some(&THREAD_COUNTS[idx]);
        }
    }
    None
}

#[inline]
fn record_heap_event() {
    if let Some(slot) = thread_slot() {
        slot.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

#[inline]
fn heap_events() -> usize {
    thread_slot().map_or(0, |slot| slot.load(std::sync::atomic::Ordering::Relaxed))
}

// SAFETY: allocation and deallocation forward unchanged to System after counting the call.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        record_heap_event();
        // SAFETY: the caller upholds `GlobalAlloc::alloc`'s contract, which `System` shares.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        record_heap_event();
        // SAFETY: every pointer this allocator hands out comes from `System` with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

fn heap_events_during(work: impl FnOnce()) -> usize {
    let before = heap_events();
    work();
    heap_events() - before
}

#[test]
fn live_notes_play_the_armed_instrument_and_only_that_one() {
    let (both, tracks) = studio_with(&[0.0, 1.0]);
    let script: Script = vec![on(100, 60), on(3_000, 67), off(20_000, 60), off(30_000, 67)];
    let mut heard = Vec::new();
    for (index, track) in tracks.iter().enumerate() {
        let (alone, only) = studio_with(&[[0.0, 1.0][index]]);
        let (mut reference, mut processor) = start(&alone);
        reference.arm(Some(only[0].0)).unwrap();
        reference.play().unwrap();
        let expected = run(&mut processor, 60_000, &script);
        let (mut engine, mut processor) = start(&both);
        engine.arm(Some(track.0)).unwrap();
        engine.play().unwrap();
        let output = run(&mut processor, 60_000, &script);
        assert_eq!(bits(&output), bits(&expected), "track {index}");
        assert!(!silent(&output));
        heard.push(output);
    }
    assert_ne!(bits(&heard[0]), bits(&heard[1]));
}

#[test]
fn nothing_armed_or_a_bus_without_a_graph_keeps_the_demo_voices() {
    let (mut both, tracks) = studio_with(&[0.0, 1.0]);
    let plain = both.track();
    let script: Script = vec![on(100, 60), off(9_000, 60), on(9_500, 72)];
    let (mut engine, mut processor) = start(&both);
    engine.play().unwrap();
    let unarmed = run(&mut processor, 30_000, &script);
    let (_, mut demo) = Engine::new(EngineConfig::new(RATE), RenderPlan::empty()).unwrap();
    let expected = run(&mut demo, 30_000, &script);
    assert_eq!(bits(&unarmed), bits(&expected));
    assert!(!silent(&unarmed));
    for target in [Some(plain.0), Some(999_999), Some(tracks[0].0 + 1_000)] {
        let (mut engine, mut processor) = start(&both);
        engine.arm(target).unwrap();
        engine.play().unwrap();
        assert_eq!(bits(&run(&mut processor, 30_000, &script)), bits(&expected));
    }
}

#[test]
fn switching_or_disarming_releases_the_old_instrument() {
    let (both, tracks) = studio_with(&[0.0, 1.0]);
    let (mut engine, mut processor) = start(&both);
    engine.arm(Some(tracks[0].0)).unwrap();
    engine.play().unwrap();
    let held = run(&mut processor, 12_000, &vec![on(0, 60)]);
    assert!(!silent(&held[20_000..]));
    let still = run(&mut processor, 48_000, &Vec::new());
    assert!(!silent(&still[90_000..]));
    engine.arm(Some(tracks[0].0)).unwrap();
    let again = run(&mut processor, 4_800, &Vec::new());
    assert!(!silent(&again[6_000..]));
    engine.arm(Some(tracks[1].0)).unwrap();
    let released = run(&mut processor, 48_000, &Vec::new());
    assert!(!silent(&released[..2_000]));
    assert!(silent(&released[60_000..]));
    let stats = processor.graph_stats(tracks[0].0).unwrap();
    assert_eq!(stats.dropped_events, 0);
    let second = run(&mut processor, 12_000, &vec![on(0, 64)]);
    assert!(!silent(&second[2 * 6_000..]));
    engine.arm(None).unwrap();
    let disarmed = run(&mut processor, 96_000, &Vec::new());
    assert!(!silent(&disarmed[..2_000]));
    assert!(silent(&disarmed[2 * 60_000..]));
    let demo = run(&mut processor, 12_000, &vec![on(0, 64)]);
    assert!(!silent(&demo[..2_000]));
}

#[test]
fn a_live_note_equals_the_same_note_in_a_clip_on_the_same_grid_frame() {
    let build = |clip: bool| {
        let (mut studio, tracks) = studio_with(&[0.0]);
        if clip {
            let id = note_clip(&mut studio, tracks[0], 0, 3_840);
            let gates = [
                (960, 960, 60, 100),
                (1_920, 960, 64, 100),
                (1_920, 1_920, 67, 100),
            ];
            add_notes(&mut studio, id, &gates);
        }
        (studio, tracks[0])
    };
    let (with_clip, _) = build(true);
    let (mut engine, mut processor) = start(&with_clip);
    engine.play().unwrap();
    let expected = run(&mut processor, 120_000, &Vec::new());
    assert!(!silent(&expected));
    let (live, track) = build(false);
    let (mut engine, mut processor) = start(&live);
    engine.arm(Some(track.0)).unwrap();
    engine.play().unwrap();
    let script: Script = vec![
        on(24_000, 60),
        off(48_000, 60),
        on(48_000, 64),
        on(48_000, 67),
        off(72_000, 64),
        off(96_000, 67),
    ];
    let output = run(&mut processor, 120_000, &script);
    assert_eq!(bits(&output), bits(&expected));
}

#[test]
fn live_note_ids_never_collide_with_clip_note_ids() {
    let build = || {
        let (mut studio, tracks) = studio_with(&[0.0]);
        let id = note_clip(&mut studio, tracks[0], 0, 3_840);
        let ids = add_notes(&mut studio, id, &[(0, 3_840, 60, 100)]);
        (studio, tracks[0], ids[0].0)
    };
    assert_eq!(LIVE_NOTE_BIT, 1 << 63);
    let (studio, track, clip_note) = build();
    let mut script: Script = Vec::new();
    for count in 1..clip_note {
        let pitch = 100 + (count % 20) as u8;
        script.push(on(10 * count as usize, pitch));
        script.push(off(10 * count as usize + 5, pitch));
    }
    let quiet = {
        let (mut engine, mut processor) = start(&studio);
        engine.arm(Some(track.0)).unwrap();
        engine.play().unwrap();
        run(&mut processor, 30_000, &script)
    };
    script.push(on(10_000, 72));
    let (mut engine, mut processor) = start(&studio);
    engine.arm(Some(track.0)).unwrap();
    engine.play().unwrap();
    let loud = run(&mut processor, 30_000, &script);
    assert_ne!(bits(&loud[20_000..]), bits(&quiet[20_000..]));
    assert_eq!(bits(&loud[..20_000]), bits(&quiet[..20_000]));
}

#[test]
fn a_flood_of_live_events_is_counted_and_never_panics() {
    let (studio, tracks) = studio_with(&[0.0]);
    let (mut engine, mut processor) = start(&studio);
    engine.arm(Some(tracks[0].0)).unwrap();
    engine.play().unwrap();
    let mut script: Script = Vec::new();
    for count in 0..3_000_usize {
        let event = LiveEvent::NoteOn {
            channel: (count % 16) as u8,
            pitch: (count % 128) as u8,
            velocity: 127,
        };
        script.push((0, event));
    }
    script.push((1_000, LiveEvent::AllNotesOff { channel: 0 }));
    let out = run(&mut processor, 4_096, &script);
    assert!(out.iter().all(|sample| sample.is_finite()));
    let stats = processor.graph_stats(tracks[0].0).unwrap();
    assert!(stats.dropped_events > 2_000, "{stats:?}");
    let again = run(&mut processor, 48_000, &Vec::new());
    assert!(silent(&again[60_000..]));
}

#[test]
fn processing_notes_lanes_and_live_events_allocates_nothing() {
    let (mut studio, tracks) = studio_with(&[0.0]);
    let track = tracks[0];
    let clip = note_clip(&mut studio, track, 0, 3_840);
    add_notes(
        &mut studio,
        clip,
        &[(0, 960, 60, 100), (480, 960, 64, 90), (960, 1_920, 67, 80)],
    );
    let osc = studio
        .project
        .device(studio.project.tracks()[0].devices[0].id)
        .unwrap();
    let osc = osc.inner.as_ref().unwrap().nodes[1].id;
    let tune = unit("purloom.osc", "tune", 7.0);
    add_lane(
        &mut studio,
        param(osc, "tune"),
        vec![lane_point(0, 0.2, false), lane_point(1_920, tune, false)],
    );
    add_lane(
        &mut studio,
        Target::Gain(track),
        vec![lane_point(0, 0.3, false), lane_point(3_840, 1.0, false)],
    );
    add_lane(
        &mut studio,
        Target::Pan(track),
        vec![lane_point(0, -1.0, false), lane_point(3_840, 1.0, true)],
    );
    let (mut engine, mut processor) = start(&studio);
    engine.arm(Some(track.0)).unwrap();
    engine.play().unwrap();
    let mut out = vec![0.0; 2 * 4_096];
    processor.process(&mut out);
    let script: Script = vec![
        on(10, 72),
        on(900, 76),
        off(2_000, 72),
        (
            3_000,
            LiveEvent::Sustain {
                channel: 0,
                down: true,
            },
        ),
        off(3_500, 76),
    ];
    let flood: Script = (0..700)
        .map(|count| on(count % 64, (count % 100) as u8))
        .collect();
    let events = heap_events_during(|| {
        for _ in 0..8 {
            processor.process_with(&mut out, &script);
            processor.process_with(&mut out, &flood);
            processor.process(&mut out);
        }
    });
    assert_eq!(events, 0);
    engine.arm(None).unwrap();
    engine.seek(10_000).unwrap();
    engine.set_loop(Some(1_000..40_000)).unwrap();
    let events = heap_events_during(|| {
        for _ in 0..40 {
            processor.process_with(&mut out, &script);
        }
    });
    assert_eq!(events, 0);
}

#[test]
fn the_allocation_counter_sees_a_heap_use() {
    assert!(heap_events_during(|| drop(std::hint::black_box(vec![0_u8; 64]))) > 0);
}

#[test]
fn midi_through_the_pump_reaches_the_bus_armed_by_the_host_control() {
    use std::sync::Arc;

    use purloom_engine::{host_with_midi, DeviceFormat, ManualClock, PumpConfig};

    let (studio, tracks) = studio_with(&[0.0]);
    let clock = Arc::new(ManualClock::new(0));
    let config = PumpConfig {
        declick: false,
        ..PumpConfig::new(DeviceFormat::F32, 2)
    };
    let plan = compiled(&studio, RATE).plan;
    let (mut control, mut pump, mut ports) =
        host_with_midi(EngineConfig::new(RATE), config, plan, clock.clone()).unwrap();
    control.arm(Some(tracks[0].0)).unwrap();
    let mut sender = ports.take_sender(0).unwrap();
    let origin = 1_000_000_000_u64;
    clock.set(origin - 1_000);
    sender.push_raw(&[0x90, 60, 100]);
    let mut heard = Vec::new();
    for callback in 0..30_u64 {
        clock.set(origin + callback * 10_000_000);
        let mut block = vec![0.0_f32; 480 * 2];
        pump.render(&mut block);
        heard.extend_from_slice(&block);
    }
    let (mut engine, mut reference) = start(&studio);
    engine.arm(Some(tracks[0].0)).unwrap();
    let mut expected = Vec::new();
    for callback in 0..30 {
        let script: Script = if callback == 0 {
            vec![on(0, 60)]
        } else {
            Vec::new()
        };
        expected.extend(run(&mut reference, 480, &script));
    }
    assert!(!silent(&heard));
    assert_eq!(bits(&heard), bits(&expected));
}

#[test]
fn the_pedal_holds_a_live_note_and_all_sound_off_silences_it() {
    let (studio, tracks) = studio_with(&[0.0]);
    let pedal = |down| LiveEvent::Sustain { channel: 0, down };
    let (mut engine, mut processor) = start(&studio);
    engine.arm(Some(tracks[0].0)).unwrap();
    engine.play().unwrap();
    let held = run(
        &mut processor,
        96_000,
        &vec![on(0, 60), (100, pedal(true)), off(2_000, 60)],
    );
    assert!(!silent(&held[150_000..]));
    let freed = run(&mut processor, 48_000, &vec![(0, pedal(false))]);
    assert!(!silent(&freed[..2_000]));
    assert!(silent(&freed[60_000..]));
    run(&mut processor, 4_800, &vec![on(0, 64), on(0, 67)]);
    let cut = run(&mut processor, 4_800, &vec![(0, LiveEvent::AllSoundOff)]);
    assert!(silent(&cut[2 * 200..]));
}

#[test]
fn a_flood_of_notes_in_one_call_never_loses_a_note_off() {
    let mut studio = Studio::new();
    let track = studio.track();
    hand_synth(&mut studio, track, 8.0, 0.0, true);
    let clip = note_clip(&mut studio, track, 0, 3_840);
    let notes: Vec<instrument_common::Gate> =
        (0..300).map(|n| (960, 1, (n % 128) as u8, 100)).collect();
    add_notes(&mut studio, clip, &notes);
    let (mut engine, mut processor) = start(&studio);
    engine.play().unwrap();
    let out = run(&mut processor, 3 * RATE as usize, &Vec::new());
    assert!(out.iter().all(|sample| sample.is_finite()));
    assert!(silent(&out[2 * 2 * RATE as usize..]));
    let stats = processor.graph_stats(track.0).unwrap();
    assert!(stats.dropped_events >= 88, "{stats:?}");
}

#[test]
fn a_stopped_engine_does_not_read_the_clip_notes_under_the_playhead() {
    let (mut studio, tracks) = studio_with(&[0.0]);
    let id = note_clip(&mut studio, tracks[0], 0, 3_840);
    add_notes(&mut studio, id, &[(0, 1_920, 60, 100)]);
    let (_engine, mut processor) = start(&studio);
    assert!(silent(&run(&mut processor, 24_000, &Vec::new())));
}

#[test]
fn live_notes_sound_while_stopped_and_the_clip_beside_them_stays_silent() {
    let played = |clip: bool| {
        let (mut studio, tracks) = studio_with(&[0.0]);
        if clip {
            let id = note_clip(&mut studio, tracks[0], 0, 3_840);
            add_notes(&mut studio, id, &[(0, 1_920, 60, 100)]);
        }
        let (mut engine, mut processor) = start(&studio);
        engine.arm(Some(tracks[0].0)).unwrap();
        run(&mut processor, 24_000, &vec![on(0, 60)])
    };
    let (with, without) = (played(true), played(false));
    assert!(!silent(&without));
    assert_eq!(bits(&with), bits(&without));
}

#[test]
fn arming_the_armed_bus_again_leaves_its_notes_sounding() {
    let played = |again: bool| {
        let (studio, tracks) = studio_with(&[0.0]);
        let (mut engine, mut processor) = start(&studio);
        engine.arm(Some(tracks[0].0)).unwrap();
        engine.play().unwrap();
        let mut out = run(&mut processor, 6_000, &vec![on(0, 60)]);
        if again {
            engine.arm(Some(tracks[0].0)).unwrap();
        }
        out.extend(run(&mut processor, 30_000, &Vec::new()));
        out
    };
    let held = played(false);
    assert!(!silent(&held[40_000..]));
    assert_eq!(bits(&played(true)), bits(&held));
}

#[test]
fn a_repeated_live_key_ends_the_old_note_like_two_clip_notes_in_a_row() {
    let (mut studio, tracks) = studio_with(&[0.0]);
    let id = note_clip(&mut studio, tracks[0], 0, 3_840);
    add_notes(&mut studio, id, &[(0, 400, 60, 100), (400, 400, 60, 100)]);
    let (mut engine, mut processor) = start(&studio);
    engine.play().unwrap();
    let expected = run(&mut processor, 60_000, &Vec::new());
    assert!(!silent(&expected));
    let (live, tracks) = studio_with(&[0.0]);
    let (mut engine, mut processor) = start(&live);
    engine.arm(Some(tracks[0].0)).unwrap();
    engine.play().unwrap();
    let script: Script = vec![on(0, 60), on(10_000, 60), off(20_000, 60)];
    let output = run(&mut processor, 60_000, &script);
    assert_eq!(bits(&output), bits(&expected));
}

#[test]
fn a_gain_lane_follows_the_frozen_playhead_while_the_engine_is_stopped() {
    let played = |lane: bool| {
        let (mut studio, tracks) = studio_with(&[0.0]);
        if lane {
            let ramp = vec![lane_point(0, 0.0, false), lane_point(3_840, 1.0, false)];
            add_lane(&mut studio, Target::Gain(tracks[0]), ramp);
        } else {
            studio.mix(tracks[0], 0.5, 0.0, false, false);
        }
        let (mut engine, mut processor) = start(&studio);
        engine.arm(Some(tracks[0].0)).unwrap();
        engine.seek(48_000).unwrap();
        run(&mut processor, 12_000, &vec![on(0, 60)])
    };
    let (ramp, fixed) = (played(true), played(false));
    assert!(!silent(&ramp));
    assert_eq!(bits(&ramp), bits(&fixed));
}

#[test]
fn live_events_outside_the_midi_ranges_do_nothing_on_an_armed_bus() {
    let (studio, tracks) = studio_with(&[0.0]);
    let (mut engine, mut processor) = start(&studio);
    engine.arm(Some(tracks[0].0)).unwrap();
    engine.play().unwrap();
    let note = |channel, pitch| LiveEvent::NoteOn {
        channel,
        pitch,
        velocity: 100,
    };
    let hostile: Script = vec![
        (0, note(16, 60)),
        (0, note(255, 60)),
        (0, note(0, 128)),
        (0, note(15, 128)),
        (0, note(0, 255)),
        (
            0,
            LiveEvent::NoteOff {
                channel: 16,
                pitch: 60,
            },
        ),
    ];
    assert!(silent(&run(&mut processor, 6_000, &hostile)));
    let live = run(&mut processor, 6_000, &vec![on(0, 60)]);
    assert!(!silent(&live[2 * 2_000..]));
}

#[test]
fn a_flood_of_note_ons_leaves_room_for_the_note_offs_of_the_notes_that_sound() {
    let (studio, tracks) = studio_with(&[0.0]);
    let (mut engine, mut processor) = start(&studio);
    engine.arm(Some(tracks[0].0)).unwrap();
    engine.play().unwrap();
    let key = |n: u16| ((n / 128) as u8, (n % 128) as u8);
    let mut script: Script = (0..460)
        .map(|n| {
            let (channel, pitch) = key(n);
            let velocity = 100;
            let event = LiveEvent::NoteOn {
                channel,
                pitch,
                velocity,
            };
            (0, event)
        })
        .collect();
    script.extend((192..256).map(|n| {
        let (channel, pitch) = key(n);
        (0, LiveEvent::NoteOff { channel, pitch })
    }));
    let out = run(&mut processor, 12_000, &script);
    assert!(out.iter().all(|sample| sample.is_finite()));
    assert!(silent(&out[2 * 2_000..]));
}
