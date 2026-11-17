use std::mem;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use super::{control_port, describe, same};
use crate::Dir::{In, Out};
use crate::ScopeCap::Either;
use crate::{Build, Io, ModuleDef, ModuleRuntime, Slope, Unit};

pub const TAP_CAPACITY: usize = 16_384;

static READERS: Mutex<Vec<((u64, u16), TapReader)>> = Mutex::new(Vec::new());

struct Ring {
    count: AtomicU64,
    entries: Box<[[AtomicU64; 2]]>,
    successor: OnceLock<Arc<Ring>>,
}

impl Ring {
    fn new() -> Arc<Self> {
        let entry = |_| [AtomicU64::new(0), AtomicU64::new(0)];
        Arc::new(Self {
            count: AtomicU64::new(0),
            entries: (0..TAP_CAPACITY).map(entry).collect(),
            successor: OnceLock::new(),
        })
    }

    // Real-time: one writer, atomic stores into the preallocated ring, no allocation and no lock.
    fn push(&self, grid: i64, slope: Slope) {
        let count = self.count.load(Ordering::Relaxed);
        if let Some([at, packed]) = self.entries.get((count % TAP_CAPACITY as u64) as usize) {
            at.store(grid as u64, Ordering::Relaxed);
            let (from, to) = (
                u64::from(slope.from.to_bits()),
                u64::from(slope.to.to_bits()),
            );
            packed.store(from | (to << 32), Ordering::Relaxed);
        }
        self.count.store(count + 1, Ordering::Release);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TapSample {
    pub grid: i64,
    pub from: f32,
    pub to: f32,
}

/// Read it after the render: a read that overlaps the writer can see a torn sample.
#[derive(Clone)]
pub struct TapReader(Arc<Ring>);

impl TapReader {
    fn live(&self) -> &Ring {
        self.0.successor.get().unwrap_or(&self.0)
    }

    /// Every period start seen since the build, including those the ring has overwritten.
    pub fn recorded(&self) -> u64 {
        self.live().count.load(Ordering::Acquire)
    }

    /// The newest `TAP_CAPACITY` period starts, oldest first.
    pub fn samples(&self) -> Vec<TapSample> {
        let (ring, end) = (self.live(), self.recorded());
        let slot = |n: u64| ring.entries.get((n % TAP_CAPACITY as u64) as usize);
        (end.saturating_sub(TAP_CAPACITY as u64)..end)
            .filter_map(slot)
            .map(|[at, packed]| {
                let bits = packed.load(Ordering::Relaxed);
                TapSample {
                    grid: at.load(Ordering::Relaxed) as i64,
                    from: f32::from_bits(bits as u32),
                    to: f32::from_bits((bits >> 32) as u32),
                }
            })
            .collect()
    }
}

/// Records the Control input at every period start and passes it on to `out`.
pub struct Tap {
    ring: Arc<Ring>,
}

impl Tap {
    pub fn new() -> (Self, TapReader) {
        let ring = Ring::new();
        (
            Self {
                ring: Arc::clone(&ring),
            },
            TapReader(ring),
        )
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        if let Ok(mut readers) = READERS.lock() {
            readers.retain(|(_, reader)| !Arc::ptr_eq(&reader.0, &self.ring));
        }
    }
}

pub fn tap_def() -> Option<ModuleDef> {
    let ports = vec![
        control_port("in", "Input", In, Unit::Any)?,
        control_port("out", "Output", Out, Unit::Any)?,
    ];
    let mut def = describe::<Tap>("test.tap", Either, 1, ports, vec![], build)?;
    def.description.caps.state_bytes += (TAP_CAPACITY * mem::size_of::<[u64; 2]>()) as u32;
    Some(def)
}

/// The reader of the live tap of `instance` and `voice`; the newest build wins.
pub fn tap_reader(instance: u64, voice: u16) -> Option<TapReader> {
    let readers = READERS.lock().ok()?;
    let key = (instance, voice);
    let found = readers.iter().rev().find(|(known, _)| *known == key);
    found.map(|(_, reader)| reader.clone())
}

fn build(build: &Build<'_>) -> Box<dyn ModuleRuntime> {
    let (tap, reader) = Tap::new();
    if let Ok(mut readers) = READERS.lock() {
        readers.push(((build.instance, build.voice), reader));
    }
    Box::new(tap)
}

impl ModuleRuntime for Tap {
    fn process(&mut self, io: &mut Io<'_>) {
        let slope = io.control_in(0);
        if io.tick().is_some() {
            self.ring.push(io.grid(), slope);
        }
        io.control_out(1, slope.to);
    }

    fn reset(&mut self) {}

    fn adopt(&mut self, previous: &mut dyn ModuleRuntime) -> bool {
        let Some(previous) = same::<Self>(previous) else {
            return false;
        };
        mem::swap(&mut self.ring, &mut previous.ring);
        // Real-time: one atomic link; readers only call get, so set never waits.
        let _ = previous.ring.successor.set(Arc::clone(&self.ring));
        true
    }
}
