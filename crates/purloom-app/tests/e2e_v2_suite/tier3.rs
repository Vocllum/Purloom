//! Tier 3 — Pairwise Cross-Feature Combination Tests.
//!
//! Exercises multi-surface & cross-feature interactions end-to-end across Arrange, Mix, Edit,
//! Comp, Topbar, Inspector, Device Dock, Sidebar, Peek, Themes, Accessibility, and CLI.

use std::collections::HashSet;
use std::fs;
use std::time::Duration;

use purloom_app::QueuedV2Dialogs;
use purloom_core::{Addr, ClipId, DeviceId, ParamKey, Tick, TrackId};
use purloom_features::{
    arranger, comping, device_dock, footer, inspector, mixer, peek, piano_roll, sidebar, topbar,
    BrowserCategory, ClipKindVm, ControlPhase, CrossfadeCurve, ExprLaneKind, V2Action, ViewMode,
};
use purloom_gfx::Point;
use purloom_ui_core::{type_scale, BottomTab, Modifiers, PeekTarget, Side, ThemeId, WidgetId};

use crate::harness::{
    assert_selection_bar_complete, backdrop_variant_and_time, cjk_text_engine,
    compute_color_picker_rects, count_blur_layers, popover_item_center, purloom_exe,
    run_purloom_cli, write_test_wav, BarSelection, SilentE2eApp, TempDir,
};

#[test]
fn t3_p01_search_insert_device_select_dock_adjust_knob_verify_studio() {
    let mut app = SilentE2eApp::new();
    let keys_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Keys")
        .unwrap()
        .id;
    app.dispatch(&[V2Action::SelectTrack(keys_id)]);

    app.click_widget(sidebar::ID_SEARCH);
    app.type_text("Delay");
    let delay_item = app
        .vm()
        .browser_items
        .iter()
        .find(|i| i.name == "Delay")
        .expect("Delay browser item")
        .id;
    app.dblclick_widget(sidebar::ID_ITEM_BASE.child(delay_item));

    let delay_dev = app
        .vm()
        .devices
        .iter()
        .find(|d| d.name.contains("Delay"))
        .expect("Delay inserted")
        .clone();
    for _ in 0..30 {
        app.tick_dt(0.1);
    }
    app.click_widget(device_dock::ID_DEV_CARD_BASE.child(delay_dev.id));
    assert_eq!(app.vm().selected_device_id, delay_dev.id);

    let p0 = delay_dev.params[0].clone();
    let addr = Addr {
        device: DeviceId(delay_dev.id),
        key: ParamKey::new(&p0.key).unwrap(),
    };
    let before = app.studio().device_param_value(&addr).unwrap();
    let dy = if p0.value > 0.5 { 45.0 } else { -45.0 };
    app.drag_widget(device_dock::ID_DEV_PARAM_BASE.child(p0.id), 0.0, dy);
    let after = app.studio().device_param_value(&addr).unwrap();
    assert!(
        (after - before).abs() > 1e-3,
        "knob drag must mutate Studio param"
    );
}

#[test]
fn t3_p02_add_track_add_clip_split_undo_redo_verify_studio() {
    let mut app = SilentE2eApp::new();
    let tracks0 = app.vm().tracks.len();
    let add_r = app.require_hit(arranger::ID_ADD_TRACK);
    app.click_point(add_r.center());
    // AddTrackMenu item 0 = MIDI / Instrument track
    let midi_item = popover_item_center(add_r, 168.0, 4, Side::Below, 0, app.win_rect());
    app.click_point(midi_item);
    assert_eq!(app.vm().tracks.len(), tracks0 + 1);

    // Select an existing MIDI clip on Keys and split -> undo -> redo
    let keys_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Keys")
        .unwrap()
        .id;
    let keys_clip = app
        .vm()
        .clips
        .iter()
        .find(|c| c.track_id == keys_id)
        .unwrap()
        .clone();
    let nc_before = app.studio().project().note_clips().len();
    app.click_widget(arranger::ID_CLIP_BASE.child(keys_clip.id));
    app.dispatch(&[V2Action::SetPlayheadTick(
        keys_clip.start_tick + keys_clip.length_ticks * 0.5,
    )]);
    app.click_widget(arranger::ID_SPLIT);
    assert_eq!(app.studio().project().note_clips().len(), nc_before + 1);

    app.click_widget(topbar::ID_UNDO);
    assert_eq!(app.studio().project().note_clips().len(), nc_before);
    app.click_widget(topbar::ID_REDO);
    assert_eq!(app.studio().project().note_clips().len(), nc_before + 1);
}

