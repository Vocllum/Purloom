mod editor_common;
mod lifecycle_support;
mod studio_exec_support;
mod studio_port;
mod workbench_common;

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use lifecycle_support::{expected_new_project, Temp};
use purloom_app::studio::{PlaybackFactory, Request, Studio, StudioEvent};
use purloom_app::{open_workbench, render_workbench, AppAction};
use purloom_app::{PlaybackPort, PyramidRequest, PyramidState, PyramidWorker};
use purloom_audio_io::{PyramidBuilder, WaveformPyramid};
use purloom_core::{AssetId, AssetStatus, Project, Tick};
use studio_exec_support::{notices, sources, Rig, NO_PROJECT};
use studio_port::{ctx, Call, Handle, Recorder, NOT_ATTACHED};

fn tiny() -> WaveformPyramid {
    let mut builder = PyramidBuilder::new(1);
    builder.push(&[0.5; 600]);
    builder.finish()
}

fn frames(rig: &Rig, asset: u64) -> Option<u64> {
    match rig.studio.waveform_state(AssetId(asset)) {
        Some(PyramidState::Ready(pyramid)) => Some(pyramid.frames()),
        _ => None,
    }
}

fn saved_project(temp: &Temp, name: &str, picks: &[usize]) -> PathBuf {
    let (folder, mut rig) = (temp.join(name), Rig::empty());
    rig.studio.request(Request::New {
        folder: folder.clone(),
    });
    let all = sources(&temp.join("in"));
    let files = picks.iter().map(|pick| all[*pick].clone()).collect();
    rig.studio.request(Request::Import { files });
    rig.idle();
    rig.studio.request(Request::Save);
    rig.idle();
    folder
}

#[test]
fn the_waveform_worker_takes_a_pyramid_without_a_rebuild_and_leaves_the_rest_alone() {
    let mut worker = PyramidWorker::start();
    let path = PathBuf::from("/nowhere/purloom-1.wav");
    worker.open(vec![PyramidRequest {
        asset: AssetId(1),
        path,
    }]);
    worker.insert(AssetId(2), tiny());
    assert!(matches!(
        worker.state(AssetId(2)),
        Some(PyramidState::Ready(_))
    ));
    assert!(worker.pending() <= 1);
    worker.wait();
    assert!(matches!(
        worker.state(AssetId(1)),
        Some(PyramidState::Failed(_))
    ));
    assert!(matches!(
        worker.state(AssetId(2)),
        Some(PyramidState::Ready(_))
    ));
    worker.open(Vec::new());
    assert!(worker.state(AssetId(2)).is_none() && worker.pending() == 0);
}

#[test]
fn opened_and_imported_assets_get_peaks_and_a_replaced_document_drops_the_old_ones() {
    let temp = Temp::new("peaks");
    let (a, b) = (
        saved_project(&temp, "a", &[0, 1, 2]),
        saved_project(&temp, "b", &[2]),
    );
    let mut loading = Rig::open(&a);
    assert!(!loading.studio.wants_frame() && loading.studio.pending_waveforms() == 0);
    loading.studio.start_waveforms();
    assert_eq!(loading.studio.pending_waveforms(), 3);
    assert!(loading.studio.wants_frame());
    loading.idle();
    assert!(!loading.studio.wants_frame());
    let mut rig = Rig::empty();
    rig.studio.request(Request::Open { folder: a });
    rig.idle();
    let first = [frames(&rig, 1), frames(&rig, 4), frames(&rig, 7)];
    assert_eq!(first, [Some(352_800), Some(384_000), Some(768_000)]);
    rig.studio.request(Request::Open { folder: b });
    rig.idle();
    let second = [frames(&rig, 1), frames(&rig, 4), frames(&rig, 7)];
    assert_eq!(second, [Some(768_000), None, None]);
    let fresh = temp.join("fresh");
    rig.studio.request(Request::New { folder: fresh });
    assert_eq!((frames(&rig, 1), rig.studio.pending_waveforms()), (None, 0));
    let files = sources(&temp.join("in"));
    rig.studio.request(Request::Import { files });
    rig.idle();
    assert_eq!(frames(&rig, 1), Some(352_800));
    assert!(rig
        .studio
        .statuses()
        .values()
        .all(|s| *s == AssetStatus::Ok));
}

#[test]
fn opening_a_project_with_a_lost_audio_file_reports_it_and_loads_the_rest() {
    let temp = Temp::new("lost");
    let a = saved_project(&temp, "a", &[0, 1, 2]);
    fs::remove_file(a.join("media/b.wav")).unwrap();
    let mut rig = Rig::empty();
    rig.studio.request(Request::Open { folder: a.clone() });
    rig.idle();
    let lost = "media/b.wav: the audio file is missing";
    let events = rig.studio.take_events();
    assert_eq!(events[0], StudioEvent::Opened { folder: a });
    assert_eq!((notices(&events), events.len()), (vec![lost], 2));
    let statuses: Vec<_> = rig.studio.statuses().values().cloned().collect();
    assert_eq!(
        statuses,
        [AssetStatus::Ok, AssetStatus::Missing, AssetStatus::Ok]
    );
    let ready = [frames(&rig, 1), frames(&rig, 4), frames(&rig, 7)];
    assert_eq!(ready, [Some(352_800), None, Some(768_000)]);
    assert!(rig.studio.waveform_state(AssetId(4)).is_none());
}

