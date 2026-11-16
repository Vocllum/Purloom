mod editor_common;
mod studio_stream;
mod workbench_common;

use std::fs;
use std::path::Path;

use editor_common as ec;
use purloom_app::studio::{Services, Studio};
use purloom_app::{content_of, open_workbench, AppAction as A, Applied, ViewContext, Workbench};
use purloom_core::{open_project, ClipId, Command, Project, Tick, MAX_TIME};
use purloom_gfx::{rasterize, Rect};
use purloom_ui::timeline::fit_scale;
use purloom_ui::views::{ArrangementAction as Act, DragPhase};
use purloom_ui::{TextSystem, Ui};
use studio_stream::{arrangement, click, context, drag, first_clip, open, random_project};
use studio_stream::{hostile, real, studio, view_level, Dice, ACTIONS, SEEDS};
use workbench_common::{draw_workbench, Scratch};

const NO_PROJECT: &str = "no project is open";
const FAR: f64 = 9_600_000.0;

fn stepped(studio: &mut Studio, run: impl FnOnce(&mut Studio) -> Applied) -> Applied {
    let history = studio.history();
    let marks = (history.undo_len(), history.redo_len());
    let (before, edits) = (studio.project().snapshot(), studio.edits());
    let applied = run(studio);
    let history = studio.history();
    assert_eq!(studio.edits(), edits + u64::from(applied.changed));
    if !applied.changed {
        assert_eq!(studio.project(), &before, "{applied:?}");
        assert_eq!((history.undo_len(), history.redo_len()), marks);
    }
    let (selection, project) = (studio.editor().selection(), studio.project());
    let clips = &selection.clips;
    assert!(clips.iter().all(|id| project.clips().contains_key(id)));
    let rows = project.tracks();
    let tracks = &selection.tracks;
    assert!(tracks.iter().all(|id| rows.iter().any(|t| t.id == *id)));
    applied
}

fn unattached(applied: Applied) -> Applied {
    match applied.deferred {
        Some(A::PlayStop | A::StopOrHome) => Applied {
            message: Some("audio playback is not attached".to_owned()),
            ..Applied::default()
        },
        _ => applied,
    }
}

fn counted(studio: &mut Studio, changed: bool, run: impl FnOnce(&mut Studio) -> Applied) {
    let before = studio.edits();
    let applied = run(studio);
    assert_eq!(applied.changed, changed, "{applied:?}");
    assert_eq!(studio.edits(), before + u64::from(changed));
}

#[test]
fn an_empty_studio_has_nothing_and_a_given_project_is_kept() {
    let empty = Studio::empty(Services::headless());
    assert!(!empty.is_open() && !empty.is_dirty() && empty.statuses().is_empty());
    assert_eq!(
        (empty.folder(), empty.edits(), empty.question()),
        (None, 0, None)
    );
    assert_eq!(
        (empty.project(), empty.history().undo_len()),
        (&Project::new(), 0)
    );
    let studio = studio(true);
    assert!(studio.is_open() && !studio.is_dirty());
    assert_eq!(studio.folder(), Some(Path::new("folder")));
    assert_eq!((studio.project().clips().len(), studio.edits()), (2, 0));
}

#[test]
fn open_folder_reads_the_project_that_a_direct_open_reads() {
    let scratch = Scratch::sample("studio-open");
    let studio = Studio::open_folder(scratch.path(), Services::headless()).unwrap();
    let direct = open_project(&scratch.path().join("project.purloom")).unwrap();
    assert_eq!(studio.project(), &direct.project);
    assert_eq!(studio.statuses(), &direct.asset_statuses);
    assert_eq!(studio.folder(), Some(scratch.path()));
    assert!(studio.is_open() && !studio.is_dirty() && studio.edits() == 0);
    assert_eq!(
        open_workbench(scratch.path()).unwrap().project(),
        studio.project()
    );
}

#[test]
fn open_folder_names_what_is_wrong_with_the_folder() {
    let scratch = Scratch::new("studio-errors");
    let dir = scratch.path();
    let (file, bare, corrupt) = (dir.join("plain.txt"), dir.join("bare"), dir.join("corrupt"));
    fs::create_dir_all(&bare).unwrap();
    fs::create_dir_all(&corrupt).unwrap();
    fs::write(&file, "x").unwrap();
    fs::write(corrupt.join("project.purloom"), "not a project").unwrap();
    let cause = open_project(&corrupt.join("project.purloom"))
        .err()
        .unwrap();
    let missing = dir.join("absent");
    let cases = [
        (&missing, "no such folder".to_owned()),
        (&file, "not a folder".to_owned()),
        (&bare, "no project.purloom in the folder".to_owned()),
        (&corrupt, cause.to_string()),
    ];
    for (path, reason) in cases {
        let error = Studio::open_folder(path, Services::headless())
            .err()
            .unwrap();
        let text = format!("cannot open {}: {reason}", path.display());
        assert_eq!(error.to_string(), text);
    }
}

