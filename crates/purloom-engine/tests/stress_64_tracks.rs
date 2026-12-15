use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::RwLock;
use std::time::Instant;

use purloom_audio_io::{AssetStore, DEFAULT_BUDGET_BYTES};
use purloom_core::{
    ClipId, Command, History, ModuleKind, NewNote, Project, SendSpec, SendTap, Tick, TrackId,
    TrackKind, TrackMix, SUITE_KIND,
};
use purloom_devices::{
    Build, Caps, Dir, Domain, Io, ModuleDef, ModuleDescription, ModuleRegistry, ModuleRuntime,
    ParameterId, ParameterSet, PortDesc, ScopeCap, Unit,
};
use purloom_engine::{
    compile, factory_def, Compiled, Engine, EngineConfig, Severity, MAX_PLAN_BYTES,
};

const RATE: u32 = 48_000;
const BLOCK_FRAMES: usize = 256;
const WARMUP_BLOCKS: usize = 16;
const MEASURE_BLOCKS: usize = 128;
const BUDGET_MS: f64 = (BLOCK_FRAMES as f64 / RATE as f64) * 1_000.0;

// Lock-free, TLS-free global allocation counter (safe on x86_64-pc-windows-gnu).
struct AtomicCountingAllocator;

static COUNTING_ENABLED: AtomicBool = AtomicBool::new(false);
static ALLOC_EVENTS: AtomicUsize = AtomicUsize::new(0);
static DEALLOC_EVENTS: AtomicUsize = AtomicUsize::new(0);
static ALLOC_GATE: RwLock<()> = RwLock::new(());

// SAFETY: forwards unchanged to `System` after updating pure atomic counters (no TLS).
unsafe impl GlobalAlloc for AtomicCountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNTING_ENABLED.load(Ordering::Relaxed) {
            ALLOC_EVENTS.fetch_add(1, Ordering::Relaxed);
        }
        // SAFETY: Caller upholds `GlobalAlloc::alloc` preconditions for `layout`.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if COUNTING_ENABLED.load(Ordering::Relaxed) {
            DEALLOC_EVENTS.fetch_add(1, Ordering::Relaxed);
        }
        // SAFETY: Caller upholds `GlobalAlloc::dealloc` preconditions for `ptr` and `layout`.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: AtomicCountingAllocator = AtomicCountingAllocator;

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

