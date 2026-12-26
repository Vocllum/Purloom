//! Unit tests for `V2Workbench`.

use std::collections::BTreeMap;

use purloom_core::{
    ClipId, Command as CoreCommand, Device, DeviceId, Exposed, ModuleKind, NewNote, ParamKey,
    PortDir, PortDomain, Project, Suite, SuiteInit, SuitePort, Tick, SUITE_KIND,
};
use purloom_gfx::{hash_scene, Point, Rect};
use purloom_ui_core::{
    type_scale, AmbientMode, BottomTab, InputEvent, Key, Modifiers, PeekTarget, PointerButton,
    TextEngine, ThemeId, WorkspaceMsg, ZLayer, PPQ,
};
use purloom_widgets::OscWave;

use crate::arranger;
use crate::comping;
use crate::device_dock::{self, parallel_chain_row_rects, parallel_columns};
use crate::footer::{self, FOOTER_H};
use crate::inspector;
use crate::mixer;
use crate::piano_roll;
use crate::shell::{
    ActivePopover, V2Workbench, ADD_DEVICE_MENU_ITEMS, ID_MENU_ITEM_BASE, ID_TOAST_DISMISS,
};
use crate::sidebar::{self, filtered_browser_items};
use crate::snapshot::{
    BrowserCategory, ControlPhase, DeviceKindVm, DeviceParamVm, DeviceVm, EditTool, ExprLaneKind,
    MidiNoteVm, StudioViewModel, TrackKindVm, V2Action, ViewMode,
};
use crate::topbar::{self, TOPBAR_H};

fn assert_every_card_can_be_scrolled_into_view(dock_l: &device_dock::DockLayout, what: &str) {
    for pair in dock_l.cards.windows(2) {
        assert!(
            pair[1].rect.x >= pair[0].rect.right(),
            "cards overlap at {what}"
        );
    }
    for card in &dock_l.cards {
        assert!(
            card.rect.width <= dock_l.body.width + 0.01,
            "card {} is wider than the dock at {what}",
            card.device_id
        );
        let offset =
            device_dock::dock_scroll_to_reveal(dock_l, card.rect).unwrap_or(dock_l.scroll_x);
        let x = card.rect.x + dock_l.scroll_x - offset;
        assert!(
            x >= dock_l.body.x - 0.01 && x + card.rect.width <= dock_l.body.right() + 0.01,
            "card {} cannot be scrolled fully into view at {what}",
            card.device_id
        );
    }
}

fn click_at(pos: Point) -> [InputEvent; 2] {
    [
        InputEvent::PointerDown {
            pos,
            button: PointerButton::Primary,
            mods: Modifiers::default(),
            time: 0.1,
        },
        InputEvent::PointerUp {
            pos,
            button: PointerButton::Primary,
            time: 0.12,
        },
    ]
}

fn dbl_click_at(pos: Point) -> [InputEvent; 4] {
    [
        InputEvent::PointerDown {
            pos,
            button: PointerButton::Primary,
            mods: Modifiers::default(),
            time: 0.1,
        },
        InputEvent::PointerUp {
            pos,
            button: PointerButton::Primary,
            time: 0.12,
        },
        InputEvent::PointerDown {
            pos,
            button: PointerButton::Primary,
            mods: Modifiers::default(),
            time: 0.18,
        },
        InputEvent::PointerUp {
            pos,
            button: PointerButton::Primary,
            time: 0.20,
        },
    ]
}

fn drag_events(from: Point, to: Point) -> [InputEvent; 4] {
    let mid = Point::new((from.x + to.x) * 0.5, (from.y + to.y) * 0.5);
    [
        InputEvent::PointerDown {
            pos: from,
            button: PointerButton::Primary,
            mods: Modifiers::default(),
            time: 0.1,
        },
        InputEvent::PointerMove {
            pos: mid,
            time: 0.12,
        },
        InputEvent::PointerMove {
            pos: to,
            time: 0.14,
        },
        InputEvent::PointerUp {
            pos: to,
            button: PointerButton::Primary,
            time: 0.16,
        },
    ]
}

fn key_ev(key: Key, mods: Modifiers) -> [InputEvent; 1] {
    [InputEvent::Key { key, mods }]
}

#[test]
fn renders_all_four_figma_showcase_modes_without_panic() {
    let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
    for (theme, mode, peek) in [
        (ThemeId::Day, ViewMode::Arrange, true),
        (ThemeId::Night, ViewMode::Mix, true),
        (ThemeId::Meadow, ViewMode::Edit, false),
        (ThemeId::Tide, ViewMode::Comp, true),
    ] {
        wb.set_theme(theme);
        wb.set_view_mode(mode);
        wb.workspace.peeks.clear();
        if peek {
            wb.open_context_peek();
        }
        let out = wb.frame(1920, 1080, 1.0, 1.0 / 60.0, &[]);
        assert!(!out.frame.base.commands().is_empty());
    }
}

#[test]
fn count_in_shift_record_is_explicit_and_gives_way_to_stop() {
    for (bars, shift, recording, action) in [
        (2, true, false, V2Action::TriggerCountInRecord { bars: 2 }),
        (8, true, false, V2Action::TriggerCountInRecord { bars: 8 }),
        (0, true, false, V2Action::ToggleRecord),
        (2, false, false, V2Action::ToggleRecord),
        (2, true, true, V2Action::ToggleRecord),
    ] {
        let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
        wb.vm.settings.count_in_bars = bars;
        wb.vm.recording = recording;
        wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);
        let pos = wb
            .hits
            .get(topbar::ID_RECORD)
            .expect("record hit")
            .rect
            .center();
        let mut events = click_at(pos);
        if let InputEvent::PointerDown { mods, .. } = &mut events[0] {
            mods.shift = shift;
        }
        let out = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &events);
        assert_eq!(
            out.actions,
            [action],
            "bars={bars} shift={shift} active={recording}"
        );
    }
}

#[test]
fn space_toggles_play_and_escape_dismisses_peek() {
    let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
    wb.open_context_peek();
    assert_eq!(wb.workspace.peeks.len(), 1);
    let _ = wb.frame(
        1920,
        1080,
        1.0,
        1.0 / 60.0,
        &[InputEvent::Key {
            key: Key::Escape,
            mods: Modifiers::default(),
        }],
    );
    assert!(wb.workspace.peeks.is_empty());

    let out = wb.frame(
        1920,
        1080,
        1.0,
        1.0 / 60.0,
        &[InputEvent::Key {
            key: Key::Space,
            mods: Modifiers::default(),
        }],
    );
    assert!(wb.vm.playing);
    assert!(out.actions.contains(&V2Action::TogglePlay));
}

#[test]
fn clicking_theme_button_cycles_theme_and_bumps_epoch() {
    let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
    let first = wb.frame(1920, 1080, 1.0, 1.0 / 60.0, &[]);
    let pt = topbar::layout_topbar(Rect::new(0.0, 0.0, 1920.0, TOPBAR_H))
        .preset_btn
        .center();
    let events = [
        InputEvent::PointerDown {
            pos: pt,
            button: PointerButton::Primary,
            mods: Modifiers::default(),
            time: 0.1,
        },
        InputEvent::PointerUp {
            pos: pt,
            button: PointerButton::Primary,
            time: 0.12,
        },
    ];
    let out = wb.frame(1920, 1080, 1.0, 1.0 / 60.0, &events);
    assert_eq!(wb.workspace.theme, ThemeId::Night);
    assert!(out.theme_epoch > first.theme_epoch);
}

#[test]
fn hidpi_scene_matches_exact_physical_surface_pixels() {
    let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
    let scaled = wb.frame(1440, 900, 1.5, 1.0 / 60.0, &[]);
    assert_eq!(scaled.frame.width(), 2160);
    assert_eq!(scaled.frame.height(), 1350);
    assert!((scaled.frame.scale() - 1.5).abs() < 1e-4);

    let odd = wb.frame_physical(2161, 1351, 1.5, 1.0 / 60.0, &[]);
    assert_eq!(odd.frame.width(), 2161);
    assert_eq!(odd.frame.height(), 1351);
    assert!((odd.frame.scale() - 1.5).abs() < 1e-4);
}

#[test]
fn parallel_rack_1440_has_disjoint_labels_and_fits_dock() {
    let mut te = TextEngine::bundled_only();
    let vm = crate::snapshot::test_fixture_vm();
    for (w, h) in [(1440_u32, 900_u32), (1280, 720), (1920, 1080)] {
        for scale in [1.0_f32, 1.25, 1.5, 2.0] {
            let mut wb = V2Workbench::bundled_for_tests(vm.clone());
            let out = wb.frame(w, h, scale, 1.0 / 60.0, &[]);
            assert!(!out.frame.base.commands().is_empty());

            // Mirror ShellRegions bottom rect at logical (w, h)
            let left_w = wb.workspace.left_width.min(w as f32 * 0.28);
            let right_w = wb.workspace.right_width.min(w as f32 * 0.28);
            let mid_w = w as f32 - 16.0 - 16.0 - left_w - right_w;
            let dock_r = Rect::new(8.0 + left_w + 8.0, 0.0, mid_w, wb.workspace.bottom_height);
            let dock_l = device_dock::layout_dock(dock_r, &wb.vm, &wb.workspace);
            assert_eq!(dock_l.cards.len(), 4);
            assert_every_card_can_be_scrolled_into_view(&dock_l, &format!("{w}x{h} scale={scale}"));
            for card in &dock_l.cards {
                for &(_, kr) in &card.knob_rects {
                    assert!(
                        kr.x >= card.rect.x - 0.01 && kr.right() <= card.rect.right() + 0.01,
                        "knob overflows card at {w}x{h} dev={}",
                        card.device_id
                    );
                }
                for &(_, mr) in &card.mode_rects {
                    assert!(
                        mr.x >= card.rect.x - 0.01 && mr.right() <= card.rect.right() + 0.01,
                        "mode pill overflows card at {w}x{h} dev={}",
                        card.device_id
                    );
                }
            }

            let par = dock_l
                .cards
                .iter()
                .find(|c| c.device_id == 3)
                .expect("ParallelRack card");
            let (macro_x, macro_w, chains_x, chains_w) = parallel_columns(par.rect);
            assert!(
                macro_x + macro_w + 4.0 <= chains_x,
                "macro overlaps chains at {w}x{h}: {} + {} vs {}",
                macro_x,
                macro_w,
                chains_x
            );
            for &(_, kr) in &par.knob_rects {
                assert!(kr.right() <= chains_x - 4.0 + 0.01);
            }
            for (cname, cdb) in [("Stereo Echo", "0.0 dB  C"), ("Room Reverb", "-2.0 dB  C")] {
                let cr = Rect::new(chains_x, par.rect.y + 48.0, chains_w, 22.0);
                let db_w = te.measure(cdb, &type_scale::MONO_10_5).0;
                let (left_r, right_r) = parallel_chain_row_rects(cr, db_w);
                assert!(
                    left_r.right() + 4.0 <= right_r.x,
                    "chain row overlap at {w}x{h}: left_right={} right_x={}",
                    left_r.right(),
                    right_r.x
                );
                assert!(right_r.right() <= cr.right() + 0.01);
                if w >= 1440 {
                    let cname_w = te.measure(cname, &type_scale::SMALL_10_5).0;
                    assert!(
                        cname_w <= left_r.width + 0.5,
                        "chain label truncated at {w}x{h}: {cname} {cname_w} > {}",
                        left_r.width
                    );
                    assert!(
                        db_w <= right_r.width + 0.5,
                        "dB readout truncated at {w}x{h}: {cdb} {db_w} > {}",
                        right_r.width
                    );
                }
            }
        }
    }
}

#[test]
fn dynamic_project_renders_tracks_devices_and_7_param_compressor() {
    let mut project = Project::new();
    let t_lead = project.add_track("Lead").unwrap();
    let t_kick = project.add_track("Kick B").unwrap();
    let asset = project
        .add_asset("media/kick.wav", "b".repeat(64), 2, 48_000, 24_000)
        .unwrap();
    let kick_clip = project.add_clip(t_kick, asset, Tick(0), 0, 24_000).unwrap();

    let nc = ClipId(project.next_id());
    project
        .apply(CoreCommand::AddNoteClip {
            track: t_lead,
            start: Tick(0),
            length: Tick(3_840),
        })
        .unwrap();
    project
        .apply(CoreCommand::AddNotes {
            clip: nc,
            notes: vec![
                NewNote {
                    start: Tick(0),
                    length: Tick(480),
                    key: 36,
                    velocity: 110,
                },
                NewNote {
                    start: Tick(960),
                    length: Tick(480),
                    key: 40,
                    velocity: 95,
                },
            ],
        })
        .unwrap();

    let mut comp_params = BTreeMap::new();
    let mut exposed = Vec::new();
    let leaf_id = DeviceId(200);
    for (idx, key_name) in [
        "threshold_db",
        "ratio",
        "knee_db",
        "attack_ms",
        "release_ms",
        "makeup_db",
        "mix",
    ]
    .iter()
    .enumerate()
    {
        let k = ParamKey::new(*key_name).unwrap();
        comp_params.insert(k.clone(), 0.2 + idx as f64 * 0.08);
        exposed.push(Exposed {
            key: k.clone(),
            name: (*key_name).to_owned(),
            node: leaf_id,
            target: k,
        });
    }
    let comp_suite = Suite {
        name: "Compressor".into(),
        nodes: vec![Device {
            id: leaf_id,
            kind: ModuleKind::new("purloom.compressor").unwrap(),
            module_version: 1,
            enabled: true,
            params: comp_params,
            assets: BTreeMap::new(),
            def: 0,
            inner: None,
        }],
        ports: vec![SuitePort {
            key: ParamKey::new("in").unwrap(),
            dir: PortDir::In,
            domain: PortDomain::Audio,
            channels: 2,
        }],
        exposed,
        ..Suite::default()
    };
    project
        .apply(CoreCommand::AddSuiteDevice {
            track: t_lead,
            position: 0,
            kind: ModuleKind::new(SUITE_KIND).unwrap(),
            module_version: 1,
            params: BTreeMap::new(),
            inner: SuiteInit(comp_suite),
        })
        .unwrap();

    let vm = StudioViewModel::from_project(&project, Some("Starter Beat"));
    assert_eq!(vm.project_title, "Starter Beat");
    assert_eq!(vm.selected_track_id, t_lead.0);
    assert_eq!(vm.devices.len(), 1);
    assert_eq!(vm.devices[0].params.len(), 7);

    // Arranger must start at tick 0 when starter clips start at Tick(0)
    let arr_l = arranger::layout_arranger(Rect::new(0.0, 0.0, 844.0, 500.0), &vm);
    assert_eq!(arr_l.viewport.origin_tick, 0.0);
    assert_eq!(arr_l.clip_rects.len(), 2);

    // Device dock renders all 7 Compressor knobs within card & dock bounds
    let mut wb = V2Workbench::bundled_for_tests(vm);
    let dock_r = Rect::new(280.0, 550.0, 844.0, 300.0);
    let dock_l = device_dock::layout_dock(dock_r, &wb.vm, &wb.workspace);
    assert_eq!(dock_l.cards.len(), 1);
    assert_eq!(dock_l.cards[0].knob_rects.len(), 7);
    for &(_, kr) in &dock_l.cards[0].knob_rects {
        assert!(kr.right() <= dock_l.cards[0].rect.right() + 0.01);
        assert!(kr.bottom() <= dock_l.cards[0].rect.bottom() + 0.01);
    }

    // Switching ViewMode never overwrites selected_track_id to hardcoded track IDs
    for mode in [
        ViewMode::Mix,
        ViewMode::Edit,
        ViewMode::Comp,
        ViewMode::Arrange,
    ] {
        wb.set_view_mode(mode);
        assert_eq!(wb.vm.selected_track_id, t_lead.0);
        let out = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);
        assert!(!out.frame.base.commands().is_empty());
    }

    // Piano roll dynamic pitch bounds cover Drum/Bass MIDI notes (36, 40)
    let pr_l = piano_roll::layout_piano_roll(Rect::new(0.0, 0.0, 844.0, 600.0), &wb.vm);
    assert!(pr_l.pitch_min <= 36 && pr_l.pitch_max >= 40);
    assert_eq!(pr_l.note_rects.len(), 2);

    // Switching selected track to Kick B reprojects cleanly with zero Lead devices/notes
    wb.vm.selected_track_id = t_kick.0;
    wb.vm.selected_clip_id = kick_clip.0;
    wb.vm.reproject_selection(&project);
    assert!(wb.vm.devices.is_empty());
    assert!(wb.vm.midi_notes.is_empty());
    for mode in [
        ViewMode::Arrange,
        ViewMode::Mix,
        ViewMode::Edit,
        ViewMode::Comp,
    ] {
        wb.set_view_mode(mode);
        let out = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);
        assert!(!out.frame.base.commands().is_empty());
    }
}

