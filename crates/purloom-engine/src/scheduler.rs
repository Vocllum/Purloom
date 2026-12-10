use std::cell::UnsafeCell;
use std::fmt;
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle, Thread};
use std::time::Duration;

use crate::bus::BusState;
use crate::plan::{BusMixRoute, PlanBus};
use crate::processor::ProcessStats;

pub type DagNodeId = u64;

pub const MAX_DAG_WORKERS: usize = 64;
pub const DEFAULT_WAVE_SLOT_CAPACITY: usize = 1024;

const WORKER_SPIN_ITERS: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DagError {
    InvalidEdge {
        from: usize,
        to: usize,
        node_count: usize,
    },
    CycleDetected,
    DuplicateNodeId(DagNodeId),
    InvalidOrder {
        expected: usize,
        actual: usize,
    },
}

impl fmt::Display for DagError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidEdge {
                from,
                to,
                node_count,
            } => write!(
                f,
                "invalid DAG edge ({from} -> {to}) for {node_count} nodes"
            ),
            Self::CycleDetected => f.write_str("cycle detected in audio DAG"),
            Self::DuplicateNodeId(id) => write!(f, "duplicate DAG node id {id}"),
            Self::InvalidOrder { expected, actual } => {
                write!(f, "invalid DAG order length {actual} (expected {expected})")
            }
        }
    }
}

impl std::error::Error for DagError {}

/// Pre-computed topological wave decomposition of a directed acyclic audio graph.
///
/// Every node within a wave has zero data dependencies on any other node in the same wave
/// and can execute in parallel. Within every wave, nodes are canonically ordered by
/// `(node_id, node_index)` so downstream reduction order is deterministic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DagLevels {
    node_count: usize,
    node_ids: Box<[DagNodeId]>,
    waves: Box<[Box<[usize]>]>,
    node_level: Box<[usize]>,
}

impl DagLevels {
    /// Builds topological wave levels from node IDs and directed edges `(from, to)`.
    ///
    /// Edge `(from, to)` means node `from` must complete in an earlier wave than node `to`.
    pub fn build(node_ids: &[DagNodeId], edges: &[(usize, usize)]) -> Result<Self, DagError> {
        let n = node_ids.len();
        if n == 0 {
            if let Some(&(from, to)) = edges.first() {
                return Err(DagError::InvalidEdge {
                    from,
                    to,
                    node_count: 0,
                });
            }
            return Ok(Self {
                node_count: 0,
                node_ids: Box::new([]),
                waves: Box::new([]),
                node_level: Box::new([]),
            });
        }

        let mut id_check: Vec<DagNodeId> = node_ids.to_vec();
        id_check.sort_unstable();
        if let Some(dup) = id_check.windows(2).find(|w| w[0] == w[1]) {
            return Err(DagError::DuplicateNodeId(dup[0]));
        }

        let mut dedup_edges: Vec<(usize, usize)> = Vec::with_capacity(edges.len());
        for &(from, to) in edges {
            if from >= n || to >= n {
                return Err(DagError::InvalidEdge {
                    from,
                    to,
                    node_count: n,
                });
            }
            if from == to {
                return Err(DagError::CycleDetected);
            }
            dedup_edges.push((from, to));
        }
        dedup_edges.sort_unstable();
        dedup_edges.dedup();

        let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut in_degree: Vec<usize> = vec![0; n];
        for (from, to) in dedup_edges {
            adj[from].push(to);
            in_degree[to] += 1;
        }

        let mut current_wave: Vec<usize> = (0..n).filter(|&i| in_degree[i] == 0).collect();
        current_wave.sort_unstable_by_key(|&i| (node_ids[i], i));

        let mut waves: Vec<Box<[usize]>> = Vec::new();
        let mut node_level = vec![0usize; n];
        let mut visited = 0usize;

        while !current_wave.is_empty() {
            let level = waves.len();
            let mut next_wave: Vec<usize> = Vec::new();
            for &u in &current_wave {
                node_level[u] = level;
                visited += 1;
                for &v in &adj[u] {
                    in_degree[v] -= 1;
                    if in_degree[v] == 0 {
                        next_wave.push(v);
                    }
                }
            }
            waves.push(current_wave.into_boxed_slice());
            next_wave.sort_unstable_by_key(|&i| (node_ids[i], i));
            current_wave = next_wave;
        }

        if visited != n {
            return Err(DagError::CycleDetected);
        }

        Ok(Self {
            node_count: n,
            node_ids: node_ids.to_vec().into_boxed_slice(),
            waves: waves.into_boxed_slice(),
            node_level: node_level.into_boxed_slice(),
        })
    }

    /// Convenience constructor assigning sequential `DagNodeId`s `0..node_count as u64`.
    pub fn from_edges(node_count: usize, edges: &[(usize, usize)]) -> Result<Self, DagError> {
        let ids: Vec<DagNodeId> = (0..node_count as u64).collect();
        Self::build(&ids, edges)
    }

