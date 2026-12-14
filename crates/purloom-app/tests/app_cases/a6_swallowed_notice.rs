use crate::sim;

use std::sync::Arc;

use purloom_app::{DeviceSelector, SessionState};
use sim::{parts, Rig, SECOND};

fn notices_about_swallowed(rig: &Rig) -> Vec<String> {
    rig.session
        .status()
        .notices
        .into_iter()
        .filter(|notice| notice.contains("调度器接住了"))
        .collect()
}

/// Only a panic on the callback thread reaches the pump's slot. A DAG worker
/// can take both jobs, so require a new observation at each manual-clock instant.
fn until_a_panic_is_counted(rig: &mut Rig) {
    let telemetry = rig.sim.telemetry();
    let before = telemetry.panic_count();
    // Even three full batches fit the 96,000-frame fixture (3 × 200 × 128).
    for _ in 0..200 {
        rig.sim.render(128);
        if telemetry.panic_count() > before {
            break;
        }
    }
    assert!(
        telemetry.panic_count() > before,
        "no new callback panic was counted after {before}"
    );
    rig.session.tick();
}

#[test]
fn a_node_panic_that_the_scheduler_caught_raises_one_notice_per_place_and_ten_seconds() {
    purloom_engine::install_audio_panic_hook();
    let mut parts = parts(48_000, true);
    let (compile, probe) = sim::fake_compile_two_bombs(Arc::clone(&parts.pcm));
    parts.compile = compile;
    parts.probe = probe;
    let mut rig = parts.start(DeviceSelector::Default);
    rig.session.set_dag_workers(2);
    rig.running();
    rig.session.play().unwrap();

    until_a_panic_is_counted(&mut rig);
    let status = rig.session.status();
    assert_eq!(
        status.state,
        SessionState::Running,
        "the pump is not faulted"
    );
    assert_eq!(status.counters.rebuilds, 0);
    let first = notices_about_swallowed(&rig);
    assert_eq!(first.len(), 1, "{first:?}");
    assert!(
        first[0].contains("mod.rs:") && !first[0].contains("tests/sim"),
        "the notice names the file name and the line of the node that panicked, not its path: {}",
        first[0]
    );

    rig.advance(5 * SECOND);
    until_a_panic_is_counted(&mut rig);
    assert_eq!(
        notices_about_swallowed(&rig).len(),
        1,
        "the same place raised a second notice within 10 seconds"
    );

    rig.advance(5 * SECOND);
    until_a_panic_is_counted(&mut rig);
    assert_eq!(
        notices_about_swallowed(&rig).len(),
        2,
        "10 seconds later the place may raise one more"
    );
}
