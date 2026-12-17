use std::fmt;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use rtrb::{Consumer, Producer, RingBuffer};

use crate::graph::LaneTable;
use crate::launcher::{LaunchTiming, LauncherAction};
use crate::live::LiveConfig;
use crate::plan::{check_target, LaneSlot, MAX_ENGINE_RATE, MAX_PLAN_FRAMES, MIN_ENGINE_RATE};
use crate::processor::{Command, LoopRange, Retired};
use crate::scheduler::MAX_DAG_WORKERS;
use crate::{BusMix, EventTable, PlanBus, Processor, RenderPlan};

pub const MAX_SCRATCH_FRAMES: usize = 1 << 16;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EngineConfig {
    pub sample_rate: u32,
    pub voices: usize,
    /// Engine queue capacity and maximum engine commands applied per callback.
    pub commands: usize,
    /// Most plan, bus and table swaps whose replaced item `collect_retired` has not freed yet.
    pub plans_in_flight: usize,
    pub scratch_frames: usize,
    pub live: LiveConfig,
    pub dag_workers: usize,
}

impl EngineConfig {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate,
            voices: 64,
            commands: 64,
            plans_in_flight: 4,
            scratch_frames: 1024,
            live: LiveConfig::default(),
            dag_workers: 1,
        }
    }

    pub fn with_dag_workers(mut self, workers: usize) -> Self {
        self.dag_workers = workers.clamp(1, MAX_DAG_WORKERS);
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineError {
    Config,
    QueueFull,
    CountInUnavailable,
    PlanBacklog,
    PlanRate,
    Seek,
    LoopRange,
    BusInvalid,
    BusTarget,
    BusMix,
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Config => {
                "sample rate must be 8000 to 384000 Hz, voices and queue sizes must be positive, scratch frames 1 to 65536, live gain finite and not negative, live pan between -1 and 1"
            }
            Self::QueueFull => "the audio thread has not drained earlier commands",
            Self::CountInUnavailable => "count-in needs a fresh request, a stopped transport and an audible monitor output",
            Self::PlanBacklog => "too many replaced plans, buses or tables are waiting to be collected",
            Self::PlanRate => "the plan was compiled for another sample rate than the engine's",
            Self::Seek => "the playhead must stay between frame 0 and 2^40",
            Self::LoopRange => "a loop must start at or after frame 0 and end after it starts, by frame 2^40",
            Self::BusInvalid => {
                "a bus must agree with its clips and carry finite multipliers that are not negative"
            }
            Self::BusTarget => "bus multipliers must be finite and not negative",
            Self::BusMix => "bus gain must be finite and not negative and pan between -1 and 1",
        })
    }
}

impl std::error::Error for EngineError {}

pub struct Engine {
    commands: Producer<Command>,
    retired: Consumer<Retired>,
    retired_audio: Consumer<crate::bus::clip_switch::RetiredAudio>,
    fading_audio: Arc<AtomicBool>,
    sample_rate: u32,
    in_flight: usize,
    max_in_flight: usize,
}

impl Engine {
    pub fn new(config: EngineConfig, plan: RenderPlan) -> Result<(Self, Processor), EngineError> {
        if !(MIN_ENGINE_RATE..=MAX_ENGINE_RATE).contains(&config.sample_rate)
            || config.voices == 0
            || config.commands == 0
            || config.plans_in_flight == 0
            || !(1..=MAX_SCRATCH_FRAMES).contains(&config.scratch_frames)
            || !config.live.is_valid()
        {
            return Err(EngineError::Config);
        }
        check_rate(&plan, config.sample_rate)?;
        let (commands, command_queue) = RingBuffer::new(config.commands);
        let (retire_queue, retired) = RingBuffer::new(config.plans_in_flight);
        let (return_audio, retired_audio) = RingBuffer::new(256);
        let fading_audio = Arc::new(AtomicBool::new(false));
        let processor = Processor::new(
            config,
            Box::new(plan),
            command_queue,
            retire_queue,
            return_audio,
            Arc::clone(&fading_audio),
        );
        let engine = Self {
            commands,
            retired,
            retired_audio,
            fading_audio,
            sample_rate: config.sample_rate,
            in_flight: 0,
            max_in_flight: config.plans_in_flight,
        };
        Ok((engine, processor))
    }

    pub fn play(&mut self) -> Result<(), EngineError> {
        self.send(Command::Play)
    }

    pub fn stop(&mut self) -> Result<(), EngineError> {
        self.send(Command::Stop)
    }

    pub fn seek(&mut self, frame: i64) -> Result<(), EngineError> {
        if !(0..=MAX_PLAN_FRAMES).contains(&frame) {
            return Err(EngineError::Seek);
        }
        self.send(Command::Seek(frame))
    }

    pub fn launcher(
        &mut self,
        action: LauncherAction,
        timing: LaunchTiming,
    ) -> Result<(), EngineError> {
        self.send(Command::Launcher(action, timing))
    }

    pub fn arm(&mut self, bus: Option<u64>) -> Result<(), EngineError> {
        self.arm_routed(bus, 0)
    }