#[test]
fn the_counter_counts_exactly_the_changed_outcomes() {
    let (mut studio, ctx) = (studio(true), context());
    let first = first_clip(&studio);
    let scroll = Act::ScrollTimeline { left_ticks: 50.0 };
    counted(&mut studio, false, |s| s.apply(click(first), ctx));
    counted(&mut studio, false, |s| s.apply(scroll, ctx));
    counted(&mut studio, false, |s| {
        s.apply(drag(first, DragPhase::Begin, 0.0), ctx)
    });
    counted(&mut studio, false, |s| {
        s.apply(drag(first, DragPhase::Update, 1_920.0), ctx)
    });
    counted(&mut studio, true, |s| {
        s.apply(drag(first, DragPhase::End, 1_920.0), ctx)
    });
    counted(&mut studio, true, |s| s.perform(A::AddAudioTrack, ctx));
    counted(&mut studio, true, |s| {
        s.commit(Command::AddTrack {
            name: "Extra".into(),
        })
    });
    let missing = Command::RemoveClip { id: ClipId(9_999) };
    counted(&mut studio, false, |s| s.commit(missing));
    assert!(studio.editor().message().is_some());
    counted(&mut studio, false, |s| {
        s.apply(Act::RenameTrack { track: 0 }, ctx)
    });
    counted(&mut studio, false, |s| s.commit_rename(String::new()));
    counted(&mut studio, true, |s| s.commit_rename("Lead".into()));
    assert_eq!((studio.history().undo_len(), studio.is_dirty()), (4, true));
    (0..4).for_each(|_| counted(&mut studio, true, Studio::undo));
    assert!(!studio.is_dirty());
    counted(&mut studio, false, Studio::undo);
    (0..4).for_each(|_| counted(&mut studio, true, Studio::redo));
    counted(&mut studio, false, Studio::redo);
    assert!(studio.is_dirty());
}

#[test]
fn the_counter_the_history_and_the_selection_agree_after_random_streams() {
    let ctx = context();
    for seed in SEEDS {
        let mut dice = Dice(seed);
        let mut studio = open(random_project(&mut dice));
        let mut changed = 0;
        for _ in 0..150 {
            let applied = if dice.chance(60) {
                let act = arrangement(&mut dice, studio.project());
                stepped(&mut studio, |s| s.apply(act, ctx))
            } else {
                let action = dice.pick(&ACTIONS);
                stepped(&mut studio, |s| s.perform(action, ctx))
            };
            changed += u64::from(applied.changed);
            let history = studio.history();
            assert_eq!(studio.edits(), changed);
            assert_eq!(studio.is_dirty(), history.undo_len() > 0);
            assert!((history.undo_len() + history.redo_len()) as u64 <= changed);
        }
    }
}

#[test]
fn hostile_numbers_leave_the_counter_and_the_unchanged_outcomes_exact() {
    let (mut ctx, mut edits) = (context(), 0);
    for seed in SEEDS {
        let mut dice = Dice(seed);
        let mut studio = open(random_project(&mut dice));
        for _ in 0..150 {
            ctx.viewport.scale = real(&mut dice);
            ctx.width_px = real(&mut dice);
            match dice.below(3) {
                0 => {
                    for act in hostile(&mut dice, studio.project()) {
                        stepped(&mut studio, |s| s.apply(act, ctx));
                    }
                }
                1 => {
                    let action = dice.pick(&ACTIONS);
                    stepped(&mut studio, |s| s.perform(action, ctx));
                }
                _ => {
                    studio.set_play_start(real(&mut dice));
                    let start = studio.editor().play_start();
                    assert!((Tick::ZERO..=Tick(MAX_TIME)).contains(&start));
                }
            }
        }
        edits += studio.edits();
    }
    assert!(edits > 100, "{edits}");
}

