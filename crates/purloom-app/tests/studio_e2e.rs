mod export_job_common;
mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;

use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Instant;

use export_job_common::{partials, Probe};
use lifecycle_support::{expected_new_project, Temp};
use purloom_app::lifecycle::{create_project, project_file, Choice, Generation, Intent, MEDIA_DIR};
use purloom_app::studio::{
    FolderUse, Jobs, Need, NoticeKind, Question, Request, Services, Studio, StudioEvent,
    EVENT_LIMIT,
};
use purloom_app::{
    export_command, AppAction as A, Applied, BackendEvent, ExportRequest, PlaybackState,
    PyramidState, EXPORT_USAGE,
};
use purloom_audio_io::{AssetStore, OutputFormat, WavReader, DEFAULT_BUDGET_BYTES};
use purloom_core::{
    open_project, AssetStatus, Clip, ClipId, Command, Project, Tick, TrackId, TrackMix,
};
use purloom_engine::{export_project, ExportRange, ExportRate, ExportSettings, ModuleRegistry};
use purloom_gfx::Point;
use purloom_ui::views::{ArrangementAction as Act, ClipEdge, ContextTarget, DragPhase};
use studio_e2e_support::device::MS;
use studio_e2e_support::gestures::{click, ctx, NONE, SHIFT};
use studio_e2e_support::{
    copy_tree, notices, same_modulo_ids, stalled, without_audio, Session, NO_PROJECT, RATES,
    WATCHDOG,
};

const EVERY_ACTION: [A; 30] = [
    A::Undo,
    A::Redo,
    A::SelectAll,
    A::Escape,
    A::SelectClipPrev { extend: false },
    A::SelectClipNext { extend: true },
    A::SelectTrackAbove,
    A::SelectTrackBelow,
    A::DeleteSelection,
    A::DuplicateSelection,
    A::SplitAtPlayStart,
    A::NudgeLeft { fine: false },
    A::NudgeRight { fine: true },
    A::AddAudioTrack,
    A::MoveTrackUp,
    A::MoveTrackDown,
    A::PlayStop,
    A::StopOrHome,
    A::ToggleLoop,
    A::ZoomIn,
    A::ZoomOut,
    A::GridFiner,
    A::GridCoarser,
    A::ToggleAdaptiveGrid,
    A::ToggleSnap,
    A::NewProject,
    A::OpenProject,
    A::SaveProject,
    A::ImportAudio,
    A::ExportAudio,
];

fn refused() -> Applied {
    let message = Some(NO_PROJECT.to_owned());
    Applied {
        message,
        ..Applied::default()
    }
}

fn warning(text: &str) -> StudioEvent {
    let (kind, text) = (NoticeKind::Warning, text.to_owned());
    StudioEvent::Notice { kind, text }
}

fn step_1_an_empty_studio_refuses_every_edit(session: &mut Session) {
    let studio = &mut session.studio;
    assert!(!studio.is_open() && !studio.is_dirty());
    assert_eq!((studio.folder(), studio.edits()), (None, 0));
    assert_eq!(studio.project(), &Project::new());
    assert_eq!(studio.jobs(), Jobs::default());
    assert!(studio.question().is_none() && studio.audio().is_none());
    assert_eq!(studio.generation(), Generation(0));
    let (new, open) = (A::NewProject, A::OpenProject);
    assert!(studio.can(new) && studio.can(open) && studio.can(A::ZoomIn));
    for action in EVERY_ACTION {
        if ![new, open, A::SaveProject].contains(&action) {
            let refusal = !matches!(action, A::ZoomIn | A::ZoomOut | A::GridFiner)
                && !matches!(action, A::GridCoarser | A::ToggleAdaptiveGrid);
            assert_eq!(studio.can(action), !refusal, "{action:?}");
            let applied = studio.perform(action, ctx());
            let deferred = Applied {
                deferred: Some(action),
                ..Applied::default()
            };
            assert_eq!(
                applied,
                if refusal { refused() } else { deferred },
                "{action:?}"
            );
        }
    }
    let command = Command::AddTrack {
        name: "x".to_owned(),
    };
    assert_eq!(studio.commit(command), refused());
    assert_eq!(studio.commit_rename("x".to_owned()), refused());
    assert_eq!((studio.undo(), studio.redo()), (refused(), refused()));
    let click = purloom_ui::views::ArrangementAction::ClickClip {
        clip: 1,
        modifiers: NONE,
    };
    assert_eq!(studio.apply(click, ctx()), refused());
    studio.set_play_start(480.0);
    assert_eq!(studio.editor().play_start(), Tick(0));
    assert_eq!(studio.history().undo_len(), 0);
    assert!(studio.take_events().is_empty() && studio.take_context_menu().is_none());
    let deferred = |action| Applied {
        deferred: Some(action),
        ..Applied::default()
    };
    assert_eq!(studio.perform(new, ctx()), deferred(new));
    assert_eq!(studio.perform(open, ctx()), deferred(open));
    assert_eq!(Studio::needs(new), Some(Need::Folder(FolderUse::New)));
    assert_eq!(Studio::needs(open), Some(Need::Folder(FolderUse::Open)));
    assert_eq!(Studio::needs(A::ImportAudio), Some(Need::AudioFiles));
    assert_eq!(Studio::needs(A::ExportAudio), Some(Need::ExportTarget));
    assert!(
        EVERY_ACTION
            .iter()
            .filter(|a| Studio::needs(**a).is_some())
            .count()
            == 4
    );
    assert_eq!(studio.request(Request::Save), refused());
    let drop = vec![PathBuf::from("a.wav")];
    assert_eq!(studio.request(Request::Import { files: drop }), refused());
    assert_eq!(studio.perform(A::SaveProject, ctx()), refused());
    let notice = warning(NO_PROJECT);
    assert_eq!(
        studio.take_events(),
        [notice.clone(), notice.clone(), notice]
    );
    assert_eq!(session.wakes.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(session.devices.count(), 0);
}

fn step_2_new_writes_an_empty_project_file(session: &mut Session) -> PathBuf {
    let folder = session.path("song");
    let applied = session.studio.request(Request::New {
        folder: folder.clone(),
    });
    assert_eq!(applied, Applied::default());
    assert_eq!(
        session.events(),
        [StudioEvent::Opened {
            folder: folder.clone()
        }]
    );
    let studio = &session.studio;
    assert!(studio.is_open() && !studio.is_dirty());
    assert_eq!(studio.folder(), Some(folder.as_path()));
    assert_eq!((studio.edits(), studio.generation()), (0, Generation(1)));
    assert_eq!(studio.project(), &expected_new_project());
    let reopened = open_project(&project_file(&folder)).unwrap();
    assert_eq!(reopened.project, expected_new_project());
    assert!(reopened.asset_statuses.is_empty());
    assert_eq!(session.devices.count(), 1);
    session.trail.push(expected_new_project());
    folder
}

fn step_3_import_adds_three_assets_tracks_and_clips_in_one_undo_step(session: &mut Session) {
    let files = studio_e2e_support::sources(&session.path("drop"));
    let applied = session.studio.request(Request::Import { files });
    assert_eq!(applied, Applied::default());
    assert_eq!(session.studio.jobs().importing, 1);
    session.until("the import lands", |studio| studio.jobs().importing == 0);
    session.idle();
    let events = without_audio(session.events());
    assert_eq!(
        events,
        [StudioEvent::ImportFinished {
            added: 3,
            skipped: 0
        }]
    );
    let studio = &session.studio;
    let project = studio.project();
    assert_eq!((studio.history().undo_len(), studio.edits()), (1, 1));
    assert!(studio.is_dirty());
    let assets: Vec<_> = project.assets().values().collect();
    let found: Vec<_> = assets.iter().map(|a| (a.sample_rate, a.frames)).collect();
    assert_eq!(found, RATES.map(|rate| (rate, 8 * i64::from(rate))));
    assert!(assets.iter().all(|asset| asset.channels == 1));
    let names: Vec<_> = project.tracks().iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["a", "b", "c"]);
    assert_eq!(project.clips().len(), 3);
    for (row, ((track, asset), clip)) in project
        .tracks()
        .iter()
        .zip(&assets)
        .zip(project.clips().values())
        .enumerate()
    {
        assert_eq!((clip.track, clip.asset), (track.id, asset.id), "row {row}");
        assert_eq!((clip.start, clip.source_offset), (Tick(0), 0));
        assert_eq!(clip.source_frames, asset.frames);
        let end = project.clip_end(clip.id).unwrap().0;
        assert!(
            end.abs_diff(15_360) <= 1,
            "{end} at {} Hz",
            asset.sample_rate
        );
        let state = studio.waveform_state(asset.id);
        assert!(matches!(state, Some(PyramidState::Ready(_))), "{state:?}");
    }
    assert!(session.wakes.load(std::sync::atomic::Ordering::SeqCst) > 0);
    session.trail.push(project.snapshot());
}

