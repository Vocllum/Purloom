use std::collections::BTreeSet;

use purloom_core::{Command, EdgeFadeMode, EdgeFades};
use purloom_ui::theme::{LchAdjust, ThemeManifest};
use purloom_ui::views::{
    AudioMidiSettingsView, ExtensionCardView, ExtensionContribution, ExtensionStatus,
    ExtensionTier as UiExtensionTier, ExtensionsAction, ExtensionsSettingsView,
    GeneralSettingsView, MidiPortView, PreferencesAction, PreferencesState, PreferencesTab,
    PreferencesView, ShortcutRowView, ShortcutsSettingsView, ThemeSettingsView, Tone,
};
use purloom_ui::{ActionRef, Event, Key, Ui, WidgetId};

use super::modals::Overlay;
use super::{Dialog, Workbench};
use crate::editor::{
    ActionChord, ActionHandlerKind, ActionId, ActionKey, ActionScope, ActionTrigger, Keymap,
    Shortcut,
};
use crate::preferences::{ExtensionTier as PrefExtensionTier, ExtensionTrustGrant};
use crate::studio::PreviewVolumeAction;

const PREFERENCES_DIALOG: WidgetId = WidgetId::new("workbench.preferences");
const SAMPLE_RATES: [u32; 4] = [44_100, 48_000, 88_200, 96_000];
const BUFFER_SIZES: [u32; 5] = [64, 128, 256, 512, 1_024];
const SCOPE_LABELS: [&str; 9] = [
    "All",
    "Global",
    "Arrangement",
    "Launcher",
    "Mixer",
    "Piano Roll",
    "Graph",
    "Automation",
    "Audio",
];

fn scope_for_index(index: usize) -> Option<ActionScope> {
    match index {
        1 => Some(ActionScope::Global),
        2 => Some(ActionScope::Arrangement),
        3 => Some(ActionScope::Launcher),
        4 => Some(ActionScope::Mixer),
        5 => Some(ActionScope::PianoRoll),
        6 => Some(ActionScope::Graph),
        7 => Some(ActionScope::Automation),
        8 => Some(ActionScope::Audio),
        _ => None,
    }
}

fn scope_label(scope: ActionScope) -> &'static str {
    match scope {
        ActionScope::Global => "Global",
        ActionScope::Arrangement => "Arrangement",
        ActionScope::Launcher => "Launcher",
        ActionScope::Mixer => "Mixer",
        ActionScope::PianoRoll => "Piano Roll",
        ActionScope::Graph => "Graph",
        ActionScope::Automation => "Automation",
        ActionScope::Audio => "Audio",
        ActionScope::Modal => "Modal",
    }
}

fn ui_extension_tier(tier: PrefExtensionTier) -> UiExtensionTier {
    match tier {
        PrefExtensionTier::ThemeData => UiExtensionTier::Tier1ReadTelemetryAndTheme,
        PrefExtensionTier::SandboxedUi => UiExtensionTier::Tier2CommandAndPanel,
        PrefExtensionTier::Trusted => UiExtensionTier::Tier3WorkspaceAndExternalBridge,
    }
}

fn default_contributions(tier: PrefExtensionTier) -> &'static [ExtensionContribution] {
    match tier {
        PrefExtensionTier::ThemeData => &[ExtensionContribution::Theme],
        PrefExtensionTier::SandboxedUi => {
            &[ExtensionContribution::Command, ExtensionContribution::Panel]
        }
        PrefExtensionTier::Trusted => &[
            ExtensionContribution::Command,
            ExtensionContribution::Panel,
            ExtensionContribution::ExternalBridge,
        ],
    }
}

pub(super) fn action_key_from_ui_key(key: Key) -> Option<ActionKey> {
    ActionKey::from_ui_key(key).or(match key {
        Key::Other(code) if code == u32::from(b'[') => Some(ActionKey::BracketLeft),
        Key::Other(code) if code == u32::from(b']') => Some(ActionKey::BracketRight),
        Key::Other(code) if code == u32::from(b'`') => Some(ActionKey::Backquote),
        _ => None,
    })
}

pub(super) struct PreferencesModal {
    pub(super) state: PreferencesState,
    pub(super) selected_scope: usize,
    pub(super) capturing_action: Option<ActionId>,
    pub(super) autosave_enabled: bool,
    pub(super) welcome_on_startup: bool,
    pub(super) selected_rate: usize,
    pub(super) selected_buffer: usize,
}