    pub(crate) fn arm_routed(&mut self, bus: Option<u64>, route: u64) -> Result<(), EngineError> {
        self.send(Command::Arm(bus, route))
    }

    pub fn set_loop(&mut self, range: Option<Range<i64>>) -> Result<(), EngineError> {
        let range = match range {
            Some(range)
                if range.start < 0 || range.end <= range.start || range.end > MAX_PLAN_FRAMES =>
            {
                return Err(EngineError::LoopRange)
            }
            Some(range) => Some(LoopRange {
                start: range.start,
                end: range.end,
            }),
            None => None,
        };
        self.send(Command::Loop(range))
    }

    /// Fails with `PlanBacklog` until enough replaced plans, buses and tables have been collected.
    pub fn swap_plan(&mut self, plan: RenderPlan) -> Result<(), EngineError> {
        check_rate(&plan, self.sample_rate)?;
        self.send_retiring(Command::Swap(Box::new(plan)))
    }

    /// `rate` is the rate the bus was compiled for; fails with `PlanBacklog` like `swap_plan`.
    pub fn swap_bus(&mut self, rate: u32, bus: PlanBus) -> Result<(), EngineError> {
        if rate != self.sample_rate {
            return Err(EngineError::PlanRate);
        }
        bus.validate().map_err(|_| EngineError::BusInvalid)?;
        self.send_retiring(Command::Bus(Box::new(bus)))
    }

    /// Fails with `PlanBacklog` like `swap_plan`; a table for an unknown bus is counted, not an error.
    pub fn swap_events(&mut self, bus: u64, table: EventTable) -> Result<(), EngineError> {
        self.send_retiring(Command::Events {
            bus,
            table: Box::new(crate::hosted_notes::EventSwap::new(table)),
        })
    }

    /// `None` removes the lane; fails with `PlanBacklog` like `swap_plan`.
    pub fn swap_lanes(
        &mut self,
        bus: u64,
        slot: LaneSlot,
        table: Option<LaneTable>,
    ) -> Result<(), EngineError> {
        let table = Box::new(table.unwrap_or_default());
        self.send_retiring(Command::Lanes { bus, slot, table })
    }

    pub fn set_bus_plugins(
        &mut self,
        bus: u64,
        slots: Vec<crate::HostedPluginSlot>,
    ) -> Result<(), EngineError> {
        self.send_retiring(Command::BusPlugins { bus, slots })
    }

    pub fn set_bus_target(&mut self, bus: u64, target: [f32; 2]) -> Result<(), EngineError> {
        check_target(target).map_err(|_| EngineError::BusTarget)?;
        self.send(Command::BusTarget { id: bus, target })
    }

    pub fn set_bus_mix(&mut self, bus: u64, mix: BusMix) -> Result<(), EngineError> {
        if !mix.is_valid() {
            return Err(EngineError::BusMix);
        }
        self.send(Command::BusMix { id: bus, mix })
    }

    /// Drops plans, buses and tables the audio thread has replaced and returns how many were collected.
    pub fn collect_retired(&mut self) -> usize {
        let mut collected = 0;
        while let Ok(item) = self.retired.pop() {
            match item {
                Retired::Plan(plan) => drop(plan),
                Retired::Bus(bus) => drop(bus),
                Retired::Events(table) => drop(table),
                Retired::Lanes(table) => drop(table),
                Retired::Plugins(slots) => drop(slots),
            }
            collected += 1;
        }
        for _ in 0..self.retired_audio.slots() {
            let _ = self.retired_audio.pop();
        }
        self.in_flight -= collected;
        collected
    }

    /// Old clip or launcher audio may outlive its plan, first in a fade and then in the return queue.
    pub fn audio_releases_pending(&self) -> bool {
        self.fading_audio.load(Ordering::Acquire) || !self.retired_audio.is_empty()
    }

    /// Swaps of plans, buses and tables sent whose replaced item `collect_retired` has not freed yet.
    pub fn plans_in_flight(&self) -> usize {
        self.in_flight
    }

    fn send_retiring(&mut self, command: Command) -> Result<(), EngineError> {
        self.collect_retired();
        if self.in_flight == self.max_in_flight {
            return Err(EngineError::PlanBacklog);
        }
        self.send(command)?;
        self.in_flight += 1;
        Ok(())
    }

    fn send(&mut self, command: Command) -> Result<(), EngineError> {
        self.commands
            .push(command)
            .map_err(|_| EngineError::QueueFull)
    }
}

fn check_rate(plan: &RenderPlan, sample_rate: u32) -> Result<(), EngineError> {
    match plan.rate {
        Some(rate) if rate != sample_rate => Err(EngineError::PlanRate),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dag_workers_defaults_to_one_and_clamps_to_bounds() {
        let cfg = EngineConfig::new(48_000);
        assert_eq!(cfg.dag_workers, 1);
        assert_eq!(cfg.with_dag_workers(0).dag_workers, 1);
        assert_eq!(cfg.with_dag_workers(4).dag_workers, 4);
        assert_eq!(
            cfg.with_dag_workers(MAX_DAG_WORKERS + 100).dag_workers,
            MAX_DAG_WORKERS
        );
    }
}
