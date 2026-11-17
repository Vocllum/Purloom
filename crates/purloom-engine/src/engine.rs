use std::fmt;
use std::ops::Range;

use rtrb::{Consumer, Producer, RingBuffer};

use crate::live::LiveConfig;
use crate::plan::{check_target, MAX_ENGINE_RATE, MAX_PLAN_FRAMES, MIN_ENGINE_RATE};
use crate::processor::{Command, LoopRange, Retired};
use crate::{PlanBus, Processor, RenderPlan};

pub const MAX_SCRATCH_FRAMES: usize = 1 << 16;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EngineConfig {
    pub sample_rate: u32,
    pub voices: usize,
    pub commands: usize,
    /// Most plan and bus swaps whose replaced item `collect_retired` has not freed yet.
    pub plans_in_flight: usize,
    pub scratch_frames: usize,
    pub live: LiveConfig,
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
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineError {
    Config,
    QueueFull,
    PlanBacklog,
    PlanRate,
    Seek,
    LoopRange,
    BusInvalid,
    BusTarget,
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Config => {
                "sample rate must be 8000 to 384000 Hz, voices and queue sizes must be positive, scratch frames 1 to 65536, live gain finite and not negative, live pan between -1 and 1"
            }
            Self::QueueFull => "the audio thread has not drained earlier commands",
            Self::PlanBacklog => "too many replaced plans or buses are waiting to be collected",
            Self::PlanRate => "the plan was compiled for another sample rate than the engine's",
            Self::Seek => "the playhead must stay between frame 0 and 2^40",
            Self::LoopRange => "a loop must start at or after frame 0 and end after it starts, by frame 2^40",
            Self::BusInvalid => {
                "a bus must agree with its clips and carry finite multipliers that are not negative"
            }
            Self::BusTarget => "bus multipliers must be finite and not negative",
        })
    }
}

impl std::error::Error for EngineError {}

pub struct Engine {
    commands: Producer<Command>,
    retired: Consumer<Retired>,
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
        let processor = Processor::new(config, Box::new(plan), command_queue, retire_queue);
        let engine = Self {
            commands,
            retired,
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

    pub fn arm(&mut self, bus: Option<u64>) -> Result<(), EngineError> {
        self.send(Command::Arm(bus))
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

    /// Fails with `PlanBacklog` until enough replaced plans and buses have been collected.
    pub fn swap_plan(&mut self, plan: RenderPlan) -> Result<(), EngineError> {
        check_rate(&plan, self.sample_rate)?;
        self.collect_retired();
        if self.in_flight == self.max_in_flight {
            return Err(EngineError::PlanBacklog);
        }
        self.send(Command::Swap(Box::new(plan)))?;
        self.in_flight += 1;
        Ok(())
    }

    /// `rate` is the rate the bus was compiled for; fails with `PlanBacklog` like `swap_plan`.
    pub fn swap_bus(&mut self, rate: u32, bus: PlanBus) -> Result<(), EngineError> {
        if rate != self.sample_rate {
            return Err(EngineError::PlanRate);
        }
        bus.validate().map_err(|_| EngineError::BusInvalid)?;
        self.collect_retired();
        if self.in_flight == self.max_in_flight {
            return Err(EngineError::PlanBacklog);
        }
        self.send(Command::Bus(Box::new(bus)))?;
        self.in_flight += 1;
        Ok(())
    }

    pub fn set_bus_target(&mut self, bus: u64, target: [f32; 2]) -> Result<(), EngineError> {
        check_target(target).map_err(|_| EngineError::BusTarget)?;
        self.send(Command::BusTarget { id: bus, target })
    }

    /// Drops plans and buses the audio thread has replaced and returns how many were collected.
    pub fn collect_retired(&mut self) -> usize {
        let mut collected = 0;
        while let Ok(item) = self.retired.pop() {
            match item {
                Retired::Plan(plan) => drop(plan),
                Retired::Bus(bus) => drop(bus),
            }
            collected += 1;
        }
        self.in_flight -= collected;
        collected
    }

    /// Plan and bus swaps sent whose replaced item `collect_retired` has not freed yet.
    pub fn plans_in_flight(&self) -> usize {
        self.in_flight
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