    /// Builds single-node sequential waves matching an explicit node order.
    pub fn sequential(node_ids: &[DagNodeId], order: &[usize]) -> Result<Self, DagError> {
        let n = node_ids.len();
        if order.len() != n {
            return Err(DagError::InvalidOrder {
                expected: n,
                actual: order.len(),
            });
        }
        let mut seen = vec![false; n];
        let mut node_level = vec![0usize; n];
        let mut waves = Vec::with_capacity(n);
        for (level, &idx) in order.iter().enumerate() {
            if idx >= n || seen[idx] {
                return Err(DagError::InvalidOrder {
                    expected: n,
                    actual: order.len(),
                });
            }
            seen[idx] = true;
            node_level[idx] = level;
            waves.push(vec![idx].into_boxed_slice());
        }
        Ok(Self {
            node_count: n,
            node_ids: node_ids.to_vec().into_boxed_slice(),
            waves: waves.into_boxed_slice(),
            node_level: node_level.into_boxed_slice(),
        })
    }

    pub fn node_count(&self) -> usize {
        self.node_count
    }

    pub fn wave_count(&self) -> usize {
        self.waves.len()
    }

    pub fn waves(&self) -> &[Box<[usize]>] {
        &self.waves
    }

    pub fn wave(&self, index: usize) -> Option<&[usize]> {
        self.waves.get(index).map(Box::as_ref)
    }

    pub fn level_of(&self, node: usize) -> Option<usize> {
        self.node_level.get(node).copied()
    }

    pub fn node_id(&self, node: usize) -> Option<DagNodeId> {
        self.node_ids.get(node).copied()
    }

    pub fn canonical_topo_order(&self) -> Vec<usize> {
        let mut out = Vec::with_capacity(self.node_count);
        for wave in &self.waves {
            out.extend_from_slice(wave);
        }
        out
    }

    pub fn max_parallelism(&self) -> usize {
        self.waves.iter().map(|w| w.len()).max().unwrap_or(0)
    }
}

struct SharedPoolState {
    epoch: AtomicU64,
    shutdown: AtomicBool,
    panicked: AtomicBool,
    panicked_waves: AtomicU64,
    job_count: AtomicUsize,
    next_job: AtomicUsize,
    workers_done: AtomicUsize,
    worker_sleeping: Box<[AtomicBool]>,
    job_fn: AtomicPtr<()>,
    job_ctx: AtomicPtr<()>,
    job_slots: Box<[AtomicUsize]>,
}

// SAFETY: `SharedPoolState` coordinates access to `job_fn`, `job_ctx`, and `job_slots`
// via Release/Acquire epoch publication and `workers_done` barrier synchronization.
unsafe impl Sync for SharedPoolState {}

impl SharedPoolState {
    fn new(slot_capacity: usize, bg_workers: usize) -> Self {
        let job_slots: Box<[AtomicUsize]> = (0..slot_capacity)
            .map(|_| AtomicUsize::new(0))
            .collect::<Vec<_>>()
            .into_boxed_slice();
        let worker_sleeping: Box<[AtomicBool]> = (0..bg_workers)
            .map(|_| AtomicBool::new(false))
            .collect::<Vec<_>>()
            .into_boxed_slice();
        Self {
            epoch: AtomicU64::new(0),
            shutdown: AtomicBool::new(false),
            panicked: AtomicBool::new(false),
            panicked_waves: AtomicU64::new(0),
            job_count: AtomicUsize::new(0),
            next_job: AtomicUsize::new(0),
            workers_done: AtomicUsize::new(0),
            worker_sleeping,
            job_fn: AtomicPtr::new(std::ptr::null_mut()),
            job_ctx: AtomicPtr::new(std::ptr::null_mut()),
            job_slots,
        }
    }
}

type ErasedJobFn = fn(*const (), usize);

fn trampoline<F: Fn(usize) + Sync>(ctx: *const (), node_index: usize) {
    // SAFETY: `ctx` points to the live `&F` on `execute_wave`'s stack frame for the
    // duration of the epoch barrier; `F: Sync` permits shared concurrent invocation.
    let f = unsafe { &*(ctx.cast::<F>()) };
    f(node_index);
}

fn run_wave_jobs(shared: &SharedPoolState) {
    let count = shared.job_count.load(Ordering::Acquire);
    let raw_fn = shared.job_fn.load(Ordering::Acquire);
    let ctx = shared.job_ctx.load(Ordering::Acquire).cast_const();
    if raw_fn.is_null() || count == 0 {
        return;
    }
    // SAFETY: `raw_fn` was stored from `trampoline::<F> as *mut ()` with signature `ErasedJobFn`.
    let job_fn: ErasedJobFn = unsafe { std::mem::transmute(raw_fn) };
    loop {
        let slot = shared.next_job.fetch_add(1, Ordering::AcqRel);
        if slot >= count {
            break;
        }
        let node_index = shared.job_slots[slot].load(Ordering::Relaxed);
        if panic::catch_unwind(AssertUnwindSafe(|| job_fn(ctx, node_index))).is_err() {
            shared.panicked.store(true, Ordering::Release);
        }
    }
}

