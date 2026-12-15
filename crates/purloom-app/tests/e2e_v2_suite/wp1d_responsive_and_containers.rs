use std::collections::BTreeSet;

use purloom_features::{
    arranger, device_dock, selection_bar, snapshot::CONTAINER_UNITY_GAIN_NORM, ClipKindVm, V2Action,
};
use purloom_gfx::{Color, Point, Rect};
use purloom_ui_core::{
    InputEvent, Key, Modifiers, PointerButton, TextEngine, WidgetId, WorkspaceMsg,
};
use purloom_widgets::{draw_icon, Icon};

use crate::harness::SilentE2eApp;

const ID_MENU_ITEM_BASE: WidgetId = WidgetId::named("shell.popover.item");

fn select_midi_clip(app: &mut SilentE2eApp) -> u64 {
    let clip = app
        .vm()
        .clips
        .iter()
        .find(|c| c.kind == ClipKindVm::Midi)
        .cloned()
        .expect("starter midi clip");
    app.workbench_mut().arranger_range = None;
    app.dispatch(&[
        V2Action::SelectTrack(clip.track_id),
        V2Action::SelectClip(clip.id),
    ]);
    app.tick();
    clip.id
}

fn select_audio_clip(app: &mut SilentE2eApp) -> u64 {
    let clip = app
        .vm()
        .clips
        .iter()
        .find(|c| c.kind == ClipKindVm::Audio)
        .cloned()
        .expect("starter audio clip");
    app.workbench_mut().arranger_range = None;
    app.dispatch(&[
        V2Action::SelectTrack(clip.track_id),
        V2Action::SelectClip(clip.id),
    ]);
    app.tick();
    clip.id
}

fn select_multi_clips(app: &mut SilentE2eApp) -> Vec<u64> {
    let ids: Vec<u64> = app.vm().clips.iter().take(2).map(|c| c.id).collect();
    assert!(ids.len() >= 2, "starter project needs at least 2 clips");
    app.workbench_mut().arranger_range = None;
    app.workbench_mut().vm.selected_clip_id = ids[0];
    app.workbench_mut().vm.selected_clip_ids = ids.clone();
    app.tick();
    ids
}

fn select_range(app: &mut SilentE2eApp) {
    let tid = app.vm().selected_track_id;
    let bar = app.vm().bar_ticks();
    app.workbench_mut().arranger_range = Some((tid, 0.0, bar * 2.0));
    app.tick();
}

fn current_selection_bar(app: &SilentE2eApp) -> Option<selection_bar::SelectionBarLayout> {
    let regions = app.shell_regions();
    let arr = arranger::layout_arranger(regions.center, app.vm());
    let mut te = TextEngine::bundled_only();
    selection_bar::layout_selection_bar_measured(
        &arr,
        app.vm(),
        app.workbench().arranger_range,
        Some(&app.workbench().workspace.pinned_actions),
        &mut te,
    )
}

#[test]
fn t12_more_button_appears_only_when_a_key_is_collapsed() {
    let mut app = SilentE2eApp::new();
    for mode in ["midi", "audio", "multi", "range"] {
        match mode {
            "midi" => {
                select_midi_clip(&mut app);
            }
            "audio" => {
                select_audio_clip(&mut app);
            }
            "multi" => {
                select_multi_clips(&mut app);
            }
            "range" => select_range(&mut app),
            _ => unreachable!(),
        }

        app.set_viewport(1920, 1080, 1.0);
        let wide = current_selection_bar(&app).expect("bar at 1920");
        assert!(
            wide.folded.is_empty() && wide.more_button_rect().is_none(),
            "{mode} at 1920 must not show overflow button"
        );
        assert!(
            wide.customize_button_rect().is_some(),
            "{mode} at 1920 must keep customize outside"
        );
        assert!(wide.inline_in_toolbar);

        app.set_viewport(960, 600, 1.0);
        let narrow = current_selection_bar(&app).expect("bar must stay visible at 960x600");
        assert!(
            !narrow.folded.is_empty() && narrow.more_button_rect().is_some(),
            "{mode} at 960x600 must show overflow button"
        );
        assert!(
            narrow.customize_button_rect().is_some(),
            "{mode} at 960x600 must keep customize outside"
        );
        assert!(
            narrow.inline_in_toolbar,
            "{mode} at 960x600 must remain anchored inside toolbar"
        );
        let arr = arranger::layout_arranger(app.shell_regions().center, app.vm());
        assert!(
            !narrow.rect.intersects(arr.ruler_rect),
            "{mode} at 960x600 must never overlap ruler"
        );
        for btn in &narrow.buttons {
            assert!(
                btn.rect.width >= 22.0 && btn.rect.height >= 22.0,
                "{mode}: button {} hit target too small: {:?}",
                btn.label,
                btn.rect
            );
            assert!(
                btn.rect.x >= arr.toolbar.x && btn.rect.right() <= arr.toolbar.right(),
                "{mode}: button {} escaped toolbar bounds",
                btn.label
            );
        }
    }
}

#[test]
fn t13_more_popup_opens_toggles_and_closes() {
    let mut app = SilentE2eApp::new();
    app.set_viewport(960, 600, 1.0);
    select_midi_clip(&mut app);

    let more_r = app
        .hit_rect(selection_bar::ID_SELBAR_MORE)
        .expect("more button at 960x600");
    app.click_point(more_r.center());
    assert!(
        app.workbench().is_selection_bar_more_open(),
        "clicking more button opens popover"
    );

    // Clicking the more button again toggles it closed.
    app.click_point(more_r.center());
    assert!(
        !app.workbench().is_selection_bar_more_open(),
        "clicking more button again closes popover"
    );

    // Open again, click outside blank area -> closes.
    app.click_point(more_r.center());
    assert!(app.workbench().is_selection_bar_more_open());
    let arr = arranger::layout_arranger(app.shell_regions().center, app.vm());
    let menu = app.require_hit(WidgetId::named("shell.popover.bg"));
    let outside = Point::new(arr.ruler_rect.right() - 8.0, arr.ruler_rect.center().y);
    assert!(arr.ruler_rect.contains(outside) && !menu.contains(outside));
    app.click_point(outside);
    assert!(
        !app.workbench().is_selection_bar_more_open(),
        "clicking outside closes popover"
    );

    // Open again, click a folded item ("复制") -> executes action & closes, undoable in 1 step!
    select_midi_clip(&mut app);
    let clips_before = app.vm().clips.len();
    let more_r = app
        .hit_rect(selection_bar::ID_SELBAR_MORE)
        .expect("more button");
    app.click_point(more_r.center());
    assert!(app.workbench().is_selection_bar_more_open());
    let sb = current_selection_bar(&app).unwrap();
    let dup_idx = sb
        .folded
        .iter()
        .position(|f| f.id == arranger::ID_DUP)
        .expect("duplicate folded at 960x600");
    let row_r = app
        .hit_rect(ID_MENU_ITEM_BASE.child(dup_idx as u64))
        .expect("folded duplicate row hit rect");
    app.click_point(row_r.center());
    assert!(
        !app.workbench().is_selection_bar_more_open(),
        "clicking folded action closes popover"
    );
    assert_eq!(
        app.vm().clips.len(),
        clips_before + 1,
        "folded duplicate row must execute the exact same action"
    );
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(
        app.vm().clips.len(),
        clips_before,
        "folded duplicate action must undo in 1 step"
    );
}

#[test]
fn t14_more_popup_closes_when_the_selection_or_the_width_changes() {
    let mut app = SilentE2eApp::new();
    app.set_viewport(960, 600, 1.0);
    select_midi_clip(&mut app);

    let more_r = app
        .hit_rect(selection_bar::ID_SELBAR_MORE)
        .expect("more button");
    app.click_point(more_r.center());
    assert!(app.workbench().is_selection_bar_more_open());

    // Selection change closes popover automatically.
    select_audio_clip(&mut app);
    assert!(
        !app.workbench().is_selection_bar_more_open(),
        "changing selected clip must close the more popover"
    );

    // Open again, widen viewport -> closes popover automatically.
    let more_r = app
        .hit_rect(selection_bar::ID_SELBAR_MORE)
        .expect("more button");
    app.click_point(more_r.center());
    assert!(app.workbench().is_selection_bar_more_open());
    app.set_viewport(1120, 720, 1.0);
    assert!(
        !app.workbench().is_selection_bar_more_open(),
        "changing window width must close the more popover"
    );
}

#[test]
fn t15_more_popup_rows_keep_the_bar_order_and_range_uses_unified_split_label() {
    let mut app = SilentE2eApp::new();
    app.set_viewport(960, 600, 1.0);
    select_midi_clip(&mut app);
    let midi_sb = current_selection_bar(&app).unwrap();
    let expected_midi = ["编辑", "分割", "复制", "量化", "+12", "并轨", "删除"];
    let folded_labels: Vec<&str> = midi_sb.folded.iter().map(|f| f.label).collect();
    let mut prev_pos = None;
    for lbl in &folded_labels {
        let pos = expected_midi
            .iter()
            .position(|e| e == lbl)
            .expect("folded label in bar spec");
        if let Some(p) = prev_pos {
            assert!(
                pos > p,
                "folded rows must preserve original bar order: {folded_labels:?}"
            );
        }
        prev_pos = Some(pos);
    }

    select_range(&mut app);
    let range_sb = current_selection_bar(&app).unwrap();
    let all_range_labels: Vec<&str> = range_sb
        .buttons
        .iter()
        .map(|b| b.label)
        .chain(range_sb.folded.iter().map(|f| f.label))
        .collect();
    assert!(
        all_range_labels.contains(&"分割"),
        "range bar must use unified label '分割': {all_range_labels:?}"
    );
    assert!(
        !all_range_labels.contains(&"切分"),
        "range bar must not use tool label '切分': {all_range_labels:?}"
    );
}

#[test]
fn t16_pinned_keys_decide_what_folds() {
    let mut app = SilentE2eApp::new();
    app.set_viewport(960, 600, 1.0);
    app.workbench_mut()
        .workspace
        .update(WorkspaceMsg::SetPinnedActions(vec![
            "split".to_owned(),
            "duplicate".to_owned(),
        ]));
    select_midi_clip(&mut app);
    let sb = current_selection_bar(&app).unwrap();
    let all_ids: BTreeSet<_> = sb
        .buttons
        .iter()
        .map(|b| b.id)
        .chain(sb.folded.iter().map(|f| f.id))
        .collect();
    assert!(all_ids.contains(&arranger::ID_SPLIT));
    assert!(all_ids.contains(&arranger::ID_DUP));
    assert!(all_ids.contains(&selection_bar::ID_SELBAR_CUSTOMIZE));
    assert!(
        !all_ids.contains(&arranger::ID_QUANTIZE),
        "unpinned quantize must appear neither on bar nor in more popover"
    );
    assert!(
        !all_ids.contains(&arranger::ID_BOUNCE),
        "unpinned bounce must appear neither on bar nor in more popover"
    );
}

#[test]
fn t17_layout_does_not_depend_on_how_the_width_was_reached_and_is_monotonic() {
    let mut app = SilentE2eApp::new();
    select_midi_clip(&mut app);

    let layout_at = |app: &mut SilentE2eApp, w: u32, h: u32| -> selection_bar::SelectionBarLayout {
        app.set_viewport(w, h, 1.0);
        current_selection_bar(app).expect("bar visible")
    };

    let first_1920 = layout_at(&mut app, 1920, 1080);
    let _at_960 = layout_at(&mut app, 960, 600);
    let second_1920 = layout_at(&mut app, 1920, 1080);
    let rects_a: Vec<Rect> = first_1920.buttons.iter().map(|b| b.rect).collect();
    let rects_b: Vec<Rect> = second_1920.buttons.iter().map(|b| b.rect).collect();
    assert_eq!(
        rects_a, rects_b,
        "1920 -> 960 -> 1920 must produce pixel-identical button rects"
    );

    let mut prev_visible = 0usize;
    let mut prev_tier = selection_bar::SelectionBarTier::IconOnly;
    let mut saw_first = false;
    let mut te = TextEngine::bundled_only();
    for w in 960..=1920 {
        let regions = purloom_features::compute_shell_regions_for_vm(
            Rect::new(0.0, 0.0, w as f32, 720.0),
            &app.workbench().workspace,
            app.vm(),
        );
        let arr = arranger::layout_arranger(regions.center, app.vm());
        let sb = selection_bar::layout_selection_bar_measured(
            &arr,
            app.vm(),
            None,
            Some(&app.workbench().workspace.pinned_actions),
            &mut te,
        )
        .expect("bar visible across 960..=1920");
        let vis = sb.visible_action_count();
        if saw_first {
            assert!(
                vis >= prev_visible,
                "width {w}: visible count regressed from {prev_visible} to {vis}"
            );
            assert!(
                vis - prev_visible <= 1,
                "width {w}: visible count jumped by more than 1 ({prev_visible} -> {vis})"
            );
            assert!(
                sb.tier >= prev_tier,
                "width {w}: display tier regressed from {prev_tier:?} to {:?}",
                sb.tier
            );
        }
        let sb2 = selection_bar::layout_selection_bar_measured(
            &arr,
            app.vm(),
            None,
            Some(&app.workbench().workspace.pinned_actions),
            &mut te,
        )
        .unwrap();
        assert_eq!(
            sb.buttons.iter().map(|b| b.rect).collect::<Vec<_>>(),
            sb2.buttons.iter().map(|b| b.rect).collect::<Vec<_>>(),
            "width {w}: consecutive frames jittered"
        );
        prev_visible = vis;
        prev_tier = sb.tier;
        saw_first = true;
    }
}

#[test]
fn t18_dock_header_lanes_toggle_icon_has_hint_and_restores_prior_height() {
    let mut app = SilentE2eApp::new();
    app.set_viewport(960, 600, 1.0);
    app.workbench_mut().workspace.bottom_open = true;
    app.workbench_mut().workspace.bottom_tab = purloom_ui_core::BottomTab::Devices;
    app.workbench_mut()
        .workspace
        .update(WorkspaceMsg::ResizeBottom(220.0));
    app.tick();

    let btn_r = app
        .hit_rect(device_dock::ID_DOCK_LANES_TOGGLE)
        .expect("lanes toggle icon button must exist at 960x600");
    assert!(
        (btn_r.width - 28.0).abs() <= 0.5,
        "narrow dock lanes toggle must collapse to 28px icon, got {}",
        btn_r.width
    );

    app.tick_events(&[InputEvent::PointerMove {
        pos: btn_r.center(),
        time: 0.10,
    }]);
    let hint = app
        .workbench()
        .workspace
        .hover_hint
        .clone()
        .unwrap_or_default();
    assert!(
        hint.contains("展开并行 · 单击 展开或收起设备栏的第二条通路"),
        "unexpected narrow lanes toggle hint: {hint:?}"
    );

    // Click expands to 412.0; clicking again restores prior custom height 220.0 (P-V6-01)!
    app.click_point(btn_r.center());
    assert!(
        (app.workbench().workspace.bottom_height - 412.0).abs() < 0.5,
        "expanding lanes toggle must set bottom_height to 412.0"
    );
    let btn_r2 = app
        .hit_rect(device_dock::ID_DOCK_LANES_TOGGLE)
        .expect("lanes toggle icon after expand");
    app.click_point(btn_r2.center());
    assert!(
        (app.workbench().workspace.bottom_height - 220.0).abs() < 0.5,
        "collapsing lanes toggle must restore saved height 220.0, got {}",
        app.workbench().workspace.bottom_height
    );
}

#[test]
fn t19_esc_with_more_popup_keeps_range_highlight_then_second_esc_clears_it() {
    let mut app = SilentE2eApp::new();
    app.set_viewport(960, 600, 1.0);
    select_range(&mut app);

    let more_r = app
        .hit_rect(selection_bar::ID_SELBAR_MORE)
        .expect("more button in range mode at 960x600");
    app.click_point(more_r.center());
    assert!(app.workbench().is_selection_bar_more_open());
    assert!(app.workbench().arranger_range.is_some());

    // First Esc closes the popup ONLY; range highlight remains.
    app.tick_events(&[InputEvent::Key {
        key: Key::Escape,
        mods: Modifiers::default(),
    }]);
    assert!(
        !app.workbench().is_selection_bar_more_open(),
        "first Esc must close more popover"
    );
    assert!(
        app.workbench().arranger_range.is_some(),
        "first Esc must keep arranger range highlight intact"
    );

    // Second Esc clears the range highlight.
    app.tick_events(&[InputEvent::Key {
        key: Key::Escape,
        mods: Modifiers::default(),
    }]);
    assert!(
        app.workbench().arranger_range.is_none(),
        "second Esc must clear arranger range highlight"
    );
}

#[test]
fn v05_distinct_bounce_normalize_consolidate_icons() {
    let rect = Rect::new(0.0, 0.0, 16.0, 16.0);
    let col = Color::rgb(0x20, 0x20, 0x20);
    let mut cmds_bounce = Vec::new();
    let mut cmds_norm = Vec::new();
    let mut cmds_cons = Vec::new();
    draw_icon(Icon::Bounce, rect, col, &mut cmds_bounce);
    draw_icon(Icon::Normalize, rect, col, &mut cmds_norm);
    draw_icon(Icon::Consolidate, rect, col, &mut cmds_cons);

    assert!(!cmds_bounce.is_empty());
    assert!(!cmds_norm.is_empty());
    assert!(!cmds_cons.is_empty());
    assert_ne!(
        format!("{cmds_bounce:?}"),
        format!("{cmds_norm:?}"),
        "Bounce and Normalize must have distinct vector icons"
    );
    assert_ne!(
        format!("{cmds_bounce:?}"),
        format!("{cmds_cons:?}"),
        "Bounce and Consolidate must have distinct vector icons"
    );
    assert_ne!(
        format!("{cmds_norm:?}"),
        format!("{cmds_cons:?}"),
        "Normalize and Consolidate must have distinct vector icons"
    );

    let mut app = SilentE2eApp::new();
    app.set_viewport(1920, 1080, 1.0);
    select_audio_clip(&mut app);
    let sb = current_selection_bar(&app).unwrap();
    let norm_btn = sb
        .buttons
        .iter()
        .find(|b| b.id == selection_bar::ID_SELBAR_NORMALIZE)
        .expect("normalize button");
    let bounce_btn = sb
        .buttons
        .iter()
        .find(|b| b.id == arranger::ID_BOUNCE)
        .expect("bounce button");
    assert_eq!(norm_btn.icon, Icon::Normalize);
    assert_eq!(bounce_btn.icon, Icon::Bounce);
}

#[test]
fn v06_expanded_dock_keeps_two_playable_arranger_rows_unclipped_at_1280_and_960() {
    let mut app = SilentE2eApp::new();
    app.workbench_mut().workspace.bottom_open = true;
    app.workbench_mut().workspace.bottom_tab = purloom_ui_core::BottomTab::Devices;
    app.workbench_mut().workspace.bottom_height = 412.0;

    for (w, h) in [(1280, 720), (960, 600)] {
        app.set_viewport(w, h, 1.0);
        let regions = app.shell_regions();
        let arr = arranger::layout_arranger(regions.center, app.vm());
        let visible_rows: Vec<_> = arr
            .rows
            .iter()
            .filter(|r| {
                !r.is_auto_lane
                    && r.header.y >= arr.body_rect.y - 0.5
                    && r.header.bottom() <= arr.body_rect.bottom() + 0.5
            })
            .collect();
        assert!(
            visible_rows.len() >= 2,
            "{w}x{h}: expanding dock must keep at least 2 full track rows visible, got {} (body_h={})",
            visible_rows.len(),
            arr.body_rect.height
        );
        for row in visible_rows.iter().take(2) {
            for btn in [row.mute_btn, row.solo_btn, row.arm_btn]
                .into_iter()
                .flatten()
            {
                assert!(
                    btn.bottom() <= arr.body_rect.bottom() + 0.5,
                    "{w}x{h}: track M/S/R button clipped below arranger body"
                );
            }
        }
    }
}

#[test]
fn pv5_04_ui_container_adds_empty_pass_through_layers_and_slots_without_hardcoded_fx() {
    let mut app = SilentE2eApp::new();
    app.set_viewport(1920, 1080, 1.0);
    let tid = app.vm().selected_track_id;
    app.dispatch(&[V2Action::AddDevice {
        track_id: tid,
        kind: "purloom.fx-layer".to_owned(),
    }]);
    let owner_id = app.vm().selected_device_id;
    app.workbench_mut().workspace.bottom_open = true;
    app.workbench_mut().workspace.bottom_tab = purloom_ui_core::BottomTab::Devices;
    app.workbench_mut().workspace.bottom_height = 412.0;
    app.tick();

    let add_layer_r = app
        .hit_rect(device_dock::ID_CONTAINER_ADD_LAYER_BASE.child(owner_id))
        .expect("add layer button");
    app.click_point(add_layer_r.center());
    let cont = app
        .vm()
        .devices
        .iter()
        .find(|d| d.id == owner_id)
        .and_then(|d| d.container.clone())
        .expect("container");
    assert_eq!(cont.layers.len(), 3);
    assert!(
        cont.layers[2].cells.is_empty(),
        "D42: clicking + 扩展并行层 must add an empty pass-through layer"
    );
    assert!(cont.layers[2].gain_node_id.is_some());

    let add_stage_r = app
        .hit_rect(device_dock::ID_CONTAINER_ADD_STAGE_BASE.child(owner_id << 8))
        .expect("add stage button on L1");
    app.click_point(add_stage_r.center());
    let cont2 = app
        .vm()
        .devices
        .iter()
        .find(|d| d.id == owner_id)
        .and_then(|d| d.container.clone())
        .expect("container");
    let gain_ids = |c: &purloom_features::snapshot::DeviceContainerVm| {
        c.layers.iter().map(|l| l.gain_node_id).collect::<Vec<_>>()
    };
    assert_eq!(
        gain_ids(&cont2),
        gain_ids(&cont),
        "adding a slot must not reorder parallel layers"
    );
    assert_eq!(cont2.layers[0].cells.len(), 1);
    assert_eq!(
        cont2.layers[0].cells[0].kind, "purloom.gain",
        "D42: serial + must insert an empty pass-through slot, not hardcoded FX"
    );
    assert_eq!(cont2.layers[0].cells[0].label, "空直通槽");

    for layer in &cont2.layers {
        let gid = layer.gain_node_id.expect("layer gain node id");
        let gain_hit =
            app.hit_rect(device_dock::ID_CONTAINER_LAYER_GAIN_BASE.child((owner_id << 24) ^ gid));
        assert!(
            gain_hit.is_some(),
            "layer {} must expose a hittable per-layer gain knob",
            layer.name
        );
    }

    app.dispatch(&[V2Action::Undo]);
    let after_u1 = app
        .vm()
        .devices
        .iter()
        .find(|d| d.id == owner_id)
        .and_then(|d| d.container.clone())
        .unwrap();
    assert!(after_u1.layers[0].cells.is_empty());
    app.dispatch(&[V2Action::Undo]);
    let after_u2 = app
        .vm()
        .devices
        .iter()
        .find(|d| d.id == owner_id)
        .and_then(|d| d.container.clone())
        .unwrap();
    assert_eq!(after_u2.layers.len(), 2);
}

#[test]
fn t20_more_stays_reachable_when_an_open_launcher_would_crowd_the_arranger() {
    let mut app = SilentE2eApp::new();
    app.set_viewport(1280, 720, 1.0);
    select_midi_clip(&mut app);
    app.click_widget(arranger::ID_LAUNCHER_TOGGLE);
    assert!(app.workbench().launcher_open);
    app.set_viewport(960, 600, 1.0);
    let more = app
        .hit_rect(selection_bar::ID_SELBAR_MORE)
        .expect("open launcher must leave room for the selection overflow");
    let pin = app.require_hit(selection_bar::ID_SELBAR_CUSTOMIZE);
    let launch = app.require_hit(arranger::ID_LAUNCHER_TOGGLE);
    assert!(!more.intersects(pin) && !more.intersects(launch));
    app.click_widget(selection_bar::ID_SELBAR_MORE);
    assert!(app.workbench().is_selection_bar_more_open());
    app.click_widget(arranger::ID_LAUNCHER_TOGGLE);
    assert!(!app.workbench().is_selection_bar_more_open());
    assert!(
        !app.workbench().launcher_open,
        "the same click outside the menu must also close the launcher"
    );
    assert!(app.workbench().workspace.left_open && app.workbench().workspace.right_open);
}

#[test]
fn t21_showing_the_selection_badge_never_evicts_an_action() {
    let mut app = SilentE2eApp::new();
    select_midi_clip(&mut app);
    let mut te = TextEngine::bundled_only();
    let mut prev = 0;
    for w in 350..=640 {
        let arr = arranger::layout_arranger(Rect::new(0.0, 0.0, w as f32, 480.0), app.vm());
        let bar = selection_bar::layout_selection_bar_measured(&arr, app.vm(), None, None, &mut te)
            .expect("minimum overflow controls");
        let n = bar.visible_action_count();
        assert!(
            (prev..=prev + 1).contains(&n),
            "width {w}: visible actions jumped from {prev} to {n}"
        );
        prev = n;
    }
}

#[test]
fn mixed_clip_actions_unfold_one_at_a_time_and_octave_pin_controls_both_paths() {
    let mut app = SilentE2eApp::new();
    crate::harness::select_for_selection_bar(&mut app, crate::harness::BarSelection::MultiClip);
    let mut text = TextEngine::bundled_only();
    let mut last = 0;
    for w in 350..=940 {
        let arr = arranger::layout_arranger(Rect::new(0.0, 0.0, w as f32, 480.0), app.vm());
        let bar =
            selection_bar::layout_selection_bar_measured(&arr, app.vm(), None, None, &mut text)
                .unwrap();
        let count = bar.visible_action_count();
        assert!(
            (last..=last + 1).contains(&count),
            "width {w}: {last} to {count}"
        );
        assert_eq!(count + bar.folded.len(), 9);
        last = count;
    }
    assert_eq!(last, 9);
    for visible in [true, false, true] {
        for (w, h) in [(960, 600), (1920, 1080)] {
            app.set_viewport(w, h, 1.0);
            let bar = current_selection_bar(&app).unwrap();
            let present = bar
                .buttons
                .iter()
                .any(|b| b.id == selection_bar::ID_SELBAR_OCTAVE_UP)
                || bar
                    .folded
                    .iter()
                    .any(|b| b.id == selection_bar::ID_SELBAR_OCTAVE_UP);
            assert_eq!(present, visible);
        }
        app.dispatch(&[V2Action::TogglePinnedAction("octave_up".into())]);
    }
}

#[test]
fn t22_one_pixel_resize_closes_more_even_if_the_center_width_rounds_to_the_same_value() {
    let mut app = SilentE2eApp::new();
    app.set_viewport(983, 600, 1.0);
    select_midi_clip(&mut app);
    app.click_widget(selection_bar::ID_SELBAR_MORE);
    assert!(app.workbench().is_selection_bar_more_open());
    app.set_viewport(984, 600, 1.0);
    assert!(!app.workbench().is_selection_bar_more_open());
}

#[test]
fn t23_widening_the_window_with_the_launcher_open_never_hides_extra_midi_actions() {
    let mut app = SilentE2eApp::new();
    app.set_viewport(1280, 720, 1.0);
    select_midi_clip(&mut app);
    app.click_widget(arranger::ID_LAUNCHER_TOGGLE);
    let ids = [
        selection_bar::ID_SELBAR_OPEN_EDITOR,
        arranger::ID_SPLIT,
        arranger::ID_DUP,
        arranger::ID_QUANTIZE,
        selection_bar::ID_SELBAR_OCTAVE_UP,
        arranger::ID_BOUNCE,
        arranger::ID_DEL_CLIP,
    ];
    let mut previous = 0;
    for w in [960, 1000, 1150, 1229, 1230, 1280, 1366, 1440, 1600, 1920] {
        app.set_viewport(w, 720, 1.0);
        let count = ids.iter().filter(|&&id| app.hit_rect(id).is_some()).count();
        assert!(
            count >= previous,
            "{w}px: opening up space hid buttons ({previous} to {count})"
        );
        previous = count;
    }
    assert_eq!(previous, ids.len());
}