#[test]
fn menus_and_shortcuts_emit_project_and_export_actions() {
    let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
    let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);
    let top_l = topbar::layout_topbar(Rect::new(0.0, 0.0, 1440.0, TOPBAR_H));

    // Open File Menu -> Escape closes
    let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &click_at(top_l.menu.center()));
    let _ = wb.frame(
        1440,
        900,
        1.0,
        1.0 / 60.0,
        &key_ev(Key::Escape, Modifiers::default()),
    );
    // Open File Menu -> click outside closes
    let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &click_at(top_l.menu.center()));
    let _ = wb.frame(
        1440,
        900,
        1.0,
        1.0 / 60.0,
        &click_at(Point::new(720.0, 500.0)),
    );

    // Open File Menu and click every item
    let expected_file = [
        V2Action::NewProject { folder: None },
        V2Action::OpenProject { folder: None },
        V2Action::Save,
        V2Action::SaveAs { folder: None },
        V2Action::ImportAudio { files: Vec::new() },
        V2Action::ImportMidi { path: None },
        V2Action::ImportDawproject { path: None },
        V2Action::Undo,
        V2Action::Redo,
    ];
    for (idx, exp) in expected_file.into_iter().enumerate() {
        let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &click_at(top_l.menu.center()));
        let item_pt = wb
            .hit_stack()
            .get(ID_MENU_ITEM_BASE.child(idx as u64))
            .expect("visible menu item")
            .rect
            .center();
        let out = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &click_at(item_pt));
        assert!(
            out.actions.contains(&exp),
            "missing file menu item {idx}: {:?}",
            out.actions
        );
    }

    // Export Menu items
    let expected_export = [
        V2Action::ExportWav { path: None },
        V2Action::ExportMidi { path: None },
        V2Action::ExportDawproject { path: None },
    ];
    for (idx, exp) in expected_export.into_iter().enumerate() {
        wb.frame(1440, 900, 1., 0.016, &click_at(top_l.menu.center()));
        let export = wb.hit_stack().get(topbar::ID_EXPORT).unwrap().rect;
        wb.frame(1440, 900, 1., 0.016, &click_at(export.center()));
        assert_eq!(wb.popover, ActivePopover::ExportMenu);
        let item_pt = wb
            .hit_stack()
            .get(ID_MENU_ITEM_BASE.child(idx as u64))
            .expect("visible menu item")
            .rect
            .center();
        let out = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &click_at(item_pt));
        assert!(out.actions.contains(&exp), "missing export item {idx}");
    }

    // Global Ctrl shortcuts
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    let ctrl_shift = Modifiers {
        ctrl: true,
        shift: true,
        ..Modifiers::default()
    };
    for (k, m, exp) in [
        (Key::Char('n'), ctrl, V2Action::NewProject { folder: None }),
        (Key::Char('o'), ctrl, V2Action::OpenProject { folder: None }),
        (Key::Char('s'), ctrl, V2Action::Save),
        (
            Key::Char('s'),
            ctrl_shift,
            V2Action::SaveAs { folder: None },
        ),
        (Key::Char('z'), ctrl, V2Action::Undo),
        (Key::Char('z'), ctrl_shift, V2Action::Redo),
        (Key::Char('y'), ctrl, V2Action::Redo),
    ] {
        let out = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &key_ev(k, m));
        assert!(out.actions.contains(&exp), "shortcut failed for {k:?}");
    }
}

#[test]
fn n3y_export_menu_exposes_a_separate_one_shot_rate_submenu() {
    use crate::shell::{ID_WAV_RATE_ITEM_BASE, WAV_MENU_RATES};
    let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
    let _ = wb.frame(960, 600, 1.5, 0.016, &[]);
    let menu = wb.hit_stack().get(topbar::ID_MENU).unwrap().rect;
    wb.frame(960, 600, 1.5, 0.016, &click_at(menu.center()));
    let export = wb
        .hit_stack()
        .get(crate::topbar::ID_EXPORT)
        .unwrap()
        .rect
        .center();
    assert!(wb
        .frame(960, 600, 1.5, 0.016, &click_at(export))
        .actions
        .is_empty());
    let rate_menu = wb
        .hit_stack()
        .get(ID_MENU_ITEM_BASE.child(3))
        .expect("explicit WAV rate menu")
        .rect
        .center();
    let out = wb.frame(960, 600, 1.5, 0.016, &click_at(rate_menu));
    assert!(
        out.actions.is_empty(),
        "entering the submenu must not export"
    );
    assert_eq!(wb.popover, ActivePopover::WavRateMenu);
    assert_eq!(WAV_MENU_RATES.len(), 6);
    let rate = wb
        .hit_stack()
        .get(ID_WAV_RATE_ITEM_BASE.child(3))
        .unwrap()
        .rect
        .center();
    let back = wb
        .hit_stack()
        .get(ID_WAV_RATE_ITEM_BASE.child(WAV_MENU_RATES.len() as u64))
        .unwrap()
        .rect
        .center();
    let secondary = [
        InputEvent::PointerDown {
            pos: rate,
            button: PointerButton::Secondary,
            mods: Modifiers::default(),
            time: 0.1,
        },
        InputEvent::PointerUp {
            pos: rate,
            button: PointerButton::Secondary,
            time: 0.11,
        },
    ];
    assert!(wb
        .frame(960, 600, 1.5, 0.016, &secondary)
        .actions
        .is_empty());
    assert_eq!(
        wb.popover,
        ActivePopover::WavRateMenu,
        "secondary click must not dismiss menu"
    );
    let out = wb.frame(960, 600, 1.5, 0.016, &click_at(back));
    assert!(
        out.actions.is_empty(),
        "return must not leak: {:?}",
        out.actions
    );
    assert_eq!(wb.popover, ActivePopover::ExportMenu);
    let double = [click_at(rate_menu), click_at(rate_menu)].concat();
    assert!(wb.frame(960, 600, 1.5, 0.016, &double).actions.is_empty());
    assert_eq!(wb.popover, ActivePopover::WavRateMenu);
    let out = wb.frame(960, 600, 1.5, 0.016, &click_at(rate));
    assert_eq!(
        out.actions,
        [V2Action::ExportWavAtRate {
            path: None,
            sample_rate: 96_000
        }]
    );
    assert_eq!(wb.popover, ActivePopover::None);
}

#[test]
fn track_clip_mixer_and_window_controls_emit_all_actions() {
    let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
    let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);

    let regions = crate::shell::compute_shell_regions_for_vm(
        Rect::new(0.0, 0.0, 1440.0, 900.0),
        &wb.workspace,
        &wb.vm,
    );
    let center_r = regions.center;
    let arr_l = arranger::layout_arranger(center_r, &wb.vm);

    // AddTrack popover -> MIDI track
    let _ = wb.frame(
        1440,
        900,
        1.0,
        1.0 / 60.0,
        &click_at(arr_l.add_track.center()),
    );
    let midi_pt = Point::new(arr_l.add_track.x + 40.0, arr_l.add_track.bottom() + 18.0);
    let out = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &click_at(midi_pt));
    assert!(out.actions.contains(&V2Action::AddTrack {
        kind: TrackKindVm::Midi,
        name: None,
    }));

    let out_dt = wb.frame(
        1440,
        900,
        1.0,
        1.0 / 60.0,
        &click_at(arr_l.del_track.center()),
    );
    assert!(out_dt.actions.contains(&V2Action::DeleteSelectedTrack));
    let del_clip_rect = wb
        .hits
        .get(arranger::ID_DEL_CLIP)
        .expect("selection bar del clip hit")
        .rect;
    let out_dc = wb.frame(
        1440,
        900,
        1.0,
        1.0 / 60.0,
        &click_at(del_clip_rect.center()),
    );
    assert!(out_dc.actions.contains(&V2Action::DeleteSelectedClip));

    // Drag Clip -> MoveClip Begin, Update, End
    let &(cid, cr) = arr_l.clip_rects.first().expect("visible clip");
    let out_mc = wb.frame(
        1440,
        900,
        1.0,
        1.0 / 60.0,
        &drag_events(cr.center(), Point::new(cr.center().x + 40.0, cr.center().y)),
    );
    assert!(out_mc.actions.iter().any(|a| matches!(a, V2Action::MoveClip { clip_id, phase: ControlPhase::Begin, .. } if *clip_id == cid)));
    assert!(out_mc.actions.iter().any(|a| matches!(a, V2Action::MoveClip { clip_id, phase: ControlPhase::Update, .. } if *clip_id == cid)));
    assert!(out_mc.actions.iter().any(|a| matches!(a, V2Action::MoveClip { clip_id, phase: ControlPhase::End, .. } if *clip_id == cid)));

    // Topbar Metro, Automation Arm, Window Controls, BPM drag, Position scrub
    let top_l = topbar::layout_topbar(Rect::new(0.0, 0.0, 1440.0, TOPBAR_H));
    for (pt, exp) in [
        (top_l.metronome.center(), V2Action::ToggleMetronome),
        (top_l.automation.center(), V2Action::ToggleAutomationArm),
        (top_l.win_min.center(), V2Action::MinimizeWindow),
        (top_l.win_max.center(), V2Action::MaximizeWindow),
        (top_l.win_close.center(), V2Action::CloseWindow),
    ] {
        let o = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &click_at(pt));
        assert!(o.actions.contains(&exp), "expected {exp:?}");
    }
    let out_bpm = wb.frame(
        1440,
        900,
        1.0,
        1.0 / 60.0,
        &drag_events(
            top_l.bpm_field.center(),
            Point::new(
                top_l.bpm_field.center().x,
                top_l.bpm_field.center().y - 24.0,
            ),
        ),
    );
    assert!(out_bpm.actions.iter().any(|a| matches!(
        a,
        V2Action::SetBpm {
            phase: ControlPhase::Begin,
            ..
        }
    )));
    assert!(out_bpm.actions.iter().any(|a| matches!(
        a,
        V2Action::SetBpm {
            phase: ControlPhase::End,
            ..
        }
    )));

    let out_pos = wb.frame(
        1440,
        900,
        1.0,
        1.0 / 60.0,
        &drag_events(
            top_l.pos_field.center(),
            Point::new(
                top_l.pos_field.center().x,
                top_l.pos_field.center().y - 18.0,
            ),
        ),
    );
    assert!(out_pos
        .actions
        .iter()
        .any(|a| matches!(a, V2Action::SetPlayheadTick(_))));

    // Mixer Pan, FX Send, Fader drags + Pan dbl-click reset
    wb.workspace.bottom_tab = BottomTab::Mixer;
    let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);
    let dock_r = crate::shell::compute_shell_regions_for_vm(
        Rect::new(0.0, 0.0, 1440.0, 900.0),
        &wb.workspace,
        &wb.vm,
    )
    .bottom
    .expect("bottom dock");
    let dock_l = device_dock::layout_dock(dock_r, &wb.vm, &wb.workspace);
    let mx = dock_l.mixer.expect("mixer layout");
    let st = mx
        .strips
        .iter()
        .find(|s| s.fx_rect.is_some())
        .expect("strip with sends");
    let out_pan = wb.frame(
        1440,
        900,
        1.0,
        1.0 / 60.0,
        &drag_events(
            st.pan_rect.center(),
            Point::new(st.pan_rect.center().x, st.pan_rect.center().y - 24.0),
        ),
    );
    assert!(out_pan.actions.iter().any(|a| matches!(
        a,
        V2Action::SetTrackPan {
            phase: ControlPhase::Begin,
            ..
        }
    )));
    assert!(out_pan.actions.iter().any(|a| matches!(
        a,
        V2Action::SetTrackPan {
            phase: ControlPhase::End,
            ..
        }
    )));

    let out_pan_rst = wb.frame(
        1440,
        900,
        1.0,
        1.0 / 60.0,
        &dbl_click_at(st.pan_rect.center()),
    );
    assert!(out_pan_rst.actions.contains(&V2Action::SetTrackPan {
        track_id: st.track_id,
        pan: 0.0,
        phase: ControlPhase::End,
    }));

    let fx_r = st.fx_rect.unwrap();
    let out_fx = wb.frame(
        1440,
        900,
        1.0,
        1.0 / 60.0,
        &drag_events(
            fx_r.center(),
            Point::new(fx_r.center().x, fx_r.center().y - 24.0),
        ),
    );
    assert!(out_fx.actions.iter().any(|a| matches!(
        a,
        V2Action::SetSendGainDb {
            send_idx: 0,
            phase: ControlPhase::Begin,
            ..
        }
    )));
    assert!(out_fx.actions.iter().any(|a| matches!(
        a,
        V2Action::SetSendGainDb {
            send_idx: 0,
            phase: ControlPhase::End,
            ..
        }
    )));
}

#[test]
fn piano_roll_notes_and_velocity_emit_actions() {
    let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
    wb.set_view_mode(ViewMode::Edit);
    let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);

    let center_r = crate::shell::compute_shell_regions_for_vm(
        Rect::new(0.0, 0.0, 1440.0, 900.0),
        &wb.workspace,
        &wb.vm,
    )
    .center;
    let pr_l = piano_roll::layout_piano_roll(center_r, &wb.vm);

    // Select Draw tool and click grid -> AddNote
    let _ = wb.frame(
        1440,
        900,
        1.0,
        1.0 / 60.0,
        &click_at(pr_l.tool_rects[0].center()),
    );
    let add_pt = Point::new(pr_l.grid_rect.x + 20.0, pr_l.grid_rect.center().y);
    let out_add = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &click_at(add_pt));
    assert!(out_add
        .actions
        .iter()
        .any(|a| matches!(a, V2Action::AddNote { .. })));

    // Switch to Pointer and drag a note -> EditNote Begin/Update/End
    let _ = wb.frame(
        1440,
        900,
        1.0,
        1.0 / 60.0,
        &click_at(pr_l.tool_rects[1].center()),
    );
    let &(nid, nr) = pr_l.note_rects.first().expect("note rect");
    let out_edit = wb.frame(
        1440,
        900,
        1.0,
        1.0 / 60.0,
        &drag_events(
            nr.center(),
            Point::new(nr.center().x + 30.0, nr.center().y - 12.0),
        ),
    );
    assert!(out_edit.actions.iter().any(|a| matches!(a, V2Action::EditNote { note_id, phase: ControlPhase::Begin, .. } if *note_id == nid)));
    assert!(out_edit.actions.iter().any(|a| matches!(a, V2Action::EditNote { note_id, phase: ControlPhase::End, .. } if *note_id == nid)));

    // Drag velocity stem -> SetNoteVelocity Begin/Update/End
    let &(snid, sr) = pr_l.expr_stems.last().expect("expr stem");
    let out_vel = wb.frame(
        1440,
        900,
        1.0,
        1.0 / 60.0,
        &drag_events(sr.center(), Point::new(sr.center().x, sr.y + 8.0)),
    );
    assert!(out_vel.actions.iter().any(|a| matches!(a, V2Action::SetNoteVelocity { note_id, phase: ControlPhase::Begin, .. } if *note_id == snid)));
    assert!(out_vel.actions.iter().any(|a| matches!(a, V2Action::SetNoteVelocity { note_id, phase: ControlPhase::End, .. } if *note_id == snid)));

    // Key::Delete on selected note -> RemoveNote
    let sel_id = wb.vm.midi_notes.iter().find(|n| n.selected).unwrap().id;
    let out_del = wb.frame(
        1440,
        900,
        1.0,
        1.0 / 60.0,
        &key_ev(Key::Delete, Modifiers::default()),
    );
    assert!(out_del.actions.contains(&V2Action::RemoveNote {
        clip_id: wb.vm.selected_clip_id,
        note_id: sel_id,
    }));
}

