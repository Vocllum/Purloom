mod common;
mod graph_common;

use std::cell::RefCell;
use std::sync::Arc;

use common::RATE;
use purloom_devices::{
    Caps, Io, ModuleDef, ModuleDescription, ModuleRuntime, ParameterSet, ScopeCap,
};
use purloom_engine::{
    transport_queue, DeviceFormat, DeviceSample, Engine, EngineConfig, EngineError, GraphPlan,
    ManualClock, MidiPorts, ModuleRegistry, PlanBus, Processor, Pump, PumpConfig, RenderPlan,
    Transport, ROOT_AUDIO_IN, ROOT_AUDIO_OUT, ROOT_NOTES,
};

const CUE: i64 = 700;
const FIRST_SEEK: i64 = 1_000;
const LAST_SEEK: i64 = FIRST_SEEK + 1;

thread_local! {
    static REFILL: RefCell<Option<(Engine, RefillCommand)>> = const { RefCell::new(None) };
}

enum RefillCommand {
    Seek(i64),
    Arm(u64),
}

const REFILL_KIND: &str = "test.refill";

struct Refill;

impl ModuleRuntime for Refill {
    fn process(&mut self, _io: &mut Io<'_>) {}

    fn reset(&mut self) {}

    fn adopt(&mut self, _previous: &mut dyn ModuleRuntime) -> bool {
        REFILL.with_borrow_mut(|refill| {
            let (engine, command) = refill.as_mut().unwrap();
            match command {
                RefillCommand::Seek(frame) => {
                    engine.seek(*frame).unwrap();
                    *frame += 1;
                }
                RefillCommand::Arm(bus) => engine.arm(Some(*bus)).unwrap(),
            }
        });
        true
    }
}

fn register_refill(registry: &mut ModuleRegistry) {
    let caps = Caps {
        scope: ScopeCap::Global,
        latency_frames: 0,
        cost: 1,
        state_bytes: 0,
    };
    registry
        .register_module(ModuleDef {
            description: ModuleDescription::new(
                REFILL_KIND,
                1,
                vec![],
                ParameterSet::new(vec![]).unwrap(),
                caps,
            )
            .unwrap(),
            build: |_| Box::new(Refill),
        })
        .unwrap();
}

fn plan(level: f32) -> RenderPlan {
    let mut registry = ModuleRegistry::new();
    register_refill(&mut registry);
    let graph = graph_common::flat(
        vec![graph_common::node(1, REFILL_KIND)],
        vec![graph_common::wire(
            1,
            (None, ROOT_AUDIO_IN),
            (None, ROOT_AUDIO_OUT),
            1.0,
        )],
    );
    let graph = GraphPlan::build(&graph, &registry, RATE).plan;
    let mut bus = common::bus(
        1,
        vec![common::whole(&common::mono(&[level; 512]), CUE)],
        [1.0; 2],
    );
    bus.graph = Some(Box::new(graph));
    common::plan(vec![bus])
}

fn queued_swaps() -> (Engine, Processor) {
    let config = EngineConfig {
        commands: 3,
        ..common::config()
    };
    let (mut engine, processor) = Engine::new(config, plan(0.0)).unwrap();
    engine.swap_plan(plan(0.0)).unwrap();
    engine.swap_plan(plan(0.5)).unwrap();
    (engine, processor)
}

fn refill_two_callbacks(engine: Engine, mut callback: impl FnMut(usize)) -> Engine {
    REFILL.set(Some((engine, RefillCommand::Seek(FIRST_SEEK))));
    callback(0);
    let engine = REFILL.with_borrow_mut(|slot| {
        let (engine, RefillCommand::Seek(next)) = slot.as_mut().unwrap() else {
            unreachable!();
        };
        assert_eq!(*next, FIRST_SEEK + 1);
        assert_eq!(engine.collect_retired(), 1);
        slot.take().unwrap().0
    });
    REFILL.set(Some((engine, RefillCommand::Seek(LAST_SEEK))));
    callback(1);
    let (mut engine, RefillCommand::Seek(next)) = REFILL.take().unwrap() else {
        unreachable!();
    };
    assert_eq!(next, LAST_SEEK + 1);
    engine.set_loop(None).unwrap();
    engine.seek(0).unwrap();
    assert_eq!(engine.seek(0), Err(EngineError::QueueFull));
    assert_eq!(engine.collect_retired(), 1);
    engine
}

#[test]
fn processor_applies_only_the_entry_batch_and_leaves_refills_in_fifo_order() {
    let (engine, mut processor) = queued_swaps();
    let mut engine = refill_two_callbacks(engine, |step| {
        if step == 0 {
            processor.process_with(&mut [], &[]);
            assert_eq!(processor.position(), 0);
        } else {
            processor.process(&mut []);
            assert_eq!(processor.position(), FIRST_SEEK);
        }
    });
    processor.process(&mut []);
    assert_eq!(processor.position(), 0);
    engine.seek(0).unwrap();
}

fn check_pump<T: DeviceSample + Default + PartialEq>(channels: u16) {
    let (engine, processor) = queued_swaps();
    let config = PumpConfig {
        stage_frames: 127,
        ..PumpConfig::new(T::FORMAT, channels)
    };
    let (mut sender, receiver) = transport_queue(2);
    let mut pump = Pump::new(processor, RATE, config, Arc::new(ManualClock::new(0)))
        .unwrap()
        .with_transport(receiver);
    let telemetry = pump.telemetry();
    sender.send(Transport::Seek(CUE)).unwrap();
    sender.send(Transport::Play).unwrap();

    let mut out = vec![T::default(); 512 * usize::from(channels)];
    let mut engine = refill_two_callbacks(engine, |step| {
        pump.render(&mut out);
        if step == 0 {
            assert_eq!(telemetry.position(), CUE + 512);
            assert!(telemetry.is_playing());
            assert_eq!(telemetry.ramped_frames(), 480);
        } else {
            assert_eq!(telemetry.position(), FIRST_SEEK + 512);
            assert!(out[0] != T::default());
        }
    });
    pump.render(&mut out);
    assert_eq!(telemetry.position(), 512);
    engine.seek(0).unwrap();
}

#[test]
fn physical_callbacks_share_one_batch_across_ramps_and_format_staging() {
    check_pump::<f32>(2);
    check_pump::<f32>(1);
    check_pump::<i16>(2);
}

fn midi_bus(registry: &ModuleRegistry, id: u64, target: [f32; 2], connected: bool) -> PlanBus {
    let nodes = vec![
        graph_common::node(1, REFILL_KIND),
        graph_common::node(2, "test.gate"),
    ];
    let wires = if connected {
        vec![
            graph_common::wire(1, (None, ROOT_NOTES), (Some(2), "ev"), 1.0),
            graph_common::wire(2, (Some(2), "out"), (None, ROOT_AUDIO_OUT), 1.0),
        ]
    } else {
        Vec::new()
    };
    let graph = GraphPlan::build(&graph_common::flat(nodes, wires), registry, RATE);
    assert!(graph.diagnostics.is_empty(), "{:?}", graph.diagnostics);
    common::bus(id, Vec::new(), target).with_graph(Box::new(graph.plan), graph.live)
}

#[test]
fn a_bus_swap_and_its_arm_route_midi_until_the_next_callback_takes_the_new_arm() {
    let mut registry = graph_common::registry();
    register_refill(&mut registry);
    let (left, right) = (1, 2);
    let plan = common::plan(vec![
        midi_bus(&registry, left, [1.0, 0.0], false),
        midi_bus(&registry, right, [0.0, 1.0], true),
    ]);
    let engine_config = EngineConfig {
        commands: 2,
        ..common::config()
    };
    let (mut engine, processor) = Engine::new(engine_config, plan).unwrap();
    let config = PumpConfig {
        stage_frames: 127,
        ..PumpConfig::new(DeviceFormat::F32, 3)
    };
    let clock = Arc::new(ManualClock::new(0));
    let (mut transport, receiver) = transport_queue(1);
    let pump = Pump::new(processor, RATE, config, clock.clone()).unwrap();
    let (mut ports, midi) = MidiPorts::new(clock.clone(), pump.telemetry());
    let mut notes = ports.take_sender(0).unwrap();
    let mut pump = pump
        .with_transport(receiver)
        .with_midi(midi)
        .without_midi_fallback();
    pump.render(&mut [0.0; 3]);

    engine
        .swap_bus(RATE, midi_bus(&registry, left, [1.0, 0.0], true))
        .unwrap();
    engine.arm(Some(left)).unwrap();
    transport.send(Transport::Play).unwrap();
    clock.advance(10_500_000);
    notes.push_raw(&[0x90, 60, 100]);
    let mut output = [0.0; 512 * 3];
    REFILL.set(Some((engine, RefillCommand::Arm(right))));
    pump.render(&mut output);
    let (mut engine, _) = REFILL.take().unwrap();
    assert_eq!(engine.collect_retired(), 1);
    assert!(output[..504 * 3].iter().all(|sample| *sample == 0.0));
    let first_note = &output[504 * 3..];
    assert!(first_note.chunks_exact(3).all(|frame| frame[0] > 0.0));
    assert!(first_note.chunks_exact(3).all(|frame| frame[1] == 0.0));

    notes.push_raw(&[0x90, 64, 100]);
    pump.render(&mut output);
    assert!(output.chunks_exact(3).all(|frame| frame[0] == 0.0));
    assert!(output.chunks_exact(3).all(|frame| frame[1] > 0.0));
}