fn worker_loop(shared: Arc<SharedPoolState>, worker_id: usize) {
    let _denormal = purloom_dsp::DenormalGuard::enter();
    let mut last_epoch = 0u64;
    loop {
        let mut observed = shared.epoch.load(Ordering::Acquire);
        if observed == last_epoch && !shared.shutdown.load(Ordering::Acquire) {
            for _ in 0..WORKER_SPIN_ITERS {
                std::hint::spin_loop();
                observed = shared.epoch.load(Ordering::Acquire);
                if observed != last_epoch || shared.shutdown.load(Ordering::Acquire) {
                    break;
                }
            }
        }
        if observed == last_epoch && !shared.shutdown.load(Ordering::Acquire) {
            shared.worker_sleeping[worker_id].store(true, Ordering::SeqCst);
            if shared.epoch.load(Ordering::SeqCst) == last_epoch
                && !shared.shutdown.load(Ordering::SeqCst)
            {
                thread::park_timeout(Duration::from_micros(500));
            }
            shared.worker_sleeping[worker_id].store(false, Ordering::Release);
            observed = shared.epoch.load(Ordering::Acquire);
        }
        if shared.shutdown.load(Ordering::Acquire) {
            break;
        }
        if observed == last_epoch {
            continue;
        }
        last_epoch = observed;
        run_wave_jobs(&shared);
        shared.workers_done.fetch_add(1, Ordering::Release);
    }
}

struct DispatchGuard<'a>(&'a AtomicBool);

impl Drop for DispatchGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

struct WaveBarrierGuard<'a> {
    shared: &'a SharedPoolState,
    background_workers: usize,
}

impl Drop for WaveBarrierGuard<'_> {
    fn drop(&mut self) {
        let mut spins = 0usize;
        while self.shared.workers_done.load(Ordering::Acquire) < self.background_workers {
            if spins < WORKER_SPIN_ITERS {
                std::hint::spin_loop();
                spins += 1;
            } else {
                thread::yield_now();
            }
        }
        self.shared
            .job_fn
            .store(std::ptr::null_mut(), Ordering::Release);
        self.shared
            .job_ctx
            .store(std::ptr::null_mut(), Ordering::Release);
    }
}

/// Fixed pre-spawned worker thread pool for real-time audio DAG wave execution.
///
/// Uses pre-allocated job slots, lock-free atomic work stealing, and atomic epoch/park
/// signaling so `execute_wave()` acquires no mutexes, performs zero heap allocations,
/// and never panics on the RT audio thread. All worker threads are cleanly joined on `Drop`.
pub struct DagThreadPool {
    worker_count: usize,
    shared: Arc<SharedPoolState>,
    workers: Vec<JoinHandle<()>>,
    worker_threads: Box<[Thread]>,
    dispatch_active: AtomicBool,
    last_epoch: AtomicU64,
}

impl DagThreadPool {
    /// Creates a thread pool with `worker_count` total execution threads (`1..=MAX_DAG_WORKERS`).
    ///
    /// When `worker_count == 1`, no background threads are spawned and waves execute inline.
    /// When `worker_count > 1`, `worker_count - 1` persistent background worker threads are
    /// pre-spawned and participate alongside the calling audio thread.
    pub fn new(worker_count: usize) -> Self {
        Self::with_slot_capacity(worker_count, DEFAULT_WAVE_SLOT_CAPACITY)
    }

    pub fn with_slot_capacity(worker_count: usize, slot_capacity: usize) -> Self {
        let worker_count = worker_count.clamp(1, MAX_DAG_WORKERS);
        let slot_capacity = slot_capacity.clamp(1, 65_536);
        let bg_count = worker_count - 1;
        let shared = Arc::new(SharedPoolState::new(slot_capacity, bg_count));
        let mut workers = Vec::with_capacity(bg_count);
        let mut worker_threads = Vec::with_capacity(bg_count);
        for idx in 0..bg_count {
            let state = Arc::clone(&shared);
            let handle = thread::Builder::new()
                .name(format!("purloom-dag-{idx}"))
                .spawn(move || worker_loop(state, idx))
                .expect("failed to spawn DAG worker thread");
            worker_threads.push(handle.thread().clone());
            workers.push(handle);
        }
        Self {
            worker_count,
            shared,
            workers,
            worker_threads: worker_threads.into_boxed_slice(),
            dispatch_active: AtomicBool::new(false),
            last_epoch: AtomicU64::new(0),
        }
    }

