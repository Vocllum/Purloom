use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use serde_json::Value;

use super::Event;

const QUEUE_CAPACITY: usize = 16;
const DRAIN_LIMIT: Duration = Duration::from_millis(300);

pub(super) struct Output {
    frames: SyncSender<Vec<u8>>,
    done: Receiver<io::Result<()>>,
    abort: Arc<AtomicBool>,
}

impl Output {
    pub(super) fn start(
        mut writer: impl Write + Send + 'static,
        events: SyncSender<Event>,
    ) -> io::Result<Self> {
        let (frames, incoming) = mpsc::sync_channel::<Vec<u8>>(QUEUE_CAPACITY);
        let (finished, done) = mpsc::sync_channel(1);
        let abort = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&abort);
        thread::Builder::new()
            .name("mcp-stdout".into())
            .spawn(move || {
                let result = (|| {
                    for frame in incoming {
                        if stop.load(Ordering::Acquire) {
                            break;
                        }
                        writer.write_all(&frame)?;
                        writer.flush()?;
                    }
                    Ok(())
                })();
                let failed = result.is_err();
                let _ = finished.send(result);
                if failed {
                    let _ = events.send(Event::OutputFailed);
                }
            })?;
        Ok(Self {
            frames,
            done,
            abort,
        })
    }

    pub(super) fn send(&self, message: Value) -> io::Result<()> {
        let mut frame = serde_json::to_vec(&message)?;
        frame.push(b'\n');
        self.frames.try_send(frame).map_err(|error| match error {
            TrySendError::Full(_) => io::Error::other("stdout response queue is full"),
            TrySendError::Disconnected(_) => disconnected(),
        })
    }

    pub(super) fn close(self, control: io::Result<()>) -> io::Result<()> {
        if let Err(error) = control {
            self.abort.store(true, Ordering::Release);
            return self
                .done
                .try_recv()
                .ok()
                .and_then(Result::err)
                .map_or(Err(error), Err);
        }
        drop(self.frames);
        match self.done.recv_timeout(DRAIN_LIMIT) {
            Ok(result) => result,
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(disconnected()),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.abort.store(true, Ordering::Release);
                Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "stdout response drain timed out",
                ))
            }
        }
    }
}

pub(super) fn disconnected() -> io::Error {
    io::Error::new(
        io::ErrorKind::BrokenPipe,
        "stdout response writer disconnected",
    )
}
