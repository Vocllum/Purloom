use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle, ThreadId};

use purloom_app::{lend, open_stream, BackendError, Lent, Running, RunningStream};
use purloom_engine::{
    BufferChoice, Choice, Clock, DeviceFormat, Engine, EngineConfig, ManualClock, Pump, PumpConfig,
    RenderPlan, Telemetry,
};

type Slot = Arc<Mutex<Option<ThreadId>>>;

struct WatchedClock {
    inner: ManualClock,
    dropped_on: Slot,
}

impl Clock for WatchedClock {
    fn now_ns(&self) -> u64 {
        self.inner.now_ns()
    }
}

impl Drop for WatchedClock {
    fn drop(&mut self) {
        *self.dropped_on.lock().unwrap() = Some(thread::current().id());
    }
}

struct Observer {
    freed_on: Slot,
}

impl Observer {
    fn is_freed(&self) -> bool {
        self.freed_on().is_some()
    }

    fn freed_on(&self) -> Option<ThreadId> {
        *self.freed_on.lock().unwrap()
    }
}

fn watched_pump() -> (Pump, Slot, Arc<Telemetry>) {
    let freed_on: Slot = Arc::new(Mutex::new(None));
    let clock = Arc::new(WatchedClock {
        inner: ManualClock::new(0),
        dropped_on: Arc::clone(&freed_on),
    });
    let (_, processor) = Engine::new(EngineConfig::new(48_000), RenderPlan::empty()).unwrap();
    let pump = Pump::new(
        processor,
        48_000,
        PumpConfig::new(DeviceFormat::F32, 2),
        clock,
    )
    .unwrap();
    let telemetry = pump.telemetry();
    (pump, freed_on, telemetry)
}

fn watched() -> (Pump, Observer) {
    let (pump, freed_on, _) = watched_pump();
    (pump, Observer { freed_on })
}

fn choice(buffer: BufferChoice) -> Choice {
    Choice {
        rate: 48_000,
        channels: 2,
        format: DeviceFormat::F32,
        buffer,
    }
}

const FIXED: BufferChoice = BufferChoice::Fixed(512);

type Log = Arc<Mutex<Vec<String>>>;

struct InlineStream {
    lent: Option<Lent<Pump>>,
    log: Log,
    freed_on: Slot,
}

impl InlineStream {
    fn new(lent: Lent<Pump>, log: &Log, observer: &Observer) -> Self {
        Self {
            lent: Some(lent),
            log: Arc::clone(log),
            freed_on: Arc::clone(&observer.freed_on),
        }
    }
}

impl Drop for InlineStream {
    fn drop(&mut self) {
        drop(self.lent.take());
        let alive = self.freed_on.lock().unwrap().is_none();
        self.log
            .lock()
            .unwrap()
            .push(format!("stream dropped, pump alive: {alive}"));
    }
}

#[test]
fn the_stream_is_dropped_before_the_pump_and_the_pump_is_freed_on_the_dropping_thread() {
    let (pump, observer) = watched();
    let log: Log = Arc::default();
    let running = open_stream(&choice(FIXED), pump, |_, lent| {
        Ok(InlineStream::new(lent, &log, &observer))
    })
    .unwrap();
    assert!(!observer.is_freed());
    assert!(running.stream().lent.is_some());
    drop(running);
    assert_eq!(
        *log.lock().unwrap(),
        vec!["stream dropped, pump alive: true"]
    );
    assert_eq!(observer.freed_on(), Some(thread::current().id()));
}

struct WorkerStream {
    stop: Option<mpsc::Sender<()>>,
    worker: Option<JoinHandle<()>>,
}

impl Drop for WorkerStream {
    fn drop(&mut self) {
        drop(self.stop.take());
        self.worker.take().unwrap().join().unwrap();
    }
}

fn worker_stream(mut lent: Lent<Pump>, rendered_on: Slot) -> WorkerStream {
    let (stop, stopped) = mpsc::channel::<()>();
    let (ready, started) = mpsc::channel::<()>();
    let worker = thread::spawn(move || {
        let mut out = [1.0_f32; 128];
        lent.get_mut().unwrap().render(&mut out);
        assert!(out.iter().all(|sample| *sample == 0.0));
        *rendered_on.lock().unwrap() = Some(thread::current().id());
        ready.send(()).unwrap();
        let _ = stopped.recv();
    });
    started.recv().unwrap();
    WorkerStream {
        stop: Some(stop),
        worker: Some(worker),
    }
}

#[test]
fn a_callback_dropped_on_a_driver_thread_still_leaves_the_pump_to_the_dropping_thread() {
    let (pump, freed_on, telemetry) = watched_pump();
    let rendered_on: Slot = Arc::default();
    let running = open_stream(&choice(FIXED), pump, |_, lent| {
        Ok(worker_stream(lent, Arc::clone(&rendered_on)))
    })
    .unwrap();
    assert_eq!(telemetry.callbacks(), 1);
    let driver = rendered_on.lock().unwrap().unwrap();
    assert_ne!(driver, thread::current().id());
    assert_eq!(*freed_on.lock().unwrap(), None);
    drop(running);
    assert_eq!(*freed_on.lock().unwrap(), Some(thread::current().id()));
    assert_eq!(Arc::strong_count(&telemetry), 1);
}