fn step_3_a_broken_file_in_a_drop_is_reported_and_the_rest_is_imported(session: &mut Session) {
    let dir = session.path("drop-with-a-broken-file");
    fs::create_dir_all(&dir).unwrap();
    let broken = dir.join("broken.wav");
    fs::write(&broken, b"RIFF this is not a wave file").unwrap();
    let good = studio_e2e_support::tone(&dir.join("d.wav"), 48_000, 48_000, 9);
    let files = vec![broken, good];
    assert_eq!(
        session.studio.request(Request::Import { files }),
        Applied::default()
    );
    session.until("the import lands", |studio| studio.jobs().importing == 0);
    session.idle();
    let events = without_audio(session.events());
    let finished = StudioEvent::ImportFinished {
        added: 1,
        skipped: 1,
    };
    assert_eq!(events[0], finished, "{events:?}");
    let texts = notices(&events);
    assert!(
        texts.len() == 1 && texts[0].contains("broken.wav"),
        "{texts:?}"
    );
    assert!(matches!(
        &events[1],
        StudioEvent::Notice {
            kind: NoticeKind::Warning,
            ..
        }
    ));
    assert_eq!(events.len(), 2);
    let studio = &session.studio;
    let project = studio.project();
    let names: Vec<_> = project.tracks().iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["a", "b", "c", "d"]);
    assert_eq!((project.assets().len(), project.clips().len()), (4, 4));
    let last = project.clips().values().last().unwrap();
    assert_eq!((last.start, last.source_frames), (Tick(0), 48_000));
    assert_eq!(project.clip_end(last.id), Some(Tick(1_920)));
    assert_eq!((studio.history().undo_len(), studio.edits()), (2, 2));
    session.trail.push(project.snapshot());
}

fn rows(session: &Session) -> (Vec<TrackId>, Vec<ClipId>) {
    let project = session.studio.project();
    let tracks = project.tracks().iter().map(|track| track.id);
    (tracks.collect(), project.clips().keys().copied().collect())
}

fn shape(session: &Session, clip: ClipId) -> (i64, i64, i64) {
    let clip = session.studio.project().clips()[&clip];
    (clip.start.0, clip.source_offset, clip.source_frames)
}

fn clip_on(session: &Session, track: TrackId, start: i64) -> Clip {
    let clips = session.studio.project().clips().values();
    let found = clips
        .copied()
        .find(|c| c.track == track && c.start == Tick(start));
    found.unwrap_or_else(|| panic!("no clip on {track:?} at {start}"))
}

fn mixes(session: &Session) -> Vec<TrackMix> {
    session
        .studio
        .project()
        .tracks()
        .iter()
        .map(|t| t.mix)
        .collect()
}

fn step_4_drag_moves_snap_to_the_grid_and_change_rows(session: &mut Session) {
    let (tracks, clips) = rows(session);
    let (a, b) = (clips[0], clips[1]);
    assert!(session.studio.editor().snap.enabled);
    session.undone_and_redone("snapped move", |s| s.drag(a, (100.0, 0), NONE));
    assert_eq!(shape(session, a), (105, 0, 352_800));
    session.undone_and_redone("move with Shift", |s| s.drag(a, (100.0, 0), SHIFT));
    assert_eq!(shape(session, a).0, 205);
    let toggled = session.studio.perform(A::ToggleSnap, ctx());
    assert!(!toggled.changed && !session.studio.editor().snap.enabled);
    session.undone_and_redone("move without snapping", |s| s.drag(a, (100.0, 0), NONE));
    assert_eq!(shape(session, a).0, 305);
    session.studio.perform(A::ToggleSnap, ctx());
    assert!(session.studio.editor().snap.enabled);
    session.undone_and_redone("move to another row", |s| s.drag(b, (3_840.0, 2), NONE));
    let moved = session.studio.project().clips()[&b];
    assert_eq!((moved.track, moved.start), (tracks[3], Tick(3_840)));
    assert_eq!(
        moved.asset,
        session
            .studio
            .project()
            .assets()
            .keys()
            .nth(1)
            .copied()
            .unwrap()
    );
}

