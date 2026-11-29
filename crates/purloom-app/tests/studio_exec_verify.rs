mod lifecycle_support;
mod studio_exec_support;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use lifecycle_support::{expected_new_project, names, pcm16, Temp};
use purloom_app::lifecycle::{project_file, Choice};
use purloom_app::studio::{Jobs, Request, StudioEvent};
use purloom_app::{open_workbench, render_workbench, PyramidState, Workbench};
use purloom_audio_io::{encode_wav, Dither, OutputFormat};
use purloom_core::{save_atomic, AssetId, AssetStatus, Project};
use purloom_ui::views::{ArrangementAction, DragPhase};
use purloom_ui::Modifiers;
use studio_exec_support::{ctx, notices, project_in, sources, Rig};

fn finished(added: usize, skipped: usize) -> StudioEvent {
    StudioEvent::ImportFinished { added, skipped }
}

fn saved_tone(temp: &Temp, name: &str, amplitude: f32, seconds: usize) -> PathBuf {
    let home = temp.join(name);
    fs::create_dir_all(&home).unwrap();
    let samples = vec![amplitude; 44_100 * seconds];
    let bytes = encode_wav(&samples, 1, 44_100, OutputFormat::Pcm16, Dither::None).unwrap();
    let source = home.join("tone.wav");
    fs::write(&source, bytes).unwrap();
    let (folder, mut rig) = (home.join("p"), Rig::empty());
    rig.studio.request(Request::New {
        folder: folder.clone(),
    });
    rig.studio.request(Request::Import {
        files: vec![source],
    });
    rig.idle();
    rig.studio.request(Request::Save);
    rig.idle();
    folder
}

fn land(bench: &mut Workbench, folder: &Path) {
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut clock = 0.0;
    while bench.folder() != folder {
        assert!(Instant::now() < deadline, "the open never landed");
        clock += 1.0;
        bench.poll(clock);
        std::thread::yield_now();
    }
    bench.wait_waveforms();
}

#[test]
fn a_file_without_audio_is_reported_and_never_counted_as_added() {
    let temp = Temp::new("silent");
    let mut rig = Rig::empty();
    rig.studio.request(Request::New {
        folder: temp.join("p"),
    });
    let empty = temp.join("empty.wav");
    fs::write(&empty, pcm16(0, 44_100, 1)).unwrap();
    let real = sources(&temp.join("in")).remove(0);
    rig.studio.take_events();
    rig.studio.request(Request::Import {
        files: vec![empty.clone(), real],
    });
    rig.idle();
    let events = rig.studio.take_events();
    assert_eq!(events[0], finished(1, 1));
    let found = notices(&events);
    assert_eq!(found.len(), 1);
    assert!(found[0].contains("empty.wav") && found[0].ends_with("contains no audio"));
    let project = rig.studio.project();
    let counts = (
        project.assets().len(),
        project.tracks().len(),
        project.clips().len(),
    );
    assert_eq!(counts, (1, 1, 1));
    rig.studio.request(Request::Import { files: vec![empty] });
    rig.idle();
    assert_eq!(rig.studio.take_events()[0], finished(0, 1));
    assert_eq!(rig.studio.history().undo_len(), 1);
}

fn drag(clip: u64, phase: DragPhase) -> ArrangementAction {
    ArrangementAction::ClipDrag {
        clip,
        phase,
        delta_ticks: 0.0,
        delta_rows: 0,
        modifiers: Modifiers::default(),
    }
}

fn held_by_a_drag(temp: &Temp) -> (Rig, PathBuf, u64) {
    let (mut rig, folder) = (Rig::empty(), temp.join("p"));
    rig.studio.request(Request::New {
        folder: folder.clone(),
    });
    let files = sources(&temp.join("in"));
    rig.studio.request(Request::Import {
        files: vec![files[0].clone()],
    });
    rig.idle();
    let clip = rig.studio.project().clips().keys().next().unwrap().0;
    rig.studio.apply(drag(clip, DragPhase::Begin), ctx());
    rig.studio.take_events();
    rig.studio.request(Request::Import {
        files: vec![files[1].clone()],
    });
    rig.delivered(2);
    (rig, folder, clip)
}

