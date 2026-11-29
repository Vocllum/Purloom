use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::time::Duration;

use purloom_engine::{
    HostedPluginSlot, PluginDescriptor, PluginFormat, PluginId, SupervisorConfig, WorkerPluginSpec,
    WorkerSupervisorBackend,
};

struct CountingAlloc;

static TRACKED_TID: AtomicU32 = AtomicU32::new(0);
static ALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);
static DEALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);

#[cfg(windows)]
extern "system" {
    fn GetCurrentThreadId() -> u32;
}

#[cfg(windows)]
fn current_tid() -> u32 {
    unsafe { GetCurrentThreadId() }
}

#[cfg(not(windows))]
fn current_tid() -> u32 {
    1
}

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let tracked = TRACKED_TID.load(Ordering::Relaxed);
        if tracked != 0 && current_tid() == tracked {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        let tracked = TRACKED_TID.load(Ordering::Relaxed);
        if tracked != 0 && current_tid() == tracked {
            DEALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        }
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[test]
fn worker_bridge_hosted_plugin_slot_performs_zero_rt_heap_allocations() {
    let mut cfg = SupervisorConfig::default().with_process_timeout(Duration::from_millis(80));
    cfg.worker_binary = Some(purloom_engine::resolve_worker_binary(None).unwrap());
    let mut backend = WorkerSupervisorBackend::new(cfg)
        .with_spec_override("rt.worker.gain", WorkerPluginSpec::Gain(0.5));
    let desc = PluginDescriptor {
        id: PluginId(901),
        stable_id: "rt.worker.gain".to_owned(),
        name: "RtGain".to_owned(),
        vendor: "PurloomTest".to_owned(),
        version: "1.0.0".to_owned(),
        format: PluginFormat::Clap,
        path: std::path::PathBuf::from("rt-gain.clap"),
        audio_inputs: 2,
        audio_outputs: 2,
        supports_note_input: false,
        supports_param_mod: false,
        has_gui: false,
        default_latency_frames: 0,
    };

    let mut slot = HostedPluginSlot::instantiate(9, 1, 1, &mut backend, desc, 48_000, 64).unwrap();
    let mut left = [0.5_f32; 64];
    let mut right = [0.25_f32; 64];

    // Warm up one call outside counting window.
    let _ = slot.process_stereo(&mut left, &mut right);

    ALLOC_COUNT.store(0, Ordering::SeqCst);
    DEALLOC_COUNT.store(0, Ordering::SeqCst);
    TRACKED_TID.store(current_tid(), Ordering::SeqCst);

    for _ in 0..200 {
        left.fill(0.5);
        right.fill(0.25);
        let _ = slot.process_stereo(&mut left, &mut right);
    }

    TRACKED_TID.store(0, Ordering::SeqCst);
    assert_eq!(ALLOC_COUNT.load(Ordering::SeqCst), 0);
    assert_eq!(DEALLOC_COUNT.load(Ordering::SeqCst), 0);
}