#[test]
fn device_rack_and_browser_search_emit_actions() {
    let mut vm = crate::snapshot::test_fixture_vm();
    // Test PolySynth with non-1 device ID (e.g. 42)
    vm.devices.push(DeviceVm {
        id: 42,
        name: "Custom Poly".into(),
        preset: "Init".into(),
        subtitle: "Synth".into(),
        kind: DeviceKindVm::PolySynth,
        enabled: true,
        osc_wave: OscWave::Saw,
        filter_mode: purloom_widgets::FilterMode::LowPass24,
        tilt_linear: true,
        params: vec![DeviceParamVm {
            id: 42_000,
            key: "detune".into(),
            label: "Detune".into(),
            unit: "%".into(),
            min: 0.0,
            max: 1.0,
            default: 0.5,
            value: 0.5,
            bipolar: false,
            mod_range: None,
            readout: "50%".into(),
        }],
        presets: Vec::new(),
        active_param_page: 0,
        surface: None,
        show_all_params: false,
        container: None,
    });

    let mut wb = V2Workbench::bundled_for_tests(vm);
    let _ = wb.frame(2600, 900, 1.0, 1.0 / 60.0, &[]);

    // AddDevice popover -> pick purloom.reverb
    let insp_r = Rect::new(
        8.0,
        TOPBAR_H + 8.0,
        wb.workspace.left_width,
        900.0 - TOPBAR_H - FOOTER_H - 16.0,
    );
    let insp_l = inspector::layout_inspector(insp_r, &wb.vm);
    let _ = wb.frame(
        2600,
        900,
        1.0,
        1.0 / 60.0,
        &click_at(insp_l.add_device.center()),
    );
    let rev_idx = ADD_DEVICE_MENU_ITEMS
        .iter()
        .position(|&(_, k)| k == "purloom.reverb")
        .unwrap();
    let rev_pt = Point::new(
        insp_l.add_device.right() + 40.0,
        insp_l.add_device.y + 6.0 + rev_idx as f32 * 26.0 + 13.0,
    );
    let out_add_dev = wb.frame(2600, 900, 1.0, 1.0 / 60.0, &click_at(rev_pt));
    assert!(out_add_dev.actions.contains(&V2Action::InsertDeviceAt {
        target: crate::snapshot::DeviceGap::capture(&wb.vm, wb.vm.devices.len()).unwrap(),
        kind: "purloom.reverb".into(),
    }));

    // Double-click device card -> OpenDevicePeek + PeekTarget::Device
    let left_w = wb.workspace.left_width;
    let right_w = wb.workspace.right_width;
    let dock_r = Rect::new(
        8.0 + left_w + 8.0,
        900.0 - FOOTER_H - 8.0 - wb.workspace.bottom_height,
        2600.0 - 16.0 - 16.0 - left_w - right_w,
        wb.workspace.bottom_height,
    );
    let dock_l = device_dock::layout_dock(dock_r, &wb.vm, &wb.workspace);
    let card2 = dock_l.cards.iter().find(|c| c.device_id == 2).unwrap();
    let out_peek = wb.frame(
        2600,
        900,
        1.0,
        1.0 / 60.0,
        &dbl_click_at(Point::new(card2.rect.center().x, card2.rect.y + 12.0)),
    );
    assert!(out_peek.actions.contains(&V2Action::OpenDevicePeek(2)));
    assert!(wb
        .workspace
        .peeks
        .iter()
        .any(|p| p.target == PeekTarget::Device(2)));
    let _ = wb.frame(
        2600,
        900,
        1.0,
        1.0 / 60.0,
        &key_ev(Key::Escape, Modifiers::default()),
    );

    // Non-1 PolySynth wave button & TiltEq mode button
    let poly42 = dock_l.cards.iter().find(|c| c.device_id == 42).unwrap();
    let out_wave = wb.frame(
        2600,
        900,
        1.0,
        1.0 / 60.0,
        &click_at(poly42.mode_rects[1].1.center()),
    );
    assert!(out_wave.actions.iter().any(|a| matches!(a, V2Action::SetDeviceParam { device_id: 42, param_key, .. } if param_key == "waveform")));

    let tilt = dock_l.cards.iter().find(|c| c.device_id == 4).unwrap();
    let out_tilt = wb.frame(
        2600,
        900,
        1.0,
        1.0 / 60.0,
        &click_at(tilt.mode_rects[1].1.center()),
    );
    assert!(out_tilt.actions.iter().any(|a| matches!(a, V2Action::SetDeviceParam { device_id: 4, param_key, .. } if param_key == "tilt_mode")));

    // Wheel scroll on knob
    let &(pid, kr) = &card2.knob_rects[0];
    let out_wheel = wb.frame(
        2600,
        900,
        1.0,
        1.0 / 60.0,
        &[InputEvent::Wheel {
            pos: kr.center(),
            delta: Point::new(0.0, 1.0),
            mods: Modifiers::default(),
        }],
    );
    assert!(out_wheel.actions.iter().any(|a| matches!(a, V2Action::SetDeviceParam { param_id, phase: ControlPhase::End, .. } if *param_id == pid)));

    // Browser search focus, typing Space/1/Backspace, live filtering, clear, category, trigger item
    let side_r = crate::shell::compute_shell_regions_for_vm(
        Rect::new(0.0, 0.0, 2600.0, 900.0),
        &wb.workspace,
        &wb.vm,
    )
    .right
    .expect("right sidebar");
    let side_l = sidebar::layout_sidebar(side_r, &wb.vm);
    let _ = wb.frame(
        2600,
        900,
        1.0,
        1.0 / 60.0,
        &click_at(side_l.search_rect.center()),
    );
    for k in [
        Key::Char('r'),
        Key::Char('e'),
        Key::Char('v'),
        Key::Space,
        Key::Char('1'),
    ] {
        let o = wb.frame(2600, 900, 1.0, 1.0 / 60.0, &key_ev(k, Modifiers::default()));
        assert!(!o.actions.contains(&V2Action::TogglePlay));
        assert!(!o
            .actions
            .contains(&V2Action::SetViewMode(ViewMode::Arrange)));
    }
    assert_eq!(wb.vm.browser_query, "rev 1");
    let o_bs = wb.frame(
        2600,
        900,
        1.0,
        1.0 / 60.0,
        &key_ev(Key::Delete, Modifiers::default()),
    );
    assert_eq!(wb.vm.browser_query, "rev ");
    assert!(o_bs
        .actions
        .contains(&V2Action::SetBrowserQuery("rev ".into())));
    // Filter for "Reverb"
    let _ = wb.frame(
        2600,
        900,
        1.0,
        1.0 / 60.0,
        &key_ev(Key::Delete, Modifiers::default()),
    );
    assert_eq!(filtered_browser_items(&wb.vm).len(), 1);

    // Search clear button
    let side_l2 = sidebar::layout_sidebar(side_r, &wb.vm);
    let clear_pt = side_l2.search_clear.expect("search clear").center();
    let o_clr = wb.frame(2600, 900, 1.0, 1.0 / 60.0, &click_at(clear_pt));
    assert_eq!(wb.vm.browser_query, "");
    assert!(o_clr
        .actions
        .contains(&V2Action::SetBrowserQuery(String::new())));

    // Category click
    let o_cat = wb.frame(
        2600,
        900,
        1.0,
        1.0 / 60.0,
        &click_at(side_l.cat_rects[2].center()),
    );
    assert!(o_cat
        .actions
        .contains(&V2Action::SetBrowserCategory(BrowserCategory::Samples)));

    // Item double-click -> TriggerBrowserItem
    let side_l3 = sidebar::layout_sidebar(side_r, &wb.vm);
    let &(item_id, item_r) = side_l3.item_rects.first().unwrap();
    let o_trig = wb.frame(2600, 900, 1.0, 1.0 / 60.0, &dbl_click_at(item_r.center()));
    assert!(o_trig
        .actions
        .contains(&V2Action::TriggerBrowserItem(item_id)));
    let _ = PPQ;
}

#[test]
fn piano_roll_extreme_pitches_stay_visible_and_do_not_drop_notes() {
    let mut vm = StudioViewModel::empty(Some("Extreme Pitches"));
    vm.midi_notes = vec![
        MidiNoteVm {
            id: 1,
            start_beat: 0.0,
            len_beats: 1.0,
            pitch: 24,
            velocity: 100,
            selected: false,
            mpe_curve: Vec::new(),
            ..MidiNoteVm::default()
        },
        MidiNoteVm {
            id: 2,
            start_beat: 1.0,
            len_beats: 1.0,
            pitch: 108,
            velocity: 110,
            selected: true,
            mpe_curve: Vec::new(),
            ..MidiNoteVm::default()
        },
    ];
    let pr_l = piano_roll::layout_piano_roll(Rect::new(0.0, 0.0, 900.0, 600.0), &vm);
    assert!(
        pr_l.pitch_min <= 24 && pr_l.pitch_max >= 108,
        "bounds {}..={} dropped extreme pitches",
        pr_l.pitch_min,
        pr_l.pitch_max
    );
    assert_eq!(pr_l.note_rects.len(), 2);
    for &(_, nr) in &pr_l.note_rects {
        assert!(nr.height > 0.0 && nr.width > 0.0);
        assert!(nr.y >= pr_l.grid_rect.y && nr.bottom() <= pr_l.grid_rect.bottom() + 0.01);
    }

    // Full 0..=127 span renders cleanly without panic or dropped notes
    vm.midi_notes[0].pitch = 0;
    vm.midi_notes[1].pitch = 127;
    vm.view_mode = ViewMode::Edit;
    let pr_full = piano_roll::layout_piano_roll(Rect::new(0.0, 0.0, 900.0, 600.0), &vm);
    assert_eq!((pr_full.pitch_min, pr_full.pitch_max), (0, 127));
    assert_eq!(pr_full.note_rects.len(), 2);
    let mut wb = V2Workbench::bundled_for_tests(vm);
    let out = wb.frame(1280, 720, 1.0, 1.0 / 60.0, &[]);
    assert!(!out.frame.base.commands().is_empty());
}

#[test]
fn device_dock_eight_generic_devices_never_overflow_at_1280() {
    let mut vm = StudioViewModel::empty(Some("Eight Devices"));
    for d in 0..8_u64 {
        let param_count = (d as usize) + 1; // 1..=8 (and test 9..=10 on last two below)
        let actual_count = if d >= 6 {
            (d as usize) + 3
        } else {
            param_count
        }; // 1..=6, 9, 10
        let params = (0..actual_count)
            .map(|p| DeviceParamVm {
                id: (d + 16) * 1024 + p as u64,
                key: format!("p{p}"),
                label: format!("P{p}"),
                unit: "%".into(),
                min: 0.0,
                max: 1.0,
                default: 0.5,
                value: 0.5,
                bipolar: false,
                mod_range: None,
                readout: "50%".into(),
            })
            .collect();
        vm.devices.push(DeviceVm {
            id: d + 16,
            name: format!("Dev {d}"),
            preset: "Default".into(),
            subtitle: "Effect".into(),
            kind: DeviceKindVm::Generic {
                suite_id: "purloom.test".into(),
                category: "Effect".into(),
            },
            enabled: true,
            osc_wave: OscWave::Saw,
            filter_mode: purloom_widgets::FilterMode::LowPass24,
            tilt_linear: true,
            params,
            presets: Vec::new(),
            active_param_page: 0,
            surface: None,
            show_all_params: false,
            container: None,
        });
    }

    for bottom_h in [300.0_f32, 140.0_f32] {
        let mut wb = V2Workbench::bundled_for_tests(vm.clone());
        wb.workspace.bottom_height = bottom_h;
        let out = wb.frame(1280, 720, 1.0, 1.0 / 60.0, &[]);
        assert!(!out.frame.base.commands().is_empty());

        let left_w = wb.workspace.left_width.min(1280.0 * 0.28);
        let right_w = wb.workspace.right_width.min(1280.0 * 0.28);
        let mid_w = 1280.0 - 16.0 - 16.0 - left_w - right_w;
        let dock_r = Rect::new(
            8.0 + left_w + 8.0,
            720.0 - FOOTER_H - 8.0 - bottom_h,
            mid_w,
            bottom_h,
        );
        let dock_l = device_dock::layout_dock(dock_r, &wb.vm, &wb.workspace);
        assert_eq!(dock_l.cards.len(), 8);

        assert_every_card_can_be_scrolled_into_view(&dock_l, &format!("bh={bottom_h}"));
        for card in &dock_l.cards {
            assert!(
                card.rect.y >= dock_l.body.y - 0.01
                    && card.rect.bottom() <= dock_l.body.bottom() + 0.01,
                "card {} overflowed dock body at bh={bottom_h}: {:?} vs {:?}",
                card.device_id,
                card.rect,
                dock_l.body
            );
            for &(pid, kr) in &card.knob_rects {
                assert!(
                    kr.x >= card.rect.x - 0.01
                        && kr.right() <= card.rect.right() + 0.01
                        && kr.y >= card.rect.y - 0.01
                        && kr.bottom() <= card.rect.bottom() + 0.01,
                    "knob {pid} on card {} overflowed card at bh={bottom_h}: {:?} vs {:?}",
                    card.device_id,
                    kr,
                    card.rect
                );
            }
            for &(m, mr) in &card.mode_rects {
                assert!(
                    mr.x >= card.rect.x - 0.01
                        && mr.right() <= card.rect.right() + 0.01
                        && mr.y >= card.rect.y - 0.01
                        && mr.bottom() <= card.rect.bottom() + 0.01,
                    "mode {m} on card {} overflowed card at bh={bottom_h}: {:?} vs {:?}",
                    card.device_id,
                    mr,
                    card.rect
                );
            }
        }
    }
}

#[test]
fn set_view_mode_clears_add_track_popover_and_arranger_toolbar_disjoint_at_1280() {
    let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
    let _ = wb.frame(1280, 720, 1.0, 1.0 / 60.0, &[]);

    let left_w = wb.workspace.left_width.min(1280.0 * 0.28);
    let right_w = wb.workspace.right_width.min(1280.0 * 0.28);
    let center_r = Rect::new(
        8.0 + left_w + 8.0,
        TOPBAR_H + 8.0,
        1280.0 - 16.0 - 16.0 - left_w - right_w,
        720.0 - TOPBAR_H - FOOTER_H - 16.0 - wb.workspace.bottom_height - 8.0,
    );
    let arr_l = arranger::layout_arranger(center_r, &wb.vm);

    let toolbar_items = [
        arr_l.tool_rects[0],
        arr_l.tool_rects[1],
        arr_l.tool_rects[2],
        arr_l.tool_rects[3],
        arr_l.snap_btn,
        arr_l.grid_btn,
        arr_l.launcher_btn,
        arr_l.follow_btn,
        arr_l.zoom_out,
        arr_l.zoom_in,
    ];
    for (i, &r) in toolbar_items.iter().enumerate() {
        assert!(
            r.x >= arr_l.toolbar.x - 0.01 && r.right() <= arr_l.toolbar.right() + 0.01,
            "toolbar item {i} overflows toolbar at 1280px: {r:?} vs {:?}",
            arr_l.toolbar
        );
        for (j, &other) in toolbar_items.iter().enumerate().skip(i + 1) {
            let overlap_x = r.x < other.right() - 0.01 && r.right() > other.x + 0.01;
            let overlap_y = r.y < other.bottom() - 0.01 && r.bottom() > other.y + 0.01;
            assert!(
                !(overlap_x && overlap_y),
                "toolbar items {i} and {j} overlap at 1280px: {r:?} vs {other:?}"
            );
        }
    }

    // Open AddTrackMenu -> set_view_mode(Edit) -> return to Arrange -> popover must stay cleared
    let _ = wb.frame(
        1280,
        720,
        1.0,
        1.0 / 60.0,
        &click_at(arr_l.add_track.center()),
    );
    assert_eq!(wb.popover, ActivePopover::AddTrackMenu);
    wb.set_view_mode(ViewMode::Edit);
    assert_eq!(wb.popover, ActivePopover::None);
    wb.set_view_mode(ViewMode::Arrange);
    assert_eq!(wb.popover, ActivePopover::None);
    let midi_pt = Point::new(arr_l.add_track.x + 40.0, arr_l.add_track.bottom() + 18.0);
    let out = wb.frame(1280, 720, 1.0, 1.0 / 60.0, &click_at(midi_pt));
    assert!(
        !out.actions
            .iter()
            .any(|a| matches!(a, V2Action::AddTrack { .. })),
        "stale AddTrackMenu emitted AddTrack after view mode switch"
    );
}

