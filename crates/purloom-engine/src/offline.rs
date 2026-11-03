use crate::{Engine, EngineConfig, EngineError, RenderPlan};

const BLOCK_FRAMES: usize = 512;

/// Renders `frames` interleaved stereo frames through the same processor the audio thread uses.
pub fn render_offline(
    config: EngineConfig,
    plan: RenderPlan,
    frames: usize,
) -> Result<Vec<f32>, EngineError> {
    let (mut engine, mut processor) = Engine::new(config, plan)?;
    engine.play()?;
    let mut out = vec![0.0; frames * 2];
    for block in out.chunks_mut(BLOCK_FRAMES * 2) {
        processor.process(block);
    }
    Ok(out)
}
