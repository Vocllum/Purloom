use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use purloom_audio_io::{AssetStore, DEFAULT_BUDGET_BYTES};
use purloom_core::{
    Command, DeviceId, End, History, ModuleKind, ParamKey, PortDir, PortDomain, Project, SendSpec,
    SendTap, Suite, SuiteInit, SuitePort, TrackId, TrackKind, SUITE_KIND,
};
use purloom_devices::{
    Caps, Dir, Domain, Io, ModuleDef, ModuleDescription, ModuleRegistry, ModuleRuntime,
    ParameterSet, PortDesc, ScopeCap, Unit,
};
use purloom_engine::{compile, Engine, EngineConfig, ModuleRegistry as EngineRegistry, RenderPlan};

struct AtomicCountingAllocator;

static TRACK_ALLOCS: AtomicBool = AtomicBool::new(false);
static ALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);

#[global_allocator]
static GLOBAL: AtomicCountingAllocator = AtomicCountingAllocator;

// SAFETY: Delegates directly to `System` after updating pure atomic test counters.
unsafe impl GlobalAlloc for AtomicCountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if TRACK_ALLOCS.load(Ordering::Relaxed) {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        }
        // SAFETY: Caller upholds `GlobalAlloc::alloc` preconditions for `layout`.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: Caller upholds `GlobalAlloc::dealloc` preconditions for `ptr` and `layout`.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if TRACK_ALLOCS.load(Ordering::Relaxed) {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        }
        // SAFETY: Caller upholds `GlobalAlloc::alloc_zeroed` preconditions for `layout`.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if TRACK_ALLOCS.load(Ordering::Relaxed) {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        }
        // SAFETY: Caller upholds `GlobalAlloc::realloc` preconditions.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

const RATE: u32 = 48_000;

struct FixedDelay(usize, usize, Vec<f32>, Vec<f32>);

impl FixedDelay {
    fn new(delay: usize) -> Self {
        let cap = delay.max(1);
        Self(delay, 0, vec![0.0; cap], vec![0.0; cap])
    }
}

impl ModuleRuntime for FixedDelay {
    fn process(&mut self, io: &mut Io<'_>) {
        let frames = io.frames();
        let in_l = io.audio_in(0, 0);
        let in_r = io.audio_in(0, 1);
        let [out_l, out_r] = io.stereo_out(1);
        for i in 0..frames {
            let xl = in_l.get(i).copied().unwrap_or(0.0);
            let xr = in_r.get(i).copied().unwrap_or(xl);
            let dl = self.2[self.1];
            let dr = self.3[self.1];
            self.2[self.1] = xl;
            self.3[self.1] = xr;
            self.1 = (self.1 + 1) % self.0.max(1);
            if let Some(o) = out_l.get_mut(i) {
                *o = dl;
            }
            if let Some(o) = out_r.get_mut(i) {
                *o = dr;
            }
        }
    }

    fn reset(&mut self) {
        self.2.fill(0.0);
        self.3.fill(0.0);
        self.1 = 0;
    }

    fn latency_samples(&self) -> u32 {
        self.0 as u32
    }

    fn adopt(&mut self, previous: &mut dyn ModuleRuntime) -> bool {
        let Some(prev) = previous.as_any_mut().downcast_mut::<Self>() else {
            return false;
        };
        if self.0 != prev.0 {
            return false;
        }
        std::mem::swap(&mut self.2, &mut prev.2);
        std::mem::swap(&mut self.3, &mut prev.3);
        self.1 = prev.1;
        prev.1 = 0;
        true
    }
}

struct ConstImpulse(bool);

impl ModuleRuntime for ConstImpulse {
    fn process(&mut self, io: &mut Io<'_>) {
        let [out_l, out_r] = io.stereo_out(0);
        out_l.fill(0.5);
        out_r.fill(0.5);
        self.0 = true;
    }

    fn reset(&mut self) {
        self.0 = false;
    }
}

fn port(id: &str, dir: Dir) -> PortDesc {
    PortDesc {
        id: purloom_devices::ParameterId::new(id).unwrap(),
        name: id.into(),
        domain: Domain::Audio,
        dir,
        unit: Unit::Unitless,
        channels: 2,
        fallback: false,
    }
}

