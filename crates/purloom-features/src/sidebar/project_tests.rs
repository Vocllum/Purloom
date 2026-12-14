use super::*;
use crate::{DeviceVm, TrackVm, V2Action, V2Workbench};
use purloom_gfx::Point;
use purloom_ui_core::{InputEvent, Modifiers, PointerButton};

fn project() -> V2Workbench {
    let mut vm = StudioViewModel::empty(None);
    vm.tracks = (0..36)
        .map(|i| TrackVm {
            id: 100 + i * 3,
            name: "和声".to_owned(),
            ..Default::default()
        })
        .collect();
    vm.selected_track_id = vm.tracks[0].id;
    vm.devices = (0..29)
        .map(|i| DeviceVm {
            id: 800 + i * 7,
            name: "效果器".to_owned(),
            enabled: true,
            ..Default::default()
        })
        .collect();
    let mut wb = V2Workbench::bundled_for_tests(vm);
    wb.workspace.right_tab = RightTab::Project;
    wb
}

fn wheel(pos: Point, delta: f32) -> InputEvent {
    InputEvent::Wheel {
        pos,
        delta: Point::new(0.0, delta),
        mods: Modifiers::default(),
    }
}

fn click(pos: Point, time: f64) -> [InputEvent; 2] {
    [
        InputEvent::PointerDown {
            pos,
            button: PointerButton::Primary,
            mods: Modifiers::default(),
            time,
        },
        InputEvent::PointerUp {
            pos,
            button: PointerButton::Primary,
            time: time + 0.02,
        },
    ]
}

fn rect(wb: &V2Workbench, id: WidgetId) -> Rect {
    wb.hit_stack()
        .get(id)
        .unwrap_or_else(|| panic!("not reachable: {id:?}"))
        .rect
}

#[test]
fn project_rail_scroll_reaches_every_track_and_device_at_both_window_sizes() {
    for (width, height) in [(960, 600), (1280, 720)] {
        let mut wb = project();
        wb.frame(width, height, 1.0, 0.016, &[]);
        let footer = rect(&wb, ID_PROJ_EXPORT_MIDI);
        let device = rect(&wb, ID_PROJ_DEVICE_BASE.child(800));
        let track_ids: Vec<_> = wb
            .vm
            .tracks
            .iter()
            .map(|t| ID_PROJ_TRACK_BASE.child(t.id))
            .collect();
        let device_ids: Vec<_> = wb
            .vm
            .devices
            .iter()
            .map(|d| ID_PROJ_DEVICE_BASE.child(d.id))
            .collect();
        for (i, ids) in [track_ids, device_ids].into_iter().enumerate() {
            let pos = rect(&wb, ids[0]).center();
            let mut unseen = ids.clone();
            for _ in 0..=ids.len() {
                unseen.retain(|id| {
                    wb.hit_stack()
                        .get(*id)
                        .is_none_or(|hit| hit.rect.height < 23.9)
                });
                if unseen.is_empty() {
                    break;
                }
                let out = wb.frame(width, height, 1.0, 0.016, &[wheel(pos, -48.0)]);
                assert!(out.actions.is_empty());
            }
            assert!(
                unseen.is_empty(),
                "{width}x{height}, pane {i}: {} unreachable rows",
                unseen.len()
            );
            assert!(wb.hit_stack().get(ids[0]).is_none());
            assert_eq!(rect(&wb, ID_PROJ_EXPORT_MIDI), footer);
            if i == 0 {
                assert_eq!(rect(&wb, ID_PROJ_DEVICE_BASE.child(800)), device);
            }
        }
    }
}

#[test]
fn project_rail_scrolled_clicks_use_ids_and_reset_the_chain_on_track_change() {
    let mut wb = project();
    let frame = |wb: &mut V2Workbench, events: &[InputEvent]| {
        wb.frame(960, 600, 1.0, 0.016, events).actions
    };
    frame(&mut wb, &[]);
    let first_track = rect(&wb, ID_PROJ_TRACK_BASE.child(100));
    let first_device = rect(&wb, ID_PROJ_DEVICE_BASE.child(800));
    let tid = wb.vm.tracks.last().unwrap().id;
    let did = wb.vm.devices.last().unwrap().id;
    frame(
        &mut wb,
        &[
            wheel(first_track.center(), -5000.0),
            wheel(first_device.center(), -5000.0),
        ],
    );
    let last_device = rect(&wb, ID_PROJ_DEVICE_BASE.child(did));
    let bypass = rect(&wb, ID_PROJ_DEVICE_BYPASS_BASE.child(did));
    assert_eq!(
        frame(&mut wb, &click(last_device.center(), 0.1)),
        [V2Action::SelectDevice(did)]
    );
    assert_eq!(
        frame(&mut wb, &click(bypass.center(), 0.5)),
        [V2Action::ToggleDeviceBypass(did)]
    );
    assert!(!wb.vm.devices.last().unwrap().enabled);
    assert!(wb.vm.devices[0].enabled);
    let last_track = rect(&wb, ID_PROJ_TRACK_BASE.child(tid));
    assert_eq!(
        frame(&mut wb, &click(last_track.center(), 0.9)),
        [V2Action::SelectTrack(tid)]
    );
    assert_eq!(rect(&wb, ID_PROJ_DEVICE_BASE.child(800)), first_device);
    assert_eq!(rect(&wb, ID_PROJ_TRACK_BASE.child(tid)), last_track);
    frame(&mut wb, &[wheel(last_track.center(), 5000.0)]);
    assert_eq!(rect(&wb, ID_PROJ_TRACK_BASE.child(100)), first_track);
}

