mod common;
mod host_common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Arc;
use std::thread;

use purloom_audio_io::Pcm;
use purloom_engine::{
    host_pair, preview_stream, DeviceFormat, DeviceSample, HostControl, ManualClock, PreviewPhase,
    Pump, PumpConfig, RenderPlan, PREVIEW_IN_FLIGHT,
};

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

fn rig_in(format: DeviceFormat, channels: u16) -> (HostControl, Pump) {
    let clock = Arc::new(ManualClock::new(0));
    host_pair(
        common::config(),
        PumpConfig::new(format, channels),
        RenderPlan::empty(),
        clock,
    )
    .unwrap()
}

fn rig() -> (HostControl, Pump) {
    rig_in(DeviceFormat::F32, 2)
}

fn level(value: f32, frames: usize) -> Arc<Pcm> {
    common::mono(&vec![value; frames])
}

struct Callbacks<T> {
    buffer: Vec<T>,
}

impl<T: DeviceSample + Default> Callbacks<T> {
    fn new(channels: usize) -> Self {
        Self {
            buffer: vec![T::default(); channels * 1_000],
        }
    }

    fn render(&mut self, pump: &mut Pump) -> usize {
        heap_events_during(|| pump.render(&mut self.buffer))
    }
}

fn whole_life_is_free<T: DeviceSample + Default>(format: DeviceFormat, channels: u16) {
    let (mut control, mut pump) = rig_in(format, channels);
    let mut callbacks = Callbacks::<T>::new(usize::from(channels));
    assert_eq!(callbacks.render(&mut pump), 0, "idle");

    control.preview_start(1, level(0.5, 20_000)).unwrap();
    assert_eq!(callbacks.render(&mut pump), 0, "start");
    assert_eq!(callbacks.render(&mut pump), 0, "steady");

    control.preview_start(2, level(0.25, 20_000)).unwrap();
    assert_eq!(callbacks.render(&mut pump), 0, "replacement ramp");
    assert_eq!(callbacks.render(&mut pump), 0, "replacement start");

    control.preview_stop(3);
    assert_eq!(callbacks.render(&mut pump), 0, "stop ramp");
    assert_eq!(callbacks.render(&mut pump), 0, "stopped");

    control.preview_start(4, level(0.5, 1_500)).unwrap();
    assert_eq!(callbacks.render(&mut pump), 0, "short start");
    assert_eq!(callbacks.render(&mut pump), 0, "end of file");
    assert_eq!(control.preview_phase(4), PreviewPhase::Ended);
    assert_eq!(callbacks.render(&mut pump), 0, "after the end");
}

#[test]
fn start_replace_stop_and_end_of_file_allocate_and_free_nothing_on_the_audio_thread() {
    whole_life_is_free::<f32>(DeviceFormat::F32, 2);
}

#[test]
fn the_staged_paths_allocate_and_free_nothing_either() {
    whole_life_is_free::<i16>(DeviceFormat::I16, 2);
    whole_life_is_free::<i16>(DeviceFormat::I16, 1);
    whole_life_is_free::<f32>(DeviceFormat::F32, 1);
}

#[test]
fn ramping_the_preview_gain_and_publishing_progress_make_no_heap_events() {
    let (mut control, mut pump) = rig_in(DeviceFormat::F32, 1);
    let mut callbacks = Callbacks::<f32>::new(1);
    control.preview_start(1, level(0.5, 4_000)).unwrap();
    assert_eq!(callbacks.render(&mut pump), 0);
    assert_eq!(control.preview_played_frames(1), Some(1_000));
    for (gain, played) in [(0.0, 2_000), (1.0, 3_000)] {
        control.set_preview_gain(gain);
        assert_eq!(callbacks.render(&mut pump), 0);
        assert_eq!(control.preview_played_frames(1), Some(played));
    }
    assert_eq!(callbacks.render(&mut pump), 0);
    assert_eq!(control.preview_played_frames(1), Some(4_000));
    assert_eq!(control.preview_phase(1), PreviewPhase::Ended);
}

