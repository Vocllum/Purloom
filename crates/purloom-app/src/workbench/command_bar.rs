use purloom_gfx::Rect;
use purloom_ui::theme::{CONTROL_STANDARD, SPACE_1, SPACE_2, SPACE_3, TEXT_13, TRANSPORT_BUTTON};
use purloom_ui::views::{
    CommandAvailability, CommandBarSelection, CommandBarState, CommandBarView, CommandListMode,
    CommandListView, CommandSuggestion, RecordPhase,
};
use purloom_ui::{Event, Key, Ui, WidgetId};

use super::preferences_modal::action_key_from_ui_key;
use super::{ask, record, single_meter, Dialog, Workbench, RENAME};
use crate::editor::{
    ActionContext, ActionHandlerKind, ActionId, ActionRegistry, AppAction as A, DIGITS, LETTERS,
};

const VISIBLE_ROWS: usize = 5;
const BROWSER_SEARCH: WidgetId = WidgetId::new("shell.browser").child(1);
const TEMPO: WidgetId = WidgetId::new("shell.transport").child(6);
const SIGNATURE: WidgetId = WidgetId::new("shell.transport").child(14);
const COMMON_IDS: [&str; VISIBLE_ROWS] = [
    "undo",
    "redo",
    "save_project",
    "add_audio_track",
    "open_project",
];

enum Mode {
    Commands,
    Ask(ask::Ask),
}

#[derive(Default)]
pub(super) struct CommandBar {
    mode: Option<Mode>,
    widgets: CommandBarState,
    entering: bool,
    last_reserved: bool,
    reserved: bool,
    text_pair: bool,
    restore: Option<WidgetId>,
    guarded: usize,
    selected: usize,
    first: usize,
    recent: Vec<ActionId>,
}

impl CommandBar {
    pub(super) fn is_open(&self) -> bool {
        self.mode.is_some()
    }

    pub(super) fn begin_frame(&mut self) -> bool {
        self.text_pair = false;
        std::mem::take(&mut self.reserved)
    }

    pub(super) fn pair_text(&mut self) {
        self.text_pair = true;
    }

    fn take_text_pair(&mut self) -> bool {
        std::mem::take(&mut self.text_pair)
    }

    pub(super) fn invalidate(&mut self) {
        self.close();
        self.restore = None;
        self.guarded = 0;
    }

    fn open(&mut self, mode: Mode) {
        self.mode = Some(mode);
        self.widgets = CommandBarState::default();
        self.entering = true;
        self.restore = None;
        self.reset_selection();
    }

    fn close(&mut self) {
        if self.mode.take().is_some() {
            self.restore = self.widgets.previous_focus.take();
            self.widgets = CommandBarState::default();
        }
        self.entering = false;
    }

    fn reset_selection(&mut self) {
        self.selected = 0;
        self.first = 0;
    }

    fn remember(&mut self, id: ActionId) {
        self.recent.retain(|item| *item != id);
        self.recent.insert(0, id);
        self.recent.truncate(VISIBLE_ROWS);
    }

    fn browser(&self) -> bool {
        matches!(self.mode, Some(Mode::Ask(ask::Ask::BrowserSearch { .. })))
    }
}

fn plain(event: &Event, wanted: Key, allow_repeat: bool) -> bool {
    matches!(event, Event::Key { key, pressed: true, repeat, modifiers }
        if *key == wanted && (allow_repeat || !*repeat) && !modifiers.control && !modifiers.meta && !modifiers.alt)
}

pub(crate) fn opening_key_can_type(event: &Event) -> bool {
    matches!(event, Event::Key { key, modifiers, .. }
        if !modifiers.meta && (!modifiers.control || modifiers.alt) &&
            (LETTERS.contains(key) || DIGITS.contains(key) ||
                matches!(key, Key::Space | Key::Comma | Key::Period | Key::Slash | Key::Plus | Key::Minus)))
}

pub(crate) fn opening_pointer_event(event: &Event) -> bool {
    matches!(
        event,
        Event::PointerPressed { .. }
            | Event::PointerReleased { .. }
            | Event::ButtonPressed { .. }
            | Event::ButtonReleased { .. }
            | Event::Wheel { .. }
    )
}

struct BarEntry {
    id: ActionId,
    label: String,
    group: String,
    shortcut: Option<String>,
    disabled: Option<String>,
}