#[test]
fn t3_p03_arrange_dblclick_clip_opens_dock_clip_tab_and_renders_editor() {
    let mut app = SilentE2eApp::new();
    let keys_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Keys")
        .unwrap()
        .id;
    app.dispatch(&[V2Action::SelectTrack(keys_id)]);
    let clip_id = app.vm().selected_clip_id;
    let dev0 = app.vm().devices[0].id;
    app.dblclick_widget(arranger::ID_CLIP_BASE.child(clip_id));
    assert!(app.workbench().workspace.bottom_open);
    assert_eq!(app.workbench().workspace.bottom_tab, BottomTab::Clip);
    assert!(
        app.hit_stack()
            .get(device_dock::ID_DEV_CARD_BASE.child(dev0))
            .is_none(),
        "Clip dock tab must paint Clip editor rather than Device cards"
    );
}

#[test]
fn t3_p04_arrange_shift_click_clip_opens_peek_promote_to_edit() {
    check_clip_docking(ClipKindVm::Midi, ViewMode::Edit);
}

#[test]
fn t3_p04_audio_peek_preserves_the_clip_through_docking_and_full_edit() {
    check_clip_docking(ClipKindVm::Audio, ViewMode::Comp);
}

fn check_clip_docking(kind: ClipKindVm, editor: ViewMode) {
    let mut app = SilentE2eApp::new();
    let clip = app.vm().clips.iter().find(|c| c.kind == kind).unwrap();
    let (cid, tid) = (clip.id, clip.track_id);
    app.click_widget_mods(
        arranger::ID_CLIP_BASE.child(cid),
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
    );
    assert_eq!(app.workbench().workspace.peeks.len(), 1);
    let pid = app.workbench().workspace.peeks[0].id;
    app.click_widget(peek::ID_PEEK_PROMOTE_BASE.child(pid));
    assert!(app.workbench().workspace.peeks.is_empty());
    assert_eq!(app.vm().view_mode, ViewMode::Arrange);
    assert!(app.workbench().workspace.bottom_open);
    assert_eq!(app.workbench().workspace.bottom_tab, BottomTab::Clip);
    assert_eq!(
        (app.vm().selected_clip_id, app.vm().selected_track_id),
        (cid, tid)
    );
    app.click_widget(device_dock::ID_CLIP_DOCK_OPEN_EDIT);
    assert_eq!(app.vm().view_mode, editor);
    assert_eq!(
        (app.vm().selected_clip_id, app.vm().selected_track_id),
        (cid, tid)
    );
}

