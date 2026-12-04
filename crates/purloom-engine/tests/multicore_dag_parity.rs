use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::BTreeMap;
use std::f32::consts::PI;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::thread;
use std::time::Duration;

use purloom_audio_io::{AssetStore, Pcm, DEFAULT_BUDGET_BYTES};
use purloom_core::{
    Command, History, ModuleKind, ParamKey, Project, SendSpec, SendTap, TrackId, TrackKind,
};
use purloom_devices::{
    Build, Caps, Curve, Dir, Domain, Io, ModuleDef, ModuleDescription, ModuleRegistry,
    ModuleRuntime, ParameterDefinition, ParameterId, ParameterSet, ParameterSpec, PortDesc,
    ScopeCap, StereoEffect, Unit,
};
use purloom_engine::{
    compile, DagError, DagLevels, DagThreadPool, Engine, EngineConfig, PlanBus, PlanClip,
    RenderPlan, StereoSlotBuffers,
};

const RATE: u32 = 48_000;

struct AtomicCountingAllocator;

#[cfg(windows)]
extern "system" {
    fn GetCurrentThreadId() -> u32;
}

#[inline]
fn current_thread_id() -> usize {
    #[cfg(windows)]
    {
        // On x86_64-pc-windows-gnu the first `std::thread_local!` access on a thread allocates,
        // which would recurse into the allocator, so the id comes from the OS.
        // SAFETY: Win32 GetCurrentThreadId has no preconditions and never allocates or touches Rust TLS.
        unsafe { GetCurrentThreadId() as usize }
    }
    #[cfg(not(windows))]
    {
        thread_local! {
            static ANCHOR: u8 = const { 0 };
        }
        ANCHOR.with(|anchor| std::ptr::from_ref(anchor) as usize)
    }
}

static COUNTING_ENABLED: AtomicBool = AtomicBool::new(false);
static ALLOC_EVENTS: AtomicUsize = AtomicUsize::new(0);
static DEALLOC_EVENTS: AtomicUsize = AtomicUsize::new(0);
static WATCHED_TIDS: [AtomicUsize; 16] = [const { AtomicUsize::new(0) }; 16];

fn clear_watched_threads() {
    for slot in &WATCHED_TIDS {
        slot.store(0, Ordering::SeqCst);
    }
}

fn watched_thread_count() -> usize {
    WATCHED_TIDS
        .iter()
        .filter(|slot| slot.load(Ordering::Acquire) != 0)
        .count()
}

fn register_watched_thread() {
    let tid = current_thread_id();
    if tid == 0 {
        return;
    }
    for slot in &WATCHED_TIDS {
        let cur = slot.load(Ordering::Acquire);
        if cur == tid {
            return;
        }
        if cur == 0 {
            match slot.compare_exchange(0, tid, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return,
                Err(existing) if existing == tid => return,
                Err(_) => continue,
            }
        }
    }
}

#[inline]
fn is_watched_thread() -> bool {
    let tid = current_thread_id();
    if tid == 0 {
        return false;
    }
    for slot in &WATCHED_TIDS {
        let cur = slot.load(Ordering::Relaxed);
        if cur == tid {
            return true;
        }
        if cur == 0 {
            return false;
        }
    }
    false
}

struct CountingGuard;

impl Drop for CountingGuard {
    fn drop(&mut self) {
        COUNTING_ENABLED.store(false, Ordering::SeqCst);
        clear_watched_threads();
    }
}

static ALLOC_GATE: RwLock<()> = RwLock::new(());

fn gate_shared() -> RwLockReadGuard<'static, ()> {
    ALLOC_GATE.read().unwrap_or_else(PoisonError::into_inner)
}

fn gate_exclusive() -> RwLockWriteGuard<'static, ()> {
    ALLOC_GATE.write().unwrap_or_else(PoisonError::into_inner)
}

// SAFETY: forwards unchanged to `System` after counting; counting touches only atomics and a
// const thread-local, so it never allocates.
unsafe impl GlobalAlloc for AtomicCountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNTING_ENABLED.load(Ordering::Acquire) && is_watched_thread() {
            ALLOC_EVENTS.fetch_add(1, Ordering::Relaxed);
        }
        // SAFETY: the caller upholds `GlobalAlloc::alloc`'s contract, which `System` shares.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if COUNTING_ENABLED.load(Ordering::Acquire) && is_watched_thread() {
            DEALLOC_EVENTS.fetch_add(1, Ordering::Relaxed);
        }
        // SAFETY: every pointer this allocator hands out comes from `System` with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: AtomicCountingAllocator = AtomicCountingAllocator;