impl PreferencesModal {
    pub(super) fn new(tab: PreferencesTab) -> Self {
        let state = PreferencesState {
            tab,
            ..PreferencesState::default()
        };
        Self {
            state,
            selected_scope: 0,
            capturing_action: None,
            autosave_enabled: true,
            welcome_on_startup: true,
            selected_rate: 1,
            selected_buffer: 2,
        }
    }
}

struct OwnedShortcutRow {
    action_id: ActionRef,
    label: String,
    group: String,
    scope: &'static str,
    binding: String,
    customized: bool,
    conflict: Option<String>,
}

struct OwnedExtensionRow {
    id: ActionRef,
    name: String,
    summary: String,
    tier: UiExtensionTier,
    status: ExtensionStatus,
    contributions: &'static [ExtensionContribution],
    local_source: bool,
    auto_reload: bool,
    signed: bool,
    consent_granted: bool,
}

impl Workbench {
    pub fn open_preferences(&mut self, tab: PreferencesTab) {
        self.frame_state.touched += 1;
        if let Some(Overlay::Preferences(modal)) = self.modals.overlays.last_mut() {
            modal.state.tab = tab;
            modal.capturing_action = None;
            return;
        }
        if self.dialog() != Dialog::None {
            return;
        }
        let mut modal = PreferencesModal::new(tab);
        if let Some(rate) = self.studio.audio().and_then(|status| status.rate) {
            if let Some(idx) = SAMPLE_RATES.iter().position(|&candidate| candidate == rate) {
                modal.selected_rate = idx;
            }
        }
        self.modals
            .overlays
            .push(Overlay::Preferences(Box::new(modal)));
    }

    pub fn preferences_tab(&self) -> Option<PreferencesTab> {
        match self.modals.overlays.last() {
            Some(Overlay::Preferences(modal)) => Some(modal.state.tab),
            _ => None,
        }
    }

    pub fn set_preferences_tab(&mut self, tab: PreferencesTab) -> bool {
        if let Some(Overlay::Preferences(modal)) = self.modals.overlays.last_mut() {
            if modal.state.tab != tab {
                modal.state.tab = tab;
                modal.capturing_action = None;
                self.frame_state.touched += 1;
            }
            true
        } else {
            false
        }
    }

    pub fn close_preferences(&mut self) {
        if matches!(self.modals.overlays.last(), Some(Overlay::Preferences(_))) {
            self.modals.overlays.pop();
            self.frame_state.touched += 1;
        }
    }

    pub fn start_shortcut_capture(&mut self, action_id: &str) -> bool {
        if let Some(Overlay::Preferences(modal)) = self.modals.overlays.last_mut() {
            if self.registry.get_str(action_id).is_some() {
                modal.state.tab = PreferencesTab::Shortcuts;
                modal.capturing_action = Some(ActionId::owned(action_id));
                self.frame_state.touched += 1;
                return true;
            }
        }
        false
    }

    pub fn capturing_shortcut(&self) -> Option<String> {
        match self.modals.overlays.last() {
            Some(Overlay::Preferences(modal)) => modal
                .capturing_action
                .as_ref()
                .map(|id| id.as_str().to_owned()),
            _ => None,
        }
    }

    pub(super) fn preferences_pass(
        &mut self,
        ui: &mut Ui,
        mut modal: Box<PreferencesModal>,
        events: &[Event],
    ) {
        let mac = cfg!(target_os = "macos");
        let capture_cancelled_escape = if modal.capturing_action.is_some() {
            self.handle_shortcut_capture(&mut modal, events, mac)
        } else {
            false
        };

        let action = self.draw_preferences_dialog(ui, &mut modal, mac);
        if let Some(action) = action {
            // Pressing Esc while capturing a shortcut cancels capture only;
            // do not also close the entire Preferences modal on the same frame.
            if !(capture_cancelled_escape && matches!(action, PreferencesAction::Close)) {
                self.frame_state.touched += 1;
                if self.apply_preferences_action(ui, &mut modal, action) {
                    return;
                }
            }
        }
        self.modals.overlays.push(Overlay::Preferences(modal));
    }