#[test]
fn t3_p05_edit_draw_note_move_velocity_undo_switch_to_arrange() {
    let mut app = SilentE2eApp::new();
    let keys_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Keys")
        .unwrap()
        .id;
    app.dispatch(&[V2Action::SelectTrack(keys_id)]);
    app.click_widget(footer::ID_VIEW_EDIT);
    let cid = app.vm().selected_clip_id;
    let notes0 = app.vm().midi_notes.len();

    app.click_widget(piano_roll::ID_PR_DRAW);
    let pr_l = piano_roll::layout_piano_roll(app.shell_regions().center, app.vm());
    let grid = pr_l.grid_rect;
    let pt = [0.2_f32, 0.4, 0.6, 0.8]
        .into_iter()
        .flat_map(|fx| {
            [0.2_f32, 0.35, 0.5, 0.65, 0.8]
                .into_iter()
                .map(move |fy| Point::new(grid.x + grid.width * fx, grid.y + grid.height * fy))
        })
        .find(|&cand| !pr_l.note_rects.iter().any(|&(_, nr)| nr.contains(cand)))
        .expect("empty grid spot for drawing note");
    app.drag_from_to(pt, Point::new(pt.x + 24.0, pt.y), Modifiers::default());
    assert_eq!(app.vm().midi_notes.len(), notes0 + 1);

    let nid = app.vm().midi_notes.last().unwrap().id;
    let stem = app.require_hit(piano_roll::ID_PR_EXPR_STEM_BASE.child(nid));
    app.drag_from_to(
        Point::new(stem.center().x, stem.y + 8.0),
        Point::new(stem.center().x, stem.bottom() - 8.0),
        Modifiers::default(),
    );
    app.click_widget(topbar::ID_UNDO); // undo velocity
    app.click_widget(topbar::ID_UNDO); // undo add note
    assert_eq!(
        app.studio()
            .project()
            .note_clip(ClipId(cid))
            .unwrap()
            .notes()
            .len(),
        notes0
    );

    app.click_widget(footer::ID_VIEW_ARRANGE);
    assert_eq!(app.vm().view_mode, ViewMode::Arrange);
}

#[test]
fn t3_p06_edit_switch_mpe_lane_drag_stem_verify_inspector_readout() {
    let mut app = SilentE2eApp::new();
    let keys_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Keys")
        .unwrap()
        .id;
    app.dispatch(&[V2Action::SelectTrack(keys_id)]);
    app.click_widget(footer::ID_VIEW_EDIT);
    let note0 = app.vm().midi_notes[0].clone();

    // Pressure lane = index 5
    app.click_widget(piano_roll::ID_PR_EXPR_BASE.child(5));
    assert_eq!(app.vm().expr_lane, ExprLaneKind::Pressure);
    let stem = app.require_hit(piano_roll::ID_PR_EXPR_STEM_BASE.child(note0.id));
    app.drag_from_to(
        stem.center(),
        Point::new(stem.center().x, stem.y + 6.0),
        Modifiers::default(),
    );
    let note1 = app
        .vm()
        .midi_notes
        .iter()
        .find(|n| n.id == note0.id)
        .unwrap();
    assert_eq!(note1.velocity, note0.velocity);
    assert!(!note1.mpe_curve.is_empty());
}

#[test]
fn t3_p07_mix_fader_drag_plus_playback_meters_update() {
    let mut app = SilentE2eApp::new();
    app.click_widget(footer::ID_VIEW_MIX);
    let drums_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Drums")
        .unwrap()
        .id;
    let init_db = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.id == drums_id)
        .unwrap()
        .gain_db;
    app.drag_widget(mixer::ID_MIX_FADER_BASE.child(drums_id), 0.0, 24.0);
    let new_db = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.id == drums_id)
        .unwrap()
        .gain_db;
    assert!((new_db - init_db).abs() > 0.5);

    app.dispatch(&[V2Action::ToggleLoop, V2Action::TogglePlay]);
    let ok = app.pump_until(Duration::from_secs(3), |a| {
        a.vm().tracks.iter().any(|t| t.meter_l > 0.0) && a.vm().true_peak_db > -60.0
    });
    assert!(ok);
    app.dispatch(&[V2Action::Stop]);
}

