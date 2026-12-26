use super::*;
use crate::{V2Action, V2Workbench};
use purloom_ui_core::{InputEvent, Key, Modifiers};

fn catalog() -> V2Workbench {
    let mut vm = crate::snapshot::test_fixture_vm();
    vm.browser_category = BrowserCategory::Samples;
    vm.browser_items = (0..24)
        .map(|i| BrowserItemVm {
            id: 400 + i * 17,
            entry_key: format!("asset:{}", i + 1),
            section: if i < 12 {
                "人声".into()
            } else {
                "鼓组".into()
            },
            name: format!("片段 {i:02}"),
            subtitle: "预览".into(),
            selected: i == 0,
            category: BrowserCategory::Samples,
            ..Default::default()
        })
        .collect();
    let mut wb = V2Workbench::bundled_for_tests(vm);
    wb.frame(960, 600, 1.0, 0.016, &[]);
    wb
}

fn keys(wb: &mut V2Workbench, keys: &[Key]) -> Vec<V2Action> {
    let events = keys
        .iter()
        .map(|&key| InputEvent::Key {
            key,
            mods: Modifiers::default(),
        })
        .collect::<Vec<_>>();
    wb.frame(960, 600, 1.0, 0.016, &events).actions
}

#[test]
fn browser_keys_reveal_the_whole_result_keep_search_editable_and_use_catalog_ids() {
    let mut wb = catalog();
    wb.input.set_focus(Some(ID_SEARCH), &mut Vec::new());
    let end = wb.vm.browser_items.last().unwrap().id;
    assert!(keys(&mut wb, &[Key::Down; 27]).is_empty());
    assert_eq!(
        wb.vm
            .browser_items
            .iter()
            .find(|it| it.selected)
            .unwrap()
            .id,
        end
    );
    assert_eq!(wb.input.focus(), Some(ID_SEARCH));
    assert!(wb.vm.browser_scroll_y > 0.0);
    let layout = layout_sidebar(Rect::new(0.0, 56.0, 242.0, 508.0), &wb.vm);
    let r = layout.item_rects.last().unwrap().1;
    assert!(r.bottom() <= layout.list_viewport.bottom() + 0.01);
    assert_eq!(
        keys(&mut wb, &[Key::Enter]),
        [V2Action::TriggerBrowserItem(end)]
    );
    let prev = wb.vm.browser_items[22].id;
    assert_eq!(
        keys(&mut wb, &[Key::Up, Key::Enter]),
        [V2Action::TriggerBrowserItem(prev)]
    );
    assert!(keys(&mut wb, &[Key::Up; 30]).is_empty());
    assert_eq!(wb.vm.browser_scroll_y, 0.0);
    assert_eq!(
        keys(&mut wb, &[Key::Char('2')]),
        [V2Action::SetBrowserQuery("2".into())]
    );
}

#[test]
fn browser_row_delete_never_removes_project_audio_and_preview_does_not_insert() {
    let mut wb = catalog();
    let first = wb.vm.browser_items[0].id;
    let next = wb.vm.browser_items[1].id;
    wb.input
        .set_focus(Some(ID_ITEM_BASE.child(first)), &mut Vec::new());
    assert!(keys(&mut wb, &[Key::Delete]).is_empty());
    assert_eq!(
        keys(&mut wb, &[Key::Right]),
        [V2Action::StartBrowserAudition(first)]
    );
    assert_eq!(
        keys(&mut wb, &[Key::Right]),
        [V2Action::StopBrowserAudition]
    );
    assert_eq!(
        keys(&mut wb, &[Key::Down, Key::Enter]),
        [V2Action::TriggerBrowserItem(next)]
    );
    assert_eq!(wb.input.focus(), Some(ID_ITEM_BASE.child(next)));
}