fn bar_entries(
    query: &str,
    recent: &[ActionId],
    registry: &ActionRegistry,
    ctx: &ActionContext,
    mac: bool,
) -> Vec<BarEntry> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        let mut ranked: Vec<(usize, usize, BarEntry)> = Vec::new();
        for (pos, desc) in registry.all().enumerate() {
            let availability = registry.availability(&desc.id, ctx);
            if !availability.is_visible() {
                continue;
            }
            let recent_pos = recent.iter().position(|id| id == &desc.id);
            let rank = if let Some(index) = recent_pos {
                index
            } else {
                recent.len()
                    + COMMON_IDS
                        .iter()
                        .position(|&id| id == desc.id.as_str())
                        .unwrap_or(COMMON_IDS.len())
            };
            let group = if recent_pos.is_some() {
                "Recent".to_owned()
            } else {
                desc.group.to_string()
            };
            ranked.push((
                rank,
                pos,
                BarEntry {
                    shortcut: registry.primary_shortcut_label(&desc.id, mac),
                    disabled: availability.disabled_reason().map(str::to_owned),
                    id: desc.id.clone(),
                    label: desc.label.to_string(),
                    group,
                },
            ));
        }
        ranked.sort_by_key(|(rank, pos, _)| (*rank, *pos));
        return ranked.into_iter().map(|(_, _, entry)| entry).collect();
    }

    registry
        .search(trimmed)
        .into_iter()
        .filter_map(|(desc, _)| {
            let availability = registry.availability(&desc.id, ctx);
            if !availability.is_visible() {
                return None;
            }
            Some(BarEntry {
                shortcut: registry.primary_shortcut_label(&desc.id, mac),
                disabled: availability.disabled_reason().map(str::to_owned),
                id: desc.id.clone(),
                label: desc.label.to_string(),
                group: desc.group.to_string(),
            })
        })
        .collect()
}

impl Workbench {
    pub(crate) fn command_bar_closing(&self) -> bool {
        self.command_bar.last_reserved && !self.command_bar.is_open()
    }

    pub(crate) fn command_bar_open(&self) -> bool {
        self.command_bar.is_open()
    }

    pub(crate) fn take_backlog_guard(&mut self) -> usize {
        std::mem::take(&mut self.command_bar.guarded)
    }

    pub(crate) fn guard_backlog(&mut self, count: usize) {
        self.command_bar.guarded = if self.command_bar.is_open() {
            count.min(self.input_gate.backlog.len())
        } else {
            0
        };
    }

    pub(crate) fn is_command_bar_shortcut(&self, event: &Event) -> bool {
        if self.command_bar.is_open() || self.dialog() != Dialog::None {
            return false;
        }
        let Event::Key {
            key,
            pressed: true,
            repeat: false,
            modifiers,
        } = *event
        else {
            return false;
        };
        let Some(action_key) = action_key_from_ui_key(key) else {
            return false;
        };
        let scopes = self.active_scopes();
        self.registry
            .resolve_key(
                action_key,
                modifiers,
                &scopes,
                cfg!(target_os = "macos"),
                true,
            )
            .and_then(|id| self.registry.get(id))
            .is_some_and(|desc| desc.handler == ActionHandlerKind::App(A::OpenCommandBar))
    }

    pub(crate) fn open_command_bar(&mut self) {
        if !self.command_bar.is_open() && self.dialog() == Dialog::None {
            self.nav.shell_nav.strip = Default::default();
            self.command_bar.open(Mode::Commands);
            self.frame_state.touched += 1;
        }
    }

    pub(super) fn open_ask(&mut self, ask: ask::Ask, focus: Option<WidgetId>) {
        if !self.command_bar.is_open() && self.dialog() == Dialog::None {
            self.nav.shell_nav.strip = Default::default();
            self.command_bar.open(Mode::Ask(ask));
            self.command_bar.widgets.previous_focus = focus;
            self.frame_state.touched += 1;
        }
    }

    pub(crate) fn take_command_bar_text_pair(&mut self) -> bool {
        self.command_bar.take_text_pair()
    }

    pub(super) fn focus_tempo(&mut self) {
        self.command_bar.restore = Some(TEMPO);
        self.frame_state.touched += 1;
    }

    pub(crate) fn consume_command_bar_text(&mut self) {
        if matches!(self.input_gate.backlog.first(), Some(Event::Text(_))) {
            self.input_gate.backlog.remove(0);
        }
    }