#[test]
fn a_running_stream_dropped_on_another_thread_frees_the_pump_there() {
    let (pump, freed_on, _telemetry) = watched_pump();
    let rendered_on: Slot = Arc::default();
    let running: Box<dyn RunningStream> = Box::new(
        open_stream(&choice(FIXED), pump, |_, lent| {
            Ok(worker_stream(lent, Arc::clone(&rendered_on)))
        })
        .unwrap(),
    );
    let there = thread::spawn(move || {
        drop(running);
        thread::current().id()
    })
    .join()
    .unwrap();
    assert_ne!(there, thread::current().id());
    assert_eq!(*freed_on.lock().unwrap(), Some(there));
}

#[test]
fn a_fixed_buffer_the_device_refuses_is_retried_once_with_the_default_buffer_and_the_same_pump() {
    let (pump, observer) = watched();
    let attempts: Arc<Mutex<Vec<(BufferChoice, usize)>>> = Arc::default();
    let log: Log = Arc::default();
    let running = open_stream(&choice(FIXED), pump, |attempt, mut lent| {
        let identity = Arc::as_ptr(&lent.get_mut().unwrap().telemetry()) as usize;
        let mut seen = attempts.lock().unwrap();
        seen.push((attempt.buffer, identity));
        if seen.len() == 1 {
            Err(BackendError::UnsupportedConfig)
        } else {
            Ok(InlineStream::new(lent, &log, &observer))
        }
    })
    .unwrap();
    let seen = attempts.lock().unwrap().clone();
    assert_eq!(
        seen.iter().map(|(buffer, _)| *buffer).collect::<Vec<_>>(),
        vec![FIXED, BufferChoice::Default]
    );
    assert_eq!(seen[0].1, seen[1].1);
    assert!(!observer.is_freed());
    drop(running);
    assert_eq!(observer.freed_on(), Some(thread::current().id()));
}

#[test]
fn a_second_refusal_ends_in_that_error_and_frees_the_pump_here() {
    let (pump, observer) = watched();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let result: Result<Running<()>, BackendError> =
        open_stream(&choice(FIXED), pump, |attempt, _lent| {
            calls.lock().unwrap().push(attempt.buffer);
            Err(BackendError::UnsupportedConfig)
        });
    assert_eq!(result.err(), Some(BackendError::UnsupportedConfig));
    assert_eq!(*calls.lock().unwrap(), vec![FIXED, BufferChoice::Default]);
    assert!(observer.is_freed());
    assert_eq!(observer.freed_on(), Some(thread::current().id()));
}

#[test]
fn the_error_of_the_second_attempt_is_the_one_reported() {
    let (pump, observer) = watched();
    let calls = Arc::new(Mutex::new(0));
    let result: Result<Running<()>, BackendError> =
        open_stream(&choice(FIXED), pump, |_, _lent| {
            let mut calls = calls.lock().unwrap();
            *calls += 1;
            Err(if *calls == 1 {
                BackendError::UnsupportedConfig
            } else {
                BackendError::Busy
            })
        });
    assert_eq!(result.err(), Some(BackendError::Busy));
    assert!(observer.is_freed());
}

#[test]
fn nothing_but_a_refused_fixed_buffer_is_retried() {
    let other_errors = [
        BackendError::DeviceMissing,
        BackendError::HostUnavailable,
        BackendError::Busy,
        BackendError::Permission,
        BackendError::Other("the driver said no".to_owned()),
    ];
    for error in other_errors {
        let (pump, observer) = watched();
        let calls = Arc::new(Mutex::new(0));
        let result: Result<Running<()>, BackendError> =
            open_stream(&choice(FIXED), pump, |_, _lent| {
                *calls.lock().unwrap() += 1;
                Err(error.clone())
            });
        assert_eq!(result.err(), Some(error.clone()));
        assert_eq!(*calls.lock().unwrap(), 1, "{error:?}");
        assert!(observer.is_freed(), "{error:?}");
    }
    let (pump, observer) = watched();
    let calls = Arc::new(Mutex::new(0));
    let result: Result<Running<()>, BackendError> =
        open_stream(&choice(BufferChoice::Default), pump, |_, _lent| {
            *calls.lock().unwrap() += 1;
            Err(BackendError::UnsupportedConfig)
        });
    assert_eq!(result.err(), Some(BackendError::UnsupportedConfig));
    assert_eq!(*calls.lock().unwrap(), 1);
    assert!(observer.is_freed());
}

