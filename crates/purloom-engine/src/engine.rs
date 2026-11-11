use std::fmt;
use std::ops::Range;

use rtrb::{Consumer, Producer, RingBuffer};

use crate::processor::{Command, LoopRange};
use crate::{Processor, RenderPlan};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EngineConfig {
    pub sample_rate: u32,
    pub voices: usize,
    pub commands: usize,
    pub plans_in_flight: usize,
}

impl EngineConfig {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate,
            voices: 64,
            commands: 64,
            plans_in_flight: 4,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineError {
    Config,
    QueueFull,
    PlanBacklog,
    Seek,
    LoopRange,
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Config => "sample rate, voices and queue sizes must be positive",
            Self::QueueFull => "the audio thread has not drained earlier commands",
            Self::PlanBacklog => "too many replaced plans are waiting to be collected",
            Self::Seek => "the playhead cannot move before frame 0",
            Self::LoopRange => "a loop must start at or after frame 0 and end after it starts",
        })
    }
}

impl std::error::Error for EngineError {}

pub struct Engine {
    commands: Producer<Command>,
    retired: Consumer<Box<RenderPlan>>,
    in_flight: usize,
    max_in_flight: usize,
}

impl Engine {
    pub fn new(config: EngineConfig, plan: RenderPlan) -> Result<(Self, Processor), EngineError> {
        if config.sample_rate == 0
            || config.voices == 0
            || config.commands == 0
            || config.plans_in_flight == 0
        {
            return Err(EngineError::Config);
        }
        let (commands, command_queue) = RingBuffer::new(config.commands);
        let (retire_queue, retired) = RingBuffer::new(config.plans_in_flight);
        let processor = Processor::new(config, Box::new(plan), command_queue, retire_queue);
        let engine = Self {
            commands,
            retired,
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
        if frame < 0 {
            return Err(EngineError::Seek);
        }
        self.send(Command::Seek(frame))
    }

    pub fn set_loop(&mut self, range: Option<Range<i64>>) -> Result<(), EngineError> {
        let range = match range {
            Some(range) if range.start < 0 || range.end <= range.start => {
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

    /// Fails with `PlanBacklog` until enough replaced plans have been collected.
    pub fn swap_plan(&mut self, plan: RenderPlan) -> Result<(), EngineError> {
        self.collect_retired();
        if self.in_flight == self.max_in_flight {
            return Err(EngineError::PlanBacklog);
        }
        self.send(Command::Swap(Box::new(plan)))?;
        self.in_flight += 1;
        Ok(())
    }

    /// Drops plans the audio thread has replaced and returns how many were collected.
    pub fn collect_retired(&mut self) -> usize {
        let mut collected = 0;
        while self.retired.pop().is_ok() {
            collected += 1;
        }
        self.in_flight -= collected;
        collected
    }

    pub fn plans_in_flight(&self) -> usize {
        self.in_flight
    }

    fn send(&mut self, command: Command) -> Result<(), EngineError> {
        self.commands
            .push(command)
            .map_err(|_| EngineError::QueueFull)
    }
}