fn watch_pool_threads<F>(
    pool: &DagThreadPool,
    bufs: &mut StereoSlotBuffers,
    wave: &[usize],
    work: F,
) where
    F: Fn(usize, &mut [f32], &mut [f32]) + Sync,
{
    clear_watched_threads();
    register_watched_thread();
    let mut waves = 0_usize;
    while waves < 4 || watched_thread_count() < pool.worker_count() {
        assert!(
            waves < 10_000,
            "{} of {} pool threads ran a node in {waves} waves",
            watched_thread_count(),
            pool.worker_count()
        );
        bufs.execute_wave(pool, wave, 128, |node, l, r| {
            register_watched_thread();
            work(node, l, r);
        });
        waves += 1;
    }
}

/// Stateful nonlinear stereo filter effect exercising per-track floating-point state.
struct StatefulResonantDrive {
    z1_l: f32,
    z1_r: f32,
    coeff: f32,
    drive: f32,
    gain: f32,
}

impl StatefulResonantDrive {
    fn new(track_index: usize) -> Self {
        let coeff = 0.15 + (track_index % 7) as f32 * 0.08;
        let drive = 1.1 + (track_index % 5) as f32 * 0.25;
        let gain = 0.045 + (track_index % 4) as f32 * 0.01;
        Self {
            z1_l: 0.0,
            z1_r: 0.0,
            coeff,
            drive,
            gain,
        }
    }
}

impl StereoEffect for StatefulResonantDrive {
    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let dl = (*l * self.drive).tanh();
            let dr = (*r * self.drive).tanh();
            self.z1_l += self.coeff * (dl - self.z1_l);
            self.z1_r += self.coeff * (dr - self.z1_r);
            *l = self.z1_l * self.gain;
            *r = self.z1_r * self.gain;
        }
    }

    fn tail_frames(&self) -> u64 {
        64
    }
}

fn synth_track_pcm(track_index: usize, frames: usize) -> Arc<Pcm> {
    let freq_l = 110.0 + track_index as f32 * 29.3;
    let freq_r = 113.5 + track_index as f32 * 31.7;
    let wl = 2.0 * PI * freq_l / RATE as f32;
    let wr = 2.0 * PI * freq_r / RATE as f32;
    let mut samples = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let t = i as f32;
        let sl = (t * wl).sin() * 0.6 + (t * wl * 2.0).cos() * 0.25;
        let sr = (t * wr).sin() * 0.55 - (t * wr * 1.5).sin() * 0.2;
        samples.push(sl);
        samples.push(sr);
    }
    Arc::new(Pcm::new(2, samples.into_boxed_slice()).unwrap())
}

fn build_20_track_flat_plan(frames: usize) -> RenderPlan {
    let track_count = 20usize;
    let mut buses = Vec::with_capacity(track_count);
    for i in 0..track_count {
        let pcm = synth_track_pcm(i, frames);
        let clip = PlanClip {
            pcm,
            start: 0,
            pcm_start: 0,
            frames: frames as u64,
            fade_in: 16,
            fade_out: 16,
            gain: 1.0,
            fade_in_curve: 0.0,
            fade_out_curve: 0.0,
            reverse: false,
            loop_frames: None,
            pitch_semitones: 0.0,
        };
        let chain: Vec<Box<dyn StereoEffect>> = vec![Box::new(StatefulResonantDrive::new(i))];
        let pan_l = 0.7 + (i % 3) as f32 * 0.1;
        let pan_r = 0.9 - (i % 3) as f32 * 0.1;
        // Deliberately assign non-sequential bus IDs to exercise canonical ordering.
        let bus_id = 1_000 + ((i * 7 + 3) % track_count) as u64;
        buses.push(PlanBus::new(bus_id, vec![clip], chain, [pan_l, pan_r]).unwrap());
    }
    RenderPlan::empty().with_buses(RATE, buses).unwrap()
}

