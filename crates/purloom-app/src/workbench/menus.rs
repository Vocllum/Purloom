use purloom_ui::views::{ContextTarget, MenuTitle, NotesTool, NotesToolSet};
use purloom_ui::MenuItem;

use crate::editor::{ActionContext, ActionId, ActionRegistry, AppAction as A};
use crate::studio::Studio;

pub(super) fn shortcut_text(registry: &ActionRegistry, action: A, mac: bool) -> Option<String> {
    registry.app_shortcut_label(action, mac)
}

pub(super) fn project_media_blocked(studio: &Studio) -> Option<&'static str> {
    if !studio.can(A::ImportAudio) {
        return Some("Open a project before adding audio to project media.");
    }
    let jobs = studio.jobs();
    (jobs.opening || jobs.saving || jobs.asking)
        .then_some("Another project operation is in progress.")
}

pub(super) fn build(registry: &ActionRegistry, ctx: &ActionContext, mac: bool) -> Vec<MenuTitle> {
    registry
        .menu_names()
        .into_iter()
        .filter_map(|label| {
            let items: Vec<MenuItem> = registry
                .menu_items(label)
                .into_iter()
                .filter_map(|desc| {
                    let availability = registry.availability(&desc.id, ctx);
                    if !availability.is_visible() {
                        return None;
                    }
                    Some(MenuItem {
                        label: desc.label.to_string(),
                        shortcut: registry.primary_shortcut_label(&desc.id, mac),
                        enabled: availability.is_enabled(),
                        checked: registry.checked(&desc.id, ctx),
                        separator_after: desc
                            .menu_path
                            .as_ref()
                            .is_some_and(|path| path.separator_after),
                    })
                })
                .collect();
            (!items.is_empty()).then(|| MenuTitle {
                label: label.to_owned(),
                items,
            })
        })
        .collect()
}

pub(super) fn action_at(
    registry: &ActionRegistry,
    ctx: &ActionContext,
    menu: usize,
    item: usize,
) -> Option<ActionId> {
    let mut visible_menus = registry.menu_names().into_iter().filter_map(|label| {
        let visible: Vec<ActionId> = registry
            .menu_items(label)
            .into_iter()
            .filter(|desc| registry.availability(&desc.id, ctx).is_visible())
            .map(|desc| desc.id.clone())
            .collect();
        (!visible.is_empty()).then_some(visible)
    });
    visible_menus.nth(menu)?.into_iter().nth(item)
}

pub(super) fn find_action(registry: &ActionRegistry, menu: &str, item: &str) -> Option<ActionId> {
    registry
        .menu_items(menu)
        .into_iter()
        .find(|desc| desc.label.as_ref() == item)
        .map(|desc| desc.id.clone())
}

pub(super) enum Pick {
    App(A),
    DeleteTracks,
    Rename(usize),
    NoteClipAt { track: Option<usize>, tick: i64 },
    Slot(super::launcher::SlotPick),
    ReplaceDevice(super::devices::Replacement),
    Ask(Option<super::ask::Target>),
    ToolShown(NotesTool),
    Unpin(String),
}

impl Pick {
    pub(super) fn action(&self) -> Option<A> {
        match self {
            Pick::App(action) => Some(*action),
            Pick::DeleteTracks => Some(A::DeleteSelection),
            Pick::ToolShown(tool) => Some(A::SetNotesTool(*tool)),
            _ => None,
        }
    }
}

fn item(label: &str, enabled: bool, shortcut: Option<String>, rule: bool) -> MenuItem {
    MenuItem {
        label: label.to_owned(),
        shortcut,
        enabled,
        checked: None,
        separator_after: rule,
    }
}