#[test]
fn the_empty_studio_refuses_every_edit_and_changes_nothing() {
    let (mut studio, ctx) = (Studio::empty(Services::headless()), context());
    let message = Some(NO_PROJECT.to_owned());
    let refused = Applied {
        message,
        ..Applied::default()
    };
    let scroll = Act::ScrollRows { top_px: 3.0 };
    assert_eq!(studio.apply(scroll, ctx), refused);
    assert_eq!(studio.apply(click(1), ctx), refused);
    assert_eq!(
        studio.commit(Command::AddTrack { name: "A".into() }),
        refused
    );
    assert_eq!(studio.commit_rename("x".into()), refused);
    assert_eq!(
        (studio.undo(), studio.redo()),
        (refused.clone(), refused.clone())
    );
    for action in ACTIONS {
        let deferred = view_level(action) || matches!(action, A::NewProject | A::OpenProject);
        let expected = Applied {
            deferred: Some(action),
            ..Applied::default()
        };
        let expected = if deferred { expected } else { refused.clone() };
        assert_eq!(studio.perform(action, ctx), expected, "{action:?}");
    }
    studio.set_play_start(500.0);
    studio.cancel_rename();
    assert_eq!(studio.editor().play_start(), Tick::ZERO);
    assert!(studio.take_context_menu().is_none() && studio.take_reveal().is_none());
    assert_eq!((studio.edits(), studio.is_dirty()), (0, false));
    assert_eq!(studio.project(), &Project::new());
}

#[test]
fn a_studio_and_a_workbench_add_nothing_to_the_editor() {
    let ctx = context();
    let pool: Vec<A> = ACTIONS
        .into_iter()
        .filter(|action| *action != A::SaveProject)
        .collect();
    for seed in SEEDS {
        let mut dice = Dice(seed);
        let project = random_project(&mut dice);
        let mut raw = ec::Rig::new(project.snapshot());
        let mut bench = Workbench::from_studio(open(project.snapshot()));
        let mut bare = open(project);
        for _ in 0..150 {
            let (expected, through, direct);
            if dice.chance(60) {
                let act = arrangement(&mut dice, bare.project());
                expected = raw.act(act);
                (through, direct) = (bench.apply(act, ctx), bare.apply(act, ctx));
                assert_eq!(through, expected);
            } else {
                let action = dice.pick(&pool);
                let (project, history) = (&mut raw.project, &mut raw.history);
                expected = unattached(raw.editor.perform(project, history, action, ctx));
                (through, direct) = (bench.perform(action, ctx), bare.perform(action, ctx));
                let view = Applied::default();
                assert_eq!(
                    through,
                    if view_level(action) {
                        view
                    } else {
                        expected.clone()
                    }
                );
            }
            assert_eq!(direct, expected);
            assert_eq!(
                (bench.project(), bare.project()),
                (&raw.project, &raw.project)
            );
            assert_eq!(bench.studio().edits(), bare.edits());
            assert_eq!(bench.editor().selection(), raw.editor.selection());
            assert_eq!(bare.history().undo_len(), raw.history.undo_len());
        }
    }
}

#[test]
fn view_keys_leave_the_editor_alone_and_any_other_action_ends_a_rename() {
    let (mut studio, ctx) = (studio(true), context());
    studio.apply(Act::RenameTrack { track: 1 }, ctx);
    let track = studio.editor().renaming();
    studio.commit(Command::RemoveClip { id: ClipId(9_999) });
    let message = studio.editor().message().map(str::to_owned);
    assert!(track.is_some() && message.is_some());
    for action in ACTIONS.into_iter().filter(|action| view_level(*action)) {
        let deferred = Applied {
            deferred: Some(action),
            ..Applied::default()
        };
        assert_eq!(studio.perform(action, ctx), deferred);
    }
    assert_eq!(studio.editor().renaming(), track);
    assert_eq!(studio.editor().message().map(str::to_owned), message);
    studio.perform(A::SelectAll, ctx);
    assert_eq!(studio.editor().renaming(), None);
}

#[test]
fn new_and_open_project_reach_the_editor_of_an_open_studio_and_end_a_rename() {
    let (mut studio, ctx) = (studio(true), context());
    for action in [A::NewProject, A::OpenProject] {
        studio.apply(Act::RenameTrack { track: 1 }, ctx);
        assert!(studio.editor().renaming().is_some(), "{action:?}");
        let deferred = Applied {
            deferred: Some(action),
            ..Applied::default()
        };
        assert_eq!(studio.perform(action, ctx), deferred);
        assert_eq!(studio.editor().renaming(), None, "{action:?}");
    }
}

fn zoom_limit(bench: &mut Workbench, ctx: ViewContext) -> f64 {
    for _ in 0..60 {
        bench.perform(A::ZoomOut, ctx);
    }
    let limit = bench.view_state().viewport.scale;
    assert_eq!(limit, fit_scale(content_of(bench.project()), ctx.width_px));
    limit
}

