mod alloc_common;
mod common;
mod host_common;

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;

use alloc_common::heap_events_during;
use host_common::pump_on;
use purloom_devices::StereoEffect;
use purloom_engine::{
    install_audio_panic_hook, Clock, DeviceFormat, HostState, ManualClock, Pump, PumpConfig,
    RenderPlan, Telemetry,
};

static BOMB_LINE: AtomicU32 = AtomicU32::new(0);
static CLOCK_ARMED: AtomicBool = AtomicBool::new(false);

struct Bomb {
    calls: Arc<AtomicUsize>,
    explode_at: usize,
}

impl StereoEffect for Bomb {
    fn process(&mut self, _left: &mut [f32], _right: &mut [f32]) {
        let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        if call == self.explode_at {
            BOMB_LINE.store(line!() + 1, Ordering::SeqCst);
            panic!("bomb");
        }
    }
}

struct FlakyClock;

impl Clock for FlakyClock {
    fn now_ns(&self) -> u64 {
        if CLOCK_ARMED.load(Ordering::SeqCst) {
            panic!("clock");
        }
        0
    }
}

fn bomb_plan(explode_at: usize) -> RenderPlan {
    let scaled = |seed| -> Vec<f32> {
        common::noise(30_000, seed)
            .iter()
            .map(|x| x * 0.4)
            .collect()
    };
    let pcm = common::stereo(&scaled(31), &scaled(32));
    let bomb = Bomb {
        calls: Arc::new(AtomicUsize::new(0)),
        explode_at,
    };
    common::plan(vec![common::bus_with(
        1,
        vec![common::whole(&pcm, 0)],
        vec![Box::new(bomb)],
        [1.0, 1.0],
    )])
}

fn make_pump(plan: RenderPlan, clock: Arc<dyn Clock>) -> (purloom_engine::Engine, Pump) {
    let (mut engine, pump) = pump_on(plan, PumpConfig::new(DeviceFormat::F32, 2), clock);
    engine.play().unwrap();
    (engine, pump)
}

fn explode() {
    let (_engine, mut pump) = make_pump(bomb_plan(2), Arc::new(ManualClock::new(0)));
    let telemetry = pump.telemetry();
    pump.render(&mut [0.5_f32; 200]);
    pump.render(&mut [0.5_f32; 200]);
    println!("STATE_FAULTED={}", telemetry.state() == HostState::Faulted);
    println!("EXPECTED_LINE={}", BOMB_LINE.load(Ordering::SeqCst));
    match telemetry.panic_location() {
        Some(place) => {
            println!("LOCATION_FILE={}", place.file);
            println!("LOCATION_LINE={}", place.line);
            println!("LOCATION_COLUMN={}", place.column);
        }
        None => println!("LOCATION=none"),
    }
    println!("MESSAGE={}", telemetry.panic_message());
    println!("COUNT={}", telemetry.panic_count());
}

fn clock_outside_the_guard() {
    let (_engine, mut pump) = make_pump(bomb_plan(usize::MAX), Arc::new(FlakyClock));
    let telemetry = pump.telemetry();
    CLOCK_ARMED.store(true, Ordering::SeqCst);
    let result = catch_unwind(AssertUnwindSafe(|| pump.render(&mut [0.5_f32; 20])));
    CLOCK_ARMED.store(false, Ordering::SeqCst);
    println!("CAUGHT={}", result.is_err());
    println!("COUNT={}", telemetry.panic_count());
    println!("STATE_FAULTED={}", telemetry.state() == HostState::Faulted);
}

/// The child of the process tests below: libtest starts this very binary with `--exact child_entry --nocapture`,
/// so that the standard error holds exactly what the panic hooks print.
#[test]
fn child_entry() {
    let Ok(mode) = std::env::var("A6_CHILD") else {
        return;
    };
    // libtest prints "test child_entry ... " without a newline: start a line of our own.
    println!();
    match mode.as_str() {
        "hooked" => {
            install_audio_panic_hook();
            explode();
        }
        "plain" => explode(),
        "outside" => {
            install_audio_panic_hook();
            let _ = catch_unwind(|| panic!("outside"));
        }
        "clock" => {
            install_audio_panic_hook();
            clock_outside_the_guard();
        }
        other => panic!("unknown mode {other}"),
    }
}

fn child(mode: &str) -> Output {
    Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "child_entry", "--nocapture", "--test-threads=1"])
        .env("A6_CHILD", mode)
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn field(stdout: &str, key: &str) -> Option<String> {
    stdout
        .lines()
        .find_map(|line| line.strip_prefix(key))
        .map(str::to_owned)
}