pub(super) fn tool_items(
    registry: &ActionRegistry,
    shown: NotesToolSet,
    mac: bool,
) -> (Vec<MenuItem>, Vec<Pick>) {
    let last = shown.count() == 1;
    NotesTool::ALL
        .into_iter()
        .map(|tool| {
            let on = shown.contains(tool);
            let row = MenuItem {
                label: tool.name().to_owned(),
                shortcut: shortcut_text(registry, A::SetNotesTool(tool), mac),
                enabled: !(on && last),
                checked: Some(on),
                separator_after: false,
            };
            (row, Pick::ToolShown(tool))
        })
        .unzip()
}

pub(super) fn context_items(
    studio: &Studio,
    registry: &ActionRegistry,
    target: ContextTarget,
    mac: bool,
    note_clip: bool,
) -> (Vec<MenuItem>, Vec<Pick>) {
    let action = |label: &str, action: A, rule: bool| {
        let shown = item(
            label,
            studio.can(action),
            shortcut_text(registry, action, mac),
            rule,
        );
        (shown, Pick::App(action))
    };
    let own = |label: &str, action: A, rule: bool| {
        let shown = item(label, true, shortcut_text(registry, action, mac), rule);
        (shown, Pick::App(action))
    };
    let mut rows = match target {
        ContextTarget::Clip(_) if note_clip => vec![
            own("Duplicate", A::DuplicateSelection, false),
            own("Delete", A::DeleteSelection, false),
        ],
        ContextTarget::Clip(_) => vec![
            action("Duplicate", A::DuplicateSelection, false),
            action("Split at start marker", A::SplitAtPlayStart, true),
            action("Delete", A::DeleteSelection, false),
        ],
        ContextTarget::Track(row) => vec![
            (item("Rename", true, None, true), Pick::Rename(row)),
            action("Move up", A::MoveTrackUp, false),
            action("Move down", A::MoveTrackDown, true),
            (
                item(
                    "Delete track",
                    studio.can(A::DeleteSelection),
                    shortcut_text(registry, A::DeleteSelection, mac),
                    false,
                ),
                Pick::DeleteTracks,
            ),
        ],
        ContextTarget::Empty { track, tick } => vec![
            (
                item("Add note clip here", studio.is_open(), None, false),
                Pick::NoteClipAt {
                    track,
                    tick: tick.round().clamp(0.0, purloom_core::MAX_TIME as f64) as i64,
                },
            ),
            action("Add audio track", A::AddAudioTrack, false),
            action("Import audio\u{2026}", A::ImportAudio, false),
        ],
    };
    if matches!(target, ContextTarget::Track(_) | ContextTarget::Clip(_)) {
        rows.push((
            item("Ask Assistant…", true, None, false),
            Pick::Ask(super::ask::Target::context(studio.project(), target)),
        ));
    }
    rows.into_iter().unzip()
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;
    use std::collections::BTreeSet;

    use super::*;
    use crate::editor::{ActionDescriptor, ActionHandlerKind, ActionScope, MenuPath};

    #[test]
    fn top_level_menus_build_and_dispatch_from_action_registry_in_canonical_order() {
        let registry = ActionRegistry::builtins();
        let closed = ActionContext::default();
        let built = build(&registry, &closed, false);
        let titles: Vec<&str> = built.iter().map(|m| m.label.as_str()).collect();
        assert_eq!(titles, ["File", "Edit", "Add", "View"]);

        for (menu_idx, menu_title) in built.iter().enumerate() {
            for (item_idx, item) in menu_title.items.iter().enumerate() {
                let id = action_at(&registry, &closed, menu_idx, item_idx).unwrap();
                let desc = registry.get(&id).unwrap();
                assert_eq!(desc.label.as_ref(), item.label);
                assert_eq!(
                    find_action(&registry, &menu_title.label, &item.label),
                    Some(id)
                );
            }
        }
    }

    #[test]
    fn extension_menu_items_appear_only_when_extension_is_enabled_and_action_at_matches() {
        let mut registry = ActionRegistry::builtins();
        let mut ext_action = ActionDescriptor::extension(
            "acme_meters",
            "reset_peaks",
            "Reset Meter Peaks",
            "Meters",
            ActionScope::Global,
        );
        ext_action.menu_path = Some(MenuPath::top("View", 999, false));
        registry
            .register_extension_action("acme_meters", ext_action)
            .unwrap();

        let ext_id = ActionId::extension("acme_meters", "reset_peaks");
        let disabled_ctx = ActionContext::default();
        let disabled_menus = build(&registry, &disabled_ctx, false);
        let view_disabled = disabled_menus.iter().find(|m| m.label == "View").unwrap();
        assert!(!view_disabled
            .items
            .iter()
            .any(|i| i.label == "Reset Meter Peaks"));

        let enabled_ctx = ActionContext {
            enabled_extensions: BTreeSet::from(["acme_meters".to_owned()]),
            ..ActionContext::default()
        };
        let enabled_menus = build(&registry, &enabled_ctx, false);
        let view_idx = enabled_menus
            .iter()
            .position(|m| m.label == "View")
            .unwrap();
        let item_idx = enabled_menus[view_idx]
            .items
            .iter()
            .position(|i| i.label == "Reset Meter Peaks")
            .unwrap();
        assert_eq!(
            action_at(&registry, &enabled_ctx, view_idx, item_idx),
            Some(ext_id)
        );
    }

    #[test]
    fn tempo_is_a_bar_only_command_without_a_menu_path() {
        let registry = ActionRegistry::builtins();
        let tempo = registry.get(&ActionId::builtin("tempo")).unwrap();
        assert!(tempo.menu_path.is_none());
        assert_eq!(
            tempo.search_keywords,
            vec![
                Cow::Borrowed("bpm"),
                Cow::Borrowed("tempo"),
                Cow::Borrowed("speed"),
            ]
        );
        assert!(matches!(tempo.handler, ActionHandlerKind::Workbench(_)));
    }

    #[test]
    fn customize_tools_needs_the_piano_roll_and_says_to_open_a_note_clip() {
        let registry = ActionRegistry::builtins();
        let id = ActionId::builtin("customize_tools");
        let open_with_notes = ActionContext {
            project_open: true,
            notes_dock_open: true,
            ..ActionContext::default()
        };
        let open_without_notes = ActionContext {
            project_open: true,
            notes_dock_open: false,
            ..ActionContext::default()
        };
        assert!(registry.availability(&id, &open_with_notes).is_enabled());
        assert_eq!(
            registry
                .availability(&id, &open_without_notes)
                .disabled_reason(),
            Some("Open a note clip to customize its tools.")
        );
    }

    #[test]
    fn tool_rows_follow_the_tool_order_with_checks_keys_and_a_greyed_last_tool() {
        let registry = ActionRegistry::builtins();
        let all = NotesToolSet::ALL;
        let (items, picks) = tool_items(&registry, all, false);
        let labels: Vec<_> = items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(labels, ["Select", "Draw", "Erase"]);
        assert!(items.iter().all(|item| item.enabled));
        assert!(items.iter().all(|item| item.checked == Some(true)));
        for (item, tool) in items.iter().zip(NotesTool::ALL) {
            assert_eq!(
                item.shortcut,
                shortcut_text(&registry, A::SetNotesTool(tool), false)
            );
            assert!(item.shortcut.is_some());
        }
        assert!(picks
            .iter()
            .zip(NotesTool::ALL)
            .all(|(pick, tool)| matches!(pick, Pick::ToolShown(found) if *found == tool)));

        let only_draw = NotesToolSet::NONE.with(NotesTool::Draw, true);
        let (items, _) = tool_items(&registry, only_draw, false);
        let state: Vec<_> = items
            .iter()
            .map(|item| (item.enabled, item.checked))
            .collect();
        assert_eq!(
            state,
            [
                (true, Some(false)),
                (false, Some(true)),
                (true, Some(false))
            ]
        );
    }

    #[test]
    fn a_tool_row_names_the_action_whose_key_it_shows() {
        assert_eq!(
            Pick::ToolShown(NotesTool::Erase).action(),
            Some(A::SetNotesTool(NotesTool::Erase))
        );
    }
}