    fn handle_shortcut_capture(
        &mut self,
        modal: &mut PreferencesModal,
        events: &[Event],
        mac: bool,
    ) -> bool {
        let Some(target_id) = modal.capturing_action.clone() else {
            return false;
        };
        for event in events {
            let Event::Key {
                key,
                pressed: true,
                repeat: false,
                modifiers,
            } = *event
            else {
                continue;
            };
            if key == Key::Escape
                && !modifiers.control
                && !modifiers.meta
                && !modifiers.alt
                && !modifiers.shift
            {
                modal.capturing_action = None;
                self.frame_state.touched += 1;
                return true;
            }
            let Some(action_key) = action_key_from_ui_key(key) else {
                continue;
            };
            let chord = ActionChord::exact(
                action_key,
                modifiers.primary_for(mac),
                modifiers.shift,
                modifiers.alt,
            );
            let trigger = ActionTrigger::Key(chord);
            match self.registry.set_user_triggers(&target_id, vec![trigger]) {
                Ok(()) => {
                    self.sync_legacy_keymap_from_registry();
                    modal.capturing_action = None;
                    self.frame_state.touched += 1;
                    self.feedback.note(
                        format!("Shortcut updated to {}.", chord.label(mac)),
                        Tone::Info,
                        self.frame_state.now,
                    );
                }
                Err(error) => {
                    modal.capturing_action = None;
                    self.frame_state.touched += 1;
                    self.feedback
                        .note(error.to_string(), Tone::Warning, self.frame_state.now);
                }
            }
            return false;
        }
        false
    }

    fn draw_preferences_dialog(
        &self,
        ui: &mut Ui,
        modal: &mut PreferencesModal,
        mac: bool,
    ) -> Option<PreferencesAction> {
        let fades = self.studio.project().edge_fades();
        let general = GeneralSettingsView {
            locale: "English",
            autosave_enabled: modal.autosave_enabled,
            autosave_interval_secs: 60,
            show_welcome_on_startup: modal.welcome_on_startup,
            edit_layout_handles: self.nav.shell_nav.edit_layout,
            default_clip_fades: fades.length_us > 0,
            default_fade_ms: fades.length_us as f32 / 1_000.0,
            undo_history_limit: 500,
        };

        let audio_status = self.studio.audio();
        let driver_name = if audio_status.is_some() {
            "Active Audio Device"
        } else {
            "Headless / Inactive"
        };
        let output_device = if audio_status.is_some() {
            "System Default Output"
        } else {
            "None"
        };
        let input_device = "System Default Input";
        let reported_latency_ms = audio_status.and_then(|status| {
            let rate = status.rate? as f32;
            let buffer = BUFFER_SIZES.get(modal.selected_buffer).copied()? as f32;
            (rate > 0.0).then_some(buffer / rate * 1_000.0)
        });
        let preview_vol = self.studio.preview_volume();
        let preview_db = if preview_vol.db().is_finite() {
            preview_vol.db().clamp(-48.0, 0.0)
        } else {
            -48.0
        };
        let midi_ports: Vec<MidiPortView<'_>> = Vec::new();
        let audio_midi = AudioMidiSettingsView {
            driver_name,
            output_device,
            input_device,
            sample_rates: &SAMPLE_RATES,
            selected_rate: modal.selected_rate,
            buffer_sizes: &BUFFER_SIZES,
            selected_buffer: modal.selected_buffer,
            reported_latency_ms,
            preview_volume_db: preview_db,
            preview_muted: preview_vol.muted(),
            midi_inputs: &midi_ports,
        };

        let scope_filter = scope_for_index(modal.selected_scope);
        let conflicts = self.registry.detect_conflicts();
        let owned_rows: Vec<OwnedShortcutRow> = self
            .registry
            .all()
            .filter(|desc| scope_filter.is_none_or(|wanted| desc.scope == wanted))
            .map(|desc| {
                let effective = self.registry.effective_triggers(&desc.id);
                let customized = effective != desc.default_triggers.as_slice();
                let binding = self
                    .registry
                    .primary_shortcut_label(&desc.id, mac)
                    .unwrap_or_default();
                let conflict = conflicts
                    .iter()
                    .find(|c| c.first == desc.id || c.second == desc.id)
                    .map(|c| {
                        let other = if c.first == desc.id {
                            &c.second
                        } else {
                            &c.first
                        };
                        format!("Conflict: {}", other.as_str())
                    });
                OwnedShortcutRow {
                    action_id: ActionRef::from_owned(desc.id.as_str().to_owned()),
                    label: desc.label.to_string(),
                    group: desc.group.to_string(),
                    scope: scope_label(desc.scope),
                    binding,
                    customized,
                    conflict,
                }
            })
            .collect();
        let shortcut_rows: Vec<ShortcutRowView<'_>> = owned_rows
            .iter()
            .map(|row| ShortcutRowView {
                action_id: row.action_id.clone(),
                label: &row.label,
                group: &row.group,
                scope: row.scope,
                binding: &row.binding,
                customized: row.customized,
                conflict: row.conflict.as_deref(),
            })
            .collect();
        let shortcuts = ShortcutsSettingsView {
            rows: &shortcut_rows,
            scopes: &SCOPE_LABELS,
            selected_scope: modal.selected_scope,
            capturing_action: modal.capturing_action.as_ref().map(ActionId::as_str),
        };

        let manifests: Vec<ThemeManifest> = Vec::new();
        let theme = ThemeSettingsView {
            active_theme: self.theme(),
            manifests: &manifests,
            discover_available: false,
        };

        let ext_prefs = self.preferences().extensions();
        let owned_exts: Vec<OwnedExtensionRow> = ext_prefs
            .entries
            .iter()
            .map(|(id, entry)| OwnedExtensionRow {
                id: ActionRef::from_owned(id.clone()),
                name: id.clone(),
                summary: entry.source_path.as_ref().map_or_else(
                    || "Configured extension entry (sandbox runtime not loaded yet).".to_owned(),
                    |path| format!("Local path: {path}"),
                ),
                tier: ui_extension_tier(entry.tier),
                status: if entry.enabled {
                    ExtensionStatus::Active
                } else {
                    ExtensionStatus::Disabled
                },
                contributions: default_contributions(entry.tier),
                local_source: entry.source_path.is_some(),
                auto_reload: ext_prefs.auto_reload,
                signed: entry
                    .trust
                    .as_ref()
                    .and_then(|grant| grant.verified_digest.as_ref())
                    .is_some(),
                consent_granted: entry.trust.is_some(),
            })
            .collect();
        let ext_cards: Vec<ExtensionCardView<'_>> = owned_exts
            .iter()
            .map(|row| ExtensionCardView {
                id: row.id.clone(),
                name: &row.name,
                version: "0.1.0",
                author: "Local",
                summary: &row.summary,
                tier: row.tier,
                status: row.status,
                contributions: row.contributions,
                local_source: row.local_source,
                auto_reload: row.auto_reload,
                signed: row.signed,
                consent_granted: row.consent_granted,
                error_note: None,
            })
            .collect();
        let extensions = ExtensionsSettingsView {
            installed: &ext_cards,
            sandbox_ready: false,
            discover_available: false,
        };

        let view = PreferencesView {
            general,
            audio_midi,
            shortcuts,
            theme,
            extensions,
        };
        ui.preferences_dialog(PREFERENCES_DIALOG, &view, &mut modal.state)
    }