fn select_empty_time_on_another_track(app: &mut SilentE2eApp) -> u64 {
    app.set_viewport(960, 600, 1.0);
    let original = select_midi_clip(app);
    app.click_widget(arranger::ID_ZOOM_OUT);
    app.click_widget(arranger::ID_ZOOM_OUT);
    app.click_widget(arranger::ID_TOOL_RANGE);
    let arr = arranger::layout_arranger(app.shell_regions().center, app.vm());
    let row = arr
        .rows
        .iter()
        .find(|r| {
            !r.is_auto_lane && r.track_id != app.vm().selected_track_id && r.lane.height >= 20.0
        })
        .unwrap();
    let bar = app.vm().bar_ticks();
    let from = Point::new(arr.viewport.tick_to_x(bar * 11.0), row.lane.center().y);
    let to = Point::new(arr.viewport.tick_to_x(bar * 15.0), row.lane.center().y);
    assert!(arr.timeline_rect.contains(from) && arr.timeline_rect.contains(to));
    app.drag_from_to(from, to, Modifiers::default());
    app.tick();
    let (track, lo, hi) = app.workbench().arranger_range.expect("nonempty time range");
    assert_eq!(track, row.track_id);
    assert!(hi - lo > bar);
    assert!(!app
        .vm()
        .clips
        .iter()
        .any(|c| c.track_id == track && c.start_tick < hi && c.start_tick + c.length_ticks > lo));
    original
}

#[test]
fn t25_editing_an_empty_range_never_changes_a_previous_clip_or_its_track() {
    for operation in ["Delete", "Duplicate", "click", "direct"] {
        let mut app = SilentE2eApp::new();
        let original = select_empty_time_on_another_track(&mut app);
        let edits = app.studio().edits();
        let count = app.vm().clips.len();
        let tracks = app.vm().tracks.len();
        match operation {
            "Delete" => {
                app.press_key(Key::Delete, Modifiers::default());
            }
            "Duplicate" => {
                app.click_widget(selection_bar::ID_SELBAR_MORE);
                let idx = current_selection_bar(&app)
                    .unwrap()
                    .folded
                    .iter()
                    .position(|f| f.id == arranger::ID_DUP)
                    .unwrap();
                app.click_widget(ID_MENU_ITEM_BASE.child(idx as u64));
                assert!(!app.workbench().is_selection_bar_more_open());
            }
            "click" => {
                app.set_viewport(1920, 1080, 1.0);
                app.click_widget(arranger::ID_DEL_CLIP);
            }
            _ => {
                for action in [
                    V2Action::SplitSelectedClip,
                    V2Action::DuplicateSelectedClip,
                    V2Action::ConsolidateSelectedClips,
                    V2Action::QuantizeSelection,
                    V2Action::BounceSelectionOrTrack,
                    V2Action::DeleteSelectedClip,
                ] {
                    app.workbench_mut().vm.selected_clip_id = original;
                    app.dispatch(&[action]);
                    assert_eq!(
                        app.studio().edits(),
                        edits,
                        "controller fell back to stale selection"
                    );
                }
            }
        }
        app.tick();
        assert_eq!(
            app.studio().edits(),
            edits,
            "{operation} edited an unrelated clip"
        );
        assert!(app.vm().clips.iter().any(|c| c.id == original));
        assert_eq!(app.vm().clips.len(), count);
        assert_eq!(app.vm().tracks.len(), tracks);
    }
}

#[test]
fn t26_blank_time_can_still_be_looped_without_leaving_the_previous_clip_selected() {
    let mut app = SilentE2eApp::new();
    select_empty_time_on_another_track(&mut app);
    app.set_viewport(1920, 1080, 1.0);
    assert!(app.vm().effective_selected_clip_ids().is_empty());
    let (_, lo, hi) = app.workbench().arranger_range.unwrap();
    app.click_widget(selection_bar::ID_SELBAR_LOOP_RANGE);
    assert!(app.vm().loop_enabled);
    assert!(
        (app.vm().loop_start_tick - lo).abs() < 1.0 && (app.vm().loop_end_tick - hi).abs() < 1.0
    );
    app.tick();
    assert!(
        app.vm().effective_selected_clip_ids().is_empty(),
        "looping restored the previous clip"
    );
    let edits = app.studio().edits();
    app.press_key(Key::Escape, Modifiers::default());
    app.press_key(Key::Delete, Modifiers::default());
    assert_eq!(
        app.studio().edits(),
        edits,
        "Delete after looping blank time must not edit a former selection"
    );
}

#[test]
fn t27_enter_in_more_does_not_insert_a_browser_device() {
    let mut app = SilentE2eApp::new();
    app.set_viewport(960, 600, 1.0);
    select_midi_clip(&mut app);
    app.click_widget(selection_bar::ID_SELBAR_MORE);
    app.workbench_mut()
        .vm
        .browser_items
        .first_mut()
        .unwrap()
        .selected = true;
    let edits = app.studio().edits();
    let step = app.press_key(Key::Enter, Modifiers::default());
    assert!(
        !step
            .frame
            .actions
            .iter()
            .any(|a| matches!(a, V2Action::TriggerBrowserItem(_))),
        "Enter in More triggered a browser action"
    );
    assert_eq!(app.studio().edits(), edits);
}

#[test]
fn pv5_04_wheeling_during_a_drag_does_not_commit_the_drag_before_escape() {
    let (mut app, owner) = fx_dock();
    let before = fx_matrix(&app, owner).clone();
    let g = before.layers[0].gain_node_id.unwrap();
    let k = device_dock::ID_CONTAINER_LAYER_GAIN_BASE.child((owner << 24) ^ g);
    let p = app.require_hit(k).center();
    let q = Point::new(p.x, p.y + 8.0);
    let n = app.studio().history().undo_len();
    app.drag_hold_from_to(p, q, Modifiers::default());
    assert!(fx_matrix(&app, owner).layers[0].gain_norm < before.layers[0].gain_norm);
    app.wheel_at(q, 0.0, -24.0);
    app.press_key(Key::Escape, Modifiers::default());
    app.pointer_up(q);
    app.tick();
    assert_eq!(app.studio().history().undo_len(), n);
    assert_eq!(*fx_matrix(&app, owner), before);
}

#[test]
fn t29_the_more_menu_never_starts_playback_when_navigating_with_tab() {
    let mut app = SilentE2eApp::new();
    app.set_viewport(960, 600, 1.0);
    select_midi_clip(&mut app);
    app.click_widget(selection_bar::ID_SELBAR_MORE);
    let first = ID_MENU_ITEM_BASE.child(0);
    for _ in 0..400 {
        app.press_key(Key::Tab, Modifiers::default());
        if app.workbench().focused_widget() == Some(first) {
            break;
        }
    }
    assert_eq!(app.workbench().focused_widget(), Some(first));
    for key in [Key::Space, Key::Enter] {
        let step = app.press_key(key, Modifiers::default());
        assert!(!step
            .frame
            .actions
            .iter()
            .any(|a| matches!(a, V2Action::TogglePlay | V2Action::TriggerBrowserItem(_))));
        assert!(app.workbench().is_selection_bar_more_open());
    }
    app.press_key(Key::Escape, Modifiers::default());
    let step = app.press_key(Key::Space, Modifiers::default());
    assert!(step.frame.actions.contains(&V2Action::TogglePlay));
}

#[test]
fn t31_every_pin_in_the_customize_menu_has_a_real_destination() {
    use purloom_features::actions_menu::{
        layout_actions_menu_for_zone, ActionsMenuZone, ACTION_TILES,
    };
    let win = Rect::new(0.0, 0.0, 960.0, 600.0);
    let mut tiles = 0;
    for (zone, pins) in [
        (ActionsMenuZone::Arrange, 8),
        (ActionsMenuZone::Transport, 8),
    ] {
        let menu = layout_actions_menu_for_zone(Rect::new(400.0, 24.0, 24.0, 24.0), win, zone);
        let mut count = 0;
        for tile in menu.tiles {
            tiles += 1;
            let id = ACTION_TILES[tile.index].id;
            let supported = !matches!(
                id,
                "select" | "range" | "draw" | "slice" | "snap" | "undo" | "redo" | "launcher"
            );
            assert_eq!(!tile.pin_rect.is_empty(), supported, "{id}");
            if !supported {
                assert_eq!(tile.click_rect, tile.card_rect);
            }
            count += usize::from(supported);
        }
        assert_eq!(count, pins);
    }
    assert_eq!(tiles, 24);
}

#[test]
fn unpinning_the_last_edit_action_keeps_only_the_requested_controls() {
    for pins in [vec![], vec!["metronome".to_owned()]] {
        let mut app = SilentE2eApp::new();
        app.workbench_mut()
            .workspace
            .update(WorkspaceMsg::SetPinnedActions(pins));
        select_audio_clip(&mut app);
        let bar = current_selection_bar(&app).unwrap();
        let ids: BTreeSet<_> = bar
            .buttons
            .iter()
            .map(|b| b.id)
            .chain(bar.folded.iter().map(|b| b.id))
            .collect();
        assert!(ids.contains(&selection_bar::ID_SELBAR_CUSTOMIZE));
        for id in [
            arranger::ID_DUP,
            arranger::ID_SPLIT,
            selection_bar::ID_SELBAR_REVERSE,
            selection_bar::ID_SELBAR_NORMALIZE,
        ] {
            assert!(!ids.contains(&id), "unexpected pinned edit action {id:?}");
        }
    }
}

#[test]
fn an_explicitly_empty_set_of_pins_survives_restart() {
    use purloom_app::v2_app::V2SettingsRuntime;
    let dir = crate::harness::TempDir::new("unpin-all");
    let mut app = SilentE2eApp::new();
    app.app_mut()
        .controller_mut()
        .set_settings_runtime(V2SettingsRuntime::in_directory(dir.path()));
    let initial = app.workbench().workspace.pinned_actions.clone();
    assert_eq!(
        initial,
        purloom_ui_core::workspace::default_pinned_actions()
    );
    for key in initial {
        app.dispatch(&[V2Action::TogglePinnedAction(key)]);
    }
    assert!(app.workbench().workspace.pinned_actions.is_empty());
    drop(app);
    let mut reopened = SilentE2eApp::new();
    reopened
        .app_mut()
        .controller_mut()
        .set_settings_runtime(V2SettingsRuntime::in_directory(dir.path()));
    assert!(reopened.workbench().workspace.pinned_actions.is_empty());
}

#[test]
fn t30_rejected_pins_never_come_back_when_a_different_key_is_unpinned() {
    let mut app = SilentE2eApp::new();
    let toggle = |a: &mut SilentE2eApp, id: &str| {
        a.dispatch(&[V2Action::TogglePinnedAction(id.to_owned())]);
    };
    let pinned = |a: &SilentE2eApp, id: &str| {
        a.workbench()
            .workspace
            .pinned_actions
            .iter()
            .any(|p| p == id)
    };
    assert!(pinned(&app, "octave_up"));
    toggle(&mut app, "octave_up");
    for action in ["freeze", "capture_midi", "metronome", "loop", "mixer"] {
        toggle(&mut app, action);
    }
    assert_eq!(app.workbench().workspace.pinned_actions.len(), 12);
    toggle(&mut app, "browser");
    assert!(!pinned(&app, "browser"));
    toggle(&mut app, "consolidate");
    assert!(
        !pinned(&app, "browser"),
        "an overflow pin reappeared without another click"
    );
    toggle(&mut app, "browser");
    assert!(pinned(&app, "browser"));
    toggle(&mut app, "bounce");
    toggle(&mut app, "settings");
    assert!(
        !pinned(&app, "settings"),
        "the top toolbar has only six slots"
    );
}

#[test]
fn pv5_04_secondary_then_primary_is_not_a_gain_reset() {
    let (mut app, owner) = fx_dock();
    let gain = fx_matrix(&app, owner).layers[0].gain_node_id.unwrap();
    let id = device_dock::ID_CONTAINER_LAYER_GAIN_BASE.child((owner << 24) ^ gain);
    app.wheel_at(app.require_hit(id).center(), 0.0, -24.0);
    let before = fx_matrix(&app, owner).clone();
    app.right_click_widget(id);
    app.click_widget(id);
    assert_eq!(*fx_matrix(&app, owner), before);
    app.dblclick_widget(id);
    assert_eq!(
        fx_matrix(&app, owner).layers[0].gain_norm,
        CONTAINER_UNITY_GAIN_NORM
    );
}

#[test]
fn t28_consolidate_is_available_by_default_for_multi_and_range_only() {
    let mut app = SilentE2eApp::new();
    for mode in ["midi", "audio", "multi", "range"] {
        match mode {
            "midi" => {
                select_midi_clip(&mut app);
            }
            "audio" => {
                select_audio_clip(&mut app);
            }
            "multi" => {
                select_multi_clips(&mut app);
            }
            _ => select_range(&mut app),
        }
        let expected = matches!(mode, "multi" | "range");
        app.set_viewport(1920, 1080, 1.0);
        assert_eq!(
            app.hit_rect(arranger::ID_CONSOLIDATE).is_some(),
            expected,
            "{mode} default"
        );
        app.set_viewport(960, 600, 1.0);
        let bar = current_selection_bar(&app).unwrap();
        let count = bar
            .buttons
            .iter()
            .filter(|b| b.id == arranger::ID_CONSOLIDATE)
            .count()
            + bar
                .folded
                .iter()
                .filter(|b| b.id == arranger::ID_CONSOLIDATE)
                .count();
        assert_eq!(count, usize::from(expected), "{mode} compact");
    }
}

#[test]
fn pv5_04_secondary_click_on_a_layer_button_does_not_change_the_routing() {
    let (mut app, owner) = fx_dock();
    let before = fx_matrix(&app, owner).clone();
    let edits = app.studio().edits();
    app.right_click_widget(device_dock::ID_CONTAINER_ADD_LAYER_BASE.child(owner));
    app.tick();
    assert_eq!(app.studio().edits(), edits);
    assert_eq!(*fx_matrix(&app, owner), before);
}

#[test]
fn pv5_04_legacy_dry_lane_does_not_silently_change_the_wet_dry_mix() {
    use purloom_devices::factory::{CONTAINER_TEMPLATES, FX_LAYER_KIND};
    let mut app = SilentE2eApp::new();
    app.set_viewport(1920, 1080, 1.0);
    let def = purloom_engine::template_def(CONTAINER_TEMPLATES, FX_LAYER_KIND, 1)
        .unwrap()
        .unwrap();
    let track = purloom_core::TrackId(app.vm().selected_track_id);
    let position = app.studio().project().track(track).unwrap().devices.len();
    let a = app
        .studio_mut()
        .commit(purloom_core::Command::AddSuiteDevice {
            track,
            position,
            kind: purloom_core::ModuleKind::new(purloom_core::SUITE_KIND).unwrap(),
            module_version: def.suite_version,
            params: Default::default(),
            inner: def.suite,
        });
    assert!(a.changed, "{:?}", a.message);
    let owner = a.changes.created[0];
    app.dispatch(&[V2Action::SelectDevice(owner)]);
    app.tick();
    let before = fx_matrix(&app, owner).clone();
    assert_eq!(before.layers.len(), 3);
    assert!(before.layers[2].gain_node_id.is_some() && before.layers[2].cells.is_empty());
    let edits = app.studio().edits();
    app.dispatch(&[V2Action::AppendContainerSerialStage {
        owner_id: owner,
        layer_index: 2,
        module_kind: String::new(),
    }]);
    assert_eq!(
        app.studio().edits(),
        edits,
        "a new dry-lane slot changed the audio topology"
    );
    assert_eq!(*fx_matrix(&app, owner), before);
}

#[test]
fn pv5_04_resetting_a_layer_already_at_unity_preserves_redo() {
    let (mut app, owner) = fx_dock();
    let first = fx_matrix(&app, owner).layers[0].gain_node_id.unwrap();
    let knob = device_dock::ID_CONTAINER_LAYER_GAIN_BASE.child((owner << 24) ^ first);
    app.click_widget(device_dock::ID_CONTAINER_ADD_LAYER_BASE.child(owner));
    app.dispatch(&[V2Action::Undo]);
    app.tick();
    assert_eq!(fx_matrix(&app, owner).layers.len(), 2);
    app.dblclick_widget(knob);
    app.dispatch(&[V2Action::Redo]);
    app.tick();
    assert_eq!(
        fx_matrix(&app, owner).layers.len(),
        3,
        "unchanged gain must not clear Redo"
    );
}

#[test]
fn t24_opening_the_inspector_while_the_launcher_shares_its_slot_keeps_both_reachable() {
    let mut app = SilentE2eApp::new();
    app.workbench_mut().workspace.left_open = false;
    app.set_viewport(960, 600, 1.0);
    select_midi_clip(&mut app);
    app.click_widget(arranger::ID_LAUNCHER_TOGGLE);
    assert!(app.workbench().launcher_open);
    app.click_widget(purloom_features::footer::ID_TOGGLE_LEFT);
    assert!(app.workbench().workspace.left_open && !app.workbench().launcher_open);
    app.set_viewport(1920, 1080, 1.0);
    app.click_widget(arranger::ID_LAUNCHER_TOGGLE);
    assert!(app.workbench().launcher_open);
    app.click_widget(purloom_features::footer::ID_TOGGLE_LEFT);
    assert!(!app.workbench().workspace.left_open && app.workbench().launcher_open);
}

#[test]
fn pv5_04_narrow_dock_keeps_layer_identity_and_gain_on_the_same_page() {
    let (mut app, owner) = fx_dock();
    for _ in 0..6 {
        app.click_widget(device_dock::ID_CONTAINER_ADD_LAYER_BASE.child(owner));
        app.tick();
    }
    let add = device_dock::ID_CONTAINER_ADD_STAGE_BASE.child((owner << 8) | 7);
    for _ in 0..7 {
        app.click_widget(add);
        app.tick();
    }
    let wb = app.workbench_mut();
    wb.workspace.reduced_motion = true;
    wb.workspace.left_open = true;
    wb.workspace.right_open = true;
    app.set_viewport(960, 600, 1.0);
    app.tick();
    let dock = |a: &SilentE2eApp| {
        device_dock::layout_dock_with_state(
            a.shell_regions().bottom.unwrap(),
            a.vm(),
            &a.workbench().workspace,
            &a.workbench().mod_dock,
        )
    };
    let initial = dock(&app);
    let last = initial.cards.last().unwrap();
    assert!(last.rect.width > initial.body.width);
    let min_scroll = initial.scroll_x + last.rect.x - initial.body.x;
    for pos in [
        min_scroll,
        (min_scroll + initial.max_scroll_x) / 2.0,
        initial.max_scroll_x,
    ] {
        app.workbench_mut().vm.dock_scroll_x = pos;
        app.tick();
        let layout = dock(&app);
        let card = layout.cards.last().unwrap();
        let matrix = card.container_matrix.as_ref().unwrap();
        let within =
            |r: Rect| r.x >= layout.body.x - 0.01 && r.right() <= layout.body.right() + 0.01;
        assert!(
            within(card.bypass_dot) && within(card.graph_toggle_rect),
            "chain header clipped at {pos}"
        );
        for row in &matrix.rows {
            let gain = row.gain_knob.unwrap().1;
            assert!(
                within(row.badge_rect) && within(gain),
                "cannot identify layer {} while adjusting its level",
                row.layer_index + 1
            );
        }
        assert!(matrix
            .cells
            .iter()
            .all(|c| within(c.rect) && c.rect.width >= 54.0));
        assert!(matrix.add_stage_btns.iter().all(|&(_, rect)| within(rect)));
        assert!(matrix
            .pagers
            .iter()
            .all(|p| within(p.label_rect) && p.buttons.iter().all(|b| within(b.1))));
    }
    let mut accessible = BTreeSet::new();
    let prev = device_dock::ID_CONTAINER_PREV_STAGES_BASE.child((owner << 8) | 7);
    for _ in 0..7 {
        let layout = dock(&app);
        let matrix = layout
            .cards
            .last()
            .unwrap()
            .container_matrix
            .as_ref()
            .unwrap();
        for cell in &matrix.cells {
            let id = device_dock::ID_CONTAINER_CELL_BASE.child((owner << 24) ^ cell.node_id);
            assert!(app.require_hit(id).width >= 54.0);
            accessible.insert(cell.stage_index);
        }
        if app.hit_rect(prev).is_none() {
            break;
        }
        app.click_widget(prev);
        app.tick();
    }
    assert_eq!(accessible, (0..7).collect());
    app.click_widget(add);
    app.tick();
    assert_eq!(fx_matrix(&app, owner).layers[7].cells.len(), 8);
    assert!(fx_matrix(&app, owner).layers[..7]
        .iter()
        .all(|l| l.cells.is_empty()));
}

#[test]
fn pv5_04_footer_identifies_the_selected_rack_and_the_hovered_layer() {
    let (mut app, owner) = fx_dock();
    let hint = purloom_features::footer::default_hint_for_vm(app.vm());
    assert!(
        hint.target_path.contains("FX Layer") && hint.control_name.contains("2 层"),
        "wrong rack context: {}",
        hint.control_name
    );
    for i in 0..2 {
        let gain = fx_matrix(&app, owner).layers[i].gain_node_id.unwrap();
        app.hover_widget(device_dock::ID_CONTAINER_LAYER_GAIN_BASE.child((owner << 24) ^ gain));
        let raw = app.workbench().workspace.hover_hint.as_deref().unwrap();
        let seg = purloom_features::footer::parse_hint_line(raw);
        assert!(seg.control_name.contains(&format!("L{} 增益", i + 1)));
        assert_eq!(seg.value_mod, "0.0 dB");
        assert!(seg.modifiers.contains("Shift"));
    }
}

#[test]
fn pv5_04_a_swipe_across_a_layer_gain_never_changes_its_volume() {
    let (mut app, owner) = fx_dock();
    app.workbench_mut().workspace.reduced_motion = true;
    app.set_viewport(960, 600, 1.0);
    app.tick();
    let gain = fx_matrix(&app, owner).layers[0].gain_node_id.unwrap();
    let id = device_dock::ID_CONTAINER_LAYER_GAIN_BASE.child((owner << 24) ^ gain);
    let offset = app.vm().dock_scroll_x;
    assert!(offset > 56.0, "need an overflowing rack, got {offset}");
    let before = fx_matrix(&app, owner).clone();
    app.wheel_at(app.require_hit(id).center(), 20.0, 1.0);
    assert_eq!(
        *fx_matrix(&app, owner),
        before,
        "sideways swipe must not change layer gain"
    );
    assert!((app.vm().dock_scroll_x - (offset - 20.0)).abs() < 0.01);
    app.wheel_at(app.require_hit(id).center(), 0.0, 24.0);
    assert_eq!(
        *fx_matrix(&app, owner),
        before,
        "an ongoing scroll stays latched"
    );
    assert!((app.vm().dock_scroll_x - (offset - 56.0)).abs() < 0.01);
}

#[test]
fn pv5_04_layer_gain_wheel_uses_decibels_not_entire_normalized_steps() {
    let (mut app, owner) = fx_dock();
    let gain = fx_matrix(&app, owner).layers[0].gain_node_id.unwrap();
    let id = device_dock::ID_CONTAINER_LAYER_GAIN_BASE.child((owner << 24) ^ gain);
    app.hover_widget(id);
    let at = app.require_hit(id).center();
    let db = |a: &SilentE2eApp| {
        (fx_matrix(a, owner).layers[0].gain_norm - CONTAINER_UNITY_GAIN_NORM) * 144.0
    };
    app.wheel_at(at, 0.0, -24.0);
    assert!(
        (db(&app) + 1.0).abs() < 0.01,
        "one notch was {} dB",
        db(&app)
    );
    app.tick_events(&[InputEvent::Wheel {
        pos: at,
        delta: Point::new(0.0, 24.0),
        mods: Modifiers {
            shift: true,
            ..Modifiers::default()
        },
    }]);
    assert!(
        (db(&app) + 0.9).abs() < 0.01,
        "Shift should fine-adjust by 0.1 dB"
    );
    let hint = app
        .workbench()
        .workspace
        .hover_hint
        .as_deref()
        .unwrap_or_default();
    assert!(
        hint.contains("L1 增益") && hint.contains("-0.9 dB"),
        "stale gain hint: {hint}"
    );
    let before = fx_matrix(&app, owner).clone();
    app.wheel_at(at, -30.0, 1.0);
    assert_eq!(
        *fx_matrix(&app, owner),
        before,
        "a horizontal gesture on a non-overflowing dock must not turn the knob"
    );
}

#[test]
fn pv5_04_enter_on_a_focused_pager_changes_pages_and_nothing_else() {
    let (mut app, owner) = fx_dock();
    for _ in 0..6 {
        app.click_widget(device_dock::ID_CONTAINER_ADD_LAYER_BASE.child(owner));
        app.tick();
    }
    let prev = WidgetId::named("dock.container.prev_layers").child(owner);
    let next = WidgetId::named("dock.container.next_layers").child(owner);
    let first = fx_matrix(&app, owner).layers[0].gain_node_id.unwrap();
    let gain = device_dock::ID_CONTAINER_LAYER_GAIN_BASE.child((owner << 24) ^ first);
    let before = app.vm().devices.clone();
    assert!(app.hit_rect(gain).is_none());
    for _ in 0..400 {
        app.press_key(Key::Tab, Modifiers::default());
        if app.workbench().focused_widget() == Some(prev) {
            break;
        }
    }
    assert_eq!(app.workbench().focused_widget(), Some(prev));
    app.press_key(Key::Enter, Modifiers::default());
    app.tick();
    assert!(
        app.hit_rect(gain).is_some(),
        "Enter did not reveal the first layer"
    );
    assert_eq!(app.workbench().focused_widget(), Some(next));
    app.press_key(Key::Enter, Modifiers::default());
    app.tick();
    assert!(app.hit_rect(gain).is_none());
    assert_eq!(app.vm().devices, before);
}

#[test]
fn pv5_04_dock_explains_what_the_two_add_buttons_change_before_clicking() {
    let (mut app, owner) = fx_dock();
    for (target, text) in [
        (
            device_dock::ID_CONTAINER_ADD_LAYER_BASE.child(owner),
            "并行",
        ),
        (
            device_dock::ID_CONTAINER_ADD_STAGE_BASE.child(owner << 8),
            "串行",
        ),
    ] {
        app.hover_widget(target);
        let hint = app
            .workbench()
            .workspace
            .hover_hint
            .as_deref()
            .unwrap_or_default();
        assert!(
            hint.contains(text) && hint.contains("直通"),
            "missing {text} hint: {hint:?}"
        );
    }
}

fn fx_dock() -> (SilentE2eApp, u64) {
    let mut app = SilentE2eApp::new();
    app.set_viewport(1920, 1080, 1.0);
    let ws = &mut app.workbench_mut().workspace;
    ws.left_open = false;
    ws.right_open = false;
    ws.bottom_open = true;
    ws.bottom_tab = purloom_ui_core::BottomTab::Devices;
    ws.bottom_height = 264.0;
    app.dispatch(&[V2Action::AddDevice {
        track_id: app.vm().selected_track_id,
        kind: "purloom.fx-layer".to_owned(),
    }]);
    app.tick();
    let owner = app.vm().selected_device_id;
    (app, owner)
}

fn fx_matrix(app: &SilentE2eApp, owner: u64) -> &purloom_features::snapshot::DeviceContainerVm {
    app.vm()
        .devices
        .iter()
        .find(|d| d.id == owner)
        .and_then(|d| d.container.as_ref())
        .expect("FX Layer")
}

#[test]
fn pv5_04_overflow_layers_expose_the_new_gain_and_let_me_return_to_the_first() {
    let (mut app, owner) = fx_dock();
    let gain = |id| device_dock::ID_CONTAINER_LAYER_GAIN_BASE.child((owner << 24) ^ id);
    let prev = WidgetId::named("dock.container.prev_layers").child(owner);
    let next = WidgetId::named("dock.container.next_layers").child(owner);
    let first = fx_matrix(&app, owner).layers[0].gain_node_id.unwrap();
    assert!(app.hit_rect(prev).is_none() && app.hit_rect(next).is_none());
    for count in 3..=8 {
        app.click_widget(device_dock::ID_CONTAINER_ADD_LAYER_BASE.child(owner));
        app.tick();
        let matrix = fx_matrix(&app, owner);
        assert_eq!(matrix.layers.len(), count);
        let last = matrix.layers[count - 1].gain_node_id.unwrap();
        assert!(
            app.hit_rect(gain(last)).is_some(),
            "L{count} is audible but has no accessible gain"
        );
    }
    let before = fx_matrix(&app, owner).clone();
    let last = before.layers.last().unwrap().gain_node_id.unwrap();
    app.click_widget(prev);
    assert!(app.hit_rect(gain(first)).is_some());
    app.click_widget(next);
    assert!(app.hit_rect(gain(last)).is_some());
    assert_eq!(
        *fx_matrix(&app, owner),
        before,
        "paging must not change the graph"
    );
    app.click_widget(prev);
    app.click_widget(device_dock::ID_CONTAINER_ADD_LAYER_BASE.child(owner));
    app.tick();
    let new_id = fx_matrix(&app, owner).layers[8].gain_node_id.unwrap();
    assert!(
        app.hit_rect(gain(new_id)).is_some(),
        "adding while on an earlier page reveals the new layer"
    );
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(fx_matrix(&app, owner).layers.len(), 8);
    app.workbench_mut().workspace.bottom_height = 412.0;
    app.tick();
    for layer in &fx_matrix(&app, owner).layers {
        assert!(
            app.hit_rect(gain(layer.gain_node_id.unwrap())).is_some(),
            "expanded dock has room for all layers"
        );
    }
    assert!(app.hit_rect(prev).is_none() && app.hit_rect(next).is_none());
}

