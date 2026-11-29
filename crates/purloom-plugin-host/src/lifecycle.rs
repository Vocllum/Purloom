use crate::types::{PluginError, WorkerGeneration};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PluginLifecycleState {
    Unloaded,
    Discovered,
    Loaded,
    Initialized,
    Activated {
        rate: u32,
        min_frames: u32,
        max_frames: u32,
    },
    Processing,
    Deactivated,
    Destroyed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LatencyNotifyOutcome {
    Applied,
    RequestRestart,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlushOutcome {
    ExecuteImmediate,
    ScheduledNextAudioBlock,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LifecycleMachine {
    state: PluginLifecycleState,
    active_config: Option<(u32, u32, u32)>,
    faulted: Option<WorkerGeneration>,
    entry_initialized: bool,
    must_call_plugin_destroy: bool,
    pending_restart: bool,
    pending_flush: bool,
}

impl Default for LifecycleMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl LifecycleMachine {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: PluginLifecycleState::Unloaded,
            active_config: None,
            faulted: None,
            entry_initialized: false,
            must_call_plugin_destroy: false,
            pending_restart: false,
            pending_flush: false,
        }
    }

    #[must_use]
    pub const fn state(&self) -> PluginLifecycleState {
        self.state
    }

    #[must_use]
    pub const fn faulted_generation(&self) -> Option<WorkerGeneration> {
        self.faulted
    }

    #[must_use]
    pub const fn is_faulted(&self) -> bool {
        self.faulted.is_some()
    }

    #[must_use]
    pub const fn should_call_entry_deinit(&self) -> bool {
        self.entry_initialized
    }

    #[must_use]
    pub const fn must_call_plugin_destroy(&self) -> bool {
        self.must_call_plugin_destroy
    }

    #[must_use]
    pub const fn pending_restart(&self) -> bool {
        self.pending_restart
    }

    #[must_use]
    pub const fn pending_flush(&self) -> bool {
        self.pending_flush
    }

    pub fn consume_pending_flush(&mut self) -> bool {
        let had = self.pending_flush;
        self.pending_flush = false;
        had
    }

    pub fn clear_pending_restart(&mut self) {
        self.pending_restart = false;
    }

    pub fn on_entry_init(&mut self, ok: bool) -> Result<(), PluginError> {
        if ok {
            self.entry_initialized = true;
            Ok(())
        } else {
            self.entry_initialized = false;
            Err(PluginError::InitFailed(
                "clap_plugin_entry::init returned false".to_owned(),
            ))
        }
    }

    pub fn mark_discovered(&mut self) -> Result<(), PluginError> {
        match self.state {
            PluginLifecycleState::Unloaded => {
                self.state = PluginLifecycleState::Discovered;
                Ok(())
            }
            other => Err(PluginError::InvalidState {
                expected: "Unloaded",
                actual: format!("{other:?}"),
            }),
        }
    }

    pub fn mark_loaded(&mut self) -> Result<(), PluginError> {
        match self.state {
            PluginLifecycleState::Unloaded | PluginLifecycleState::Discovered => {
                self.state = PluginLifecycleState::Loaded;
                Ok(())
            }
            other => Err(PluginError::InvalidState {
                expected: "Unloaded or Discovered",
                actual: format!("{other:?}"),
            }),
        }
    }

    pub fn on_plugin_init(&mut self, ok: bool) -> Result<(), PluginError> {
        match self.state {
            PluginLifecycleState::Loaded => {
                if ok {
                    self.state = PluginLifecycleState::Initialized;
                    self.must_call_plugin_destroy = false;
                    Ok(())
                } else {
                    self.state = PluginLifecycleState::Destroyed;
                    self.must_call_plugin_destroy = true;
                    Err(PluginError::InitFailed(
                        "clap_plugin::init returned false".to_owned(),
                    ))
                }
            }
            other => Err(PluginError::InvalidState {
                expected: "Loaded",
                actual: format!("{other:?}"),
            }),
        }
    }

    pub fn activate(
        &mut self,
        rate: u32,
        min_frames: u32,
        max_frames: u32,
    ) -> Result<(), PluginError> {
        if let Some(gen) = self.faulted {
            return Err(PluginError::WorkerCrashed {
                generation: gen,
                reason: "cannot activate faulted instance".to_owned(),
            });
        }
        if rate == 0 || min_frames == 0 || min_frames > max_frames {
            return Err(PluginError::ActivationFailed {
                rate,
                min_frames,
                max_frames,
                reason: "invalid sample rate or frame range".to_owned(),
            });
        }
        match self.state {
            PluginLifecycleState::Initialized | PluginLifecycleState::Deactivated => {
                self.active_config = Some((rate, min_frames, max_frames));
                self.state = PluginLifecycleState::Activated {
                    rate,
                    min_frames,
                    max_frames,
                };
                Ok(())
            }
            other => Err(PluginError::InvalidState {
                expected: "Initialized or Deactivated",
                actual: format!("{other:?}"),
            }),
        }
    }

    pub fn on_start_processing(&mut self, ok: bool) -> Result<(), PluginError> {
        if let Some(gen) = self.faulted {
            return Err(PluginError::WorkerCrashed {
                generation: gen,
                reason: "cannot start processing on faulted instance".to_owned(),
            });
        }
        match self.state {
            PluginLifecycleState::Activated { .. } => {
                if ok {
                    self.state = PluginLifecycleState::Processing;
                    Ok(())
                } else {
                    Err(PluginError::StartProcessingFailed)
                }
            }
            other => Err(PluginError::InvalidState {
                expected: "Activated",
                actual: format!("{other:?}"),
            }),
        }
    }

    pub fn stop_processing(&mut self) -> Result<(), PluginError> {
        match (self.state, self.active_config) {
            (PluginLifecycleState::Processing, Some((rate, min_frames, max_frames))) => {
                self.state = PluginLifecycleState::Activated {
                    rate,
                    min_frames,
                    max_frames,
                };
                Ok(())
            }
            (other, _) => Err(PluginError::InvalidState {
                expected: "Processing",
                actual: format!("{other:?}"),
            }),
        }
    }

    pub fn deactivate(&mut self) -> Result<(), PluginError> {
        match self.state {
            PluginLifecycleState::Activated { .. } => {
                self.active_config = None;
                self.state = PluginLifecycleState::Deactivated;
                Ok(())
            }
            other => Err(PluginError::InvalidState {
                expected: "Activated",
                actual: format!("{other:?}"),
            }),
        }
    }

    pub fn destroy(&mut self) -> Result<(), PluginError> {
        match self.state {
            PluginLifecycleState::Loaded
            | PluginLifecycleState::Initialized
            | PluginLifecycleState::Deactivated => {
                self.state = PluginLifecycleState::Destroyed;
                self.must_call_plugin_destroy = true;
                Ok(())
            }
            PluginLifecycleState::Activated { .. } | PluginLifecycleState::Processing
                if self.faulted.is_some() =>
            {
                self.state = PluginLifecycleState::Destroyed;
                self.must_call_plugin_destroy = true;
                Ok(())
            }
            PluginLifecycleState::Destroyed => Ok(()),
            other => Err(PluginError::InvalidState {
                expected: "Loaded, Initialized, or Deactivated",
                actual: format!("{other:?}"),
            }),
        }
    }

    pub fn mark_faulted(&mut self, generation: WorkerGeneration) {
        self.faulted = Some(generation);
    }

    pub fn clear_fault(&mut self) {
        self.faulted = None;
    }

    pub fn on_latency_changed(&mut self, in_activate_transition: bool) -> LatencyNotifyOutcome {
        if in_activate_transition && matches!(self.state, PluginLifecycleState::Activated { .. }) {
            LatencyNotifyOutcome::Applied
        } else {
            self.pending_restart = true;
            LatencyNotifyOutcome::RequestRestart
        }
    }

    pub fn request_flush(&mut self, on_audio_thread: bool) -> Result<FlushOutcome, PluginError> {
        if on_audio_thread {
            return Err(PluginError::InvalidState {
                expected: "non-audio thread for request_flush",
                actual: "audio thread".to_owned(),
            });
        }
        match self.state {
            PluginLifecycleState::Processing => {
                self.pending_flush = true;
                Ok(FlushOutcome::ScheduledNextAudioBlock)
            }
            PluginLifecycleState::Initialized
            | PluginLifecycleState::Activated { .. }
            | PluginLifecycleState::Deactivated => {
                self.pending_flush = false;
                Ok(FlushOutcome::ExecuteImmediate)
            }
            other => Err(PluginError::InvalidState {
                expected: "Initialized, Activated, Processing, or Deactivated",
                actual: format!("{other:?}"),
            }),
        }
    }
}
