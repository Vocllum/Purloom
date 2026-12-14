use crate::shell::V2Workbench;
use crate::sidebar::{self, SidebarHits, ID_BROWSER_LIST, ID_ITEM_BASE, ID_SEARCH};
use crate::snapshot::{BrowserCategory, V2Action};
use purloom_ui_core::{Key, Modifiers, RightTab, WidgetId};

impl V2Workbench {
    pub(crate) fn set_browser_category(
        &mut self,
        category: BrowserCategory,
        actions: &mut Vec<V2Action>,
    ) {
        self.vm.browser_category = category;
        self.vm.browser_scroll_y = 0.0;
        actions.push(V2Action::SetBrowserCategory(category));
    }

    pub(crate) fn cue_browser_item(&mut self, id: u64, toggle: bool, actions: &mut Vec<V2Action>) {
        let Some(item) = self.vm.browser_items.iter().find(|item| item.id == id) else {
            return;
        };
        if !sidebar::is_auditionable_item(item, self.vm.browser_category) {
            return;
        }
        let key = sidebar::cue_key(item);
        if toggle && self.auditioning_browser_key.as_deref() == Some(key.as_ref()) {
            self.auditioning_browser_key = None;
            actions.push(V2Action::StopBrowserAudition);
            self.workspace.hover_hint = Some(format!("停止试听 › {}", item.name));
        } else {
            self.auditioning_browser_key = Some(key.into_owned());
            actions.push(V2Action::StartBrowserAudition(id));
            self.workspace.hover_hint = Some(format!("试听 › {} · 右方向键停止", item.name));
        }
    }

    pub(super) fn handle_browser_key(
        &mut self,
        layout: &SidebarHits,
        focus: WidgetId,
        key: Key,
        mods: Modifiers,
        actions: &mut Vec<V2Action>,
    ) -> bool {
        if self.workspace.right_tab != RightTab::Browser
            || self.hits.get(ID_BROWSER_LIST).is_none()
            || !matches!(
                key,
                Key::Up | Key::Down | Key::Right | Key::Delete | Key::Enter
            )
        {
            return false;
        }
        let searching = focus == ID_SEARCH;
        if searching && key != Key::Up && key != Key::Down && key != Key::Right {
            return false;
        }
        let category = sidebar::category_for_button(focus);
        let from_controls = searching || category.is_some() || focus == sidebar::ID_TAB_BROWSER;
        if !from_controls
            && !self
                .vm
                .browser_items
                .iter()
                .any(|entry| ID_ITEM_BASE.child(entry.id) == focus)
        {
            return false;
        }
        if mods != Modifiers::default() || key == Key::Delete {
            return true;
        }
        if key == Key::Enter && from_controls {
            if let Some(cat) = category {
                self.set_browser_category(cat, actions);
            }
            return true;
        }
        let filtered = layout.result_indices(&self.vm);
        if filtered.is_empty() {
            return true;
        }
        let cursor = filtered.iter().position(|&n| {
            let item = &self.vm.browser_items[n];
            if from_controls {
                item.selected
            } else {
                ID_ITEM_BASE.child(item.id) == focus
            }
        });
        let index = match key {
            Key::Down => cursor.map_or(0, |n| (n + 1).min(filtered.len() - 1)),
            Key::Up => cursor.unwrap_or(0).saturating_sub(1),
            Key::Right => {
                if let Some(n) = cursor {
                    self.cue_browser_item(self.vm.browser_items[filtered[n]].id, true, actions);
                }
                return true;
            }
            Key::Enter => {
                if let Some(index) = cursor {
                    let id = self.vm.browser_items[filtered[index]].id;
                    let scroll = sidebar::clamp_browser_scroll(layout, self.vm.browser_scroll_y);
                    let reveal = layout.scroll_to_item(id, scroll);
                    if (scroll - reveal).abs() < 0.5 {
                        actions.push(V2Action::TriggerBrowserItem(id));
                    } else {
                        self.vm.browser_scroll_y = reveal;
                    }
                }
                return true;
            }
            _ => return false,
        };
        let next = self.vm.browser_items[filtered[index]].id;
        self.vm.browser_scroll_y = layout.scroll_to_item(next, self.vm.browser_scroll_y);
        for item in &mut self.vm.browser_items {
            item.selected = item.id == next;
        }
        if !searching {
            self.input
                .set_focus(Some(ID_ITEM_BASE.child(next)), &mut Vec::new());
        }
        true
    }
}
