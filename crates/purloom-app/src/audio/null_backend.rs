use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use purloom_engine::{BufferCaps, BufferChoice, CapRange, Choice, DeviceCaps, DeviceFormat, Pump};

use super::backend::{Backend, BackendError, EventSink, RunningStream};
use super::selector::DeviceSelector;

/// Silent audio backend driving `Pump::render` on a paced background thread with no hardware output.
#[derive(Clone, Copy, Debug)]
pub struct NullAudioBackend {
    rate: u32,
    buffer_frames: u32,
}

impl Default for NullAudioBackend {
    fn default() -> Self {
        Self {
            rate: 48_000,
            buffer_frames: 512,
        }
    }
}

impl NullAudioBackend {
    pub fn new(rate: u32, buffer_frames: u32) -> Self {
        Self {
            rate: rate.max(8_000),
            buffer_frames: buffer_frames.clamp(64, 4096),
        }
    }
}

struct NullStream {
    stop: Arc<AtomicBool>,
    released: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl RunningStream for NullStream {
    fn released(&self) -> bool {
        self.released.load(Ordering::Acquire)
    }
}

impl Drop for NullStream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

impl Backend for NullAudioBackend {
    fn probe(&mut self, _selector: &DeviceSelector) -> Result<DeviceCaps, BackendError> {
        Ok(DeviceCaps {
            default_rate: Some(self.rate),
            ranges: vec![CapRange {
                channels: 2,
                rate_min: self.rate,
                rate_max: self.rate,
                format: Some(DeviceFormat::F32),
                buffer: BufferCaps::Range { min: 64, max: 4096 },
            }],
        })
    }

    fn open(
        &mut self,
        _selector: &DeviceSelector,
        choice: &Choice,
        mut pump: Pump,
        _events: EventSink,
    ) -> Result<Box<dyn RunningStream>, BackendError> {
        let frames = match choice.buffer {
            BufferChoice::Fixed(n) => n.clamp(64, 4096),
            BufferChoice::Default => self.buffer_frames.clamp(64, 4096),
        } as usize;
        let channels = choice.channels.max(1) as usize;
        let rate = choice.rate.max(1);
        let interval =
            Duration::from_nanos((frames as u64).saturating_mul(1_000_000_000) / u64::from(rate));
        let stop = Arc::new(AtomicBool::new(false));
        let released = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let thread_released = Arc::clone(&released);

        let worker = thread::Builder::new()
            .name("purloom-null-audio".to_owned())
            .spawn(move || {
                let mut buf = vec![0.0_f32; frames * channels];
                let mut next_tick = Instant::now();
                while !thread_stop.load(Ordering::Acquire) {
                    pump.render(&mut buf);
                    next_tick += interval;
                    let now = Instant::now();
                    if let Some(wait) = next_tick.checked_duration_since(now) {
                        thread::sleep(wait);
                    } else if now.duration_since(next_tick) > interval.saturating_mul(4) {
                        next_tick = now;
                    }
                }
                thread_released.store(true, Ordering::Release);
            })
            .map_err(|err| BackendError::Other(err.to_string()))?;

        Ok(Box::new(NullStream {
            stop,
            released,
            worker: Some(worker),
        }))
    }
}