#[test]
fn parallel_rack_narrow_chains_5_6_8_never_panic_or_overflow_at_1280() {
    for w_i in 0..=50 {
        let cr = Rect::new(10.0, 20.0, w_i as f32, 22.0);
        let (left_r, right_r) = parallel_chain_row_rects(cr, 48.0);
        assert!(
            left_r.x >= cr.x - 0.01 && left_r.right() <= cr.right() + 0.01,
            "left_r overflowed at cr.width={w_i}: {left_r:?} vs {cr:?}"
        );
        assert!(
            right_r.x >= cr.x - 0.01 && right_r.right() <= cr.right() + 0.01,
            "right_r overflowed at cr.width={w_i}: {right_r:?} vs {cr:?}"
        );
        assert!(
            left_r.right() <= right_r.x + 0.01,
            "left_r overlapped right_r at cr.width={w_i}: {left_r:?} vs {right_r:?}"
        );
    }

    let fixture = crate::snapshot::test_fixture_vm();
    for dev_count in [5_usize, 6, 8] {
        let mut vm = fixture.clone();
        while vm.devices.len() < dev_count {
            let idx = vm.devices.len();
            vm.devices.push(DeviceVm {
                id: 50 + idx as u64,
                name: format!("Extra {idx}"),
                preset: "Init".into(),
                subtitle: "Effect".into(),
                kind: DeviceKindVm::Generic {
                    suite_id: "purloom.test".into(),
                    category: "Effect".into(),
                },
                enabled: true,
                osc_wave: OscWave::Saw,
                filter_mode: purloom_widgets::FilterMode::LowPass24,
                tilt_linear: true,
                params: (0..3)
                    .map(|p| DeviceParamVm {
                        id: (50 + idx as u64) * 100 + p as u64,
                        key: format!("p{p}"),
                        label: format!("P{p}"),
                        unit: "%".into(),
                        min: 0.0,
                        max: 1.0,
                        default: 0.5,
                        value: 0.5,
                        bipolar: false,
                        mod_range: None,
                        readout: "50%".into(),
                    })
                    .collect(),
                presets: Vec::new(),
                active_param_page: 0,
                surface: None,
                show_all_params: false,
                container: None,
            });
        }

        for (w, h, bottom_h) in [
            (1280_u32, 720_u32, 300.0_f32),
            (1280, 720, 140.0),
            (1440, 900, 300.0),
        ] {
            let mut wb = V2Workbench::bundled_for_tests(vm.clone());
            wb.workspace.bottom_height = bottom_h;
            let out = wb.frame(w, h, 1.0, 1.0 / 60.0, &[]);
            assert!(!out.frame.base.commands().is_empty());

            let left_w = wb.workspace.left_width.min(w as f32 * 0.28);
            let right_w = wb.workspace.right_width.min(w as f32 * 0.28);
            let mid_w = w as f32 - 16.0 - 16.0 - left_w - right_w;
            let dock_r = Rect::new(
                8.0 + left_w + 8.0,
                h as f32 - FOOTER_H - 8.0 - bottom_h,
                mid_w,
                bottom_h,
            );
            let dock_l = device_dock::layout_dock(dock_r, &wb.vm, &wb.workspace);
            assert_eq!(dock_l.cards.len(), dev_count);

            assert_every_card_can_be_scrolled_into_view(
                &dock_l,
                &format!("devs={dev_count} {w}x{h} bh={bottom_h}"),
            );
            for card in &dock_l.cards {
                assert!(
                    card.rect.y >= dock_l.body.y - 0.01
                        && card.rect.bottom() <= dock_l.body.bottom() + 0.01,
                    "card {} overflowed body (devs={dev_count} {w}x{h} bh={bottom_h}): {:?} vs {:?}",
                    card.device_id,
                    card.rect,
                    dock_l.body
                );
                for &(pid, kr) in &card.knob_rects {
                    assert!(
                        kr.x >= card.rect.x - 0.01
                            && kr.right() <= card.rect.right() + 0.01
                            && kr.y >= card.rect.y - 0.01
                            && kr.bottom() <= card.rect.bottom() + 0.01,
                        "knob {pid} on card {} overflowed card (devs={dev_count} {w}x{h} bh={bottom_h}): {:?} vs {:?}",
                        card.device_id,
                        kr,
                        card.rect
                    );
                }
                for &(m, mr) in &card.mode_rects {
                    assert!(
                        mr.x >= card.rect.x - 0.01
                            && mr.right() <= card.rect.right() + 0.01
                            && mr.y >= card.rect.y - 0.01
                            && mr.bottom() <= card.rect.bottom() + 0.01,
                        "mode {m} on card {} overflowed card (devs={dev_count} {w}x{h} bh={bottom_h}): {:?} vs {:?}",
                        card.device_id,
                        mr,
                        card.rect
                    );
                }
                if card.device_id == 3 {
                    let (macro_x, macro_w, chains_x, chains_w) = parallel_columns(card.rect);
                    assert!(macro_x >= card.rect.x - 0.01);
                    assert!(macro_x + macro_w + 4.0 <= chains_x + 0.01);
                    assert!(chains_x + chains_w <= card.rect.right() + 0.01);
                    for &(pid, kr) in &card.knob_rects {
                        assert!(
                            kr.right() <= chains_x + 0.01 && kr.right() <= macro_x + macro_w + 0.01,
                            "ParallelRack knob {pid} leaked into chains (devs={dev_count} {w}x{h}): {kr:?}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn stale_drag_not_replayed_after_click_delete_and_empty_grid_drag() {
    let mut vm = StudioViewModel::empty(Some("Stale Drag Test"));
    vm.view_mode = ViewMode::Edit;
    vm.edit_tool = EditTool::Pointer;
    vm.selected_clip_id = 55;
    vm.midi_notes = vec![
        MidiNoteVm {
            id: 101,
            start_beat: 0.0,
            len_beats: 1.0,
            pitch: 24,
            velocity: 100,
            selected: false,
            mpe_curve: Vec::new(),
            ..MidiNoteVm::default()
        },
        MidiNoteVm {
            id: 102,
            start_beat: 2.0,
            len_beats: 1.0,
            pitch: 108,
            velocity: 100,
            selected: false,
            mpe_curve: Vec::new(),
            ..MidiNoteVm::default()
        },
    ];

    let mut wb = V2Workbench::bundled_for_tests(vm);
    wb.set_view_mode(ViewMode::Edit);
    let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);

    let center_r = crate::shell::compute_shell_regions_for_vm(
        Rect::new(0.0, 0.0, 1440.0, 900.0),
        &wb.workspace,
        &wb.vm,
    )
    .center;
    let pr_l = piano_roll::layout_piano_roll(center_r, &wb.vm);
    let r101 = pr_l
        .note_rects
        .iter()
        .find(|&&(id, _)| id == 101)
        .expect("note 101 rect")
        .1;

    // 1. Click note 101 (Press sets drag, PointerUp emits Click without DragStart/DragEnd)
    let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &click_at(r101.center()));
    // 2. Delete note 101
    let out_del = wb.frame(
        1440,
        900,
        1.0,
        1.0 / 60.0,
        &key_ev(Key::Delete, Modifiers::default()),
    );
    assert!(out_del.actions.contains(&V2Action::RemoveNote {
        clip_id: 55,
        note_id: 101,
    }));

    // 3. Drag on empty area of ID_PR_GRID in Pointer mode
    let empty_pt = Point::new(
        pr_l.grid_rect.x + pr_l.grid_rect.width * 0.75,
        pr_l.grid_rect.center().y,
    );
    let out_drag = wb.frame(
        1440,
        900,
        1.0,
        1.0 / 60.0,
        &drag_events(empty_pt, Point::new(empty_pt.x + 60.0, empty_pt.y - 20.0)),
    );
    assert!(
        !out_drag
            .actions
            .iter()
            .any(|a| matches!(a, V2Action::EditNote { .. })),
        "stale drag emitted EditNote on empty grid drag: {:?}",
        out_drag.actions
    );
}

#[test]
fn piano_roll_small_viewport_900x360_adjacent_semitones_do_not_overlap() {
    let mut vm = StudioViewModel::empty(Some("Small Viewport"));
    vm.view_mode = ViewMode::Edit;
    vm.midi_notes = vec![
        MidiNoteVm {
            id: 1,
            start_beat: 0.0,
            len_beats: 1.0,
            pitch: 0,
            velocity: 100,
            selected: false,
            mpe_curve: Vec::new(),
            ..MidiNoteVm::default()
        },
        MidiNoteVm {
            id: 2,
            start_beat: 0.0,
            len_beats: 1.0,
            pitch: 1,
            velocity: 100,
            selected: false,
            mpe_curve: Vec::new(),
            ..MidiNoteVm::default()
        },
        MidiNoteVm {
            id: 3,
            start_beat: 0.0,
            len_beats: 1.0,
            pitch: 127,
            velocity: 100,
            selected: false,
            mpe_curve: Vec::new(),
            ..MidiNoteVm::default()
        },
    ];
    let pr_l = piano_roll::layout_piano_roll(Rect::new(0.0, 0.0, 900.0, 360.0), &vm);
    assert_eq!((pr_l.pitch_min, pr_l.pitch_max), (0, 127));
    assert_eq!(pr_l.note_rects.len(), 3);
    let r0 = pr_l.note_rects.iter().find(|&&(id, _)| id == 1).unwrap().1;
    let r1 = pr_l.note_rects.iter().find(|&&(id, _)| id == 2).unwrap().1;
    assert!(
        r0.y >= r1.bottom() - 0.001,
        "adjacent semitones 0 and 1 overlapped at 900x360: r0={r0:?} vs r1={r1:?}"
    );
}

#[test]
fn theme_cycles_all_four_loads_external_aluminum_json_and_engine_gear_opens_popover() {
    let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
    let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);

    // Clicking ID_LAYOUT_PRESET cycles all 4 built-in themes cleanly.
    let preset_pt = wb
        .hits
        .get(topbar::ID_LAYOUT_PRESET)
        .expect("preset hit")
        .rect
        .center();
    let mut visited = vec![wb.workspace.theme];
    for _ in 0..4 {
        let out = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &click_at(preset_pt));
        visited.push(wb.workspace.theme);
        assert!(out
            .actions
            .contains(&V2Action::SetTheme(wb.workspace.theme)));
    }
    assert_eq!(
        visited,
        vec![
            ThemeId::Day,
            ThemeId::Night,
            ThemeId::Meadow,
            ThemeId::Tide,
            ThemeId::Day,
        ]
    );

    // ThemeMenu dropdown directly selects ThemeId::Tide and runs smooth 240 ms Palette::lerp.
    let menu_btn = wb
        .hits
        .get(topbar::ID_THEME_MENU_BTN)
        .expect("theme menu hit")
        .rect
        .center();
    let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &click_at(menu_btn));
    assert_eq!(wb.popover, ActivePopover::ThemeMenu);
    let tide_pt = wb
        .hits
        .get(ID_MENU_ITEM_BASE.child(3))
        .expect("Tide menu item")
        .rect
        .center();
    let day_bg = ThemeId::Day.palette().desk;
    let tide_bg = ThemeId::Tide.palette().desk;
    let out_sel = wb.frame(1440, 900, 1.0, 0.04, &click_at(tide_pt));
    assert_eq!(wb.workspace.theme, ThemeId::Tide);
    assert!(out_sel.actions.contains(&V2Action::SetTheme(ThemeId::Tide)));
    assert!(out_sel.wants_redraw);
    let mid = wb.frame(1440, 900, 1.0, 0.04, &[]);
    assert_ne!(mid.frame.base.background(), day_bg);
    assert_ne!(mid.frame.base.background(), tide_bg);
    for _ in 0..24 {
        let _ = wb.frame(1440, 900, 1.0, 0.02, &[]);
    }
    let settled = wb.frame(1440, 900, 1.0, 0.02, &[]);
    assert_eq!(settled.frame.base.background(), tide_bg);

    // External JSON theme override (anodized_aluminum.json) renders cleanly via WorkspaceMsg::SetCustomPalette.
    let alu_pal = purloom_ui_core::Palette::from_json_str(include_str!(
        "../../purloom-app/tests/fixtures/themes/anodized_aluminum.json"
    ))
    .expect("load anodized_aluminum.json");
    wb.workspace.update(WorkspaceMsg::SetCustomPalette(Some((
        "Aluminum".into(),
        alu_pal,
    ))));
    let out_alu = wb.frame(1440, 900, 1.0, 0.02, &[]);
    assert_eq!(out_alu.frame.base.background(), alu_pal.desk);
    assert_eq!(wb.workspace.active_theme_name(), "Aluminum");
    wb.workspace.update(WorkspaceMsg::SetTheme(ThemeId::Day));
    for _ in 0..24 {
        let _ = wb.frame(1440, 900, 1.0, 0.02, &[]);
    }
    let settled_day = wb.frame(1440, 900, 1.0, 0.02, &[]);
    assert!(!settled_day.wants_redraw);

    // Reduced motion snaps theme palette on the very first frame.
    wb.workspace.reduced_motion = true;
    wb.set_theme(ThemeId::Night);
    let instant = wb.frame(1440, 900, 1.0, 0.016, &[]);
    assert_eq!(
        instant.frame.base.background(),
        ThemeId::Night.palette().desk
    );
    assert!(!instant.wants_redraw);

    // ID_ENGINE_GEAR opens Audio/Engine popover without changing theme.
    let theme_before = wb.workspace.theme;
    let gear_pt = wb
        .hits
        .get(footer::ID_ENGINE_GEAR)
        .expect("engine gear hit")
        .rect
        .center();
    let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &click_at(gear_pt));
    assert_eq!(wb.popover, ActivePopover::EngineMenu);
    assert_eq!(wb.workspace.theme, theme_before);
    let sr_pt = wb
        .hits
        .get(ID_MENU_ITEM_BASE.child(3))
        .expect("96 kHz menu item")
        .rect
        .center();
    let out_sr = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &click_at(sr_pt));
    assert!(out_sr
        .actions
        .contains(&V2Action::SetAudioSampleRate(96_000)));
    assert_eq!(wb.popover, ActivePopover::None);
}