    pub(crate) fn prepare_input_frame(&mut self, ui: &mut Ui, area: Rect) -> Option<bool> {
        let dialog = self.dialog();
        if dialog != Dialog::None {
            self.command_bar.invalidate();
        }
        let modal = (dialog != Dialog::None).then_some((dialog, self.modals.overlays.len()));
        let reserved = self.command_bar.is_open();
        let dialog_opened = modal.is_some() && modal != self.modals.shown_modal;
        if dialog_opened || (reserved && !self.command_bar.last_reserved) {
            let applied = self.studio.finish_held_control();
            self.after(applied);
        }
        if dialog_opened {
            ui.cancel_capture();
        }
        self.modals.shown_modal = modal;
        if reserved {
            if std::mem::take(&mut self.command_bar.entering) {
                if !self.command_bar.browser() {
                    self.command_bar.widgets.previous_focus = ui.focused();
                }
                self.modals.context = None;
                self.workspace_ui.inspector_device_menu = Default::default();
                self.workspace_ui.inspector_channels_menu = Default::default();
                self.input_gate.hovering = 0;
            }
            ui.prepare_command_bar_frame();
        } else if let Some(focus) = self.command_bar.restore.take() {
            if self.command_bar_focus_exists(focus, area) {
                ui.focus(focus);
            }
        }
        self.command_bar.reserved = reserved;
        let changed = std::mem::replace(&mut self.command_bar.last_reserved, reserved) != reserved;
        if changed {
            self.input_gate
                .backlog
                .retain(|event| !matches!(event, Event::Ime(_)));
        }
        changed.then_some(reserved)
    }

    fn command_bar_focus_exists(&self, focus: WidgetId, area: Rect) -> bool {
        let open = self.studio.is_open();
        let layout = self.solve_shell_layout(area, open);
        match focus {
            BROWSER_SEARCH => {
                layout.browser.width > 2.0 * SPACE_3 + 40.0 + SPACE_1
                    && layout.browser.height
                        >= TEXT_13.line_height + CONTROL_STANDARD + 3.0 * SPACE_2
            }
            TEMPO | SIGNATURE => {
                let transport = layout.transport;
                let recording =
                    record::phase_of(self.studio.recording_activity()) != RecordPhase::Idle;
                let run = 4.0 * TRANSPORT_BUTTON + 3.0 * SPACE_1;
                let position_and_tempo = 136.0 + 64.0 + 40.0;
                let gaps = 2.0 * 18.0;
                let recording = if recording {
                    96.0 + SPACE_1 + 64.0 + 18.0
                } else {
                    0.0
                };
                let signature = if focus == SIGNATURE {
                    if single_meter(self.project().meter_map()).is_none() {
                        return false;
                    }
                    SPACE_1 + 56.0
                } else {
                    0.0
                };
                transport.height > 0.0
                    && transport.width
                        >= 2.0 * SPACE_3 + run + position_and_tempo + gaps + recording + signature
            }
            RENAME => self.editor().renaming().is_some_and(|track| {
                self.frame_state
                    .last
                    .as_ref()
                    .filter(|frame| frame.layout.page == layout.page)
                    .and_then(|frame| frame.arrangement.as_ref())
                    .is_some_and(|arrangement| {
                        arrangement.headers.iter().any(|(row, _)| {
                            self.project()
                                .tracks()
                                .get(*row)
                                .is_some_and(|target| target.id == track)
                        })
                    })
            }),
            _ => false,
        }
    }

    pub(super) fn command_bar_pass(
        &mut self,
        ui: &mut Ui,
        bottom: f32,
        events: &[Event],
        width: f64,
    ) {
        if self.dialog() != Dialog::None {
            self.command_bar.invalidate();
            return;
        }
        match &self.command_bar.mode {
            Some(Mode::Commands) => self.command_list(ui, bottom, events, width),
            Some(Mode::Ask(ask)) => {
                let preview = self.ask_preview(ask);
                self.ask_panel(ui, bottom, &preview);
            }
            None => {}
        }
    }