fn step_4_trims_cut_the_source_at_the_edges(session: &mut Session) {
    let (_, clips) = rows(session);
    let c = clips[2];
    session.undone_and_redone("trim the start", |s| s.trim(c, ClipEdge::Start, 1_920.0));
    assert_eq!(shape(session, c), (1_920, 96_000, 672_000));
    session.undone_and_redone("trim the end", |s| s.trim(c, ClipEdge::End, 13_440.0));
    assert_eq!(shape(session, c), (1_920, 96_000, 576_000));
    assert_eq!(session.studio.project().clip_end(c), Some(Tick(13_440)));
}

fn step_4_split_duplicate_and_delete(session: &mut Session) {
    let (tracks, clips) = rows(session);
    let (c, d) = (clips[2], clips[3]);
    assert!(session.studio.can(A::DuplicateSelection) && session.studio.can(A::Escape));
    assert!(!session.studio.perform(A::Escape, ctx()).changed);
    assert!(session.studio.editor().selection().clips.is_empty());
    assert!(!session.studio.can(A::SplitAtPlayStart) && !session.studio.can(A::DuplicateSelection));
    session.undone_and_redone("split at the play start", |s| {
        s.act(click(c));
        assert_eq!(s.studio.editor().play_start(), Tick(1_920));
        s.act(Act::SetPlayStart { tick: 7_680.0 });
        assert!(s.studio.can(A::SplitAtPlayStart));
        let applied = s.studio.perform(A::SplitAtPlayStart, ctx());
        let (halves, right) = (
            s.studio.editor().selection().clips.clone(),
            clip_on(s, tracks[2], 7_680),
        );
        assert_eq!(halves, [c, right.id].into());
        applied
    });
    let right = clip_on(session, tracks[2], 7_680);
    assert_eq!(shape(session, c), (1_920, 96_000, 288_000));
    assert_eq!(shape(session, right.id), (7_680, 384_000, 288_000));
    assert_eq!(right.asset, session.studio.project().clips()[&c].asset);
    session.act(click(d));
    session.undone_and_redone("duplicate", |s| {
        let applied = s.studio.perform(A::DuplicateSelection, ctx());
        let (picked, copy) = (
            s.studio.editor().selection().clips.clone(),
            clip_on(s, tracks[3], 1_920),
        );
        assert_eq!(picked, [copy.id].into());
        applied
    });
    let copy = clip_on(session, tracks[3], 1_920);
    assert_eq!(shape(session, copy.id), (1_920, 0, 48_000));
    assert_eq!(copy.asset, session.studio.project().clips()[&d].asset);
    session.act(click(right.id));
    session.undone_and_redone("delete", |s| s.studio.perform(A::DeleteSelection, ctx()));
    assert!(!session.studio.project().clips().contains_key(&right.id));
    assert!(session.studio.editor().selection().clips.is_empty());
    assert_eq!(session.studio.project().clips().len(), 5);
}

fn step_4_tracks_mix_and_loop(session: &mut Session) {
    session.undone_and_redone("add a track", |s| {
        let applied = s.studio.perform(A::AddAudioTrack, ctx());
        let added = s.studio.project().tracks().last().unwrap().id;
        assert_eq!(s.studio.editor().selection().tracks, [added].into());
        assert_eq!(s.studio.take_reveal(), Some(added));
        applied
    });
    let added = session.studio.project().tracks().last().unwrap().clone();
    assert_eq!(
        (added.name.as_str(), session.studio.project().tracks().len()),
        ("Audio 1", 5)
    );
    session.undone_and_redone("rename the track", |s| {
        s.act(Act::RenameTrack { track: 4 });
        assert_eq!(s.studio.editor().renaming(), Some(added.id));
        s.studio.commit_rename("Lead".to_owned())
    });
    assert_eq!(session.studio.project().tracks()[4].name, "Lead");
    assert_eq!(session.studio.editor().renaming(), None);
    let solos = |session: &Session| {
        mixes(session)
            .iter()
            .map(|mix| mix.solo)
            .collect::<Vec<_>>()
    };
    session.undone_and_redone("mute", |s| s.act(Act::ToggleMute { track: 0 }));
    assert_eq!(
        mixes(session)
            .iter()
            .map(|mix| mix.mute)
            .collect::<Vec<_>>(),
        [true, false, false, false, false]
    );
    session.undone_and_redone("solo", |s| {
        s.act(Act::ToggleSolo {
            track: 0,
            modifiers: NONE,
        })
    });
    assert_eq!(solos(session), [true, false, false, false, false]);
    session.undone_and_redone("a second solo", |s| {
        s.act(Act::ToggleSolo {
            track: 1,
            modifiers: NONE,
        })
    });
    assert_eq!(solos(session), [true, true, false, false, false]);
    session.undone_and_redone("exclusive solo", |s| {
        s.act(Act::ToggleSolo {
            track: 2,
            modifiers: SHIFT,
        })
    });
    assert_eq!(solos(session), [false, false, true, false, false]);
    session.undone_and_redone("exclusive solo off", |s| {
        s.act(Act::ToggleSolo {
            track: 2,
            modifiers: SHIFT,
        })
    });
    assert_eq!(solos(session), [false; 5]);
    session.undone_and_redone("gain drag", |s| s.gain(3, [1.5, 0.25, 0.5]));
    session.undone_and_redone("pan", |s| s.pan(1, -0.5));
    session.undone_and_redone("pan drag", |s| s.pan_drag(2, [0.25, -0.75, 0.5]));
    let mix = mixes(session);
    assert_eq!(
        (mix[3].gain, mix[1].pan, mix[2].pan, mix[0].pan, mix[0].gain),
        (0.5, -0.5, 0.5, 0.0, 1.0)
    );
    session.undone_and_redone("loop range", |s| s.loop_range(960.0, 3_840.0));
    let range = session.studio.project().loop_range().unwrap();
    assert_eq!((range.start, range.end), (Tick(960), Tick(3_840)));
    assert!(!session.studio.editor().loop_enabled());
    assert!(!session.studio.perform(A::ToggleLoop, ctx()).changed);
    assert!(session.studio.editor().loop_enabled());
}