#[test]
fn pv5_04_overflow_stages_remain_reachable_without_switching_layers() {
    let (mut app, owner) = fx_dock();
    let add = device_dock::ID_CONTAINER_ADD_STAGE_BASE.child(owner << 8);
    let cell = |id| device_dock::ID_CONTAINER_CELL_BASE.child((owner << 24) ^ id);
    let prev = WidgetId::named("dock.container.prev_stages").child(owner << 8);
    let next = WidgetId::named("dock.container.next_stages").child(owner << 8);
    let gain = fx_matrix(&app, owner).layers[0].gain_node_id;
    for count in 1..=7 {
        app.click_widget(add);
        app.tick();
        let matrix = fx_matrix(&app, owner);
        assert_eq!(matrix.layers[0].gain_node_id, gain);
        assert_eq!(matrix.layers[0].cells.len(), count);
        assert!(matrix.layers[1].cells.is_empty());
        let last = &matrix.layers[0].cells[count - 1];
        let hit = app
            .hit_rect(cell(last.node_id))
            .unwrap_or_else(|| panic!("slot {count} was inserted but cannot be clicked"));
        assert!(hit.right() < app.require_hit(add).x);
    }
    let first = fx_matrix(&app, owner).layers[0].cells[0].node_id;
    let last = fx_matrix(&app, owner).layers[0].cells[6].node_id;
    app.click_widget(prev);
    app.click_widget(cell(first));
    assert!(!fx_matrix(&app, owner).layers[0].cells[0].enabled);
    app.click_widget(next);
    assert!(app.hit_rect(cell(last)).is_some());
    app.dispatch(&[V2Action::Undo]);
    assert!(fx_matrix(&app, owner).layers[0].cells[0].enabled);
    app.click_widget(prev);
    app.click_widget(add);
    app.tick();
    let latest = fx_matrix(&app, owner).layers[0].cells[7].node_id;
    assert!(app.hit_rect(cell(latest)).is_some());
}

fn render_mix(studio: &purloom_app::studio::Studio, start_frame: i64) -> Vec<f32> {
    let sr = 48_000;
    let mut store = purloom_audio_io::AssetStore::new(
        studio.folder().expect("fixture project").to_path_buf(),
        purloom_audio_io::DEFAULT_BUDGET_BYTES,
    );
    let registry = purloom_devices::ModuleRegistry::builtin();
    purloom_engine::prepare_assets(studio.project(), &mut store, sr).expect("prepare assets");
    let compiled =
        purloom_engine::compile(studio.project(), &store, &registry, sr).expect("compile project");
    let mut stereo = Vec::new();
    purloom_engine::render_blocks::<std::convert::Infallible>(
        purloom_engine::EngineConfig::new(sr),
        compiled.plan,
        start_frame,
        8192,
        512,
        |block| {
            stereo.extend_from_slice(block);
            Ok(())
        },
    )
    .expect("render audio");
    stereo
}

fn rms(samples: &[f32]) -> f64 {
    let energy: f64 = samples.iter().map(|&s| f64::from(s).powi(2)).sum();
    (energy / samples.len().max(1) as f64).sqrt()
}

fn kit_with_processor(kind: &str) -> (SilentE2eApp, u64, u64) {
    let mut app = SilentE2eApp::new();
    app.set_viewport(1280, 720, 1.0);
    let ws = &mut app.workbench_mut().workspace;
    ws.reduced_motion = true;
    ws.left_open = false;
    ws.right_open = false;
    ws.bottom_open = true;
    ws.bottom_tab = purloom_ui_core::BottomTab::Devices;
    ws.bottom_height = 264.0;
    select_midi_clip(&mut app);
    let track_id = app.vm().selected_track_id;
    app.dispatch(&[V2Action::AddDevice {
        track_id,
        kind: kind.into(),
    }]);
    app.tick();
    let id = app.vm().selected_device_id;
    assert_eq!(
        app.studio()
            .project()
            .device(purloom_core::DeviceId(id))
            .unwrap()
            .kind
            .as_str(),
        kind
    );
    (app, track_id, id)
}

fn assert_same_signal(expected: &[f32], actual: &[f32]) {
    assert_eq!(expected.len(), actual.len());
    let max_delta = expected
        .iter()
        .zip(actual)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0f32, f32::max);
    assert!(
        actual.iter().all(|s| s.is_finite()) && max_delta <= 1e-6,
        "max sample difference: {max_delta}, RMS {} → {}",
        rms(expected),
        rms(actual)
    );
}

#[test]
fn pv5_04_wrapping_from_the_dock_keeps_the_same_clip_and_the_second_lane_quiet() {
    let (mut app, _, id) = kit_with_processor("purloom.lowpass");
    let before = render_mix(app.studio(), 24_000);
    let clip = app.vm().selected_clip_id;
    let history = app.studio().history().undo_len();
    app.workbench_mut().workspace.bottom_height = 412.0;
    app.tick();
    let add = device_dock::ID_DEV_WRAP_CONTAINER_BASE.child(id);
    assert_eq!(app.vm().selected_device_id, id);
    assert!(
        app.hit_rect(add).is_some(),
        "the separate Drum Kit hides the lower parallel lane, so wrapping needs a card action"
    );
    let kit = app.vm().devices[0].id;
    assert!(app
        .hit_rect(device_dock::ID_DEV_WRAP_CONTAINER_BASE.child(kit))
        .is_none());
    app.right_click_widget(add);
    app.tick();
    assert_eq!(
        app.studio().history().undo_len(),
        history,
        "secondary click must not replace an effect"
    );
    app.click_widget(add);
    app.tick();
    let rack = app.vm().selected_device_id;
    assert_ne!(rack, id);
    assert_eq!(app.vm().selected_clip_id, clip);
    assert_eq!(app.studio().history().undo_len(), history + 1);
    assert_eq!(fx_matrix(&app, rack).layers[1].gain_norm, 0.0);
    assert_same_signal(&before, &render_mix(app.studio(), 24_000));
    app.right_click_widget(device_dock::ID_DEV_BYPASS_BASE.child(rack));
    app.tick();
    assert_eq!(
        app.studio().history().undo_len(),
        history + 1,
        "secondary click must not toggle the rack"
    );
}

#[test]
fn pv5_04_wrapping_an_audio_effect_never_adds_a_dry_copy() {
    use purloom_core::DeviceId;
    for kind in ["purloom.lowpass", "purloom.peq", "purloom.gain"] {
        let (mut app, track_id, device_id) = kit_with_processor(kind);
        let key = match kind {
            "purloom.gain" => "gain_db",
            "purloom.lowpass" => "cutoff",
            _ => "freq",
        };
        app.dispatch(&[V2Action::SetDeviceParam {
            device_id,
            param_id: 0,
            param_key: key.into(),
            value: 0.75,
            phase: purloom_features::ControlPhase::End,
        }]);
        let original = app
            .studio()
            .project()
            .device(DeviceId(device_id))
            .unwrap()
            .clone();
        assert_eq!(
            *original
                .params
                .get(&purloom_core::ParamKey::new(key).unwrap())
                .unwrap(),
            0.75
        );
        let before = render_mix(app.studio(), 24_000);
        assert!(rms(&before) > 1.0e-4);
        let undo = app.studio().history().undo_len();
        assert_eq!(app.vm().selected_track_id, track_id);
        let wrap = device_dock::ID_DEV_WRAP_CONTAINER_BASE.child(device_id);
        assert!(
            app.hit_rect(wrap).is_some(),
            "{kind} has no reachable Wrap action"
        );
        assert!(
            app.hit_rect(device_dock::ID_DEV_PRESET_BASE.child(device_id))
                .is_some(),
            "{kind} lost the preset selector"
        );
        app.click_widget(wrap);
        app.tick();
        assert_eq!(app.studio().history().undo_len(), undo + 1);
        let rack = app.vm().selected_device_id;
        let matrix = fx_matrix(&app, rack).clone();
        assert_eq!(matrix.layers.len(), 2);
        assert_eq!(matrix.layers[0].cells[0].kind, kind);
        assert_same_signal(&before, &render_mix(app.studio(), 24_000));
        assert_eq!(matrix.layers[1].gain_norm, 0.0);
        if kind == "purloom.gain" {
            assert_eq!(matrix.layers[0].cells[0].label, "增益");
            assert_eq!(matrix.layers[0].cells[0].primary_readout, "-12.0 dB");
        }
        let child = app
            .studio()
            .project()
            .device(DeviceId(matrix.layers[0].cells[0].node_id))
            .unwrap();
        assert_eq!(child.params, original.params);
        app.dispatch(&[V2Action::Undo]);
        assert_eq!(
            app.studio().project().device(DeviceId(device_id)),
            Some(&original)
        );
        assert_same_signal(&before, &render_mix(app.studio(), 24_000));
        app.dispatch(&[V2Action::Redo, V2Action::Save]);
        assert!(app.pump_until(std::time::Duration::from_secs(3), |a| !a.vm().is_dirty));
        let reopened = purloom_app::studio::Studio::open_folder(
            app.studio().folder().unwrap(),
            purloom_app::studio::Services::headless(),
        )
        .unwrap();
        let suite = reopened
            .project()
            .device(DeviceId(rack))
            .and_then(|d| d.inner.as_deref())
            .unwrap();
        assert_eq!(
            purloom_features::snapshot::project_suite_container(rack, suite),
            Some(matrix)
        );
        assert_same_signal(&before, &render_mix(&reopened, 24_000));
        let gid = fx_matrix(&app, rack).layers[1].gain_node_id.unwrap();
        app.dispatch(&[V2Action::SetDeviceParam {
            device_id: gid,
            param_id: 0,
            param_key: "gain_db".into(),
            value: CONTAINER_UNITY_GAIN_NORM,
            phase: purloom_features::ControlPhase::End,
        }]);
        assert!(
            rms(&render_mix(app.studio(), 24_000)) > rms(&before) * 1.05,
            "wrapped L2 must still carry audio when raised"
        );
    }
}

fn assert_wrap_refused(app: &mut SilentE2eApp, track_id: u64, device_id: u64) {
    let before = app.vm().devices.clone();
    let next = app.studio().project().next_id();
    let history = app.studio().history().undo_len();
    app.dispatch(&[V2Action::WrapDeviceInContainer {
        track_id,
        device_id,
    }]);
    assert_eq!(
        app.studio().history().undo_len(),
        history,
        "wrap would destroy a device or break a binding for {device_id}"
    );
    assert_eq!(app.studio().project().next_id(), next);
    assert_eq!(app.vm().devices, before);
}

#[test]
fn pv5_04_wrapping_a_kit_or_existing_rack_does_not_replace_it_with_an_empty_template() {
    let mut app = SilentE2eApp::new();
    select_midi_clip(&mut app);
    let track_id = app.vm().selected_track_id;
    let kit = app.vm().devices[0].id;
    assert_wrap_refused(&mut app, track_id, kit);
    app.dispatch(&[V2Action::AddDevice {
        track_id,
        kind: "purloom.fx-layer".into(),
    }]);
    let owner = app.vm().selected_device_id;
    assert_wrap_refused(&mut app, track_id, owner);
}

#[test]
fn pv5_04_wrapping_does_not_drop_modulation_or_replace_a_bypassed_device() {
    let (mut app, track, id) = kit_with_processor("purloom.gain");
    app.dispatch(&[V2Action::ToggleDeviceBypass(id)]);
    assert_wrap_refused(&mut app, track, id);
    app.dispatch(&[V2Action::ToggleDeviceBypass(id)]);
    let slot = app
        .workbench_mut()
        .mod_dock
        .add_slot(id, device_dock::ModulatorSlotKind::Macro);
    assert_wrap_refused(&mut app, track, id);
    assert_eq!(app.workbench().mod_dock.slots[0].slot_id, slot);
}

fn add_cutoff_automation(app: &mut SilentE2eApp, device_id: u64) {
    use purloom_core::{Addr, Command, DeviceId, LanePoint, ParamKey, Shape, Target, Tick};
    let target = Target::Param(Addr {
        device: DeviceId(device_id),
        key: ParamKey::new("cutoff").unwrap(),
    });
    let applied = app.studio_mut().commit(Command::AddLane {
        target,
        points: vec![LanePoint {
            tick: Tick(0),
            value: 0.42,
            shape: Shape::Linear,
        }],
    });
    assert!(applied.changed, "{applied:?}");
    app.tick();
}

#[test]
fn pv5_04_wrapping_a_processor_does_not_orphan_its_automation() {
    let (mut app, track_id, id) = kit_with_processor("purloom.lowpass");
    add_cutoff_automation(&mut app, id);
    assert!(app.studio().project().dangling_lanes().is_empty());
    assert_wrap_refused(&mut app, track_id, id);
    assert!(app.studio().project().dangling_lanes().is_empty());
}

#[test]
fn pv5_04_freezing_a_track_prevents_silent_edits_to_the_live_rack() {
    use purloom_app::studio::FreezeOptions;
    use purloom_core::{DeviceId, TrackId};
    let (mut app, owner_id) = fx_dock();
    let node_id = add_processor(&mut app, owner_id, 1, "purloom.lowpass");
    let track = TrackId(app.vm().selected_track_id);
    let gain = fx_matrix(&app, owner_id).layers[1].gain_node_id.unwrap();
    let original = app
        .studio()
        .project()
        .device(DeviceId(owner_id))
        .unwrap()
        .clone();
    let audio = render_mix(app.studio(), 24_000);
    app.studio_mut()
        .freeze_track(track, FreezeOptions::default().with_tail_seconds(0.0))
        .unwrap();
    app.tick();
    assert!(app.studio().is_track_frozen(track));
    let history = app.studio().history().undo_len();
    let frozen = app
        .studio()
        .project()
        .device(DeviceId(owner_id))
        .unwrap()
        .clone();
    for action in [
        V2Action::ToggleContainerCellBypass { owner_id, node_id },
        V2Action::AppendContainerSerialStage {
            owner_id,
            layer_index: 1,
            module_kind: "purloom.peq".into(),
        },
        V2Action::AddContainerParallelLayer {
            owner_id,
            module_kind: String::new(),
        },
        V2Action::RemoveContainerCell { owner_id, node_id },
        V2Action::ToggleDeviceBypass(owner_id),
        V2Action::SetDeviceParam {
            device_id: gain,
            param_id: 0,
            param_key: "gain_db".into(),
            value: 0.33,
            phase: purloom_features::ControlPhase::End,
        },
    ] {
        app.dispatch(std::slice::from_ref(&action));
        assert_eq!(
            app.studio().history().undo_len(),
            history,
            "edited a frozen rack with {action:?}"
        );
        assert_eq!(
            app.studio().project().device(DeviceId(owner_id)),
            Some(&frozen)
        );
    }
    app.studio_mut().unfreeze_track(track).unwrap();
    app.tick();
    assert_eq!(
        app.studio().project().device(DeviceId(owner_id)),
        Some(&original)
    );
    assert_same_signal(&audio, &render_mix(app.studio(), 24_000));
}

fn isolated_instrument() -> (SilentE2eApp, purloom_core::DeviceId) {
    use purloom_core::{ClipId, Command, DeviceId, NewNote, Tempo, TempoMap, Tick, TrackId};
    let mut app = SilentE2eApp::new();
    app.set_viewport(1280, 720, 1.0);
    let ws = &mut app.workbench_mut().workspace;
    ws.reduced_motion = true;
    ws.left_open = false;
    ws.right_open = false;
    ws.bottom_open = true;
    ws.bottom_tab = purloom_ui_core::BottomTab::Devices;
    ws.bottom_height = 264.0;
    app.dispatch(&[V2Action::AddTrack {
        kind: purloom_features::TrackKindVm::Midi,
        name: Some("Lead".into()),
    }]);
    let track = app.vm().selected_track_id;
    app.studio_mut().commit(Command::SetTempoMap {
        tempo_map: TempoMap::constant(Tempo::DEFAULT),
    });
    let applied = app.studio_mut().commit(Command::AddNoteClip {
        track: TrackId(track),
        start: Tick(0),
        length: Tick(3840),
    });
    assert!(applied.changed);
    let clip = ClipId(applied.changes.created[0]);
    assert!(
        app.studio_mut()
            .commit(Command::AddNotes {
                clip,
                notes: vec![NewNote {
                    start: Tick(0),
                    length: Tick(120),
                    key: 69,
                    velocity: 100
                }],
            })
            .changed
    );
    app.dispatch(&[
        V2Action::SelectTrack(track),
        V2Action::SelectClip(clip.0),
        V2Action::ToggleTrackSolo(track),
        V2Action::SetTrackGainDb {
            track_id: track,
            db: -18.0,
            phase: purloom_features::ControlPhase::End,
        },
        V2Action::AddDevice {
            track_id: track,
            kind: "purloom.instrument-layer".into(),
        },
    ]);
    app.tick();
    let owner = DeviceId(app.vm().selected_device_id);
    assert_eq!(
        app.studio()
            .project()
            .device(owner)
            .unwrap()
            .inner
            .as_ref()
            .unwrap()
            .name,
        "Instrument Layer"
    );
    (app, owner)
}

#[test]
fn pv5_04_instrument_layer_listens_only_to_its_wired_output() {
    use purloom_core::Command;
    let (mut app, owner) = isolated_instrument();
    let output = app
        .studio()
        .project()
        .device(owner)
        .unwrap()
        .inner
        .as_ref()
        .unwrap()
        .wires
        .iter()
        .find(|w| w.to.node.is_none() && w.to.key.as_str() == "audio_out")
        .unwrap()
        .id;
    let audible = render_mix(app.studio(), 0);
    assert!(
        rms(&audible) > 0.00001,
        "the soloed instrument must actually sound"
    );
    assert!(
        app.studio_mut()
            .commit(Command::SetWireAmount {
                id: output,
                amount: 0.0
            })
            .changed
    );
    let muted = render_mix(app.studio(), 0);
    assert!(
        rms(&muted) < 1e-7,
        "upstream devices leak past the muted output: RMS {} → {}",
        rms(&audible),
        rms(&muted)
    );
    app.dispatch(&[V2Action::Undo]);
    assert_same_signal(&audible, &render_mix(app.studio(), 0));
}

#[test]
fn pv5_04_instrument_layer_new_voice_follows_the_filter_and_release() {
    let (mut app, owner) = isolated_instrument();
    let before = render_mix(app.studio(), 0);
    let history = app.studio().history().undo_len();
    let add = device_dock::ID_CONTAINER_ADD_LAYER_BASE.child(owner.0);
    let clip = app.vm().selected_clip_id;
    let initial_target = fx_matrix(&app, owner.0).voice_target.unwrap();
    app.dispatch(&[V2Action::AddContainerParallelLayer {
        owner_id: owner.0,
        module_kind: String::new(),
    }]);
    assert_eq!(
        app.studio().history().undo_len(),
        history,
        "must not choose an oscillator for the player"
    );
    app.click_widget(add);
    app.tick();
    assert!(
        app.hit_rect(LAYER_FX_ITEM.child(3)).is_some(),
        "choose a waveform before changing the sound"
    );
    app.press_key(Key::Escape, Modifiers::default());
    app.tick();
    assert_eq!(app.workbench().focused_widget(), Some(add));
    assert_eq!(app.studio().history().undo_len(), history);
    app.press_key(Key::Enter, Modifiers::default());
    app.tick();
    app.click_widget(LAYER_FX_ITEM.child(0));
    app.tick();
    assert_eq!(app.vm().selected_clip_id, clip);
    assert_eq!(app.vm().selected_device_id, owner.0);
    let rack = fx_matrix(&app, owner.0);
    assert_eq!(rack.layers.len(), 3);
    assert_ne!(rack.voice_target, Some(initial_target));
    assert_eq!(rack.layers[2].cells[0].label, "正弦波");
    let gain = rack.layers[2].gain_node_id.unwrap();
    assert!(app
        .hit_rect(device_dock::ID_CONTAINER_LAYER_GAIN_BASE.child((owner.0 << 24) ^ gain))
        .is_some());
    app.dispatch(&[V2Action::AddContainerVoice {
        owner_id: owner.0,
        target: initial_target,
        wave: purloom_widgets::OscWave::Triangle,
    }]);
    assert_eq!(app.studio().history().undo_len(), history + 1);
    let after = render_mix(app.studio(), 0);
    let diff: Vec<_> = after.iter().zip(&before).map(|(b, a)| b - a).collect();
    let held = rms(&diff[2048..5600]);
    let released = rms(&diff[9000..10200]);
    assert!(held > 1e-4, "new voice made no sound: held={held}");
    assert!(
        released < held * 0.05,
        "new voice bypassed ADSR: held={held} release={released}"
    );
    assert!(rms(&diff[14800..]) < 1e-6);
    app.dispatch(&[V2Action::SetDeviceParam {
        device_id: gain,
        param_id: 0,
        param_key: "gain_db".into(),
        value: 0.0,
        phase: purloom_features::ControlPhase::End,
    }]);
    assert_same_signal(&before, &render_mix(app.studio(), 0));
    app.dispatch(&[V2Action::Undo]);
    assert_same_signal(&after, &render_mix(app.studio(), 0));
    app.dispatch(&[V2Action::Undo]);
    assert_same_signal(&before, &render_mix(app.studio(), 0));
    app.dispatch(&[V2Action::Redo, V2Action::Save]);
    assert!(app.pump_until(std::time::Duration::from_secs(3), |a| !a.vm().is_dirty));
    let reopened = purloom_app::studio::Studio::open_folder(
        app.studio().folder().unwrap(),
        purloom_app::studio::Services::headless(),
    )
    .unwrap();
    assert_same_signal(&after, &render_mix(&reopened, 0));
}

#[test]
fn pv5_04_instrument_layer_retains_note_input_when_its_event_wire_is_implicit() {
    let (mut app, owner) = isolated_instrument();
    let before = render_mix(app.studio(), 0);
    assert!(rms(&before) > 1e-4);
    let id = app
        .studio()
        .project()
        .device(owner)
        .unwrap()
        .inner
        .as_ref()
        .unwrap()
        .wires
        .iter()
        .find(|w| w.from.node.is_none() && w.from.key.as_str() == "notes")
        .unwrap()
        .id;
    assert!(
        app.studio_mut()
            .commit(purloom_core::Command::Disconnect { id })
            .changed
    );
    assert_same_signal(&before, &render_mix(app.studio(), 0));
}

#[test]
fn pv5_04_instrument_layer_cannot_add_an_invisible_voice_on_a_second_event_input() {
    use purloom_core::{Command, DeviceId, End, ModuleKind, ParamKey};
    let (mut app, owner) = isolated_instrument();
    let target = fx_matrix(&app, owner.0).voice_target.unwrap();
    let second = DeviceId(app.studio().project().next_id());
    assert!(
        app.studio_mut()
            .commit(Command::Batch(vec![
                Command::AddNode {
                    owner,
                    kind: ModuleKind::new("purloom.note").unwrap(),
                    module_version: 1,
                    params: Default::default(),
                    inner: None
                },
                Command::Connect {
                    owner,
                    from: End {
                        node: None,
                        key: ParamKey::new("notes").unwrap()
                    },
                    to: End {
                        node: Some(second),
                        key: ParamKey::new("events").unwrap()
                    },
                    amount: 1.0
                }
            ]))
            .changed
    );
    let history = app.studio().history().undo_len();
    app.dispatch(&[V2Action::AddContainerVoice {
        owner_id: owner.0,
        target,
        wave: purloom_widgets::OscWave::Saw,
    }]);
    app.tick();
    assert_eq!(app.studio().history().undo_len(), history);
    assert!(fx_matrix(&app, owner.0).voice_target.is_none());
    assert!(app
        .hit_rect(device_dock::ID_CONTAINER_ADD_LAYER_BASE.child(owner.0))
        .is_none());
}

#[test]
fn pv5_04_instrument_layer_mixes_both_original_voices_at_their_own_levels() {
    let (mut app, owner) = isolated_instrument();
    let before = render_mix(app.studio(), 0);
    let rack = fx_matrix(&app, owner.0);
    let ids: Vec<_> = rack
        .layers
        .iter()
        .map(|l| l.gain_node_id.expect("each source needs its own level"))
        .collect();
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
    let controls = &app
        .vm()
        .devices
        .iter()
        .find(|d| d.id == owner.0)
        .unwrap()
        .params;
    assert!(!controls.iter().any(|p| p.label == "Layer Balance"));
    let history = app.studio().history().undo_len();
    let adjust = |app: &mut SilentE2eApp, index: usize| {
        let knob = device_dock::ID_CONTAINER_LAYER_GAIN_BASE.child((owner.0 << 24) ^ ids[index]);
        app.click_widget_mods(
            knob,
            Modifiers {
                ctrl: true,
                ..Default::default()
            },
        );
        app.type_text("-120");
        app.press_key(Key::Enter, Modifiers::default());
        app.tick();
    };
    adjust(&mut app, 0);
    let second = render_mix(app.studio(), 0);
    assert!(rms(&second) > 1e-4);
    assert_eq!(
        fx_matrix(&app, owner.0).layers[1].gain_norm,
        CONTAINER_UNITY_GAIN_NORM
    );
    adjust(&mut app, 1);
    assert!(rms(&render_mix(app.studio(), 0)) < 1e-7);
    assert_eq!(app.studio().history().undo_len(), history + 2);
    app.dispatch(&[V2Action::Undo]);
    assert_same_signal(&second, &render_mix(app.studio(), 0));
    app.dispatch(&[V2Action::Undo]);
    assert_same_signal(&before, &render_mix(app.studio(), 0));
}

fn tab_to_dock(app: &mut SilentE2eApp, id: WidgetId) {
    let mut seen = BTreeSet::new();
    for _ in 0..400 {
        if app.workbench().focused_widget() == Some(id) {
            return;
        }
        seen.insert(app.workbench().focused_widget().map(|wid| wid.0));
        app.press_key(Key::Tab, Modifiers::default());
    }
    panic!("cannot find {id:?}, hit={:?} selected track={} device={} tab={:?} focusables={} final={:?}",app.hit_rect(id),app.vm().selected_track_id,app.vm().selected_device_id,app.workbench().workspace.bottom_tab,seen.len(),app.workbench().focused_widget());
}

fn show_instrument_clip(app: &mut SilentE2eApp) -> u64 {
    let clip = app.vm().selected_clip_id;
    let arr = arranger::layout_arranger(app.shell_regions().center, app.vm());
    let row = arr
        .rows
        .iter()
        .find(|r| r.track_id == app.vm().selected_track_id && !r.is_auto_lane)
        .unwrap();
    let into_view = (row.lane.center().y - arr.timeline_rect.center().y).max(0.0);
    app.wheel_at(
        Point::new(arr.body_rect.x + 12.0, arr.body_rect.center().y),
        0.0,
        -into_view / 28.0,
    );
    app.tick();
    assert!(
        app.hit_rect(arranger::ID_CLIP_BASE.child(clip)).is_some(),
        "clip hidden: scroll {} wanted {into_view}",
        app.vm().arranger_scroll_y
    );
    app.click_widget(arranger::ID_CLIP_BASE.child(clip));
    app.tick();
    assert_eq!(app.vm().selected_clip_id, clip);
    clip
}