#[test]
fn project_rail_long_media_list_double_click_triggers_only_the_final_sample() {
    let mut vm = StudioViewModel::empty(None);
    vm.browser_category = BrowserCategory::Samples;
    vm.browser_items = (0..160)
        .map(|i| BrowserItemVm {
            id: 301 + i * 17,
            name: "鼓组".to_owned(),
            entry_key: format!("sample:{i}"),
            category: BrowserCategory::Samples,
            ..Default::default()
        })
        .collect();
    let id = vm.browser_items.last().unwrap().id;
    let mut wb = V2Workbench::bundled_for_tests(vm);
    wb.frame(960, 600, 1.0, 0.016, &[]);
    let pos = rect(&wb, ID_BROWSER_LIST).center();
    wb.frame(960, 600, 1.0, 0.016, &[wheel(pos, -10000.0)]);
    let last = rect(&wb, ID_ITEM_BASE.child(id));
    let button = rect(&wb, ID_ITEM_AUDITION_BASE.child(id));
    assert!(button.bottom() <= rect(&wb, ID_BROWSER_LIST).bottom());
    let double = [click(last.center(), 0.1), click(last.center(), 0.19)].concat();
    let out = wb.frame(960, 600, 1.0, 0.016, &double);
    assert_eq!(
        out.actions,
        [
            V2Action::StartBrowserAudition(id),
            V2Action::TriggerBrowserItem(id)
        ]
    );
    let selected: Vec<_> = wb
        .vm
        .browser_items
        .iter()
        .filter(|item| item.selected)
        .map(|item| item.id)
        .collect();
    assert_eq!(selected, [id]);
}

#[test]
fn project_rail_new_project_clears_offsets_even_if_ids_repeat() {
    let mut wb = project();
    wb.frame(960, 600, 1.0, 0.016, &[]);
    let track = ID_PROJ_TRACK_BASE.child(100);
    let device = ID_PROJ_DEVICE_BASE.child(800);
    let first_track = rect(&wb, track);
    let first_device = rect(&wb, device);
    wb.frame(
        960,
        600,
        1.0,
        0.016,
        &[
            wheel(first_track.center(), -5000.0),
            wheel(first_device.center(), -5000.0),
        ],
    );
    assert!(wb.hit_stack().get(track).is_none());
    assert!(wb.hit_stack().get(device).is_none());
    wb.clear_project_transients();
    wb.frame(960, 600, 1.0, 0.016, &[]);
    assert_eq!(rect(&wb, track), first_track);
    assert_eq!(rect(&wb, device), first_device);
}

#[test]
fn project_rail_audition_follows_sample_identity_not_row_id_or_name() {
    let mut vm = StudioViewModel::empty(None);
    vm.browser_category = BrowserCategory::Samples;
    vm.browser_items = vec![BrowserItemVm {
        id: 19,
        entry_key: "asset:1".into(),
        name: "和声".into(),
        subtitle: "采样".into(),
        category: BrowserCategory::Samples,
        ..Default::default()
    }];
    let mut wb = V2Workbench::bundled_for_tests(vm);
    let press = |wb: &mut V2Workbench, time| {
        wb.frame(960, 600, 1.0, 0.016, &[]);
        let id = wb.vm.browser_items[0].id;
        let pos = rect(wb, ID_ITEM_AUDITION_BASE.child(id)).center();
        wb.frame(960, 600, 1.0, 0.016, &click(pos, time)).actions
    };
    assert_eq!(press(&mut wb, 0.1), [V2Action::StartBrowserAudition(19)]);
    wb.vm.browser_items[0].entry_key = "asset:2".into();
    assert_eq!(press(&mut wb, 0.8), [V2Action::StartBrowserAudition(19)]);
    wb.vm.browser_items[0].id = 77;
    assert_eq!(press(&mut wb, 1.5), [V2Action::StopBrowserAudition]);
    assert_eq!(press(&mut wb, 2.2), [V2Action::StartBrowserAudition(77)]);
    wb.clear_project_transients();
    assert_eq!(press(&mut wb, 2.9), [V2Action::StartBrowserAudition(77)]);
}