fn step_4_the_whole_history_undone_and_redone_in_order(session: &mut Session) {
    let last = session.trail.len() - 1;
    let (before, edits) = (session.studio.project().snapshot(), session.studio.edits());
    assert_eq!(session.studio.history().undo_len(), last);
    assert_eq!(&session.trail[last], &before);
    for step in (0..last).rev() {
        assert!(session.studio.undo().changed, "undo {step}");
        assert!(
            same_modulo_ids(&session.trail[step], session.studio.project()),
            "undo {step}"
        );
    }
    let studio = &session.studio;
    assert!(!studio.can(A::Undo) && studio.can(A::Redo));
    assert_eq!(
        (studio.history().undo_len(), studio.history().redo_len()),
        (0, last)
    );
    assert_eq!(session.studio.project().next_id(), before.next_id());
    for step in 1..=last {
        assert!(session.studio.redo().changed, "redo {step}");
        assert!(
            same_modulo_ids(&session.trail[step], session.studio.project()),
            "redo {step}"
        );
        assert_eq!(
            session.studio.project().next_id(),
            before.next_id(),
            "redo {step}"
        );
    }
    assert!(session.studio.can(A::Undo) && !session.studio.can(A::Redo));
    assert_eq!(&before, session.studio.project());
    assert_eq!(session.studio.edits(), edits + 2 * last as u64);
}

fn play_for(session: &mut Session, frames: usize) -> Tick {
    let device = session.device();
    let mut left = frames;
    while left > 0 {
        let chunk = left.min(2_205);
        device.render(chunk);
        left -= chunk;
    }
    session.poll();
    session.status().position
}

fn stop(session: &mut Session) -> Tick {
    session.poll();
    let heard = session.status().position;
    assert_eq!(
        session.studio.perform(A::PlayStop, ctx()),
        Applied::default()
    );
    assert_eq!(session.studio.editor().play_start(), heard);
    session.device().render(2_205);
    session.poll();
    let settled = session.status();
    assert!(!settled.playing);
    assert!(
        (heard.0..=heard.0 + 25).contains(&settled.position.0),
        "{heard:?} {settled:?}"
    );
    heard
}

fn step_5_playback_on_the_simulated_device(session: &mut Session) {
    let device = session.device();
    session.settle();
    session.events();
    let status = session.status();
    let idle = (status.state, status.rate, status.playing, status.position);
    assert_eq!(idle, (PlaybackState::Running, Some(44_100), false, Tick(0)));
    assert!(session.studio.can(A::PlayStop) && session.studio.can(A::StopOrHome));
    assert!(!session.poll().wants_frame);
    session.act(Act::SetPlayStart { tick: 960.0 });
    assert_eq!(
        session.studio.perform(A::PlayStop, ctx()),
        Applied::default()
    );
    assert_eq!(play_for(session, 44_100), Tick(2_880));
    assert!(session.status().playing && session.poll().wants_frame);
    assert!(session.studio.take_peaks().iter().any(|peak| *peak > 0.0));
    let (tracks, clips) = rows(session);
    let before = (device.requests(), device.swaps(), device.changes.get());
    let begin_and_update = |s: &mut Session, phase| {
        let action = Act::ClipDrag {
            clip: clips[3].0,
            phase,
            delta_ticks: 960.0,
            delta_rows: 0,
            modifiers: NONE,
        };
        assert_eq!(s.act(action), Applied::default());
    };
    begin_and_update(session, DragPhase::Begin);
    begin_and_update(session, DragPhase::Update);
    device.advance(60 * MS);
    session.until_audio("nothing compiles", |status| !status.compiling);
    device.render(512);
    session.poll();
    let during = (device.requests(), device.swaps(), device.changes.get());
    assert_eq!(during, before);
    let released = Act::ClipDrag {
        clip: clips[3].0,
        phase: DragPhase::End,
        delta_ticks: 960.0,
        delta_rows: 0,
        modifiers: NONE,
    };
    assert!(session.act(released).changed);
    assert_eq!(device.changes.get(), before.2 + 1);
    session.settle();
    assert_eq!(
        (device.requests(), device.swaps()),
        (before.0 + 1, before.1 + 1)
    );
    assert!(session.studio.undo().changed);
    session.settle();
    assert_eq!(
        (device.requests(), device.swaps()),
        (before.0 + 2, before.1 + 2)
    );
    let quick = (device.requests(), device.swaps());
    let mix = session.studio.project().tracks()[0].mix;
    for gain in [0.9, 0.8, 0.7] {
        let mix = TrackMix { gain, ..mix };
        let command = Command::SetTrackMix { id: tracks[0], mix };
        assert!(session.studio.commit(command).changed);
        device.advance(10 * MS);
    }
    assert_eq!(device.requests(), quick.0);
    device.advance(60 * MS);
    session.poll();
    assert_eq!(device.requests(), quick.0);
    session.settle();
    assert_eq!((device.requests(), device.swaps()), quick);
    for _ in 0..3 {
        assert!(session.studio.undo().changed);
    }
    session.settle();
    assert_eq!(session.studio.project().tracks()[0].mix, mix);
    stop(session);
}

fn step_5_the_loop_wraps_and_stop_and_home_move_the_play_start(session: &mut Session) {
    let device = session.device();
    assert!(session.studio.editor().loop_enabled());
    session.act(Act::SetPlayStart { tick: 960.0 });
    assert_eq!(
        session.studio.perform(A::PlayStop, ctx()),
        Applied::default()
    );
    let wrapped = play_for(session, 77_175);
    assert!(wrapped.0.abs_diff(1_440) <= 1, "{wrapped:?}");
    assert_eq!(stop(session), wrapped);
    assert_eq!(
        session.studio.perform(A::PlayStop, ctx()),
        Applied::default()
    );
    play_for(session, 2_205);
    assert!(session.status().playing);
    assert_eq!(
        session.studio.perform(A::StopOrHome, ctx()),
        Applied::default()
    );
    let heard = session.status().position;
    assert_eq!(session.studio.editor().play_start(), heard);
    device.render(2_205);
    session.poll();
    assert!(!session.status().playing);
    assert_eq!(
        session.studio.perform(A::StopOrHome, ctx()),
        Applied::default()
    );
    assert_eq!(session.studio.editor().play_start(), Tick(0));
    session.until_audio("home", |status| status.position == Tick(0));
    assert!(!session.status().playing);
}