#[test]
fn pv5_04_instrument_layer_choose_a_shape_set_level_then_return_to_the_clip() {
    use purloom_core::DeviceId;
    use purloom_ui_core::BottomTab;
    for (index, (label, norm)) in [
        ("正弦波", 0.0),
        ("三角波", 1.0),
        ("锯齿波", 1.0 / 3.0),
        ("方波", 2.0 / 3.0),
    ]
    .into_iter()
    .enumerate()
    {
        let (mut app, owner) = isolated_instrument();
        if index % 2 == 0 {
            app.workbench_mut().workspace.left_open = true;
            app.workbench_mut().workspace.right_open = true;
            app.set_viewport(960, 600, 1.0);
            app.tick();
        }
        let clip = show_instrument_clip(&mut app);
        if app.workbench().workspace.bottom_tab != BottomTab::Devices {
            app.click_widget(device_dock::ID_TAB_DEVICES);
            app.tick();
        }
        let before = fx_matrix(&app, owner.0).clone();
        let history = app.studio().history().undo_len();
        let add = device_dock::ID_CONTAINER_ADD_LAYER_BASE.child(owner.0);
        tab_to_dock(&mut app, add);
        app.press_key(Key::Enter, Modifiers::default());
        app.tick();
        for _ in 0..index {
            app.press_key(Key::Down, Modifiers::default());
        }
        app.press_key(Key::Enter, Modifiers::default());
        app.tick();
        let layer = &fx_matrix(&app, owner.0).layers[2];
        let node = &layer.cells[0];
        assert_eq!(node.label, label);
        let wave = app
            .studio()
            .project()
            .device(DeviceId(node.node_id))
            .unwrap()
            .params
            .iter()
            .find(|(k, _)| k.as_str() == "wave")
            .unwrap()
            .1;
        assert!((*wave - norm).abs() < 1e-6);
        let gain = device_dock::ID_CONTAINER_LAYER_GAIN_BASE
            .child((owner.0 << 24) ^ layer.gain_node_id.unwrap());
        app.click_widget_mods(
            gain,
            Modifiers {
                ctrl: true,
                ..Default::default()
            },
        );
        app.type_text("-9");
        app.press_key(Key::Enter, Modifiers::default());
        app.tick();
        let current = fx_matrix(&app, owner.0);
        assert!((current.layers[2].gain_norm * 144.0 - 111.0).abs() < 1e-4);
        assert_eq!(&current.layers[..2], &before.layers[..]);
        tab_to_dock(&mut app, device_dock::ID_TAB_CLIP);
        app.press_key(Key::Enter, Modifiers::default());
        app.tick();
        assert_eq!(app.workbench().workspace.bottom_tab, BottomTab::Clip);
        assert_eq!(app.vm().selected_clip_id, clip);
        assert_eq!(app.studio().history().undo_len(), history + 2);
        tab_to_dock(&mut app, device_dock::ID_TAB_DEVICES);
        app.press_key(Key::Enter, Modifiers::default());
        app.tick();
        assert_eq!(app.workbench().workspace.bottom_tab, BottomTab::Devices);
        assert!(app.hit_rect(gain).is_some());
        app.dispatch(&[V2Action::Undo, V2Action::Undo]);
        assert_eq!(fx_matrix(&app, owner.0), &before);
    }
}

#[test]
fn pv5_04_instrument_layer_stages_remain_reachable_with_both_side_panels() {
    let (mut app, owner) = isolated_instrument();
    app.workbench_mut().workspace.left_open = true;
    app.workbench_mut().workspace.right_open = true;
    app.set_viewport(960, 600, 1.0);
    app.tick();
    app.click_widget(device_dock::ID_CONTAINER_ADD_LAYER_BASE.child(owner.0));
    app.tick();
    app.press_key(Key::Down, Modifiers::default());
    app.press_key(Key::Enter, Modifiers::default());
    app.tick();
    assert_eq!(fx_matrix(&app, owner.0).layers[2].cells[0].label, "三角波");
    let layer = (owner.0 << 8) | 2;
    app.click_widget(device_dock::ID_CONTAINER_ADD_STAGE_BASE.child(layer));
    app.tick();
    let rack = fx_matrix(&app, owner.0);
    let cells = &rack.layers[2].cells;
    assert_eq!(cells.len(), 2);
    let first = layer_cell(owner.0, cells[0].node_id);
    let last = layer_cell(owner.0, cells[1].node_id);
    let check = |app: &SilentE2eApp, id| {
        let dock = device_dock::layout_dock_with_state(
            app.shell_regions().bottom.unwrap(),
            app.vm(),
            &app.workbench().workspace,
            &app.workbench().mod_dock,
        );
        let card = dock.cards.iter().find(|c| c.device_id == owner.0).unwrap();
        let matrix = card.container_matrix.as_ref().unwrap();
        assert!(card.knob_rects.len() >= 3);
        let r = app.require_hit(id);
        assert!(
            r.width >= 60.0,
            "stage too narrow: {r:?}, body {:?}",
            dock.body
        );
        assert!(r.x >= dock.body.x && r.right() <= dock.body.right());
        assert!(matrix
            .pagers
            .iter()
            .flat_map(|p| &p.buttons)
            .all(|b| b.1.x >= r.right() || b.1.bottom() <= r.y || b.1.y >= r.bottom()));
        for row in &matrix.rows {
            let gain = row.gain_knob.unwrap().1;
            assert!(gain.right() <= dock.body.right() + 0.01);
        }
    };
    check(&app, first);
    check(&app, last);
    let prev = device_dock::ID_CONTAINER_PREV_STAGES_BASE.child(layer);
    let next = device_dock::ID_CONTAINER_NEXT_STAGES_BASE.child(layer);
    assert!(app.hit_rect(prev).is_none() && app.hit_rect(next).is_none());

    for _ in 0..2 {
        app.click_widget(device_dock::ID_CONTAINER_ADD_STAGE_BASE.child(layer));
        app.tick();
    }
    let rack = fx_matrix(&app, owner.0);
    let cells = &rack.layers[2].cells;
    let count = cells.len();
    assert_eq!(count, 4);
    let last = layer_cell(owner.0, cells[count - 1].node_id);
    check(&app, last);
    for (button, target) in [(prev, first), (next, last)] {
        assert!(app.hit_rect(target).is_none());
        for _ in 1..count {
            app.click_widget(button);
            app.tick();
            if app.hit_rect(target).is_some() {
                break;
            }
        }
        check(&app, target);
    }
}

fn parallel_choice(app: &SilentE2eApp, owner_id: u64) -> V2Action {
    if let Some(target) = fx_matrix(app, owner_id).voice_target {
        V2Action::AddContainerVoice {
            owner_id,
            target,
            wave: purloom_widgets::OscWave::Sine,
        }
    } else {
        V2Action::AddContainerParallelLayer {
            owner_id,
            module_kind: "purloom.peq".into(),
        }
    }
}

fn parallel_rack(instrument: bool) -> (SilentE2eApp, purloom_core::DeviceId) {
    let mut app = SilentE2eApp::new();
    let kind = if instrument {
        "purloom.instrument-layer"
    } else {
        "purloom.fx-layer"
    };
    app.dispatch(&[V2Action::AddDevice {
        track_id: app.vm().selected_track_id,
        kind: kind.into(),
    }]);
    let owner = purloom_core::DeviceId(app.vm().selected_device_id);
    assert_eq!(
        app.studio()
            .project()
            .device(owner)
            .unwrap()
            .inner
            .as_ref()
            .unwrap()
            .name,
        if instrument {
            "Instrument Layer"
        } else {
            "FX Layer"
        }
    );
    (app, owner)
}

#[test]
fn pv5_04_parallel_layer_at_capacity_cannot_leave_an_orphan_or_consume_ids() {
    use purloom_core::{Command, ModuleKind, MAX_SUITE_NODES};
    for instrument in [false, true] {
        let (mut app, owner) = parallel_rack(instrument);
        let count = app
            .studio()
            .project()
            .device(owner)
            .unwrap()
            .inner
            .as_ref()
            .unwrap()
            .nodes
            .len();
        let fill = (count..MAX_SUITE_NODES - 1)
            .map(|_| Command::AddNode {
                owner,
                kind: ModuleKind::new("purloom.gain").unwrap(),
                module_version: 1,
                params: Default::default(),
                inner: None,
            })
            .collect();
        let applied = app.studio_mut().commit(Command::Batch(fill));
        assert!(
            applied.changed,
            "could not fill the rack: {:?}",
            applied.message
        );
        let original = app.studio().project().device(owner).unwrap().clone();
        assert_eq!(
            original.inner.as_ref().unwrap().nodes.len(),
            MAX_SUITE_NODES - 1
        );
        let history = app.studio().history().undo_len();
        let next = app.studio().project().next_id();
        app.dispatch(&[parallel_choice(&app, owner.0)]);
        assert_eq!(
            app.studio().history().undo_len(),
            history,
            "partial edit on instrument={instrument}"
        );
        assert_eq!(app.studio().project().next_id(), next);
        assert_eq!(app.studio().project().device(owner), Some(&original));
    }
}

#[test]
fn pv5_04_parallel_layer_wires_and_all_nodes_are_a_single_undoable_edit() {
    for instrument in [false, true] {
        let (mut app, owner) = parallel_rack(instrument);
        let original = app.studio().project().device(owner).unwrap().clone();
        let before = original.inner.as_ref().unwrap();
        let history = app.studio().history().undo_len();
        app.dispatch(&[parallel_choice(&app, owner.0)]);
        assert_eq!(app.studio().history().undo_len(), history + 1);
        let after = app.studio().project().device(owner).unwrap().clone();
        let rack = after.inner.as_ref().unwrap();
        assert_eq!(
            rack.nodes.len(),
            before.nodes.len() + if instrument { 3 } else { 2 }
        );
        assert_eq!(
            rack.wires.len(),
            before.wires.len() + if instrument { 4 } else { 3 }
        );
        app.dispatch(&[V2Action::Undo]);
        assert_eq!(app.studio().project().device(owner), Some(&original));
        app.dispatch(&[V2Action::Redo]);
        assert_eq!(app.studio().project().device(owner), Some(&after));
    }
}

fn layer_cell(owner: u64, node: u64) -> WidgetId {
    device_dock::ID_CONTAINER_CELL_BASE.child((owner << 24) ^ node)
}

fn add_processor(app: &mut SilentE2eApp, owner: u64, layer: usize, kind: &str) -> u64 {
    app.dispatch(&[V2Action::AppendContainerSerialStage {
        owner_id: owner,
        layer_index: layer,
        module_kind: kind.into(),
    }]);
    fx_matrix(app, owner).layers[layer]
        .cells
        .last()
        .unwrap()
        .node_id
}

fn fx_param_norm(app: &SilentE2eApp, leaf: u64, key: &str) -> f64 {
    app.studio()
        .project()
        .device(purloom_core::DeviceId(leaf))
        .unwrap()
        .params[&purloom_core::ParamKey::new(key).unwrap()]
}

const LAYER_EDITOR: WidgetId = WidgetId::named("shell.inline_numeric_edit");

fn open_fx_field(app: &mut SilentE2eApp, cell: WidgetId, item: u64) {
    app.right_click_widget(cell);
    app.tick();
    assert!(
        app.hit_rect(LAYER_FX_ITEM.child(3)).is_some(),
        "no direct parameter controls on this effect"
    );
    app.click_widget(LAYER_FX_ITEM.child(item));
    app.tick();
    assert_eq!(app.workbench().focused_widget(), Some(LAYER_EDITOR));
}

#[test]
fn pv5_04_layer_notice_never_blocks_the_next_layer_or_an_effect_menu() {
    for (width, height) in [(960, 600), (1280, 720)] {
        let (mut app, owner) = fx_dock();
        let ws = &mut app.workbench_mut().workspace;
        ws.reduced_motion = true;
        ws.left_open = true;
        ws.right_open = true;
        app.set_viewport(width, height, 1.0);
        let node = add_processor(&mut app, owner, 1, "purloom.peq");
        app.workbench_mut().vm.dock_scroll_x = 1e5;
        app.tick();
        let add = device_dock::ID_CONTAINER_ADD_LAYER_BASE.child(owner);
        let notices = WidgetId::named("shell.toast.dismiss");
        let layer_btn = app.require_hit(add);
        let notice = app.require_hit(notices);
        assert!(
            !notice.intersects(layer_btn),
            "notice {notice:?} covered add layer at {width}: {layer_btn:?}"
        );
        app.right_click_widget(layer_cell(owner, node));
        app.tick();
        let remove = app.require_hit(LAYER_FX_ITEM.child(4));
        assert!(
            !app.require_hit(notices).intersects(remove),
            "notice covered Remove at {width}"
        );
        app.press_key(Key::Escape, Modifiers::default());
        app.click_widget(add);
        app.tick();
        assert_eq!(fx_matrix(&app, owner).layers.len(), 3);
        app.click_widget(add);
        app.tick();
        assert_eq!(fx_matrix(&app, owner).layers.len(), 4);
    }
}

#[test]
fn pv5_04_layer_param_set_hz_on_one_filter_and_reopen_the_same_audible_mix() {
    for (w, h) in [(960, 600), (1280, 720)] {
        let (mut app, owner) = fx_dock();
        let track = app.vm().selected_track_id;
        app.dispatch(&[V2Action::ToggleTrackSolo(track)]);
        let first = add_processor(&mut app, owner, 0, "purloom.lowpass");
        let second = add_processor(&mut app, owner, 1, "purloom.lowpass");
        let cell = layer_cell(owner, second);
        let ws = &mut app.workbench_mut().workspace;
        ws.left_open = true;
        ws.right_open = true;
        ws.reduced_motion = true;
        app.set_viewport(w, h, 1.0);
        app.workbench_mut().vm.dock_scroll_x = 1e5;
        app.tick();
        let before = render_mix(app.studio(), 24_000);
        let start = app.studio().history().undo_len();
        let first_val = fx_param_norm(&app, first, "cutoff");
        open_fx_field(&mut app, cell, 1);
        app.type_text("2k");
        app.press_key(Key::Enter, Modifiers::default());
        app.tick();
        assert_eq!(app.workbench().focused_widget(), Some(cell));
        assert_eq!(app.studio().history().undo_len(), start + 1);
        assert_eq!(fx_param_norm(&app, first, "cutoff"), first_val);
        assert!((fx_param_norm(&app, second, "cutoff") - 2.0 / 3.0).abs() < 1e-6);
        let wet = render_mix(app.studio(), 24_000);
        assert_ne!(before, wet);
        app.dispatch(&[V2Action::Undo]);
        assert_same_signal(&before, &render_mix(app.studio(), 24_000));
        open_fx_field(&mut app, cell, 1);
        app.press_key(Key::Enter, Modifiers::default());
        assert!(app.studio().can_redo());
        open_fx_field(&mut app, cell, 1);
        app.type_text("150 Hz");
        app.press_key(Key::Escape, Modifiers::default());
        assert_eq!(app.workbench().focused_widget(), Some(cell));
        assert_eq!(app.studio().history().undo_len(), start);
        assert!(app.studio().can_redo());
        app.dispatch(&[V2Action::Redo, V2Action::Save]);
        assert!(app.pump_until(std::time::Duration::from_secs(3), |a| !a.vm().is_dirty));
        let reopened = purloom_app::studio::Studio::open_folder(
            app.studio().folder().unwrap(),
            purloom_app::studio::Services::headless(),
        )
        .unwrap();
        assert_same_signal(&wet, &render_mix(&reopened, 24_000));
    }
}

#[test]
fn pv5_04_layer_param_keyboard_eq_gain_and_q_use_dsp_domains_not_percent() {
    let (mut app, owner) = fx_dock();
    let peq = add_processor(&mut app, owner, 1, "purloom.peq");
    let cell = layer_cell(owner, peq);
    let before = app.studio().history().undo_len();
    tab_to_dock(&mut app, cell);
    for (item, key, text, want) in [
        (1, "freq", "A4", 22.0_f64.ln() / 1000.0_f64.ln()),
        (2, "gain_db", "6 dB", 0.625),
        (3, "q", "2", 0.5),
    ] {
        app.press_key(Key::Enter, Modifiers::default());
        app.tick();
        assert!(app.hit_rect(LAYER_FX_ITEM.child(4)).is_some());
        for _ in 0..item {
            app.press_key(Key::Down, Modifiers::default());
        }
        app.press_key(Key::Enter, Modifiers::default());
        app.tick();
        assert_eq!(app.workbench().focused_widget(), Some(LAYER_EDITOR));
        app.type_text(text);
        app.press_key(Key::Enter, Modifiers::default());
        app.tick();
        assert_eq!(app.workbench().focused_widget(), Some(cell));
        let actual = fx_param_norm(&app, peq, key);
        assert!(
            (actual - want).abs() < 1e-6,
            "{key} {text} => {actual}, expected {want}"
        );
        assert_eq!(app.studio().history().undo_len(), before + item);
    }
}

fn touch_lane_fixture(
    start: i64,
    end: i64,
    shape: purloom_core::Shape,
) -> (SilentE2eApp, purloom_core::LaneId) {
    use purloom_core::{Command, LanePoint, Target, Tick, TrackId};
    let mut app = SilentE2eApp::new();
    select_midi_clip(&mut app);
    let track = TrackId(app.vm().selected_track_id);
    let target = Target::Gain(track);
    let added = app.studio_mut().commit(Command::AddLane {
        target: target.clone(),
        points: vec![
            LanePoint {
                tick: Tick(start),
                value: 0.0,
                shape,
            },
            LanePoint {
                tick: Tick(end),
                value: 1.0,
                shape: purloom_core::Shape::Linear,
            },
        ],
    });
    assert!(added.changed, "{added:?}");
    let id = app
        .studio()
        .project()
        .lanes_of_target(&target)
        .next()
        .unwrap()
        .id;
    app.app_mut()
        .controller_mut()
        .set_auto_write_mode(purloom_app::studio::AutoWriteMode::Touch);
    (app, id)
}

fn punch_gain_at(app: &mut SilentE2eApp, lane: purloom_core::LaneId, tick: i64, value: f32) {
    let target = app.studio().project().lane(lane).unwrap().target.clone();
    app.app_mut().controller_mut().record_automation_gesture(
        target,
        purloom_core::Tick(tick),
        value,
        purloom_features::ControlPhase::End,
    );
}

#[test]
fn pv5_04_existing_touch_equal_entry_does_not_stretch_the_preceding_ramp() {
    use purloom_core::{Shape, Tick};
    let (mut app, id) = touch_lane_fixture(2121, 2125, Shape::Linear);
    punch_gain_at(&mut app, id, 2124, 0.5);
    let lane = app.studio().project().lane(id).unwrap();
    assert_eq!(lane.value_at(Tick(2124)), Some(0.5));
    assert_eq!(lane.value_at(Tick(2123)), Some(0.5));
    assert_eq!(lane.value_at(Tick(2122)), Some(0.25));
}

#[test]
fn pv5_04_existing_touch_returns_to_a_hold_without_a_ramp_to_the_next_beat() {
    use purloom_core::{Shape, Tick};
    let (mut app, id) = touch_lane_fixture(0, 3840, Shape::Hold);
    let old = app.studio().project().lane(id).unwrap().clone();
    punch_gain_at(&mut app, id, 960, 0.75);
    let lane = app.studio().project().lane(id).unwrap();
    assert_eq!(lane.value_at(Tick(960)), Some(0.75));
    assert_eq!(lane.value_at(Tick(1080)), Some(0.375));
    assert_eq!(lane.value_at(Tick(1200)), Some(0.0));
    assert_eq!(lane.value_at(Tick(3839)), Some(0.0));
    assert_eq!(lane.value_at(Tick(3840)), Some(1.0));
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(app.studio().project().lane(id), Some(&old));
}

#[test]
fn pv5_04_existing_touch_never_compresses_a_prior_s_curve_into_half_the_time() {
    use purloom_core::{Command, SegmentCurve, Shape, Tick};
    let (mut app, id) = touch_lane_fixture(0, 3840, Shape::Linear);
    let target = app.studio().project().lane(id).unwrap().target.clone();
    assert!(
        app.studio_mut()
            .commit(Command::SetSegmentCurve {
                target,
                tick: Tick(0),
                curve: Some(SegmentCurve::SCurve { tension: 1.0 / 3.0 })
            })
            .changed
    );
    let old = app.studio().project().lane(id).unwrap().clone();
    let a = app.studio().project().lane_value_at_curved(id, Tick(960));
    let history = app.studio().history().undo_len();
    punch_gain_at(&mut app, id, 1921, 0.25);
    assert_eq!(
        app.studio().project().lane_value_at_curved(id, Tick(960)),
        a
    );
    assert_eq!(app.studio().project().lane(id), Some(&old));
    assert_eq!(app.studio().history().undo_len(), history);
    assert!(app
        .app()
        .controller()
        .last_error()
        .is_some_and(|error| error.contains("曲线")));
}

#[test]
fn pv5_04_existing_touch_across_tempo_changes_preserves_audio_before_the_punch() {
    use purloom_core::{Command, Shape, Tempo, TempoMap, Tick};
    let (mut app, id) = touch_lane_fixture(0, 3840, Shape::Linear);
    let tempo_map = TempoMap::new(
        Tempo::from_bpm(120).unwrap(),
        &[(Tick(1920), Tempo::from_bpm(60).unwrap())],
    )
    .unwrap();
    assert!(
        app.studio_mut()
            .commit(Command::SetTempoMap { tempo_map })
            .changed
    );
    let prior = render_mix(app.studio(), 24000);
    assert!(rms(&prior) > 1e-6);
    punch_gain_at(&mut app, id, 1921, 0.25);
    let lane = app.studio().project().lane(id).unwrap();
    assert_eq!(lane.value_at(Tick(1921)), Some(0.25));
    assert_same_signal(&prior, &render_mix(app.studio(), 24000));
    let before = lane.points().iter().find(|p| p.tick == Tick(1920)).unwrap();
    assert!((before.value - 1.0 / 3.0).abs() < 1e-6, "{before:?}");
    let after = lane.points().iter().find(|p| p.tick == Tick(2161)).unwrap();
    assert!(
        (after.value - (48000.0 + 241.0 * 50.0) / 144000.0).abs() < 1e-6,
        "{after:?}"
    );
}

fn start_touch_playback(app: &mut SilentE2eApp) -> usize {
    use purloom_app::studio::AutoWriteMode;
    app.app_mut()
        .controller_mut()
        .set_auto_write_mode(AutoWriteMode::Touch);
    let history = app.studio().history().undo_len();
    assert!(app.pump_until(std::time::Duration::from_secs(3), |a| a
        .studio()
        .audio()
        .is_some()));
    app.dispatch(&[V2Action::SetPlayheadTick(1920.0), V2Action::TogglePlay]);
    assert!(app.pump_until(std::time::Duration::from_secs(3), |a| a
        .studio()
        .audio()
        .is_some_and(|s| s.playing)
        && a.studio().playhead_tick().0 > 500));
    history
}

fn check_mixer_touch_drag(cancel: bool) {
    use purloom_core::{Target, Tick, TrackId};
    use purloom_features::{footer, mixer};
    let mut app = SilentE2eApp::new();
    app.click_widget(footer::ID_VIEW_MIX);
    let id = TrackId(app.vm().tracks[0].id);
    let baseline = app.studio().project().track(id).unwrap().mix;
    let original = app.studio().project().lanes().clone();
    let from = app
        .require_hit(mixer::ID_MIX_FADER_BASE.child(id.0))
        .center();
    let to = Point::new(from.x, from.y + 30.0);
    let history = start_touch_playback(&mut app);
    app.drag_hold_from_to(from, to, Modifiers::default());
    app.tick();
    let preview = app.studio().project().track(id).unwrap().mix.gain;
    assert!(preview < baseline.gain, "no live preview: {preview}");
    if cancel {
        app.press_key(Key::Escape, Modifiers::default());
    }
    app.pointer_up(to);
    app.tick();
    app.dispatch(&[V2Action::Stop]);
    if !cancel {
        let lane = app
            .studio()
            .project()
            .lanes()
            .values()
            .find(|l| l.target == Target::Gain(id))
            .unwrap();
        assert!(
            lane.points()
                .iter()
                .any(|p| (p.value - f64::from(preview)).abs() < 1e-5),
            "missing gesture {preview}: {:?}",
            lane.points()
        );
        assert_eq!(
            lane.value_at(Tick::ZERO),
            Some(f64::from(baseline.gain)),
            "preview leaked to tick 0: {:?}",
            lane.points()
        );
        assert_eq!(
            lane.points().last().unwrap().value,
            f64::from(baseline.gain)
        );
        assert_eq!(app.studio().project().track(id).unwrap().mix, baseline);
        assert_eq!(app.studio().history().undo_len(), history + 1);
        app.dispatch(&[V2Action::Undo]);
    } else {
        assert_eq!(
            app.studio().history().undo_len(),
            history,
            "Escape committed a take: {:?}",
            app.studio().project().lanes()
        );
    }
    assert_eq!(app.studio().project().lanes(), &original);
    assert_eq!(app.studio().project().track(id).unwrap().mix, baseline);
}

#[test]
fn pv5_04_mixer_touch_drag_esc_discards_take_and_preview() {
    check_mixer_touch_drag(true);
}

#[test]
fn pv5_04_mixer_touch_drag_restores_static_mix_and_is_one_undo() {
    check_mixer_touch_drag(false);
}

#[test]
fn pv5_04_mixer_touch_stop_while_holding_the_fader_flushes_the_take_only() {
    use purloom_core::{Target, Tick, TrackId};
    use purloom_features::{footer, mixer};
    let mut app = SilentE2eApp::new();
    app.click_widget(footer::ID_VIEW_MIX);
    let id = TrackId(app.vm().tracks[0].id);
    let base = app.studio().project().track(id).unwrap().mix;
    let from = app
        .require_hit(mixer::ID_MIX_FADER_BASE.child(id.0))
        .center();
    let to = Point::new(from.x, from.y + 30.0);
    let history = start_touch_playback(&mut app);
    app.drag_hold_from_to(from, to, Modifiers::default());
    app.tick();
    let preview = app.studio().project().track(id).unwrap().mix.gain;
    assert!(preview < base.gain);
    app.dispatch(&[V2Action::Stop]);
    assert!(app.pump_until(std::time::Duration::from_secs(3), |a| a
        .studio()
        .audio()
        .is_some_and(|s| !s.playing)));
    app.pointer_up(to);
    app.tick();
    let lane = app
        .studio()
        .project()
        .lanes_of_target(&Target::Gain(id))
        .next()
        .cloned()
        .expect("Stop lost a held mixer gesture");
    assert_eq!(
        app.studio().project().track(id).unwrap().mix,
        base,
        "Stop committed the fader preview"
    );
    assert_eq!(lane.value_at(Tick::ZERO), Some(f64::from(base.gain)));
    assert!(lane
        .points()
        .iter()
        .any(|p| (p.value - f64::from(preview)).abs() < 1e-5));
    assert_eq!(app.studio().history().undo_len(), history + 1);
    app.dispatch(&[V2Action::Undo]);
    assert!(app
        .studio()
        .project()
        .lanes_of_target(&Target::Gain(id))
        .next()
        .is_none());
}

#[test]
fn pv5_04_mixer_touch_notice_keeps_each_strips_mute_solo_and_arm_available() {
    use purloom_features::{footer, mixer};
    for (w, h) in [(960, 600), (1280, 720)] {
        let mut app = SilentE2eApp::new();
        app.set_viewport(w, h, 1.0);
        app.click_widget(footer::ID_VIEW_MIX);
        app.app_mut()
            .controller_mut()
            .set_auto_write_mode(purloom_app::studio::AutoWriteMode::Touch);
        app.tick();
        let toast = app.require_hit(WidgetId::named("shell.toast.dismiss"));
        let mut visible = 0;
        for tr in &app.vm().tracks {
            for root in [
                mixer::ID_MIX_MUTE_BASE,
                mixer::ID_MIX_SOLO_BASE,
                mixer::ID_MIX_ARM_BASE,
            ] {
                if let Some(rect) = app.hit_rect(root.child(tr.id)) {
                    visible += 1;
                    assert!(
                        !rect.intersects(toast),
                        "notice {toast:?} blocks {} at {w}: {rect:?}",
                        tr.name
                    );
                }
            }
        }
        assert!(visible >= 6);
        let keys = app.vm().tracks[1].id;
        let mute = mixer::ID_MIX_MUTE_BASE.child(keys);
        let old = app
            .studio()
            .project()
            .track(purloom_core::TrackId(keys))
            .unwrap()
            .mix
            .mute;
        app.click_widget(mute);
        assert_ne!(
            app.studio()
                .project()
                .track(purloom_core::TrackId(keys))
                .unwrap()
                .mix
                .mute,
            old
        );
    }
}