#[test]
fn every_call_that_changes_the_project_refreshes_the_length_that_the_zoom_limit_uses() {
    let (ctx, mut bench) = (context(), Workbench::from_studio(studio(true)));
    let short = zoom_limit(&mut bench, ctx);
    let clip = first_clip(bench.studio());
    bench.apply(drag(clip, DragPhase::Begin, 0.0), ctx);
    bench.apply(drag(clip, DragPhase::Update, FAR), ctx);
    assert!(bench.apply(drag(clip, DragPhase::End, FAR), ctx).changed);
    let long = zoom_limit(&mut bench, ctx);
    assert!(long < short);
    for keys in [false, true] {
        let undone = if keys {
            bench.perform(A::Undo, ctx)
        } else {
            bench.undo()
        };
        assert!(undone.changed);
        assert_eq!(zoom_limit(&mut bench, ctx), short, "undo, keys {keys}");
        let redone = if keys {
            bench.perform(A::Redo, ctx)
        } else {
            bench.redo()
        };
        assert!(redone.changed);
        assert_eq!(zoom_limit(&mut bench, ctx), long, "redo, keys {keys}");
    }
    let track = bench.project().tracks()[0].id;
    let asset = *bench.project().assets().keys().next().unwrap();
    let start = Tick(2 * FAR as i64);
    let farther = Command::AddClip {
        track,
        asset,
        start,
        source_offset: 0,
        source_frames: 24_000,
    };
    assert!(bench.commit(farther).changed);
    assert!(zoom_limit(&mut bench, ctx) < long);
}

#[test]
fn cancelling_a_rename_ends_it_and_a_late_commit_renames_nothing() {
    let (ctx, mut bench) = (context(), Workbench::from_studio(studio(true)));
    bench.apply(Act::RenameTrack { track: 1 }, ctx);
    assert!(bench.editor().renaming().is_some());
    bench.cancel_rename();
    assert_eq!(bench.editor().renaming(), None);
    assert!(!bench.commit_rename("Late".into()).changed);
    assert_eq!(bench.project().tracks()[1].name, "T1");
    assert_eq!(bench.studio().edits(), 0);
}

fn frame_png(bench: &mut Workbench, ui: &mut Ui) -> Vec<u8> {
    ui.begin_frame(1_440, 800, 0.0, &[]);
    bench.draw(ui, Rect::new(0.0, 0.0, 1_440.0, 800.0), &[]);
    rasterize(&ui.end_frame()).unwrap().encode_png().unwrap()
}

#[test]
fn a_drawn_frame_shows_the_selection_and_the_play_start_of_the_editor() {
    let (ctx, mut bench) = (context(), Workbench::from_studio(studio(true)));
    let mut ui = Ui::new(TextSystem::bundled());
    frame_png(&mut bench, &mut ui);
    let blank = frame_png(&mut bench, &mut ui);
    let mut differs = |bench: &mut Workbench| frame_png(bench, &mut ui) != blank;
    assert!(!differs(&mut bench), "a second frame");
    bench.perform(A::SelectAll, ctx);
    assert!(differs(&mut bench), "selected");
    bench.perform(A::Escape, ctx);
    assert!(!differs(&mut bench), "deselected");
    bench.set_play_start(1_440.0);
    assert!(differs(&mut bench), "play start moved");
    bench.set_play_start(0.0);
    assert!(!differs(&mut bench), "play start back");
}

#[test]
fn a_committed_removal_leaves_no_vanished_id_in_the_selection() {
    let (mut studio, ctx) = (studio(true), context());
    let clip = ClipId(first_clip(&studio));
    studio.apply(click(clip.0), ctx);
    assert!(studio.editor().selection().clips.contains(&clip));
    assert!(studio.commit(Command::RemoveClip { id: clip }).changed);
    assert!(studio.editor().selection().clips.is_empty());
    studio.perform(A::AddAudioTrack, ctx);
    let added = studio.project().tracks()[2].id;
    assert!(studio.editor().selection().tracks.contains(&added));
    assert!(studio.commit(Command::RemoveTrack { id: added }).changed);
    assert!(studio.editor().selection().tracks.is_empty());
}

#[test]
fn a_workbench_over_an_empty_studio_has_no_folder_and_still_draws() {
    let mut bench = Workbench::from_studio(Studio::empty(Services::headless()));
    assert_eq!(bench.folder(), Path::new(""));
    assert_eq!(bench.undo().message.as_deref(), Some(NO_PROJECT));
    assert_eq!(
        bench
            .perform(A::AddAudioTrack, context())
            .message
            .as_deref(),
        Some(NO_PROJECT)
    );
    bench.load_waveforms(|| {});
    bench.wait_waveforms();
    assert_eq!(bench.pending_waveforms(), 0);
    draw_workbench(&mut bench);
    assert!(bench.project().tracks().is_empty());
}