    /// Returns `true` when the Preferences modal should close.
    fn apply_preferences_action(
        &mut self,
        ui: &mut Ui,
        modal: &mut PreferencesModal,
        action: PreferencesAction,
    ) -> bool {
        match action {
            PreferencesAction::Close => return true,
            PreferencesAction::SelectTab(tab) => {
                modal.state.tab = tab;
                modal.capturing_action = None;
            }
            PreferencesAction::SetAutosave(on) => {
                modal.autosave_enabled = on;
            }
            PreferencesAction::SetWelcomeOnStartup(on) => {
                modal.welcome_on_startup = on;
            }
            PreferencesAction::SetEditLayoutHandles(on) => {
                self.set_edit_layout(on);
            }
            PreferencesAction::SetDefaultClipFades(on) => {
                if self.studio.is_open() {
                    let fades = if on {
                        EdgeFades {
                            length_us: 2_000,
                            mode: EdgeFadeMode::OnDemand,
                        }
                    } else {
                        EdgeFades {
                            length_us: 0,
                            mode: EdgeFadeMode::OnDemand,
                        }
                    };
                    let applied = self.commit(Command::SetEdgeFades(fades));
                    self.after(applied);
                }
            }
            PreferencesAction::SelectSampleRate(index) => {
                if index < SAMPLE_RATES.len() {
                    modal.selected_rate = index;
                }
            }
            PreferencesAction::SelectBufferSize(index) => {
                if index < BUFFER_SIZES.len() {
                    modal.selected_buffer = index;
                }
            }
            PreferencesAction::SetPreviewVolumeDb(db) => {
                self.studio
                    .adjust_preview_volume(PreviewVolumeAction::SetDb(db.clamp(-48.0, 0.0)));
            }
            PreferencesAction::SetPreviewMuted(muted) => {
                let currently = self.studio.preview_volume().muted();
                if currently != muted {
                    self.studio
                        .adjust_preview_volume(PreviewVolumeAction::ToggleMute);
                }
            }
            PreferencesAction::ToggleMidiInput { .. } => {}
            PreferencesAction::SelectShortcutScope(index) => {
                if index < SCOPE_LABELS.len() {
                    modal.selected_scope = index;
                }
            }
            PreferencesAction::RebindShortcut(action_ref) => {
                modal.capturing_action = Some(ActionId::owned(action_ref.as_str()));
            }
            PreferencesAction::ResetShortcut(action_ref) => {
                let id = ActionId::owned(action_ref.as_str());
                self.registry.reset_user_triggers(&id);
                self.sync_legacy_keymap_from_registry();
                if modal.capturing_action.as_ref() == Some(&id) {
                    modal.capturing_action = None;
                }
            }
            PreferencesAction::ResetAllShortcuts => {
                self.registry.reset_all_user_triggers();
                self.keymap = Keymap::default();
                modal.capturing_action = None;
            }
            PreferencesAction::SelectThemePreset(preset) => {
                self.set_theme_preset(preset);
                self.sync_ui_theme(ui);
            }
            PreferencesAction::SelectControlStyle(style) => {
                self.set_theme_control_style(style);
                self.sync_ui_theme(ui);
            }
            PreferencesAction::SetLchAdjust(lch) => {
                self.set_theme_lch(lch);
                self.sync_ui_theme(ui);
            }
            PreferencesAction::ResetLch => {
                self.set_theme_lch(LchAdjust::IDENTITY);
                self.sync_ui_theme(ui);
            }
            PreferencesAction::SetMaterialPolicy(material) => {
                self.set_theme_material(material);
                self.sync_ui_theme(ui);
            }
            PreferencesAction::SelectClipBank(bank) => {
                self.set_clip_bank(bank);
                self.sync_ui_theme(ui);
            }
            PreferencesAction::ApplyThemeManifest(id) => {
                self.edit_preferences(|prefs| {
                    prefs.theme.custom_theme_id = Some(id);
                });
            }
            PreferencesAction::Extension(ext_action) => {
                self.apply_extensions_action(ext_action);
            }
        }
        false
    }