#[test]
fn mid_drag_shift_toggles_fine_adjustment_without_jump_and_preserves_units() {
    let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
    let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);

    // Ladder 24 Cutoff knob (id 201, readout "2.40 kHz").
    let knob_r = wb
        .hits
        .get(device_dock::ID_DEV_PARAM_BASE.child(201))
        .expect("Cutoff knob hit")
        .rect;
    let c = knob_r.center();
    let start_val = wb.vm.devices[1].params[0].value;

    // 1. Start drag and move up 40 px in coarse mode.
    let p1 = Point::new(c.x, c.y - 40.0);
    let _ = wb.frame(
        1440,
        900,
        1.0,
        1.0 / 60.0,
        &[
            InputEvent::PointerDown {
                pos: c,
                button: PointerButton::Primary,
                mods: Modifiers::default(),
                time: 0.10,
            },
            InputEvent::PointerMove {
                pos: p1,
                time: 0.12,
            },
        ],
    );
    let after_coarse = wb.vm.devices[1].params[0].value;
    let coarse_delta = after_coarse - start_val;
    assert!(
        (coarse_delta - 0.20).abs() < 0.01,
        "expected ~0.20 coarse delta, got {coarse_delta}"
    );
    let readout_coarse = wb.vm.devices[1].params[0].readout.clone();
    assert!(
        readout_coarse.ends_with("kHz") || readout_coarse.ends_with("Hz"),
        "Cutoff readout must preserve Hz/kHz unit during drag, got {readout_coarse:?}"
    );

    // 2. Press Shift MID-DRAG and move up another 40 px: must NOT jump backward and must move ~0.1x.
    let p2 = Point::new(c.x, c.y - 80.0);
    let _ = wb.frame(
        1440,
        900,
        1.0,
        1.0 / 60.0,
        &[
            InputEvent::ModifiersChanged(Modifiers {
                shift: true,
                ..Modifiers::default()
            }),
            InputEvent::PointerMove {
                pos: p2,
                time: 0.14,
            },
        ],
    );
    let after_fine = wb.vm.devices[1].params[0].value;
    let fine_delta = after_fine - after_coarse;
    assert!(
        fine_delta > 0.0 && (fine_delta - 0.02).abs() < 0.005,
        "mid-drag Shift must apply ~0.02 fine delta with zero jump, got {fine_delta}"
    );
    let readout_fine = wb.vm.devices[1].params[0].readout.clone();
    assert!(
        readout_fine.ends_with("kHz") || readout_fine.ends_with("Hz"),
        "Cutoff readout must preserve Hz/kHz unit after Shift fine drag, got {readout_fine:?}"
    );

    // 3. Release Shift MID-DRAG and move down 20 px: resumes 1.0x slope with zero jump.
    let p3 = Point::new(c.x, c.y - 60.0);
    let _ = wb.frame(
        1440,
        900,
        1.0,
        1.0 / 60.0,
        &[
            InputEvent::ModifiersChanged(Modifiers::default()),
            InputEvent::PointerMove {
                pos: p3,
                time: 0.16,
            },
            InputEvent::PointerUp {
                pos: p3,
                button: PointerButton::Primary,
                time: 0.18,
            },
        ],
    );
    let after_release = wb.vm.devices[1].params[0].value;
    let rel_delta = after_release - after_fine;
    assert!(
        (rel_delta + 0.10).abs() < 0.01,
        "releasing Shift mid-drag must apply -0.10 coarse delta with zero jump, got {rel_delta}"
    );
}

#[test]
fn escape_drag_cancel_reverts_value_without_control_phase_end() {
    let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
    let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);

    // 1. Knob drag + Escape cancel restores exact value & readout and emits NO ControlPhase::End.
    let orig_val = wb.vm.devices[1].params[0].value;
    let orig_readout = wb.vm.devices[1].params[0].readout.clone();
    let knob_c = wb
        .hits
        .get(device_dock::ID_DEV_PARAM_BASE.child(201))
        .expect("knob hit")
        .rect
        .center();
    let out_cancel = wb.frame(
        1440,
        900,
        1.0,
        1.0 / 60.0,
        &[
            InputEvent::PointerDown {
                pos: knob_c,
                button: PointerButton::Primary,
                mods: Modifiers::default(),
                time: 0.10,
            },
            InputEvent::PointerMove {
                pos: Point::new(knob_c.x, knob_c.y - 50.0),
                time: 0.12,
            },
            InputEvent::Key {
                key: Key::Escape,
                mods: Modifiers::default(),
            },
        ],
    );
    assert!((wb.vm.devices[1].params[0].value - orig_val).abs() < 1e-6);
    assert_eq!(wb.vm.devices[1].params[0].readout, orig_readout);
    assert!(
        !out_cancel.actions.iter().any(|a| matches!(
            a,
            V2Action::SetDeviceParam {
                phase: ControlPhase::End,
                ..
            }
        )),
        "Esc cancel must NOT emit ControlPhase::End: {:?}",
        out_cancel.actions
    );
    assert!(out_cancel.actions.iter().any(|a| matches!(
        a,
        V2Action::SetDeviceParam {
            param_id: 201,
            value,
            phase: ControlPhase::Cancel,
            ..
        } if (*value - orig_val).abs() < 1e-6
    )));

    // 2. Arranger clip drag + Escape restores original clip.start_tick without ControlPhase::End.
    let clip_id = wb.vm.clips[0].id;
    let orig_tick = wb.vm.clips[0].start_tick;
    let clip_c = wb
        .hits
        .get(arranger::ID_CLIP_BASE.child(clip_id))
        .expect("clip hit")
        .rect
        .center();
    let out_clip = wb.frame(
        1440,
        900,
        1.0,
        1.0 / 60.0,
        &[
            InputEvent::PointerDown {
                pos: clip_c,
                button: PointerButton::Primary,
                mods: Modifiers::default(),
                time: 0.20,
            },
            InputEvent::PointerMove {
                pos: Point::new(clip_c.x + 80.0, clip_c.y),
                time: 0.22,
            },
            InputEvent::Key {
                key: Key::Escape,
                mods: Modifiers::default(),
            },
        ],
    );
    assert!((wb.vm.clips[0].start_tick - orig_tick).abs() < 1e-6);
    assert!(
        !out_clip.actions.iter().any(|a| matches!(
            a,
            V2Action::MoveClip {
                phase: ControlPhase::End,
                ..
            }
        )),
        "Esc clip cancel must NOT emit ControlPhase::End"
    );

    // 3. Mixer fader drag + Escape restores gain_db without ControlPhase::End.
    wb.workspace.bottom_tab = BottomTab::Mixer;
    let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);
    let tid = wb.vm.tracks[0].id;
    let orig_db = wb.vm.tracks[0].gain_db;
    let fader_c = wb
        .hits
        .get(mixer::ID_MIX_FADER_BASE.child(tid))
        .expect("fader hit")
        .rect
        .center();
    let out_fader = wb.frame(
        1440,
        900,
        1.0,
        1.0 / 60.0,
        &[
            InputEvent::PointerDown {
                pos: fader_c,
                button: PointerButton::Primary,
                mods: Modifiers::default(),
                time: 0.30,
            },
            InputEvent::PointerMove {
                pos: Point::new(fader_c.x, fader_c.y - 36.0),
                time: 0.32,
            },
            InputEvent::Key {
                key: Key::Escape,
                mods: Modifiers::default(),
            },
        ],
    );
    assert!((wb.vm.tracks[0].gain_db - orig_db).abs() < 1e-5);
    assert!(
        !out_fader.actions.iter().any(|a| matches!(
            a,
            V2Action::SetTrackGainDb {
                phase: ControlPhase::End,
                ..
            }
        )),
        "Esc fader cancel must NOT emit ControlPhase::End"
    );
}

#[test]
fn hover_hint_sets_on_hover_enter_and_clears_on_hover_leave_and_drag_end() {
    let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
    let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);
    assert!(wb.workspace.hover_hint.is_none());

    let knob_c = wb
        .hits
        .get(device_dock::ID_DEV_PARAM_BASE.child(201))
        .expect("Cutoff knob hit")
        .rect
        .center();
    let _ = wb.frame(
        1440,
        900,
        1.0,
        1.0 / 60.0,
        &[InputEvent::PointerMove {
            pos: knob_c,
            time: 0.05,
        }],
    );
    let hint = wb
        .workspace
        .hover_hint
        .as_deref()
        .expect("hover_hint must populate on HoverEnter");
    assert!(
        hint.contains("Cutoff") && hint.contains("Shift"),
        "unexpected hint: {hint}"
    );

    // PointerLeave clears hover_hint cleanly.
    let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[InputEvent::PointerLeave]);
    assert!(wb.workspace.hover_hint.is_none());

    // Hover back onto knob, drag, and release: DragEnd clears hover_hint cleanly.
    let _ = wb.frame(
        1440,
        900,
        1.0,
        1.0 / 60.0,
        &[InputEvent::PointerMove {
            pos: knob_c,
            time: 0.08,
        }],
    );
    assert!(wb.workspace.hover_hint.is_some());
    let _ = wb.frame(
        1440,
        900,
        1.0,
        1.0 / 60.0,
        &drag_events(knob_c, Point::new(knob_c.x, knob_c.y - 12.0)),
    );
    assert!(wb.workspace.hover_hint.is_none());
}

#[test]
fn steady_frame_runs_single_layout_pass_and_routes_overlay_and_backdrop_time() {
    let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
    let out1 = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);
    assert_eq!(wb.last_frame_layout_passes, 1);
    assert!(
        !out1.frame.overlay.playheads.is_empty(),
        "Arranger playhead must live on HighFreqOverlay"
    );

    // Even with a Peek open, playhead stays on HighFreqOverlay.
    wb.open_context_peek();
    let out_peek = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);
    assert_eq!(wb.last_frame_layout_passes, 1);
    assert!(!out_peek.frame.overlay.playheads.is_empty());
    wb.workspace.peeks.clear();

    // Mix view routes channel stereo meters and master LUFS bar onto HighFreqOverlay.
    wb.set_view_mode(ViewMode::Mix);
    let out_mix = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);
    assert_eq!(wb.last_frame_layout_passes, 1);
    assert!(
        !out_mix.frame.overlay.meter_bars.is_empty(),
        "Mixer meters and master LUFS must live on HighFreqOverlay"
    );

    // Tide theme advances FrameScene.backdrop_time_sec while keeping static base Scene hash identical.
    wb.workspace.reduced_motion = true;
    wb.set_theme(ThemeId::Tide);
    let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);
    wb.workspace.reduced_motion = false;
    wb.workspace.ambient_mode = AmbientMode::Calm;
    let f_a = wb.frame(1440, 900, 1.0, 0.25, &[]);
    let f_b = wb.frame(1440, 900, 1.0, 0.25, &[]);
    assert_eq!(wb.last_frame_layout_passes, 1);
    assert!(f_a.frame.backdrop_time_sec.is_some());
    assert!(f_b.frame.backdrop_time_sec.unwrap() > f_a.frame.backdrop_time_sec.unwrap());
    assert_eq!(
        hash_scene(&f_a.frame.base),
        hash_scene(&f_b.frame.base),
        "static base Scene must stay identical across Tide backdrop animation ticks"
    );
}

#[test]
fn mixer_fader_grab_offset_mpe_lanes_comp_swipe_and_toast_wiring() {
    let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());

    // 1. Mixer fader grab offset: horizontal drag near bottom of fader must not jump gain_db.
    wb.workspace.bottom_tab = BottomTab::Mixer;
    let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);
    let tid = wb.vm.tracks[0].id;
    let start_db = wb.vm.tracks[0].gain_db;
    let fr = wb
        .hits
        .get(mixer::ID_MIX_FADER_BASE.child(tid))
        .expect("fader hit")
        .rect;
    let grab_pt = Point::new(fr.center().x, fr.bottom() - 8.0);
    let _ = wb.frame(
        1440,
        900,
        1.0,
        1.0 / 60.0,
        &drag_events(grab_pt, Point::new(grab_pt.x + 8.0, grab_pt.y)),
    );
    assert!(
        (wb.vm.tracks[0].gain_db - start_db).abs() < 0.05,
        "fader jumped from {start_db} to {}",
        wb.vm.tracks[0].gain_db
    );

    // 2. Non-velocity MPE lane updates mpe_curve & field without touching velocity.
    wb.set_view_mode(ViewMode::Edit);
    wb.vm.expr_lane = ExprLaneKind::Timbre;
    let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);
    // Note index 5 starts at beat 1.5 (unstacked X, empty mpe_curve initially).
    let note_idx = 5;
    let nid = wb.vm.midi_notes[note_idx].id;
    let vel_before = wb.vm.midi_notes[note_idx].velocity;
    let stem_r = wb
        .hits
        .get(piano_roll::ID_PR_EXPR_STEM_BASE.child(nid))
        .expect("expr stem hit")
        .rect;
    let out_mpe = wb.frame(
        1440,
        900,
        1.0,
        1.0 / 60.0,
        &drag_events(
            Point::new(stem_r.center().x, stem_r.center().y),
            Point::new(stem_r.center().x, stem_r.y + 10.0),
        ),
    );
    assert_eq!(wb.vm.midi_notes[note_idx].velocity, vel_before);
    assert!(!wb.vm.midi_notes[note_idx].mpe_curve.is_empty());
    assert!(out_mpe.actions.iter().any(|a| matches!(
        a,
        V2Action::SetNoteExpression {
            note_id,
            lane: ExprLaneKind::Timbre,
            phase: ControlPhase::End,
            ..
        } if *note_id == nid
    )));

    // 3. Comp take swipe emits SwipeCompRange and updates active_ranges.
    wb.set_view_mode(ViewMode::Comp);
    let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);
    let take_id = wb.vm.comp_takes[1].id;
    assert!(wb.vm.comp_takes[1].active_ranges.is_empty());
    let lane_r = wb
        .hits
        .get(comping::ID_COMP_TAKE_BASE.child(take_id))
        .expect("comp take lane hit")
        .rect;
    let out_swipe = wb.frame(
        1440,
        900,
        1.0,
        1.0 / 60.0,
        &drag_events(
            Point::new(lane_r.x + lane_r.width * 0.20, lane_r.center().y),
            Point::new(lane_r.x + lane_r.width * 0.40, lane_r.center().y),
        ),
    );
    assert!(!wb.vm.comp_takes[1].active_ranges.is_empty());
    assert!(out_swipe
        .actions
        .iter()
        .any(|a| matches!(a, V2Action::SwipeCompRange { lane_index: 1, .. })));

    // 4. Toast notice renders on ZLayer::Toast and dismisses on click.
    wb.show_notice("工程已保存", false);
    let out_toast = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);
    assert!(out_toast.wants_redraw);
    assert!(wb.overlays.has_layer(ZLayer::Toast));
    let toast_pt = wb
        .hits
        .get(ID_TOAST_DISMISS)
        .expect("toast dismiss hit")
        .rect
        .center();
    let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &click_at(toast_pt));
    assert!(wb.active_toast().is_none());
}