fn test_registry() -> ModuleRegistry {
    let mut reg = EngineRegistry::builtin();
    reg.register_module(ModuleDef {
        description: ModuleDescription::new(
            "test.lat32",
            1,
            vec![port("in", Dir::In), port("out", Dir::Out)],
            ParameterSet::new(vec![]).unwrap(),
            Caps {
                scope: ScopeCap::Global,
                latency_frames: 32,
                cost: 1,
                state_bytes: 512,
            },
        )
        .unwrap(),
        build: |_| Box::new(FixedDelay::new(32)),
    })
    .unwrap();
    reg.register_module(ModuleDef {
        description: ModuleDescription::new(
            "test.const05",
            1,
            vec![port("out", Dir::Out)],
            ParameterSet::new(vec![]).unwrap(),
            Caps {
                scope: ScopeCap::Global,
                latency_frames: 0,
                cost: 1,
                state_bytes: 64,
            },
        )
        .unwrap(),
        build: |_| Box::new(ConstImpulse(false)),
    })
    .unwrap();
    reg
}

fn key(name: &str) -> ParamKey {
    ParamKey::new(name).unwrap()
}

fn end(node: Option<DeviceId>, name: &str) -> End {
    End {
        node,
        key: key(name),
    }
}

#[test]
fn apply_commands_caps_swap_to_at_most_one_per_callback() {
    let config = EngineConfig {
        commands: 8,
        plans_in_flight: 4,
        ..EngineConfig::new(RATE)
    };
    let (mut engine, mut processor) = Engine::new(config, RenderPlan::empty()).unwrap();
    engine.swap_plan(RenderPlan::empty()).unwrap();
    engine.swap_plan(RenderPlan::empty()).unwrap();
    engine.swap_plan(RenderPlan::empty()).unwrap();
    assert_eq!(engine.plans_in_flight(), 3);

    let mut block = vec![0.0_f32; 64 * 2];
    processor.process(&mut block);
    assert_eq!(engine.collect_retired(), 1);
    assert_eq!(engine.plans_in_flight(), 2);

    processor.process(&mut block);
    assert_eq!(engine.collect_retired(), 1);
    assert_eq!(engine.plans_in_flight(), 1);

    processor.process(&mut block);
    assert_eq!(engine.collect_retired(), 1);
    assert_eq!(engine.plans_in_flight(), 0);
}

