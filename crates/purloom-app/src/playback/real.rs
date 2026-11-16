use std::path::Path;
use std::sync::Arc;

use purloom_core::Project;
use purloom_engine::MonotonicClock;

use super::{LiveConfig, LivePlayback, PlaybackPort};
use crate::play::{real_backend, real_midi};

pub(crate) fn real_playback(folder: &Path, project: &Project) -> Box<dyn PlaybackPort> {
    let clock = Arc::new(MonotonicClock::new());
    let mut config = LiveConfig::new(Box::new(real_backend), clock, folder.to_path_buf());
    config.midi = Box::new(|| real_midi().0);
    Box::new(LivePlayback::start(config, project))
}
