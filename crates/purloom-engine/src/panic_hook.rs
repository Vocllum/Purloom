use std::cell::Cell;
use std::panic::{self, Location};
use std::ptr;
use std::sync::atomic::{fence, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::Once;

pub const MESSAGE_BYTES: usize = 160;
pub const FILE_BYTES: usize = 96;

/// Where the last panic inside a pump's callback guard happened and what it said.
#[derive(Debug)]
pub struct PanicSlot {
    count: AtomicU64,
    seq: AtomicU32,
    line: AtomicU32,
    column: AtomicU32,
    file_len: AtomicUsize,
    file: [AtomicU8; FILE_BYTES],
    message_len: AtomicUsize,
    message: [AtomicU8; MESSAGE_BYTES],
}

impl Default for PanicSlot {
    fn default() -> Self {
        Self {
            count: AtomicU64::new(0),
            seq: AtomicU32::new(0),
            line: AtomicU32::new(0),
            column: AtomicU32::new(0),
            file_len: AtomicUsize::new(0),
            file: std::array::from_fn(|_| AtomicU8::new(0)),
            message_len: AtomicUsize::new(0),
            message: std::array::from_fn(|_| AtomicU8::new(0)),
        }
    }
}

/// The place of a panic: the last `FILE_BYTES` bytes of the source path, the line and the column.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PanicLocation {
    pub file: String,
    pub line: u32,
    pub column: u32,
}

fn copy_into(target: &[AtomicU8], bytes: &[u8]) -> usize {
    let kept = bytes.len().min(target.len());
    for (slot, byte) in target.iter().zip(bytes) {
        slot.store(*byte, Ordering::Relaxed);
    }
    kept
}

fn read_from(source: &[AtomicU8], len: usize) -> Vec<u8> {
    source
        .iter()
        .take(len)
        .map(|byte| byte.load(Ordering::Relaxed))
        .collect()
}

/// The longest prefix of `bytes` that is valid UTF-8.
fn valid_prefix(bytes: Vec<u8>) -> String {
    match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => {
            let good = error.utf8_error().valid_up_to();
            let mut bytes = error.into_bytes();
            bytes.truncate(good);
            String::from_utf8(bytes).unwrap_or_default()
        }
    }
}

impl PanicSlot {
    /// Real-time: audio thread. Writes bytes and counters only; no allocation, lock, call into the allocator or output.
    pub(crate) fn record(&self, location: Option<&Location<'_>>, message: &str) {
        let sequence = self.seq.load(Ordering::Relaxed);
        self.seq.store(sequence.wrapping_add(1), Ordering::Relaxed);
        fence(Ordering::Release);
        match location {
            Some(place) => {
                let path = place.file().as_bytes();
                let tail = path
                    .get(path.len().saturating_sub(FILE_BYTES)..)
                    .unwrap_or_default();
                self.file_len
                    .store(copy_into(&self.file, tail), Ordering::Relaxed);
                self.line.store(place.line(), Ordering::Relaxed);
                self.column.store(place.column(), Ordering::Relaxed);
            }
            None => self.file_len.store(0, Ordering::Relaxed),
        }
        self.message_len.store(
            copy_into(&self.message, message.as_bytes()),
            Ordering::Relaxed,
        );
        self.seq.store(sequence.wrapping_add(2), Ordering::Release);
        self.count.fetch_add(1, Ordering::Release);
    }

    pub(crate) fn count(&self) -> u64 {
        self.count.load(Ordering::Acquire)
    }

    fn stable<R>(&self, read: impl Fn() -> R) -> R {
        loop {
            let before = self.seq.load(Ordering::Acquire);
            if before % 2 == 1 {
                std::hint::spin_loop();
                continue;
            }
            let value = read();
            fence(Ordering::Acquire);
            if self.seq.load(Ordering::Relaxed) == before {
                return value;
            }
        }
    }

    pub(crate) fn location(&self) -> Option<PanicLocation> {
        if self.count() == 0 {
            return None;
        }
        self.stable(|| {
            let len = self.file_len.load(Ordering::Relaxed);
            (len > 0).then(|| {
                let mut bytes = read_from(&self.file, len);
                // The tail of a long path may start inside a character.
                let skip = bytes
                    .iter()
                    .take_while(|byte| **byte & 0xC0 == 0x80)
                    .count();
                bytes.drain(..skip);
                PanicLocation {
                    file: valid_prefix(bytes),
                    line: self.line.load(Ordering::Relaxed),
                    column: self.column.load(Ordering::Relaxed),
                }
            })
        })
    }

    pub(crate) fn message(&self) -> String {
        if self.count() == 0 {
            return String::new();
        }
        self.stable(|| {
            let len = self.message_len.load(Ordering::Relaxed);
            valid_prefix(read_from(&self.message, len))
        })
    }
}

thread_local! {
    // Const-initialised and without a destructor: reading or writing it never allocates.
    static IN_CALLBACK: Cell<*const PanicSlot> = const { Cell::new(ptr::null()) };
}

/// Marks the current thread as inside the callback guard of the pump that owns `slot`, until it is dropped.
pub(crate) struct Scope {
    previous: *const PanicSlot,
}

pub(crate) fn enter(slot: *const PanicSlot) -> Scope {
    let previous = IN_CALLBACK
        .try_with(|cell| cell.replace(slot))
        .unwrap_or(ptr::null());
    Scope { previous }
}

impl Drop for Scope {
    fn drop(&mut self) {
        let _ = IN_CALLBACK.try_with(|cell| cell.set(self.previous));
    }
}

fn text_of(payload: &(dyn std::any::Any + Send)) -> &str {
    if let Some(text) = payload.downcast_ref::<&'static str>() {
        text
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.as_str()
    } else {
        ""
    }
}

/// Call once, first thing in `main`: a panic on a thread inside the callback guard of a pump is written into that
/// pump's slot and not printed; every other panic goes to the hook that was installed before.
pub fn install_audio_panic_hook() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let previous = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            let slot = IN_CALLBACK.try_with(Cell::get).unwrap_or(ptr::null());
            if slot.is_null() {
                previous(info);
                return;
            }
            // SAFETY: the pointer was set by `enter` inside `Pump::guarded`, which holds the `Arc<Telemetry>`
            // that owns the slot for as long as the `Scope` lives; the `Scope` is dropped before `guarded` returns.
            let slot = unsafe { &*slot };
            slot.record(info.location(), text_of(info.payload()));
        }));
    });
}
