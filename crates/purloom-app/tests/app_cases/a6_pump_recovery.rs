use crate::sim;

use std::sync::Arc;

use purloom_app::{DeviceSelector, SessionState};
use sim::{parts, Rig, SECOND};

fn is_silent(samples: &[f32]) -> bool {
    samples.iter().all(|sample| sample.to_bits() == 0)
}

fn rig_with_bombs(bombs: usize) -> Rig {
    let mut parts = parts(48_000, true);
    let (compile, probe) = sim::fake_compile_bomb(Arc::clone(&parts.pcm), bombs);
    parts.compile = compile;
    parts.probe = probe;
    let mut rig = parts.start(DeviceSelector::Default);
    rig.running();
    rig.session.play().unwrap();
    rig
}

/// Three callbacks run, the fourth one panics, then the session notices.
fn go_off(rig: &mut Rig) {
    for _ in 0..4 {
        rig.sim.render(480);
    }
    rig.session.tick();
}

fn rebuild_notices(rig: &Rig) -> usize {
    rig.session
        .status()
        .notices
        .iter()
        .filter(|notice| notice.contains("正在重建音频输出"))
        .count()
}

#[test]
fn a_panic_in_the_callback_rebuilds_the_pump_and_sound_returns() {
    let mut rig = rig_with_bombs(1);
    for _ in 0..3 {
        assert!(!is_silent(&rig.sim.render(480).unwrap()));
    }
    let before = rig.sim.telemetry().position();
    assert_eq!(before, 3 * 480);
    assert!(
        is_silent(&rig.sim.render(480).unwrap()),
        "the bomb goes off"
    );
    rig.session.tick();
    assert_eq!(rig.session.status().state, SessionState::Rebuilding);

    let status = rig.running();
    assert_eq!(rig.sim.opens().len(), 2);
    assert_eq!(rig.sim.dropped_streams(), 1);
    assert_eq!(status.counters.rebuilds, 1);
    assert_eq!(rebuild_notices(&rig), 1);
    assert!(
        status
            .notices
            .iter()
            .any(|notice| notice.contains("第 1 次") && notice.contains("60 秒内最多 3 次")),
        "{:?}",
        status.notices
    );

    let mut heard = Vec::new();
    for _ in 0..3 {
        heard.extend(rig.sim.render(480).unwrap());
    }
    assert!(!is_silent(&heard), "the new pump is silent");
    assert_eq!(
        rig.sim.telemetry().position(),
        before + 3 * 480,
        "the new pump starts where the last good callback of the old one ended"
    );
}

#[test]
fn a_pump_that_keeps_panicking_ends_in_faulted_after_three_rebuilds() {
    let mut rig = rig_with_bombs(usize::MAX);
    for round in 1..=3 {
        go_off(&mut rig);
        assert_eq!(
            rig.session.status().state,
            SessionState::Rebuilding,
            "panic {round}"
        );
        rig.running();
        assert_eq!(rig.sim.opens().len(), round + 1, "after panic {round}");
    }
    go_off(&mut rig);
    assert_eq!(rig.session.status().state, SessionState::Faulted);
    assert_eq!(rig.sim.opens().len(), 4);

    for _ in 0..10 {
        rig.advance(61 * SECOND);
        rig.session.tick();
    }
    let status = rig.session.status();
    assert_eq!(status.state, SessionState::Faulted);
    assert_eq!(rig.sim.opens().len(), 4);
    assert_eq!(rebuild_notices(&rig), 3);
    assert!(
        status
            .notices
            .iter()
            .any(|notice| notice == "the audio callback failed and stays silent"),
        "{:?}",
        status.notices
    );
}

#[test]
fn panics_spaced_by_more_than_the_window_never_exhaust_the_budget() {
    let mut rig = rig_with_bombs(usize::MAX);
    for round in 1..=4 {
        go_off(&mut rig);
        assert_eq!(
            rig.session.status().state,
            SessionState::Rebuilding,
            "panic {round}"
        );
        rig.running();
        rig.advance(61 * SECOND);
    }
    assert_eq!(rig.session.status().state, SessionState::Running);
    assert_eq!(rig.sim.opens().len(), 5);
    assert_eq!(rebuild_notices(&rig), 4);
}
