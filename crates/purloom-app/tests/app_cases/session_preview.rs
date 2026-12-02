use crate::sim;

use std::sync::Arc;

use purloom_app::{BackendEvent, DeviceSelector, PreviewOutput, PreviewPhase, SessionState};
use purloom_audio_io::Pcm;
use purloom_core::TempoMap;
use sim::{parts, Rig, SECOND};

fn level(value: f32, frames: usize) -> Arc<Pcm> {
    Arc::new(Pcm::new(1, vec![value; frames].into_boxed_slice()).unwrap())
}

fn silent(samples: &[f32]) -> bool {
    samples.iter().all(|sample| sample.to_bits() == 0)
}

fn running(rate: u32) -> Rig {
    let mut rig = parts(rate, false).start(DeviceSelector::Default);
    rig.running();
    rig
}

fn output(rig: &Rig) -> PreviewOutput {
    rig.session.preview_output().expect("a running output")
}

#[test]
fn the_decode_output_is_known_only_while_the_stream_runs() {
    let mut rig = parts(44_100, false).start(DeviceSelector::Default);
    assert_eq!(
        rig.session.preview_output(),
        Err("The audio output is starting. Try again in a moment.".to_owned())
    );
    rig.running();
    assert_eq!(output(&rig).rate, 44_100);

    rig.sim.emit(BackendEvent::Rebuild);
    rig.session.tick();
    assert_eq!(rig.session.status().state, SessionState::Rebuilding);
    assert_eq!(
        rig.session.preview_output(),
        Err("The audio output is reopening. Try again in a moment.".to_owned())
    );
}

#[test]
fn a_preview_sounds_on_the_open_stream_beside_a_stopped_project_and_stop_ends_it() {
    let mut rig = running(48_000);
    let now = output(&rig);
    let stale = PreviewOutput {
        rate: 44_100,
        ..now
    };
    let refused = rig.session.preview_start(1, stale, level(0.5, 4_000));
    assert!(refused.unwrap_err().contains("changed"));
    assert_eq!(rig.session.preview_phase(1), PreviewPhase::Gone);

    rig.session
        .preview_start(1, now, level(0.5, 40_000))
        .unwrap();
    assert_eq!(rig.session.preview_phase(1), PreviewPhase::Queued);
    let out = rig.sim.render(1_000).unwrap();
    assert_eq!(rig.session.preview_phase(1), PreviewPhase::Playing);
    assert!(out
        .iter()
        .step_by(2)
        .skip(480)
        .take(500)
        .all(|sample| *sample == 0.5));
    let status = rig.session.status();
    assert!(!status.snapshot.playing);
    assert_eq!(status.snapshot.position, 0);

    rig.session.preview_stop(2);
    let out = rig.sim.render(1_000).unwrap();
    assert!(silent(&out[2 * 480..]));
    assert_eq!(rig.session.preview_phase(1), PreviewPhase::Ended);
    rig.session.tick();
}

#[test]
fn a_muted_session_keeps_a_preview_silent_but_lets_it_finish() {
    let mut rig =
        parts(48_000, false).start_with(DeviceSelector::Default, TempoMap::default(), true);
    rig.running();
    let now = output(&rig);
    rig.session
        .preview_start(1, now, level(0.5, 2_000))
        .unwrap();
    assert!(silent(&rig.sim.render(3_000).unwrap()));
    assert_eq!(rig.session.preview_phase(1), PreviewPhase::Ended);
}

#[test]
fn a_rebuilt_stream_forgets_the_preview_and_the_recovery_never_replays_it() {
    let mut rig = running(48_000);
    let before = output(&rig);
    rig.session
        .preview_start(1, before, level(0.5, 48_000))
        .unwrap();
    rig.sim.render(1_000).unwrap();
    assert_eq!(rig.session.preview_phase(1), PreviewPhase::Playing);

    rig.sim.emit(BackendEvent::Rebuild);
    rig.session.tick();
    assert_eq!(rig.session.preview_phase(1), PreviewPhase::Gone);
    assert!(rig
        .session
        .preview_start(2, before, level(0.5, 4_000))
        .is_err());

    rig.advance(SECOND);
    rig.running();
    assert_eq!(rig.session.preview_phase(1), PreviewPhase::Gone);
    assert!(silent(&rig.sim.render(2_000).unwrap()));
    let after = output(&rig);
    assert_eq!(after.rate, 48_000);
    assert_ne!(after.epoch, before.epoch);
}

#[test]
fn a_reroute_to_the_same_rate_still_changes_the_output_and_refuses_the_old_one() {
    let mut rig = running(48_000);
    let before = output(&rig);
    rig.sim.emit(BackendEvent::Rerouted);
    rig.session.tick();
    assert_eq!(rig.session.status().state, SessionState::Running);
    let after = output(&rig);
    assert_eq!(after.rate, before.rate);
    assert_ne!(after.epoch, before.epoch);

    let refused = rig.session.preview_start(1, before, level(0.5, 4_000));
    assert!(refused.unwrap_err().contains("changed"));
    assert_eq!(rig.session.preview_phase(1), PreviewPhase::Gone);
    rig.session
        .preview_start(1, after, level(0.5, 4_000))
        .unwrap();
}

#[test]
fn a_faulted_stream_refuses_previews_and_reports_none_as_playing() {
    let mut rig = running(48_000);
    let now = output(&rig);
    rig.session
        .preview_start(1, now, level(0.5, 48_000))
        .unwrap();
    rig.sim.render(1_000).unwrap();
    rig.sim.render_wrong_sample_type();
    rig.session.tick();
    assert_eq!(rig.session.status().state, SessionState::Faulted);
    let refusal =
        "The audio output stopped working and stays silent. Choose View > Restart Audio Output to hear previews."
            .to_owned();
    assert_eq!(rig.session.preview_output(), Err(refusal.clone()));
    assert_eq!(
        rig.session.preview_start(2, now, level(0.5, 4_000)),
        Err(refusal)
    );
    assert_eq!(rig.session.preview_phase(1), PreviewPhase::Gone);
}