fn registry_with_pdc() -> ModuleRegistry {
    let mut reg = ModuleRegistry::builtin();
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

fn add_bus(
    project: &mut Project,
    history: &mut History,
    name: &str,
    kind: TrackKind,
    parent_group: Option<TrackId>,
) -> TrackId {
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
}

fn add_factory_suite(project: &mut Project, history: &mut History, track: TrackId, kind: &str) {
    let position = project
        .tracks()
        .iter()
        .find(|t| t.id == track)
        .unwrap()
        .devices
        .len();
    let def = factory_def(kind, 1)
        .unwrap_or_else(|| panic!("missing factory template {kind}"))
        .unwrap();
    history
        .do_(
            project,
            Command::AddSuiteDevice {
                track,
                position,
                kind: ModuleKind::new(SUITE_KIND).unwrap(),
                module_version: def.suite_version,
                params: BTreeMap::new(),
                inner: def.suite,
            },
        )
        .unwrap();
}

fn add_latency_device(project: &mut Project, history: &mut History, track: TrackId, kind: &str) {
    let position = project
        .tracks()
        .iter()
        .find(|t| t.id == track)
        .unwrap()
        .devices
        .len();
    history
        .do_(
            project,
            Command::AddDevice {
                track,
                position,
                kind: ModuleKind::new(kind).unwrap(),
                module_version: 1,
                enabled: true,
                params: BTreeMap::new(),
            },
        )
        .unwrap();
}

fn build_track_project(tracks: usize) -> Project {
    let mut project = Project::new();
    let mut history = History::new();

    let master = add_bus(
        &mut project,
        &mut history,
        "Master",
        TrackKind::Master,
        None,
    );
    add_factory_suite(&mut project, &mut history, master, "purloom.compressor");
    history
        .do_(
            &mut project,
            Command::SetTrackMix {
                id: master,
                mix: TrackMix {
                    gain: 0.75,
                    pan: 0.0,
                    mute: false,
                    solo: false,
                },
            },
        )
        .unwrap();

    let mut groups = Vec::with_capacity(4);
    for g in 0..4usize {
        let gid = add_bus(
            &mut project,
            &mut history,
            &format!("Group{g}"),
            TrackKind::Group,
            None,
        );
        match g {
            0 => {
                add_factory_suite(&mut project, &mut history, gid, "purloom.compressor");
                add_latency_device(&mut project, &mut history, gid, "test.lat32");
            }
            1 => {
                add_factory_suite(&mut project, &mut history, gid, "purloom.delay");
            }
            2 => {
                add_factory_suite(&mut project, &mut history, gid, "purloom.compressor");
                add_latency_device(&mut project, &mut history, gid, "test.lat16");
            }
            _ => {
                add_factory_suite(&mut project, &mut history, gid, "purloom.reverb");
            }
        }
        history
            .do_(
                &mut project,
                Command::SetTrackMix {
                    id: gid,
                    mix: TrackMix {
                        gain: 0.5,
                        pan: 0.0,
                        mute: false,
                        solo: false,
                    },
                },
            )
            .unwrap();
        groups.push(gid);
    }

    let ret_0 = add_bus(
        &mut project,
        &mut history,
        "Return0",
        TrackKind::Return,
        None,
    );
    add_factory_suite(&mut project, &mut history, ret_0, "purloom.reverb");
    add_latency_device(&mut project, &mut history, ret_0, "test.lat64");

    let ret_1 = add_bus(
        &mut project,
        &mut history,
        "Return1",
        TrackKind::Return,
        None,
    );
    add_factory_suite(&mut project, &mut history, ret_1, "purloom.delay");
    add_factory_suite(&mut project, &mut history, ret_1, "purloom.compressor");

    for ret_id in [ret_0, ret_1] {
        history
            .do_(
                &mut project,
                Command::SetTrackMix {
                    id: ret_id,
                    mix: TrackMix {
                        gain: 0.45,
                        pan: 0.0,
                        mute: false,
                        solo: false,
                    },
                },
            )
            .unwrap();
    }

    let synth_kinds = [
        "purloom.wavetable-synth",
        "purloom.fm-synth",
        "purloom.drum-machine",
        "purloom.basic-synth",
    ];
    let drum_keys = [36u8, 38, 42, 46];

    for i in 0..tracks {
        let parent = groups[i % 4];
        let tid = add_bus(
            &mut project,
            &mut history,
            &format!("Track{i:02}"),
            TrackKind::AudioOrInstrument,
            Some(parent),
        );

        let instrument = synth_kinds[i % 4];
        add_factory_suite(&mut project, &mut history, tid, instrument);

        match i % 6 {
            0 => add_factory_suite(&mut project, &mut history, tid, "purloom.compressor"),
            2 => add_factory_suite(&mut project, &mut history, tid, "purloom.delay"),
            4 => add_factory_suite(&mut project, &mut history, tid, "purloom.reverb"),
            _ => {}
        }

        match i % 3 {
            0 => add_latency_device(&mut project, &mut history, tid, "test.lat16"),
            1 => add_latency_device(&mut project, &mut history, tid, "test.lat32"),
            _ => {}
        }

        let pan = ((i % 7) as f32 - 3.0) * 0.25;
        history
            .do_(
                &mut project,
                Command::SetTrackMix {
                    id: tid,
                    mix: TrackMix {
                        gain: 0.08,
                        pan,
                        mute: false,
                        solo: false,
                    },
                },
            )
            .unwrap();

        let mut sends = vec![SendSpec {
            target: if i % 2 == 0 { ret_0 } else { ret_1 },
            gain: 0.16,
            tap: if i % 2 == 0 {
                SendTap::PreFader
            } else {
                SendTap::PostFader
            },
            enabled: true,
        }];
        if i % 4 == 0 {
            sends.push(SendSpec {
                target: ret_1,
                gain: 0.10,
                tap: SendTap::PostFader,
                enabled: true,
            });
        }
        history
            .do_(&mut project, Command::SetTrackSends { id: tid, sends })
            .unwrap();

        let clip_id = ClipId(project.next_id());
        history
            .do_(
                &mut project,
                Command::AddNoteClip {
                    track: tid,
                    start: Tick(0),
                    length: Tick(15_360),
                },
            )
            .unwrap();

        let mut notes = Vec::with_capacity(8);
        for step in 0..8i64 {
            let key = if instrument == "purloom.drum-machine" {
                drum_keys[(i + step as usize) % drum_keys.len()]
            } else {
                48 + (((i * 3 + step as usize * 5) % 36) as u8)
            };
            notes.push(NewNote {
                start: Tick(step * 480),
                length: Tick(900),
                key,
                velocity: 80 + ((i + step as usize) % 35) as u8,
            });
        }
        history
            .do_(
                &mut project,
                Command::AddNotes {
                    clip: clip_id,
                    notes,
                },
            )
            .unwrap();
    }

    assert_eq!(project.tracks().len(), tracks + 7);
    project
}

struct RenderReport {
    samples: Vec<f32>,
    block_times_ms: Vec<f64>,
    avg_ms: f64,
    p95_ms: f64,
    max_ms: f64,
    allocs: usize,
    deallocs: usize,
    plan_bytes: u64,
    max_pdc_frames: u32,
}

fn compile_and_verify(
    project: &Project,
    store: &AssetStore,
    registry: &ModuleRegistry,
) -> Compiled {
    let compiled = compile(project, store, registry, RATE).expect("compile multibus project");
    let errors: Vec<_> = compiled
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(
        errors.is_empty(),
        "unexpected compile errors in multibus project: {errors:?}"
    );
    let plan_bytes: u64 = compiled.costs.values().copied().sum();
    assert!(
        plan_bytes > 0 && plan_bytes < MAX_PLAN_BYTES,
        "compiled plan memory {plan_bytes} bytes exceeded MAX_PLAN_BYTES ({MAX_PLAN_BYTES})"
    );
    assert!(
        compiled.summary().total_latency_frames > 0,
        "expected non-zero PDC latency across tracks/groups/returns"
    );
    compiled
}

fn render_with_workers(
    project: &Project,
    store: &AssetStore,
    registry: &ModuleRegistry,
    workers: usize,
) -> RenderReport {
    let compiled = compile_and_verify(project, store, registry);
    let plan_bytes: u64 = compiled.costs.values().copied().sum();
    let max_pdc_frames = compiled.summary().total_latency_frames;

    let config = EngineConfig::new(RATE).with_dag_workers(workers);
    let (mut engine, mut processor) = Engine::new(config, compiled.plan).unwrap();
    assert_eq!(processor.worker_threads(), workers);
    engine.play().unwrap();

    let mut out = Vec::with_capacity((WARMUP_BLOCKS + MEASURE_BLOCKS) * BLOCK_FRAMES * 2);
    let mut block = vec![0.0_f32; BLOCK_FRAMES * 2];

    for _ in 0..WARMUP_BLOCKS {
        processor.process(&mut block);
        out.extend_from_slice(&block);
    }

    let mut block_times_ms = Vec::with_capacity(MEASURE_BLOCKS);
    ALLOC_EVENTS.store(0, Ordering::SeqCst);
    DEALLOC_EVENTS.store(0, Ordering::SeqCst);
    COUNTING_ENABLED.store(true, Ordering::SeqCst);

    for _ in 0..MEASURE_BLOCKS {
        let t0 = Instant::now();
        processor.process(&mut block);
        let dt_ms = t0.elapsed().as_secs_f64() * 1_000.0;
        block_times_ms.push(dt_ms);
        out.extend_from_slice(&block);
    }

    COUNTING_ENABLED.store(false, Ordering::SeqCst);
    let allocs = ALLOC_EVENTS.load(Ordering::SeqCst);
    let deallocs = DEALLOC_EVENTS.load(Ordering::SeqCst);

    let stats = processor.stats();
    assert_eq!(
        stats.sanitized, 0,
        "{workers}-worker render had {} sanitized samples",
        stats.sanitized
    );

    let avg_ms = block_times_ms.iter().sum::<f64>() / block_times_ms.len() as f64;
    let max_ms = block_times_ms.iter().copied().fold(0.0_f64, f64::max);
    let mut sorted = block_times_ms;
    sorted.sort_by(f64::total_cmp);
    let p95_ms = latency_quantile(&sorted, 950);

    RenderReport {
        samples: out,
        block_times_ms: sorted,
        avg_ms,
        p95_ms,
        max_ms,
        allocs,
        deallocs,
        plan_bytes,
        max_pdc_frames,
    }
}

fn check_audio_hygiene(samples: &[f32], label: &str) {
    let mut sum_sq = 0.0_f64;
    let mut peak = 0.0_f32;
    for (idx, &s) in samples.iter().enumerate() {
        assert!(
            s.is_finite(),
            "{label}: non-finite sample at index {idx}: {s}"
        );
        assert!(
            !s.is_subnormal(),
            "{label}: denormal/subnormal sample at index {idx}: {s} (0x{:08x})",
            s.to_bits()
        );
        let abs = s.abs();
        if abs > peak {
            peak = abs;
        }
        sum_sq += f64::from(s) * f64::from(s);
    }
    let rms = (sum_sq / samples.len() as f64).sqrt();
    assert!(
        peak > 0.01 && rms > 0.001,
        "{label}: expected audible non-silent mix, got peak={peak}, rms={rms}"
    );
}

fn latency_quantile(sorted_ms: &[f64], per_mille: usize) -> f64 {
    sorted_ms[(sorted_ms.len() * per_mille).div_ceil(1_000) - 1]
}

#[test]
#[ignore = "run the deadline gate alone on a release build with --ignored --exact --nocapture"]
fn repeated_realtime_deadlines_for_dense_and_small_mixes() {
    let _exclusive = ALLOC_GATE.write().unwrap();
    assert!(
        !cfg!(debug_assertions),
        "deadline gate needs a release build"
    );
    const ROUNDS: usize = 9;
    const WORKERS: [usize; 3] = [1, 4, 8];
    let registry = registry_with_pdc();
    let store = AssetStore::new(std::env::temp_dir(), DEFAULT_BUDGET_BYTES);
    let mut total_late = 0;
    for tracks in [64, 4] {
        let project = build_track_project(tracks);
        let mut reference = None;
        let mut times = WORKERS.map(|_| Vec::with_capacity(ROUNDS * MEASURE_BLOCKS));
        for round in 0..ROUNDS {
            for step in 0..WORKERS.len() {
                let lane = (round + step) % WORKERS.len();
                let workers = WORKERS[lane];
                let report = render_with_workers(&project, &store, &registry, workers);
                assert_eq!((report.allocs, report.deallocs), (0, 0));
                check_audio_hygiene(&report.samples, "repeated render");
                let expected = reference.get_or_insert_with(|| report.samples.clone());
                assert_eq!(
                    expected.len(),
                    (WARMUP_BLOCKS + MEASURE_BLOCKS) * BLOCK_FRAMES * 2
                );
                assert!(
                    report
                        .samples
                        .iter()
                        .map(|s| s.to_bits())
                        .eq(expected.iter().map(|s| s.to_bits())),
                    "{tracks} tracks, {workers} workers, round {round} changed audio"
                );
                let late = report
                    .block_times_ms
                    .iter()
                    .filter(|&&ms| ms > BUDGET_MS)
                    .count();
                total_late += late;
                println!("round={round} tracks={tracks} workers={workers} avg={:.4} p95={:.4} max={:.4} late={late}", report.avg_ms, report.p95_ms, report.max_ms);
                times[lane].extend(report.block_times_ms);
            }
        }
        let fingerprint = reference
            .unwrap()
            .iter()
            .fold(0xcbf29ce484222325_u64, |hash, s| {
                (hash ^ u64::from(s.to_bits())).wrapping_mul(0x100000001b3)
            });
        for (workers, mut measured) in WORKERS.into_iter().zip(times) {
            measured.sort_by(f64::total_cmp);
            let n = measured.len();
            assert_eq!(n, ROUNDS * MEASURE_BLOCKS);
            let late = measured.iter().filter(|&&ms| ms > BUDGET_MS).count();
            let avg = measured.iter().sum::<f64>() / n as f64;
            println!("summary tracks={tracks} workers={workers} n={n} avg={avg:.4} p50={:.4} p95={:.4} p99={:.4} p999={:.4} max={:.4} late={late} budget_ms={BUDGET_MS:.6} pcm={fingerprint:016x}",
                latency_quantile(&measured, 500), latency_quantile(&measured, 950), latency_quantile(&measured, 990), latency_quantile(&measured, 999), measured[n-1]);
        }
    }
    assert_eq!(
        total_late, 0,
        "callback deadline misses in repeated release gate"
    );
}

#[test]
fn stress_64_tracks_multibus_pdc_parity_zero_alloc_and_budget() {
    let _exclusive = ALLOC_GATE.write().unwrap();

    let project = build_track_project(64);
    let registry = registry_with_pdc();
    let store = AssetStore::new(std::env::temp_dir(), DEFAULT_BUDGET_BYTES);

    let r1 = render_with_workers(&project, &store, &registry, 1);
    let r4 = render_with_workers(&project, &store, &registry, 4);
    let r8 = render_with_workers(&project, &store, &registry, 8);

    println!(
        "stress_64_tracks plan_bytes={} ({:.2} MiB / {} MiB max), total_pdc_frames={}",
        r1.plan_bytes,
        r1.plan_bytes as f64 / (1024.0 * 1024.0),
        MAX_PLAN_BYTES >> 20,
        r1.max_pdc_frames
    );
    for (workers, r) in [(1usize, &r1), (4, &r4), (8, &r8)] {
        println!(
            "workers={workers}: avg={:.3} ms, p95={:.3} ms, max={:.3} ms (budget={:.2} ms @ {BLOCK_FRAMES}f/{RATE}Hz), allocs={}, deallocs={}",
            r.avg_ms, r.p95_ms, r.max_ms, BUDGET_MS, r.allocs, r.deallocs
        );
    }

    assert_eq!(r1.allocs, 0, "1-worker RT render performed heap allocs");
    assert_eq!(r1.deallocs, 0, "1-worker RT render performed heap deallocs");
    assert_eq!(r4.allocs, 0, "4-worker RT render performed heap allocs");
    assert_eq!(r4.deallocs, 0, "4-worker RT render performed heap deallocs");
    assert_eq!(r8.allocs, 0, "8-worker RT render performed heap allocs");
    assert_eq!(r8.deallocs, 0, "8-worker RT render performed heap deallocs");

    check_audio_hygiene(&r1.samples, "1-worker");
    check_audio_hygiene(&r4.samples, "4-worker");
    check_audio_hygiene(&r8.samples, "8-worker");

    assert_eq!(r1.samples.len(), r4.samples.len());
    assert_eq!(r1.samples.len(), r8.samples.len());
    for (idx, ((&a, &b), &c)) in r1
        .samples
        .iter()
        .zip(r4.samples.iter())
        .zip(r8.samples.iter())
        .enumerate()
    {
        assert_eq!(
            a.to_bits(),
            b.to_bits(),
            "bit mismatch 1w vs 4w at sample {idx}: 1w={a} (0x{:08x}) vs 4w={b} (0x{:08x})",
            a.to_bits(),
            b.to_bits()
        );
        assert_eq!(
            a.to_bits(),
            c.to_bits(),
            "bit mismatch 1w vs 8w at sample {idx}: 1w={a} (0x{:08x}) vs 8w={c} (0x{:08x})",
            a.to_bits(),
            c.to_bits()
        );
    }

    if !cfg!(debug_assertions) {
        assert!(
            r4.avg_ms < BUDGET_MS,
            "4-worker steady-state avg {:.3} ms exceeded {:.2} ms real-time budget",
            r4.avg_ms,
            BUDGET_MS
        );
        assert!(
            r8.avg_ms < BUDGET_MS,
            "8-worker steady-state avg {:.3} ms exceeded {:.2} ms real-time budget",
            r8.avg_ms,
            BUDGET_MS
        );
    }
}