    pub fn worker_count(&self) -> usize {
        self.worker_count
    }

    pub fn background_threads(&self) -> usize {
        self.workers.len()
    }

    pub fn slot_capacity(&self) -> usize {
        self.shared.job_slots.len()
    }

    pub fn epochs_dispatched(&self) -> u64 {
        self.last_epoch.load(Ordering::Relaxed)
    }

    pub fn panicked_waves(&self) -> u64 {
        self.shared.panicked_waves.load(Ordering::Relaxed)
    }

    /// Executes `f(node)` for every `node` in `nodes` across the pre-spawned worker pool.
    ///
    /// Real-time safe: performs zero heap allocations, acquires no mutexes, and never panics
    /// on worker failure. Concurrent re-entrant dispatch falls back deterministically inline.
    pub fn execute_wave<F>(&self, nodes: &[usize], f: F)
    where
        F: Fn(usize) + Sync,
    {
        if nodes.is_empty() {
            return;
        }
        let _denormal = purloom_dsp::DenormalGuard::enter();
        if self.workers.is_empty() || nodes.len() == 1 {
            for &node in nodes {
                f(node);
            }
            return;
        }

        if self
            .dispatch_active
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            for &node in nodes {
                f(node);
            }
            return;
        }
        let _dispatch = DispatchGuard(&self.dispatch_active);
        let cap = self.shared.job_slots.len();
        let bg = self.workers.len();
        let fn_ptr = (trampoline::<F> as ErasedJobFn) as *mut ();
        let ctx_ptr = (&f as *const F).cast::<()>().cast_mut();

        for chunk in nodes.chunks(cap) {
            for (slot, &node) in chunk.iter().enumerate() {
                self.shared.job_slots[slot].store(node, Ordering::Relaxed);
            }
            self.shared.job_count.store(chunk.len(), Ordering::Relaxed);
            self.shared.next_job.store(0, Ordering::Relaxed);
            self.shared.workers_done.store(0, Ordering::Relaxed);
            self.shared.panicked.store(false, Ordering::Relaxed);
            self.shared.job_fn.store(fn_ptr, Ordering::Relaxed);
            self.shared.job_ctx.store(ctx_ptr, Ordering::Relaxed);

            let next_epoch = self.last_epoch.fetch_add(1, Ordering::Relaxed) + 1;
            self.shared.epoch.store(next_epoch, Ordering::SeqCst);

            for (idx, sleeping) in self.shared.worker_sleeping.iter().enumerate() {
                if sleeping.load(Ordering::SeqCst) {
                    self.worker_threads[idx].unpark();
                }
            }

            let barrier = WaveBarrierGuard {
                shared: &self.shared,
                background_workers: bg,
            };
            run_wave_jobs(&self.shared);
            drop(barrier);

            if self.shared.panicked.swap(false, Ordering::AcqRel) {
                self.shared.panicked_waves.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// Executes every topological wave of `levels` strictly in wave order.
    pub fn execute_levels<F>(&self, levels: &DagLevels, f: F)
    where
        F: Fn(usize) + Sync,
    {
        for wave in levels.waves() {
            self.execute_wave(wave, &f);
        }
    }
}

impl Drop for DagThreadPool {
    fn drop(&mut self) {
        if self.workers.is_empty() {
            return;
        }
        self.shared.shutdown.store(true, Ordering::SeqCst);
        for thread in self.worker_threads.iter() {
            thread.unpark();
        }
        for handle in self.workers.drain(..) {
            let _ = handle.join();
        }
    }
}

impl fmt::Debug for DagThreadPool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DagThreadPool")
            .field("worker_count", &self.worker_count)
            .field("background_threads", &self.workers.len())
            .field("slot_capacity", &self.shared.job_slots.len())
            .field("epochs_dispatched", &self.epochs_dispatched())
            .finish()
    }
}

struct SyncUnsafeSlice<T>(UnsafeCell<Box<[T]>>);

// SAFETY: `StereoSlotBuffers` enforces strictly disjoint per-node index ranges during parallel
// wave writes and synchronizes via the `DagThreadPool` epoch barrier before any read.
unsafe impl<T: Send> Sync for SyncUnsafeSlice<T> {}

/// Pre-allocated per-node stereo output slices with deterministic canonical-order reduction.
///
/// Each node writes exclusively into its own pre-allocated `(left, right)` slice during a wave;
/// downstream summation always accumulates in canonical sorted `DagNodeId` / track order so
/// floating-point output is bit-for-bit identical regardless of thread count.
pub struct StereoSlotBuffers {
    slots: usize,
    stride: usize,
    left: SyncUnsafeSlice<f32>,
    right: SyncUnsafeSlice<f32>,
    seen_epoch: Box<[u64]>,
    check_epoch: u64,
}