#[test]
fn wave1_desk_gutter_explicit_popovers_and_transient_command_bar() {
    let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
    wb.workspace.reduced_motion = true;
    let _ = wb.frame(1920, 1080, 1.0, 1.0 / 60.0, &[]);

    // 1. Paper-on-desk 8px gutter + 48px topbar + 28px footer
    let win = Rect::new(0.0, 0.0, 1920.0, 1080.0);
    let regions = crate::shell::compute_shell_regions_default(win, &wb.workspace);
    assert!((regions.topbar.height - 60.0).abs() < 0.01);
    assert!((regions.footer.height - 28.0).abs() < 0.01);
    let left = regions.left.expect("left inspector");
    let right = regions.right.expect("right sidebar");
    let bottom = regions.bottom.expect("bottom dock");
    assert!((left.x - 8.0).abs() < 0.01);
    assert!((left.y - (60.0 + 8.0)).abs() < 0.01);
    assert!((regions.center.x - (left.right() + 8.0)).abs() < 0.01);
    assert!((right.x - (regions.center.right() + 8.0)).abs() < 0.01);
    assert!((right.right() - (1920.0 - 8.0)).abs() < 0.01);
    assert!((bottom.y - (regions.center.bottom() + 8.0)).abs() < 0.01);
    assert!((bottom.bottom() - (1080.0 - 28.0 - 8.0)).abs() < 0.01);

    // 2. Explicit Inspector Quantize popover (no blind cycling)
    let q_r = wb
        .hits
        .get(inspector::ID_INSP_QUANTIZE)
        .expect("quantize hit")
        .rect;
    let _ = wb.frame(1920, 1080, 1.0, 1.0 / 60.0, &click_at(q_r.center()));
    assert_eq!(wb.popover, ActivePopover::QuantizeMenu);
    let item1 = wb
        .hits
        .get(ID_MENU_ITEM_BASE.child(1))
        .expect("1/8 item")
        .rect;
    let out_q = wb.frame(1920, 1080, 1.0, 1.0 / 60.0, &click_at(item1.center()));
    assert_eq!(wb.popover, ActivePopover::None);
    assert_eq!(wb.vm.snap_label, "1/8");
    assert!(out_q
        .actions
        .contains(&V2Action::SetSnapDivision("1/8".into())));

    // 3. Explicit Topbar AutoMode popover
    let am_r = wb
        .hits
        .get(topbar::ID_AUTO_MODE)
        .expect("auto_mode hit")
        .rect;
    let _ = wb.frame(1920, 1080, 1.0, 1.0 / 60.0, &click_at(am_r.center()));
    assert_eq!(wb.popover, ActivePopover::TopBarAutoModeMenu);
    let latch_r = wb
        .hits
        .get(ID_MENU_ITEM_BASE.child(2))
        .expect("Latch item")
        .rect;
    let out_am = wb.frame(1920, 1080, 1.0, 1.0 / 60.0, &click_at(latch_r.center()));
    assert_eq!(wb.popover, ActivePopover::None);
    assert!(out_am
        .actions
        .contains(&V2Action::SetAutoWriteMode(topbar::TopBarAutoMode::Latch)));

    // 4. D28 transient Ctrl+K / F1 AI Command Bar overlay
    let ctrl_k = [InputEvent::Key {
        key: Key::Char('k'),
        mods: Modifiers {
            ctrl: true,
            ..Modifiers::default()
        },
    }];
    let _ = wb.frame(1920, 1080, 1.0, 1.0 / 60.0, &ctrl_k);
    assert!(wb.command_bar_open);
    let send_r = wb
        .hits
        .get(crate::shell::ID_COMMAND_BAR_ACTION_BASE.child(0))
        .expect("quick action hit")
        .rect;
    let out_cmd = wb.frame(1920, 1080, 1.0, 1.0 / 60.0, &click_at(send_r.center()));
    assert!(out_cmd
        .actions
        .iter()
        .any(|a| matches!(a, V2Action::RunAssistantPrompt(_))));
    let _ = wb.frame(
        1920,
        1080,
        1.0,
        1.0 / 60.0,
        &key_ev(Key::Escape, Modifiers::default()),
    );
    assert!(!wb.command_bar_open);

    let _ = wb.frame(
        1920,
        1080,
        1.0,
        1.0 / 60.0,
        &key_ev(Key::F1, Modifiers::default()),
    );
    assert!(wb.command_bar_open);
    let _ = wb.frame(
        1920,
        1080,
        1.0,
        1.0 / 60.0,
        &click_at(Point::new(12.0, 12.0)),
    );
    assert!(!wb.command_bar_open);
}

#[test]
fn command_bar_multiline_response_resizes_and_clips_inside_response_rect() {
    let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
    wb.workspace.reduced_motion = true;
    wb.command_bar_open = true;
    wb.vm.assistant_response = (1..=8)
        .map(|i| {
            format!("Line {i}: 混音动态与频率检查结果，主总线峰值 -1.2 dBTP，响度 -14.0 LUFS。")
        })
        .collect::<Vec<_>>()
        .join("\n");

    let win = Rect::new(0.0, 0.0, 1280.0, 800.0);
    let cb_l = super::layout_command_bar(win, &wb.vm, &mut wb.text);
    let rr = cb_l.response_rect.expect("response_rect");
    assert!(
        rr.bottom() <= cb_l.rect.bottom() && cb_l.rect.bottom() <= win.bottom(),
        "command bar layout must stay inside viewport: cb={:?} rr={rr:?}",
        cb_l.rect
    );

    let out = wb.frame(1280, 800, 1.0, 1.0 / 60.0, &[]);
    let flat = out.frame.flatten(out.playhead_color);
    let mut push_clip_count = 0usize;
    let mut active_clip: Option<Rect> = None;
    let mut saw_resp_clip = false;
    for cmd in flat.commands() {
        match cmd {
            purloom_gfx::Command::PushClip(r) => {
                active_clip = Some(*r);
                if (r.x - rr.x).abs() < 1.0
                    && (r.y - rr.y).abs() < 1.0
                    && (r.width - rr.width).abs() < 1.0
                    && (r.height - rr.height).abs() < 1.0
                {
                    saw_resp_clip = true;
                    push_clip_count += 1;
                }
            }
            purloom_gfx::Command::PopClip => {
                active_clip = None;
            }
            purloom_gfx::Command::Mask { x, y, mask, .. } => {
                if let Some(c) = active_clip {
                    if (c.x - rr.x).abs() < 1.0 && (c.y - rr.y).abs() < 1.0 {
                        let m_top = *y as f32;
                        let m_bottom = m_top + mask.height() as f32;
                        let m_left = *x as f32;
                        let m_right = m_left + mask.width() as f32;
                        assert!(
                            m_left >= rr.x - 1.0
                                && m_right <= rr.right() + 1.0
                                && m_top >= rr.y - 1.0
                                && m_bottom <= rr.bottom() + 1.0,
                            "CommandBar glyph mask ({m_left},{m_top}..{m_right},{m_bottom}) escaped {rr:?}"
                        );
                    }
                }
            }
            _ => {}
        }
    }
    assert!(
        saw_resp_clip && push_clip_count >= 1,
        "response_rect must be wrapped in PushClip(rr)"
    );
}

#[test]
fn topbar_and_inspector_auto_mode_sync_without_clobbering_auto_source_or_truncating() {
    let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
    wb.workspace.reduced_motion = true;
    let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);

    let orig_sources: Vec<String> = wb.vm.tracks.iter().map(|t| t.auto_source.clone()).collect();

    // Open TopBarAutoModeMenu and check no CJK subtitle is truncated
    let am_r = wb
        .hits
        .get(topbar::ID_AUTO_MODE)
        .expect("auto_mode hit")
        .rect;
    let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &click_at(am_r.center()));
    assert_eq!(wb.popover, ActivePopover::TopBarAutoModeMenu);
    let top_l = topbar::layout_topbar(Rect::new(0.0, 0.0, 1440.0, TOPBAR_H));
    let pop_l = super::layout_active_popover(
        &mut wb.text,
        wb.popover,
        Rect::new(0.0, 0.0, 1440.0, 900.0),
        &top_l,
        &footer::layout_footer(Rect::new(0.0, 872.0, 1440.0, 28.0), false),
        &None,
        &None,
        &None,
        &None,
        &wb.vm,
        &wb.workspace,
    )
    .expect("TopBarAutoModeMenu layout");
    for (ir, lbl, sub, _) in &pop_l.items {
        let avail = ir.width - 16.0;
        let sub_w = wb.text.measure(sub, &type_scale::CAPTION_10).0.ceil() + 8.0;
        let text_w = (avail - sub_w.min(avail * 0.65)).max(avail * 0.32);
        let lbl_shaped = wb.text.shape_line(lbl, &type_scale::LABEL_12, Some(text_w));
        assert!(
            !lbl_shaped.truncated,
            "TopBarAutoModeMenu label '{lbl}' truncated"
        );
        let sub_shaped = wb.text.shape_line(
            sub,
            &type_scale::CAPTION_10,
            Some((avail - text_w).max(0.0)),
        );
        assert!(
            !sub_shaped.truncated,
            "TopBarAutoModeMenu subtitle '{sub}' truncated"
        );
    }

    // Hover hint for topbar.auto_mode reflects menu interaction
    let _ = wb.frame(
        1440,
        900,
        1.0,
        1.0 / 60.0,
        &[InputEvent::PointerMove {
            pos: am_r.center(),
            time: 0.0,
        }],
    );
    let hint = wb
        .workspace
        .hover_hint
        .as_deref()
        .expect("auto_mode hover hint");
    assert!(
        hint.contains("单击打开菜单"),
        "expected menu hint, got {hint}"
    );

    // Selecting Latch does NOT overwrite tr.auto_source
    let latch_r = wb
        .hits
        .get(ID_MENU_ITEM_BASE.child(2))
        .expect("Latch item")
        .rect;
    let out_latch = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &click_at(latch_r.center()));
    assert!(out_latch
        .actions
        .contains(&V2Action::SetAutoWriteMode(topbar::TopBarAutoMode::Latch)));
    let after_sources: Vec<String> = wb.vm.tracks.iter().map(|t| t.auto_source.clone()).collect();
    assert_eq!(
        after_sources, orig_sources,
        "TopBarAutoModeMenu must not clobber track auto_source"
    );
    assert_eq!(
        topbar::TopBarAutoMode::from_vm(&wb.vm),
        topbar::TopBarAutoMode::Latch
    );

    let insp_am = wb
        .hits
        .get(inspector::ID_INSP_AUTO_MODE)
        .expect("insp auto_mode")
        .rect;
    let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &click_at(insp_am.center()));
    assert_eq!(wb.popover, ActivePopover::AutoModeMenu);
    let read_r = wb
        .hits
        .get(ID_MENU_ITEM_BASE.child(0))
        .expect("Read only item")
        .rect;
    let out_read = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &click_at(read_r.center()));
    assert!(out_read
        .actions
        .contains(&V2Action::SetAutoWriteMode(topbar::TopBarAutoMode::Read)));
    assert_eq!(
        topbar::TopBarAutoMode::from_vm(&wb.vm),
        topbar::TopBarAutoMode::Read
    );

    let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &click_at(insp_am.center()));
    let arm_r = wb
        .hits
        .get(ID_MENU_ITEM_BASE.child(1))
        .expect("Touch item")
        .rect;
    let out_arm = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &click_at(arm_r.center()));
    assert!(out_arm
        .actions
        .contains(&V2Action::SetAutoWriteMode(topbar::TopBarAutoMode::Touch)));
    assert_eq!(
        topbar::TopBarAutoMode::from_vm(&wb.vm),
        topbar::TopBarAutoMode::Touch
    );
}

#[test]
fn wave5_curated_backdrop_auto_and_curated_craft_reset() {
    use crate::dialogs_settings::{BackdropPresetKind, SettingsUiAction};
    use purloom_ui_core::{ControlCraft, CuratedThemeKind};

    let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
    let mut actions = Vec::new();

    // 1. Applying a curated theme clears any explicit craft_override so the curated craft takes effect.
    wb.apply_settings_ui_action(
        SettingsUiAction::SetControlCraft(Some(ControlCraft::Anodized)),
        &mut actions,
    );
    assert_eq!(wb.workspace.craft_override, Some(ControlCraft::Anodized));
    wb.apply_settings_ui_action(
        SettingsUiAction::ApplyCuratedTheme(CuratedThemeKind::LetterpressCotton),
        &mut actions,
    );
    assert_eq!(wb.workspace.craft_override, None);
    assert_eq!(wb.vm.settings.control_craft, None);
    assert_eq!(
        wb.workspace.active_craft().control_craft,
        ControlCraft::Letterpress
    );

    // 2. BackdropPresetKind::Auto restores a curated theme's declared backdrop (not DayPaper).
    wb.apply_settings_ui_action(
        SettingsUiAction::ApplyCuratedTheme(CuratedThemeKind::AnodizedAluminum),
        &mut actions,
    );
    assert_eq!(wb.workspace.active_craft().backdrop_variant, None);
    wb.apply_settings_ui_action(
        SettingsUiAction::SetBackdropPreset(BackdropPresetKind::GradientWave),
        &mut actions,
    );
    assert_eq!(wb.workspace.active_craft().backdrop_variant, Some(4));
    wb.apply_settings_ui_action(
        SettingsUiAction::SetBackdropPreset(BackdropPresetKind::Auto),
        &mut actions,
    );
    assert_eq!(wb.workspace.active_craft().backdrop_variant, None);

    // 3. Frost Glass restores GradientWave (Some(4)) after switching to Solid and back to Auto.
    wb.apply_settings_ui_action(
        SettingsUiAction::ApplyCuratedTheme(CuratedThemeKind::FrostGlass),
        &mut actions,
    );
    assert_eq!(wb.workspace.active_craft().backdrop_variant, Some(4));
    wb.apply_settings_ui_action(
        SettingsUiAction::SetBackdropPreset(BackdropPresetKind::Solid),
        &mut actions,
    );
    assert_eq!(wb.workspace.active_craft().backdrop_variant, None);
    wb.apply_settings_ui_action(
        SettingsUiAction::SetBackdropPreset(BackdropPresetKind::Auto),
        &mut actions,
    );
    assert_eq!(wb.workspace.active_craft().backdrop_variant, Some(4));
}

#[test]
fn inspector_lower_modules_scroll_toggle_collapse_and_reset_independently() {
    use purloom_ui_core::WidgetId;
    let mut vm = crate::snapshot::test_fixture_vm();
    vm.devices = (1..=32)
        .map(|i| {
            let mut device = vm.devices[0].clone();
            device.id = i;
            device
        })
        .collect();
    let mut wb = V2Workbench::bundled_for_tests(vm);
    wb.workspace.left_open = true;
    wb.workspace.left_width = 220.0;
    let frame = |wb: &mut V2Workbench, events: &[InputEvent]| {
        wb.frame(1440, 900, 1.0, 1.0 / 60.0, events);
    };
    let click = |wb: &mut V2Workbench, id: WidgetId| {
        let at = wb
            .hits
            .get(id)
            .expect("visible inspector control")
            .rect
            .center();
        frame(wb, &click_at(at));
    };
    frame(&mut wb, &[]);
    let upper = wb.hits.get(inspector::ID_INSP_QUANTIZE).unwrap().rect;
    let lower = WidgetId::named("inspector.lower");
    let at = wb.hits.get(lower).unwrap().rect.center();
    assert!(wb.hits.get(inspector::ID_INSP_AUTO_MODE).is_none());
    let scroll = |wb: &mut V2Workbench, dy| {
        frame(
            wb,
            &[InputEvent::Wheel {
                pos: at,
                delta: Point::new(0.0, dy),
                mods: Modifiers::default(),
            }],
        );
    };
    let first_y = wb.hits.get(inspector::ID_INSP_IO_OUT).unwrap().rect.y;
    scroll(&mut wb, -24.0);
    assert_eq!(
        wb.hits.get(inspector::ID_INSP_IO_OUT).unwrap().rect.y,
        first_y - 24.0
    );
    scroll(&mut wb, -1800.);
    assert_eq!(
        wb.hits.get(inspector::ID_INSP_QUANTIZE).unwrap().rect,
        upper
    );
    assert!(wb.hits.get(inspector::ID_INSP_AUTO_MODE).is_some());
    assert!(wb.hits.get(inspector::ID_INSP_IO_OUT).is_none());
    let automation = WidgetId::named("inspector.automation");
    click(&mut wb, automation);
    assert!(wb.hits.get(inspector::ID_INSP_AUTO_MODE).is_none());
    click(&mut wb, inspector::ID_TAB_TRACK);
    assert!(wb.hits.get(inspector::ID_INSP_QUANTIZE).is_none());
    assert!(wb.hits.get(inspector::ID_ADD_SEND).is_some());
    click(&mut wb, automation);
    assert!(wb.hits.get(inspector::ID_INSP_AUTO_MODE).is_some());
    click(&mut wb, WidgetId::named("inspector.collapse"));
    assert!(wb.hits.get(lower).is_none());
    assert!(wb.hits.get(inspector::ID_ADD_SEND).is_none());
    click(&mut wb, WidgetId::named("inspector.reset"));
    assert_eq!(
        wb.hits.get(inspector::ID_INSP_QUANTIZE).unwrap().rect,
        upper
    );
    assert!(wb.hits.get(inspector::ID_INSP_IO_OUT).is_some());
}