#[test]
fn an_import_that_lands_during_a_drag_waits_for_the_editor_and_commits_when_it_is_free() {
    let temp = Temp::new("drag");
    let (mut rig, folder, clip) = held_by_a_drag(&temp);
    let before = rig.studio.project().snapshot();
    assert!(rig.studio.take_events().is_empty());
    assert!(rig.studio.jobs().importing == 1 && rig.studio.wants_frame());
    assert_eq!(names(&folder.join("media")), ["a.wav", "b.wav"]);
    rig.studio.apply(drag(clip, DragPhase::Cancel), ctx());
    assert_eq!(rig.studio.project(), &before);
    rig.idle();
    assert_eq!(rig.studio.take_events(), [finished(1, 0)]);
    assert_eq!(rig.studio.project().clips().len(), 2);
    assert_eq!(rig.studio.history().undo_len(), 2);
    let ready = rig.studio.waveform_state(AssetId(before.next_id()));
    assert!(matches!(ready, Some(PyramidState::Ready(_))));
}

#[test]
fn an_import_held_for_the_editor_is_dropped_when_the_document_is_replaced() {
    let temp = Temp::new("held");
    let (mut rig, _, _) = held_by_a_drag(&temp);
    let fresh = temp.join("fresh");
    rig.studio.request(Request::New {
        folder: fresh.clone(),
    });
    rig.studio.answer(Choice::Discard);
    assert_eq!(rig.studio.jobs().importing, 0);
    rig.idle();
    let folder = fresh;
    assert_eq!(rig.studio.take_events(), [StudioEvent::Opened { folder }]);
    assert_eq!(rig.studio.project(), &expected_new_project());
}

#[test]
fn an_import_held_for_the_editor_is_dropped_at_exit() {
    let temp = Temp::new("heldexit");
    let (mut rig, _, _) = held_by_a_drag(&temp);
    rig.studio.request(Request::Close);
    rig.studio.answer(Choice::Discard);
    assert!(rig.studio.poll(1.0).exit);
    assert_eq!(rig.studio.jobs(), Jobs::default());
    assert!(rig.studio.take_events().is_empty());
}

#[test]
fn imports_held_for_the_editor_commit_in_the_order_they_landed_within_one_poll() {
    let temp = Temp::new("order");
    let (mut rig, _, clip) = held_by_a_drag(&temp);
    let third = temp.join("in").join("c.wav");
    rig.studio.request(Request::Import { files: vec![third] });
    rig.delivered(3);
    assert_eq!(rig.studio.jobs().importing, 2);
    rig.studio.apply(drag(clip, DragPhase::Cancel), ctx());
    rig.studio.poll(rig.clock + 1.0);
    let project = rig.studio.project();
    let names: Vec<_> = project.tracks().iter().map(|t| t.name.as_str()).collect();
    let paths: Vec<_> = project
        .assets()
        .values()
        .map(|a| a.rel_path.as_str())
        .collect();
    assert_eq!(names, ["a", "b", "c"]);
    assert_eq!(paths, ["media/a.wav", "media/b.wav", "media/c.wav"]);
    assert_eq!(rig.studio.jobs().importing, 0);
    assert_eq!(rig.studio.take_events(), [finished(1, 0), finished(1, 0)]);
}

#[test]
fn two_imports_in_flight_commit_in_turn_and_share_one_asset() {
    let temp = Temp::new("twice");
    let mut rig = Rig::empty();
    rig.studio.request(Request::New {
        folder: temp.join("p"),
    });
    let file = sources(&temp.join("in")).remove(0);
    rig.studio.take_events();
    rig.studio.request(Request::Import {
        files: vec![file.clone()],
    });
    rig.studio.request(Request::Import { files: vec![file] });
    assert_eq!(rig.studio.jobs().importing, 2);
    rig.idle();
    assert_eq!(rig.studio.take_events(), [finished(1, 0), finished(1, 0)]);
    let project = rig.studio.project();
    let counts = (
        project.assets().len(),
        project.tracks().len(),
        project.clips().len(),
    );
    assert_eq!(counts, (1, 2, 2));
    assert_eq!(rig.studio.history().undo_len(), 2);
}