fn step_5_device_switches_keep_the_tick_position(session: &mut Session) {
    let device = session.device();
    assert!(!session.studio.perform(A::ToggleLoop, ctx()).changed);
    assert!(!session.studio.editor().loop_enabled());
    session.act(Act::SetPlayStart { tick: 960.0 });
    assert_eq!(
        session.studio.perform(A::PlayStop, ctx()),
        Applied::default()
    );
    assert_eq!(play_for(session, 44_100), Tick(2_880));
    let mut start = stop(session).0;
    assert_eq!(start, 2_880);
    session.events();
    for rate in [48_000_u32, 96_000] {
        let before = session.status().position;
        device.sim.set_rate(rate);
        device.sim.emit(BackendEvent::Rerouted);
        session.until_audio("the new rate runs", |status| {
            status.state == PlaybackState::Running && status.rate == Some(rate) && !status.compiling
        });
        device.render(512);
        session.poll();
        assert!(
            session.status().position.0.abs_diff(before.0) <= 1,
            "{rate} Hz"
        );
        assert_eq!(
            session.studio.perform(A::PlayStop, ctx()),
            Applied::default()
        );
        let reached = play_for(session, rate as usize);
        assert!(
            reached.0.abs_diff(start + 1_920) <= 1,
            "{rate} Hz: {reached:?}"
        );
        start = stop(session).0;
    }
    assert_eq!(device.rebuilds(), 2);
    assert_eq!(device.live.borrow().stats().counters.compile_errors, 0);
    let events = session.events();
    let reopening = "the device sample rate changed; reopening";
    assert_eq!(notices(&events), [reopening; 2]);
    let states: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            StudioEvent::AudioState(state) => Some(*state),
            _ => None,
        })
        .collect();
    let (rebuilding, running) = (PlaybackState::Rebuilding, PlaybackState::Running);
    assert_eq!(states, [rebuilding, running, rebuilding, running]);
}

fn saved_to_disk(session: &Session) -> Project {
    let folder = session.studio.folder().unwrap();
    open_project(&project_file(folder)).unwrap().project
}

fn step_6_save_cleans_the_project_unless_it_changed_meanwhile_and_open_returns_it(
    session: &mut Session,
) -> Project {
    let folder = session.studio.folder().unwrap().to_path_buf();
    assert!(session.studio.is_dirty());
    session.events();
    assert_eq!(session.studio.request(Request::Save), Applied::default());
    assert!(session.studio.jobs().saving);
    let again = session.studio.request(Request::Save);
    assert_eq!(
        again.message.as_deref(),
        Some("the project is already being saved")
    );
    session.until("the save lands", |studio| !studio.jobs().saving);
    assert!(!session.studio.is_dirty() && !session.studio.jobs().saving);
    let events = without_audio(session.events());
    assert_eq!(
        events,
        [
            warning("the project is already being saved"),
            StudioEvent::Saved
        ]
    );
    assert_eq!(&saved_to_disk(session), session.studio.project());
    let spare = Command::AddTrack {
        name: "Spare".to_owned(),
    };
    assert!(session.studio.commit(spare).changed && session.studio.is_dirty());
    let snapshot = session.studio.project().snapshot();
    assert_eq!(session.studio.request(Request::Save), Applied::default());
    let id = session.studio.project().tracks().last().unwrap().id;
    let rename = Command::RenameTrack {
        id,
        name: "Spare 2".to_owned(),
    };
    assert!(session.studio.commit(rename).changed);
    session.until("the save lands", |studio| !studio.jobs().saving);
    assert!(session.studio.is_dirty());
    assert!(without_audio(session.events()).is_empty());
    assert_eq!(saved_to_disk(session), snapshot);
    assert_ne!(&saved_to_disk(session), session.studio.project());
    assert_eq!(session.studio.request(Request::Save), Applied::default());
    session.until("the save lands", |studio| !studio.jobs().saving);
    assert!(!session.studio.is_dirty());
    assert_eq!(without_audio(session.events()), [StudioEvent::Saved]);
    let saved = session.studio.project().snapshot();
    assert_eq!(saved_to_disk(session), saved);
    let generation = session.studio.generation();
    let applied = session.studio.request(Request::Open {
        folder: folder.clone(),
    });
    assert_eq!(applied, Applied::default());
    assert!(session.studio.jobs().opening);
    session.until("the project reopens", |studio| !studio.jobs().opening);
    assert_eq!(
        without_audio(session.events()),
        [StudioEvent::Opened { folder }]
    );
    let studio = &session.studio;
    assert_eq!(studio.project(), &saved);
    assert_eq!(studio.generation(), generation.next());
    assert!(studio
        .statuses()
        .values()
        .all(|status| *status == AssetStatus::Ok));
    assert_eq!(studio.statuses().len(), saved.assets().len());
    assert_eq!(
        (
            studio.history().undo_len(),
            studio.edits(),
            studio.is_dirty()
        ),
        (0, 0, false)
    );
    assert!(!studio.can(A::Undo));
    assert_eq!(session.devices.count(), 2);
    saved
}

