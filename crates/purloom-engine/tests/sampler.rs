mod compile_common;
mod instrument_common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::fs;
use std::sync::Arc;

use compile_common::{bits, Studio, BUDGET};
use instrument_common::{add_notes, decode_float, note_clip, on_with, set_tempo};
use purloom_audio_io::{AssetFailure, AssetStore, OutputFormat};
use purloom_core::{
    open_project, save_atomic, save_suite, AssetId, Command, DeviceId, Error, ModuleKind, ParamKey,
    Project, TrackId, SUITE_KIND,
};
use purloom_devices::factory::DRUM_KIT_KIND;
use purloom_devices::{ModuleRegistry, SAMPLER_KIND, SAMPLE_SLOT};
use purloom_engine::{
    audible_errors, compile, compile_track, drum_kit, export_project, factory_def, host_pair,
    plan_expand, prepare_assets, Budget, Compiled, DeviceFormat, Diagnostic, DiagnosticKind,
    Engine, EngineConfig, ExportSettings, GraphDiag, ManualClock, PumpConfig, Subject,
    MAX_PLAN_BYTES,
};

const RATE: u32 = 48_000;
const KICK: [f32; 4] = [0.25, 0.5, -0.5, 0.125];
const SNARE: [f32; 6] = [-0.25, 0.125, 0.125, 0.25, -0.25, -0.125];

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

struct Kit {
    studio: Studio,
    rack: DeviceId,
    track: TrackId,
    assets: [AssetId; 2],
    pads: [DeviceId; 2],
}

fn slot() -> ParamKey {
    ParamKey::new(SAMPLE_SLOT).unwrap()
}

fn pad_devices(project: &Project, rack: DeviceId) -> [DeviceId; 2] {
    let kit = project.device(rack).unwrap().inner.as_ref().unwrap();
    std::array::from_fn(|pad| kit.nodes[pad].inner.as_ref().unwrap().nodes[0].id)
}

fn kit() -> Kit {
    let mut studio = Studio::new();
    set_tempo(&mut studio, 120_000, &[]);
    let track = studio.track();
    let kick = studio.float("kick.wav", &KICK, 1, RATE);
    let snare = studio.float("snare.wav", &SNARE, 2, RATE);
    let rack = DeviceId(studio.project.next_id());
    studio.run(Command::AddSuiteDevice {
        track,
        position: 0,
        kind: ModuleKind::new(SUITE_KIND).unwrap(),
        module_version: 1,
        params: Default::default(),
        inner: drum_kit(kick, snare).unwrap(),
    });
    let clip = note_clip(&mut studio, track, 0, 24);
    add_notes(
        &mut studio,
        clip,
        &[(4, 1, 36, 127), (8, 1, 37, 127), (12, 1, 38, 127)],
    );
    let pads = pad_devices(&studio.project, rack);
    Kit {
        studio,
        rack,
        track,
        assets: [kick, snare],
        pads,
    }
}

fn bounce(project: &Project, store: &mut AssetStore, rate: u32) -> (Vec<f32>, Vec<Diagnostic>) {
    let settings = ExportSettings {
        format: OutputFormat::Float32,
        ..ExportSettings::default()
    };
    let mut bytes = Vec::new();
    let report = export_project(
        project,
        store,
        &ModuleRegistry::builtin(),
        rate,
        &settings,
        &mut bytes,
    )
    .unwrap();
    (decode_float(&bytes), report.diagnostics)
}

fn build(project: &Project, store: &mut AssetStore, rate: u32) -> Compiled {
    prepare_assets(project, store, rate).unwrap();
    compile(project, store, &ModuleRegistry::builtin(), rate).unwrap()
}

fn at(samples: &[f32], frame: usize, len: usize) -> &[f32] {
    &samples[frame * 2..(frame + len) * 2]
}

fn binding(id: DeviceId, asset: Option<AssetId>) -> Command {
    Command::SetDeviceAsset {
        id,
        slot: slot(),
        asset,
    }
}

#[test]
fn a_factory_kit_routes_distinct_keys_to_mono_and_stereo_assets() {
    let kit = kit();
    let project = &kit.studio.project;
    let mut store = kit.studio.store(BUDGET);
    let (samples, diagnostics) = bounce(project, &mut store, RATE);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let kick = KICK.into_iter().flat_map(|x| [x, x]).collect::<Vec<_>>();
    assert_eq!(at(&samples, 99, 1), [0.0; 2]);
    assert_eq!(at(&samples, 100, 4), kick);
    assert_eq!(at(&samples, 200, 4), [0.0; 8]);
    assert_eq!(at(&samples, 300, 3), SNARE);

    let plan = build(project, &mut store, RATE).plan;
    let (mut control, mut callback) = Engine::new(EngineConfig::new(RATE), plan).unwrap();
    control.arm(Some(kit.track.0)).unwrap();
    control.play().unwrap();
    let mut live = [0.0; 64];
    callback.process_with(
        &mut live,
        &[
            on_with(2, 36, 127),
            on_with(12, 37, 127),
            on_with(22, 38, 127),
        ],
    );
    assert_eq!(at(&live, 2, 4), kick);
    assert_eq!(at(&live, 12, 4), [0.0; 8]);
    assert_eq!(at(&live, 22, 3), SNARE);
    assert_eq!(
        callback.graph_stats(kit.track.0).unwrap().max_active_voices,
        2
    );
}

