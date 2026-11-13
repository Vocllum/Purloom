mod common;
mod host_common;

use std::sync::Arc;

use host_common::plan_one;
use purloom_engine::{host_pair, DeviceFormat, HostControl, ManualClock, Pump, PumpConfig};

const RAMP: usize = 480;

fn rig(declick: bool) -> (HostControl, Pump) {
    let mut config = PumpConfig::new(DeviceFormat::F32, 2);
    config.declick = declick;
    host_pair(
        common::config(),
        config,
        plan_one(),
        Arc::new(ManualClock::new(0)),
    )
    .unwrap()
}

fn render(pump: &mut Pump, frames: usize) {
    let mut out = vec![0.0_f32; frames * 2];
    pump.render(&mut out);
}

#[test]
fn a_seek_is_unapplied_from_the_request_until_the_ramp_has_carried_it_out() {
    let (mut control, mut pump) = rig(true);
    assert!(!control.seek_unapplied());
    control.play().unwrap();
    render(&mut pump, 1_000);
    assert!(!control.seek_unapplied());

    control.seek(3_000).unwrap();
    assert!(control.seek_unapplied(), "queued, not yet taken");

    render(&mut pump, 100);
    assert!(
        control.seek_unapplied(),
        "taken, but the down ramp has not ended"
    );
    assert!(control.telemetry().seek_pending());

    render(&mut pump, RAMP);
    assert!(!control.seek_unapplied(), "executed");
    assert!(!control.telemetry().seek_pending());
}

#[test]
fn a_seek_on_a_stopped_transport_is_applied_by_the_callback_that_takes_it() {
    let (mut control, mut pump) = rig(true);
    control.seek(2_000).unwrap();
    assert!(control.seek_unapplied());
    render(&mut pump, 64);
    assert!(!control.seek_unapplied());
    assert_eq!(control.telemetry().position(), 2_000);
}

#[test]
fn without_declick_a_seek_is_applied_as_soon_as_it_is_taken() {
    let (mut control, mut pump) = rig(false);
    control.play().unwrap();
    render(&mut pump, 100);
    control.seek(3_000).unwrap();
    assert!(control.seek_unapplied());
    render(&mut pump, 64);
    assert!(!control.seek_unapplied());
}

#[test]
fn a_later_seek_replaces_an_earlier_one_that_was_still_deferred() {
    let (mut control, mut pump) = rig(true);
    control.play().unwrap();
    render(&mut pump, 1_000);
    control.seek(3_000).unwrap();
    render(&mut pump, 100);
    control.seek(4_000).unwrap();
    assert!(control.seek_unapplied());
    render(&mut pump, 100);
    assert!(control.seek_unapplied());
    render(&mut pump, 2 * RAMP);
    assert!(!control.seek_unapplied());
}

#[test]
fn a_rejected_seek_leaves_the_state_alone() {
    let (mut control, mut pump) = rig(true);
    control.play().unwrap();
    render(&mut pump, 100);
    assert!(control.seek(-1).is_err());
    assert!(!control.seek_unapplied());
}

#[test]
fn transport_requests_other_than_seeks_never_count_as_an_unapplied_seek() {
    let (mut control, mut pump) = rig(true);
    control.play().unwrap();
    assert!(!control.seek_unapplied());
    render(&mut pump, 1_000);
    control.stop().unwrap();
    assert!(!control.seek_unapplied());
    render(&mut pump, 100);
    assert!(!control.seek_unapplied());
}