impl StereoSlotBuffers {
    pub fn new(slots: usize, max_frames: usize) -> Self {
        let total = slots.saturating_mul(max_frames);
        Self {
            slots,
            stride: max_frames,
            left: SyncUnsafeSlice(UnsafeCell::new(vec![0.0; total].into_boxed_slice())),
            right: SyncUnsafeSlice(UnsafeCell::new(vec![0.0; total].into_boxed_slice())),
            seen_epoch: vec![0u64; slots].into_boxed_slice(),
            check_epoch: 0,
        }
    }

    pub fn slots(&self) -> usize {
        self.slots
    }

    pub fn max_frames(&self) -> usize {
        self.stride
    }

    pub fn slot_left(&self, slot: usize, frames: usize) -> &[f32] {
        assert!(slot < self.slots, "slot index out of bounds");
        assert!(frames <= self.stride, "frames exceeds max_frames");
        let base = slot * self.stride;
        // SAFETY: `&self` guarantees no parallel wave write is active.
        let buf = unsafe { &*self.left.0.get() };
        &buf[base..base + frames]
    }

    pub fn slot_right(&self, slot: usize, frames: usize) -> &[f32] {
        assert!(slot < self.slots, "slot index out of bounds");
        assert!(frames <= self.stride, "frames exceeds max_frames");
        let base = slot * self.stride;
        // SAFETY: `&self` guarantees no parallel wave write is active.
        let buf = unsafe { &*self.right.0.get() };
        &buf[base..base + frames]
    }

    /// Executes `f(node, out_left, out_right)` for every distinct `node` in `wave` using `pool`.
    ///
    /// Real-time safe: performs zero heap allocations. Panics if `frames > max_frames`,
    /// any `node >= slots`, or `wave` contains duplicate node indices.
    pub fn execute_wave<F>(&mut self, pool: &DagThreadPool, wave: &[usize], frames: usize, f: F)
    where
        F: Fn(usize, &mut [f32], &mut [f32]) + Sync,
    {
        assert!(
            frames <= self.stride,
            "frames exceeds StereoSlotBuffers capacity"
        );
        self.check_epoch = self.check_epoch.wrapping_add(1);
        if self.check_epoch == 0 {
            self.seen_epoch.fill(0);
            self.check_epoch = 1;
        }
        for &node in wave {
            assert!(
                node < self.slots,
                "node index {node} exceeds slot count {}",
                self.slots
            );
            assert!(
                self.seen_epoch[node] != self.check_epoch,
                "duplicate node index {node} in wave"
            );
            self.seen_epoch[node] = self.check_epoch;
        }

        let stride = self.stride;
        let left_ref = &self.left;
        let right_ref = &self.right;

        pool.execute_wave(wave, |node| {
            let base = node * stride;
            // SAFETY: every `node` in `wave` was verified unique and `< self.slots`, and
            // `frames <= stride`, so `[base..base + frames]` is strictly disjoint per job.
            let (out_l, out_r) = unsafe {
                let l_ptr = (*left_ref.0.get()).as_mut_ptr().add(base);
                let r_ptr = (*right_ref.0.get()).as_mut_ptr().add(base);
                (
                    std::slice::from_raw_parts_mut(l_ptr, frames),
                    std::slice::from_raw_parts_mut(r_ptr, frames),
                )
            };
            f(node, out_l, out_r);
        });
    }

    /// Deterministically accumulates `canonical_order` node slices into planar `(dst_left, dst_right)`.
    pub fn reduce_planar_into(
        &self,
        canonical_order: &[usize],
        frames: usize,
        dst_left: &mut [f32],
        dst_right: &mut [f32],
    ) {
        assert!(frames <= self.stride, "frames exceeds max_frames");
        let n = frames.min(dst_left.len()).min(dst_right.len());
        // SAFETY: `&self` guarantees no parallel wave write is active.
        let (left_all, right_all) = unsafe { (&*self.left.0.get(), &*self.right.0.get()) };
        for &node in canonical_order {
            assert!(node < self.slots, "node index out of bounds");
            let base = node * self.stride;
            let src_l = &left_all[base..base + n];
            let src_r = &right_all[base..base + n];
            for i in 0..n {
                dst_left[i] += src_l[i];
                dst_right[i] += src_r[i];
            }
        }
    }

    /// Deterministically accumulates `canonical_order` node slices into interleaved stereo `out`.
    pub fn reduce_interleaved_into(
        &self,
        canonical_order: &[usize],
        frames: usize,
        out: &mut [f32],
    ) {
        assert!(frames <= self.stride, "frames exceeds max_frames");
        let n = frames.min(out.len() / 2);
        // SAFETY: `&self` guarantees no parallel wave write is active.
        let (left_all, right_all) = unsafe { (&*self.left.0.get(), &*self.right.0.get()) };
        for &node in canonical_order {
            assert!(node < self.slots, "node index out of bounds");
            let base = node * self.stride;
            let src_l = &left_all[base..base + n];
            let src_r = &right_all[base..base + n];
            for (frame, (&sl, &sr)) in out
                .chunks_exact_mut(2)
                .take(n)
                .zip(src_l.iter().zip(src_r.iter()))
            {
                frame[0] += sl;
                frame[1] += sr;
            }
        }
    }
}