#[test]
fn dag_levels_decompose_diamond_fanout_fanin_and_multibus_graphs() {
    let _guard = gate_shared();

    // 1. Diamond: 0 -> {1, 2} -> 3
    let diamond = DagLevels::build(&[10, 40, 20, 30], &[(0, 1), (0, 2), (1, 3), (2, 3)]).unwrap();
    assert_eq!(diamond.wave_count(), 3);
    assert_eq!(diamond.wave(0), Some(&[0][..]));
    assert_eq!(diamond.wave(1), Some(&[2, 1][..])); // canonical NodeId sort: 20 < 40
    assert_eq!(diamond.wave(2), Some(&[3][..]));
    assert_eq!(diamond.level_of(0), Some(0));
    assert_eq!(diamond.level_of(1), Some(1));
    assert_eq!(diamond.level_of(2), Some(1));
    assert_eq!(diamond.level_of(3), Some(2));

    // 2. Fan-out: 0 -> 1..=8
    let fanout_edges: Vec<(usize, usize)> = (1..=8).map(|dst| (0, dst)).collect();
    let fanout = DagLevels::from_edges(9, &fanout_edges).unwrap();
    assert_eq!(fanout.wave_count(), 2);
    assert_eq!(fanout.wave(0), Some(&[0][..]));
    assert_eq!(fanout.wave(1), Some(&[1, 2, 3, 4, 5, 6, 7, 8][..]));
    assert_eq!(fanout.max_parallelism(), 8);

    // 3. Fan-in: 0..8 -> 8
    let fanin_edges: Vec<(usize, usize)> = (0..8).map(|src| (src, 8)).collect();
    let fanin = DagLevels::from_edges(9, &fanin_edges).unwrap();
    assert_eq!(fanin.wave_count(), 2);
    assert_eq!(fanin.wave(0), Some(&[0, 1, 2, 3, 4, 5, 6, 7][..]));
    assert_eq!(fanin.wave(1), Some(&[8][..]));

    // 4. Multi-bus:
    //    tracks 0..4 -> group A (4), tracks 5..8 -> group B (9)
    //    tracks 0, 5 -> return FX (10)
    //    group A (4), group B (9), return FX (10) -> master (11)
    let mut mb_edges = Vec::new();
    for t in 0..4 {
        mb_edges.push((t, 4));
    }
    for t in 5..9 {
        mb_edges.push((t, 9));
    }
    mb_edges.push((0, 10));
    mb_edges.push((5, 10));
    mb_edges.push((4, 11));
    mb_edges.push((9, 11));
    mb_edges.push((10, 11));

    let multibus = DagLevels::from_edges(12, &mb_edges).unwrap();
    assert_eq!(multibus.wave_count(), 3);
    assert_eq!(multibus.wave(0), Some(&[0, 1, 2, 3, 5, 6, 7, 8][..]));
    assert_eq!(multibus.wave(1), Some(&[4, 9, 10][..]));
    assert_eq!(multibus.wave(2), Some(&[11][..]));
    for &(from, to) in &mb_edges {
        assert!(multibus.level_of(from).unwrap() < multibus.level_of(to).unwrap());
    }

    // 5. Cycle detection
    assert_eq!(
        DagLevels::from_edges(3, &[(0, 1), (1, 2), (2, 0)]),
        Err(DagError::CycleDetected)
    );
}

#[test]
fn flat_20_track_chains_are_bit_exact_between_1_and_4_workers() {
    let _guard = gate_shared();
    let block_frames = 256usize;
    let blocks = 16usize;
    let total_frames = block_frames * blocks;

    let render_with_workers = |workers: usize| -> Vec<f32> {
        let plan = build_20_track_flat_plan(total_frames);
        let config = EngineConfig::new(RATE);
        let (mut engine, mut processor) = Engine::new(config, plan).unwrap();
        processor.set_worker_threads(workers);
        assert_eq!(processor.worker_threads(), workers);
        engine.play().unwrap();

        let mut out = Vec::with_capacity(total_frames * 2);
        let mut block = vec![0.0_f32; block_frames * 2];
        for _ in 0..blocks {
            processor.process(&mut block);
            out.extend_from_slice(&block);
        }
        out
    };

    let single = render_with_workers(1);
    let quad = render_with_workers(4);
    assert_eq!(single.len(), quad.len());

    let peak = single.iter().copied().map(f32::abs).fold(0.0_f32, f32::max);
    assert!(
        peak > 0.05,
        "expected audible mixed output, got peak={peak}"
    );

    for (idx, (&a, &b)) in single.iter().zip(quad.iter()).enumerate() {
        assert_eq!(
            a.to_bits(),
            b.to_bits(),
            "bit mismatch at sample {idx}: 1-worker={a} (0x{:08x}) vs 4-worker={b} (0x{:08x})",
            a.to_bits(),
            b.to_bits()
        );
    }
}

