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
            tick: 1. * PPQ,
            value: 0.5,
        },
        AutoPointVm {
            tick: 5. * PPQ,
            value: 0.25,
        },
    ];
    assert!(
        automation_rings(&vm, &l).is_empty(),
        "previous bars leaked into this automation lane"
    );
    vm.piano_roll_auto = vec![AutoPointVm {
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