struct DisjointSlicePtr<T> {
    ptr: *mut T,
    len: usize,
}

// SAFETY: Every parallel job borrows a strictly distinct element index verified before
// dispatching the wave, and all workers join at the epoch barrier before returning.
unsafe impl<T: Send> Sync for DisjointSlicePtr<T> {}

impl<T> DisjointSlicePtr<T> {
    fn new(slice: &mut [T]) -> Self {
        Self {
            ptr: slice.as_mut_ptr(),
            len: slice.len(),
        }
    }

    #[allow(clippy::mut_from_ref)]
    unsafe fn get_unchecked_mut(&self, index: usize) -> &mut T {
        debug_assert!(index < self.len);
        // SAFETY: Caller guarantees `index < self.len` and exclusive access to this slot.
        unsafe { &mut *self.ptr.add(index) }
    }
}

/// Pre-allocated parallel mix workspace owned by `Processor` when worker count > 1.
pub(crate) struct ParallelMixWorkspace {
    pool: DagThreadPool,
    slot_capacity: usize,
    max_frames: usize,
    slot_indices: Box<[usize]>,
    pre_left: SyncUnsafeSlice<f32>,
    pre_right: SyncUnsafeSlice<f32>,
    post_left: SyncUnsafeSlice<f32>,
    post_right: SyncUnsafeSlice<f32>,
    slot_stats: SyncUnsafeSlice<ProcessStats>,
    slot_pre_audible: SyncUnsafeSlice<bool>,
    slot_cue_gains: SyncUnsafeSlice<[f32; 2]>,
    seen_epoch: Box<[u64]>,
    check_epoch: u64,
}

impl ParallelMixWorkspace {
    pub(crate) fn new(worker_count: usize, min_slots: usize, max_frames: usize) -> Self {
        let slot_capacity = min_slots.max(64);
        let total = slot_capacity.saturating_mul(max_frames);
        let slot_indices: Box<[usize]> = (0..slot_capacity).collect::<Vec<_>>().into_boxed_slice();
        Self {
            pool: DagThreadPool::with_slot_capacity(
                worker_count,
                slot_capacity.max(DEFAULT_WAVE_SLOT_CAPACITY),
            ),
            slot_capacity,
            max_frames,
            slot_indices,
            pre_left: SyncUnsafeSlice(UnsafeCell::new(vec![0.0; total].into_boxed_slice())),
            pre_right: SyncUnsafeSlice(UnsafeCell::new(vec![0.0; total].into_boxed_slice())),
            post_left: SyncUnsafeSlice(UnsafeCell::new(vec![0.0; total].into_boxed_slice())),
            post_right: SyncUnsafeSlice(UnsafeCell::new(vec![0.0; total].into_boxed_slice())),
            slot_stats: SyncUnsafeSlice(UnsafeCell::new(
                vec![ProcessStats::default(); slot_capacity].into_boxed_slice(),
            )),
            slot_pre_audible: SyncUnsafeSlice(UnsafeCell::new(
                vec![false; slot_capacity].into_boxed_slice(),
            )),
            slot_cue_gains: SyncUnsafeSlice(UnsafeCell::new(
                vec![[0.0; 2]; slot_capacity].into_boxed_slice(),
            )),
            seen_epoch: vec![0u64; slot_capacity.max(256)].into_boxed_slice(),
            check_epoch: 0,
        }
    }

    pub(crate) fn worker_count(&self) -> usize {
        self.pool.worker_count()
    }