struct SynthToneGen {
    phase_l: f32,
    phase_r: f32,
    inc_l: f32,
    inc_r: f32,
    amp: f32,
}

impl SynthToneGen {
    fn new(freq_hz: f32, amp: f32) -> Self {
        Self {
            phase_l: 0.0,
            phase_r: 0.35,
            inc_l: 2.0 * PI * freq_hz / RATE as f32,
            inc_r: 2.0 * PI * (freq_hz * 1.03) / RATE as f32,
            amp,
        }
    }
}

impl ModuleRuntime for SynthToneGen {
    fn process(&mut self, io: &mut Io<'_>) {
        let frames = io.frames();
        let [out_l, out_r] = io.stereo_out(0);
        for i in 0..frames {
            out_l[i] = self.phase_l.sin() * self.amp;
            out_r[i] = self.phase_r.sin() * self.amp;
            self.phase_l += self.inc_l;
            self.phase_r += self.inc_r;
        }
    }

    fn reset(&mut self) {
        self.phase_l = 0.0;
        self.phase_r = 0.35;
    }
}

struct FixedDelayPass {
    delay: usize,
    pos: usize,
    buf_l: Vec<f32>,
    buf_r: Vec<f32>,
}

impl FixedDelayPass {
    fn new(delay: usize) -> Self {
        Self {
            delay,
            pos: 0,
            buf_l: vec![0.0; delay.max(1)],
            buf_r: vec![0.0; delay.max(1)],
        }
    }
}

impl ModuleRuntime for FixedDelayPass {
    fn process(&mut self, io: &mut Io<'_>) {
        let frames = io.frames();
        let in_l = io.audio_in(0, 0);
        let in_r = io.audio_in(0, 1);
        let [out_l, out_r] = io.stereo_out(1);
        if self.delay == 0 {
            for i in 0..frames {
                let xl = in_l.get(i).copied().unwrap_or(0.0);
                let xr = in_r.get(i).copied().unwrap_or(xl);
                out_l[i] = xl;
                out_r[i] = xr;
            }
            return;
        }
        for i in 0..frames {
            let xl = in_l.get(i).copied().unwrap_or(0.0);
            let xr = in_r.get(i).copied().unwrap_or(xl);
            let dl = self.buf_l[self.pos];
            let dr = self.buf_r[self.pos];
            self.buf_l[self.pos] = xl;
            self.buf_r[self.pos] = xr;
            self.pos = (self.pos + 1) % self.delay;
            out_l[i] = dl;
            out_r[i] = dr;
        }
    }

    fn reset(&mut self) {
        self.buf_l.fill(0.0);
        self.buf_r.fill(0.0);
        self.pos = 0;
    }

    fn latency_samples(&self) -> u32 {
        self.delay as u32
    }
}

fn audio_port(id: &str, dir: Dir, channels: u8) -> PortDesc {
    PortDesc {
        id: ParameterId::new(id).unwrap(),
        name: id.into(),
        domain: Domain::Audio,
        dir,
        unit: Unit::Unitless,
        channels,
        fallback: false,
    }
}