    fn apply_extensions_action(&mut self, action: ExtensionsAction) {
        match action {
            ExtensionsAction::SelectSubTab(_) => {}
            ExtensionsAction::LoadLocalFolder => {
                self.feedback.note(
                    "UI extension sandbox runtime is not loaded yet; cannot execute local folders.",
                    Tone::Info,
                    self.frame_state.now,
                );
            }
            ExtensionsAction::ReloadAll | ExtensionsAction::Reload { .. } => {
                self.feedback.note(
                    "Extension reload is unavailable until the UI sandbox runtime is loaded.",
                    Tone::Info,
                    self.frame_state.now,
                );
            }
            ExtensionsAction::ToggleEnabled { id, enabled } => {
                let ext_id = id.as_str().to_owned();
                self.edit_preferences(|prefs| {
                    prefs.extensions.set_enabled(ext_id.clone(), enabled);
                });
                if !enabled {
                    self.registry.unregister_extension_actions(&ext_id);
                }
            }
            ExtensionsAction::ToggleAutoReload { enabled, .. } => {
                self.edit_preferences(|prefs| {
                    prefs.extensions.auto_reload = enabled;
                });
            }
            ExtensionsAction::SetTier3Consent { id, granted } => {
                let ext_id = id.as_str().to_owned();
                self.edit_preferences(|prefs| {
                    if granted {
                        prefs.extensions.grant_trust(
                            ext_id,
                            ExtensionTrustGrant {
                                granted_tier: PrefExtensionTier::Trusted,
                                capabilities: BTreeSet::new(),
                                verified_digest: None,
                            },
                        );
                    } else {
                        prefs.extensions.revoke_trust(&ext_id);
                    }
                });
            }
            ExtensionsAction::Remove { id } => {
                let ext_id = id.as_str().to_owned();
                self.edit_preferences(|prefs| {
                    prefs.extensions.entries.remove(&ext_id);
                });
                self.registry.unregister_extension_actions(&ext_id);
            }
        }
    }

    pub(super) fn sync_legacy_keymap_from_registry(&mut self) {
        let mut overrides = Vec::new();
        for desc in self.registry.all() {
            let ActionHandlerKind::App(app_action) = desc.handler else {
                continue;
            };
            let effective = self.registry.effective_triggers(&desc.id);
            if effective == desc.default_triggers.as_slice() {
                continue;
            }
            let shortcuts: Vec<Shortcut> = effective
                .iter()
                .filter_map(|trigger| match *trigger {
                    ActionTrigger::Key(chord) => chord.to_shortcut(),
                    ActionTrigger::Mouse { .. } => None,
                })
                .collect();
            overrides.push((app_action, shortcuts));
        }
        if let Ok(keymap) = Keymap::new(overrides) {
            self.keymap = keymap;
        }
    }
}