#[test]
fn pv5_04_mixer_inspector_can_select_the_same_four_write_modes_as_the_topbar() {
    use purloom_features::{footer, inspector, topbar::TopBarAutoMode as M};
    let mut app = SilentE2eApp::new();
    app.set_viewport(1280, 720, 1.0);
    app.click_widget(footer::ID_VIEW_MIX);
    let tid = app.vm().selected_track_id;
    for (idx, mode) in [(1, M::Touch), (2, M::Latch), (3, M::Write), (0, M::Read)] {
        app.click_widget(inspector::ID_INSP_AUTO_MODE);
        let item = ID_MENU_ITEM_BASE.child(idx);
        assert!(
            app.hit_rect(item).is_some(),
            "missing {mode:?} in the inspector"
        );
        let step = app.click_widget(item);
        assert!(step
            .frame
            .actions
            .contains(&V2Action::SetAutoWriteMode(mode)));
        assert_eq!(app.vm().selected_track_id, tid);
        assert_eq!(M::from_vm(app.vm()), mode);
        assert_eq!(app.vm().automation_arm, mode != M::Read);
    }
}

fn held_mixer_touch() -> (SilentE2eApp, purloom_core::TrackId, Point, f32, usize) {
    use purloom_features::{footer, mixer};
    let mut app = SilentE2eApp::new_with_dialogs(purloom_app::QueuedV2Dialogs::default());
    app.click_widget(footer::ID_VIEW_MIX);
    let id = purloom_core::TrackId(app.vm().tracks[0].id);
    let gain = app.studio().project().track(id).unwrap().mix.gain;
    let from = app
        .require_hit(mixer::ID_MIX_FADER_BASE.child(id.0))
        .center();
    let to = Point::new(from.x, from.y + 30.0);
    let history = start_touch_playback(&mut app);
    app.drag_hold_from_to(from, to, Modifiers::default());
    app.tick();
    assert!(app.studio().project().track(id).unwrap().mix.gain < gain);
    (app, id, to, gain, history)
}

const PROMPT_SAVE: WidgetId = WidgetId::named("shell.unsaved.save");
const PROMPT_SKIP: WidgetId = WidgetId::named("shell.unsaved.discard");
const PROMPT_CANCEL: WidgetId = WidgetId::named("shell.unsaved.cancel");

fn dirty_interactive_app(folder: Option<std::path::PathBuf>) -> purloom_app::V2HeadlessApp {
    use purloom_app::{studio::Services, V2HeadlessApp};
    let mut app = match folder {
        Some(folder) => V2HeadlessApp::new_starter_in(folder, Services::headless()),
        None => V2HeadlessApp::new_starter(Services::headless()),
    }
    .unwrap()
    .with_dialogs(Box::new(purloom_app::lifecycle::NativeV2Dialogs));
    app.dispatch_actions(&[V2Action::SetBpm {
        bpm: 143.0,
        phase: purloom_features::ControlPhase::End,
    }]);
    assert!(app.studio().is_dirty());
    app.tick(960, 600, 1.0, 0.016, &[], 0.01);
    app
}

fn click_prompt(app: &mut purloom_app::V2HeadlessApp, id: WidgetId) {
    let pos = app
        .workbench()
        .hit_stack()
        .get(id)
        .expect("missing interactive button")
        .rect
        .center();
    app.tick(
        960,
        600,
        1.0,
        0.016,
        &dialog_click(pos, PointerButton::Primary),
        0.13,
    );
}

