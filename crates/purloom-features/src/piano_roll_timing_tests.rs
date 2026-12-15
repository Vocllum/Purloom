use super::*;
use crate::snapshot::test_fixture_vm;
use purloom_ui_core::{TextEngine, ThemeCraft, ThemeId};

fn score(beats: f32) -> StudioViewModel {
    let mut vm = test_fixture_vm();
    vm.midi_notes.truncate(2);
    for (i, n) in vm.midi_notes.iter_mut().enumerate() {
        n.start_beat = (i + 1) as f32 * 0.125;
        n.len_beats = 0.125;
        n.pitch = 60;
    }
    let clip = vm
        .clips
        .iter_mut()
        .find(|c| c.id == vm.selected_clip_id)
        .unwrap();
    clip.length_ticks = f64::from(beats) * PPQ;
    clip.start_tick = 0.0;
    vm
}

#[test]
fn velocity_and_automation_share_the_same_time_axis_on_every_screen() {
    let mut vm = score(20.0);
    for (w, h) in [
        (464.0, 508.0),
        (640.0, 620.0),
        (844.0, 808.0),
        (1324.0, 988.0),
    ] {
        let r = Rect::new(238.0, 56.0, w, h);
        for visible in [true, false] {
            vm.pr_expr_visible = visible;
            let l = layout_piano_roll(r, &vm);
            assert!(!l.auto_plot.is_empty());
            for p in [l.auto_plot, l.expr_plot]
                .into_iter()
                .filter(|p| !p.is_empty())
            {
                assert_eq!((p.x, p.width), (l.grid_rect.x, l.grid_rect.width), "{r:?}");
            }
            if visible {
                assert!(!l.expr_plot.is_empty());
                for (id, r) in &l.note_rects {
                    let (_, stem) = l.expr_stems.iter().find(|(i, _)| i == id).unwrap();
                    assert!((stem.center().x - r.x).abs() <= 3.01);
                }
            }
        }
    }
}

#[test]
fn expression_controls_do_not_intrude_into_automation_or_hide_beyond_the_sheet() {
    let vm = score(20.0);
    for h in [260.0, 290.0, 396.0, 508.0, 688.0, 808.0] {
        let l = layout_piano_roll(Rect::new(238.0, 56.0, 464.0, h), &vm);
        let lo = l.lower_sheet;
        assert_eq!(l.expr_list.len(), 7);
        let mut limit = lo.bottom();
        if !l.auto_plot.is_empty() {
            limit = l.auto_plot.y - 20.0;
        }
        for (_, r) in &l.expr_list {
            assert!(
                r.y >= lo.y && r.bottom() <= limit && r.right() <= lo.right(),
                "height {h} tab {r:?} ends after {limit}"
            );
        }
        assert!(l.expr_plot.bottom() <= limit);
    }
}

#[test]
fn edit_a_long_clip_in_the_same_quarter_as_its_rendered_position() {
    let vm = score(1024.0);
    let l = layout_piano_roll(Rect::new(20.0, 10.0, 464.0, 508.0), &vm);
    let half = l.grid_rect.center();
    assert_eq!(grid_pos_to_note(&l, half, 0.0).0, (512.0 * PPQ) as i64);
}

#[test]
fn tiny_adjacent_notes_do_not_cover_each_other() {
    let vm = score(20.0);
    let l = layout_piano_roll(Rect::new(20.0, 10.0, 464.0, 508.0), &vm);
    let a = l.note_rects[0].1;
    let b = l.note_rects[1].1;
    assert!(a.right() <= b.x + 0.01, "{a:?} covers {b:?}");
}