fn step_9_a_deleted_media_file_is_reported_on_reopen_and_the_rest_still_plays(
    session: &mut Session,
) {
    let source = session.studio.folder().unwrap().to_path_buf();
    let folder = session.path("media-lost");
    copy_tree(&source, &folder);
    let project = session.studio.project().snapshot();
    let missing = *project.assets().keys().nth(1).unwrap();
    fs::remove_file(folder.join(&project.assets()[&missing].rel_path)).unwrap();
    session.events();
    let applied = session.studio.request(Request::Open {
        folder: folder.clone(),
    });
    assert_eq!(applied, Applied::default());
    session.until("the project reopens", |studio| !studio.jobs().opening);
    let text = "media/b.wav: the audio file is missing";
    let events = without_audio(session.events());
    assert_eq!(events, [StudioEvent::Opened { folder }, warning(text)]);
    let statuses = session.studio.statuses();
    assert_eq!(statuses[&missing], AssetStatus::Missing);
    assert_eq!(
        statuses
            .values()
            .filter(|status| **status == AssetStatus::Ok)
            .count(),
        3
    );
    assert_eq!(session.studio.project(), &project);
    assert!(session.studio.waveform_state(missing).is_none());
    session.settle();
    assert_eq!(session.status().state, PlaybackState::Running);
    session.act(Act::SetPlayStart { tick: 8_000.0 });
    assert_eq!(
        session.studio.perform(A::PlayStop, ctx()),
        Applied::default()
    );
    play_for(session, 44_100);
    assert!(session.status().playing);
    let only_the_missing_clip_plays = session.device().render(4_410);
    assert!(only_the_missing_clip_plays
        .iter()
        .all(|sample| *sample == 0.0));
    stop(session);
    session.act(Act::SetPlayStart { tick: 0.0 });
    assert_eq!(
        session.studio.perform(A::PlayStop, ctx()),
        Applied::default()
    );
    play_for(session, 2_205);
    let heard = session.device().render(22_050);
    assert!(heard.iter().any(|sample| *sample != 0.0));
    assert_eq!(session.status().state, PlaybackState::Running);
    stop(session);
}

fn export_request(output: PathBuf) -> ExportRequest {
    ExportRequest {
        output,
        engine_rate: 44_100,
        rate: ExportRate::Hz(44_100),
        format: OutputFormat::Float32,
        dither: None,
        range: ExportRange::Arrangement,
    }
}

fn direct_export(project: &Project, folder: &Path, request: &ExportRequest) -> Vec<u8> {
    let mut store = AssetStore::new(folder.to_path_buf(), DEFAULT_BUDGET_BYTES);
    let settings = ExportSettings {
        rate: request.rate,
        format: request.format,
        dither: request.dither,
        ..ExportSettings::default()
    };
    let mut bytes = Vec::new();
    let registry = ModuleRegistry::builtin();
    let engine = request.engine_rate;
    export_project(
        project, &mut store, &registry, engine, &settings, &mut bytes,
    )
    .unwrap();
    bytes
}

fn bits_of(wav: Vec<u8>) -> Vec<u32> {
    let mut reader = WavReader::new(Cursor::new(wav)).unwrap();
    let (mut samples, mut chunk) = (Vec::new(), vec![0.0; 8_192]);
    loop {
        match reader.read_frames(&mut chunk).unwrap() {
            0 => return samples,
            frames => samples.extend(chunk[..frames * 2].iter().map(|s| s.to_bits())),
        }
    }
}

fn step_7_an_export_equals_a_direct_run_and_the_playback_of_the_same_project(
    session: &mut Session,
) {
    let folder = session.studio.folder().unwrap().to_path_buf();
    let out = session.path("out");
    fs::create_dir(&out).unwrap();
    let request = export_request(out.join("mix.wav"));
    assert!(session.studio.can(A::ExportAudio));
    session.events();
    assert_eq!(
        session.studio.start_export(request.clone()),
        Applied::default()
    );
    assert!(!session.studio.can(A::ExportAudio) && session.poll().wants_frame);
    let second = session
        .studio
        .start_export(export_request(out.join("second.wav")));
    assert_eq!(
        second.message.as_deref(),
        Some("an export is already running")
    );
    let mut samples = Vec::new();
    let deadline = Instant::now() + WATCHDOG;
    while let Some(progress) = session.studio.export_progress() {
        let later = session
            .studio
            .jobs()
            .export
            .expect("the jobs show the export");
        assert!(later.written >= progress.written);
        assert!(progress.total.is_none() || later.total == progress.total);
        samples.push(progress);
        session.poll();
        if Instant::now() > deadline {
            stalled("the export ends");
        }
        thread::yield_now();
    }
    assert!(!samples.is_empty());
    assert!(samples
        .windows(2)
        .all(|pair| pair[0].written <= pair[1].written));
    let totals: Vec<u64> = samples
        .iter()
        .filter_map(|progress| progress.total)
        .collect();
    assert!(totals.windows(2).all(|pair| pair[0] == pair[1]));
    assert!(samples
        .iter()
        .all(|p| p.total.is_none_or(|total| p.written <= total)));
    let events = without_audio(session.events());
    let [StudioEvent::ExportFinished(summary)] = events.as_slice() else {
        panic!("one end event: {events:?}");
    };
    assert_eq!(
        (summary.path.as_path(), summary.rate),
        (request.output.as_path(), 44_100)
    );
    assert_eq!((summary.audible_errors, summary.frames), (0, 441_000));
    assert!(session.studio.can(A::ExportAudio));
    let bytes = fs::read(&request.output).unwrap();
    let project = session.studio.project().snapshot();
    assert!(
        bytes == direct_export(&project, &folder, &request),
        "bytes of a direct run"
    );
    assert!(partials(&out).is_empty() && !out.join("second.wav").exists());
    assert!(totals.iter().all(|total| *total == bytes.len() as u64));
    let exported = bits_of(bytes);
    assert_eq!(exported.len() as u64, summary.frames * 2);
    session.settle();
    assert!(!session.poll().wants_frame);
    assert_eq!(
        session.studio.perform(A::PlayStop, ctx()),
        Applied::default()
    );
    let (frames, device) = (150_000_usize, session.device());
    let mut heard = Vec::new();
    while heard.len() < frames * 2 {
        heard.extend(device.render(512).iter().map(|sample| sample.to_bits()));
    }
    let (ramp, last) = (882, frames * 2 - 2);
    assert!(
        heard[ramp..last] == exported[ramp..last],
        "playback differs from the export"
    );
    assert!(
        heard[ramp + 2..last + 2] != exported[ramp..last],
        "blind to a shift"
    );
    stop(session);
}