    fn command_list(&mut self, ui: &mut Ui, bottom: f32, events: &[Event], width: f64) {
        let action_ctx = self.action_context();
        let ask_unavailable = Some(self.ask_unavailable());
        let mac = cfg!(target_os = "macos");
        let query = self.command_bar.widgets.query.edit.text().to_owned();
        let commands = bar_entries(
            &query,
            &self.command_bar.recent,
            &self.registry,
            &action_ctx,
            mac,
        );
        let first = self.command_bar.first.min(commands.len());
        let visible = &commands[first..(first + VISIBLE_ROWS).min(commands.len())];
        let suggestions: Vec<_> = visible
            .iter()
            .map(|entry| {
                let availability = match entry.disabled.as_deref() {
                    Some(reason) => CommandAvailability::Unavailable(Some(reason)),
                    None => CommandAvailability::Available,
                };
                CommandSuggestion {
                    label: entry.label.as_str(),
                    shortcut: entry.shortcut.as_deref(),
                    group: Some(entry.group.as_str()),
                    icon: None,
                    availability,
                    pin: None,
                }
            })
            .collect();
        let selected = (!suggestions.is_empty()).then_some(CommandBarSelection::Suggestion(
            self.command_bar.selected.saturating_sub(first),
        ));
        let view = CommandListView {
            suggestions: &suggestions,
            selected,
            ask_unavailable,
            mode: CommandListMode::Run,
        };
        let response = ui.command_bar(
            bottom,
            CommandBarView::Commands(view),
            &mut self.command_bar.widgets,
        );
        if response.escape_pressed || response.outside_pressed {
            self.command_bar.close();
            self.frame_state.touched += 1;
            return;
        }
        if response.field.tab {
            self.command_bar.mode = Some(Mode::Ask(ask::Ask::CommandBarSelection));
            self.frame_state.touched += 1;
            return;
        }
        let updated;
        let commands = if response.field.changed {
            self.command_bar.reset_selection();
            self.frame_state.touched += 1;
            let next_query = self.command_bar.widgets.query.edit.text().to_owned();
            updated = bar_entries(
                &next_query,
                &self.command_bar.recent,
                &self.registry,
                &action_ctx,
                mac,
            );
            &updated
        } else {
            &commands
        };
        if self.command_bar.widgets.query.edit.preedit().is_none() {
            let count = commands.len();
            let previous = self.command_bar.selected;
            for event in events {
                if plain(event, Key::Up, true) {
                    self.command_bar.selected = self.command_bar.selected.saturating_sub(1);
                } else if plain(event, Key::Down, true) && self.command_bar.selected + 1 < count {
                    self.command_bar.selected += 1;
                }
            }
            if self.command_bar.selected != previous {
                self.command_bar.first = self
                    .command_bar
                    .first
                    .min(self.command_bar.selected)
                    .max((self.command_bar.selected + 1).saturating_sub(VISIBLE_ROWS));
                self.frame_state.touched += 1;
            }
        }
        if response.field.submitted && events.iter().any(|event| plain(event, Key::Enter, false)) {
            if let Some(entry) = commands.get(self.command_bar.selected) {
                if entry.disabled.is_none() {
                    let id = entry.id.clone();
                    self.command_bar.remember(id.clone());
                    if id.as_str() != "open_command_bar" {
                        self.command_bar.close();
                    }
                    self.frame_state.touched += 1;
                    self.run_action(&id, width);
                }
            }
        }
    }

    fn ask_panel(&mut self, ui: &mut Ui, bottom: f32, preview: &ask::Preview) {
        let bar = &mut self.command_bar;
        let Some(Mode::Ask(ask)) = &bar.mode else {
            return;
        };
        let view = CommandBarView::Ask(preview.view(ask.question()));
        let response = ui.command_bar(bottom, view, &mut bar.widgets);
        if response.outside_pressed || (response.escape_pressed && bar.browser()) {
            bar.close();
            self.frame_state.touched += 1;
        } else if response.escape_pressed {
            bar.mode = Some(Mode::Commands);
            bar.reset_selection();
            self.frame_state.touched += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rank_for(registry: &ActionRegistry, query: &str, id: &str) -> Option<u8> {
        registry
            .search(query)
            .into_iter()
            .find(|(desc, _)| desc.id.as_str() == id)
            .map(|(_, rank)| rank)
    }

    #[test]
    fn display_name_stable_id_alias_and_subsequence_rank_apart() {
        let registry = ActionRegistry::builtins();
        assert_eq!(rank_for(&registry, "undo", "undo"), Some(0));
        assert_eq!(rank_for(&registry, "toggle snap", "toggle_snap"), Some(1));
        assert_eq!(rank_for(&registry, "tempo", "tempo"), Some(0));
        assert_eq!(rank_for(&registry, "bpm", "tempo"), Some(1));
        assert_eq!(rank_for(&registry, "speed", "tempo"), Some(1));
        assert_eq!(rank_for(&registry, "tmp", "tempo"), Some(4));
        assert_eq!(rank_for(&registry, "bpm", "undo"), None);
    }

    #[test]
    fn every_tempo_alias_puts_tempo_first() {
        let registry = ActionRegistry::builtins();
        let ctx = ActionContext::default();
        for query in ["bpm", "tempo", "speed"] {
            let found = bar_entries(query, &[], &registry, &ctx, false);
            let first = found.first().map(|row| row.id.as_str());
            assert_eq!(first, Some("tempo"), "{query}");
        }
    }
}