#[test]
fn a_near_silent_first_frame_bypasses_the_fade_without_heap_events() {
    let (mut control, mut pump) = rig();
    let mut callbacks = Callbacks::<f32>::new(2);
    let mut samples = vec![0.5; 2_000];
    samples[0] = 1.0 / 8_192.0;
    control.preview_start(1, common::mono(&samples)).unwrap();
    assert_eq!(callbacks.render(&mut pump), 0);
    assert_eq!(callbacks.buffer[..4], [samples[0], samples[0], 0.5, 0.5]);
}

#[test]
fn a_full_queue_overtaken_by_stop_is_handed_back_without_a_free_on_the_audio_thread() {
    let (mut control, mut pump) = rig();
    let mut callbacks = Callbacks::<f32>::new(2);
    for request in 1..=PREVIEW_IN_FLIGHT as u64 {
        control.preview_start(request, level(0.5, 4_000)).unwrap();
    }
    control.preview_stop(PREVIEW_IN_FLIGHT as u64 + 1);
    assert_eq!(callbacks.render(&mut pump), 0);
    assert_eq!(control.previews_in_flight(), PREVIEW_IN_FLIGHT);
}

#[test]
fn the_control_thread_frees_the_audio_once_the_audio_thread_has_handed_it_back() {
    let (mut control, mut pump) = rig();
    let mut callbacks = Callbacks::<f32>::new(2);
    control.preview_start(1, level(0.5, 1_200)).unwrap();
    assert_eq!(callbacks.render(&mut pump), 0);
    assert_eq!(callbacks.render(&mut pump), 0);
    assert_eq!(control.preview_phase(1), PreviewPhase::Ended);
    let freed = heap_events_during(|| {
        control.poll();
    });
    assert!(freed >= 1, "{freed}");
    assert_eq!(control.previews_in_flight(), 0);
}

#[test]
fn closing_the_audio_side_with_a_voice_playing_does_not_free_the_audio() {
    let (mut control, mut pump) = rig();
    let pcm = level(0.5, 48_000);
    let weak = Arc::downgrade(&pcm);
    control.preview_start(1, pcm).unwrap();
    let mut callbacks = Callbacks::<f32>::new(2);
    callbacks.render(&mut pump);
    thread::spawn(move || drop(pump)).join().unwrap();
    assert!(weak.upgrade().is_some(), "the control side still holds it");
    drop(control);
    assert!(weak.upgrade().is_none());
}

#[test]
fn a_stop_or_replacement_over_a_drained_stream_ring_fades_out_without_heap_events() {
    for replace in [false, true] {
        let (mut control, mut pump) = rig();
        let (mut writer, stream) = preview_stream(1_200, 20_000, [0.5; 2]);
        assert_eq!(writer.write(std::iter::repeat_n([0.5; 2], 1_200)), 1_200);
        control.preview_start_stream(1, stream).unwrap();

        let mut callbacks = Callbacks::<f32>::new(2);
        assert_eq!(callbacks.render(&mut pump), 0, "steady");
        if replace {
            control.preview_start(2, level(0.25, 20_000)).unwrap();
        } else {
            control.preview_stop(2);
        }
        assert_eq!(callbacks.render(&mut pump), 0, "fade over the held frame");
        assert_eq!(writer.underrun_frames(), 280);
        let phase = if replace {
            PreviewPhase::Gone
        } else {
            PreviewPhase::Ended
        };
        assert_eq!(control.preview_phase(1), phase);
    }
}

#[test]
fn a_stream_whose_writer_has_gone_is_freed_only_when_control_collects() {
    for (total_frames, stop) in [(1_500_u64, false), (20_000, true), (20_000, false)] {
        let (mut control, mut pump) = rig();
        let (mut writer, stream) = preview_stream(1_500, total_frames, [0.5; 2]);
        assert_eq!(writer.write(std::iter::repeat_n([0.5; 2], 1_500)), 1_500);
        control.preview_start_stream(1, stream).unwrap();
        drop(writer);

        let mut callbacks = Callbacks::<f32>::new(2);
        assert_eq!(callbacks.render(&mut pump), 0);
        if stop {
            control.preview_stop(2);
        }
        assert_eq!(callbacks.render(&mut pump), 0);
        assert_eq!(control.preview_phase(1), PreviewPhase::Ended);
        let freed = heap_events_during(|| {
            control.poll();
        });
        assert!(
            freed >= 2,
            "the frame ring and its owner should be freed: {freed}"
        );
        assert_eq!(control.previews_in_flight(), 0);
    }
}