fn assert_child_ran(out: &Output) {
    let stdout = text(&out.stdout);
    assert!(
        out.status.success(),
        "the child failed:\n{}\n{stdout}",
        text(&out.stderr)
    );
    assert!(
        stdout.contains("1 passed"),
        "the child did not run its test:\n{stdout}"
    );
}

#[test]
fn a_panic_in_the_callback_is_recorded_and_not_printed() {
    let out = child("hooked");
    assert_child_ran(&out);
    let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
    assert_eq!(
        stderr, "",
        "the hook must keep the panic of the callback off the standard error"
    );
    assert_eq!(field(&stdout, "STATE_FAULTED=").as_deref(), Some("true"));
    let file = field(&stdout, "LOCATION_FILE=").unwrap_or_else(|| panic!("no location:\n{stdout}"));
    assert!(file.ends_with("host_panic_hook.rs"), "{file}");
    assert_eq!(
        field(&stdout, "LOCATION_LINE="),
        field(&stdout, "EXPECTED_LINE="),
        "the recorded line is not the line of the panic"
    );
    assert!(field(&stdout, "MESSAGE=").unwrap().contains("bomb"));
    assert_eq!(field(&stdout, "COUNT=").as_deref(), Some("1"));
}

#[test]
fn without_the_hook_the_default_hook_prints_the_panic_and_nothing_is_recorded() {
    let out = child("plain");
    assert_child_ran(&out);
    let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
    assert!(stderr.contains("panicked at"), "{stderr}");
    assert!(stderr.contains("bomb"), "{stderr}");
    assert_eq!(field(&stdout, "COUNT=").as_deref(), Some("0"));
    assert_eq!(field(&stdout, "LOCATION=").as_deref(), Some("none"));
}

#[test]
fn a_panic_outside_the_callback_still_goes_to_the_hook_that_was_there_before() {
    let out = child("outside");
    assert_child_ran(&out);
    let stderr = text(&out.stderr);
    assert!(stderr.contains("panicked at"), "{stderr}");
    assert!(stderr.contains("outside"), "{stderr}");
}

#[test]
fn a_panic_in_the_pump_outside_the_guard_goes_to_the_hook_that_was_there_before() {
    let out = child("clock");
    assert_child_ran(&out);
    let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
    assert!(stderr.contains("panicked at"), "{stderr}");
    assert!(stderr.contains("clock"), "{stderr}");
    assert_eq!(field(&stdout, "CAUGHT=").as_deref(), Some("true"));
    assert_eq!(field(&stdout, "COUNT=").as_deref(), Some("0"));
    assert_eq!(field(&stdout, "STATE_FAULTED=").as_deref(), Some("false"));
}

const LONG: &str = "一二三四五六七八九十一二三四五六七八九十一二三四五六七八九十一二三四五六七八九十一二三四五六七八九十一二三四五六七八九十一二三四五六七八九十";

#[test]
fn recording_a_panic_keeps_its_place_and_the_start_of_its_message() {
    let telemetry = Telemetry::new();
    assert_eq!(telemetry.panic_count(), 0);
    assert!(telemetry.panic_location().is_none());
    let here = std::panic::Location::caller();
    telemetry.record_panic(
        Some(here),
        "index out of bounds: the len is 3 but the index is 5",
    );
    assert_eq!(telemetry.panic_count(), 1);
    let place = telemetry.panic_location().unwrap();
    assert_eq!(
        (place.file.as_str(), place.line),
        (here.file(), here.line())
    );
    assert_eq!(
        telemetry.panic_message(),
        "index out of bounds: the len is 3 but the index is 5"
    );
    telemetry.record_panic(Some(here), LONG);
    let kept = telemetry.panic_message();
    assert!(LONG.starts_with(&kept));
    assert_eq!(kept.chars().count(), 53, "160 bytes end inside a character");
    telemetry.record_panic(None, "");
    assert_eq!(telemetry.panic_count(), 3);
    assert!(telemetry.panic_location().is_none());
    assert_eq!(telemetry.panic_message(), "");
}

#[test]
fn recording_a_panic_never_allocates() {
    let telemetry = Telemetry::new();
    let here = std::panic::Location::caller();
    let message = "index out of bounds: the len is 3 but the index is 5";
    telemetry.record_panic(Some(here), message);
    let events = heap_events_during(|| {
        for _ in 0..1_000 {
            telemetry.record_panic(Some(here), message);
            telemetry.record_panic(Some(here), LONG);
            telemetry.record_panic(None, "");
        }
    });
    assert_eq!(events, 0);
    let mut best = u128::MAX;
    for _ in 0..7 {
        let started = Instant::now();
        for _ in 0..1_000 {
            telemetry.record_panic(Some(here), message);
        }
        best = best.min(started.elapsed().as_nanos());
    }
    println!("RECORD_NS_PER_CALL={}", best / 1_000);
}