#[test]
fn t3_p08_comp_swipe_range_commit_flatten_verify_arrange_clip() {
    let tmp = TempDir::new("t3_p08");
    let wav = tmp.child("takes.wav");
    write_test_wav(&wav, 330.0, 0.4, 12.0);
    let mut dialogs = QueuedV2Dialogs::default();
    dialogs.queue_audio_files(vec![wav]);
    let mut app = SilentE2eApp::new_with_dialogs(dialogs);
    let kick_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Kick Audio")
        .unwrap()
        .id;
    let before_assets: HashSet<_> = app.studio().project().assets().keys().copied().collect();
    app.dispatch(&[
        V2Action::SelectTrack(kick_id),
        V2Action::ImportAudio { files: vec![] },
    ]);
    assert!(app.pump_until(Duration::from_secs(3), |a| {
        a.studio()
            .project()
            .assets()
            .keys()
            .any(|id| !before_assets.contains(id))
    }));
    let asset_id = *app
        .studio()
        .project()
        .assets()
        .keys()
        .find(|id| !before_assets.contains(id))
        .expect("newly imported asset");
    let bar = app.studio().bar_ticks();
    app.studio_mut()
        .split_recording_into_take_lanes(
            TrackId(kick_id),
            asset_id,
            Tick(0),
            Tick(bar * 2),
            bar * 6,
        )
        .unwrap();
    app.app_mut().poll_and_sync(0.0);
    app.click_widget(footer::ID_TOGGLE_COMP);

    let lane0 = app.vm().comp_takes[0].id;
    let lane_r = app.require_hit(comping::ID_COMP_TAKE_BASE.child(lane0));
    app.drag_from_to(
        Point::new(lane_r.x + 12.0, lane_r.center().y),
        Point::new(lane_r.x + lane_r.width * 0.4, lane_r.center().y),
        Modifiers::default(),
    );
    assert!(!app.vm().comp_takes[0].active_ranges.is_empty());
    app.click_widget(comping::ID_COMP_FLATTEN);
    assert!(app.studio().take_lanes(TrackId(kick_id)).is_empty());
    app.click_widget(footer::ID_VIEW_ARRANGE);
    assert!(app.vm().clips.iter().any(|c| c.track_id == kick_id));
}

#[test]
fn t3_p09_comp_xfade_badge_peek_switch_curve_verify_zoom_sheet() {
    let mut app = SilentE2eApp::new();
    app.click_widget(footer::ID_TOGGLE_COMP);
    app.click_widget(comping::ID_COMP_XFADE_BADGE);
    assert!(app
        .workbench()
        .workspace
        .peeks
        .iter()
        .any(|p| matches!(p.target, PeekTarget::Crossfade(_))));
    app.click_widget(peek::ID_XFADE_CURVE_LIN);
    assert_eq!(app.vm().comp_curve, CrossfadeCurve::Linear);
    app.click_widget(peek::ID_XFADE_ZERO);
    assert!(!app.vm().comp_zero_cross);
}

#[test]
fn t3_p10_theme_switch_night_plus_peek_plus_file_menu_opaque_over_glass() {
    let mut app = SilentE2eApp::new();
    app.click_widget(topbar::ID_LAYOUT_PRESET); // Day -> Night
    assert_eq!(app.workbench().workspace.theme, ThemeId::Night);
    app.workbench_mut().open_context_peek();
    app.tick();
    let pid = app.workbench().workspace.peeks[0].id;
    app.click_widget(peek::ID_PEEK_PIN_BASE.child(pid));
    assert_eq!(app.workbench().workspace.peeks.len(), 1);
    assert!(app.workbench().workspace.peeks[0].pinned);

    let blur_peek = count_blur_layers(&app.tick().frame.frame);
    assert_eq!(blur_peek, 1);

    app.click_widget(topbar::ID_MENU);
    let step = app.tick();
    assert_eq!(
        app.workbench().workspace.peeks.len(),
        1,
        "Pinned Peek must remain open simultaneously while FileMenu is open"
    );
    let blur_menu = count_blur_layers(&step.frame.frame);
    assert_eq!(
        blur_menu, 1,
        "FileMenu over active Night Peek must use opaque_over_glass (zero extra Backdrop::Blur)"
    );
}