#[test]
fn a_snapshot_workbench_has_every_waveform_ready_and_follows_a_replaced_document() {
    let temp = Temp::new("bench");
    let a = saved_project(&temp, "a", &[0, 1, 2]);
    let mut bench = open_workbench(&a).unwrap();
    bench.load_waveforms(|| {});
    bench.wait_waveforms();
    let assets: Vec<AssetId> = bench.project().assets().keys().copied().collect();
    assert_eq!(bench.pending_waveforms(), 0);
    for asset in &assets {
        assert!(matches!(
            bench.waveform_state(*asset),
            Some(PyramidState::Ready(_))
        ));
    }
    render_workbench(&mut bench, 800, 400, 1.0);
    assert!(bench.view_state().fitted);
    let folder = temp.join("fresh");
    bench.request(Request::New { folder });
    assert!(!bench.view_state().fitted && bench.project() == &expected_new_project());
    assert!(assets.iter().all(|a| bench.waveform_state(*a).is_none()));
    render_workbench(&mut bench, 800, 400, 1.0);
    assert!(bench.view_state().fitted);
    let plain = open_workbench(&a).unwrap();
    assert_eq!(plain.pending_waveforms(), 0);
}

fn counting(calls: &Rc<RefCell<Vec<PathBuf>>>, handle: &Handle) -> PlaybackFactory {
    let (calls, handle) = (Rc::clone(calls), handle.clone());
    Box::new(move |folder: &Path, _: &Project| -> Box<dyn PlaybackPort> {
        calls.borrow_mut().push(folder.to_path_buf());
        Box::new(Recorder(handle.clone()))
    })
}

#[test]
fn a_replace_recreates_the_port_for_the_new_folder_and_a_failed_open_keeps_the_old_one() {
    let temp = Temp::new("port");
    let (a, b) = (
        saved_project(&temp, "a", &[0]),
        saved_project(&temp, "b", &[1]),
    );
    let (calls, handle) = (Rc::new(RefCell::new(Vec::new())), Handle::new());
    let mut rig = Rig::new(|mut services| {
        services.playback = Some(counting(&calls, &handle));
        Studio::open_folder(&a, services).unwrap()
    });
    assert_eq!(*calls.borrow(), [a.clone()]);
    handle.take();
    rig.studio.request(Request::Open {
        folder: temp.join("absent"),
    });
    rig.idle();
    assert_eq!((calls.borrow().len(), handle.moves().len()), (1, 0));
    rig.studio.request(Request::Open { folder: b.clone() });
    rig.idle();
    assert_eq!(*calls.borrow(), [a, b]);
    assert_eq!(handle.moves(), [Call::Loop(None)]);
    let fresh = temp.join("fresh");
    rig.studio.request(Request::New {
        folder: fresh.clone(),
    });
    assert_eq!(calls.borrow().last(), Some(&fresh));
    assert!(rig.studio.can(AppAction::PlayStop));
}

#[test]
fn a_replace_drops_a_port_that_was_attached_by_hand_and_has_no_factory_to_make_another() {
    let temp = Temp::new("hand");
    let (a, b) = (
        saved_project(&temp, "a", &[0]),
        saved_project(&temp, "b", &[1]),
    );
    let mut rig = Rig::open(&a);
    let handle = Handle::new();
    rig.studio
        .attach_playback(Box::new(Recorder(handle.clone())));
    assert!(rig.studio.can(AppAction::PlayStop));
    rig.studio.request(Request::Open { folder: b });
    rig.idle();
    assert!(!rig.studio.can(AppAction::PlayStop));
    let applied = rig.studio.perform(AppAction::PlayStop, ctx());
    assert_eq!(applied.message.as_deref(), Some(NOT_ATTACHED));
    assert!(rig.studio.audio().is_none());
    let mut empty = Rig::empty();
    let refused = empty.studio.perform(AppAction::PlayStop, ctx());
    assert_eq!(refused.message.as_deref(), Some(NO_PROJECT));
}

#[test]
fn an_import_while_playing_swaps_the_plan_once_and_places_the_clips_at_the_play_start() {
    let temp = Temp::new("playing");
    let mut rig = Rig::open(&saved_project(&temp, "a", &[0]));
    let handle = Handle::new();
    rig.studio
        .attach_playback(Box::new(Recorder(handle.clone())));
    rig.studio.set_play_start(1_920.0);
    rig.studio.perform(AppAction::PlayStop, ctx());
    handle.take();
    let files = sources(&temp.join("in"));
    rig.studio.request(Request::Import {
        files: files[1..].to_vec(),
    });
    rig.idle();
    let moves = handle.moves();
    assert!(matches!(&moves[..], [Call::Changed(project)] if project == rig.studio.project()));
    assert!(rig.studio.audio().is_some_and(|status| status.playing));
    let clips = rig.studio.project().clips().values();
    let starts: Vec<Tick> = clips.map(|clip| clip.start).collect();
    assert_eq!(starts, [Tick(0), Tick(1_920), Tick(1_920)]);
}
