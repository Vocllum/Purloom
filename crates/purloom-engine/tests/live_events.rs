mod compile_common;
mod instrument_common;
mod live_table_common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Arc;

use compile_common::{SplitMix, Studio, BUDGET};
use instrument_common::{
    add_lane, add_notes, bits, compiled, hand_synth, lane_point, note_clip, off, on, param,
    registry, table_of, unit, Gate,
};
use live_table_common::{play_at, rig, table, Act, Cut, Note, Rig};
use purloom_core::{ClipId, Command, NoteId, Target, TrackId};
use purloom_engine::{
    compile_track, host_pair, Budget, DeviceFormat, Engine, EngineConfig, EngineError, EventTable,
    HostControl, LaneSlot, LaneTable, ManualClock, PlanBus, PlanPoint, PumpConfig, RenderPlan,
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

const RATES: [u32; 3] = [44_100, 48_000, 96_000];
const AT: usize = 3_584;
const GATES: [Gate; 3] = [(0, 480, 60, 100), (240, 240, 64, 90), (480, 240, 67, 80)];

struct Piece {
    studio: Studio,
    track: TrackId,
    clip: ClipId,
    notes: Vec<NoteId>,
}

fn piece() -> Piece {
    let mut studio = Studio::new();
    let track = studio.track();
    hand_synth(&mut studio, track, 4.0, 0.0, true);
    let clip = note_clip(&mut studio, track, 0, 1_920);
    let notes = add_notes(&mut studio, clip, &GATES);
    Piece {
        studio,
        track,
        clip,
        notes,
    }
}

impl Piece {
    fn plan(&self, rate: u32) -> RenderPlan {
        compiled(&self.studio, rate).plan
    }

    fn table(&self, rate: u32) -> EventTable {
        table_of(&self.studio.project, self.track, rate)
    }

    fn remove(&mut self, index: usize) {
        let ids = vec![self.notes[index]];
        let clip = self.clip;
        self.studio.run(Command::RemoveNotes { clip, ids });
    }

    fn add(&mut self, gate: Gate) {
        let added = add_notes(&mut self.studio, self.clip, &[gate]);
        self.notes.extend(added);
    }
}

fn frames(rate: u32) -> usize {
    rate as usize * 7 / 20
}

fn swap_to(bus: u64, table: EventTable) -> Act<'static> {
    Box::new(move |engine| engine.swap_events(bus, table).unwrap())
}