#[test]
fn t3_p11_tide_theme_plus_reduced_motion_plus_playback_overlay() {
    let mut app = SilentE2eApp::new();
    app.workbench_mut().set_theme(ThemeId::Tide);
    let mut val = serde_json::to_value(&app.workbench().workspace).unwrap();
    val.as_object_mut()
        .unwrap()
        .insert("reduced_motion".to_owned(), serde_json::json!(true));
    app.workbench_mut().workspace = serde_json::from_value(val).unwrap();
    let s0 = app.tick();
    app.dispatch(&[V2Action::SetPlayheadTick(1920.0)]);
    let s1 = app.tick_dt(0.5);
    assert_eq!(
        backdrop_variant_and_time(&s0.frame.frame),
        backdrop_variant_and_time(&s1.frame.frame)
    );
    assert!(s1.frame.frame.overlay.playheads[0].x > s0.frame.frame.overlay.playheads[0].x);
}

#[test]
fn t3_p12_color_picker_apply_to_track_syncs_arrange_mixer_inspector() {
    let mut app = SilentE2eApp::new();
    let tid = app.vm().selected_track_id;
    let init_hue = app.vm().tracks.iter().find(|t| t.id == tid).unwrap().hue;
    app.click_widget(inspector::ID_CLIP_SWATCH);
    let sw_r = app.require_hit(inspector::ID_CLIP_SWATCH);
    let (_, swatches, apply_track, _) = compute_color_picker_rects(sw_r, app.win_rect());
    if !app.vm().color_apply_to_track {
        app.click_point(apply_track.center());
    }
    assert!(app.vm().color_apply_to_track);
    app.click_point(swatches[7].center());
    let after_hue = app.vm().tracks.iter().find(|t| t.id == tid).unwrap().hue;
    assert_ne!(after_hue, init_hue);
    assert!(app
        .vm()
        .clips
        .iter()
        .filter(|c| c.track_id == tid)
        .all(|c| c.hue == after_hue));
    assert!(app.studio().is_dirty());
}

#[test]
fn t3_p13_inspector_track_tab_plus_add_send_plus_mixer_send_knob() {
    let mut app = SilentE2eApp::new();
    app.click_widget(inspector::ID_TAB_TRACK);
    let sends0 = app.vm().sends.len();
    app.click_widget(inspector::ID_ADD_SEND);
    assert!(app.vm().sends.len() > sends0);
    app.click_widget(footer::ID_VIEW_MIX);
    let tid = app.vm().selected_track_id;
    assert!(app.hit_rect(mixer::ID_MIX_FX_BASE.child(tid)).is_some());
}