#[test]
fn browser_speakers_only_offer_playable_audio() {
    use BrowserCategory::*;
    let mut wb = catalog();
    wb.vm.browser_items = [
        ("asset:1", Files, 2),
        ("sample:sample.wav", Samples, 2),
        ("clip:77", Clips, 2),
        ("clip:99", Clips, 0),
        ("file:proj:session", Files, 2),
        ("file:midi:part.mid", Files, 0),
        ("preset:layer", Presets, 0),
        ("preset:user:path", Presets, 2),
        ("fx:delay:1", Effects, 2),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (entry_key, category, icon_kind))| BrowserItemVm {
        id: i as u64 + 1,
        entry_key: entry_key.into(),
        category,
        icon_kind,
        ..Default::default()
    })
    .collect();
    for item in &wb.vm.browser_items {
        assert_eq!(
            is_auditionable_item(item, item.category),
            item.id <= 3,
            "{}",
            item.entry_key
        );
    }
}

#[test]
fn browser_filter_never_falls_back_to_an_instrument_for_an_empty_effect_search() {
    let mut wb = catalog();
    wb.vm.browser_category = BrowserCategory::Effects;
    wb.vm.browser_items[0].category = BrowserCategory::Instruments;
    wb.vm.browser_items[0].name = "Synth".into();
    wb.vm.browser_query = "synth".into();
    wb.input.set_focus(Some(ID_SEARCH), &mut Vec::new());
    assert!(filtered_browser_items(&wb.vm).is_empty());
    assert!(keys(&mut wb, &[Key::Down, Key::Enter]).is_empty());
}

#[test]
fn browser_category_tabs_allow_keyboard_filter_navigation_and_cue_without_editing() {
    let mut wb = catalog();
    wb.input
        .set_focus(Some(ID_CAT_BASE.child(2)), &mut Vec::new());
    let first = wb.vm.browser_items[0].id;
    let second = wb.vm.browser_items[1].id;
    assert!(keys(&mut wb, &[Key::Delete]).is_empty());
    assert_eq!(
        keys(&mut wb, &[Key::Right]),
        [V2Action::StartBrowserAudition(first)]
    );
    assert!(keys(&mut wb, &[Key::Down]).is_empty());
    assert_eq!(wb.input.focus(), Some(ID_ITEM_BASE.child(second)));
    wb.input
        .set_focus(Some(ID_CAT_BASE.child(0)), &mut Vec::new());
    assert_eq!(
        keys(&mut wb, &[Key::Enter]),
        [V2Action::SetBrowserCategory(BrowserCategory::Devices)]
    );
    wb.input.set_focus(Some(ID_SUBCAT_EFFECTS), &mut Vec::new());
    assert!(keys(&mut wb, &[Key::Delete]).is_empty());
    assert_eq!(
        keys(&mut wb, &[Key::Enter]),
        [V2Action::SetBrowserCategory(BrowserCategory::Effects)]
    );
}

#[test]
fn browser_effects_filter_ignores_unrelated_media_and_preserves_modulators() {
    let mut wb = catalog();
    wb.vm.browser_category = BrowserCategory::Effects;
    let item = &mut wb.vm.browser_items[3];
    item.entry_key = "mod:purloom.lfo:1".into();
    item.category = BrowserCategory::Effects;
    let target = item.id;
    let ids = filtered_browser_items(&wb.vm)
        .into_iter()
        .map(|item| item.id)
        .collect::<Vec<_>>();
    assert_eq!(ids, [target]);
}

#[test]
fn panel_toggle_keeps_browser_category_query_and_scroll_when_reopened() {
    let mut wb = catalog();
    wb.input.set_focus(Some(ID_SEARCH), &mut Vec::new());
    keys(&mut wb, &[Key::Char('片')]);
    keys(&mut wb, &[Key::Down; 26]);
    let scroll = wb.vm.browser_scroll_y;
    assert!(scroll > 0.);
    let tab = wb.workspace.right_tab;
    let toggle = crate::footer::ID_TOGGLE_RIGHT;
    for open in [false, true] {
        wb.input.set_focus(Some(toggle), &mut Vec::new());
        assert!(keys(&mut wb, &[Key::Enter]).is_empty());
        assert_eq!(wb.workspace.right_open, open);
        assert_eq!(wb.workspace.right_tab, tab);
        assert_eq!(wb.vm.browser_category, BrowserCategory::Samples);
        assert_eq!(wb.vm.browser_query, "片");
        assert_eq!(wb.vm.browser_scroll_y, scroll);
    }
}