#[test]
fn a_standalone_sampler_plays_the_selected_start_and_pitched_loop_after_expansion() {
    let mut studio = Studio::new();
    set_tempo(&mut studio, 120_000, &[]);
    let track = studio.track();
    let asset = studio.float("scale.wav", &[0.0, 0.125, 0.25, 0.375, 0.5], 1, RATE);
    let sampler = studio.device(
        track,
        SAMPLER_KIND,
        1,
        true,
        &[("start", 0.25), ("loop", 1.0)],
    );
    studio.run(binding(sampler, Some(asset)));
    let clip = note_clip(&mut studio, track, 0, 4);
    add_notes(&mut studio, clip, &[(1, 1, 72, 127)]);
    let mut store = studio.store(BUDGET);
    let (heard, diagnostics) = bounce(&studio.project, &mut store, RATE);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(
        at(&heard, 25, 3),
        [0.125, 0.125, 0.375, 0.375, 0.125, 0.125]
    );
    assert_eq!(at(&heard, 50, 2), [0.375, 0.375, 0.0, 0.0]);
    studio.run(plan_expand(&studio.project, sampler, &ModuleRegistry::builtin()).unwrap());
    assert_eq!(
        bounce(&studio.project, &mut store, RATE),
        (heard, Vec::new())
    );
}

#[test]
fn host_callbacks_match_float_export_with_rate_converted_samples() {
    let kit = kit();
    let project = &kit.studio.project;
    let mut store = kit.studio.store(BUDGET);
    for rate in [44_100, 48_000, 96_000] {
        let (offline, diagnostics) = bounce(project, &mut store, rate);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        let built = build(project, &mut store, rate);
        let config = PumpConfig {
            declick: false,
            ..PumpConfig::new(DeviceFormat::F32, 2)
        };
        let clock = Arc::new(ManualClock::new(0));
        let (mut control, mut pump) =
            host_pair(EngineConfig::new(rate), config, built.plan, clock).unwrap();
        control.play().unwrap();
        let mut realtime = vec![0.0_f32; offline.len()];
        let before = heap_events();
        for callback in realtime.chunks_mut(37 * 2) {
            pump.render(callback);
        }
        assert_eq!(heap_events(), before);
        assert!(offline.iter().any(|sample| *sample != 0.0));
        assert_eq!(bits(&realtime), bits(&offline), "rate {rate}");
    }
}

#[test]
fn replacement_undo_redo_duplicate_and_reopen_share_stable_asset_ids() {
    let Kit {
        mut studio,
        rack,
        track,
        pads,
        assets,
    } = kit();
    let mut store = studio.store(BUDGET);
    let original = bounce(&studio.project, &mut store, RATE).0;
    let next = studio.project.next_id();
    let unknown = AssetId(next + 100);
    assert!(
        matches!(studio.project.apply(binding(pads[0], Some(unknown))), Err(Error::MissingAsset(id)) if id == unknown)
    );
    assert_eq!(studio.project.next_id(), next);
    assert!(
        matches!(studio.project.apply(Command::RemoveAsset { id: assets[0] }), Err(Error::AssetInUse(id)) if id == assets[0])
    );

    let changes = studio
        .history
        .do_changes(&mut studio.project, binding(pads[0], Some(assets[1])))
        .unwrap();
    assert_eq!(changes.tracks.into_iter().collect::<Vec<_>>(), [track]);
    let swapped = bounce(&studio.project, &mut store, RATE).0;
    assert_eq!(at(&swapped, 100, 3), SNARE);
    assert_ne!(bits(&original), bits(&swapped));
    studio.history.undo(&mut studio.project).unwrap();
    assert_eq!(
        bits(&bounce(&studio.project, &mut store, RATE).0),
        bits(&original)
    );
    studio.history.redo(&mut studio.project).unwrap();
    let persisted = studio.dir.path().join("project.purloom");
    save_atomic(&studio.project, &persisted).unwrap();
    let text = fs::read_to_string(&persisted).unwrap();
    assert!(text.contains("\"version\": 3,\n  \"min_reader\": 3"));
    let reopened = open_project(&persisted).unwrap().project;
    assert_eq!(reopened, studio.project);
    assert_eq!(bits(&bounce(&reopened, &mut store, RATE).0), bits(&swapped));
    let mut definition = factory_def(DRUM_KIT_KIND, 1).unwrap().unwrap();
    let template_path = studio.dir.path().join("kit.purloom-suite");
    save_suite(&definition, &template_path).unwrap();
    definition.suite = drum_kit(assets[0], assets[1]).unwrap();
    assert!(save_suite(&definition, &template_path).is_err());

    let duplicate = DeviceId(studio.project.next_id());
    studio.run(Command::DuplicateDevice {
        id: rack,
        track,
        position: 1,
        with_lanes: false,
    });
    let copy = pad_devices(&studio.project, duplicate);
    assert_ne!(copy, pads);
    for id in copy {
        assert_eq!(
            studio.project.device(id).unwrap().assets.get(&slot()),
            Some(&assets[1])
        );
    }
    studio.run(binding(copy[0], None));
    assert_eq!(
        studio.project.device(pads[0]).unwrap().assets.get(&slot()),
        Some(&assets[1])
    );
}