#[test]
fn meter_changes_guide_all_editor_lanes_including_a_partial_opening_measure() {
    use purloom_core::{Command as Edit, History, Meter, MeterMap, Project, Tick};
    let mut vm = score(19.0);
    let meter_map = MeterMap::new(&[
        (Tick::ZERO, Meter::new(4, 4).unwrap()),
        (Tick(7680), Meter::new(3, 4).unwrap()),
        (Tick(13440), Meter::new(6, 8).unwrap()),
    ])
    .unwrap();
    let mut project = Project::new();
    History::new()
        .do_(&mut project, Edit::SetMeterMap { meter_map })
        .unwrap();
    vm.timeline = StudioViewModel::from_project(&project, None).timeline;
    vm.clips
        .iter_mut()
        .find(|c| c.id == vm.selected_clip_id)
        .unwrap()
        .start_tick = PPQ;
    vm.snap_label = "1 小节".to_owned();
    let l = layout_piano_roll(Rect::new(100.0, 54.0, 844.0, 808.0), &vm);
    let mut text = TextEngine::bundled_only();
    let craft = ThemeCraft::for_theme(ThemeId::Meadow);
    let mut cmds = Vec::new();
    let mut ctx = PaintCtx::new(ThemeId::Meadow, &craft, &mut text, &mut cmds);
    paint_piano_roll(
        &mut ctx,
        &l,
        &vm,
        &Workspace::default(),
        &InputState::default(),
    );
    for grid in [l.grid_rect, l.expr_plot, l.auto_plot] {
        let lines = cmds
            .iter()
            .filter_map(|cmd| match cmd {
                Command::Line { from, to, .. }
                    if (from.y - grid.y).abs() < 0.01
                        && (to.y - grid.bottom()).abs() < 0.01
                        && (to.x - from.x).abs() < 0.01
                        && from.x > grid.x + 0.1 =>
                {
                    Some((from.x - grid.x) * 19.0 / grid.width)
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        for beat in [3.0, 7.0, 10.0, 13.0, 16.0] {
            assert!(
                lines.iter().any(|&b| (b - beat).abs() < 0.01),
                "{grid:?} missing {beat}: {lines:?}"
            );
        }
        for stale in [8.0, 12.0] {
            assert!(
                lines.iter().all(|&b| (b - stale).abs() >= 0.01),
                "{grid:?} unexpected {stale}: {lines:?}"
            );
        }
    }
}

#[test]
fn partial_measure_and_variable_meter_use_the_same_draw_and_double_click_boundaries() {
    use crate::shell::V2Workbench;
    use crate::snapshot::{V2Action, ViewMode};
    use purloom_core::{Command as Edit, History, Meter, MeterMap, Project, Tick};
    use purloom_ui_core::{InputEvent, Modifiers, PointerButton};
    let mut vm = score(19.0);
    let meter_map = MeterMap::new(&[
        (Tick::ZERO, Meter::new(4, 4).unwrap()),
        (Tick(7680), Meter::new(3, 4).unwrap()),
        (Tick(13440), Meter::new(6, 8).unwrap()),
    ])
    .unwrap();
    let mut project = Project::new();
    History::new()
        .do_(&mut project, Edit::SetMeterMap { meter_map })
        .unwrap();
    vm.timeline = StudioViewModel::from_project(&project, None).timeline;
    vm.clips
        .iter_mut()
        .find(|c| c.id == vm.selected_clip_id)
        .unwrap()
        .start_tick = PPQ;
    vm.snap_label = "1/1".to_owned();
    vm.midi_notes.clear();
    vm.selected_note_ids.clear();
    for (beat, start, length) in [(1.5, 0, 3), (4.0, 3, 4), (8.0, 7, 3), (14.5, 13, 3)] {
        for draw in [false, true] {
            let mut wb = V2Workbench::bundled_for_tests(vm.clone());
            wb.set_view_mode(ViewMode::Edit);
            wb.vm.edit_tool = if draw {
                EditTool::Draw
            } else {
                EditTool::Pointer
            };
            wb.frame(960, 600, 1.0, 1.0 / 60.0, &[]);
            let rect = crate::shell::compute_shell_regions_for_vm(
                Rect::new(0.0, 0.0, 960.0, 600.0),
                &wb.workspace,
                &wb.vm,
            )
            .center;
            let l = layout_piano_roll(rect, &wb.vm);
            let pos = Point::new(
                l.grid_rect.x + beat / 19.0 * l.grid_rect.width,
                l.grid_rect.center().y,
            );
            let mut events = Vec::new();
            for i in 0..if draw { 1 } else { 2 } {
                let time = 0.1 + i as f64 * 0.08;
                events.push(InputEvent::PointerDown {
                    pos,
                    button: PointerButton::Primary,
                    mods: Modifiers::default(),
                    time,
                });
                events.push(InputEvent::PointerUp {
                    pos,
                    button: PointerButton::Primary,
                    time: time + 0.02,
                });
            }
            let out = wb.frame(960, 600, 1.0, 1.0 / 60.0, &events);
            let added = out
                .actions
                .iter()
                .filter_map(|a| match a {
                    V2Action::AddNote {
                        start_tick,
                        length_ticks,
                        ..
                    } => Some((*start_tick, *length_ticks)),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(
                added,
                vec![(start * 960, length * 960)],
                "beat {beat} draw {draw}"
            );
        }
    }
}

#[test]
fn all_edit_switches_remain_visible_with_a_selection_on_a_compact_screen() {
    let mut vm = score(20.0);
    for width in [464.0, 540.0, 688.0, 844.0, 1324.0] {
        for selected in [true, false] {
            vm.selected_note_ids.clear();
            for note in &mut vm.midi_notes {
                note.selected = selected;
            }
            let l = layout_piano_roll(Rect::new(238.0, 56.0, width, 508.0), &vm);
            for r in l
                .toggle_rects
                .into_iter()
                .chain([l.snap_rect, l.scale_rect])
            {
                assert!(
                    r.width >= 26.0 && r.right() <= l.upper_sheet.right() && r.height >= 18.0,
                    "{width} {r:?}, selected {selected}"
                );
                if selected {
                    assert!(!l.note_selbar_rect.overlaps_or_touches(r));
                }
            }
            if selected {
                assert!(l.note_selbar_rect.bottom() <= l.grid_rect.y);
                assert!(!l.note_selbar_btns.is_empty());
            }
        }
    }
}

fn paint_fixture(vm: &StudioViewModel, l: &PianoRollLayout) -> Vec<Command> {
    let mut text = TextEngine::bundled_only();
    let craft = ThemeCraft::for_theme(ThemeId::Day);
    let mut commands = Vec::new();
    let mut ctx = PaintCtx::new(ThemeId::Day, &craft, &mut text, &mut commands);
    paint_piano_roll(
        &mut ctx,
        l,
        vm,
        &Workspace::default(),
        &InputState::default(),
    );
    commands
}

#[test]
fn full_midi_range_in_dock_keeps_low_notes_visible_and_editable() {
    let mut vm = score(16.);
    vm.pr_fold = false;
    vm.midi_notes[0].pitch = 127;
    vm.midi_notes[1].pitch = 0;
    for h in [165., 260., 404., 710.] {
        let l = layout_piano_roll(Rect::new(20., 10., 464., h), &vm);
        assert_eq!(l.visible_pitches.len(), 128);
        for (i, (_, rect)) in l.note_rects.iter().enumerate() {
            assert!(
                rect.bottom() <= l.grid_rect.bottom() + 0.01,
                "note {rect:?} outside {:?}",
                l.grid_rect
            );
            assert_eq!(
                i32::from(l.y_to_pitch(rect.center().y)),
                vm.midi_notes[i].pitch
            );
        }
    }
}

#[test]
fn mixolydian_has_flat_seven_not_raised_four() {
    let (root, notes) = parse_key_signature("G Mixolydian").unwrap();
    assert!(pitch_in_scale(65, root, notes));
    assert!(pitch_in_scale(60, root, notes));
    assert!(!pitch_in_scale(66, root, notes));
    assert!(!pitch_in_scale(61, root, notes));
    assert!(pitch_in_scale(
        61,
        root,
        parse_key_signature("G Lydian").unwrap().1
    ));
}

#[test]
fn compressed_key_labels_are_not_overpainted_by_adjacent_pitch_rows() {
    let mut vm = score(20.);
    vm.pr_fold = false;
    vm.key_signature = "D♭ major".into();
    vm.midi_notes[1].pitch = 91;
    let l = layout_piano_roll(Rect::new(20., 10., 464., 508.), &vm);
    let g = l.grid_rect;
    let commands = paint_fixture(&vm, &l);
    let mut last_row = 0;
    let mut labels = Vec::new();
    for (idx, c) in commands.iter().enumerate() {
        match c {
            Command::Rect { rect, .. }
                if rect.width == KEY_COL_W
                    && rect.y >= g.y
                    && rect.bottom() <= g.bottom() + 0.1 =>
            {
                last_row = idx
            }
            Command::Mask { x, y, .. }
                if (*x as f32) < g.x && (*y as f32) >= g.y && (*y as f32) < g.bottom() =>
            {
                labels.push(idx)
            }
            _ => (),
        }
    }
    assert!(labels.len() >= 4);
    assert!(
        last_row < labels[0],
        "pitch label at {} under key row at {last_row}",
        labels[0]
    );
}

#[test]
fn narrow_chord_events_are_not_painted_as_ellipsis() {
    let mut vm = score(20.);
    vm.chords = vec![
        crate::snapshot::ChordVm {
            name: "Ebsus2".into(),
            roman: "bIII".into(),
            start_beat: 1.,
            len_beats: 1.,
        },
        crate::snapshot::ChordVm {
            name: "Cm".into(),
            roman: "i".into(),
            start_beat: 3.,
            len_beats: 3.,
        },
    ];
    let l = layout_piano_roll(Rect::new(20., 10., 464., 508.), &vm);
    let commands = paint_fixture(&vm, &l);
    let glyphs_in = |start: f32, end: f32| {
        commands.iter().filter(|cmd| matches!(
        cmd,Command::Mask{x,y,..} if (*x as f32)>=l.grid_rect.x+start*l.beat_width() && (*x as f32)<l.grid_rect.x+end*l.beat_width() && (*y as f32)>=l.grid_rect.y-26. && (*y as f32)<l.grid_rect.y
    )).count()
    };
    assert_eq!(glyphs_in(1., 2.), 0);
    assert!(glyphs_in(3., 6.) >= 2);
}

#[test]
fn note_names_hold_contrast_in_light_and_dark_editors() {
    use purloom_ui_core::{wcag_contrast_ratio, ClipHue};
    let mut vm = score(16.);
    vm.midi_notes.truncate(1);
    vm.midi_notes[0].len_beats = 2.;
    vm.midi_notes[0].mpe_curve.clear();
    let l = layout_piano_roll(Rect::new(20., 10., 1324., 988.), &vm);
    let mut text = TextEngine::bundled_only();
    for theme in ThemeId::ALL {
        let craft = ThemeCraft::for_theme(theme);
        for hue in ClipHue::ALL {
            for v in [1, 65, 127] {
                vm.midi_notes[0].velocity = v;
                let mut commands = Vec::new();
                let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut commands);
                paint_notes(&mut ctx, &l, &vm, &InputState::default(), hue.color(theme));
                let fill = commands
                    .iter()
                    .find_map(|c| match c {
                        Command::RoundedRect { fill, .. } => Some(*fill),
                        _ => None,
                    })
                    .unwrap();
                let ink = commands
                    .iter()
                    .find_map(|c| match c {
                        Command::Mask { color, .. } => Some(*color),
                        _ => None,
                    })
                    .unwrap();
                let bg = theme.palette().canvas.mix(fill, fill.a);
                let ratio = wcag_contrast_ratio(bg, bg.mix(ink, ink.a));
                assert!(ratio >= 4.5, "{theme:?} {hue:?} v{v} ratio {ratio}");
            }
        }
    }
}

fn automation_rings(vm: &StudioViewModel, l: &PianoRollLayout) -> Vec<Point> {
    paint_fixture(vm, l)
        .iter()
        .filter_map(|c| match c {
            Command::Arc { center, .. } if l.auto_plot.contains(*center) => Some(*center),
            _ => None,
        })
        .collect()
}

#[test]
fn automation_uses_absolute_project_ticks_without_fake_points_outside_the_clip() {
    use crate::snapshot::AutoPointVm;
    let mut vm = score(20.);
    vm.clips
        .iter_mut()
        .find(|c| c.id == vm.selected_clip_id)
        .unwrap()
        .start_tick = 12. * PPQ;
    let l = layout_piano_roll(Rect::new(10., 20., 464., 508.), &vm);
    vm.piano_roll_auto = vec![
        AutoPointVm {
            hold: false,
            tick: 1. * PPQ,
            value: 0.5,
        },
        AutoPointVm {
            hold: false,
            tick: 5. * PPQ,
            value: 0.25,
        },
    ];
    assert!(
        automation_rings(&vm, &l).is_empty(),
        "previous bars leaked into this automation lane"
    );
    vm.piano_roll_auto = vec![AutoPointVm {
        hold: false,
        tick: 15. * PPQ,
        value: 0.8,
    }];
    let points = automation_rings(&vm, &l);
    assert_eq!(points.len(), 1);
    assert!(
        (points[0].x - (l.grid_rect.x + 3. * l.beat_width())).abs() < 0.1,
        "{points:?}"
    );
    vm.piano_roll_auto.push(AutoPointVm {
        hold: false,
        tick: 30. * PPQ,
        value: 0.7,
    });
    let points = automation_rings(&vm, &l);
    assert_eq!(points.len(), 2);
    assert!(
        (points[1].x - (l.grid_rect.x + 18. * l.beat_width())).abs() < 0.1,
        "{points:?}"
    );
}

#[test]
fn expression_breakpoint_hits_follow_note_duration_not_a_shortened_bar() {
    let mut vm = score(20.);
    vm.midi_notes.truncate(1);
    vm.midi_notes[0].start_beat = 4.;
    vm.midi_notes[0].len_beats = 3.;
    vm.midi_notes[0].mpe_curve = vec![(0., 0.5), (0.5, 1.), (1., 0.25)];
    vm.expr_lane = ExprLaneKind::Timbre;
    let l = layout_piano_roll(Rect::new(10., 20., 464., 508.), &vm);
    assert_eq!(l.expr_points.len(), 2);
    let n = l.note_rects[0].1;
    for (_, index, r) in &l.expr_points {
        let expected = if *index == 1 { n.center().x } else { n.right() };
        assert!((r.center().x - expected).abs() < 0.02, "{r:?}: {expected}");
    }
}

mod workflow {
    use super::*;
    use crate::shell::V2Workbench;
    use crate::snapshot::{ChordVm, MidiNoteVm, V2Action, ViewMode};
    use purloom_ui_core::{BottomTab, InputEvent, Key, Modifiers, PointerButton};

    fn frame(wb: &mut V2Workbench, events: &[InputEvent]) -> Vec<V2Action> {
        wb.frame(960, 600, 1.0, 1.0 / 60., events).actions
    }

    fn editor(docked: bool) -> V2Workbench {
        let mut vm = score(20.);
        vm.midi_notes = vec![
            MidiNoteVm {
                id: 101,
                pitch: 60,
                len_beats: 2.,
                selected: true,
                ..MidiNoteVm::default()
            },
            MidiNoteVm {
                id: 102,
                pitch: 64,
                start_beat: 3.,
                len_beats: 2.,
                ..MidiNoteVm::default()
            },
        ];
        vm.chords = vec![ChordVm {
            name: "Ebsus2".into(),
            roman: "bIII".into(),
            start_beat: 1.,
            len_beats: 1.,
        }];
        vm.selected_note_ids = vec![101];
        let mut wb = V2Workbench::bundled_for_tests(vm);
        wb.set_view_mode(if docked {
            ViewMode::Arrange
        } else {
            ViewMode::Edit
        });
        if docked {
            wb.workspace.bottom_open = true;
            wb.workspace.bottom_tab = BottomTab::Clip;
            wb.workspace.bottom_height = 308.;
        }
        frame(&mut wb, &[]);
        wb
    }

    fn target(wb: &V2Workbench, id: WidgetId) -> Rect {
        wb.hit_stack()
            .get(id)
            .unwrap_or_else(|| panic!("target {id:?} absent"))
            .rect
    }

    fn button_events(pos: Point, time: f64) -> [InputEvent; 2] {
        let button = PointerButton::Primary;
        [
            InputEvent::PointerDown {
                pos,
                button,
                mods: Modifiers::default(),
                time,
            },
            InputEvent::PointerUp {
                pos,
                button,
                time: time + 0.02,
            },
        ]
    }

    #[test]
    fn clicking_a_new_note_replaces_the_ids_used_by_toolbar_transforms() {
        let mut wb = editor(false);
        let note = target(&wb, ID_PR_NOTE_BASE.child(102));
        frame(&mut wb, &button_events(note.center(), 0.1));
        assert_eq!(wb.vm.effective_selected_note_ids(), vec![102]);
        let grid = target(&wb, ID_PR_GRID);
        frame(&mut wb, &button_events(grid.center(), 0.6));
        assert!(wb.vm.effective_selected_note_ids().is_empty());
    }

    #[test]
    fn delete_targets_visible_notes_over_stale_ids_and_hydrates_id_only_selection() {
        for (selected, expected) in [(true, 101), (false, 102)] {
            let mut wb = editor(false);
            wb.vm.selected_note_ids = vec![102, 102, 999];
            wb.vm.midi_notes[0].selected = selected;
            frame(&mut wb, &[]);
            assert_eq!(wb.vm.effective_selected_note_ids(), vec![expected]);
            assert_eq!(wb.vm.compute_multi_select_summary().notes.count, 1);
            assert!(wb
                .vm
                .midi_notes
                .iter()
                .any(|n| n.selected && n.id == expected));
            let out = frame(
                &mut wb,
                &[InputEvent::Key {
                    key: Key::Delete,
                    mods: Modifiers::default(),
                }],
            );
            assert_eq!(
                out,
                vec![V2Action::RemoveNote {
                    clip_id: wb.vm.selected_clip_id,
                    note_id: expected
                }]
            );
            assert!(wb.vm.midi_notes.iter().all(|n| n.id != expected));
        }
    }

    #[test]
    fn delete_in_the_editor_never_falls_through_to_a_whole_clip() {
        for docked in [false, true] {
            let mut wb = editor(docked);
            let note = target(&wb, ID_PR_NOTE_BASE.child(102));
            frame(&mut wb, &button_events(note.center(), 0.1));
            let delete = [InputEvent::Key {
                key: Key::Delete,
                mods: Modifiers::default(),
            }];
            let first = frame(&mut wb, &delete);
            assert!(
                first
                    .iter()
                    .any(|a| matches!(a, V2Action::RemoveNote { note_id: 102, .. })),
                "{docked} {first:?}"
            );
            let second = frame(&mut wb, &delete);
            assert!(
                second.iter().all(|a| !matches!(
                    a,
                    V2Action::DeleteSelectedClip
                        | V2Action::DeleteSelectedTrack
                        | V2Action::RemoveNote { .. }
                )),
                "{docked} {second:?}"
            );
            assert_eq!(wb.vm.midi_notes.len(), 1);
            assert!(wb.vm.effective_selected_note_ids().is_empty());
        }
    }

    #[test]
    fn erasing_does_not_insert_notes_on_double_click_or_move_them_with_drag() {
        let mut wb = editor(false);
        let eraser = target(&wb, ID_PR_SLICE);
        frame(&mut wb, &button_events(eraser.center(), 0.1));
        assert_eq!(wb.vm.edit_tool, EditTool::Slice);
        let g = target(&wb, ID_PR_GRID);
        let double = [
            button_events(g.center(), 0.6),
            button_events(g.center(), 0.71),
        ]
        .concat();
        let actions = frame(&mut wb, &double);
        assert!(
            actions
                .iter()
                .all(|a| !matches!(a, V2Action::AddNote { .. })),
            "{actions:?}"
        );
        let n = target(&wb, ID_PR_NOTE_BASE.child(101)).center();
        let [down, _] = button_events(n, 1.1);
        let [_, up] = button_events(g.center(), 1.4);
        let dragged = frame(
            &mut wb,
            &[
                down,
                InputEvent::PointerMove {
                    pos: g.center(),
                    time: 1.2,
                },
                up,
            ],
        );
        assert!(
            dragged.iter().all(|a| !matches!(
                a,
                V2Action::EditNote { .. } | V2Action::RemoveNote { .. } | V2Action::AddNote { .. }
            )),
            "{dragged:?}"
        );
        let erased = frame(&mut wb, &button_events(n, 2.1));
        assert!(
            erased
                .iter()
                .any(|a| matches!(a, V2Action::RemoveNote { note_id: 101, .. })),
            "{erased:?}"
        );
        assert!(wb.vm.effective_selected_note_ids().is_empty());
    }

    #[test]
    fn note_audition_without_audio_routing_does_not_mimic_a_working_switch() {
        let mut wb = editor(false);
        let audition = target(&wb, ID_PR_AUDITION);
        let hover = wb.hit_stack().hit(audition.center(), Sense::HOVER).unwrap();
        assert_eq!(hover.cursor, CursorIcon::NotAllowed);
        assert!(!hover.sense.contains(Sense::CLICK));
        frame(
            &mut wb,
            &[InputEvent::PointerMove {
                pos: audition.center(),
                time: 0.1,
            }],
        );
        let hint = wb.workspace.hover_hint.as_deref().unwrap_or_default();
        assert!(hint.contains("不可用"), "{hint}");
        frame(&mut wb, &button_events(audition.center(), 0.2));
        assert!(!wb.vm.pr_audition);
    }

    #[test]
    fn collapsed_chords_keep_their_full_harmony_available_on_hover() {
        let mut wb = editor(false);
        let g = target(&wb, ID_PR_GRID);
        let pos = Point::new(g.x + g.width * 1.5 / 20., g.y - 13.);
        frame(&mut wb, &[InputEvent::PointerMove { pos, time: 0.1 }]);
        let text = wb.workspace.hover_hint.as_deref().unwrap_or_default();
        assert!(text.contains("Ebsus2") && text.contains("bIII"), "{text}");
    }
}

#[test]
fn short_docks_keep_notes_and_the_grid_inside_the_preview() {
    let vm = score(20.);
    for w in [260., 344., 464., 844.] {
        for h in [84., 98., 106., 120., 156., 161., 220., 259.] {
            let l = layout_piano_roll(Rect::new(10., 10., w, h), &vm);
            assert!(
                l.grid_rect.bottom() <= l.upper_sheet.bottom() + 0.01,
                "{:?} {:?}",
                l.upper_sheet,
                l.grid_rect
            );
            assert!(l.grid_rect.height >= 24.);
            assert!(l.grid_rect.y >= l.tool_seg.bottom());
        }
    }
}

#[test]
fn note_preview_and_expression_plot_keep_hold_then_s_curve_shapes() {
    use crate::snapshot::NoteEnvelopesVm;
    use purloom_core::{eval_curve_progress, ExprBreakpoint, SegmentCurve, Tick};
    use purloom_gfx::PathVerb;
    let mut vm = score(8.);
    vm.midi_notes.truncate(1);
    vm.pr_fold = true;
    vm.expr_lane = ExprLaneKind::Timbre;
    let n = &mut vm.midi_notes[0];
    n.start_beat = 1.;
    n.len_beats = 4.;
    n.selected = true;
    let mut pts = vec![
        ExprBreakpoint::new(Tick(0), 0.1),
        ExprBreakpoint::new(Tick(1920), 0.9),
        ExprBreakpoint::new(Tick(3840), 0.2),
    ];
    pts[0].curve = SegmentCurve::Hold;
    let s = SegmentCurve::SCurve { tension: 0.7 };
    pts[1].curve = s;
    n.envelopes = Some(Box::new(NoteEnvelopesVm {
        length_ticks: 3840,
        timbre: pts,
        pressure: vec![],
        pitch: vec![],
    }));
    n.project_curve(vm.expr_lane);
    let layout = layout_piano_roll(Rect::new(0., 0., 844., 808.), &vm);
    let commands = paint_fixture(&vm, &layout);
    for region in [layout.expr_plot, layout.note_rects[0].1] {
        let path = commands
            .iter()
            .filter_map(|cmd| match cmd {
                Command::Path {
                    path,
                    stroke: Some(_),
                    ..
                } if path.bounds().is_some_and(|r| region.contains(r.center())) => Some(path),
                _ => None,
            })
            .max_by_key(|path| path.verbs().len())
            .expect("visible curve");
        let points = path
            .verbs()
            .iter()
            .filter_map(|verb| match verb {
                PathVerb::MoveTo(p) | PathVerb::LineTo(p) => Some(*p),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(points.len() > 5, "{region:?} {points:?}");
        assert!((points[0].y - points[1].y).abs() < 0.01, "{points:?}");
        assert!((points[1].x - points[2].x).abs() < 0.01, "{points:?}");
        let a = points[2];
        let b = *points.last().unwrap();
        for p in &points[3..points.len() - 1] {
            let t = (p.x - a.x) / (b.x - a.x);
            let u = eval_curve_progress(t as f64, s) as f32;
            assert!((p.y - (a.y + (b.y - a.y) * u)).abs() < 0.01, "{p:?} at {t}");
        }
    }
}

#[test]
fn simultaneous_chord_stems_target_their_own_velocity_and_prefer_selected_ties() {
    let mut vm = score(8.);
    vm.selected_note_ids.clear();
    let (low, high) = (vm.midi_notes[0].id, vm.midi_notes[1].id);
    vm.midi_notes[0].velocity = 32;
    vm.midi_notes[1].velocity = 112;
    for n in &mut vm.midi_notes {
        n.start_beat = 2.;
        n.selected = false;
    }
    for size in [(464., 508.), (844., 808.)] {
        let make_hits = |vm: &StudioViewModel| {
            let l = layout_piano_roll(Rect::new(0., 0., size.0, size.1), vm);
            let mut hits = HitStack::default();
            register_piano_roll_hits(&l, &mut hits);
            (l, hits)
        };
        vm.expr_lane = ExprLaneKind::Velocity;
        let (l, hits) = make_hits(&vm);
        for n in &vm.midi_notes {
            let p = Point::new(
                l.expr_plot.x + 2. * l.beat_width(),
                expr_norm_to_y(l.expr_plot, expr_note_norm(n, vm.expr_lane)),
            );
            assert_eq!(
                hits.hit(p, Sense::DRAG).unwrap().id,
                ID_PR_EXPR_STEM_BASE.child(n.id)
            );
        }
        vm.expr_lane = ExprLaneKind::Pressure;
        vm.midi_notes[1].selected = false;
        let (_, hits) = make_hits(&vm);
        let target = hits
            .get(ID_PR_EXPR_STEM_BASE.child(low))
            .unwrap()
            .rect
            .center();
        assert_eq!(
            hits.hit(target, Sense::DRAG).unwrap().id,
            ID_PR_EXPR_STEM_BASE.child(low)
        );
        vm.midi_notes[1].selected = true;
        let (_, hits) = make_hits(&vm);
        assert_eq!(
            hits.hit(target, Sense::DRAG).unwrap().id,
            ID_PR_EXPR_STEM_BASE.child(high)
        );
        vm.midi_notes[1].selected = false;
    }
}

#[test]
fn every_playable_velocity_roundtrips_through_the_visible_stem() {
    let mut vm = score(8.);
    let n = &mut vm.midi_notes[0];
    let plot = Rect::new(245., 420., 320., 58.);
    let lane = ExprLaneKind::Velocity;
    for velocity in 1..=127 {
        n.velocity = velocity;
        let y = expr_norm_to_y(plot, expr_note_norm(n, lane));
        assert_eq!(
            expr_norm_to_value(lane, expr_y_to_norm(plot, y)) as u8,
            velocity
        );
    }
}