#[test]
fn one_loading_waveform_is_enough_to_keep_the_frontend_drawing() {
    let temp = Temp::new("one");
    let folder = saved_tone(&temp, "a", 0.25, 1);
    let mut rig = Rig::open(&folder);
    assert!(!rig.studio.wants_frame());
    rig.studio.start_waveforms();
    assert_eq!(rig.studio.pending_waveforms(), 1);
    assert!(rig.studio.wants_frame());
    rig.idle();
    assert!(!rig.studio.wants_frame());
}

#[test]
fn the_pyramids_of_an_import_are_ready_in_the_poll_that_lands_it() {
    let temp = Temp::new("ready");
    let mut rig = Rig::empty();
    rig.studio.request(Request::New {
        folder: temp.join("p"),
    });
    let files = sources(&temp.join("in"));
    rig.studio.request(Request::Import { files });
    rig.wait(|studio| studio.jobs().importing == 0);
    assert_eq!(rig.studio.pending_waveforms(), 0);
    let assets: Vec<_> = rig.studio.project().assets().keys().copied().collect();
    assert_eq!(assets.len(), 3);
    for asset in assets {
        let state = rig.studio.waveform_state(asset);
        assert!(matches!(state, Some(PyramidState::Ready(_))), "{asset:?}");
    }
}

#[test]
fn importing_the_original_of_a_changed_audio_file_leaves_it_changed_and_of_a_missing_one_repairs_it(
) {
    let temp = Temp::new("repair");
    let (files, folder) = (sources(&temp.join("in")), temp.join("p"));
    let mut rig = Rig::empty();
    rig.studio.request(Request::New {
        folder: folder.clone(),
    });
    rig.studio.request(Request::Import {
        files: vec![files[0].clone()],
    });
    rig.idle();
    rig.studio.request(Request::Save);
    rig.idle();
    let media = folder.join("media").join("a.wav");
    let original = fs::read(&media).unwrap();
    let changed = pcm16(100, 44_100, 9);
    fs::write(&media, &changed).unwrap();
    let mut rig = Rig::open(&folder);
    let asset = *rig.studio.project().assets().keys().next().unwrap();
    assert_eq!(rig.studio.statuses()[&asset], AssetStatus::HashMismatch);
    rig.studio.request(Request::Import {
        files: vec![files[0].clone()],
    });
    rig.idle();
    assert_eq!(rig.studio.take_events(), [finished(1, 0)]);
    assert_eq!(rig.studio.statuses()[&asset], AssetStatus::HashMismatch);
    assert!(rig.studio.waveform_state(asset).is_none());
    assert_eq!(fs::read(&media).unwrap(), changed);
    fs::remove_file(&media).unwrap();
    let mut rig = Rig::open(&folder);
    assert_eq!(rig.studio.statuses()[&asset], AssetStatus::Missing);
    rig.studio.request(Request::Import {
        files: vec![files[0].clone()],
    });
    rig.idle();
    assert_eq!(rig.studio.statuses()[&asset], AssetStatus::Ok);
    assert!(matches!(
        rig.studio.waveform_state(asset),
        Some(PyramidState::Ready(_))
    ));
    assert_eq!(fs::read(&media).unwrap(), original);
}

