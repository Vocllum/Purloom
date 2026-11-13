use std::convert::Infallible;
use std::fmt;

use crate::plan::MAX_PLAN_FRAMES;
use crate::{Engine, EngineConfig, EngineError, ProcessStats, RenderPlan};

const BLOCK_FRAMES: usize = 512;
pub const MAX_RENDER_BLOCK: usize = 1 << 20;

#[derive(Debug, PartialEq, Eq)]
pub enum RenderError<E> {
    Engine(EngineError),
    Sink(E),
}

impl<E: fmt::Display> fmt::Display for RenderError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Engine(error) => error.fmt(f),
            Self::Sink(error) => error.fmt(f),
        }
    }
}

impl<E: std::error::Error + 'static> std::error::Error for RenderError<E> {}

/// Streams `frames` frames from `start` in blocks of `block` frames to `sink`; memory stays at one block.
pub fn render_blocks<E>(
    config: EngineConfig,
    plan: RenderPlan,
    start: i64,
    frames: u64,
    block: usize,
    mut sink: impl FnMut(&[f32]) -> Result<(), E>,
) -> Result<ProcessStats, RenderError<E>> {
    if !(1..=MAX_RENDER_BLOCK).contains(&block) {
        return Err(RenderError::Engine(EngineError::Config));
    }
    if frames > MAX_PLAN_FRAMES as u64 {
        return Err(RenderError::Engine(EngineError::Seek));
    }
    let (mut engine, mut processor) = Engine::new(config, plan).map_err(RenderError::Engine)?;
    engine.seek(start).map_err(RenderError::Engine)?;
    processor.process(&mut []);
    engine.play().map_err(RenderError::Engine)?;
    let capacity = usize::try_from(frames).map_or(block, |frames| frames.min(block));
    let mut buffer = vec![0.0; capacity * 2];
    let mut left = frames;
    while left > 0 {
        let span = usize::try_from(left).map_or(capacity, |left| left.min(capacity));
        let chunk = &mut buffer[..span * 2];
        processor.process(chunk);
        sink(chunk).map_err(RenderError::Sink)?;
        left -= span as u64;
    }
    Ok(processor.stats())
}

/// Renders `frames` interleaved stereo frames through the same processor the audio thread uses.
pub fn render_offline(
    config: EngineConfig,
    plan: RenderPlan,
    frames: usize,
) -> Result<Vec<f32>, EngineError> {
    let samples = frames.checked_mul(2).ok_or(EngineError::Config)?;
    let mut out = Vec::with_capacity(samples);
    let rendered = render_blocks(
        config,
        plan,
        0,
        frames as u64,
        BLOCK_FRAMES,
        |block| -> Result<(), Infallible> {
            out.extend_from_slice(block);
            Ok(())
        },
    );
    match rendered {
        Ok(_) => Ok(out),
        Err(RenderError::Engine(error)) => Err(error),
        Err(RenderError::Sink(never)) => match never {},
    }
}