#[test]
fn right_sidebar_assistant_runs_local_queries_and_preserves_browser_state() {
    let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
    wb.workspace.right_open = true;
    wb.workspace.reduced_motion = true;
    wb.vm.browser_query = "rev".into();
    let frame =
        |wb: &mut V2Workbench, events: &[InputEvent]| wb.frame(1440, 840, 1.0, 1.0 / 60.0, events);
    let click = |wb: &mut V2Workbench, id| {
        frame(wb, &[]);
        let center = wb
            .hits
            .get(id)
            .expect("visible sidebar control")
            .rect
            .center();
        frame(wb, &click_at(center))
    };
    let assistant = sidebar::ID_TAB_ASSISTANT;
    click(&mut wb, assistant);
    click(&mut wb, sidebar::ID_ASSISTANT_INPUT);
    assert!(wb.hits.get(sidebar::ID_SEARCH).is_none());
    for key in [Key::Char('混'), Key::Space, Key::Delete, Key::Char('音')] {
        let result = frame(&mut wb, &key_ev(key, Modifiers::default()));
        assert!(result.actions.is_empty());
    }
    let result = frame(&mut wb, &key_ev(Key::Enter, Modifiers::default()));
    assert!(result
        .actions
        .contains(&V2Action::RunAssistantPrompt("混音".into())));
    click(&mut wb, sidebar::ID_TAB_PROJECT);
    frame(&mut wb, &[]);
    assert!(wb.hits.get(sidebar::ID_PROJ_SAVE).is_some());
    click(&mut wb, sidebar::ID_TAB_BROWSER);
    frame(&mut wb, &[]);
    assert!(wb.hits.get(sidebar::ID_SEARCH).is_some());
    assert_eq!(wb.vm.browser_query, "rev");
    click(&mut wb, assistant);
    assert_eq!(wb.vm.assistant_prompt, "混音");
    let result = click(&mut wb, sidebar::ID_ASSISTANT_QUICK.child(1));
    assert!(result
        .actions
        .contains(&V2Action::RunAssistantPrompt("和弦分析".into())));
}

#[test]
fn right_sidebar_assistant_controls_fit_and_open_full_result_at_narrow_width() {
    use purloom_ui_core::{RightTab, Sense};
    let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
    wb.workspace.right_open = true;
    wb.workspace.right_tab = RightTab::Assistant;
    wb.workspace.right_width = 200.0;
    wb.workspace.reduced_motion = true;
    wb.vm.assistant_response = "当前工程的延迟检查结果".repeat(10);
    wb.vm.assistant_prompt = "延迟检查".into();
    wb.frame(960, 600, 1.0, 1.0 / 60.0, &[]);
    let panel = crate::shell::compute_shell_regions_for_vm(
        Rect::new(0.0, 0.0, 960.0, 600.0),
        &wb.workspace,
        &wb.vm,
    )
    .right
    .unwrap();
    let expand = sidebar::ID_ASSISTANT_EXPAND;
    for id in [
        sidebar::ID_TAB_ASSISTANT,
        sidebar::ID_TAB_BROWSER,
        sidebar::ID_TAB_PROJECT,
        sidebar::ID_ASSISTANT_INPUT,
        sidebar::ID_ASSISTANT_CLEAR,
        sidebar::ID_ASSISTANT_SEND,
        sidebar::ID_ASSISTANT_QUICK.child(3),
        expand,
    ] {
        let r = wb.hits.get(id).unwrap().rect;
        assert!(
            r.x >= panel.x
                && r.right() <= panel.right()
                && r.y >= panel.y
                && r.bottom() <= panel.bottom()
        );
        assert_eq!(wb.hits.hit(r.center(), Sense::CLICK).unwrap().id, id);
    }
    let center = wb.hits.get(expand).unwrap().rect.center();
    wb.frame(960, 600, 1.0, 1.0 / 60.0, &click_at(center));
    assert!(wb.command_bar_open);
}

#[test]
fn dock_topbar_reopens_assistant_from_hidden_sidebar() {
    use purloom_ui_core::{RightTab, WidgetId};
    for width in [1280, 1440, 1920] {
        let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
        wb.workspace.right_open = false;
        wb.vm.browser_query = "bass".into();
        wb.frame(width, 720, 1., 0.016, &[]);
        let at = wb
            .hit_stack()
            .get(WidgetId::named("topbar.assistant"))
            .expect("assistant shortcut")
            .rect
            .center();
        wb.frame(width, 720, 1., 0.016, &click_at(at));
        assert!(wb.workspace.right_open);
        assert_eq!(wb.workspace.right_tab, RightTab::Assistant);
        assert!(wb.hit_stack().get(sidebar::ID_ASSISTANT_INPUT).is_some());
        assert_eq!(wb.vm.browser_query, "bass");
    }
}

#[test]
fn text_fields_own_edit_shortcuts_and_do_not_change_the_song() {
    for id in [
        sidebar::ID_SEARCH,
        sidebar::ID_ASSISTANT_INPUT,
        super::ID_COMMAND_BAR_INPUT,
    ] {
        let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
        if id == sidebar::ID_ASSISTANT_INPUT {
            wb.workspace.right_tab = purloom_ui_core::RightTab::Assistant;
        } else if id == super::ID_COMMAND_BAR_INPUT {
            wb.open_command_bar();
        }
        let frame =
            |wb: &mut V2Workbench, events: &[InputEvent]| wb.frame(1280, 720, 1., 0.016, events);
        frame(&mut wb, &[]);
        let pos = wb.hit_stack().get(id).unwrap().rect.center();
        frame(&mut wb, &click_at(pos));
        assert!(wb.text_input_active());
        assert_ne!(wb.vm.selected_clip_id, 0);
        let mode = wb.vm.view_mode;
        for (key, mods) in [
            (
                Key::Delete,
                Modifiers {
                    ctrl: true,
                    ..Default::default()
                },
            ),
            (
                Key::Delete,
                Modifiers {
                    alt: true,
                    ..Default::default()
                },
            ),
            (
                Key::Char('z'),
                Modifiers {
                    meta: true,
                    ..Default::default()
                },
            ),
            (
                Key::Char('z'),
                Modifiers {
                    ctrl: true,
                    ..Default::default()
                },
            ),
            (
                Key::Enter,
                Modifiers {
                    shift: true,
                    ..Default::default()
                },
            ),
        ] {
            let out = frame(&mut wb, &key_ev(key, mods));
            assert!(
                out.actions.is_empty(),
                "{id:?} {key:?} {mods:?}: {:?}",
                out.actions
            );
            assert_eq!(wb.vm.view_mode, mode);
        }
    }
}

#[test]
fn middle_click_never_resets_the_inspector_or_erases_input() {
    let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
    wb.workspace.inspector_sections[0] = false;
    wb.workspace.right_tab = purloom_ui_core::RightTab::Assistant;
    wb.vm.assistant_prompt = "混音".into();
    wb.frame(1280, 720, 1., 0.016, &[]);
    for id in [
        purloom_ui_core::WidgetId::named("inspector.reset"),
        sidebar::ID_ASSISTANT_CLEAR,
    ] {
        let pos = wb.hit_stack().get(id).unwrap().rect.center();
        let button = PointerButton::Middle;
        let events = [
            InputEvent::PointerDown {
                pos,
                button,
                mods: Modifiers::default(),
                time: 0.1,
            },
            InputEvent::PointerUp {
                pos,
                button,
                time: 0.12,
            },
        ];
        let out = wb.frame(1280, 720, 1., 0.016, &events);
        assert!(out.actions.is_empty(), "{:?}", out.actions);
        assert!(!wb.workspace.inspector_sections[0]);
        assert_eq!(wb.vm.assistant_prompt, "混音");
    }
}

#[test]
fn compact_desk_keeps_eight_bars_editable_with_both_sidebars_open() {
    let vm = crate::snapshot::test_fixture_vm();
    let ws = purloom_ui_core::Workspace::default();
    let layout = |width| {
        crate::shell::compute_shell_regions_for_vm(Rect::new(0.0, 0.0, width, 600.0), &ws, &vm)
    };
    let small = layout(960.0);
    assert!(small.left.unwrap().width >= purloom_ui_core::workspace::LEFT_WIDTH.0);
    assert!(small.right.unwrap().width >= purloom_ui_core::workspace::RIGHT_WIDTH.0);
    let timeline = arranger::layout_arranger(small.center, &vm).timeline_rect;
    assert!(timeline.width >= 8.0 * 30.0, "{timeline:?}");
    let full = layout(1280.0);
    assert_eq!(full.left.unwrap().width, ws.left_width);
    assert_eq!(full.right.unwrap().width, ws.right_width);
}

#[test]
fn browser_chinese_headings_support_search_by_localized_and_canonical_names() {
    let mut vm = crate::snapshot::test_fixture_vm();
    vm.browser_category = BrowserCategory::Devices;
    let layout = sidebar::layout_sidebar(Rect::new(0., 0., 240., 520.), &vm);
    assert!(layout.section_headers[0].0.starts_with("乐器"));
    for query in ["乐器", "Instruments"] {
        vm.browser_query = query.into();
        assert!(filtered_browser_items(&vm)
            .iter()
            .any(|item| item.name == "Poly Synth"));
    }
}

#[test]
fn foreground_dialog_never_edits_the_song_through_a_keyboard_shortcut() {
    for which in 0..3 {
        let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
        match which {
            0 => wb.open_crash_recovery("草稿"),
            1 => wb.open_plugin_scan("扫描中"),
            _ => wb.open_preferences(0),
        }
        assert_ne!(wb.vm.selected_clip_id, 0);
        wb.frame(1280, 720, 1.0, 0.016, &[]);
        let before = wb.vm.view_mode;
        for (key, ctrl) in [
            (Key::Delete, false),
            (Key::Space, false),
            (Key::Char('z'), true),
            (Key::Char('2'), false),
            (Key::Char('s'), true),
        ] {
            let out = wb.frame(
                1280,
                720,
                1.0,
                0.016,
                &key_ev(
                    key,
                    Modifiers {
                        ctrl,
                        ..Default::default()
                    },
                ),
            );
            assert!(
                out.actions.is_empty(),
                "dialog {which}, {key:?}: {:?}",
                out.actions
            );
            assert_eq!(wb.vm.view_mode, before);
            assert!(wb.active_dialog.is_some());
        }
        let dismissed = [Key::Escape, Key::Delete].map(|key| InputEvent::Key {
            key,
            mods: Modifiers::default(),
        });
        let out = wb.frame(1280, 720, 1., 0.016, &dismissed);
        assert!(
            out.actions.is_empty(),
            "dismissal leaked: {:?}",
            out.actions
        );
        assert!(wb.active_dialog.is_none());
        let out = wb.frame(
            1280,
            720,
            1.0,
            0.016,
            &key_ev(Key::Space, Modifiers::default()),
        );
        assert!(out.actions.contains(&V2Action::TogglePlay));
    }
}

#[test]
fn command_bar_focus_cycles_locally_and_send_never_edits_the_song() {
    let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
    wb.vm.assistant_prompt = "和弦分析".to_owned();
    wb.open_command_bar();
    let frame = |wb: &mut V2Workbench, key, shift| {
        wb.frame(
            1280,
            720,
            1.,
            0.016,
            &key_ev(
                key,
                Modifiers {
                    shift,
                    ..Default::default()
                },
            ),
        )
    };
    frame(&mut wb, Key::Tab, false);
    assert_eq!(wb.input.focus(), Some(super::ID_COMMAND_BAR_SEND));
    let out = frame(&mut wb, Key::Delete, false);
    assert!(
        out.actions.is_empty(),
        "Send stole Delete: {:?}",
        out.actions
    );
    for key in [Key::Enter, Key::Space] {
        let out = frame(&mut wb, key, false);
        assert_eq!(
            out.actions,
            vec![V2Action::RunAssistantPrompt("和弦分析".to_owned())]
        );
    }
    frame(&mut wb, Key::Tab, false);
    assert_eq!(wb.input.focus(), Some(super::ID_COMMAND_BAR_INPUT));
    frame(&mut wb, Key::Tab, true);
    assert_eq!(wb.input.focus(), Some(super::ID_COMMAND_BAR_SEND));
    assert!(frame(&mut wb, Key::Enter, true).actions.is_empty());
    for shift in [false, true] {
        let save = key_ev(
            Key::Char('s'),
            Modifiers {
                ctrl: true,
                shift,
                ..Default::default()
            },
        );
        let expected = if shift {
            V2Action::SaveAs { folder: None }
        } else {
            V2Action::Save
        };
        assert_eq!(
            wb.frame(1280, 720, 1., 0.016, &save).actions,
            vec![expected]
        );
    }
    let dismissed = [Key::Escape, Key::Delete].map(|key| InputEvent::Key {
        key,
        mods: Modifiers::default(),
    });
    let out = wb.frame(1280, 720, 1., 0.016, &dismissed);
    assert!(
        out.actions.is_empty(),
        "dismissal leaked: {:?}",
        out.actions
    );
    assert!(!wb.command_bar_open);
    assert_eq!(wb.input.focus(), None);
    let out = frame(&mut wb, Key::Space, false);
    assert!(out.actions.contains(&V2Action::TogglePlay));
}

#[test]
fn command_bar_captures_input_arriving_with_the_open_shortcut() {
    let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
    wb.frame(1280, 720, 1., 0.016, &[]);
    let before = wb.vm.view_mode;
    let events = [
        Key::F1,
        Key::Char('2'),
        Key::Delete,
        Key::Char('调'),
        Key::Enter,
    ]
    .map(|key| InputEvent::Key {
        key,
        mods: Modifiers::default(),
    });
    let out = wb.frame(1280, 720, 1., 0.016, &events);
    assert!(wb.command_bar_open);
    assert_eq!(
        out.actions,
        vec![V2Action::RunAssistantPrompt("调".to_owned())]
    );
    assert_eq!(wb.vm.view_mode, before);
    assert_eq!(wb.vm.assistant_prompt, "调");
}