#[test]
fn t3_p14_browser_presets_vs_samples_vs_files_insert_and_inspect() {
    let mut app = SilentE2eApp::new();
    let keys_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Keys")
        .unwrap()
        .id;
    app.dispatch(&[V2Action::SelectTrack(keys_id)]);

    app.click_widget(sidebar::ID_CAT_BASE.child(0)); // Devices
    assert_eq!(app.vm().browser_category, BrowserCategory::Devices);
    let d_items: Vec<String> = app
        .vm()
        .browser_items
        .iter()
        .map(|i| i.entry_key.clone())
        .collect();

    app.click_widget(sidebar::ID_CAT_BASE.child(1)); // Presets
    assert_eq!(app.vm().browser_category, BrowserCategory::Presets);
    let p_items: Vec<String> = app
        .vm()
        .browser_items
        .iter()
        .map(|i| i.entry_key.clone())
        .collect();
    assert_ne!(
        p_items, d_items,
        "Presets browser category must expose distinct DevicePreset items instead of mirroring Devices"
    );
    let p0_id = app.vm().browser_items.first().expect("preset item").id;
    let devs_before = app.vm().devices.len();
    app.dblclick_widget(sidebar::ID_ITEM_BASE.child(p0_id));
    assert!(
        app.vm().devices.len() > devs_before || app.studio().edits() > 0,
        "double-clicking a Preset item must insert/load preset in Studio"
    );

    let kick_id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Kick Audio")
        .unwrap()
        .id;
    app.dispatch(&[V2Action::SelectTrack(kick_id)]);
    app.click_widget(sidebar::ID_CAT_BASE.child(2)); // Samples
    assert_eq!(app.vm().browser_category, BrowserCategory::Samples);
    let s_items: Vec<String> = app
        .vm()
        .browser_items
        .iter()
        .map(|i| i.entry_key.clone())
        .collect();
    let s0_id = app.vm().browser_items.first().expect("sample item").id;
    let clips_before = app.studio().project().clips().len();
    app.dblclick_widget(sidebar::ID_ITEM_BASE.child(s0_id));
    assert!(
        app.studio().project().clips().len() > clips_before,
        "double-clicking a Sample item must insert an audio clip in Studio"
    );

    app.click_widget(sidebar::ID_CAT_BASE.child(4)); // Files
    assert_eq!(app.vm().browser_category, BrowserCategory::Files);
    let f_items: Vec<String> = app
        .vm()
        .browser_items
        .iter()
        .map(|i| i.entry_key.clone())
        .collect();
    assert_ne!(
        s_items, f_items,
        "Samples and Files browser categories must expose distinct item lists"
    );
}

#[test]
fn t3_p15_topbar_groove_metronome_auto_arm_save_reopen_roundtrip() {
    let tmp = TempDir::new("t3_p15");
    let proj_dir = tmp.child("proj");
    {
        let mut app = SilentE2eApp::new_in(proj_dir.clone(), None);
        app.click_widget(topbar::ID_METRONOME);
        app.click_widget(topbar::ID_AUTOMATION);
        app.drag_widget(topbar::ID_GROOVE, 0.0, -25.0);
        assert!(app.vm().metronome && app.vm().automation_arm && app.vm().groove_pct > 0);
        app.dispatch(&[V2Action::Save]);
        assert!(app.pump_until(Duration::from_secs(3), |a| !a.vm().is_dirty));
    }
    let reopened = SilentE2eApp::open_folder(&proj_dir).expect("reopen");
    assert!(reopened.vm().metronome && reopened.vm().automation_arm);
    assert!(reopened.vm().groove_pct > 0);
}

#[test]
fn t3_p16_1280px_logical_all_4_views_panel_resizes_zero_truncation() {
    let mut app = SilentE2eApp::new();
    app.set_viewport(1280, 720, 1.5);
    let l0 = app.workbench().workspace.left_width;
    let r0 = app.workbench().workspace.right_width;
    let b0 = app.workbench().workspace.bottom_height;

    app.drag_widget(WidgetId::named("shell.split.left"), 24.0, 0.0);
    app.drag_widget(WidgetId::named("shell.split.right"), -24.0, 0.0);
    app.drag_widget(WidgetId::named("shell.split.bottom"), 0.0, -24.0);
    assert!(app.workbench().workspace.left_width > l0);
    assert!(app.workbench().workspace.right_width > r0);
    assert!(app.workbench().workspace.bottom_height > b0);

    let mut te = cjk_text_engine();
    for mode in [
        ViewMode::Arrange,
        ViewMode::Mix,
        ViewMode::Edit,
        ViewMode::Comp,
    ] {
        app.workbench_mut().set_view_mode(mode);
        let step = app.tick();
        assert!(!step.frame.frame.base.commands().is_empty());
        let r = app.shell_regions();
        let top_l = topbar::layout_topbar(r.topbar);
        assert!(
            !te.shape_line(
                "Meadow ⌄",
                &type_scale::LABEL_12,
                Some(top_l.preset_btn.width - 8.0)
            )
            .truncated,
            "preset_btn truncated in {mode:?}"
        );
        match mode {
            ViewMode::Arrange => {
                for selection in BarSelection::ALL {
                    assert_selection_bar_complete(
                        &mut app,
                        selection,
                        "1280x720@1.5 after splitter resize",
                    );
                }
            }
            ViewMode::Mix => {
                let dock_l = device_dock::layout_dock(
                    r.bottom.unwrap(),
                    app.vm(),
                    &app.workbench().workspace,
                );
                let lr = dock_l.mixer.unwrap().loudness_rect;
                let target_w = te.measure("目标 -14", &type_scale::CAPTION_10).0;
                assert!(
                    lr.width - 31.0 >= target_w + 6.0,
                    "Mix loudness_rect too tight after resize"
                );
            }
            ViewMode::Edit => {
                let pr_l = piano_roll::layout_piano_roll(r.center, app.vm());
                for (lbl, rect) in [
                    ("选择", pr_l.tool_rects[0]),
                    ("绘制", pr_l.tool_rects[1]),
                    ("切片", pr_l.tool_rects[2]),
                ] {
                    assert!(
                        !te.shape_line(lbl, &type_scale::CAPTION_10, Some(rect.width - 4.0))
                            .truncated,
                        "piano roll tool '{lbl}' truncated"
                    );
                }
            }
            ViewMode::Comp => {
                let cl = comping::layout_comping(r.center, app.vm());
                assert!(cl.flatten_btn.right() <= cl.new_clip_btn.x + 0.01);
                assert!(cl.new_clip_btn.right() <= cl.lower_sheet.right());
            }
        }
    }
}