fn await_document(
    app: &mut purloom_app::V2HeadlessApp,
    ok: impl Fn(&purloom_app::V2HeadlessApp) -> bool,
) {
    let t = std::time::Instant::now();
    while !ok(app) && t.elapsed() < std::time::Duration::from_secs(3) {
        app.poll_and_sync(0.20 + t.elapsed().as_secs_f64());
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(
        ok(app),
        "project operation did not complete: {:?}",
        app.notices()
    );
}

#[test]
fn pv5_04_unsaved_close_asks_and_cancel_or_escape_preserve_the_edit() {
    let d = crate::harness::TempDir::new("unsaved-close");
    let mut app = dirty_interactive_app(Some(d.child("song")));
    let n = app.studio().history().undo_len();
    click_prompt(&mut app, purloom_features::topbar::ID_WIN_CLOSE);
    assert!(
        !app.window_state().2,
        "native host silently discarded a dirty project"
    );
    assert!(app
        .workbench()
        .hit_stack()
        .get(purloom_features::topbar::ID_PLAY)
        .is_none());
    assert!(app.workbench().hit_stack().get(PROMPT_SAVE).is_some());
    assert!(app.workbench().hit_stack().get(PROMPT_SKIP).is_some());
    app.dispatch_actions(&[V2Action::CloseWindow, V2Action::Undo]);
    click_prompt(&mut app, PROMPT_CANCEL);
    assert!(app.workbench().active_dialog.is_none());
    assert!(app.studio().is_dirty() && app.studio().is_open() && !app.window_state().2);
    app.dispatch_actions(&[V2Action::CloseWindow]);
    app.tick(960, 600, 1.0, 0.016, &[], 0.18);
    let ev = |key| InputEvent::Key {
        key,
        mods: Modifiers::default(),
    };
    let out = app.tick(
        960,
        600,
        1.0,
        0.016,
        &[ev(Key::Space), ev(Key::Escape), ev(Key::Space)],
        0.2,
    );
    assert!(!out.frame.actions.contains(&V2Action::TogglePlay));
    assert_eq!(n, app.studio().history().undo_len());
    assert!(app.studio().is_dirty() && app.studio().is_open() && !app.window_state().2);
    assert!(app.workbench().active_dialog.is_none());
    assert!(app
        .workbench()
        .hit_stack()
        .get(purloom_features::topbar::ID_PLAY)
        .is_some());
}

fn dialog_click(pos: Point, button: PointerButton) -> [InputEvent; 3] {
    [
        InputEvent::PointerMove { pos, time: 0.10 },
        InputEvent::PointerDown {
            pos,
            button,
            mods: Modifiers::default(),
            time: 0.11,
        },
        InputEvent::PointerUp {
            pos,
            button,
            time: 0.12,
        },
    ]
}

#[test]
fn pv5_04_unsaved_pending_click_cannot_discard_before_the_first_painted_prompt() {
    let d = crate::harness::TempDir::new("unsaved-stale-click");
    let mut app = dirty_interactive_app(Some(d.child("song")));
    app.dispatch_actions(&[V2Action::CloseWindow]);
    app.tick(960, 600, 1.0, 0.016, &[], 0.02);
    let skip = app
        .workbench()
        .hit_stack()
        .get(PROMPT_SKIP)
        .unwrap()
        .rect
        .center();
    click_prompt(&mut app, PROMPT_CANCEL);
    app.dispatch_actions(&[V2Action::CloseWindow]);
    app.tick(
        960,
        600,
        1.0,
        0.016,
        &dialog_click(skip, PointerButton::Primary),
        0.15,
    );
    assert!(app.studio().is_dirty() && !app.window_state().2);
    click_prompt(&mut app, PROMPT_CANCEL);
    assert!(app.workbench().active_dialog.is_none());
}

#[test]
fn pv5_04_unsaved_secondary_click_then_space_never_discards() {
    for button in [PointerButton::Secondary, PointerButton::Middle] {
        let d = crate::harness::TempDir::new("unsaved-buttons");
        let mut app = dirty_interactive_app(Some(d.child("song")));
        app.dispatch_actions(&[V2Action::CloseWindow]);
        app.tick(960, 600, 1.0, 0.016, &[], 0.02);
        let skip = app
            .workbench()
            .hit_stack()
            .get(PROMPT_SKIP)
            .unwrap()
            .rect
            .center();
        app.tick(960, 600, 1.0, 0.016, &dialog_click(skip, button), 0.15);
        app.tick(
            960,
            600,
            1.0,
            0.016,
            &[InputEvent::Key {
                key: Key::Space,
                mods: Modifiers::default(),
            }],
            0.16,
        );
        assert!(
            app.studio().is_dirty() && !app.window_state().2,
            "{button:?} focused discard"
        );
        let cancel = |key| InputEvent::Key {
            key,
            mods: Modifiers::default(),
        };
        app.tick(
            960,
            600,
            1.0,
            0.016,
            &[cancel(Key::Tab), cancel(Key::Tab), cancel(Key::Enter)],
            0.17,
        );
        assert!(
            app.studio().is_dirty()
                && !app.window_state().2
                && app.workbench().active_dialog.is_none()
        );
    }
}

#[test]
fn pv5_04_unsaved_same_frame_topbar_close_cannot_also_start_a_folder_picker() {
    let mut app = dirty_interactive_app(None);
    let p = app
        .workbench()
        .hit_stack()
        .get(purloom_features::topbar::ID_WIN_CLOSE)
        .unwrap()
        .rect
        .center();
    let mut events = dialog_click(p, PointerButton::Primary).to_vec();
    events.push(InputEvent::Key {
        key: Key::Char('s'),
        mods: Modifiers {
            ctrl: true,
            shift: true,
            ..Default::default()
        },
    });
    let out = app
        .workbench_mut()
        .frame_physical(960, 600, 1.0, 0.016, &events);
    assert_eq!(out.actions, vec![V2Action::CloseWindow]);
}

#[test]
fn pv5_04_unsaved_starter_cannot_overwrite_another_song_on_close() {
    let d = crate::harness::TempDir::new("unsaved-occupied");
    let other = d.child("other");
    drop(SilentE2eApp::new_in(other.clone(), None));
    let mut app = dirty_interactive_app(None);
    app.dispatch_actions(&[V2Action::CloseWindow]);
    app.tick(960, 600, 1.0, 0.016, &[], 0.02);
    let save = app
        .workbench()
        .hit_stack()
        .get(PROMPT_SAVE)
        .unwrap()
        .rect
        .center();
    let out = app.workbench_mut().frame_physical(
        960,
        600,
        1.0,
        0.016,
        &dialog_click(save, PointerButton::Primary),
    );
    assert_eq!(out.actions, vec![V2Action::SaveAs { folder: None }]);
    app.dispatch_actions(&[V2Action::SaveAs {
        folder: Some(other.clone()),
    }]);
    assert!(app.studio().is_dirty() && !app.window_state().2);
    assert!(app.studio().question().is_some());
    let unchanged = SilentE2eApp::open_folder(&other).unwrap();
    assert!((unchanged.vm().bpm - 120.0).abs() < 0.01);
    click_prompt(&mut app, PROMPT_CANCEL);
}

#[test]
fn pv5_04_unsaved_save_or_discard_closes_only_on_the_chosen_path() {
    for (button, expected) in [(PROMPT_SAVE, 143.0), (PROMPT_SKIP, 120.0)] {
        let d = crate::harness::TempDir::new("unsaved-choice");
        let folder = d.child("song");
        let mut app = dirty_interactive_app(Some(folder.clone()));
        app.dispatch_actions(&[V2Action::CloseWindow]);
        app.tick(960, 600, 1.0, 0.016, &[], 0.02);
        assert!(!app.window_state().2);
        click_prompt(&mut app, button);
        await_document(&mut app, |a| a.window_state().2);
        drop(app);
        let saved = SilentE2eApp::open_folder(&folder).unwrap();
        assert!((saved.vm().bpm - expected).abs() < 0.01);
    }
}

#[test]
fn pv5_04_native_archive_keeps_its_name_and_asks_where_to_keep_the_editable_copy() {
    use purloom_app::{lifecycle::NativeV2Dialogs, studio::Services, V2HeadlessApp};

    let d = crate::harness::TempDir::new("imported-workspace");
    let source = d.child("弦乐 idea.dawproject");
    let destination = d.child("Orchestra");
    let mut exporter = dirty_interactive_app(None);
    exporter.dispatch_actions(&[V2Action::ExportDawproject {
        path: Some(source.clone()),
    }]);
    let archive = std::fs::read(&source).unwrap();
    drop(exporter);
    let mut app = V2HeadlessApp::new_starter(Services::headless())
        .unwrap()
        .with_dialogs(Box::new(NativeV2Dialogs));
    app.dispatch_actions(&[V2Action::ImportDawproject {
        path: Some(source.clone()),
    }]);
    assert_eq!(app.vm().project_title, "弦乐 idea");
    assert!(app.vm().is_dirty && app.studio().is_dirty());
    let temporary = app.studio().folder().unwrap().to_path_buf();
    app.dispatch_actions(&[V2Action::CloseWindow]);
    app.tick(960, 600, 1.0, 0.016, &[], 0.1);
    assert!(app.studio().question().is_some() && !app.window_state().2);
    click_prompt(&mut app, PROMPT_CANCEL);
    assert!(temporary.is_dir() && app.studio().is_dirty());
    app.dispatch_actions(&[V2Action::SaveAs {
        folder: Some(destination.clone()),
    }]);
    assert_eq!(app.vm().project_title, "Orchestra");
    assert!(!app.studio().is_dirty());
    assert_eq!(std::fs::read(&source).unwrap(), archive);
    drop(app);
    assert!(!temporary.parent().unwrap().exists());
    let reopened = SilentE2eApp::open_folder(&destination).unwrap();
    assert!((reopened.vm().bpm - 143.0).abs() < 0.01);
}

#[test]
fn pv5_04_native_export_never_replaces_an_existing_mix_or_source() {
    let d = crate::harness::TempDir::new("export-existing");
    for name in [
        "mix.wav",
        "notes.mid",
        "notes.ump",
        "exchange.dawproject",
        "project.purloom",
    ] {
        let mut app = dirty_interactive_app(None);
        let file = d.child(name);
        std::fs::write(&file, b"keep original").unwrap();
        let path = Some(file.clone());
        let action = if name.ends_with(".wav") {
            V2Action::ExportWav { path }
        } else if name.ends_with(".dawproject") {
            V2Action::ExportDawproject { path }
        } else {
            V2Action::ExportMidi { path }
        };
        app.dispatch_actions(&[action]);
        assert!(app.studio().export_progress().is_none(), "{name}");
        assert_eq!(std::fs::read(&file).unwrap(), b"keep original", "{name}");
        assert!(app.controller().last_error().is_some(), "{name}");
        assert!(app.studio().is_dirty());
    }
}

#[test]
fn pv5_04_native_export_wont_put_the_delivery_in_temporary_or_recovery_storage() {
    let d = crate::harness::TempDir::new("export-disposable");
    let mut app = dirty_interactive_app(None);
    let scratch = app.studio().folder().unwrap().to_owned();
    let recovery = d.child(".purloom-recovery");
    std::fs::create_dir_all(&recovery).unwrap();
    let targets = [
        scratch.join("lost.mid"),
        recovery.join("lost.mid"),
        d.child("wrong.wav"),
    ];
    #[cfg(unix)]
    {
        let alias = d.child("alias");
        std::os::unix::fs::symlink(&scratch, &alias).unwrap();
        let output = alias.join("lost.mid");
        app.dispatch_actions(&[V2Action::ExportMidi {
            path: Some(output.clone()),
        }]);
        assert!(!output.exists());
    }
    for target in targets {
        app.dispatch_actions(&[V2Action::ExportMidi {
            path: Some(target.clone()),
        }]);
        assert!(!target.exists(), "unexpected output: {}", target.display());
        assert!(app.controller().last_error().is_some());
    }
}

#[test]
fn pv5_04_native_export_roundtrips_smf_ump_and_archive_without_temp_collisions() {
    let d = crate::harness::TempDir::new("export-encode");
    let mid = d.child("演奏.mid");
    let ump = d.child("expression.UMP");
    let archive = d.child("take.dawproject");
    let other = d.child("take.dawproject.dawproject.tmp");
    std::fs::write(&other, b"other bounce").unwrap();
    let mut app = dirty_interactive_app(None);
    app.dispatch_actions(&[
        V2Action::ExportMidi {
            path: Some(d.child("演奏")),
        },
        V2Action::ExportMidi {
            path: Some(ump.clone()),
        },
        V2Action::ExportDawproject {
            path: Some(archive.clone()),
        },
    ]);
    assert!(mid.exists(), "{:?}", app.notices());
    assert_eq!(std::fs::read(&other).unwrap(), b"other bounce");
    drop(app);
    use purloom_app::studio::Studio;
    assert!(Studio::import_smf(&mid, &Default::default()).is_ok());
    assert!(Studio::import_ump(&ump).is_ok());
    let (saved, _) = Studio::import_dawproject(&archive).unwrap();
    assert!((saved.tempo_map().tempo_at(purloom_core::Tick(0)).bpm() - 143.0).abs() < 0.01);
}

#[test]
fn pv5_04_unsaved_open_from_the_demo_enables_recovery_for_the_real_song() {
    use purloom_app::studio::{RecoveryProbe, Studio};

    let d = crate::harness::TempDir::new("unsaved-from-demo");
    let next = d.child("latest-take");
    drop(SilentE2eApp::new_in(next.clone(), None));
    let mut app = dirty_interactive_app(None);
    app.dispatch_actions(&[V2Action::OpenProject {
        folder: Some(next.clone()),
    }]);
    app.tick(960, 600, 1.0, 0.016, &[], 0.02);
    click_prompt(&mut app, PROMPT_SKIP);
    await_document(&mut app, |a| a.studio().folder() == Some(next.as_path()));
    app.dispatch_actions(&[V2Action::SetBpm {
        bpm: 151.0,
        phase: purloom_features::ControlPhase::End,
    }]);
    assert!(app.studio().is_dirty());
    app.poll_and_sync(61.0);
    await_document(&mut app, |_| {
        matches!(Studio::probe_recovery(&next), RecoveryProbe::Available(_))
    });
    let take = Studio::recover_from_journal(&next).unwrap();
    assert!(
        (take
            .project
            .tempo_map()
            .tempo_at(purloom_core::Tick(0))
            .bpm()
            - 151.0)
            .abs()
            < 0.01
    );
    let unchanged = SilentE2eApp::open_folder(&next).unwrap();
    assert!((unchanged.vm().bpm - 120.0).abs() < 0.01);
}

#[test]
fn pv5_04_unsaved_new_and_open_never_switch_into_the_demo_cleanup_tree() {
    for new in [true, false] {
        let mut app = dirty_interactive_app(None);
        let scratch = app.studio().folder().unwrap().to_owned();
        let nested = scratch.join("another-take");
        let request = if new {
            V2Action::NewProject {
                folder: Some(nested.clone()),
            }
        } else {
            V2Action::OpenProject {
                folder: Some(scratch.clone()),
            }
        };
        app.dispatch_actions(&[request]);
        assert!(
            app.studio().question().is_none(),
            "offered a destination inside the disposable project"
        );
        assert!(app.controller().last_error().is_some());
        assert!(!nested.exists());
        assert!(app.studio().is_dirty());
        assert_eq!(app.studio().folder(), Some(scratch.as_path()));
    }
}

#[test]
fn pv5_04_unsaved_new_and_open_wait_for_the_answer_then_resume_the_original_request() {
    for new in [false, true] {
        let d = crate::harness::TempDir::new("unsaved-switch");
        let old = d.child("song");
        let next = d.child("other");
        let mut app = dirty_interactive_app(Some(old.clone()));
        let request = if new {
            V2Action::NewProject {
                folder: Some(next.clone()),
            }
        } else {
            drop(SilentE2eApp::new_in(next.clone(), None));
            V2Action::OpenProject {
                folder: Some(next.clone()),
            }
        };
        app.dispatch_actions(std::slice::from_ref(&request));
        app.tick(960, 600, 1.0, 0.016, &[], 0.02);
        assert!(!app.studio().jobs().opening);
        assert_eq!(app.studio().folder(), Some(old.as_path()));
        click_prompt(&mut app, PROMPT_CANCEL);
        assert!(app.studio().is_dirty() && !app.window_state().2);
        app.dispatch_actions(&[request]);
        app.tick(960, 600, 1.0, 0.016, &[], 0.14);
        click_prompt(&mut app, PROMPT_SAVE);
        await_document(&mut app, |a| a.studio().folder() == Some(next.as_path()));
        assert!(!app.window_state().2 && app.workbench().active_dialog.is_none());
        let saved = SilentE2eApp::open_folder(&old).unwrap();
        assert!((saved.vm().bpm - 143.0).abs() < 0.01);
    }
}

#[test]
fn pv5_04_unsaved_starter_close_cannot_commit_to_a_disposable_directory() {
    let d = crate::harness::TempDir::new("unsaved-owned");
    let next = d.child("real-project");
    let mut app = dirty_interactive_app(None);
    let scratch = app.studio().folder().unwrap().to_owned();
    app.dispatch_actions(&[V2Action::CloseWindow]);
    app.tick(960, 600, 1.0, 0.016, &[], 0.02);
    assert!(!app.window_state().2 && app.studio().is_dirty());
    app.dispatch_actions(&[V2Action::SaveAs {
        folder: Some(scratch.join("nested")),
    }]);
    assert!(app.studio().is_dirty() && !app.window_state().2);
    assert!(!scratch.join("nested").exists());
    app.dispatch_actions(&[V2Action::SaveAs {
        folder: Some(next.clone()),
    }]);
    await_document(&mut app, |a| a.window_state().2);
    drop(app);
    let saved = SilentE2eApp::open_folder(&next).unwrap();
    assert!((saved.vm().bpm - 143.0).abs() < 0.01);
}

#[test]
fn pv5_04_mixer_touch_cancel_close_finishes_the_take_not_the_static_mix() {
    let (mut app, id, to, gain, history) = held_mixer_touch();
    app.app_mut()
        .controller_mut()
        .set_unsaved_choice(purloom_app::lifecycle::Choice::Cancel);
    app.dispatch(&[V2Action::CloseWindow]);
    assert!(app.studio().is_open() && !app.app().controller().should_close());
    app.pointer_up(to);
    app.dispatch(&[V2Action::Stop]);
    assert_eq!(app.studio().project().track(id).unwrap().mix.gain, gain);
    assert_eq!(app.studio().history().undo_len(), history + 1);
    assert_eq!(
        app.studio()
            .project()
            .lanes_of_target(&purloom_core::Target::Gain(id))
            .count(),
        1
    );
}

#[test]
fn pv5_04_mixer_close_during_pending_save_never_skips_the_save_result() {
    let mut app = SilentE2eApp::new();
    app.dispatch(&[V2Action::SetBpm {
        bpm: 143.0,
        phase: purloom_features::ControlPhase::End,
    }]);
    app.app_mut().dispatch_actions(&[V2Action::Save]);
    assert!(app.studio().jobs().saving);
    app.app_mut().dispatch_actions(&[V2Action::CloseWindow]);
    assert!(
        !app.app().controller().should_close(),
        "exited while save was still running"
    );
    assert!(app.pump_until(std::time::Duration::from_secs(3), |a| !a
        .studio()
        .jobs()
        .saving));
    assert!(!app.studio().is_dirty());
    app.dispatch(&[V2Action::CloseWindow]);
    assert!(app.app().controller().should_close());
}

fn verify_pending_mix_take(mode: purloom_app::studio::AutoWriteMode) {
    use purloom_core::{Addr, DeviceId, ParamKey, Target, Tick, TrackId};
    use purloom_features::ControlPhase;
    let dir = crate::harness::TempDir::new("pending-mix-take");
    let next = dir.child("copy");
    let (mut app, owner) = fx_dock();
    let node = add_processor(&mut app, owner, 1, "purloom.lowpass");
    let gain = Target::Gain(TrackId(app.vm().selected_track_id));
    let cutoff = Target::Param(Addr {
        device: DeviceId(node),
        key: ParamKey::new("cutoff").unwrap(),
    });
    let ctrl = app.app_mut().controller_mut();
    ctrl.set_auto_write_mode(mode);
    for target in [&gain, &cutoff] {
        ctrl.record_automation_gesture(target.clone(), Tick(0), 0.4, ControlPhase::Begin);
        ctrl.record_automation_gesture(target.clone(), Tick(480), 0.8, ControlPhase::End);
    }
    let history = app.studio().history().undo_len();
    let generation = app.studio().generation();
    let save_as = V2Action::SaveAs {
        folder: Some(next.clone()),
    };
    for action in [
        save_as.clone(),
        V2Action::Save,
        V2Action::NewProject {
            folder: Some(next.clone()),
        },
        V2Action::OpenProject {
            folder: Some(next.clone()),
        },
        V2Action::CloseWindow,
    ] {
        app.app_mut().controller_mut().take_notices();
        app.dispatch(&[action]);
        assert_eq!(
            app.studio().generation(),
            generation,
            "dropped the active take"
        );
        assert!(app.studio().is_open() && !app.app().controller().should_close());
        assert!(
            app.studio().is_dirty() && !app.studio().jobs().saving && !app.studio().jobs().opening
        );
        assert_eq!(app.studio().history().undo_len(), history);
        assert!(!next.exists());
        assert!(app
            .app()
            .controller()
            .notices()
            .iter()
            .any(|s| s.contains("停止") && s.contains("自动化")));
    }
    app.dispatch(&[V2Action::Stop]);
    assert_eq!(app.studio().history().undo_len(), history + 1);
    app.dispatch(&[save_as]);
    assert_eq!(app.studio().folder(), Some(next.as_path()));
    let reopened =
        purloom_app::studio::Studio::open_folder(&next, purloom_app::studio::Services::headless())
            .unwrap();
    for target in [&gain, &cutoff] {
        let lane = app
            .studio()
            .project()
            .lanes_of_target(target)
            .next()
            .expect("stopping lost a curve");
        assert!(lane.points().len() >= 2);
        assert_eq!(reopened.project().lane(lane.id), Some(lane));
    }
}

#[test]
fn pv5_04_mixer_latch_pending_take_survives_project_io_then_saves_both_curves() {
    verify_pending_mix_take(purloom_app::studio::AutoWriteMode::Latch);
}

#[test]
fn pv5_04_mixer_write_pending_take_survives_project_io_then_saves_both_curves() {
    verify_pending_mix_take(purloom_app::studio::AutoWriteMode::Write);
}

#[test]
fn pv5_04_mixer_touch_checkpoint_waits_for_a_finished_take() {
    let (mut app, _, to, _, _) = held_mixer_touch();
    assert!(
        !app.studio_mut().checkpoint_if_due(60.0, 15.0),
        "checkpoint captured a live preview"
    );
    app.pointer_up(to);
    app.dispatch(&[V2Action::Stop]);
    assert!(app.pump_until(std::time::Duration::from_secs(3), |a| a
        .studio_mut()
        .checkpoint_if_due(90.0, 15.0)));
}

#[test]
fn pv5_04_mixer_touch_save_under_the_pointer_reopens_the_take_not_the_preview() {
    use purloom_core::{Target, Tick};
    let (mut app, id, to, gain, history) = held_mixer_touch();
    let folder = app.studio().folder().unwrap().to_path_buf();
    app.dispatch(&[V2Action::Save]);
    assert!(app.pump_until(std::time::Duration::from_secs(3), |a| !a
        .studio()
        .is_dirty()));
    let reopened = purloom_app::studio::Studio::open_folder(
        &folder,
        purloom_app::studio::Services::headless(),
    )
    .unwrap();
    assert_eq!(
        reopened.project().track(id).unwrap().mix.gain,
        gain,
        "saved the live fader preview"
    );
    let recorded = reopened
        .project()
        .lanes_of_target(&Target::Gain(id))
        .next()
        .cloned()
        .expect("the saved take is missing");
    assert_eq!(recorded.value_at(Tick(0)), Some(f64::from(gain)));
    app.pointer_up(to);
    app.dispatch(&[V2Action::Stop]);
    assert_eq!(app.studio().project().lane(recorded.id), Some(&recorded));
    assert_eq!(app.studio().history().undo_len(), history + 1);
    assert!(!app.studio().is_dirty());
}

#[test]
fn pv5_04_mixer_touch_cancel_open_preserves_the_take_without_committing_the_preview() {
    let (mut app, id, to, gain, history) = held_mixer_touch();
    let generation = app.studio().generation();
    app.dispatch(&[V2Action::OpenProject { folder: None }]);
    app.pointer_up(to);
    app.dispatch(&[V2Action::Stop]);
    assert_eq!(app.studio().generation(), generation);
    assert_eq!(app.studio().project().track(id).unwrap().mix.gain, gain);
    assert_eq!(app.studio().history().undo_len(), history + 1);
    assert!(app
        .studio()
        .project()
        .lanes_of_target(&purloom_core::Target::Gain(id))
        .next()
        .is_some());
}

fn check_mixer_instant_touch(is_pan: bool) {
    use purloom_core::{Target, Tick, TrackId};
    use purloom_features::{footer, mixer};
    let mut app = SilentE2eApp::new();
    app.click_widget(footer::ID_VIEW_MIX);
    let id = TrackId(app.vm().tracks[0].id);
    let (field, target, text, expected) = if is_pan {
        (
            mixer::ID_MIX_PAN_BASE.child(id.0),
            Target::Pan(id),
            "-0.5",
            -0.5,
        )
    } else {
        (
            mixer::ID_MIX_FADER_BASE.child(id.0),
            Target::Gain(id),
            "-12 dB",
            10.0_f64.powf(-12.0 / 20.0),
        )
    };
    let value = |app: &SilentE2eApp| {
        let track = app.studio().project().track(id).unwrap();
        f64::from(if is_pan {
            track.mix.pan
        } else {
            track.mix.gain
        })
    };
    let base = value(&app);
    let original = app.studio().project().lanes().clone();
    assert!(!original.values().any(|lane| lane.target == target));
    let history = start_touch_playback(&mut app);
    app.click_widget_mods(
        field,
        Modifiers {
            ctrl: true,
            ..Default::default()
        },
    );
    app.tick();
    assert_eq!(app.workbench().focused_widget(), Some(LAYER_EDITOR));
    app.type_text(text);
    app.press_key(Key::Enter, Modifiers::default());
    app.tick();
    app.dispatch(&[V2Action::Stop]);
    let lane = app
        .studio()
        .project()
        .lanes()
        .values()
        .find(|l| l.target == target)
        .unwrap();
    let instant = lane
        .points()
        .iter()
        .find(|p| (p.value - expected).abs() < 1e-6)
        .unwrap()
        .tick;
    assert!(instant.0 > 500);
    for tick in [
        Tick::ZERO,
        Tick(instant.0 - 1),
        Tick(instant.0 + purloom_core::PPQ),
    ] {
        let actual = lane.value_at(tick).unwrap();
        assert!((actual-base).abs()<1e-6,"{target:?} changed outside the punch: {tick:?}, actual={actual}, base={base}, points={:?}",lane.points());
    }
    assert_eq!(value(&app), base);
    assert_eq!(app.studio().history().undo_len(), history + 1);
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(app.studio().project().lanes(), &original);
    assert_eq!(value(&app), base);
}

#[test]
fn pv5_04_mixer_instant_touch_gain_does_not_rewrite_the_entire_track() {
    check_mixer_instant_touch(false);
}

#[test]
fn pv5_04_mixer_instant_touch_pan_does_not_rewrite_the_entire_track() {
    check_mixer_instant_touch(true);
}

#[test]
fn pv5_04_layer_param_first_touch_returns_to_the_original_filter_and_undoes_once() {
    use purloom_app::studio::AutoWriteMode;
    use purloom_core::{Addr, DeviceId, ParamKey, Target, Tick};
    let (mut app, owner) = fx_dock();
    let node = add_processor(&mut app, owner, 1, "purloom.lowpass");
    let target = Target::Param(Addr {
        device: DeviceId(node),
        key: ParamKey::new("cutoff").unwrap(),
    });
    let base = fx_param_norm(&app, node, "cutoff");
    let original = app.studio().project().lanes().clone();
    let before = render_mix(app.studio(), 0);
    app.app_mut()
        .controller_mut()
        .set_auto_write_mode(AutoWriteMode::Touch);
    let history = app.studio().history().undo_len();
    assert!(app.pump_until(std::time::Duration::from_secs(3), |a| a
        .studio()
        .audio()
        .is_some()));
    app.dispatch(&[V2Action::SetPlayheadTick(1920.0), V2Action::TogglePlay]);
    assert!(app.pump_until(std::time::Duration::from_secs(3), |a| a
        .studio()
        .audio()
        .is_some_and(|s| s.playing)
        && a.studio().playhead_tick().0 > 500));
    open_fx_field(&mut app, layer_cell(owner, node), 1);
    app.type_text("2k");
    app.press_key(Key::Enter, Modifiers::default());
    app.tick();
    app.dispatch(&[V2Action::Stop]);
    let lane = app
        .studio()
        .project()
        .lanes()
        .values()
        .find(|lane| lane.target == target)
        .unwrap();
    let instant = lane
        .points()
        .iter()
        .find(|p| (p.value - 2.0 / 3.0).abs() < 1e-6)
        .unwrap()
        .tick;
    assert!(instant.0 > 500);
    for tick in [
        Tick::ZERO,
        Tick(instant.0 - 1),
        Tick(instant.0 + purloom_core::PPQ),
    ] {
        let value = lane.value_at(tick).unwrap();
        assert!((value-base).abs()<1e-6,"Touch changed the filter outside the punch: tick={tick:?}, actual={value}, base={base}, points={:?}",lane.points());
    }
    assert_eq!(fx_param_norm(&app, node, "cutoff"), base);
    assert_eq!(app.studio().history().undo_len(), history + 1);
    assert_same_signal(&before, &render_mix(app.studio(), 0));
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(app.studio().project().lanes(), &original);
    assert_eq!(fx_param_norm(&app, node, "cutoff"), base);
}

#[test]
fn pv5_04_layer_param_q_never_interprets_a_frequency_as_maximum_resonance() {
    let (mut app, owner) = fx_dock();
    for (layer, kind, item) in [(0, "purloom.lowpass", 2), (1, "purloom.peq", 3)] {
        let node = add_processor(&mut app, owner, layer, kind);
        let start = app.studio().edits();
        let cell = layer_cell(owner, node);
        for text in ["2 kHz", "2k", "6 dB", "30%", "NaN", "1e999"] {
            open_fx_field(&mut app, cell, item);
            app.type_text(text);
            app.press_key(Key::Enter, Modifiers::default());
            app.tick();
            assert_eq!(app.studio().edits(), start, "accepted {text:?} as {kind} Q");
            assert_eq!(app.workbench().focused_widget(), Some(LAYER_EDITOR));
            app.press_key(Key::Escape, Modifiers::default());
        }
    }
}

#[test]
fn pv5_04_layer_param_touch_writes_to_an_existing_exposed_lane_not_a_duplicate() {
    use purloom_app::studio::AutoWriteMode;
    use purloom_core::{Addr, Command, DeviceId, Exposed, ParamKey, Target};
    let (mut app, owner) = fx_dock();
    let node = add_processor(&mut app, owner, 1, "purloom.lowpass");
    let key = ParamKey::new("cutoff").unwrap();
    let alias = Target::Param(Addr {
        device: DeviceId(owner),
        key: key.clone(),
    });
    let applied = app.studio_mut().commit(Command::SetExposed {
        owner: DeviceId(owner),
        exposed: vec![Exposed {
            key: key.clone(),
            name: "Cutoff".into(),
            node: DeviceId(node),
            target: key,
        }],
    });
    assert!(applied.changed, "{applied:?}");
    add_cutoff_automation(&mut app, owner);
    let original = app.studio().project().lanes().clone();
    let base = fx_param_norm(&app, node, "cutoff");
    let (&id, _) = original
        .iter()
        .find(|(_, lane)| lane.target == alias)
        .unwrap();
    app.app_mut()
        .controller_mut()
        .set_auto_write_mode(AutoWriteMode::Touch);
    assert!(app.pump_until(std::time::Duration::from_secs(3), |a| a
        .studio()
        .audio()
        .is_some()));
    app.dispatch(&[V2Action::TogglePlay]);
    assert!(app.pump_until(std::time::Duration::from_secs(3), |a| a
        .studio()
        .audio()
        .is_some_and(|s| s.playing)));
    let cell = layer_cell(owner, node);
    open_fx_field(&mut app, cell, 1);
    app.type_text("2k");
    app.press_key(Key::Enter, Modifiers::default());
    app.tick();
    app.dispatch(&[V2Action::Stop]);
    let lanes = app.studio().project().lanes();
    assert_eq!(lanes.len(), original.len());
    assert_eq!(lanes[&id].target, alias);
    assert!(
        lanes[&id]
            .points()
            .iter()
            .any(|p| (p.value - 2.0 / 3.0).abs() < 1e-6),
        "{:?}",
        lanes[&id].points()
    );
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(app.studio().project().lanes(), &original);
    assert_eq!(
        fx_param_norm(&app, node, "cutoff"),
        base,
        "Touch also edited the static filter"
    );
}

#[test]
fn pv5_04_layer_param_discard_invalid_or_obsolete_text_without_overwriting_newer_edits() {
    let (mut app, owner) = fx_dock();
    let node = add_processor(&mut app, owner, 1, "purloom.lowpass");
    let cell = layer_cell(owner, node);
    open_fx_field(&mut app, cell, 1);
    let start = app.studio().edits();
    app.type_text("???");
    app.press_key(Key::Enter, Modifiers::default());
    app.tick();
    assert_eq!(app.workbench().focused_widget(), Some(LAYER_EDITOR));
    assert_eq!(app.studio().edits(), start);
    app.press_key(Key::Escape, Modifiers::default());
    open_fx_field(&mut app, cell, 1);
    app.type_text("200 Hz");
    app.dispatch(&[V2Action::SetDeviceParam {
        device_id: node,
        param_id: 0,
        param_key: "cutoff".into(),
        value: 0.8,
        phase: purloom_features::ControlPhase::End,
    }]);
    let newer = app.studio().edits();
    app.press_key(Key::Enter, Modifiers::default());
    app.tick();
    assert_eq!(app.studio().edits(), newer);
    assert!((fx_param_norm(&app, node, "cutoff") - 0.8).abs() < 1e-6);
}

#[test]
fn pv5_04_layer_param_stale_target_is_not_replaced_by_another_stage() {
    let (mut app, owner) = fx_dock();
    let first = add_processor(&mut app, owner, 0, "purloom.peq");
    let second = add_processor(&mut app, owner, 0, "purloom.peq");
    open_fx_field(&mut app, layer_cell(owner, second), 2);
    app.type_text("-9");
    app.dispatch(&[V2Action::RemoveContainerCell {
        owner_id: owner,
        node_id: first,
    }]);
    let edits = app.studio().edits();
    let original = fx_param_norm(&app, second, "gain_db");
    app.press_key(Key::Enter, Modifiers::default());
    app.tick();
    assert_eq!(app.studio().edits(), edits);
    assert_eq!(fx_param_norm(&app, second, "gain_db"), original);
}

#[test]
fn pv5_04_layer_param_exposed_alias_never_writes_a_different_filter() {
    use purloom_core::{Command, DeviceId, Exposed, ParamKey};
    let (mut app, owner) = fx_dock();
    let first = add_processor(&mut app, owner, 0, "purloom.lowpass");
    let second = add_processor(&mut app, owner, 1, "purloom.lowpass");
    let applied = app.studio_mut().commit(Command::SetExposed {
        owner: DeviceId(owner),
        exposed: vec![Exposed {
            node: DeviceId(first),
            key: ParamKey::new(format!("{second}.cutoff")).unwrap(),
            target: ParamKey::new("cutoff").unwrap(),
            name: "Filter A".into(),
        }],
    });
    assert!(applied.changed, "{applied:?}");
    app.tick();
    let b = fx_param_norm(&app, second, "cutoff");
    open_fx_field(&mut app, layer_cell(owner, first), 1);
    app.type_text("200 Hz");
    app.press_key(Key::Enter, Modifiers::default());
    app.tick();
    let a = fx_param_norm(&app, first, "cutoff");
    assert!((a - 1.0 / 3.0).abs() < 1e-6, "exposed cutoff: {a}");
    assert_eq!(fx_param_norm(&app, second, "cutoff"), b);
    app.right_click_widget(layer_cell(owner, second));
    app.tick();
    assert!(app.hit_rect(LAYER_FX_ITEM.child(2)).is_some());
    assert!(
        app.hit_rect(LAYER_FX_ITEM.child(3)).is_none(),
        "ambiguous cutoff must not control the namesake exposed on layer 1"
    );
}

#[test]
fn pv5_04_remove_only_an_independent_cell_never_the_wrong_rack_or_an_automation_target() {
    let (mut app, owner) = fx_dock();
    let node = add_processor(&mut app, owner, 0, "purloom.lowpass");
    let gain = fx_matrix(&app, owner).layers[0].gain_node_id.unwrap();
    app.dispatch(&[V2Action::AddDevice {
        track_id: app.vm().selected_track_id,
        kind: "purloom.fx-layer".into(),
    }]);
    let other = app.vm().selected_device_id;
    assert_ne!(other, owner);
    let before = app.vm().devices.clone();
    let edits = app.studio().edits();
    for (owner_id, node_id) in [(other, node), (owner, gain)] {
        app.dispatch(&[V2Action::RemoveContainerCell { owner_id, node_id }]);
        assert_eq!(
            app.studio().edits(),
            edits,
            "invalid removal accepted: owner {owner_id} / node {node_id}"
        );
        assert_eq!(app.vm().devices, before);
    }
    add_cutoff_automation(&mut app, node);
    app.dispatch(&[V2Action::Save]);
    assert!(app.pump_until(std::time::Duration::from_secs(3), |a| !a.vm().is_dirty));
    let undo = app.studio().history().undo_len();
    app.dispatch(&[V2Action::RemoveContainerCell {
        owner_id: owner,
        node_id: node,
    }]);
    assert_eq!(app.studio().history().undo_len(), undo);
    assert!(!app.studio().is_dirty());
    assert!(app.studio().project().dangling_lanes().is_empty());
    assert_eq!(fx_matrix(&app, owner).layers[0].cells[0].node_id, node);
}

#[test]
fn pv5_04_remove_a_middle_effect_preserves_the_signal_and_one_undo_restores_its_wires() {
    for (w, h) in [(960, 600), (1280, 720)] {
        let (mut app, owner) = fx_dock();
        app.set_viewport(w, h, 1.0);
        let ws = &mut app.workbench_mut().workspace;
        ws.left_open = true;
        ws.right_open = true;
        ws.reduced_motion = true;
        let clip = select_midi_clip(&mut app);
        app.dispatch(&[V2Action::SelectDevice(owner)]);
        let first = add_processor(&mut app, owner, 1, "purloom.peq");
        let mid = add_processor(&mut app, owner, 1, "purloom.lowpass");
        let last = add_processor(&mut app, owner, 1, "purloom.peq");
        let cell = layer_cell(owner, mid);
        let original = fx_matrix(&app, owner).clone();
        let wet = render_mix(app.studio(), 24_000);
        if app.hit_rect(cell).is_none() {
            let next = device_dock::ID_CONTAINER_NEXT_STAGES_BASE.child((owner << 8) | 1);
            let prev = device_dock::ID_CONTAINER_PREV_STAGES_BASE.child((owner << 8) | 1);
            assert!(
                app.hit_rect(next).is_some() || app.hit_rect(prev).is_some(),
                "no pager for the middle effect at {w}"
            );
            app.click_widget(if app.hit_rect(next).is_some() {
                next
            } else {
                prev
            });
            app.tick();
        }
        assert!(app.hit_rect(cell).is_some(), "missing middle cell at {w}");
        app.click_widget(cell);
        app.tick();
        let bypassed = render_mix(app.studio(), 24_000);
        assert_ne!(wet, bypassed);
        app.dispatch(&[V2Action::Undo]);
        let history = app.studio().history().undo_len();
        let old = app
            .studio()
            .project()
            .device(purloom_core::DeviceId(owner))
            .unwrap()
            .clone();
        app.right_click_widget(cell);
        app.tick();
        assert!(
            app.hit_rect(LAYER_FX_ITEM.child(3)).is_some(),
            "missing cell actions at {w}"
        );
        assert_eq!(app.studio().history().undo_len(), history);
        app.click_widget(LAYER_FX_ITEM.child(3));
        app.tick();
        let edited = fx_matrix(&app, owner).clone();
        assert_eq!(app.studio().history().undo_len(), history + 1);
        assert_eq!(app.vm().selected_clip_id, clip);
        assert_eq!(edited.layers[0], original.layers[0]);
        assert_eq!(
            edited.layers[1].gain_node_id,
            original.layers[1].gain_node_id
        );
        assert_eq!(
            edited.layers[1]
                .cells
                .iter()
                .map(|c| c.node_id)
                .collect::<Vec<_>>(),
            [first, last]
        );
        assert_same_signal(&bypassed, &render_mix(app.studio(), 24_000));
        app.dispatch(&[V2Action::Undo]);
        assert_eq!(
            app.studio().project().device(purloom_core::DeviceId(owner)),
            Some(&old)
        );
        assert_same_signal(&wet, &render_mix(app.studio(), 24_000));
        app.dispatch(&[V2Action::Redo, V2Action::Save]);
        assert!(app.pump_until(std::time::Duration::from_secs(3), |a| !a.vm().is_dirty));
        let reopened = purloom_app::studio::Studio::open_folder(
            app.studio().folder().unwrap(),
            purloom_app::studio::Services::headless(),
        )
        .unwrap();
        let suite = reopened
            .project()
            .device(purloom_core::DeviceId(owner))
            .and_then(|d| d.inner.as_deref())
            .unwrap();
        assert_eq!(
            purloom_features::snapshot::project_suite_container(owner, suite),
            Some(edited)
        );
        assert_same_signal(&bypassed, &render_mix(&reopened, 24_000));
    }
}

#[test]
fn pv5_04_remove_cell_by_keyboard_does_not_delete_the_underlying_clip() {
    let (mut app, owner) = fx_dock();
    let clip = select_midi_clip(&mut app);
    let gid = fx_matrix(&app, owner).layers[1].gain_node_id.unwrap();
    let node = add_processor(&mut app, owner, 1, "purloom.peq");
    let id = layer_cell(owner, node);
    let history = app.studio().history().undo_len();
    for _ in 0..400 {
        app.press_key(Key::Tab, Modifiers::default());
        if app.workbench().focused_widget() == Some(id) {
            break;
        }
    }
    assert_eq!(app.workbench().focused_widget(), Some(id));
    app.press_key(Key::Delete, Modifiers::default());
    app.tick();
    assert_eq!(app.studio().history().undo_len(), history);
    assert!(app.vm().clips.iter().any(|c| c.id == clip));
    if app.hit_rect(LAYER_FX_ITEM.child(4)).is_some() {
        app.press_key(Key::Escape, Modifiers::default());
        app.tick();
    }
    app.press_key(Key::Enter, Modifiers::default());
    app.tick();
    assert!(app.hit_rect(LAYER_FX_ITEM.child(4)).is_some());
    app.press_key(Key::Escape, Modifiers::default());
    app.tick();
    assert_eq!(app.workbench().focused_widget(), Some(id));
    assert_eq!(app.studio().history().undo_len(), history);
    app.press_key(Key::Enter, Modifiers::default());
    app.press_key(Key::Up, Modifiers::default());
    app.press_key(Key::Enter, Modifiers::default());
    app.tick();
    assert_eq!(app.studio().history().undo_len(), history + 1);
    assert!(fx_matrix(&app, owner).layers[1].cells.is_empty());
    assert_eq!(
        app.workbench().focused_widget(),
        Some(layer_effect_menu(owner, gid))
    );
    assert!(app.vm().clips.iter().any(|c| c.id == clip));
}

#[test]
fn pv5_04_remove_preserves_a_shared_path_an_exposed_parameter_and_a_weighted_input() {
    use purloom_core::{Command, DeviceId, End, Exposed, ParamKey};
    let (mut app, owner_id) = fx_dock();
    let node_id = add_processor(&mut app, owner_id, 1, "purloom.lowpass");
    let owner = DeviceId(owner_id);
    let node = DeviceId(node_id);
    let input = app
        .studio()
        .project()
        .device(owner)
        .unwrap()
        .inner
        .as_ref()
        .unwrap()
        .wires
        .iter()
        .find(|w| w.to.node == Some(node))
        .unwrap()
        .id;
    let key = |k: &str| ParamKey::new(k).unwrap();
    for change in [
        Command::SetWireAmount {
            id: input,
            amount: 0.5,
        },
        Command::Connect {
            owner,
            from: End {
                node: Some(node),
                key: key("out"),
            },
            to: End {
                node: None,
                key: key("audio_out"),
            },
            amount: 1.0,
        },
        Command::SetExposed {
            owner,
            exposed: vec![Exposed {
                key: key("cutoff"),
                name: "Cutoff".into(),
                node,
                target: key("cutoff"),
            }],
        },
    ] {
        let applied = app.studio_mut().commit(change);
        assert!(applied.changed, "{applied:?}");
        app.tick();
        let before = app.studio().project().device(owner).unwrap().clone();
        let edits = app.studio().edits();
        app.dispatch(&[V2Action::RemoveContainerCell { owner_id, node_id }]);
        assert_eq!(
            app.studio().edits(),
            edits,
            "removal changed a non-independent path"
        );
        assert_eq!(app.studio().project().device(owner), Some(&before));
        app.dispatch(&[V2Action::Undo]);
    }
}

#[test]
fn pv5_04_remove_a_cell_with_failed_reconnection_rolls_back_topology_and_redo() {
    use purloom_core::{Command, DeviceId, End, ParamKey};
    let (mut app, rack) = fx_dock();
    let owner = DeviceId(rack);
    let id = DeviceId(add_processor(&mut app, rack, 1, "purloom.lowpass"));
    app.dispatch(&[
        V2Action::ToggleContainerCellBypass {
            owner_id: rack,
            node_id: id.0,
        },
        V2Action::Undo,
    ]);
    let before = app.studio().project().device(owner).unwrap().clone();
    let next = app.studio().project().next_id();
    let history = |a: &SilentE2eApp| {
        (
            a.studio().history().undo_len(),
            a.studio().history().redo_len(),
        )
    };
    let original = history(&app);
    assert!(original.1 > 0);
    let result = app.studio_mut().commit(Command::Batch(vec![
        Command::RemoveNode { id },
        Command::Connect {
            owner,
            from: End {
                node: None,
                key: ParamKey::new("audio_in").unwrap(),
            },
            to: End {
                node: Some(id),
                key: ParamKey::new("in").unwrap(),
            },
            amount: 1.0,
        },
    ]));
    assert!(!result.changed, "{result:?}");
    assert_eq!(app.studio().project().device(owner), Some(&before));
    assert_eq!(app.studio().project().next_id(), next);
    assert_eq!(history(&app), original);
}

#[test]
fn pv5_04_inspector_selection_returns_from_clip_or_old_graph_to_the_requested_rack() {
    use purloom_features::inspector::ID_DEVICE_ROW_BASE;
    use purloom_ui_core::BottomTab;
    for (w, h) in [(960, 600), (1280, 720)] {
        let (mut app, owner) = fx_dock();
        app.set_viewport(w, h, 1.0);
        let ws = &mut app.workbench_mut().workspace;
        ws.reduced_motion = true;
        ws.left_open = true;
        ws.right_open = true;
        let clip = select_midi_clip(&mut app);
        let kit = app.vm().devices[0].id;
        let row = ID_DEVICE_ROW_BASE.child(owner);
        let gid = fx_matrix(&app, owner).layers[1].gain_node_id.unwrap();
        let history = app.studio().history().undo_len();
        app.click_widget(device_dock::ID_TAB_CLIP);
        app.tick();
        assert_eq!(app.workbench().workspace.bottom_tab, BottomTab::Clip);
        app.click_widget(row);
        app.tick();
        assert_eq!(
            app.workbench().workspace.bottom_tab,
            BottomTab::Devices,
            "inspector selected the rack without showing its controls"
        );
        assert!(app.hit_rect(layer_effect_menu(owner, gid)).is_some());
        app.dispatch(&[V2Action::SetDeviceGraphView(Some(kit))]);
        assert_eq!(app.vm().open_device_graph_id, Some(kit));
        app.tick_dt(0.6);
        app.click_widget(ID_DEVICE_ROW_BASE.child(owner));
        app.tick();
        assert_eq!(
            app.vm().open_device_graph_id,
            None,
            "the previous kit graph remained editable after selecting a different rack"
        );
        assert_eq!(app.vm().selected_device_id, owner);
        assert!(app.workbench().workspace.bottom_open);
        app.press_key(Key::Delete, Modifiers::default());
        app.tick();
        assert_eq!(app.vm().selected_clip_id, clip);
        assert_eq!(app.studio().history().undo_len(), history);
        app.click_widget(device_dock::ID_TAB_CLIP);
        app.tick();
        assert_eq!(app.vm().selected_clip_id, clip);
        app.workbench_mut().workspace.bottom_open = false;
        app.tick();
        for _ in 0..400 {
            app.press_key(Key::Tab, Modifiers::default());
            if app.workbench().focused_widget() == Some(row) {
                break;
            }
        }
        assert_eq!(app.workbench().focused_widget(), Some(row));
        app.press_key(Key::Enter, Modifiers::default());
        app.tick();
        assert!(app.workbench().workspace.bottom_open);
        assert_eq!(app.workbench().workspace.bottom_tab, BottomTab::Devices);
        assert!(app.hit_rect(layer_effect_menu(owner, gid)).is_some());
        app.press_key(Key::Enter, Modifiers::default());
        app.tick();
        assert!(
            app.workbench().workspace.bottom_open,
            "enter twice should not close the rack"
        );
        assert_eq!(app.studio().history().undo_len(), history);
        assert_eq!(app.vm().selected_clip_id, clip);
    }
}

#[test]
fn pv5_04_remove_stale_menu_never_acts_on_a_replacement_and_leaves_no_clip_delete() {
    let (mut app, owner) = fx_dock();
    let clip = select_midi_clip(&mut app);
    let first = add_processor(&mut app, owner, 1, "purloom.peq");
    app.right_click_widget(layer_cell(owner, first));
    app.tick();
    assert!(app.hit_rect(LAYER_FX_ITEM.child(4)).is_some());
    app.dispatch(&[V2Action::RemoveContainerCell {
        owner_id: owner,
        node_id: first,
    }]);
    let replacement = add_processor(&mut app, owner, 1, "purloom.peq");
    assert_ne!(first, replacement);
    let edits = app.studio().edits();
    if app.hit_rect(LAYER_FX_ITEM.child(4)).is_some() {
        app.click_widget(LAYER_FX_ITEM.child(4));
        app.tick();
    }
    assert_eq!(app.studio().edits(), edits);
    assert_eq!(
        fx_matrix(&app, owner).layers[1].cells[0].node_id,
        replacement
    );
    app.right_click_widget(layer_cell(owner, replacement));
    app.tick();
    app.click_widget(LAYER_FX_ITEM.child(4));
    app.tick();
    assert!(fx_matrix(&app, owner).layers[1].cells.is_empty());
    let undo = app.studio().history().undo_len();
    app.press_key(Key::Delete, Modifiers::default());
    app.tick();
    assert_eq!(
        app.studio().history().undo_len(),
        undo,
        "Delete after a cell command reached the original clip"
    );
    assert!(app.vm().clips.iter().any(|c| c.id == clip));
}

fn layer_effect_menu(owner: u64, gid: u64) -> WidgetId {
    WidgetId::named("dock.container.layer_fx").child((owner << 24) ^ gid)
}

const LAYER_FX_ITEM: WidgetId = WidgetId::named("shell.context_menu.item");

#[test]
fn pv5_04_choose_a_layer_effect_on_the_kit_and_hear_it_after_reopening() {
    use purloom_features::inspector;
    for (w, h) in [(960, 600), (1280, 720)] {
        let mut app = SilentE2eApp::new();
        app.set_viewport(w, h, 1.0);
        let ws = &mut app.workbench_mut().workspace;
        ws.reduced_motion = true;
        ws.bottom_open = true;
        ws.bottom_tab = purloom_ui_core::BottomTab::Devices;
        ws.bottom_height = 264.0;
        ws.left_open = true;
        ws.right_open = true;
        app.tick();
        let clip = select_midi_clip(&mut app);
        let track = app.vm().selected_track_id;
        let others: Vec<_> = app
            .vm()
            .tracks
            .iter()
            .filter(|t| t.id != track && !t.mute)
            .map(|t| t.id)
            .collect();
        for id in others {
            app.dispatch(&[V2Action::ToggleTrackMute(id)]);
        }
        app.dispatch(&[V2Action::SetTrackGainDb {
            track_id: track,
            db: -12.0,
            phase: purloom_features::ControlPhase::End,
        }]);
        app.tick();
        let initial = app.vm().devices.clone();
        assert_eq!(
            initial.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(),
            ["Drum Kit", "Peak EQ"]
        );
        // Start on the first snare + kick. The first beat alone carries almost no treble.
        let backbeat = 24_000;
        let original = render_mix(app.studio(), backbeat);
        assert!(rms(&original) > 1.0e-5);
        app.click_widget(inspector::ID_ADD_DEVICE);
        app.tick();
        app.click_widget(ID_MENU_ITEM_BASE.child(14));
        app.tick();
        let owner = app.vm().selected_device_id;
        assert_eq!(app.vm().devices.len(), initial.len() + 1);
        assert_eq!(&app.vm().devices[..initial.len()], &initial);
        let before = fx_matrix(&app, owner).clone();
        let gain = before.layers[1].gain_node_id.unwrap();
        let menu = layer_effect_menu(owner, gain);
        let input = render_mix(app.studio(), backbeat);
        assert!((rms(&input) / rms(&original) - 2.0).abs() < 0.001);
        app.click_widget(device_dock::ID_DEV_BYPASS_BASE.child(owner));
        assert!(
            render_mix(app.studio(), backbeat) == original,
            "rack bypass changed the original signal"
        );
        app.click_widget(device_dock::ID_DEV_BYPASS_BASE.child(owner));
        app.tick();
        let history = app.studio().history().undo_len();
        assert!(
            app.hit_rect(menu).is_some(),
            "missing visible effect chooser on L2 at {w}x{h}"
        );
        app.click_widget(menu);
        app.tick();
        assert!(app.hit_rect(LAYER_FX_ITEM.child(0)).is_some());
        assert_eq!(app.studio().history().undo_len(), history);
        app.click_widget(LAYER_FX_ITEM.child(0));
        app.tick();
        let added = fx_matrix(&app, owner).clone();
        assert_eq!(added.layers[0], before.layers[0]);
        assert_eq!(added.layers[1].gain_node_id, Some(gain));
        assert_eq!(added.layers[1].cells.len(), 1);
        let lp = &added.layers[1].cells[0];
        assert_eq!(lp.kind, "purloom.lowpass");
        assert_eq!(app.studio().history().undo_len(), history + 1);
        let wet = render_mix(app.studio(), backbeat);
        // Differentiate one channel by one sample; a pure level change leaves this ratio unchanged.
        let brightness = |s: &[f32]| {
            let diff: Vec<_> = s.iter().zip(&s[2..]).map(|(a, b)| b - a).collect();
            rms(&diff) / rms(s)
        };
        assert!(
            brightness(&wet) < brightness(&input) * 0.98,
            "filter did not attenuate highs: {} → {}",
            brightness(&input),
            brightness(&wet)
        );
        app.dispatch(&[V2Action::Undo]);
        assert_eq!(*fx_matrix(&app, owner), before);
        assert!(
            render_mix(app.studio(), backbeat) == input,
            "undo did not restore pass-through"
        );
        app.dispatch(&[V2Action::Redo]);
        app.tick();
        assert_eq!(*fx_matrix(&app, owner), added);
        let bypass = device_dock::ID_CONTAINER_CELL_BASE.child((owner << 24) ^ lp.node_id);
        app.click_widget(bypass);
        assert!(
            render_mix(app.studio(), backbeat) == input,
            "cell bypass must be transparent"
        );
        app.click_widget(bypass);
        assert!(
            render_mix(app.studio(), backbeat) == wet,
            "enabling the cell changed the buffered render"
        );
        app.click_widget(device_dock::ID_TAB_CLIP);
        app.tick();
        assert_eq!(app.vm().selected_clip_id, clip);
        assert_eq!(
            app.workbench().workspace.bottom_tab,
            purloom_ui_core::BottomTab::Clip
        );
        let folder = app.studio().folder().unwrap().to_owned();
        app.dispatch(&[V2Action::Save]);
        assert!(app.pump_until(std::time::Duration::from_secs(3), |a| !a.vm().is_dirty));
        let reopened = purloom_app::studio::Studio::open_folder(
            &folder,
            purloom_app::studio::Services::headless(),
        )
        .unwrap();
        let suite = reopened
            .project()
            .device(purloom_core::DeviceId(owner))
            .and_then(|d| d.inner.as_deref())
            .unwrap();
        assert_eq!(
            purloom_features::snapshot::project_suite_container(owner, suite),
            Some(added)
        );
        assert!(
            render_mix(&reopened, backbeat) == wet,
            "reopening changed the sound"
        );
    }
}

#[test]
fn pv5_04_layer_effect_keyboard_stays_in_menu_and_never_targets_a_different_layer() {
    let (mut app, owner) = fx_dock();
    let before = fx_matrix(&app, owner).clone();
    let gain = before.layers[1].gain_node_id.unwrap();
    let id = layer_effect_menu(owner, gain);
    let edits = app.studio().edits();
    for _ in 0..400 {
        app.press_key(Key::Tab, Modifiers::default());
        if app.workbench().focused_widget() == Some(id) {
            break;
        }
    }
    assert_eq!(app.workbench().focused_widget(), Some(id));
    app.press_key(Key::Enter, Modifiers::default());
    app.tick();
    app.press_key(Key::Down, Modifiers::default());
    assert_eq!(
        app.workbench().focused_widget(),
        Some(LAYER_FX_ITEM.child(1))
    );
    app.press_key(Key::Escape, Modifiers::default());
    assert_eq!(app.workbench().focused_widget(), Some(id));
    assert_eq!(app.studio().edits(), edits);
    app.dispatch(&[V2Action::AppendLayerEffect {
        owner_id: owner,
        layer_index: 0,
        gain_node_id: gain,
        module_kind: "purloom.peq",
    }]);
    assert_eq!(
        *fx_matrix(&app, owner),
        before,
        "stale layer indices must not reroute L1"
    );
    assert_eq!(app.studio().edits(), edits);
    app.press_key(Key::Enter, Modifiers::default());
    app.tick();
    app.press_key(Key::Tab, Modifiers::default());
    let playing = app.vm().playing;
    app.press_key(Key::Space, Modifiers::default());
    app.tick();
    assert_eq!(app.vm().playing, playing, "menu must not start transport");
    assert_eq!(
        fx_matrix(&app, owner).layers[1].cells[0].kind,
        "purloom.peq"
    );
    assert_eq!(fx_matrix(&app, owner).layers[0], before.layers[0]);
}

#[test]
fn pv5_04_select_eq_after_a_blank_stage_or_cancel_without_touching_the_mix() {
    let (mut app, owner) = fx_dock();
    let add = device_dock::ID_CONTAINER_ADD_STAGE_BASE.child((owner << 8) | 1);
    app.click_widget(add);
    app.tick();
    let before = fx_matrix(&app, owner).clone();
    let edits = app.studio().edits();
    app.right_click_widget(add);
    assert!(
        app.hit_rect(LAYER_FX_ITEM.child(1)).is_some(),
        "right-click + should offer real effects"
    );
    app.press_key(Key::Escape, Modifiers::default());
    app.tick();
    assert!(app.hit_rect(LAYER_FX_ITEM.child(1)).is_none());
    assert_eq!(app.studio().edits(), edits);
    assert_eq!(*fx_matrix(&app, owner), before);
    app.right_click_widget(add);
    app.click_widget(LAYER_FX_ITEM.child(1));
    app.tick();
    let after = fx_matrix(&app, owner);
    assert_eq!(after.layers[0], before.layers[0]);
    assert_eq!(after.layers[1].cells[0], before.layers[1].cells[0]);
    assert_eq!(after.layers[1].cells[1].kind, "purloom.peq");
    assert!(rms(&render_mix(app.studio(), 0)) > 0.0);
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(*fx_matrix(&app, owner), before);
}

#[test]
fn pv5_04_fx_on_left_only_audio_preserves_eq_stereo_and_marks_mono_filter() {
    use purloom_audio_io::{encode_wav, Dither, OutputFormat};
    let dir = crate::harness::TempDir::new("layer-fx-channels");
    let path = dir.child("left.wav");
    let mut stereo = Vec::new();
    for i in 0..24_000 {
        let phase = std::f32::consts::TAU * 1_100.0 * (i as f32) / 48_000.0;
        stereo.extend_from_slice(&[phase.sin() * 0.08, 0.0]);
    }
    std::fs::write(
        &path,
        encode_wav(&stereo, 2, 48_000, OutputFormat::Pcm16, Dither::None).unwrap(),
    )
    .unwrap();

    let mut app = SilentE2eApp::new();
    app.set_viewport(1280, 720, 1.0);
    let before: BTreeSet<_> = app.vm().clips.iter().map(|c| c.id).collect();
    app.dispatch(&[
        V2Action::SetPlayheadTick(0.0),
        V2Action::ImportAudio { files: vec![path] },
    ]);
    assert!(app.pump_until(std::time::Duration::from_secs(5), |a| a
        .vm()
        .clips
        .iter()
        .any(|c| !before.contains(&c.id))));
    let track = app
        .vm()
        .clips
        .iter()
        .find(|c| !before.contains(&c.id))
        .unwrap()
        .track_id;
    app.dispatch(&[
        V2Action::SelectTrack(track),
        V2Action::ToggleTrackSolo(track),
        V2Action::AddDevice {
            track_id: track,
            kind: "purloom.fx-layer".into(),
        },
    ]);
    let owner = app.vm().selected_device_id;
    app.workbench_mut().workspace.bottom_open = true;
    app.workbench_mut().workspace.bottom_tab = purloom_ui_core::BottomTab::Devices;
    app.tick();
    let baseline = render_mix(app.studio(), 0);
    let channel =
        |s: &[f32], i: usize| rms(&s[2048 + i..].iter().step_by(2).copied().collect::<Vec<_>>());
    assert!(
        channel(&baseline, 0) > 0.02 && channel(&baseline, 1) < 1.0e-6,
        "expected left-only input: {} {}",
        channel(&baseline, 0),
        channel(&baseline, 1)
    );
    let gid = fx_matrix(&app, owner).layers[1].gain_node_id.unwrap();
    for pick in [1, 0] {
        app.click_widget(layer_effect_menu(owner, gid));
        app.tick();
        app.click_widget(LAYER_FX_ITEM.child(pick));
        app.tick();
        let cell = &fx_matrix(&app, owner).layers[1].cells[0];
        let wet = render_mix(app.studio(), 0);
        let ratio = channel(&wet, 0) / channel(&baseline, 0);
        if pick == 1 {
            // A single +5.76 dB bell near 1.1 kHz is mixed with one unprocessed layer.
            assert!(
                (1.44..1.50).contains(&ratio),
                "unexpected peak gain {ratio}"
            );
            assert!(
                channel(&wet, 1) < 1.0e-6,
                "Peak EQ must preserve channel separation"
            );
        } else {
            assert!(cell.label.contains("单声道"));
            assert!(
                channel(&wet, 1) > 1.0e-4,
                "mono wet path must remain audible"
            );
        }
        let bypass = device_dock::ID_CONTAINER_CELL_BASE.child((owner << 24) ^ cell.node_id);
        app.click_widget(bypass);
        assert!(
            render_mix(app.studio(), 0) == baseline,
            "bypass altered stereo input for effect {pick}"
        );
        app.dispatch(&[V2Action::Undo, V2Action::Undo]);
        assert!(fx_matrix(&app, owner).layers[1].cells.is_empty());
    }
}

#[test]
fn pv5_04_shared_gain_and_fan_in_cannot_be_mistaken_for_independent_layers() {
    use purloom_core::{DeviceId, End, ParamKey};
    let (mut app, owner) = fx_dock();
    app.dispatch(&[
        V2Action::AddContainerParallelLayer {
            owner_id: owner,
            module_kind: String::new(),
        },
        V2Action::AppendContainerSerialStage {
            owner_id: owner,
            layer_index: 2,
            module_kind: "purloom.peq".into(),
        },
    ]);
    let rack = fx_matrix(&app, owner);
    let eq = DeviceId(rack.layers[2].cells[0].node_id);
    let tail = DeviceId(rack.layers[2].gain_node_id.unwrap());
    let mut suite = app
        .studio()
        .project()
        .device(DeviceId(owner))
        .unwrap()
        .inner
        .as_deref()
        .unwrap()
        .clone();
    suite.wires.retain(|w| w.to.node != Some(eq));
    for wire in &mut suite.wires {
        if wire.to.node.is_none() && wire.from.node != Some(tail) {
            wire.to = End {
                node: Some(eq),
                key: ParamKey::new("in").unwrap(),
            };
        }
    }
    let projected = purloom_features::snapshot::project_suite_container(owner, &suite).unwrap();
    assert!(
        projected.layers.iter().all(|l| l.effect_target.is_none()),
        "a shared tail cannot be processed as one independent input"
    );
}

#[test]
fn pv5_04_precise_layer_gain_entry_sums_and_cancels_without_an_extra_edit() {
    for (w, h) in [(960, 600), (1280, 720)] {
        let (mut app, owner) = fx_dock();
        let track = app.vm().selected_track_id;
        app.dispatch(&[
            V2Action::ToggleTrackSolo(track),
            V2Action::SetTrackGainDb {
                track_id: track,
                db: -12.0,
                phase: purloom_features::ControlPhase::End,
            },
        ]);
        app.workbench_mut().workspace.left_open = true;
        app.workbench_mut().workspace.right_open = true;
        app.workbench_mut().workspace.reduced_motion = true;
        app.set_viewport(w, h, 1.0);
        app.workbench_mut().vm.dock_scroll_x = 1e5;
        app.tick();
        let knobs: Vec<_> = fx_matrix(&app, owner)
            .layers
            .iter()
            .map(|l| {
                device_dock::ID_CONTAINER_LAYER_GAIN_BASE
                    .child((owner << 24) ^ l.gain_node_id.unwrap())
            })
            .collect();
        let level = |app: &SilentE2eApp| rms(&render_mix(app.studio(), 0));
        let dry = level(&app) / 2.0;
        assert!(dry > 1e-4);
        let edits = app.studio().history().undo_len();
        let ctrl = Modifiers {
            ctrl: true,
            ..Default::default()
        };
        app.click_widget_mods(knobs[1], ctrl);
        app.type_text("-6.02");
        app.press_key(Key::Enter, Modifiers::default());
        app.tick();
        let after_one = fx_matrix(&app, owner).clone();
        assert_eq!(
            app.studio().history().undo_len(),
            edits + 1,
            "typed dB should be a single edit at {w}"
        );
        assert!((after_one.layers[1].gain_norm * 144.0 - 120.0 + 6.02).abs() < 0.0001);
        assert_eq!(after_one.layers[0].gain_norm, CONTAINER_UNITY_GAIN_NORM);
        assert!((level(&app) / dry - 1.50003).abs() < 0.0001);
        assert_eq!(app.workbench().focused_widget(), Some(knobs[1]));
        app.press_key(Key::Enter, Modifiers::default());
        app.type_text("-18");
        app.wheel_at(app.require_hit(knobs[1]).center(), 0.0, -24.0);
        app.press_key(Key::Escape, Modifiers::default());
        assert_eq!(*fx_matrix(&app, owner), after_one);
        assert_eq!(app.studio().history().undo_len(), edits + 1);
        app.dispatch(&[V2Action::Undo]);
        assert!((level(&app) / dry - 2.0).abs() < 0.0001);
        app.click_widget_mods(knobs[1], ctrl);
        app.press_key(Key::Enter, Modifiers::default());
        assert!(app.studio().can_redo(), "unchanged entry killed redo");
        app.dispatch(&[V2Action::Redo]);
        assert_eq!(*fx_matrix(&app, owner), after_one);
        app.click_widget_mods(
            knobs[0],
            Modifiers {
                meta: true,
                ..Default::default()
            },
        );
        app.type_text("-6.02 dB");
        app.press_key(Key::Enter, Modifiers::default());
        assert!((level(&app) / dry - 1.00007).abs() < 0.0001);
        assert_eq!(app.studio().history().undo_len(), edits + 2);
        let folder = app.studio().folder().unwrap().to_owned();
        app.dispatch(&[V2Action::Save]);
        assert!(app.pump_until(std::time::Duration::from_secs(3), |a| !a.vm().is_dirty));
        let reopened = purloom_app::studio::Studio::open_folder(
            &folder,
            purloom_app::studio::Services::headless(),
        )
        .unwrap();
        assert!(render_mix(&reopened, 0) == render_mix(app.studio(), 0));
    }
}

#[test]
fn pv5_04_automation_armed_in_another_project_never_writes_on_reused_ids() {
    use purloom_app::studio::AutoWriteMode;
    use purloom_core::Target;
    let dir = crate::harness::TempDir::new("layer-write-switch");
    let next = dir.child("second");
    let mut app = SilentE2eApp::new();
    let first = app.studio().project().tracks()[0].id;
    let second = app.studio().project().tracks()[1].id;
    {
        let mut other = SilentE2eApp::new_in(next.clone(), None);
        assert_eq!(other.studio().project().tracks()[0].id, first);
        assert_eq!(other.studio().project().tracks()[1].id, second);
        other.dispatch(&[V2Action::Save]);
        assert!(other.pump_until(std::time::Duration::from_secs(3), |a| !a.vm().is_dirty));
    }
    app.dispatch(&[V2Action::SelectTrack(first.0)]);
    app.app_mut()
        .controller_mut()
        .set_auto_write_mode(AutoWriteMode::Write);
    app.dispatch(&[V2Action::Save]);
    assert!(app.pump_until(std::time::Duration::from_secs(3), |a| !a.vm().is_dirty));
    let generation = app.studio().generation();
    app.dispatch(&[V2Action::OpenProject {
        folder: Some(next.clone()),
    }]);
    assert!(app.pump_until(std::time::Duration::from_secs(3), |a| a
        .studio()
        .generation()
        != generation));
    assert_eq!(app.studio().folder(), Some(next.as_path()));
    let mode = app.app().controller().auto_write_mode();
    let has = |app: &SilentE2eApp, track| {
        app.studio()
            .project()
            .lanes()
            .values()
            .any(|lane| lane.target == Target::Gain(track))
    };
    assert!(!has(&app, first) && !has(&app, second));
    app.dispatch(&[V2Action::SelectTrack(second.0)]);
    app.app_mut()
        .controller_mut()
        .set_auto_write_mode(AutoWriteMode::Write);
    app.dispatch(&[V2Action::TogglePlay, V2Action::Stop]);
    assert!(has(&app, second), "newly armed track not recorded");
    assert!(
        !has(&app, first),
        "old project wrote gain to unrelated track {first:?}; mode after open: {mode:?}"
    );
    assert_eq!(mode, AutoWriteMode::Read);
    app.dispatch(&[V2Action::Undo]);
    assert!(!has(&app, first) && !has(&app, second));
}

#[test]
fn pv5_04_automation_latched_to_a_layer_must_survive_removal_attempt() {
    use purloom_app::studio::AutoWriteMode;
    use purloom_core::{Addr, DeviceId, ParamKey, Target, Tick, TrackId};
    use purloom_features::ControlPhase;
    let (mut app, owner) = fx_dock();
    let node = add_processor(&mut app, owner, 1, "purloom.lowpass");
    let gain = Target::Gain(TrackId(app.vm().selected_track_id));
    let cutoff = Target::Param(Addr {
        device: DeviceId(node),
        key: ParamKey::new("cutoff").unwrap(),
    });
    let ctrl = app.app_mut().controller_mut();
    ctrl.set_auto_write_mode(AutoWriteMode::Latch);
    for target in [&gain, &cutoff] {
        ctrl.record_automation_gesture(target.clone(), Tick(0), 0.4, ControlPhase::Begin);
        ctrl.record_automation_gesture(target.clone(), Tick(480), 0.8, ControlPhase::End);
    }
    let history = app.studio().history().undo_len();
    app.dispatch(&[V2Action::RemoveContainerCell {
        owner_id: owner,
        node_id: node,
    }]);
    app.app_mut().controller_mut().flush_auto_record_session();
    app.tick();
    let has = |app: &SilentE2eApp, target: &Target| {
        app.studio()
            .project()
            .lanes()
            .values()
            .any(|l| &l.target == target && l.points().len() >= 2)
    };
    assert!(
        has(&app, &gain),
        "removing an FX cell dropped a co-recorded gain curve"
    );
    assert!(has(&app, &cutoff), "lost automation for a layer");
    assert!(app.studio().project().device(DeviceId(node)).is_some());
    assert_eq!(app.studio().history().undo_len(), history + 1);
    app.dispatch(&[V2Action::Undo]);
    assert!(!has(&app, &gain) && !has(&app, &cutoff));
    app.dispatch(&[V2Action::RemoveContainerCell {
        owner_id: owner,
        node_id: node,
    }]);
    assert!(app.studio().project().device(DeviceId(node)).is_none());
}

#[test]
fn pv5_04_opening_a_project_clears_a_layer_menu_before_the_first_new_frame() {
    let dir = crate::harness::TempDir::new("layer-change-project");
    let next = dir.child("second");
    let (mut app, owner) = fx_dock();
    {
        let mut other = SilentE2eApp::new_in(next.clone(), None);
        other.dispatch(&[
            V2Action::AddDevice {
                track_id: other.vm().selected_track_id,
                kind: "purloom.fx-layer".into(),
            },
            V2Action::Save,
        ]);
        assert!(other.pump_until(std::time::Duration::from_secs(3), |a| !a.vm().is_dirty));
        assert_eq!(
            owner,
            other.vm().selected_device_id,
            "fixture must reuse the same rack ID"
        );
    }
    app.dispatch(&[V2Action::Save]);
    assert!(app.pump_until(std::time::Duration::from_secs(3), |a| !a.vm().is_dirty));
    let gid = fx_matrix(&app, owner).layers[1].gain_node_id.unwrap();
    app.click_widget(layer_effect_menu(owner, gid));
    app.tick();
    assert!(app.hit_rect(LAYER_FX_ITEM.child(0)).is_some());
    app.workbench_mut()
        .mod_dock
        .container_pages
        .insert((owner, None), 6);
    let generation = app.studio().generation();
    app.app_mut().dispatch_actions(&[V2Action::OpenProject {
        folder: Some(next.clone()),
    }]);
    let started = std::time::Instant::now();
    while app.studio().generation() == generation
        && started.elapsed() < std::time::Duration::from_secs(3)
    {
        app.app_mut()
            .poll_and_sync(2.0 + started.elapsed().as_secs_f64());
        std::thread::yield_now();
    }
    assert_eq!(app.studio().folder(), Some(next.as_path()));
    assert!(
        app.workbench().mod_dock.container_pages.is_empty(),
        "same ID retained the previous project's page for one frame"
    );
    assert!(app.workbench().focused_widget().is_none());
    app.press_key(Key::Enter, Modifiers::default());
    app.tick();
    assert!(app.hit_rect(LAYER_FX_ITEM.child(0)).is_none());
    assert!(
        !app.vm().is_dirty,
        "an old popover processed a command in the new project"
    );
}

#[test]
fn pv5_04_a_layer_knob_can_be_typed_without_resetting_or_changing_other_controls() {
    let (mut app, owner) = fx_dock();
    let gid = fx_matrix(&app, owner).layers[0].gain_node_id.unwrap();
    let id = device_dock::ID_CONTAINER_LAYER_GAIN_BASE.child((owner << 24) ^ gid);
    app.dispatch(&[V2Action::SetDeviceParam {
        device_id: gid,
        param_id: 0,
        param_key: "gain_db".into(),
        value: 0.7112345,
        phase: purloom_features::ControlPhase::End,
    }]);
    let prior = fx_matrix(&app, owner).clone();
    let edits = app.studio().edits();
    app.click_widget_mods(
        id,
        Modifiers {
            ctrl: true,
            ..Default::default()
        },
    );
    app.press_key(Key::Enter, Modifiers::default());
    assert_eq!(prior, *fx_matrix(&app, owner));
    assert_eq!(edits, app.studio().edits());
    app.click_widget_mods(
        id,
        Modifiers {
            ctrl: true,
            ..Default::default()
        },
    );
    app.type_text("abc");
    app.press_key(Key::Enter, Modifiers::default());
    assert_eq!(app.studio().edits(), edits);
    app.press_key(Key::Escape, Modifiers::default());
    app.click_widget_mods(
        id,
        Modifiers {
            ctrl: true,
            ..Default::default()
        },
    );
    app.type_text("-24");
    app.press_key(Key::Tab, Modifiers::default());
    assert_eq!(app.studio().edits(), edits);
    assert_eq!(prior, *fx_matrix(&app, owner));
}

#[test]
fn pv5_04_three_parallel_layers_sum_at_unity_gain_and_layer_gain_persists_across_reopen() {
    let mut app = SilentE2eApp::new();
    app.set_viewport(1920, 1080, 1.0);

    // Isolate the starter project's audio track (clear its FX and mute all other tracks).
    let audio_clip = app
        .vm()
        .clips
        .iter()
        .find(|c| c.kind == ClipKindVm::Audio)
        .cloned()
        .expect("starter audio clip");
    let target_tid = audio_clip.track_id;
    let other_tids: Vec<u64> = app
        .vm()
        .tracks
        .iter()
        .filter(|t| t.id != target_tid && !t.mute)
        .map(|t| t.id)
        .collect();
    for tid in other_tids {
        app.dispatch(&[V2Action::ToggleTrackMute(tid)]);
    }
    app.dispatch(&[V2Action::SelectTrack(target_tid)]);
    let existing_devs: Vec<u64> = app.vm().devices.iter().map(|d| d.id).collect();
    for did in existing_devs {
        let _ = app
            .studio_mut()
            .commit(purloom_core::Command::RemoveDevice {
                id: purloom_core::DeviceId(did),
            });
    }
    app.tick();
    // Reset track gain to 0 dB so rendered output stays well below clipping.
    app.dispatch(&[V2Action::SetTrackGainDb {
        track_id: target_tid,
        db: -12.0,
        phase: purloom_features::ControlPhase::End,
    }]);

    let folder = app.studio().folder().expect("project folder").to_path_buf();
    let sr = 48_000_u32;
    let start_frame = app
        .studio()
        .project()
        .tempo_map()
        .at_rate(sr)
        .ok()
        .map_or(0, |v| {
            v.frame_at(purloom_core::Tick(audio_clip.start_tick.round() as i64))
                .max(0)
        });

    let render_rms = |studio: &purloom_app::studio::Studio| rms(&render_mix(studio, start_frame));

    let dry_rms = render_rms(app.studio());
    assert!(
        dry_rms > 1e-4,
        "starter audio clip must produce non-zero RMS"
    );

    // Add FX Layer (2 empty pass-through layers at 0 dB) + 3rd empty pass-through parallel layer.
    app.dispatch(&[V2Action::AddDevice {
        track_id: target_tid,
        kind: "purloom.fx-layer".to_owned(),
    }]);
    let owner_id = app.vm().selected_device_id;
    app.dispatch(&[V2Action::AddContainerParallelLayer {
        owner_id,
        module_kind: String::new(),
    }]);
    let sum3_rms = render_rms(app.studio());
    let ratio = sum3_rms / dry_rms;
    let db_err = (20.0 * (ratio / 3.0).log10()).abs();
    assert!(
        db_err < 0.01,
        "3 unity-gain parallel layers must sum to 3.0x dry signal (got ratio={ratio:.5}, err={db_err:.4} dB)"
    );

    // Drag L3 gain knob downward -> updates gain, undoes in 1 step, persists across save/reopen!
    app.workbench_mut().workspace.bottom_open = true;
    app.workbench_mut().workspace.bottom_tab = purloom_ui_core::BottomTab::Devices;
    app.workbench_mut().workspace.bottom_height = 412.0;
    app.tick();

    let l3_gid = app
        .vm()
        .devices
        .iter()
        .find(|d| d.id == owner_id)
        .and_then(|d| d.container.as_ref())
        .and_then(|c| c.layers.get(2))
        .and_then(|l| l.gain_node_id)
        .expect("L3 gain node id");
    let knob_r = app
        .hit_rect(device_dock::ID_CONTAINER_LAYER_GAIN_BASE.child((owner_id << 24) ^ l3_gid))
        .expect("L3 gain knob hit rect");
    let c = knob_r.center();
    app.tick_events(&[
        InputEvent::PointerMove { pos: c, time: 0.10 },
        InputEvent::PointerDown {
            pos: c,
            button: PointerButton::Primary,
            mods: Modifiers::default(),
            time: 0.11,
        },
        InputEvent::PointerMove {
            pos: Point::new(c.x, c.y + 40.0),
            time: 0.12,
        },
        InputEvent::PointerUp {
            pos: Point::new(c.x, c.y + 40.0),
            button: PointerButton::Primary,
            time: 0.13,
        },
    ]);
    let dragged_norm = app
        .vm()
        .devices
        .iter()
        .find(|d| d.id == owner_id)
        .and_then(|d| d.container.as_ref())
        .and_then(|c| c.layers.get(2))
        .map(|l| l.gain_norm)
        .unwrap();
    assert!(
        dragged_norm < CONTAINER_UNITY_GAIN_NORM - 0.05,
        "dragging L3 gain knob downward must lower gain_norm (got {dragged_norm})"
    );

    app.dispatch(&[V2Action::Undo]);
    let undone_norm = app
        .vm()
        .devices
        .iter()
        .find(|d| d.id == owner_id)
        .and_then(|d| d.container.as_ref())
        .and_then(|c| c.layers.get(2))
        .map(|l| l.gain_norm)
        .unwrap();
    assert!(
        (undone_norm - CONTAINER_UNITY_GAIN_NORM).abs() < 1e-4,
        "1-step undo must restore L3 unity gain (got {undone_norm})"
    );

    app.dispatch(&[V2Action::Redo, V2Action::Save]);
    assert!(
        app.pump_until(std::time::Duration::from_secs(3), |a| !a.vm().is_dirty),
        "wait for the asynchronous save before reopening the project"
    );
    let reopened = purloom_app::studio::Studio::open_folder(
        &folder,
        purloom_app::studio::Services::headless(),
    )
    .expect("reopen saved project");
    let suite = reopened
        .project()
        .device(purloom_core::DeviceId(owner_id))
        .and_then(|d| d.inner.as_deref())
        .expect("reopened container suite");
    let projected = purloom_features::snapshot::project_suite_container(owner_id, suite)
        .expect("reopened container projection");
    assert_eq!(projected.layers.len(), 3);
    assert!(
        (projected.layers[2].gain_norm - dragged_norm).abs() < 1e-4,
        "reopened L3 gain_norm must match saved value ({} vs {})",
        projected.layers[2].gain_norm,
        dragged_norm
    );
}

fn start_mix_recording(app: &mut SilentE2eApp, mode: purloom_app::studio::AutoWriteMode) {
    assert!(app.pump_until(std::time::Duration::from_secs(3), |a| a
        .studio()
        .audio()
        .is_some_and(|s| !s.playing)));
    app.app_mut().controller_mut().set_auto_write_mode(mode);
    app.dispatch(&[V2Action::TogglePlay]);
    assert!(app.pump_until(std::time::Duration::from_secs(3), |a| a
        .studio()
        .audio()
        .is_some_and(|s| s.playing)));
}

fn verify_protected_take(
    app: &mut SilentE2eApp,
    removal: V2Action,
    expected: [(purloom_core::Target, f64); 2],
) {
    let original = app.studio().project().lanes().clone();
    let history = app.studio().history().undo_len();
    app.app_mut().controller_mut().take_notices();
    app.dispatch(&[removal]);
    let after_removal = app.studio().history().undo_len();
    let notices = app.app_mut().controller_mut().take_notices();
    app.dispatch(&[V2Action::Stop]);
    for (target, value) in expected {
        let lane = app
            .studio()
            .project()
            .lanes_of_target(&target)
            .next()
            .unwrap_or_else(|| panic!("stopping lost {target:?}"));
        assert!((lane.points().last().unwrap().value - value).abs() < 1e-6);
    }
    assert_eq!(after_removal, history);
    assert!(notices
        .iter()
        .any(|s| s.contains("停止") && s.contains("自动化")));
    assert_eq!(app.studio().history().undo_len(), history + 1);
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(app.studio().project().lanes(), &original);
}

#[test]
fn rv1_automation_latch_protects_both_tracks_but_allows_unrelated_deletion() {
    use purloom_core::Target;
    use purloom_features::{ControlPhase, TrackKindVm};
    let mut app = SilentE2eApp::new();
    let first = app.studio().project().tracks()[0].id;
    let second = app.studio().project().tracks()[1].id;
    app.dispatch(&[V2Action::AddTrack {
        kind: TrackKindVm::Audio,
        name: None,
    }]);
    let unrelated = purloom_core::TrackId(app.vm().selected_track_id);
    start_mix_recording(&mut app, purloom_app::studio::AutoWriteMode::Latch);
    app.dispatch(&[
        V2Action::SetTrackGainDb {
            track_id: first.0,
            db: -6.0,
            phase: ControlPhase::End,
        },
        V2Action::SetTrackPan {
            track_id: second.0,
            pan: 0.75,
            phase: ControlPhase::End,
        },
        V2Action::DeleteSelectedTrack,
    ]);
    assert!(app.studio().project().track(unrelated).is_none());
    app.dispatch(&[V2Action::SelectTrack(second.0)]);
    verify_protected_take(
        &mut app,
        V2Action::DeleteSelectedTrack,
        [
            (Target::Gain(first), 10_f64.powf(-6.0 / 20.0)),
            (Target::Pan(second), 0.75),
        ],
    );
    assert!(app.studio().project().track(second).is_some());
    app.dispatch(&[V2Action::DeleteSelectedTrack]);
    assert!(app.studio().project().track(second).is_none());
}

fn write_gain_and_node_parameter(
    app: &mut SilentE2eApp,
    node: u64,
    key: &str,
) -> [(purloom_core::Target, f64); 2] {
    use purloom_core::{Addr, DeviceId, ParamKey, Target, TrackId};
    use purloom_features::{ControlPhase, TrackKindVm};
    app.dispatch(&[V2Action::AddTrack {
        kind: TrackKindVm::Audio,
        name: None,
    }]);
    let other = app.vm().selected_track_id;
    start_mix_recording(app, purloom_app::studio::AutoWriteMode::Write);
    app.dispatch(&[
        V2Action::SetTrackGainDb {
            track_id: other,
            db: -12.0,
            phase: ControlPhase::End,
        },
        V2Action::SetDeviceParam {
            device_id: node,
            param_id: 0,
            param_key: key.into(),
            value: 0.625,
            phase: ControlPhase::End,
        },
    ]);
    let parameter = Target::Param(Addr {
        device: DeviceId(node),
        key: ParamKey::new(key).unwrap(),
    });
    [
        (Target::Gain(TrackId(other)), 10_f64.powf(-12.0 / 20.0)),
        (parameter, 0.625),
    ]
}

#[test]
fn rv1_automation_write_protects_track_owning_a_nested_parameter() {
    let (mut app, owner) = fx_dock();
    let node = add_processor(&mut app, owner, 1, "purloom.lowpass");
    let rack_track = app.vm().selected_track_id;
    let expected = write_gain_and_node_parameter(&mut app, node, "cutoff");
    app.dispatch(&[V2Action::SelectTrack(rack_track)]);
    verify_protected_take(&mut app, V2Action::DeleteSelectedTrack, expected);
    assert!(app
        .studio()
        .project()
        .track(purloom_core::TrackId(rack_track))
        .is_some());
}

#[test]
fn rv1_automation_write_protects_graph_node() {
    use purloom_core::DeviceId;
    let (mut app, owner) = fx_dock();
    let node = add_processor(&mut app, owner, 1, "purloom.lowpass");
    let expected = write_gain_and_node_parameter(&mut app, node, "cutoff");
    let remove = V2Action::RemoveGraphNode {
        owner_id: owner,
        node_id: node,
    };
    verify_protected_take(&mut app, remove.clone(), expected);
    assert!(app.studio().project().device(DeviceId(node)).is_some());
    app.dispatch(&[remove]);
    assert!(app.studio().project().device(DeviceId(node)).is_none());
}

#[test]
fn rv1_automation_write_protects_modulator_slot() {
    use purloom_core::DeviceId;
    let mut app = SilentE2eApp::new();
    app.dispatch(&[V2Action::AddDevice {
        track_id: app.vm().selected_track_id,
        kind: "purloom.peak-eq".into(),
    }]);
    let owner = DeviceId(app.vm().selected_device_id);
    app.dispatch(&[V2Action::AssignModulator {
        device_id: owner.0,
        mod_kind: "lfo".into(),
        param_key: "freq".into(),
        depth: 0.5,
    }]);
    let node = app.studio().device_mod_routes(owner)[0].source_device;
    let expected = write_gain_and_node_parameter(&mut app, node.0, "rate");
    let remove = V2Action::RemoveModulatorSlot {
        device_id: owner.0,
        mod_node_id: node.0,
    };
    verify_protected_take(&mut app, remove.clone(), expected);
    assert!(app.studio().project().device(node).is_some());
    app.dispatch(&[remove]);
    assert!(app.studio().project().device(node).is_none());
}

#[test]
fn rv1_automation_write_does_not_rearm_deleted_nodes_on_a_second_pass() {
    let (mut app, owner) = fx_dock();
    let node = add_processor(&mut app, owner, 1, "purloom.lowpass");
    let [(gain, _), _] = write_gain_and_node_parameter(&mut app, node, "cutoff");
    app.dispatch(&[V2Action::Stop]);
    assert!(app
        .studio()
        .project()
        .lanes_of_target(&gain)
        .next()
        .is_some());
    app.dispatch(&[
        V2Action::Undo,
        V2Action::RemoveGraphNode {
            owner_id: owner,
            node_id: node,
        },
    ]);
    assert!(app
        .studio()
        .project()
        .device(purloom_core::DeviceId(node))
        .is_none());
    assert!(app
        .studio()
        .project()
        .lanes_of_target(&gain)
        .next()
        .is_none());
    assert!(app.pump_until(std::time::Duration::from_secs(3), |a| a
        .studio()
        .audio()
        .is_some_and(|s| !s.playing)));
    app.dispatch(&[V2Action::TogglePlay, V2Action::Stop]);
    assert!(app
        .studio()
        .project()
        .lanes_of_target(&gain)
        .next()
        .is_some());
}

#[test]
fn rv1_automation_failed_batch_retries_both_original_streams_after_undo() {
    use purloom_core::{Target, Tick};
    let mut app = SilentE2eApp::new_without_playback();
    let studio = app.studio_mut();
    let first = studio.project().tracks()[0].id;
    let second = studio.project().tracks()[1].id;
    let targets = [Target::Gain(first), Target::Pan(second)];
    let mut take = studio.begin_auto_record(purloom_app::studio::AutoWriteMode::Latch);
    take.start_transport(Tick::ZERO);
    for target in &targets {
        take.begin_touch(target.clone(), Tick(120), 0.25);
        take.record_sample(target.clone(), Tick(240), 0.75);
    }
    take.stop_transport(Tick(480));
    let original = studio.project().lanes().clone();
    assert!(studio.remove_tracks(&[second]).changed);
    let rejected = studio.flush_auto_record(&mut take);
    assert!(!rejected.changed && rejected.message.is_some());
    assert_eq!(studio.project().lanes(), &original);
    assert!(studio.undo().changed);
    assert!(studio.flush_auto_record(&mut take).changed);
    for target in targets {
        let lane = studio.project().lanes_of_target(&target).next().unwrap();
        assert_eq!(lane.value_at(Tick(120)), Some(0.25));
        assert_eq!(lane.value_at(Tick(240)), Some(0.75));
        assert_eq!(lane.points().last().unwrap().tick, Tick(480));
    }
    assert!(!studio.flush_auto_record(&mut take).changed);
    assert!(studio.undo().changed);
    assert_eq!(studio.project().lanes(), &original);
}

fn stop_held_fader(mode: purloom_app::studio::AutoWriteMode) {
    use purloom_app::studio::{AutoWriteMode, Services, Studio};
    use purloom_core::{Target, TrackId};
    use purloom_features::{footer, mixer, ControlPhase};
    let dir = crate::harness::TempDir::new("held-take");
    let folder = dir.child("song");
    let mut app = SilentE2eApp::new();
    app.click_widget(footer::ID_VIEW_MIX);
    let first = TrackId(app.vm().tracks[0].id);
    let second = TrackId(app.vm().tracks[1].id);
    app.dispatch(&[V2Action::SelectTrack(first.0)]);
    let original = app.studio().project().lanes().clone();
    let base = app.studio().project().track(first).unwrap().mix.gain;
    start_mix_recording(&mut app, mode);
    app.dispatch(&[V2Action::SetTrackPan {
        track_id: second.0,
        pan: -0.375,
        phase: ControlPhase::End,
    }]);
    let from = app
        .require_hit(mixer::ID_MIX_FADER_BASE.child(first.0))
        .center();
    let to = Point::new(from.x, from.y + 30.0);
    app.drag_hold_from_to(from, to, Modifiers::default());
    app.tick();
    let held = app.studio().project().track(first).unwrap().mix.gain;
    assert!(held < base);
    let history = app.studio().history().undo_len();
    if mode == AutoWriteMode::Latch {
        app.press_key(Key::Space, Modifiers::default());
    } else {
        app.dispatch(&[V2Action::Stop]);
    }
    assert!(app.pump_until(std::time::Duration::from_secs(3), |a| a
        .studio()
        .audio()
        .is_some_and(|s| !s.playing)));
    let recorded = app.studio().project().lanes().clone();
    for (target, value) in [
        (Target::Gain(first), f64::from(held)),
        (Target::Pan(second), -0.375),
    ] {
        let lane = app
            .studio()
            .project()
            .lanes_of_target(&target)
            .next()
            .unwrap_or_else(|| panic!("{mode:?} lost {target:?} while holding the fader"));
        assert!((lane.points().last().unwrap().value - value).abs() < 1e-5);
    }
    assert_eq!(app.studio().history().undo_len(), history + 1);
    let up = app.pointer_up(to);
    assert!(!up
        .frame
        .actions
        .iter()
        .any(|action| matches!(action, V2Action::SetTrackGainDb { .. })));
    assert_eq!(app.studio().project().lanes(), &recorded);
    assert_eq!(app.studio().project().track(first).unwrap().mix.gain, held);
    app.dispatch(&[V2Action::SaveAs {
        folder: Some(folder.clone()),
    }]);
    let reopened = Studio::open_folder(&folder, Services::headless()).unwrap();
    assert_eq!(reopened.project().lanes(), &recorded);
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(app.studio().project().lanes(), &original);
}

#[test]
fn rv1_held_fader_latch_space_saves_both_curves_before_pointer_up() {
    stop_held_fader(purloom_app::studio::AutoWriteMode::Latch);
}

#[test]
fn rv1_held_fader_write_stop_saves_both_curves_before_pointer_up() {
    stop_held_fader(purloom_app::studio::AutoWriteMode::Write);
}

fn peak_eq_drag_fixture() -> (SilentE2eApp, u64, Point, Point) {
    let mut app = SilentE2eApp::new();
    app.set_viewport(1920, 1080, 1.0);
    let ws = &mut app.workbench_mut().workspace;
    ws.bottom_open = true;
    ws.bottom_tab = purloom_ui_core::BottomTab::Devices;
    ws.bottom_height = 264.0;
    select_midi_clip(&mut app);
    let id = app
        .vm()
        .devices
        .iter()
        .find(|dev| dev.name == "Peak EQ")
        .unwrap()
        .id;
    let from = app
        .require_hit(device_dock::ID_EQ_NODE_BASE.child(id * 16))
        .center();
    let to = Point::new(from.x + 20.0, from.y - 12.0);
    (app, id, from, to)
}

#[test]
fn rv1_eq_diagonal_drag_escape_restores_both_axes_and_history() {
    use purloom_core::DeviceId;
    let (mut app, id, from, to) = peak_eq_drag_fixture();
    let original = app.studio().project().device(DeviceId(id)).unwrap().clone();
    let history = app.studio().history().undo_len();
    app.drag_hold_from_to(from, to, Modifiers::default());
    assert_ne!(app.studio().project().device(DeviceId(id)), Some(&original));
    app.press_key(Key::Escape, Modifiers::default());
    app.pointer_up(to);
    app.tick();
    assert_eq!(app.studio().project().device(DeviceId(id)), Some(&original));
    assert_eq!(app.studio().history().undo_len(), history);
    app.drag_from_to(from, to, Modifiers::default());
    assert_ne!(app.studio().project().device(DeviceId(id)), Some(&original));
    assert_eq!(app.studio().history().undo_len(), history + 1);
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(app.studio().project().device(DeviceId(id)), Some(&original));
}

#[test]
fn rv1_eq_touch_keeps_existing_q_and_undoes_both_axes_together() {
    use purloom_core::{Addr, Command, DeviceId, LanePoint, ParamKey, Shape, Target, Tick};
    let (mut app, id, from, to) = peak_eq_drag_fixture();
    let target = |key: &str| {
        Target::Param(Addr {
            device: DeviceId(id),
            key: ParamKey::new(key).unwrap(),
        })
    };
    let q = target("q");
    assert!(
        app.studio_mut()
            .commit(Command::AddLane {
                target: q.clone(),
                points: vec![LanePoint {
                    tick: Tick::ZERO,
                    value: 0.9,
                    shape: Shape::Linear
                }],
            })
            .changed
    );
    let original = app.studio().project().lanes().clone();
    let device = app.studio().project().device(DeviceId(id)).unwrap().clone();
    let history = start_touch_playback(&mut app);
    app.drag_hold_from_to(from, to, Modifiers::default());
    app.pointer_up(to);
    app.dispatch(&[V2Action::Stop]);
    let project = app.studio().project();
    for axis in [target("freq"), target("gain_db")] {
        assert!(project.lanes_of_target(&axis).next().is_some(), "{axis:?}");
    }
    let q_lane = project.lanes_of_target(&q).next().unwrap();
    assert_eq!(Some(q_lane), original.get(&q_lane.id));
    assert_eq!(project.device(DeviceId(id)), Some(&device));
    assert_eq!(app.studio().history().undo_len(), history + 1);
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(app.studio().project().lanes(), &original);
}

#[test]
fn rv1_automation_touch_retries_after_curve_conflict() {
    use purloom_core::{Addr, Command, DeviceId, ParamKey, SegmentCurve, Shape, Target, Tick};
    let (mut app, id) = touch_lane_fixture(0, 3840, Shape::Linear);
    let eq = app
        .vm()
        .devices
        .iter()
        .find(|dev| dev.name == "Peak EQ")
        .unwrap();
    let other = Target::Param(Addr {
        device: DeviceId(eq.id),
        key: ParamKey::new("freq").unwrap(),
    });
    let original = app.studio().project().lanes().clone();
    let target = app.studio().project().lane(id).unwrap().target.clone();
    assert!(
        app.studio_mut()
            .commit(Command::SetSegmentCurve {
                target: target.clone(),
                tick: Tick::ZERO,
                curve: Some(SegmentCurve::SCurve { tension: 1.0 / 3.0 }),
            })
            .changed
    );
    let ctrl = app.app_mut().controller_mut();
    for (addr, value) in [(other.clone(), 0.625), (target, 0.25)] {
        ctrl.record_automation_gesture(
            addr,
            Tick(1921),
            value,
            purloom_features::ControlPhase::Begin,
        );
    }
    let history = ctrl.studio().history().undo_len();
    assert!(!ctrl.flush_auto_record_session());
    assert!(ctrl.last_error().is_some_and(|s| s.contains("曲线")));
    assert_eq!(ctrl.studio().history().undo_len(), history);
    assert_eq!(ctrl.studio().project().lanes(), &original);
    let temp = crate::harness::TempDir::new("pending-touch");
    let destination = temp.child("replacement");
    let generation = ctrl.studio().generation();
    ctrl.set_unsaved_choice(purloom_app::lifecycle::Choice::Discard);
    ctrl.dispatch_actions(&[V2Action::NewProject {
        folder: Some(destination.clone()),
    }]);
    assert_eq!(ctrl.studio().generation(), generation);
    assert!(!destination.exists());
    assert_eq!(ctrl.studio().history().undo_len(), history);
    assert!(ctrl.studio_mut().undo().changed);
    assert!(ctrl.flush_auto_record_session());
    let project = ctrl.studio().project();
    assert_eq!(project.lane(id).unwrap().value_at(Tick(1921)), Some(0.25));
    assert_eq!(
        project
            .lanes_of_target(&other)
            .next()
            .unwrap()
            .value_at(Tick(1921)),
        Some(0.625)
    );
    assert!(ctrl.studio_mut().undo().changed);
    assert_eq!(ctrl.studio().project().lanes(), &original);
}

fn cancel_recorded_eq_drag(mode: purloom_app::studio::AutoWriteMode) {
    use purloom_core::{Addr, DeviceId, ParamKey, Target};
    use purloom_features::ControlPhase;
    let (mut app, id, _, _) = peak_eq_drag_fixture();
    let target = |key: &str| {
        Target::Param(Addr {
            device: DeviceId(id),
            key: ParamKey::new(key).unwrap(),
        })
    };
    start_mix_recording(&mut app, mode);
    app.dispatch(&[V2Action::SetDeviceParam {
        device_id: id,
        param_id: 0,
        param_key: "freq".into(),
        value: 0.375,
        phase: ControlPhase::End,
    }]);
    let from = app
        .require_hit(device_dock::ID_EQ_NODE_BASE.child(id * 16))
        .center();
    let to = Point::new(from.x + 20.0, from.y - 12.0);
    let before = app.studio().project().device(DeviceId(id)).unwrap().clone();
    app.drag_hold_from_to(from, to, Modifiers::default());
    assert_ne!(app.studio().project().device(DeviceId(id)), Some(&before));
    app.press_key(Key::Escape, Modifiers::default());
    app.pointer_up(to);
    app.dispatch(&[V2Action::Stop]);
    let project = app.studio().project();
    assert_eq!(project.device(DeviceId(id)), Some(&before));
    let freq = target("freq");
    let lane = project.lanes_of_target(&freq).next().unwrap();
    assert_eq!(lane.points().last().unwrap().value, 0.375);
    assert!(project.lanes_of_target(&target("gain_db")).next().is_none());
    if mode == purloom_app::studio::AutoWriteMode::Write {
        assert!(app.pump_until(std::time::Duration::from_secs(3), |a| a
            .studio()
            .audio()
            .is_some_and(|s| !s.playing)));
        app.dispatch(&[V2Action::Undo, V2Action::TogglePlay, V2Action::Stop]);
        let project = app.studio().project();
        let lane = project.lanes_of_target(&freq).next().unwrap();
        assert_eq!(lane.points().last().unwrap().value, 0.375);
        assert!(project.lanes_of_target(&target("gain_db")).next().is_none());
    }
}

#[test]
fn rv1_eq_latch_cancel_keeps_previous_recording() {
    cancel_recorded_eq_drag(purloom_app::studio::AutoWriteMode::Latch);
}

#[test]
fn rv1_eq_write_cancel_keeps_previous_recording_and_arms() {
    cancel_recorded_eq_drag(purloom_app::studio::AutoWriteMode::Write);
}

#[test]
fn rv1_eq_touch_can_continue_with_another_control_without_stopping() {
    use purloom_core::{Target, TrackId};
    let (mut app, _, from, to) = peak_eq_drag_fixture();
    let track = TrackId(app.vm().selected_track_id);
    let history = start_touch_playback(&mut app);
    app.drag_from_to(from, to, Modifiers::default());
    assert_eq!(app.studio().history().undo_len(), history + 1);
    let first = app.studio().project().lanes().clone();
    app.dispatch(&[
        V2Action::SetTrackPan {
            track_id: track.0,
            pan: 0.375,
            phase: purloom_features::ControlPhase::End,
        },
        V2Action::Stop,
    ]);
    assert!(app
        .studio()
        .project()
        .lanes_of_target(&Target::Pan(track))
        .next()
        .unwrap()
        .points()
        .iter()
        .any(|p| p.value == 0.375));
    assert_eq!(app.studio().history().undo_len(), history + 2);
    app.dispatch(&[V2Action::Undo]);
    assert_eq!(app.studio().project().lanes(), &first);
}

#[test]
fn pv5_04_native_export_identifies_temporary_plugin_loss() {
    use purloom_engine::{make_mock_descriptor, PluginFormat, WorkerPluginSpec};
    let dir = crate::harness::TempDir::new("warn-external");
    let mut app = dirty_interactive_app(None);
    let track = app
        .studio()
        .project()
        .tracks()
        .iter()
        .find(|t| t.kind == purloom_core::TrackKind::AudioOrInstrument)
        .unwrap()
        .id;
    let desc = make_mock_descriptor(1, "test.transfer", PluginFormat::Vst3, 0);
    app.studio_mut()
        .set_plugin_worker_spec(&desc.stable_id, WorkerPluginSpec::Gain(0.5));
    app.studio_mut()
        .insert_external_plugin(1, track, desc)
        .unwrap();
    for ext in ["mid", "ump", "dawproject"] {
        let name = format!("{}.{ext}", "long-take-".repeat(8));
        let path = dir.child(&name);
        let action = if name.ends_with(".dawproject") {
            V2Action::ExportDawproject {
                path: Some(path.clone()),
            }
        } else {
            V2Action::ExportMidi {
                path: Some(path.clone()),
            }
        };
        app.dispatch_actions(&[action]);
        assert!(path.is_file(), "{:?}", app.notices());
        let notice = app.notices().last().unwrap();
        assert!(
            notice.contains(&name)
                && notice
                    .chars()
                    .take(23)
                    .collect::<String>()
                    .contains("未保留外部插件"),
            "{notice}"
        );
    }
    assert!(app.studio_mut().remove_external_plugin(1));
    app.dispatch_actions(&[V2Action::ExportMidi {
        path: Some(dir.child("plain.mid")),
    }]);
    let notice = app.notices().last().unwrap();
    assert!(
        notice.contains("plain.mid") && !notice.contains("未保留外部插件"),
        "{notice}"
    );
}

#[test]
fn compact_selection_keeps_edit_split_and_delete_reachable_without_overflow() {
    for audio in [false, true] {
        let mut app = SilentE2eApp::new();
        app.set_viewport(960, 600, 1.);
        let id = if audio {
            select_audio_clip(&mut app)
        } else {
            select_midi_clip(&mut app)
        };
        let bar = current_selection_bar(&app).unwrap();
        assert!(!bar.folded.is_empty());
        let visible: Vec<_> = bar.buttons.iter().map(|b| b.id).collect();
        for key in [
            selection_bar::ID_SELBAR_OPEN_EDITOR,
            arranger::ID_SPLIT,
            arranger::ID_DEL_CLIP,
            selection_bar::ID_SELBAR_MORE,
            selection_bar::ID_SELBAR_CUSTOMIZE,
        ] {
            assert!(visible.contains(&key), "{:?}", bar.buttons);
            assert!(app.hit_rect(key).is_some());
        }
        let history = app.studio().history().undo_len();
        app.click_widget(selection_bar::ID_SELBAR_OPEN_EDITOR);
        app.tick();
        assert_eq!(app.vm().selected_clip_id, id);
        assert!(app.workbench().workspace.bottom_open);
        assert_eq!(
            app.workbench().workspace.bottom_tab,
            purloom_ui_core::BottomTab::Clip
        );
        assert_eq!(app.studio().history().undo_len(), history);
    }
}

#[test]
fn compact_range_puts_the_loop_action_beside_split_without_losing_customize() {
    let mut app = SilentE2eApp::new();
    app.set_viewport(960, 600, 1.);
    select_range(&mut app);
    let bar = current_selection_bar(&app).unwrap();
    for key in [
        selection_bar::ID_SELBAR_LOOP_RANGE,
        arranger::ID_SPLIT,
        arranger::ID_DEL_CLIP,
        selection_bar::ID_SELBAR_MORE,
        selection_bar::ID_SELBAR_CUSTOMIZE,
    ] {
        assert!(bar.buttons.iter().any(|b| b.id == key), "{:?}", bar.buttons);
    }
}

#[test]
fn delete_has_a_distinct_icon_from_closing_the_editor_in_every_context() {
    let mut app = SilentE2eApp::new();
    for context in 0..4 {
        match context {
            0 => {
                select_audio_clip(&mut app);
            }
            1 => {
                select_midi_clip(&mut app);
            }
            2 => {
                select_multi_clips(&mut app);
            }
            _ => select_range(&mut app),
        }
        for (w, h) in [(960, 600), (1280, 720), (1920, 1080)] {
            app.set_viewport(w, h, 1.);
            let bar = current_selection_bar(&app).unwrap();
            let del = bar
                .buttons
                .iter()
                .find(|b| b.id == arranger::ID_DEL_CLIP)
                .unwrap();
            assert_ne!(del.icon, Icon::Close);
            if w >= 1440 || (w >= 1280 && context < 2) {
                assert!(bar.show_badge);
            }
        }
    }
}