#[test]
fn a_builder_that_keeps_the_callback_alive_leaves_nothing_to_retry_with() {
    let (pump, observer) = watched();
    let calls = Arc::new(Mutex::new(0));
    let hoard: Arc<Mutex<Vec<Lent<Pump>>>> = Arc::default();
    let result: Result<Running<()>, BackendError> = open_stream(&choice(FIXED), pump, |_, lent| {
        *calls.lock().unwrap() += 1;
        hoard.lock().unwrap().push(lent);
        Err(BackendError::UnsupportedConfig)
    });
    assert_eq!(result.err(), Some(BackendError::UnsupportedConfig));
    assert_eq!(*calls.lock().unwrap(), 1);
    assert!(!observer.is_freed());
    hoard.lock().unwrap().clear();
    assert!(observer.is_freed());
}

struct Counted(Arc<Mutex<u32>>);

impl Drop for Counted {
    fn drop(&mut self) {
        *self.0.lock().unwrap() += 1;
    }
}

#[test]
fn a_lent_value_is_parked_not_destroyed_and_can_be_claimed_once() {
    let drops = Arc::new(Mutex::new(0));
    let (mut lent, claim) = lend(Counted(Arc::clone(&drops)));
    assert!(lent.get_mut().is_some());
    assert!(claim.take().is_none());
    drop(lent);
    assert_eq!(*drops.lock().unwrap(), 0);
    let value = claim.take().expect("the value was parked");
    assert!(claim.take().is_none());
    drop(value);
    assert_eq!(*drops.lock().unwrap(), 1);
}

#[test]
fn a_value_parked_by_another_thread_is_destroyed_by_whoever_holds_it_last() {
    let freed_on: Slot = Arc::default();
    struct Marked(Slot);
    impl Drop for Marked {
        fn drop(&mut self) {
            *self.0.lock().unwrap() = Some(thread::current().id());
        }
    }
    let (lent, claim) = lend(Marked(Arc::clone(&freed_on)));
    thread::spawn(move || drop(lent)).join().unwrap();
    assert_eq!(*freed_on.lock().unwrap(), None);
    drop(claim.take());
    assert_eq!(*freed_on.lock().unwrap(), Some(thread::current().id()));
}

#[test]
fn a_value_lent_and_never_claimed_is_still_destroyed() {
    let drops = Arc::new(Mutex::new(0));
    let (lent, claim) = lend(Counted(Arc::clone(&drops)));
    drop(lent);
    drop(claim);
    assert_eq!(*drops.lock().unwrap(), 1);
}

#[test]
fn the_running_stream_and_its_pieces_can_cross_threads() {
    fn assert_send<T: Send + 'static>() {}
    assert_send::<Running<InlineStream>>();
    assert_send::<Running<WorkerStream>>();
    assert_send::<Lent<Pump>>();
    assert_send::<Box<dyn RunningStream>>();
}

#[test]
fn a_claim_can_look_at_the_parked_value_without_taking_it() {
    let drops = Arc::new(Mutex::new(0));
    let (lent, claim) = lend(Counted(Arc::clone(&drops)));
    assert!(!claim.is_parked());
    drop(lent);
    assert!(claim.is_parked());
    assert!(claim.is_parked());
    assert_eq!(*drops.lock().unwrap(), 0);
    assert!(claim.take().is_some());
    assert!(!claim.is_parked());
}

fn releasing_worker_stream(
    mut lent: Lent<Pump>,
) -> (WorkerStream, mpsc::Sender<()>, mpsc::Receiver<()>) {
    let (stop, stopped) = mpsc::channel::<()>();
    let (release, released) = mpsc::channel::<()>();
    let (dropped_signal, dropped) = mpsc::channel::<()>();
    let (ready, started) = mpsc::channel::<()>();
    let worker = thread::spawn(move || {
        lent.get_mut().unwrap().render(&mut [1.0_f32; 128]);
        ready.send(()).unwrap();
        let _ = released.recv();
        drop(lent);
        dropped_signal.send(()).unwrap();
        let _ = stopped.recv();
    });
    started.recv().unwrap();
    let stream = WorkerStream {
        stop: Some(stop),
        worker: Some(worker),
    };
    (stream, release, dropped)
}

#[test]
fn a_driver_that_drops_its_callback_while_the_stream_is_held_makes_it_report_released() {
    let (pump, freed_on, _telemetry) = watched_pump();
    let mut signals = None;
    let running: Box<dyn RunningStream> = Box::new(
        open_stream(&choice(FIXED), pump, |_, lent| {
            let (stream, release, dropped) = releasing_worker_stream(lent);
            signals = Some((release, dropped));
            Ok(stream)
        })
        .unwrap(),
    );
    let (release, dropped) = signals.unwrap();
    assert!(!running.released());
    release.send(()).unwrap();
    dropped.recv().unwrap();
    assert!(running.released());
    assert!(running.released());
    assert_eq!(*freed_on.lock().unwrap(), None);
    drop(running);
    assert_eq!(*freed_on.lock().unwrap(), Some(thread::current().id()));
}

#[test]
fn a_stream_whose_callback_is_alive_is_not_released() {
    let (pump, observer) = watched();
    let log: Log = Arc::default();
    let running = open_stream(&choice(FIXED), pump, |_, lent| {
        Ok(InlineStream::new(lent, &log, &observer))
    })
    .unwrap();
    assert!(!running.released());
    assert!(!observer.is_freed());
}