#[test]
fn t3_p17_playback_with_peek_open_overlay_playhead_and_meters() {
    let mut app = SilentE2eApp::new();
    let clip_id = app.vm().clips[0].id;
    app.dispatch(&[
        V2Action::OpenClipPeek(clip_id),
        V2Action::ToggleLoop,
        V2Action::TogglePlay,
    ]);
    assert!(app.pump_until(Duration::from_secs(3), |a| {
        a.vm().tracks.iter().any(|t| t.meter_l > 0.0)
    }));
    let step = app.tick();
    assert_eq!(step.frame.frame.overlay.playheads.len(), 1);
    app.dispatch(&[V2Action::Stop]);
}

#[test]
fn t3_p18_starter_edit_mix_save_close_reopen_cli_export_all() {
    let tmp = TempDir::new("t3_p18");
    let proj_dir = tmp.child("proj");
    let wav_out = tmp.child("mix.wav");
    let mid_out = tmp.child("mix.mid");
    let daw_out = tmp.child("mix.dawproject");

    {
        let mut app = SilentE2eApp::new_in(proj_dir.clone(), None);
        app.dispatch(&[V2Action::SetBpm {
            bpm: 124.0,
            phase: ControlPhase::End,
        }]);
        app.click_widget(footer::ID_VIEW_MIX);
        let tid = app.vm().tracks[0].id;
        app.drag_widget(mixer::ID_MIX_FADER_BASE.child(tid), 0.0, 18.0);
        app.dispatch(&[V2Action::Save]);
        assert!(app.pump_until(Duration::from_secs(3), |a| !a.vm().is_dirty));
    }

    let pfile = proj_dir.join("project.purloom");
    let exe = purloom_exe();
    assert_eq!(
        run_purloom_cli(
            &exe,
            &["inspect", pfile.to_str().unwrap(), "--json", "--compile"],
            &[],
        )
        .status
        .code(),
        Some(0)
    );
    assert_eq!(
        run_purloom_cli(
            &exe,
            &["export", pfile.to_str().unwrap(), wav_out.to_str().unwrap()],
            &[],
        )
        .status
        .code(),
        Some(0)
    );
    assert_eq!(
        run_purloom_cli(
            &exe,
            &[
                "export-midi",
                pfile.to_str().unwrap(),
                mid_out.to_str().unwrap()
            ],
            &[],
        )
        .status
        .code(),
        Some(0)
    );
    assert_eq!(
        run_purloom_cli(
            &exe,
            &[
                "export-dawproject",
                pfile.to_str().unwrap(),
                daw_out.to_str().unwrap()
            ],
            &[],
        )
        .status
        .code(),
        Some(0)
    );
    assert!(fs::metadata(&wav_out).unwrap().len() > 44);
    assert!(fs::metadata(&mid_out).unwrap().len() > 14);
    assert!(fs::metadata(&daw_out).unwrap().len() > 64);
}

