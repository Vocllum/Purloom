use std::path::Path;
use std::sync::Arc;

use purloom_core::Project;
use purloom_engine::MonotonicClock;

use super::{LiveConfig, LivePlayback, PlaybackPort};
use crate::audio::NullAudioBackend;

pub(crate) fn null_playback(folder: &Path, project: &Project) -> Box<dyn PlaybackPort> {
    let clock = Arc::new(MonotonicClock::new());
    let mut config = LiveConfig::new(
        Box::new(|| Ok(Box::new(NullAudioBackend::default()))),
        clock,
        folder.to_path_buf(),
    );
    config.muted = true;
    Box::new(LivePlayback::start(config, project))
}