fn latency_def(
    kind: &'static str,
    latency_frames: u32,
    build: fn(&Build<'_>) -> Box<dyn ModuleRuntime>,
) -> ModuleDef {
    let ports = vec![audio_port("in", Dir::In, 2), audio_port("out", Dir::Out, 2)];
    let caps = Caps {
        scope: ScopeCap::Global,
        latency_frames,
        cost: 1,
        state_bytes: 1024,
    };
    let description =
        ModuleDescription::new(kind, 1, ports, ParameterSet::new(vec![]).unwrap(), caps).unwrap();
    ModuleDef { description, build }
}

fn registry_with_dag_modules() -> ModuleRegistry {
    let mut reg = ModuleRegistry::builtin();
    reg.register_module(ModuleDef {
        description: ModuleDescription::new(
            "test.tone",
            1,
            vec![audio_port("out", Dir::Out, 2)],
            ParameterSet::new(vec![ParameterDefinition::new(
                ParameterId::new("freq").unwrap(),
                "Freq",
                Unit::Unitless,
                ParameterSpec::new(80.0, 2000.0, 220.0, Curve::Linear, true).unwrap(),
            )
            .unwrap()])
            .unwrap(),
            Caps {
                scope: ScopeCap::Global,
                latency_frames: 0,
                cost: 1,
                state_bytes: 64,
            },
        )
        .unwrap(),
        build: |b| {
            let freq = b.values.first().copied().unwrap_or(220.0);
            Box::new(SynthToneGen::new(freq, 0.04))
        },
    })
    .unwrap();
    reg.register_module(latency_def("test.lat16", 16, |_| {
        Box::new(FixedDelayPass::new(16))
    }))
    .unwrap();
    reg.register_module(latency_def("test.lat32", 32, |_| {
        Box::new(FixedDelayPass::new(32))
    }))
    .unwrap();
    reg.register_module(latency_def("test.lat64", 64, |_| {
        Box::new(FixedDelayPass::new(64))
    }))
    .unwrap();
    reg
}

#[test]
fn hierarchical_multibus_pdc_dag_is_bit_exact_between_1_and_4_workers() {
    let _guard = gate_shared();
    let block_frames = 128usize;
    let blocks = 12usize;
    let total_frames = block_frames * blocks;

    // 16 tracks -> 2 groups + 2 returns -> 1 master, with varying PDC latencies across waves.
    let reg = registry_with_dag_modules();
    let mut project = Project::new();
    let mut history = History::new();

    let add_bus = |project: &mut Project,
                   history: &mut History,
                   name: &str,
                   kind: TrackKind,
                   parent_group: Option<TrackId>|
     -> TrackId {
        TrackId(
            history
                .do_changes(
                    project,
                    Command::AddTrackWithKind {
                        name: name.to_owned(),
                        kind,
                        parent_group,
                    },
                )
                .unwrap()
                .created[0],
        )
    };

    let _master = add_bus(
        &mut project,
        &mut history,
        "Master",
        TrackKind::Master,
        None,
    );
    let group_a = add_bus(&mut project, &mut history, "GroupA", TrackKind::Group, None);
    let group_b = add_bus(&mut project, &mut history, "GroupB", TrackKind::Group, None);
    let ret_1 = add_bus(
        &mut project,
        &mut history,
        "Return1",
        TrackKind::Return,
        None,
    );
    let ret_2 = add_bus(
        &mut project,
        &mut history,
        "Return2",
        TrackKind::Return,
        None,
    );

    history
        .do_(
            &mut project,
            Command::AddDevice {
                track: group_a,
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
                track: ret_1,
                position: 0,
                kind: ModuleKind::new("test.lat64").unwrap(),
                module_version: 1,
                enabled: true,
                params: BTreeMap::new(),
            },
        )
        .unwrap();

    for i in 0..16usize {
        let parent = if i % 2 == 0 { group_a } else { group_b };
        let tid = add_bus(
            &mut project,
            &mut history,
            &format!("Track{i}"),
            TrackKind::AudioOrInstrument,
            Some(parent),
        );
        let mut params = BTreeMap::new();
        // Normalized [0, 1] maps to [80, 2000] Hz.
        params.insert(ParamKey::new("freq").unwrap(), (i as f64 + 1.0) / 20.0);
        history
            .do_(
                &mut project,
                Command::AddDevice {
                    track: tid,
                    position: 0,
                    kind: ModuleKind::new("test.tone").unwrap(),
                    module_version: 1,
                    enabled: true,
                    params,
                },
            )
            .unwrap();
        let delay_kind = match i % 3 {
            0 => Some("test.lat16"),
            1 => Some("test.lat32"),
            _ => None,
        };
        if let Some(kind) = delay_kind {
            history
                .do_(
                    &mut project,
                    Command::AddDevice {
                        track: tid,
                        position: 1,
                        kind: ModuleKind::new(kind).unwrap(),
                        module_version: 1,
                        enabled: true,
                        params: BTreeMap::new(),
                    },
                )
                .unwrap();
        }
        history
            .do_(
                &mut project,
                Command::SetTrackSends {
                    id: tid,
                    sends: vec![SendSpec {
                        target: if i % 3 == 0 { ret_1 } else { ret_2 },
                        gain: 0.2,
                        tap: if i % 2 == 0 {
                            SendTap::PreFader
                        } else {
                            SendTap::PostFader
                        },
                        enabled: true,
                    }],
                },
            )
            .unwrap();
    }

    let store = AssetStore::new(std::env::temp_dir(), DEFAULT_BUDGET_BYTES);
    let render = |workers: usize| -> Vec<f32> {
        let compiled = compile(&project, &store, &reg, RATE).unwrap();
        let (mut engine, mut processor) =
            Engine::new(EngineConfig::new(RATE), compiled.plan).unwrap();
        processor.set_worker_threads(workers);
        engine.play().unwrap();
        let mut out = Vec::with_capacity(total_frames * 2);
        let mut block = vec![0.0_f32; block_frames * 2];
        for _ in 0..blocks {
            processor.process(&mut block);
            out.extend_from_slice(&block);
        }
        out
    };

    let out_1 = render(1);
    let out_4 = render(4);
    assert_eq!(out_1.len(), out_4.len());
    let peak = out_1.iter().copied().map(f32::abs).fold(0.0_f32, f32::max);
    assert!(
        peak > 0.05,
        "expected audible hierarchical mix, peak={peak}"
    );

    for (idx, (&a, &b)) in out_1.iter().zip(out_4.iter()).enumerate() {
        assert_eq!(
            a.to_bits(),
            b.to_bits(),
            "hierarchical DAG bit mismatch at sample {idx}: 1w={a} vs 4w={b}"
        );
    }
}

#[test]
fn execute_wave_performs_zero_heap_allocations_and_preserves_bit_exact_reduction() {
    let _exclusive = gate_exclusive();

    let pool_1 = DagThreadPool::new(1);
    let pool_4 = DagThreadPool::new(4);
    let mut bufs_1 = StereoSlotBuffers::new(24, 128);
    let mut bufs_4 = StereoSlotBuffers::new(24, 128);
    let wave: Vec<usize> = (0..24).collect();
    let mut out_1 = vec![0.0_f32; 128 * 2];
    let mut out_4 = vec![0.0_f32; 128 * 2];

    let synth_node = |node: usize, l: &mut [f32], r: &mut [f32]| {
        let freq = 150.0 + node as f32 * 37.5;
        let w = 2.0 * PI * freq / RATE as f32;
        for i in 0..l.len() {
            let phase = i as f32 * w + node as f32 * 0.13;
            l[i] = phase.sin() * 0.03;
            r[i] = phase.cos() * 0.03;
        }
    };

    watch_pool_threads(&pool_4, &mut bufs_4, &wave, synth_node);
    bufs_1.execute_wave(&pool_1, &wave, 128, synth_node);

    ALLOC_EVENTS.store(0, Ordering::SeqCst);
    DEALLOC_EVENTS.store(0, Ordering::SeqCst);
    COUNTING_ENABLED.store(true, Ordering::SeqCst);
    let counting_guard = CountingGuard;

    for _ in 0..200 {
        bufs_4.execute_wave(&pool_4, &wave, 128, synth_node);
        out_4.fill(0.0);
        bufs_4.reduce_interleaved_into(&wave, 128, &mut out_4);
    }

    drop(counting_guard);
    let allocs = ALLOC_EVENTS.load(Ordering::SeqCst);
    let deallocs = DEALLOC_EVENTS.load(Ordering::SeqCst);

    assert_eq!(
        allocs, 0,
        "execute_wave performed {allocs} heap allocations"
    );
    assert_eq!(
        deallocs, 0,
        "execute_wave performed {deallocs} heap deallocations"
    );

    out_1.fill(0.0);
    bufs_1.execute_wave(&pool_1, &wave, 128, synth_node);
    bufs_1.reduce_interleaved_into(&wave, 128, &mut out_1);
    for (i, (&a, &b)) in out_1.iter().zip(out_4.iter()).enumerate() {
        assert_eq!(a.to_bits(), b.to_bits(), "slot buffer mismatch at {i}");
    }
}

#[test]
fn the_watch_counts_what_every_thread_of_the_pool_allocates() {
    const WAVES: usize = 50;
    let _exclusive = gate_exclusive();

    let pool = DagThreadPool::new(4);
    let mut bufs = StereoSlotBuffers::new(24, 128);
    let wave: Vec<usize> = (0..24).collect();
    let allocate_once = |_node: usize, _l: &mut [f32], _r: &mut [f32]| {
        drop(std::hint::black_box(Box::new(0_u8)));
    };

    watch_pool_threads(&pool, &mut bufs, &wave, allocate_once);
    ALLOC_EVENTS.store(0, Ordering::SeqCst);
    DEALLOC_EVENTS.store(0, Ordering::SeqCst);
    COUNTING_ENABLED.store(true, Ordering::SeqCst);
    let counting_guard = CountingGuard;
    for _ in 0..WAVES {
        bufs.execute_wave(&pool, &wave, 128, allocate_once);
    }
    drop(counting_guard);

    let expected = WAVES * wave.len();
    assert_eq!(
        ALLOC_EVENTS.load(Ordering::SeqCst),
        expected,
        "the watch missed allocations made on pool threads"
    );
    assert_eq!(
        DEALLOC_EVENTS.load(Ordering::SeqCst),
        expected,
        "the watch missed frees made on pool threads"
    );
}

#[test]
fn the_watch_does_not_count_a_thread_that_is_not_watched() {
    static GO: AtomicBool = AtomicBool::new(false);
    static DONE: AtomicBool = AtomicBool::new(false);
    let _exclusive = gate_exclusive();

    GO.store(false, Ordering::SeqCst);
    DONE.store(false, Ordering::SeqCst);
    let bystander = thread::spawn(|| {
        while !GO.load(Ordering::Acquire) {
            thread::yield_now();
        }
        for _ in 0..1_000 {
            drop(std::hint::black_box(vec![0_u8; 256]));
        }
        DONE.store(true, Ordering::Release);
    });

    clear_watched_threads();
    register_watched_thread();
    ALLOC_EVENTS.store(0, Ordering::SeqCst);
    DEALLOC_EVENTS.store(0, Ordering::SeqCst);
    COUNTING_ENABLED.store(true, Ordering::SeqCst);
    let counting_guard = CountingGuard;
    GO.store(true, Ordering::Release);
    drop(std::hint::black_box(Box::new(0_u8)));
    while !DONE.load(Ordering::Acquire) {
        thread::yield_now();
    }
    drop(counting_guard);
    bystander.join().unwrap();

    assert_eq!(
        ALLOC_EVENTS.load(Ordering::SeqCst),
        1,
        "the watch counted the allocation of a thread it does not watch, or missed its own"
    );
    assert_eq!(
        DEALLOC_EVENTS.load(Ordering::SeqCst),
        1,
        "the watch counted the free of a thread it does not watch, or missed its own"
    );
}

#[test]
fn repeated_start_stop_and_drop_shutdown_has_zero_hangs_or_panics() {
    let _guard = gate_shared();

    // Exercise both immediate drop, active-wave drop, and parked-worker drop cycles.
    for cycle in 0..24usize {
        let workers = (cycle % 4) + 1;
        let pool = DagThreadPool::new(workers);
        assert_eq!(pool.worker_count(), workers);
        assert_eq!(pool.background_threads(), workers - 1);

        let wave: Vec<usize> = (0..16).collect();
        let visited = AtomicUsize::new(0);
        pool.execute_wave(&wave, |_| {
            visited.fetch_add(1, Ordering::Relaxed);
        });
        assert_eq!(visited.load(Ordering::Acquire), 16);

        if cycle % 6 == 0 {
            // Let workers transition past spin phase into Condvar sleep before Drop wakes & joins.
            thread::sleep(Duration::from_millis(2));
        }
        drop(pool);
    }

    // Exercise Processor worker thread pool reconfiguration and clean Drop.
    let plan = build_20_track_flat_plan(1024);
    let (mut engine, mut processor) = Engine::new(EngineConfig::new(RATE), plan).unwrap();
    engine.play().unwrap();
    let mut block = vec![0.0_f32; 128 * 2];
    for workers in [4, 2, 1, 4, 1] {
        processor.set_worker_threads(workers);
        assert_eq!(processor.worker_threads(), workers);
        processor.process(&mut block);
    }

    // Verify EngineConfig::with_dag_workers initializes ParallelMixWorkspace in Processor::new.
    let plan2 = build_20_track_flat_plan(1024);
    let (mut engine2, mut processor2) =
        Engine::new(EngineConfig::new(RATE).with_dag_workers(3), plan2).unwrap();
    assert_eq!(processor2.worker_threads(), 3);
    engine2.play().unwrap();
    processor2.process(&mut block);
    assert!(block.iter().all(|s| s.is_finite()));
}