fn run(rate: u32, plan: RenderPlan, cut: Cut, acts: Vec<(usize, Act<'static>)>) -> Vec<f32> {
    play_at(rate, plan, cut, frames(rate), acts, &[]).out
}

#[test]
fn an_identical_table_swapped_mid_note_equals_no_swap_at_every_block_size_and_rate() {
    let piece = piece();
    let seeded = Cut::Seeded(0x5eed_0001);
    let cuts = [1, 7, 32, 64, 512]
        .map(Cut::Fixed)
        .into_iter()
        .chain([seeded]);
    for rate in RATES {
        for cut in cuts.clone() {
            let steady = run(rate, piece.plan(rate), cut, Vec::new());
            let act = swap_to(piece.track.0, piece.table(rate));
            let swapped = run(rate, piece.plan(rate), cut, vec![(AT, act)]);
            assert_eq!(bits(&swapped), bits(&steady), "rate {rate}");
            assert!(steady[(AT - 64) * 2..AT * 2].iter().any(|s| *s != 0.0));
            assert!(steady[AT * 2..].iter().any(|s| *s != 0.0));
        }
    }
}

#[test]
fn removing_adding_or_moving_a_future_note_equals_a_fresh_plan_of_the_edited_project() {
    for rate in RATES {
        let cut = Cut::Fixed(64);
        let original = run(rate, piece().plan(rate), cut, Vec::new());
        for edit in 0..3 {
            let mut edited = piece();
            match edit {
                0 => edited.remove(1),
                1 => edited.add((360, 120, 72, 70)),
                _ => {
                    edited.remove(1);
                    edited.add((300, 240, 64, 90));
                }
            }
            let act = swap_to(edited.track.0, edited.table(rate));
            let swapped = run(rate, piece().plan(rate), cut, vec![(AT, act)]);
            let fresh = run(rate, edited.plan(rate), cut, Vec::new());
            assert_eq!(bits(&swapped), bits(&fresh), "rate {rate} edit {edit}");
            assert_ne!(bits(&swapped), bits(&original), "rate {rate} edit {edit}");
        }
    }
}

#[test]
fn a_table_for_an_unknown_bus_is_counted_retired_and_harmless() {
    let (piece, rate) = (piece(), 48_000);
    let steady = run(rate, piece.plan(rate), Cut::Fixed(512), Vec::new());
    let (mut engine, mut processor) =
        Engine::new(EngineConfig::new(rate), piece.plan(rate)).unwrap();
    engine.play().unwrap();
    engine
        .swap_events(piece.track.0 + 1_000, piece.table(rate))
        .unwrap();
    let mut out = vec![0.0; 2 * frames(rate)];
    processor.process(&mut out);
    assert_eq!(bits(&out), bits(&steady));
    assert_eq!(processor.stats().stale_bus_swaps, 1);
    assert_eq!(engine.plans_in_flight(), 1);
    assert_eq!(engine.collect_retired(), 1);
    assert_eq!(engine.plans_in_flight(), 0);
}

#[test]
fn the_backlog_and_the_queue_limits_answer_like_swap_bus() {
    let (piece, rate) = (piece(), 48_000);
    let config = EngineConfig {
        plans_in_flight: 2,
        commands: 4,
        ..EngineConfig::new(rate)
    };
    let (mut engine, mut processor) = Engine::new(config, piece.plan(rate)).unwrap();
    let bus = piece.track.0;
    let empty = || PlanBus::new(bus, Vec::new(), Vec::new(), [1.0, 1.0]).unwrap();
    engine.swap_events(bus, piece.table(rate)).unwrap();
    engine.swap_lanes(bus, LaneSlot::Gain, None).unwrap();
    let full = Err(EngineError::PlanBacklog);
    assert_eq!(engine.swap_events(bus, piece.table(rate)), full);
    assert_eq!(engine.swap_lanes(bus, LaneSlot::Pan, None), full);
    assert_eq!(engine.swap_bus(rate, empty()), full);
    assert_eq!(engine.plans_in_flight(), 2);
    processor.process(&mut [0.0; 8]);
    engine.swap_events(bus, piece.table(rate)).unwrap();
    assert_eq!(engine.plans_in_flight(), 1);
    processor.process(&mut [0.0; 8]);
    assert_eq!(engine.collect_retired(), 1);

    let config = EngineConfig {
        commands: 1,
        ..EngineConfig::new(rate)
    };
    let (mut engine, _processor) = Engine::new(config, piece.plan(rate)).unwrap();
    engine.swap_events(bus, piece.table(rate)).unwrap();
    let busy = Err(EngineError::QueueFull);
    assert_eq!(engine.swap_events(bus, piece.table(rate)), busy);
    assert_eq!(engine.swap_lanes(bus, LaneSlot::Gain, None), busy);
    assert_eq!(engine.plans_in_flight(), 1);
}

#[test]
fn the_host_control_mirrors_send_both_tables_and_poll_frees_them() {
    let (piece, rate) = (piece(), 48_000);
    let pump = PumpConfig::new(DeviceFormat::F32, 2);
    let clock = Arc::new(ManualClock::new(0));
    let (mut control, mut pump) =
        host_pair(EngineConfig::new(rate), pump, piece.plan(rate), clock).unwrap();
    let bus = piece.track.0;
    control.swap_events(bus, piece.table(rate)).unwrap();
    control.swap_lanes(bus, LaneSlot::Param(0), None).unwrap();
    assert_eq!(control.plans_in_flight(), 2);
    pump.render(vec![0.0_f32; 2 * 256].as_mut_slice());
    assert_eq!(control.poll().collected, 2);
    assert_eq!(control.plans_in_flight(), 0);
}

const TUNE: [Gate; 3] = [(0, 960, 60, 100), (480, 960, 64, 90), (960, 1_920, 67, 80)];

struct Loaded {
    rig: Rig,
    slot: u32,
    table: EventTable,
    lane: LaneTable,
}

fn loaded() -> Loaded {
    let mut rig = rig(4.0);
    let clip = note_clip(&mut rig.studio, rig.track, 0, 3_840);
    add_notes(&mut rig.studio, clip, &TUNE);
    let tune = unit("purloom.osc", "tune", 7.0);
    let lanes = [
        (param(rig.hand.osc, "tune"), [(0, 0.2), (1_920, tune)]),
        (Target::Gain(rig.track), [(0, 0.3), (3_840, 1.0)]),
        (Target::Pan(rig.track), [(0, -1.0), (3_840, 1.0)]),
    ];
    for (target, [first, last]) in lanes {
        let points = vec![
            lane_point(first.0, first.1, false),
            lane_point(last.0, last.1, false),
        ];
        add_lane(&mut rig.studio, target, points);
    }
    let built = compiled(&rig.studio, 48_000);
    let slot = built.live[&rig.track.0]
        .map
        .slot(rig.hand.osc.0, "tune")
        .unwrap();
    let table = table_of(&rig.studio.project, rig.track, 48_000);
    let point = |frame, value| PlanPoint {
        frame,
        value,
        hold: false,
        curve: purloom_engine::PlanCurve::Linear,
    };
    let lane = LaneTable {
        points: vec![point(0, 0.25), point(24_000, 0.75), point(96_000, 0.5)].into(),
    };
    Loaded {
        rig,
        slot,
        table,
        lane,
    }
}

#[test]
fn the_audio_thread_allocates_and_frees_nothing_and_collect_retired_frees_the_replaced_tables() {
    let load = loaded();
    let (bus, slot) = (load.rig.id(), load.slot);
    let (mut engine, mut processor) = Engine::new(
        EngineConfig::new(48_000),
        load.rig.plan_of(load.table.clone()),
    )
    .unwrap();
    engine.arm(Some(bus)).unwrap();
    engine.play().unwrap();
    let (mut random, mut out) = (SplitMix(21), vec![0.0; 2 * 400]);
    processor.process(&mut out[..256]);
    let script = vec![on(10, 72), off(90, 72)];
    for round in 0..72 {
        match round % 8 {
            0 => engine.swap_events(bus, load.table.clone()).unwrap(),
            1 => engine
                .swap_lanes(bus, LaneSlot::Param(slot), Some(load.lane.clone()))
                .unwrap(),
            2 => engine
                .swap_lanes(bus, LaneSlot::Gain, Some(load.lane.clone()))
                .unwrap(),
            3 => engine.swap_lanes(bus, LaneSlot::Pan, None).unwrap(),
            4 => engine.swap_lanes(bus, LaneSlot::Gain, None).unwrap(),
            5 => engine
                .swap_lanes(bus, LaneSlot::Gain, Some(load.lane.clone()))
                .unwrap(),
            6 => engine
                .swap_bus(48_000, load.rig.bus_of(load.table.clone()))
                .unwrap(),
            _ => engine
                .swap_plan(load.rig.plan_of(load.table.clone()))
                .unwrap(),
        }
        let size = 1 + random.below(190) as usize;
        let applied = heap_events_during(|| processor.process_with(&mut out[..size * 2], &script));
        assert_eq!(applied, 0, "round {round}");
        let freed = heap_events_during(|| {
            engine.collect_retired();
        });
        assert!(freed > 0, "round {round}");
        assert_eq!(engine.plans_in_flight(), 0);
    }
    assert_eq!(processor.stats().stale_bus_swaps, 72 / 8);
}

#[test]
fn a_flood_of_ten_thousand_table_commands_never_panics_and_the_counters_add_up() {
    let load = loaded();
    let (bus, slot) = (load.rig.id(), load.slot);
    let config = EngineConfig {
        commands: 8,
        ..EngineConfig::new(48_000)
    };
    let (mut engine, mut processor) =
        Engine::new(config, load.rig.plan_of(load.table.clone())).unwrap();
    engine.play().unwrap();
    let (mut random, mut out) = (SplitMix(99), vec![0.0; 2 * 300]);
    let (mut stale, mut refusals, mut heap) = (0, [0_usize; 2], 0);
    for _ in 0..10_000 {
        let id = if random.below(4) == 0 {
            bus + 1_000
        } else {
            bus
        };
        let lane = load.lane.clone();
        let (result, expected) = match random.below(9) {
            0 | 1 => (engine.swap_events(id, load.table.clone()), id != bus),
            2 => {
                let (slot, wrong) = if random.below(3) == 0 {
                    (9_999, true)
                } else {
                    (slot, false)
                };
                let table = (random.below(2) == 0).then_some(lane);
                (
                    engine.swap_lanes(id, LaneSlot::Param(slot), table),
                    wrong || id != bus,
                )
            }
            3 => (engine.swap_lanes(id, LaneSlot::Gain, Some(lane)), id != bus),
            4 => (engine.swap_lanes(id, LaneSlot::Pan, None), id != bus),
            5 => (
                engine.swap_bus(48_000, load.rig.bus_of(load.table.clone())),
                false,
            ),
            6 => (
                engine.swap_plan(load.rig.plan_of(load.table.clone())),
                false,
            ),
            7 => {
                let size = random.below(300) as usize;
                heap += heap_events_during(|| processor.process(&mut out[..size * 2]));
                assert!(out[..size * 2].iter().all(|sample| sample.is_finite()));
                (Ok(()), false)
            }
            _ => (engine.seek(random.below(5_000) as i64), false),
        };
        match result {
            Ok(()) => stale += usize::from(expected),
            Err(EngineError::QueueFull) => refusals[0] += 1,
            Err(EngineError::PlanBacklog) => refusals[1] += 1,
            Err(other) => panic!("unexpected {other}"),
        }
        assert!(engine.plans_in_flight() <= 4);
    }
    processor.process(&mut out[..2]);
    engine.collect_retired();
    assert_eq!(heap, 0);
    assert!(refusals.iter().all(|&count| count > 0), "{refusals:?}");
    assert_eq!(processor.stats().stale_bus_swaps, stale as u64);
    assert_eq!(engine.plans_in_flight(), 0);
}

#[test]
fn the_calls_of_the_live_tables_keep_their_signatures() {
    type Done = Result<(), EngineError>;
    let _: fn(&mut Engine, u64, EventTable) -> Done = Engine::swap_events;
    let _: fn(&mut Engine, u64, LaneSlot, Option<LaneTable>) -> Done = Engine::swap_lanes;
    let _: fn(&mut HostControl, u64, EventTable) -> Done = HostControl::swap_events;
    let _: fn(&mut HostControl, u64, LaneSlot, Option<LaneTable>) -> Done = HostControl::swap_lanes;
    let _: [LaneSlot; 3] = [LaneSlot::Param(0_u32), LaneSlot::Gain, LaneSlot::Pan];
}

#[test]
fn a_swap_that_deletes_sounding_notes_stages_their_note_offs_without_touching_the_heap() {
    let rig = rig(4.0);
    let drones = |from: u64| -> Vec<Note> {
        (from..40)
            .map(|n| (n + 1, 64 * n as i64, 1_000_000, 48 + (n % 24) as u8))
            .collect()
    };
    let plan = rig.plan(&drones(0));
    let (mut engine, mut processor) = Engine::new(EngineConfig::new(48_000), plan).unwrap();
    engine.play().unwrap();
    let mut out = vec![0.0; 2 * 64];
    for round in 0..40_u64 {
        let notes = if round == 39 {
            Vec::new()
        } else {
            drones(round)
        };
        let table = table(&notes);
        match round % 3 {
            0 => engine.swap_events(rig.id(), table).unwrap(),
            1 => engine.swap_bus(48_000, rig.bus_of(table)).unwrap(),
            _ => engine.swap_plan(rig.plan_of(table)).unwrap(),
        }
        let applied = heap_events_during(|| processor.process(&mut out));
        assert_eq!(applied, 0, "round {round}");
        engine.collect_retired();
    }
    let mut tail = vec![0.0; 2 * 20_000];
    processor.process(&mut tail);
    assert!(tail[2 * 19_000..]
        .iter()
        .all(|sample| sample.to_bits() == 0));
}

fn bus_of(studio: &Studio, track: TrackId, events: EventTable) -> PlanBus {
    let mut budget = Budget::new();
    let store = studio.store(BUDGET);
    let built = compile_track(
        &studio.project,
        &store,
        &registry(),
        48_000,
        track,
        &mut budget,
    );
    let mut bus = built.unwrap().bus;
    bus.events = events;
    bus
}

#[test]
fn a_table_swapped_into_one_of_two_buses_leaves_the_other_bus_alone() {
    let mut studio = Studio::new();
    let tracks = [studio.track(), studio.track()];
    for track in tracks {
        hand_synth(&mut studio, track, 4.0, 0.0, true);
    }
    let before = [
        table(&[(1, 0, 12_000, 60), (2, 5_000, 9_000, 64)]),
        table(&[(3, 0, 12_000, 67), (4, 6_000, 10_000, 71)]),
    ];
    let released = [
        table(&[(1, 0, AT as i64, 60)]),
        table(&[(3, 0, AT as i64, 67)]),
    ];
    let plan = |tables: [&EventTable; 2], flip: bool| {
        let mut buses: Vec<PlanBus> = (0..2)
            .map(|at| bus_of(&studio, tracks[at], tables[at].clone()))
            .collect();
        if flip {
            buses.reverse();
        }
        RenderPlan::empty().with_buses(48_000, buses).unwrap()
    };
    for target in 0..2 {
        for flip in [false, true] {
            let cut = Cut::Fixed(64);
            let act = swap_to(tracks[target].0, table(&[]));
            let swapped = play_at(
                48_000,
                plan([&before[0], &before[1]], flip),
                cut,
                16_800,
                vec![(AT, act)],
                &[],
            );
            let mut after = [&before[0], &before[1]];
            after[target] = &released[target];
            let fresh = play_at(48_000, plan(after, flip), cut, 16_800, Vec::new(), &[]);
            assert_eq!(swapped.stats.stale_bus_swaps, 0);
            assert_eq!(
                bits(&swapped.out),
                bits(&fresh.out),
                "bus {target} flipped {flip}"
            );
        }
    }
}

#[test]
fn launcher_quantization_and_plan_replacement_at_loop_wrap_do_not_touch_the_heap() {
    use purloom_core::{LauncherSlot, Tick};
    use purloom_engine::{compile_live, LaunchTiming, LauncherAction, LauncherSource};

    let (mut piece, rate) = (piece(), 48_000);
    let slot = LauncherSlot {
        track: piece.track,
        scene: 9,
    };
    piece.studio.run(Command::MoveNoteClip {
        id: piece.clip,
        start: Tick(8_000),
    });
    piece.studio.run(Command::CopyToLauncher {
        clip: piece.clip,
        slot,
    });
    let mut store = piece.studio.store(BUDGET);
    let first = compile_live(&piece.studio.project, &mut store, &registry(), rate)
        .unwrap()
        .plan;
    let report = Arc::clone(first.buses()[0].launcher_report().unwrap());
    let (mut engine, mut processor) = Engine::new(EngineConfig::new(rate), first).unwrap();
    engine.set_loop(Some(64..1_024)).unwrap();
    engine.seek(900).unwrap();
    engine.play().unwrap();
    engine
        .launcher(LauncherAction::Scene(9), LaunchTiming::NextBar)
        .unwrap();
    let mut out = [0.0; 2 * 512];
    assert_eq!(heap_events_during(|| processor.process(&mut out)), 0);
    assert!(out[..124 * 2].iter().all(|sample| *sample == 0.0));
    assert!(out[124 * 2..].iter().any(|sample| *sample != 0.0));
    assert_eq!(report.state().source, LauncherSource::Clip(9));

    let replacement = compile_live(&piece.studio.project, &mut store, &registry(), rate)
        .unwrap()
        .plan;
    let report = Arc::clone(replacement.buses()[0].launcher_report().unwrap());
    engine.swap_plan(replacement).unwrap();
    assert_eq!(heap_events_during(|| processor.process(&mut out)), 0);
    assert_eq!(report.state().source, LauncherSource::Clip(9));
    assert_eq!(engine.collect_retired(), 1);

    piece.studio.run(Command::ClearLauncherSlot { slot });
    let replacement = compile_live(&piece.studio.project, &mut store, &registry(), rate)
        .unwrap()
        .plan;
    let report = Arc::clone(replacement.buses()[0].launcher_report().unwrap());
    engine.swap_plan(replacement).unwrap();
    assert_eq!(heap_events_during(|| processor.process(&mut out)), 0);
    assert_eq!(report.state().source, LauncherSource::Stopped);
    assert_eq!(engine.collect_retired(), 1);
}

#[test]
fn launcher_start_is_atomic_and_uses_the_plan_queued_before_its_first_frame() {
    use purloom_core::LauncherSlot;
    use purloom_engine::{compile_live, LauncherAction, LauncherSource, TRANSPORT_QUEUE_CAPACITY};

    let (mut piece, rate) = (piece(), 48_000);
    let slot = LauncherSlot {
        track: piece.track,
        scene: 9,
    };
    piece.studio.run(Command::CopyToLauncher {
        clip: piece.clip,
        slot,
    });
    let mut store = piece.studio.store(BUDGET);
    let config = EngineConfig {
        commands: 4,
        ..EngineConfig::new(rate)
    };
    for playing in [false, true] {
        let plan = compile_live(&piece.studio.project, &mut store, &registry(), rate)
            .unwrap()
            .plan;
        let report = Arc::clone(plan.buses()[0].launcher_report().unwrap());
        let (mut control, mut pump) = host_pair(
            config,
            PumpConfig::new(DeviceFormat::F32, 2),
            RenderPlan::empty(),
            Arc::new(ManualClock::new(0)),
        )
        .unwrap();
        let telemetry = control.telemetry();
        let scene = LauncherAction::Scene(slot.scene);
        let cue = 100_000;
        let mut out = [0.0_f32; 2 * 512];
        for _ in 0..TRANSPORT_QUEUE_CAPACITY {
            control.stop().unwrap();
        }
        assert_eq!(control.launch_from(cue, scene), Err(EngineError::QueueFull));
        assert!(!control.seek_unapplied());
        assert_eq!(heap_events_during(|| pump.render(&mut out)), 0);
        assert_eq!(telemetry.position(), 0);
        assert!(!telemetry.is_playing());

        if playing {
            control.play().unwrap();
            pump.render(&mut out);
        }
        for _ in 1..config.commands {
            control.set_loop(None).unwrap();
        }
        control.swap_plan(plan).unwrap();
        control.launch_from(cue, scene).unwrap();
        let (down, up) = out.split_at_mut(2 * 480);
        if playing {
            assert_eq!(heap_events_during(|| pump.render(down)), 0);
            assert_eq!(report.state().source, LauncherSource::Arranger);
            assert!(control.seek_unapplied());
        }
        assert_eq!(heap_events_during(|| pump.render(up)), 0);
        assert_eq!(report.state().source, LauncherSource::Clip(slot.scene));
        assert!(!control.seek_unapplied());
        assert!(telemetry.is_playing());
        assert_eq!(telemetry.position(), cue + 32);
        assert!(up.iter().any(|sample| *sample != 0.0));
    }
}
