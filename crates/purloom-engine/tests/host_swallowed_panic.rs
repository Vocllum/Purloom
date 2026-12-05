mod common;
mod host_common;

use std::process::{Command, Output};
use std::sync::Arc;

use purloom_devices::StereoEffect;
use purloom_engine::{
    install_audio_panic_hook, DeviceFormat, Engine, HostState, ManualClock, Pump, PumpConfig,
    RenderPlan,
};

struct AlwaysBomb;

impl StereoEffect for AlwaysBomb {
    fn process(&mut self, _left: &mut [f32], _right: &mut [f32]) {
        panic!("node");
    }
}

fn two_bomb_plan() -> RenderPlan {
    let scaled = |seed| -> Vec<f32> {
        common::noise(30_000, seed)
            .iter()
            .map(|x| x * 0.4)
            .collect()
    };
    let pcm = common::stereo(&scaled(31), &scaled(32));
    common::plan(vec![
        common::bus_with(
            1,
            vec![common::whole(&pcm, 0)],
            vec![Box::new(AlwaysBomb)],
            [1.0, 1.0],
        ),
        common::bus_with(
            2,
            vec![common::whole(&pcm, 0)],
            vec![Box::new(AlwaysBomb)],
            [1.0, 1.0],
        ),
    ])
}

fn swallow() {
    println!();
    install_audio_panic_hook();
    let (mut engine, processor) =
        Engine::new(common::config().with_dag_workers(2), two_bomb_plan()).unwrap();
    let mut pump = Pump::new(
        processor,
        common::RATE,
        PumpConfig::new(DeviceFormat::F32, 2),
        Arc::new(ManualClock::new(0)),
    )
    .unwrap();
    engine.play().unwrap();
    let telemetry = pump.telemetry();
    let mut callbacks = 0;
    while telemetry.panic_count() == 0 && callbacks < 2_000 {
        pump.render(&mut [0.5_f32; 200]);
        callbacks += 1;
    }
    println!("CALLBACKS={callbacks}");
    println!("COUNT={}", telemetry.panic_count());
    println!("STATE_FAULTED={}", telemetry.state() == HostState::Faulted);
}

#[test]
fn child_entry() {
    if std::env::var("A6_CHILD").is_ok() {
        swallow();
    }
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

#[test]
fn a_node_that_panics_on_the_audio_thread_while_the_scheduler_catches_it_is_counted_and_does_not_fault_the_pump(
) {
    let out: Output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "child_entry", "--nocapture", "--test-threads=1"])
        .env("A6_CHILD", "1")
        .output()
        .unwrap();
    let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
    assert!(
        out.status.success(),
        "the child failed:\n{stderr}\n{stdout}"
    );
    assert!(stdout.contains("1 passed"), "{stdout}");
    let count: u64 = field(&stdout, "COUNT=").unwrap().parse().unwrap();
    assert!(
        count > 0,
        "no panic was ever caught on the audio thread in {} callbacks (the other thread took every job?)\n{stdout}",
        field(&stdout, "CALLBACKS=").unwrap_or_default()
    );
    assert_eq!(
        field(&stdout, "STATE_FAULTED=").as_deref(),
        Some("false"),
        "the scheduler's catch must keep the pump alive (this is today's behaviour and A6b is not part of A6)"
    );
}