#[test]
fn precomputed_pairing_adopts_reordered_graph_and_mix_with_zero_rt_allocs() {
    let reg = test_registry();
    let mut project = Project::new();
    let mut history = History::new();

    let ret = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrackWithKind {
                    name: "Return".to_owned(),
                    kind: TrackKind::Return,
                    parent_group: None,
                },
            )
            .unwrap()
            .created[0],
    );
    let t1 = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrack {
                    name: "Track 1".to_owned(),
                },
            )
            .unwrap()
            .created[0],
    );
    let t2 = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrack {
                    name: "Track 2".to_owned(),
                },
            )
            .unwrap()
            .created[0],
    );

    history
        .do_(
            &mut project,
            Command::AddDevice {
                track: ret,
                position: 0,
                kind: ModuleKind::new("test.lat32").unwrap(),
                module_version: 1,
                enabled: true,
                params: BTreeMap::new(),
            },
        )
        .unwrap();
    history
        .do_(
            &mut project,
            Command::AddDevice {
                track: t2,
                position: 0,
                kind: ModuleKind::new("test.const05").unwrap(),
                module_version: 1,
                enabled: true,
                params: BTreeMap::new(),
            },
        )
        .unwrap();
    history
        .do_(
            &mut project,
            Command::SetTrackSends {
                id: t2,
                sends: vec![SendSpec {
                    target: ret,
                    gain: 0.5,
                    tap: SendTap::PostFader,
                    enabled: true,
                }],
            },
        )
        .unwrap();

    // Suite on Track 1 with a feedback delay + latency parallel branch (exercises node/temporal/pdc pairing).
    let suite_id = DeviceId(
        history
            .do_changes(
                &mut project,
                Command::AddSuiteDevice {
                    track: t1,
                    position: 0,
                    kind: ModuleKind::new(SUITE_KIND).unwrap(),
                    module_version: 1,
                    params: BTreeMap::new(),
                    inner: SuiteInit(Suite {
                        name: "AdoptSuite".to_owned(),
                        ports: vec![SuitePort {
                            key: key("out"),
                            domain: PortDomain::Audio,
                            dir: PortDir::Out,
                            channels: 2,
                        }],
                        ..Default::default()
                    }),
                },
            )
            .unwrap()
            .created[0],
    );
    let gen_id = DeviceId(
        history
            .do_changes(
                &mut project,
                Command::AddNode {
                    owner: suite_id,
                    kind: ModuleKind::new("test.const05").unwrap(),
                    module_version: 1,
                    params: BTreeMap::new(),
                    inner: None,
                },
            )
            .unwrap()
            .created[0],
    );
    let fb_id = DeviceId(
        history
            .do_changes(
                &mut project,
                Command::AddNode {
                    owner: suite_id,
                    kind: ModuleKind::new("purloom.feedback_delay").unwrap(),
                    module_version: 1,
                    params: BTreeMap::new(),
                    inner: None,
                },
            )
            .unwrap()
            .created[0],
    );
    let lat_id = DeviceId(
        history
            .do_changes(
                &mut project,
                Command::AddNode {
                    owner: suite_id,
                    kind: ModuleKind::new("test.lat32").unwrap(),
                    module_version: 1,
                    params: BTreeMap::new(),
                    inner: None,
                },
            )
            .unwrap()
            .created[0],
    );
    for (from, to) in [
        (end(Some(gen_id), "out"), end(Some(lat_id), "in")),
        (end(Some(lat_id), "out"), end(None, "out")),
        (end(Some(gen_id), "out"), end(Some(fb_id), "in")),
        (end(Some(fb_id), "out"), end(None, "out")),
    ] {
        history
            .do_(
                &mut project,
                Command::Connect {
                    owner: suite_id,
                    from,
                    to,
                    amount: 1.0,
                },
            )
            .unwrap();
    }

    let store = AssetStore::new(std::env::temp_dir(), DEFAULT_BUDGET_BYTES);
    let compiled_a = compile(&project, &store, &reg, RATE).unwrap();
    let (mut engine, mut processor) =
        Engine::new(EngineConfig::new(RATE), compiled_a.plan).unwrap();
    engine.play().unwrap();

    let mut warmup = vec![0.0_f32; 256 * 2];
    processor.process(&mut warmup);
    let steady = warmup[255 * 2];
    assert!(
        (steady - 1.75).abs() < 1e-4,
        "expected steady 1.75 before swap, got {steady}"
    );

    // Add a new node and a new track to alter topology before swapping.
    let _extra_track = history
        .do_changes(
            &mut project,
            Command::AddTrack {
                name: "Extra".to_owned(),
            },
        )
        .unwrap();
    let _extra_gain = history
        .do_changes(
            &mut project,
            Command::AddNode {
                owner: suite_id,
                kind: ModuleKind::new("purloom.gain").unwrap(),
                module_version: 1,
                params: BTreeMap::new(),
                inner: None,
            },
        )
        .unwrap();

    let compiled_b = compile(&project, &store, &reg, RATE).unwrap();
    engine.swap_plan(compiled_b.plan).unwrap();

    let mut after_swap = vec![0.0_f32; 128 * 2];
    ALLOC_COUNT.store(0, Ordering::SeqCst);
    TRACK_ALLOCS.store(true, Ordering::SeqCst);
    processor.process(&mut after_swap);
    TRACK_ALLOCS.store(false, Ordering::SeqCst);
    let allocs = ALLOC_COUNT.load(Ordering::SeqCst);
    assert_eq!(
        allocs, 0,
        "RT swap+adopt+render performed {allocs} heap allocations"
    );

    for (frame, pair) in after_swap.chunks_exact(2).enumerate() {
        assert!(
            (pair[0] - steady).abs() < 1e-4,
            "expected continuous {steady} after paired adopt at frame {frame}, got {}",
            pair[0]
        );
    }
    assert_eq!(engine.collect_retired(), 1);
}