    /// Executes flat independent buses in parallel chunks and reduces in canonical order `0..N`.
    pub(crate) fn run_flat_buses<F, R>(
        &mut self,
        buses: &mut [PlanBus],
        states: &mut [BusState],
        frames: usize,
        render_one: F,
        mut reduce_one: R,
    ) where
        F: Fn(&mut PlanBus, &mut [f32], &mut [f32], &mut ProcessStats) + Sync,
        R: FnMut(&PlanBus, &mut BusState, &[f32], &[f32], ProcessStats),
    {
        let count = buses.len().min(states.len());
        if count == 0 || frames == 0 {
            return;
        }
        assert!(
            frames <= self.max_frames,
            "frames exceeds workspace capacity"
        );
        let stride = self.max_frames;
        let mut offset = 0;
        while offset < count {
            let chunk_len = (count - offset).min(self.slot_capacity);
            let bus_chunk = &mut buses[offset..offset + chunk_len];
            let bus_ptr = DisjointSlicePtr::new(bus_chunk);
            let pre_l_ref = &self.pre_left;
            let pre_r_ref = &self.pre_right;
            let stats_ref = &self.slot_stats;

            self.pool
                .execute_wave(&self.slot_indices[..chunk_len], |slot| {
                    let base = slot * stride;
                    // SAFETY: each `slot` in `0..chunk_len` is unique, giving disjoint access to
                    // `bus_chunk[slot]`, `pre_left/right[base..base+frames]`, and `slot_stats[slot]`.
                    unsafe {
                        let bus = bus_ptr.get_unchecked_mut(slot);
                        let l_ptr = (*pre_l_ref.0.get()).as_mut_ptr().add(base);
                        let r_ptr = (*pre_r_ref.0.get()).as_mut_ptr().add(base);
                        let left = std::slice::from_raw_parts_mut(l_ptr, frames);
                        let right = std::slice::from_raw_parts_mut(r_ptr, frames);
                        let st = &mut (*stats_ref.0.get())[slot];
                        *st = ProcessStats::default();
                        render_one(bus, left, right, st);
                    }
                });

            // SAFETY: wave barrier completed; no worker accesses scratch buffers now.
            let (pre_l_all, pre_r_all, stats_all) = unsafe {
                (
                    &*self.pre_left.0.get(),
                    &*self.pre_right.0.get(),
                    &*self.slot_stats.0.get(),
                )
            };
            for slot in 0..chunk_len {
                let idx = offset + slot;
                let base = slot * stride;
                reduce_one(
                    &buses[idx],
                    &mut states[idx],
                    &pre_l_all[base..base + frames],
                    &pre_r_all[base..base + frames],
                    stats_all[slot],
                );
            }
            offset += chunk_len;
        }
    }