#[test]
fn tide_footer_cpu_changes_visible_glyphs_without_invalidating_the_idle_arranger() {
    use purloom_gfx::{rasterize, Command};
    use purloom_ui_core::TextAlign;

    for (width, height) in [(1440, 900), (960, 600), (800, 600), (640, 480)] {
        let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
        wb.workspace.reduced_motion = true;
        wb.set_theme(ThemeId::Tide);
        wb.workspace.ambient_mode = AmbientMode::Static;
        wb.vm.settings.output = crate::dialogs_settings::CurrentOutputVm {
            state: crate::dialogs_settings::OutputStateVm::Running,
            sample_rate: Some(48_000),
            buffer_frames: Some(256),
        };
        let _ = wb.frame(width, height, 1.0, 1.0 / 60.0, &[]);
        let win = Rect::new(0.0, 0.0, width as f32, height as f32);
        let regions = super::compute_shell_regions_for_vm(win, &wb.workspace, &wb.vm);
        let layout = footer::layout_footer(regions.footer, false);
        let compact = layout.cpu_badge.is_empty();
        let badge = if compact {
            layout.rate_badge
        } else {
            layout.cpu_badge
        };
        let pal = wb.workspace.active_palette();
        let [mut low, mut high] = [19.0, 88.0].map(|pct| {
            wb.vm.cpu_pct = pct;
            wb.vm.audio_summary.cpu_pct = pct;
            wb.frame(width, height, 1.0, 1.0 / 60.0, &[])
        });
        assert_eq!(
            hash_scene(&low.frame.base),
            hash_scene(&high.frame.base),
            "CPU changed static scene at {width}px"
        );
        let masks = |commands: &[Command]| {
            commands
                .iter()
                .filter_map(|cmd| match cmd {
                    Command::Mask { mask, color, .. }
                        if color.a > 0.0 && badge.contains(cmd.bounds(1.0)?.center()) =>
                    {
                        Some(mask.clone())
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let [quiet, busy] = [(&mut low, "19%", pal.run), (&mut high, "88%", pal.record)].map(|(out, label, color)| {
            let commands = out.frame.overlay.to_commands(out.playhead_color);
            let mut expected = Vec::new();
            wb.text.draw_label(label, if compact {&type_scale::MONO_10_5} else {&footer::LIVE_DIGITS}, badge, TextAlign::Start, pal.sub, &mut expected);
            let expected = masks(&expected);
            assert_eq!(expected.len(), 3);
            assert!(masks(&commands).starts_with(&expected), "{width}px missing {label}");
            if !compact {
                assert!(commands.iter().any(|c| matches!(c, Command::Circle { center, color: c, .. } if badge.contains(*center) && *c == color)), "{width}px status color at {label}");
            }
            let image = rasterize(&out.frame.flatten(out.playhead_color)).unwrap();
            out.frame.overlay_occluders.push(badge.inflate(1.0));
            (image, hash_scene(&out.frame.flatten(out.playhead_color)))
        });
        let left = badge.x as u32 + if compact { 22 } else { 13 };
        assert!(
            (badge.y as u32..badge.bottom() as u32)
                .any(|y| (left..badge.right() as u32)
                    .any(|x| quiet.0.pixel(x, y) != busy.0.pixel(x, y))),
            "{width}px visible digits must change"
        );
        assert_eq!(quiet.1, busy.1, "{width}px CPU painted over an occluder");
    }
}

#[test]
fn tide_footer_cpu_meter_keeps_its_tracks_static_and_shows_clipping_only_in_the_overlay() {
    use purloom_gfx::Command;
    let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
    wb.workspace.reduced_motion = true;
    wb.set_theme(ThemeId::Tide);
    wb.workspace.ambient_mode = AmbientMode::Static;
    let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);
    let win = Rect::new(0.0, 0.0, 1440.0, 900.0);
    let regions = super::compute_shell_regions_for_vm(win, &wb.workspace, &wb.vm);
    let meter = footer::layout_footer(regions.footer, false).master_meter;
    assert!(!meter.is_empty());
    wb.vm.master_peak_hold_l = 0.0;
    wb.vm.master_peak_hold_r = 0.0;
    wb.vm.master_clip_l = false;
    wb.vm.master_clip_r = false;
    let quiet = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);
    wb.vm.master_peak_hold_l = 1.0;
    wb.vm.master_clip_l = true;
    let clipped = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);
    assert_eq!(
        hash_scene(&quiet.frame.base),
        hash_scene(&clipped.frame.base)
    );
    let hot = wb.workspace.active_palette().record;
    let red = |c: &Command| matches!(c, Command::Rect { rect, color, .. } if *color == hot && meter.contains(rect.center()));
    assert!(!quiet
        .frame
        .overlay
        .to_commands(quiet.playhead_color)
        .iter()
        .any(red));
    let cmds = clipped.frame.overlay.to_commands(clipped.playhead_color);
    assert_eq!(cmds.iter().filter(|c| red(c)).count(), 2);
    assert_eq!(
        quiet.frame.overlay.drag_ghosts,
        clipped.frame.overlay.drag_ghosts
    );
}

#[test]
fn tide_scene_takes_the_paint_buffer_without_changing_pixels() {
    use purloom_gfx::{rasterize, Scene};

    let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
    wb.workspace.reduced_motion = true;
    wb.set_theme(ThemeId::Tide);
    let out = wb.frame_physical(1001, 751, 1.25, 1.0 / 60.0, &[]);
    let base = &out.frame.base;
    let mut cmds = base.commands().to_vec();
    let tail = cmds.pop().unwrap();
    assert!(!cmds.is_empty());
    let start = cmds.as_ptr();
    let mut batch = Scene::from_commands(
        base.width(),
        base.height(),
        base.scale(),
        base.background(),
        cmds,
    );
    assert_eq!(batch.commands().as_ptr(), start);
    batch.extend([tail]);

    let mut pushed =
        Scene::with_scale(base.width(), base.height(), base.scale(), base.background());
    for cmd in base.commands() {
        pushed.push(cmd.clone());
    }
    assert_eq!(batch, pushed);
    assert!(rasterize(&batch)
        .unwrap()
        .pixels_equal(&rasterize(&pushed).unwrap()));
}

#[test]
fn studio_controls_keep_the_project_and_transport_visible() {
    for width in [960, 1024, 1080, 1160, 1280, 1380, 1440, 1920] {
        let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
        wb.vm.project_title = "钢琴与弦乐的第四个版本 · Winter Session".repeat(4);
        wb.frame(width, 600, 1., 0.016, &[]);
        let layout = topbar::layout_topbar(Rect::new(0., 0., width as f32, TOPBAR_H));
        assert!(layout.title.width >= 48., "project lost at {width}");
        assert!(
            layout.lcd_well.x - layout.record.right() <= 10.,
            "transport separated at {width}"
        );
        let play = wb.hit_stack().get(topbar::ID_PLAY).unwrap().rect;
        for id in [
            footer::ID_TOGGLE_LEFT,
            footer::ID_TOGGLE_BOTTOM,
            footer::ID_TOGGLE_RIGHT,
        ] {
            let panel = wb.hit_stack().get(id).unwrap().rect;
            assert!(panel.y < TOPBAR_H && panel.width >= 24. && panel.height >= 24.);
            wb.vm.playhead_tick = 123456789.;
            wb.vm.project_title = "A".into();
            wb.frame(width, 600, 1., 0.016, &click_at(panel.center()));
            assert_eq!(wb.hit_stack().get(topbar::ID_PLAY).unwrap().rect, play);
        }
        assert!(wb.hit_stack().get(topbar::ID_EXPORT).is_none());
        wb.frame(width, 600, 1., 0.016, &click_at(layout.menu.center()));
        assert!(wb.hit_stack().get(topbar::ID_EXPORT).is_some());
        let edit = wb
            .hit_stack()
            .get(footer::ID_TOGGLE_LAYOUT_EDIT)
            .unwrap()
            .rect;
        let before = wb.workspace.layout_edit_mode;
        wb.frame(width, 600, 1., 0.016, &click_at(edit.center()));
        assert_ne!(before, wb.workspace.layout_edit_mode);
        assert_eq!(wb.popover, ActivePopover::None);
    }
}

#[test]
fn quick_controls_keep_distinct_targets_and_one_active_view() {
    let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
    for width in [960, 1280, 1440, 1920] {
        wb.frame(width, 720, 1., 0.016, &[]);
        for (id, mode) in [
            (footer::ID_VIEW_MIX, ViewMode::Mix),
            (footer::ID_VIEW_EDIT, ViewMode::Edit),
            (footer::ID_TOGGLE_COMP, ViewMode::Comp),
            (footer::ID_VIEW_ARRANGE, ViewMode::Arrange),
        ] {
            let before = wb.hit_stack().get(topbar::ID_PLAY).unwrap().rect;
            let r = wb.hit_stack().get(id).unwrap().rect;
            wb.frame(width, 720, 1., 0.016, &click_at(r.center()));
            assert_eq!(wb.vm.view_mode, mode);
            assert_eq!(wb.hit_stack().get(id).unwrap().rect, r);
            assert_eq!(before, wb.hit_stack().get(topbar::ID_PLAY).unwrap().rect);
        }
        for id in [
            arranger::ID_TOOL_PTR,
            arranger::ID_TOOL_DRAW,
            arranger::ID_SNAP_TOGGLE,
            arranger::ID_GRID_CYCLE,
            arranger::ID_ZOOM_OUT,
            arranger::ID_ZOOM_IN,
        ] {
            let r = wb.hit_stack().get(id).unwrap().rect;
            assert!(r.width >= 24. && r.height >= 24., "{id:?}: {r:?}");
        }
    }
}

#[test]
fn chain_gap_dismisses_stale_menu_when_track_project_or_neighbor_changes() {
    for change in 0..3 {
        let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
        wb.workspace.bottom_open = true;
        wb.workspace.bottom_tab = BottomTab::Devices;
        wb.frame(1920, 1080, 1., 0.016, &[]);
        let slot = device_dock::ID_DEV_CHAIN_INSERT_BASE.child(1);
        let pos = wb.hit_stack().get(slot).unwrap().rect.center();
        wb.frame(1920, 1080, 1., 0.016, &click_at(pos));
        let item = ID_MENU_ITEM_BASE.child(4);
        assert!(wb.hit_stack().get(item).is_some());
        match change {
            0 => wb.vm.selected_track_id += 1,
            1 => {
                wb.vm.devices.remove(0);
            }
            _ => wb.vm.audio_edge_scope.0 += 1,
        }
        let out = wb.frame(1920, 1080, 1., 0.016, &[]);
        assert!(out.actions.is_empty());
        assert!(wb.hit_stack().get(item).is_none());
        assert_eq!(wb.popover, ActivePopover::None);
        assert!(wb.active_toast().is_some());
    }
}

#[test]
fn chain_gap_keyboard_confirmation_and_cancel_return_to_the_gap() {
    let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
    wb.workspace.bottom_open = true;
    wb.workspace.bottom_tab = BottomTab::Devices;
    wb.frame(1440, 900, 1., 0.016, &[]);
    let gap = device_dock::ID_DEV_CHAIN_INSERT_BASE.child(1);
    wb.input.set_focus(Some(gap), &mut Vec::new());
    for key in [Key::Enter, Key::Escape, Key::Enter, Key::Down, Key::Enter] {
        let out = wb.frame(1440, 900, 1., 0.016, &key_ev(key, Modifiers::default()));
        if key == Key::Escape {
            assert_eq!(wb.focused_widget(), Some(gap));
        }
        if key == Key::Down {
            assert_eq!(wb.focused_widget(), Some(ID_MENU_ITEM_BASE.child(1)));
        }
        if !out.actions.is_empty() {
            assert!(
                matches!(&out.actions[..],[V2Action::InsertDeviceAt {kind,..}] if kind=="purloom.wavetable-synth")
            );
            return;
        }
    }
    panic!("Enter did not insert the selected menu item");
}

#[test]
fn device_peek_navigates_in_place_and_restores_the_mixer_focus() {
    use purloom_ui_core::WidgetId;
    let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
    wb.workspace.reduced_motion = true;
    wb.workspace.bottom_tab = BottomTab::Mixer;
    wb.workspace.bottom_open = true;
    wb.frame(1440, 900, 1., 0.016, &[]);
    let source = footer::ID_VIEW_MIX;
    wb.input.set_focus(Some(source), &mut Vec::new());
    let start = wb.vm.devices[0].id;
    let next = wb.vm.devices[1].id;
    let pid = wb.open_peek_with_anchor(PeekTarget::Device(start), Rect::ZERO);
    wb.frame(1440, 900, 1., 0.016, &[]);
    for (id, dest) in [("peek.next", next), ("peek.previous", start)] {
        let button = wb
            .hit_stack()
            .get(WidgetId::named(id).child(pid))
            .expect("device navigation")
            .rect;
        wb.frame(1440, 900, 1., 0.016, &click_at(button.center()));
        assert_eq!(wb.workspace.peeks.len(), 1);
        assert_eq!(wb.workspace.peeks[0].target, PeekTarget::Device(dest));
        assert_eq!(wb.workspace.bottom_tab, BottomTab::Mixer);
    }
    wb.frame(
        1440,
        900,
        1.,
        0.016,
        &key_ev(Key::Escape, Modifiers::default()),
    );
    assert!(wb.workspace.peeks.is_empty());
    assert_eq!(wb.focused_widget(), Some(source));
    assert_eq!(wb.workspace.bottom_tab, BottomTab::Mixer);
}

#[test]
fn device_peek_never_substitutes_a_different_device_and_blocks_busy_backgrounds() {
    let vm = crate::snapshot::test_fixture_vm();
    let area = Rect::new(0., 0., 480., 330.);
    let missing = purloom_ui_core::PeekState::new(4, PeekTarget::Device(u64::MAX), [0.; 4]);
    assert!(crate::peek::layout_peek(&missing, area, &vm)
        .knobs
        .is_empty());
    let peek = purloom_ui_core::PeekState::new(5, PeekTarget::Device(vm.devices[0].id), [0.; 4]);
    let layout = crate::peek::layout_peek(&peek, area, &vm);
    for (theme, minimum) in [(ThemeId::Day, 0.94), (ThemeId::Night, 0.95)] {
        let craft = purloom_ui_core::ThemeCraft::for_theme(theme);
        let mut text = TextEngine::bundled_only();
        let mut cmds = Vec::new();
        let mut ctx = purloom_widgets::PaintCtx::new(theme, &craft, &mut text, &mut cmds);
        crate::peek::paint_peek(
            &mut ctx,
            &layout,
            &peek,
            &vm,
            &purloom_ui_core::InputState::new(),
        );
        assert!(cmds.iter().any(|cmd|matches!(cmd,purloom_gfx::Command::RoundedRect{rect,fill,..} if *rect==layout.rect && fill.a>=minimum)));
    }
}

#[test]
fn readable_transport_has_three_glazed_keys_and_space_for_the_meter() {
    for w in 960..=1920 {
        let l = topbar::layout_topbar(Rect::new(0., 0., w as f32, TOPBAR_H));
        for r in [l.stop, l.play, l.record] {
            assert!(r.width >= 36. && r.height >= 36., "{w}: {r:?}");
        }
        assert!(l.lcd_well.height >= 44. && l.pos_field.width >= 88.);
        if w >= 1280 {
            assert!(l.bpm_field.width >= 164., "{w}: {:?}", l.bpm_field);
            assert!(l.play.width >= 50.);
        }
    }
}

#[test]
fn readable_mixer_keeps_full_gain_and_peak_labels_clear_of_the_buttons() {
    let vm = crate::snapshot::test_fixture_vm();
    let mut text = TextEngine::new();
    for h in [114., 128., 154., 178., 203., 218., 264., 394.] {
        for w in [392., 465., 824.] {
            let layout = mixer::layout_mixer(Rect::new(0., 0., w, h), &vm);
            for st in &layout.strips {
                let size = if h < 140. { 12. } else { 14. };
                for sample in ["-59.4 dB", "+6.0 dB", "0.0 dB", "-∞ dB"] {
                    let style = type_scale::READOUT_11.with_size(size).with_weight(600);
                    assert!(
                        !text
                            .shape_line(sample, &style, Some(st.db_rect.width - 4.))
                            .truncated,
                        "{w}x{h} {sample}: {:?}",
                        st.db_rect
                    );
                }
                assert!(st.db_rect.height >= size + 3.);
                assert!(st.pk_rect.bottom() <= st.mute_rect.y);
                if h >= 140. {
                    assert!(st.stacked_readout && st.pk_rect.width >= 80.);
                }
            }
        }
    }
}

#[test]
fn readable_track_gain_adjusts_in_both_directions_and_has_fine_keyboard_steps() {
    for (dx, dy) in [(12., 0.), (0., -12.)] {
        let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
        wb.vm.tracks[1].gain_db = -12.;
        let tid = wb.vm.tracks[1].id;
        let id = arranger::ID_GAIN_BASE.child(tid);
        wb.frame(960, 600, 1., 0.016, &[]);
        let r = wb.hits.get(id).unwrap().rect;
        assert!(r.width >= 84. && r.height >= 24., "{r:?}");
        let p = r.center();
        wb.frame(
            960,
            600,
            1.,
            0.016,
            &drag_events(p, Point::new(p.x + dx, p.y + dy)),
        );
        let after = wb.vm.tracks[1].gain_db;
        assert!((-11.5..=-8.).contains(&after), "{dx} {dy}: {after}");
        wb.input.set_focus(Some(id), &mut Vec::new());
        let out = wb.frame(
            960,
            600,
            1.,
            0.016,
            &[InputEvent::Key {
                key: Key::Down,
                mods: Modifiers {
                    shift: true,
                    ..Default::default()
                },
            }],
        );
        assert!(out.actions.iter().any(|a|matches!(a,V2Action::SetTrackGainDb{track_id,db,phase:ControlPhase::End} if *track_id==tid && (*db-after+0.1).abs()<0.001)),"{:?}",out.actions);
    }
}

#[test]
fn long_project_title_is_readable_from_the_menu_without_losing_the_last_action() {
    let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
    wb.vm.project_title = "钢琴与弦乐 · 秋冬专辑 · Winter Session · 第四版 2026 ".repeat(4);
    wb.frame(960, 600, 1., 0.016, &[]);
    let layout = topbar::layout_topbar(Rect::new(0., 0., 960., TOPBAR_H));
    let r = layout.title;
    wb.frame(960, 600, 1., 0.016, &click_at(r.center()));
    assert_eq!(wb.popover, ActivePopover::FileMenu);
    let first = wb.hits.get(ID_MENU_ITEM_BASE.child(0)).unwrap().rect;
    let last = wb.hits.get(footer::ID_TOGGLE_LAYOUT_EDIT).unwrap().rect;
    let name = wb.text.shape_wrapped(
        &wb.vm.project_title,
        &type_scale::LABEL_13.with_weight(600),
        first.width - 16.,
    );
    assert!(!name.truncated && name.height >= 32.);
    assert!(first.y >= layout.menu.bottom() + name.height);
    assert!(last.bottom() < 600.);
}