fn step_7_an_output_equal_to_a_media_file_is_refused(session: &mut Session) {
    let folder = session.studio.folder().unwrap().to_path_buf();
    let media = folder.join(MEDIA_DIR).join("a.wav");
    let before = fs::read(&media).unwrap();
    session.events();
    let applied = session.studio.start_export(export_request(media.clone()));
    let message = applied.message.expect("the start is refused");
    assert!(!applied.changed && applied.deferred.is_none());
    let args = [
        project_file(&folder).display().to_string(),
        media.display().to_string(),
    ];
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    assert_eq!(export_command(&args, &mut stdout, &mut stderr), 2);
    assert_eq!(
        String::from_utf8(stderr).unwrap(),
        format!("{message}\n{EXPORT_USAGE}\n")
    );
    assert!(session.studio.export_progress().is_none() && session.studio.can(A::ExportAudio));
    assert!(session.events().is_empty() && fs::read(&media).unwrap() == before);
    assert!(partials(&folder.join(MEDIA_DIR)).is_empty());
}

fn step_7_a_cancelled_export_leaves_neither_output_nor_partial(folder: &Path) {
    let probe = Probe::new(Some(1));
    let mut session = Session::open(folder, "e2e-cancel", 44_100, Some(probe.wake()));
    let out = session.path("out");
    fs::create_dir(&out).unwrap();
    let request = export_request(out.join("mix.wav"));
    assert_eq!(
        session.studio.start_export(request.clone()),
        Applied::default()
    );
    probe.reach(1);
    let running = session.studio.export_progress().expect("the job runs");
    assert!(running.written > 0 && running.total.is_some_and(|total| running.written < total));
    session.studio.cancel_export();
    assert!(session.events().is_empty());
    probe.release();
    session.until("the export ends", |studio| {
        studio.export_progress().is_none()
    });
    assert_eq!(
        without_audio(session.events()),
        [StudioEvent::ExportCancelled]
    );
    assert!(!request.output.exists() && partials(&out).is_empty());
    assert!(session.studio.can(A::ExportAudio));
    session.settle();
    assert!(!session.poll().wants_frame);
}

fn add_track(session: &mut Session, name: &str) {
    let name = name.to_owned();
    assert!(session.studio.commit(Command::AddTrack { name }).changed);
}

fn a_copy_of(folder: &Path, temp: &Temp, name: &str) -> PathBuf {
    let copy = temp.join(name);
    copy_tree(folder, &copy);
    let opened = open_project(&project_file(&copy)).unwrap();
    assert!(
        opened
            .asset_statuses
            .values()
            .all(|status| *status == AssetStatus::Ok),
        "the copy {name} is not whole: {:?}",
        opened.asset_statuses
    );
    copy
}

fn step_8_a_clean_project_closes_at_once(folder: &Path, temp: &Temp) {
    let mut session = Session::open(&a_copy_of(folder, temp, "clean"), "e2e-clean", 44_100, None);
    assert_eq!(session.studio.request(Request::Close), Applied::default());
    assert!(session.studio.question().is_none() && !session.studio.jobs().asking);
    assert!(session.poll().exit && !session.studio.is_open());
    assert_eq!(
        session.studio.commit(Command::AddTrack {
            name: "x".to_owned()
        }),
        refused()
    );
    assert_eq!(session.studio.request(Request::Save), Applied::default());
}

fn step_8_cancel_keeps_the_project_and_discard_exits_without_saving(folder: &Path, temp: &Temp) {
    let copy = a_copy_of(folder, temp, "discard");
    let mut session = Session::open(&copy, "e2e-discard", 44_100, None);
    let original = saved_to_disk(&session);
    add_track(&mut session, "Dirty");
    assert_eq!(session.studio.request(Request::Close), Applied::default());
    let asking = Some(Question::SaveChanges {
        then: Intent::Close,
    });
    assert_eq!(session.studio.question(), asking);
    assert!(session.studio.jobs().asking && !session.poll().exit);
    let busy = session.studio.request(Request::Open {
        folder: copy.clone(),
    });
    assert_eq!(
        busy.message.as_deref(),
        Some("another project operation is in progress")
    );
    assert_eq!(session.studio.answer(Choice::Cancel), Applied::default());
    assert!(session.studio.question().is_none() && !session.studio.jobs().asking);
    assert!(session.studio.is_open() && session.studio.is_dirty() && !session.poll().exit);
    for (request, then) in [
        (
            Request::New {
                folder: temp.join("never"),
            },
            Intent::New,
        ),
        (
            Request::Open {
                folder: copy.clone(),
            },
            Intent::Open,
        ),
    ] {
        assert_eq!(session.studio.request(request), Applied::default());
        assert_eq!(
            session.studio.question(),
            Some(Question::SaveChanges { then })
        );
        assert_eq!(session.studio.answer(Choice::Cancel), Applied::default());
        assert!(session.studio.question().is_none() && session.studio.is_open());
    }
    add_track(&mut session, "Still editable");
    assert!(!temp.join("never").exists());
    assert_eq!(session.studio.request(Request::Close), Applied::default());
    assert_eq!(session.studio.question(), asking);
    assert_eq!(session.studio.answer(Choice::Discard), Applied::default());
    assert!(session.poll().exit && !session.studio.is_open());
    let events = without_audio(session.events());
    assert_eq!(
        events,
        [warning("another project operation is in progress")]
    );
    assert_eq!(
        open_project(&project_file(&copy)).unwrap().project,
        original
    );
}

fn step_8_save_then_exit_after_the_result_and_a_failed_save_keeps_the_project(
    folder: &Path,
    temp: &Temp,
) {
    let copy = a_copy_of(folder, temp, "save");
    let mut session = Session::open(&copy, "e2e-save", 44_100, None);
    add_track(&mut session, "Saved before the exit");
    let edited = session.studio.project().snapshot();
    assert_eq!(session.studio.request(Request::Close), Applied::default());
    assert_eq!(session.studio.answer(Choice::Save), Applied::default());
    assert!(session.studio.jobs().saving && session.studio.question().is_none());
    assert!(session.studio.is_open());
    session.until_exit();
    assert_eq!(without_audio(session.events()), [StudioEvent::Saved]);
    assert!(!session.studio.is_open() && !session.studio.jobs().saving);
    assert_eq!(open_project(&project_file(&copy)).unwrap().project, edited);

    let lost = a_copy_of(folder, temp, "failing");
    let mut session = Session::open(&lost, "e2e-failing", 44_100, None);
    add_track(&mut session, "Never saved");
    fs::remove_file(project_file(&lost)).unwrap();
    fs::create_dir(project_file(&lost)).unwrap();
    assert_eq!(session.studio.request(Request::Close), Applied::default());
    assert_eq!(session.studio.answer(Choice::Save), Applied::default());
    session.until("the failed save lands", |studio| !studio.jobs().saving);
    let events = without_audio(session.events());
    assert!(
        matches!(events.as_slice(), [StudioEvent::Notice { kind: NoticeKind::Warning, text }] if text.contains("project.purloom")),
        "{events:?}"
    );
    assert!(session.studio.is_open() && session.studio.is_dirty());
    assert!(session.studio.question().is_none() && !session.poll().exit);
    add_track(&mut session, "Still editable");
}