    /// Executes one topological wave of a `MixPlan` in parallel and reduces in canonical wave order.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn run_mix_wave<F, R>(
        &mut self,
        wave: &[usize],
        buses: &mut [PlanBus],
        states: &mut [BusState],
        routes: &mut [BusMixRoute],
        accum_left: &mut [Box<[f32]>],
        accum_right: &mut [Box<[f32]>],
        sc_left: &mut [Box<[f32]>],
        sc_right: &mut [Box<[f32]>],
        frames: usize,
        render_one: F,
        mut reduce_one: R,
    ) where
        F: Fn(
                usize,
                &mut PlanBus,
                &mut BusState,
                &mut BusMixRoute,
                &[Box<[f32]>],
                &[Box<[f32]>],
                &[Box<[f32]>],
                &[Box<[f32]>],
                &mut [f32],
                &mut [f32],
                &mut [f32],
                &mut [f32],
                &mut ProcessStats,
            ) -> (bool, [f32; 2])
            + Sync,
        R: FnMut(
            usize,
            &mut BusMixRoute,
            &mut [Box<[f32]>],
            &mut [Box<[f32]>],
            &mut [Box<[f32]>],
            &mut [Box<[f32]>],
            &[f32],
            &[f32],
            &[f32],
            &[f32],
            ProcessStats,
            bool,
            [f32; 2],
        ),
    {
        if wave.is_empty() || frames == 0 {
            return;
        }
        assert!(
            frames <= self.max_frames,
            "frames exceeds workspace capacity"
        );
        let bound = buses.len().min(states.len()).min(routes.len());
        let stride = self.max_frames;

        for chunk in wave.chunks(self.slot_capacity) {
            self.verify_distinct_in_bounds(chunk, bound);
            let bus_ptr = DisjointSlicePtr::new(buses);
            let state_ptr = DisjointSlicePtr::new(states);
            let route_ptr = DisjointSlicePtr::new(routes);
            let pre_l_ref = &self.pre_left;
            let pre_r_ref = &self.pre_right;
            let post_l_ref = &self.post_left;
            let post_r_ref = &self.post_right;
            let stats_ref = &self.slot_stats;
            let pre_aud_ref = &self.slot_pre_audible;
            let cue_gains_ref = &self.slot_cue_gains;

            {
                let accum_l_ro: &[Box<[f32]>] = accum_left;
                let accum_r_ro: &[Box<[f32]>] = accum_right;
                let sc_l_ro: &[Box<[f32]>] = sc_left;
                let sc_r_ro: &[Box<[f32]>] = sc_right;
                self.pool
                    .execute_wave(&self.slot_indices[..chunk.len()], |slot| {
                        let idx = chunk[slot];
                        let base = slot * stride;
                        // SAFETY: `verify_distinct_in_bounds` proved every `idx` in `chunk` is
                        // unique and `< bound`, and every `slot` in `0..chunk.len()` is unique.
                        unsafe {
                            let bus = bus_ptr.get_unchecked_mut(idx);
                            let state = state_ptr.get_unchecked_mut(idx);
                            let route = route_ptr.get_unchecked_mut(idx);
                            let pre_l = std::slice::from_raw_parts_mut(
                                (*pre_l_ref.0.get()).as_mut_ptr().add(base),
                                frames,
                            );
                            let pre_r = std::slice::from_raw_parts_mut(
                                (*pre_r_ref.0.get()).as_mut_ptr().add(base),
                                frames,
                            );
                            let post_l = std::slice::from_raw_parts_mut(
                                (*post_l_ref.0.get()).as_mut_ptr().add(base),
                                frames,
                            );
                            let post_r = std::slice::from_raw_parts_mut(
                                (*post_r_ref.0.get()).as_mut_ptr().add(base),
                                frames,
                            );
                            let st = &mut (*stats_ref.0.get())[slot];
                            *st = ProcessStats::default();
                            let (pre_aud, cue_gains) = render_one(
                                idx, bus, state, route, accum_l_ro, accum_r_ro, sc_l_ro, sc_r_ro,
                                pre_l, pre_r, post_l, post_r, st,
                            );
                            (*pre_aud_ref.0.get())[slot] = pre_aud;
                            (*cue_gains_ref.0.get())[slot] = cue_gains;
                        }
                    });
            }

            // SAFETY: wave barrier completed; no worker accesses scratch buffers now.
            let (
                pre_l_all,
                pre_r_all,
                post_l_all,
                post_r_all,
                stats_all,
                pre_aud_all,
                cue_gains_all,
            ) = unsafe {
                (
                    &*self.pre_left.0.get(),
                    &*self.pre_right.0.get(),
                    &*self.post_left.0.get(),
                    &*self.post_right.0.get(),
                    &*self.slot_stats.0.get(),
                    &*self.slot_pre_audible.0.get(),
                    &*self.slot_cue_gains.0.get(),
                )
            };

            for (slot, &idx) in chunk.iter().enumerate() {
                let base = slot * stride;
                reduce_one(
                    idx,
                    &mut routes[idx],
                    accum_left,
                    accum_right,
                    sc_left,
                    sc_right,
                    &pre_l_all[base..base + frames],
                    &pre_r_all[base..base + frames],
                    &post_l_all[base..base + frames],
                    &post_r_all[base..base + frames],
                    stats_all[slot],
                    pre_aud_all[slot],
                    cue_gains_all[slot],
                );
            }
        }
    }

    fn verify_distinct_in_bounds(&mut self, chunk: &[usize], bound: usize) {
        self.check_epoch = self.check_epoch.wrapping_add(1);
        if self.check_epoch == 0 {
            self.seen_epoch.fill(0);
            self.check_epoch = 1;
        }
        let table_len = self.seen_epoch.len();
        let mut needs_fallback = false;
        for &idx in chunk {
            assert!(idx < bound, "wave bus index {idx} out of bounds ({bound})");
            if idx < table_len {
                assert!(
                    self.seen_epoch[idx] != self.check_epoch,
                    "duplicate bus index {idx} in wave"
                );
                self.seen_epoch[idx] = self.check_epoch;
            } else {
                needs_fallback = true;
            }
        }
        if needs_fallback {
            for (i, &a) in chunk.iter().enumerate() {
                for &b in &chunk[i + 1..] {
                    assert!(a != b, "duplicate bus index {a} in wave");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_decompose_diamond_graph_canonically() {
        // 0 -> 1, 0 -> 2, 1 -> 3, 2 -> 3 with custom NodeIds to verify sorting inside wave 1.
        let ids = [100, 30, 20, 40];
        let levels = DagLevels::build(&ids, &[(0, 1), (0, 2), (1, 3), (2, 3)]).unwrap();
        assert_eq!(levels.wave_count(), 3);
        assert_eq!(levels.wave(0), Some(&[0][..]));
        // Node 2 (id=20) precedes node 1 (id=30) in canonical NodeId order.
        assert_eq!(levels.wave(1), Some(&[2, 1][..]));
        assert_eq!(levels.wave(2), Some(&[3][..]));
        assert_eq!(levels.max_parallelism(), 2);
    }

    #[test]
    fn levels_reject_cycles_and_invalid_edges() {
        assert_eq!(
            DagLevels::from_edges(3, &[(0, 1), (1, 2), (2, 0)]),
            Err(DagError::CycleDetected)
        );
        assert_eq!(
            DagLevels::from_edges(2, &[(0, 0)]),
            Err(DagError::CycleDetected)
        );
        assert_eq!(
            DagLevels::from_edges(2, &[(0, 5)]),
            Err(DagError::InvalidEdge {
                from: 0,
                to: 5,
                node_count: 2
            })
        );
        assert_eq!(
            DagLevels::build(&[7, 7], &[]),
            Err(DagError::DuplicateNodeId(7))
        );
    }
}