fn run_dry_at_the_tail_is_free<T: DeviceSample + Default>(
    format: DeviceFormat,
    channels: u16,
    written: usize,
) {
    let total = 1_112;
    let (mut control, mut pump) = rig_in(format, channels);
    let (mut writer, stream) = preview_stream(written, total, [0.5; 2]);
    assert_eq!(
        writer.write(std::iter::repeat_n([0.5; 2], written)),
        written
    );
    control.preview_start_stream(1, stream).unwrap();

    let mut callbacks = Callbacks::<T>::new(usize::from(channels));
    assert_eq!(callbacks.render(&mut pump), 0, "the buffered frames");
    assert_eq!(control.preview_phase(1), PreviewPhase::Playing);
    assert!(!control.preview_ran_dry(1));
    assert_eq!(callbacks.render(&mut pump), 0, "the tail that runs dry");
    assert_eq!(control.preview_phase(1), PreviewPhase::Ended);
    assert!(control.preview_ran_dry(1), "written {written}");
    assert_eq!(control.preview_played_frames(1), Some(total));
    assert_eq!(writer.underrun_frames(), total - written as u64);
    assert_eq!(callbacks.render(&mut pump), 0, "after the end");
}

#[test]
fn a_stream_that_runs_dry_at_its_last_frame_retires_without_heap_events() {
    for written in [1_000, 1_050] {
        run_dry_at_the_tail_is_free::<f32>(DeviceFormat::F32, 2, written);
        run_dry_at_the_tail_is_free::<i16>(DeviceFormat::I16, 2, written);
        run_dry_at_the_tail_is_free::<i16>(DeviceFormat::I16, 1, written);
        run_dry_at_the_tail_is_free::<f32>(DeviceFormat::F32, 1, written);
    }
}

fn empty_ring_then_stop_or_replace_is_free<T: DeviceSample + Default>(
    format: DeviceFormat,
    channels: u16,
    replace: bool,
) {
    let (mut control, mut pump) = rig_in(format, channels);
    let (mut writer, stream) = preview_stream(1_000, 20_000, [0.5; 2]);
    assert_eq!(writer.write(std::iter::repeat_n([0.5; 2], 1_000)), 1_000);
    control.preview_start_stream(1, stream).unwrap();

    let mut callbacks = Callbacks::<T>::new(usize::from(channels));
    assert_eq!(callbacks.render(&mut pump), 0, "the whole ring is played");
    assert_eq!(writer.buffered_frames(), 0);
    if replace {
        control.preview_start(2, level(0.25, 20_000)).unwrap();
    } else {
        control.preview_stop(2);
    }
    assert_eq!(callbacks.render(&mut pump), 0, "the fade on the held frame");
    assert_eq!(writer.underrun_frames(), 480);
    let phase = if replace {
        PreviewPhase::Gone
    } else {
        PreviewPhase::Ended
    };
    assert_eq!(control.preview_phase(1), phase);
    assert!(!control.preview_ran_dry(1));
    assert_eq!(callbacks.render(&mut pump), 0, "after the fade");
}

#[test]
fn a_stop_or_replacement_that_meets_an_already_empty_ring_makes_no_heap_events() {
    for replace in [false, true] {
        empty_ring_then_stop_or_replace_is_free::<f32>(DeviceFormat::F32, 2, replace);
        empty_ring_then_stop_or_replace_is_free::<i16>(DeviceFormat::I16, 2, replace);
        empty_ring_then_stop_or_replace_is_free::<i16>(DeviceFormat::I16, 1, replace);
        empty_ring_then_stop_or_replace_is_free::<f32>(DeviceFormat::F32, 1, replace);
    }
}