#[test]
fn arrange_track_name_edit_is_local_until_commit_and_undoes_once() {
    use purloom_ui_core::Key;
    let dir = TempDir::new("track-title");
    let song = dir.child("song");
    let mut app = SilentE2eApp::new_in(song.clone(), None);
    let id = app
        .vm()
        .tracks
        .iter()
        .find(|t| t.name == "Keys")
        .unwrap()
        .id;
    let header = arranger::ID_TRACK_BASE.child(id);
    let name = |app: &SilentE2eApp| {
        app.studio()
            .project()
            .track(TrackId(id))
            .unwrap()
            .name
            .clone()
    };
    let before = app.studio().revision();
    app.dblclick_widget(header);
    app.type_text("主旋律");
    app.press_key(Key::Space, Modifiers::default());
    app.type_text("A");
    assert_eq!(name(&app), "Keys");
    assert_eq!(app.studio().revision(), before);
    app.press_key(Key::Enter, Modifiers::default());
    assert_eq!(name(&app), "主旋律 A");
    assert_eq!(
        app.vm().tracks.iter().find(|t| t.id == id).unwrap().name,
        "主旋律 A"
    );
    app.dblclick_widget(header);
    app.press_key(Key::Delete, Modifiers::default());
    app.type_text("discard");
    app.press_key(Key::Escape, Modifiers::default());
    assert_eq!(name(&app), "主旋律 A");
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(name(&app), "Keys");
    app.dispatch(&[V2Action::Redo]);
    assert_eq!(name(&app), "主旋律 A");
    app.dispatch(&[V2Action::Save]);
    assert!(app.pump_until(Duration::from_secs(3), |a| !a.vm().is_dirty));
    drop(app);
    let reopened = SilentE2eApp::open_folder(&song).unwrap();
    assert_eq!(name(&reopened), "主旋律 A");
}

#[test]
fn returning_from_mix_keeps_clip_playhead_and_short_loop_even_at_960() {
    for (width, height) in [(960, 600), (1280, 720), (1920, 1080)] {
        for kind in [ClipKindVm::Midi, ClipKindVm::Audio] {
            let mut app = SilentE2eApp::new();
            app.set_viewport(width, height, 1.0);
            let clip = app.vm().clips.iter().find(|c| c.kind == kind).unwrap();
            let (cid, tid) = (clip.id, clip.track_id);
            app.dispatch(&[
                V2Action::SelectTrack(tid),
                V2Action::SelectClip(cid),
                V2Action::SetPlayheadTick(1020.),
                V2Action::LoopSelectedRange {
                    start_tick: 960.,
                    end_tick: 1200.,
                },
            ]);
            let edits = app.studio().edits();
            for (button, view) in [
                (footer::ID_VIEW_MIX, ViewMode::Mix),
                (footer::ID_VIEW_ARRANGE, ViewMode::Arrange),
            ] {
                app.click_widget(button);
                assert_eq!(app.vm().view_mode, view);
                assert_eq!(
                    (app.vm().selected_track_id, app.vm().selected_clip_id),
                    (tid, cid)
                );
                assert_eq!(app.studio().playhead_tick(), Tick(1020));
                assert!(app.vm().loop_enabled);
                assert_eq!(
                    (app.vm().loop_start_tick, app.vm().loop_end_tick),
                    (960., 1200.)
                );
                assert_eq!(app.studio().edits(), edits);
            }
        }
    }
}