fn step_10_the_context_menu_request_is_handed_out_once_and_no_event_was_lost(
    session: &mut Session,
) {
    let (_, clips) = rows(session);
    let (target, at) = (ContextTarget::Clip(clips[0].0), Point { x: 12.0, y: 34.0 });
    let applied = session.act(Act::ContextMenu { target, at });
    assert!(!applied.changed && applied.message.is_none());
    assert_eq!(session.studio.take_context_menu(), Some((target, at)));
    assert_eq!(session.studio.take_context_menu(), None);
    assert_eq!(session.studio.dropped_events(), 0);
    assert!(session.wakes.load(std::sync::atomic::Ordering::SeqCst) > 0);
}

#[test]
fn the_event_queue_keeps_the_newest_256_events_in_order_and_counts_the_rest() {
    let mut session = Session::new("e2e-events", 44_100);
    for _ in 0..1_000 {
        assert_eq!(session.studio.request(Request::Save), refused());
    }
    assert_eq!(session.studio.dropped_events(), 744);
    let events = session.studio.take_events();
    assert_eq!(events.len(), EVENT_LIMIT);
    assert!(events.iter().all(|event| *event == warning(NO_PROJECT)));
    assert_eq!(session.studio.dropped_events(), 744);
    assert!(session.studio.take_events().is_empty());

    let temp = Temp::new("e2e-events-open");
    let folder = temp.join("song");
    create_project(&folder).unwrap();
    let mut studio = Studio::open_folder(&folder, Services::headless()).unwrap();
    assert_eq!(studio.request(Request::Save), Applied::default());
    for _ in 0..299 {
        let applied = studio.request(Request::Save);
        assert_eq!(
            applied.message.as_deref(),
            Some("the project is already being saved")
        );
    }
    assert_eq!(studio.dropped_events(), 43);
    let (mut now, deadline) = (0.0, Instant::now() + WATCHDOG);
    while studio.jobs().saving {
        now += 1.0;
        studio.poll(now);
        if Instant::now() > deadline {
            stalled("the save lands");
        }
        thread::yield_now();
    }
    let events = studio.take_events();
    assert_eq!(events.len(), EVENT_LIMIT);
    let notice = warning("the project is already being saved");
    assert!(events[..EVENT_LIMIT - 1]
        .iter()
        .all(|event| *event == notice));
    assert_eq!(events.last(), Some(&StudioEvent::Saved));
    assert_eq!(studio.dropped_events(), 44);
}

#[test]
fn an_edit_made_while_an_open_is_in_flight_is_accepted_and_the_open_is_dropped_with_a_notice() {
    let mut session = Session::new("edit-in-flight", 44_100);
    let (one, two) = (session.path("one"), session.path("two"));
    create_project(&two).unwrap();
    assert_eq!(
        session.studio.request(Request::New { folder: one }),
        Applied::default()
    );
    session.events();
    let open = Request::Open {
        folder: two.clone(),
    };
    assert_eq!(session.studio.request(open), Applied::default());
    assert!(session.studio.jobs().opening && session.studio.can(A::AddAudioTrack));
    let name = "kept".to_owned();
    assert!(session.studio.commit(Command::AddTrack { name }).changed);
    assert_eq!(session.studio.edits(), 1);
    session.until("the open lands", |studio| !studio.jobs().opening);
    let studio = &session.studio;
    let kept = (studio.project().tracks().len(), studio.edits());
    assert_eq!((kept, studio.is_dirty()), ((1, 1), true));
    let dropped = "cannot open: the project changed while it was being opened";
    assert_eq!(without_audio(session.events()), [warning(dropped)]);
    let again = Request::Open { folder: two };
    assert_eq!(session.studio.request(again), Applied::default());
    assert!(matches!(
        session.studio.question(),
        Some(Question::SaveChanges { .. })
    ));
}

#[test]
fn the_scripted_session_drives_the_whole_backend_through_the_studio_alone() {
    let mut session = Session::new("e2e", 44_100);
    step_1_an_empty_studio_refuses_every_edit(&mut session);
    let folder = step_2_new_writes_an_empty_project_file(&mut session);
    step_3_import_adds_three_assets_tracks_and_clips_in_one_undo_step(&mut session);
    step_3_a_broken_file_in_a_drop_is_reported_and_the_rest_is_imported(&mut session);
    step_4_drag_moves_snap_to_the_grid_and_change_rows(&mut session);
    step_4_trims_cut_the_source_at_the_edges(&mut session);
    step_4_split_duplicate_and_delete(&mut session);
    step_4_tracks_mix_and_loop(&mut session);
    step_4_the_whole_history_undone_and_redone_in_order(&mut session);
    step_5_playback_on_the_simulated_device(&mut session);
    step_5_the_loop_wraps_and_stop_and_home_move_the_play_start(&mut session);
    step_5_device_switches_keep_the_tick_position(&mut session);
    step_6_save_cleans_the_project_unless_it_changed_meanwhile_and_open_returns_it(&mut session);
    step_7_an_export_equals_a_direct_run_and_the_playback_of_the_same_project(&mut session);
    step_7_an_output_equal_to_a_media_file_is_refused(&mut session);
    step_7_a_cancelled_export_leaves_neither_output_nor_partial(&folder);
    step_9_a_deleted_media_file_is_reported_on_reopen_and_the_rest_still_plays(&mut session);
    step_10_the_context_menu_request_is_handed_out_once_and_no_event_was_lost(&mut session);
    let copies = Temp::new("e2e-copies");
    step_8_a_clean_project_closes_at_once(&folder, &copies);
    step_8_cancel_keeps_the_project_and_discard_exits_without_saving(&folder, &copies);
    step_8_save_then_exit_after_the_result_and_a_failed_save_keeps_the_project(&folder, &copies);
    assert!(folder.is_dir());
}