#[test]
fn a_missing_or_modified_pad_is_local_even_with_cached_pcm() {
    let kit = kit();
    let project = &kit.studio.project;
    let mut store = kit.studio.store(BUDGET);
    let (original, diagnostics) = bounce(project, &mut store, RATE);
    assert!(diagnostics.is_empty());
    let path = kit.studio.dir.path().join("kick.wav");
    let good = fs::read(&path).unwrap();
    fs::remove_file(&path).unwrap();
    for failure in [AssetFailure::Missing, AssetFailure::Changed] {
        let (samples, diagnostics) = bounce(project, &mut store, RATE);
        let expected = Diagnostic::new(
            Subject::Device(kit.pads[0]),
            DiagnosticKind::SampleUnavailable {
                slot: SAMPLE_SLOT,
                asset: kit.assets[0],
                failure: failure.clone(),
            },
        );
        assert_eq!(diagnostics, [expected]);
        assert_eq!(audible_errors(project, &diagnostics).len(), 1);
        assert_eq!(at(&samples, 100, 4), [0.0; 8]);
        assert_eq!(at(&samples, 300, 3), at(&original, 300, 3));
        fs::write(&path, b"changed").unwrap();
    }
    fs::write(&path, good).unwrap();
    assert_eq!(bounce(project, &mut store, RATE), (original, Vec::new()));
}

#[test]
fn both_pads_and_their_voices_share_pcm_and_are_charged_by_the_graph_budget() {
    let Kit {
        mut studio,
        track,
        pads,
        assets,
        ..
    } = kit();
    studio.run(binding(pads[1], Some(assets[0])));
    let mut store = studio.store(BUDGET);
    let project = &studio.project;
    let built = build(project, &mut store, RATE);
    let pcm = store.get(&project.assets()[&assets[0]], RATE).unwrap();
    assert_eq!(store.resident_bytes(), KICK.len() as u64 * 4);
    assert_eq!(Arc::strong_count(&pcm), 2 + 2 * 8);
    let cost = built.costs[&track.0];
    let registry = ModuleRegistry::builtin();
    let mut budget = Budget::remaining(MAX_PLAN_BYTES - cost + 1);
    let refused = compile_track(project, &store, &registry, RATE, track, &mut budget).unwrap();
    assert!(refused.live.is_none());
    assert_eq!(
        refused.diagnostics[0].kind,
        DiagnosticKind::Graph(GraphDiag::TooLarge("project"))
    );
    assert_eq!(Arc::strong_count(&pcm), 2 + 2 * 8);
    drop(built);
    assert_eq!(Arc::strong_count(&pcm), 2);

    let one = ParamKey::new("voices").unwrap();
    studio.run(Command::SetDeviceParam {
        id: pads[0],
        key: one,
        value: 0.0,
    });
    let next = compile(&studio.project, &store, &registry, RATE).unwrap();
    assert!(next.costs[&track.0] < cost);
    assert_eq!(Arc::strong_count(&pcm), 2 + 8 + 1);
}

#[test]
fn adopting_a_replaced_sample_leaves_old_pcm_on_the_control_side() {
    let Kit {
        mut studio,
        pads,
        assets,
        ..
    } = kit();
    let mut store = studio.store(BUDGET);
    let plan = build(&studio.project, &mut store, RATE).plan;
    let (mut engine, mut callback) = Engine::new(EngineConfig::new(RATE), plan).unwrap();
    engine.play().unwrap();
    callback.process(&mut [0.0; 2 * 99]);
    studio.run(binding(pads[0], Some(assets[1])));
    let replacement = build(&studio.project, &mut store, RATE);
    let old_pcm = store
        .get(&studio.project.assets()[&assets[0]], RATE)
        .unwrap();
    drop(store);
    engine.swap_plan(replacement.plan).unwrap();
    let mut out = [0.0; 2 * 225];
    let before = heap_events();
    callback.process(&mut out);
    assert_eq!(heap_events(), before);
    assert_eq!(at(&out, 1, 3), SNARE);
    assert_eq!(Arc::strong_count(&old_pcm), 1 + 8);
    assert_eq!(engine.collect_retired(), 1);
    assert_eq!(Arc::strong_count(&old_pcm), 1);
}