#[test]
fn importing_the_original_of_an_audio_path_that_cannot_be_read_leaves_it_unreadable() {
    let temp = Temp::new("unreadable");
    let folder = saved_tone(&temp, "a", 0.25, 1);
    let media = folder.join("media").join("tone.wav");
    fs::remove_file(&media).unwrap();
    fs::create_dir(&media).unwrap();
    let mut rig = Rig::open(&folder);
    let asset = *rig.studio.project().assets().keys().next().unwrap();
    let unreadable =
        |rig: &Rig| matches!(rig.studio.statuses()[&asset], AssetStatus::Unreadable(_));
    assert!(unreadable(&rig));
    let source = temp.join("a").join("tone.wav");
    rig.studio.request(Request::Import {
        files: vec![source],
    });
    rig.idle();
    assert_eq!(rig.studio.take_events(), [finished(1, 0)]);
    assert!(unreadable(&rig) && rig.studio.waveform_state(asset).is_none());
    assert!(media.is_dir());
}

#[test]
fn a_flood_of_failed_files_cannot_push_the_summary_out_of_the_event_queue() {
    let temp = Temp::new("flood");
    let mut rig = Rig::empty();
    rig.studio.request(Request::New {
        folder: temp.join("p"),
    });
    rig.studio.take_events();
    let files = (0..300).map(|n| temp.join(format!("absent{n}.wav")));
    rig.studio.request(Request::Import {
        files: files.collect(),
    });
    rig.idle();
    let events = rig.studio.take_events();
    assert_eq!(events[0], finished(0, 300));
    let found = notices(&events);
    assert_eq!(found.len(), 9);
    assert_eq!(found[8], "292 more notices were left out");
    assert_eq!(rig.studio.dropped_events(), 0);
}

#[test]
fn a_batch_at_the_cap_shows_every_notice_and_one_over_it_counts_the_one_left_out() {
    let temp = Temp::new("edge");
    let mut rig = Rig::empty();
    rig.studio.request(Request::New {
        folder: temp.join("p"),
    });
    for count in [8, 9] {
        rig.studio.take_events();
        let files = (0..count).map(|n| temp.join(format!("absent{n}.wav")));
        rig.studio.request(Request::Import {
            files: files.collect(),
        });
        rig.idle();
        let events = rig.studio.take_events();
        let found = notices(&events);
        let left_out = (count > 8).then_some("1 more notices were left out");
        assert_eq!(found.len(), 8 + usize::from(left_out.is_some()));
        assert_eq!(found.get(8).copied(), left_out);
    }
}

#[test]
fn a_project_with_many_lost_audio_files_opens_with_a_few_notices_and_a_count() {
    let temp = Temp::new("lost");
    let folder = project_in(&temp, "p");
    let mut project = Project::new();
    for n in 0..12 {
        let path = format!("media/m{n}.wav");
        project
            .add_asset(path, "0".repeat(64), 1, 48_000, 1_000)
            .unwrap();
    }
    save_atomic(&project, project_file(&folder)).unwrap();
    let mut rig = Rig::empty();
    rig.studio.request(Request::Open {
        folder: folder.clone(),
    });
    rig.idle();
    let events = rig.studio.take_events();
    assert_eq!(events[0], StudioEvent::Opened { folder });
    let found = notices(&events);
    assert_eq!(found.len(), 9);
    assert_eq!(found[8], "4 more notices were left out");
    assert_eq!(rig.studio.dropped_events(), 0);
}

#[test]
fn a_workbench_that_follows_a_replaced_document_draws_it_like_a_fresh_one() {
    let temp = Temp::new("follow");
    let a = saved_tone(&temp, "a", 0.5, 2);
    let others = [
        saved_tone(&temp, "b", 0.1, 2),
        saved_tone(&temp, "c", 0.3, 12),
    ];
    let mut bench = open_workbench(&a).unwrap();
    bench.load_waveforms(|| {});
    bench.wait_waveforms();
    render_workbench(&mut bench, 800, 400, 1.0);
    for folder in others {
        bench.request(Request::Open {
            folder: folder.clone(),
        });
        land(&mut bench, &folder);
        let shown = render_workbench(&mut bench, 800, 400, 1.0);
        let mut fresh = open_workbench(&folder).unwrap();
        fresh.load_waveforms(|| {});
        fresh.wait_waveforms();
        let expected = render_workbench(&mut fresh, 800, 400, 1.0);
        assert!(shown == expected, "{folder:?}");
    }
}
