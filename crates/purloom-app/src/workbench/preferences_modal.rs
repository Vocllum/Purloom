use std::collections::BTreeSet;
use std::path::Path;

use purloom_core::{Command, EdgeFadeMode, EdgeFades};
use purloom_ui::theme::{LchAdjust, ThemeManifest};
use purloom_ui::views::{
    AudioMidiSettingsView, ExtensionCardView, ExtensionContribution, ExtensionStatus,
    ExtensionTier as UiExtensionTier, ExtensionsAction, ExtensionsSettingsView,
    GeneralSettingsView, MidiPortView, PluginsSettingsView, PreferencesAction, PreferencesState,
    PreferencesTab, PreferencesView, QuarantinedPluginView, ShortcutRowView, ShortcutsSettingsView,
    ThemeSettingsView, Tone, VerifiedPluginView,
};
use purloom_ui::{ActionRef, Event, Key, ToastKind, Ui, WidgetId};

use super::modals::Overlay;
use super::plugins::{format_quarantine_reason, PluginScannerState};
use super::{Dialog, Workbench};
use crate::editor::{ActionChord, ActionId, ActionKey, ActionScope, ActionTrigger};
use crate::extensions::discover_extension_dirs;
use crate::preferences::{
    ExtensionEntryPreference, ExtensionTier as PrefExtensionTier, ExtensionTrustGrant,
};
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
    version: String,
    author: String,
    summary: String,
    tier: UiExtensionTier,
    status: ExtensionStatus,
    contributions: Vec<ExtensionContribution>,
    local_source: bool,
    auto_reload: bool,
    signed: bool,
    consent_granted: bool,
    error_note: Option<String>,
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
        if modal.state.tab == PreferencesTab::Extensions {
            self.sync_extensions_from_preferences();
        }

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
                    if let Some(path) = self.shortcuts_file.as_deref() {
                        let _ = self.registry.save_shortcuts(path);
                    }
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
            dag_workers: self.studio.dag_workers(),
            midi_inputs: &midi_ports,
        };

        let scope_filter = scope_for_index(modal.selected_scope);
        let conflicts = self.registry.detect_conflicts();
        let owned_rows: Vec<OwnedShortcutRow> = self
            .registry
            .all()
            .filter(|desc| scope_filter.is_none_or(|wanted| desc.scope == wanted))
            .map(|desc| {
                let customized = self.registry.has_explicit_override(&desc.id);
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
            .map(|(id, entry)| {
                if let Some(rec) = self.extension_host.record(id) {
                    let summary = if !rec.manifest.summary.trim().is_empty() {
                        rec.manifest.summary.clone()
                    } else {
                        format!("Local path: {}", rec.source_dir.display())
                    };
                    let signed = rec.digest_verified
                        || entry
                            .trust
                            .as_ref()
                            .and_then(|grant| grant.verified_digest.as_ref())
                            .is_some_and(|digest| digest.eq_ignore_ascii_case(&rec.digest));
                    let consent_granted = rec.manifest.tier != PrefExtensionTier::Trusted
                        || entry.trust.as_ref().is_some_and(|grant| {
                            grant.granted_tier == PrefExtensionTier::Trusted
                                && grant
                                    .verified_digest
                                    .as_deref()
                                    .is_some_and(|d| d.eq_ignore_ascii_case(&rec.digest))
                                && rec
                                    .manifest
                                    .capabilities
                                    .iter()
                                    .all(|cap| grant.capabilities.contains(cap))
                        });
                    OwnedExtensionRow {
                        id: ActionRef::from_owned(id.clone()),
                        name: rec.manifest.name.clone(),
                        version: rec.manifest.version.clone(),
                        author: rec.manifest.author.clone(),
                        summary,
                        tier: ui_extension_tier(rec.manifest.tier),
                        status: self.extension_host.status_for(id, entry.enabled),
                        contributions: self.extension_host.ui_contributions(id, entry.tier),
                        local_source: entry.source_path.is_some(),
                        auto_reload: ext_prefs.auto_reload,
                        signed,
                        consent_granted,
                        error_note: self.extension_host.load_error(id).map(str::to_owned),
                    }
                } else {
                    let error_note = self.extension_host.load_error(id).map(str::to_owned);
                    let status = if error_note.is_some() {
                        ExtensionStatus::Error
                    } else if entry.enabled {
                        ExtensionStatus::Active
                    } else {
                        ExtensionStatus::Disabled
                    };
                    OwnedExtensionRow {
                        id: ActionRef::from_owned(id.clone()),
                        name: id.clone(),
                        version: "0.1.0".to_owned(),
                        author: "Local".to_owned(),
                        summary: entry.source_path.as_ref().map_or_else(
                            || "Configured extension entry.".to_owned(),
                            |path| format!("Local path: {path}"),
                        ),
                        tier: ui_extension_tier(entry.tier),
                        status,
                        contributions: default_contributions(entry.tier).to_vec(),
                        local_source: entry.source_path.is_some(),
                        auto_reload: ext_prefs.auto_reload,
                        signed: entry
                            .trust
                            .as_ref()
                            .and_then(|grant| grant.verified_digest.as_ref())
                            .is_some(),
                        consent_granted: entry.trust.is_some(),
                        error_note,
                    }
                }
            })
            .collect();
        let ext_cards: Vec<ExtensionCardView<'_>> = owned_exts
            .iter()
            .map(|row| ExtensionCardView {
                id: row.id.clone(),
                name: &row.name,
                version: &row.version,
                author: &row.author,
                summary: &row.summary,
                tier: row.tier,
                status: row.status,
                contributions: &row.contributions,
                local_source: row.local_source,
                auto_reload: row.auto_reload,
                signed: row.signed,
                consent_granted: row.consent_granted,
                error_note: row.error_note.as_deref(),
            })
            .collect();
        let extensions = ExtensionsSettingsView {
            installed: &ext_cards,
            sandbox_ready: true,
            discover_available: false,
        };

        let plugin_prefs = &self.preferences().plugins;
        let clap_paths: Vec<String> = plugin_prefs
            .clap_search_paths
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        struct OwnedVerified {
            name: String,
            vendor: String,
            version: String,
            path: String,
        }
        let owned_verified: Vec<OwnedVerified> = self
            .plugins
            .verified()
            .into_iter()
            .map(|d| OwnedVerified {
                name: d.name,
                vendor: d.vendor,
                version: d.version,
                path: d.path.to_string_lossy().into_owned(),
            })
            .collect();
        let verified_views: Vec<VerifiedPluginView<'_>> = owned_verified
            .iter()
            .map(|d| VerifiedPluginView {
                name: &d.name,
                vendor: &d.vendor,
                version: &d.version,
                path: &d.path,
            })
            .collect();
        struct OwnedQuarantined {
            path: String,
            reason: String,
        }
        let owned_quarantined: Vec<OwnedQuarantined> = self
            .plugins
            .quarantined()
            .into_iter()
            .map(|q| OwnedQuarantined {
                path: q.path.to_string_lossy().into_owned(),
                reason: format_quarantine_reason(&q.reason),
            })
            .collect();
        let quarantined_views: Vec<QuarantinedPluginView<'_>> = owned_quarantined
            .iter()
            .map(|q| QuarantinedPluginView {
                path: &q.path,
                reason: &q.reason,
            })
            .collect();
        let (cache_hits_verified, cache_hits_quarantined) = self.plugins.cache_hits();
        let clap_status_label = PluginScannerState::clap_status_label();
        let vst3_status_label = PluginScannerState::vst3_status_label();
        let scan_notice = self.plugins.scan_summary();
        let plugins = PluginsSettingsView {
            clap_search_paths: &clap_paths,
            include_default_clap_paths: plugin_prefs.include_default_clap_paths,
            verified_plugins: &verified_views,
            quarantined_plugins: &quarantined_views,
            cache_hits_verified,
            cache_hits_quarantined,
            clap_status_label: &clap_status_label,
            vst3_status_label: &vst3_status_label,
            scan_notice: scan_notice.as_deref(),
        };

        let view = PreferencesView {
            general,
            audio_midi,
            plugins,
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
            PreferencesAction::SetDagWorkers(workers) => {
                let clamped = self.studio.set_dag_workers(workers);
                self.edit_preferences(|prefs| {
                    prefs.set_dag_workers(clamped);
                });
            }
            PreferencesAction::ToggleMidiInput { .. } => {}
            PreferencesAction::ToggleDefaultClapPaths(on) => {
                self.set_include_default_clap_paths(on);
            }
            PreferencesAction::AddClapSearchPath(text) => {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    self.add_clap_search_path(std::path::PathBuf::from(trimmed));
                    modal.state.plugin_path_input.edit.set_text("");
                }
            }
            PreferencesAction::RemoveClapSearchPath(index) => {
                self.remove_clap_search_path(index);
            }
            PreferencesAction::ScanClapPlugins => {
                let _ = self.scan_clap_plugins();
            }
            PreferencesAction::UnquarantinePlugin(index) => {
                if let Some(entry) = self.plugins.quarantined().get(index) {
                    let path = entry.path.clone();
                    let _ = self.unquarantine_clap_plugin(&path);
                }
            }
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
                match self.registry.try_reset_user_triggers(&id) {
                    Ok(()) => {
                        if let Some(path) = self.shortcuts_file.as_deref() {
                            let _ = self.registry.save_shortcuts(path);
                        }
                    }
                    Err(error) => {
                        let message = error.to_string();
                        self.feedback
                            .toast(&message, ToastKind::Error, self.frame_state.now);
                        self.feedback
                            .note(message, Tone::Warning, self.frame_state.now);
                    }
                }
                if modal.capturing_action.as_ref() == Some(&id) {
                    modal.capturing_action = None;
                }
            }
            PreferencesAction::ResetAllShortcuts => {
                self.registry.reset_all_user_triggers();
                if let Some(path) = self.shortcuts_file.as_deref() {
                    let _ = self.registry.save_shortcuts(path);
                }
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
            PreferencesAction::SetAmbientBackdropMode(mode) => {
                self.set_theme_ambient_backdrop(mode);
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

    pub fn load_extension_folder(&mut self, folder: &Path) -> Result<String, String> {
        let ext_id = self.extension_host.load_from_dir(folder)?;
        let record = self
            .extension_host
            .record(&ext_id)
            .ok_or_else(|| format!("extension {ext_id:?} failed to register after load"))?
            .clone();
        let existing_pref = self
            .preferences()
            .extensions()
            .entries
            .get(&ext_id)
            .cloned();
        let enabled = existing_pref.as_ref().is_none_or(|p| p.enabled);
        let trust = existing_pref.and_then(|p| p.trust);
        self.extension_host.set_enabled(&ext_id, enabled);
        self.extension_host.set_trust(&ext_id, trust.clone());

        let source_path = record.source_dir.to_string_lossy().into_owned();
        let tier = record.manifest.tier;
        self.edit_preferences(|prefs| {
            prefs.extensions.entries.insert(
                ext_id.clone(),
                ExtensionEntryPreference {
                    enabled,
                    tier,
                    source_path: Some(source_path),
                    trust,
                },
            );
        });
        self.sync_registry_for_extension(&ext_id, enabled);
        self.frame_state.touched += 1;
        Ok(ext_id)
    }

    pub fn reload_extension(&mut self, ext_id: &str) -> Result<(), String> {
        let source_path = self
            .preferences()
            .extensions()
            .entries
            .get(ext_id)
            .and_then(|e| e.source_path.clone())
            .map(std::path::PathBuf::from);
        self.registry
            .unregister_extension_actions_preserving_overrides(ext_id);
        let result = self.extension_host.reload(ext_id, source_path.as_deref());
        if result.is_ok() {
            if let Some(rec) = self.extension_host.record(ext_id).cloned() {
                let enabled = self
                    .preferences()
                    .extensions()
                    .entries
                    .get(ext_id)
                    .map_or(rec.enabled, |e| e.enabled);
                let trust = self
                    .preferences()
                    .extensions()
                    .entries
                    .get(ext_id)
                    .and_then(|e| e.trust.clone());
                self.extension_host.set_enabled(ext_id, enabled);
                self.extension_host.set_trust(ext_id, trust);
                self.edit_preferences(|prefs| {
                    if let Some(entry) = prefs.extensions.entries.get_mut(ext_id) {
                        entry.tier = rec.manifest.tier;
                    }
                });
                self.sync_registry_for_extension(ext_id, enabled);
            }
        }
        self.frame_state.touched += 1;
        result
    }

    pub fn reload_all_extensions(&mut self) -> Vec<(String, Result<(), String>)> {
        let mut ids: BTreeSet<String> = self
            .preferences()
            .extensions()
            .entries
            .keys()
            .cloned()
            .collect();
        for id in self.extension_host.loaded_ids() {
            ids.insert(id);
        }
        let mut results = Vec::with_capacity(ids.len());
        for id in ids {
            let has_source = self
                .preferences()
                .extensions()
                .entries
                .get(&id)
                .is_some_and(|e| e.source_path.is_some())
                || self.extension_host.record(&id).is_some();
            if has_source {
                let res = self.reload_extension(&id);
                results.push((id, res));
            }
        }
        results
    }

    pub fn dispatch_extensions_action(&mut self, action: ExtensionsAction) {
        self.apply_extensions_action(action);
        self.frame_state.touched += 1;
    }

    pub fn sync_extensions_from_preferences(&mut self) {
        let ext_prefs = self.preferences().extensions().clone();
        self.extension_host.set_auto_reload(ext_prefs.auto_reload);
        for (id, entry) in &ext_prefs.entries {
            self.extension_host.sync_entry_from_pref(id, entry);
            if self.extension_host.record(id).is_some() {
                self.sync_registry_for_extension(id, entry.enabled);
            }
        }
    }

    fn sync_registry_for_extension(&mut self, ext_id: &str, enabled: bool) {
        self.registry
            .unregister_extension_actions_preserving_overrides(ext_id);
        if !enabled {
            return;
        }
        let descriptors = self.extension_host.action_descriptors(ext_id);
        if !descriptors.is_empty() {
            if let Err(err) = self
                .registry
                .register_extension_actions(ext_id, descriptors)
            {
                let message = err.to_string();
                if self
                    .input_gate
                    .reported_shortcut_notices
                    .insert(message.clone())
                {
                    self.feedback
                        .toast(&message, ToastKind::Error, self.frame_state.now);
                    self.feedback
                        .note(message, Tone::Warning, self.frame_state.now);
                }
            }
        }
    }

    fn apply_extensions_action(&mut self, action: ExtensionsAction) {
        match action {
            ExtensionsAction::SelectSubTab(_) => {}
            ExtensionsAction::LoadLocalFolder => {
                let mut candidates = Vec::new();
                if let Some(staged) = self.extension_host.staged_local_folder() {
                    candidates.extend(discover_extension_dirs(staged));
                } else {
                    if let Some(folder) = self.studio.folder() {
                        candidates.extend(discover_extension_dirs(&folder.join("extensions")));
                    }
                    if candidates.is_empty() {
                        if let Some(last) = self.modals.last_dir.as_deref() {
                            candidates.extend(discover_extension_dirs(last));
                        }
                    }
                }
                if candidates.is_empty() {
                    self.feedback.note(
                        "No extension manifest (purloom-extension.json) found in local folder.",
                        Tone::Info,
                        self.frame_state.now,
                    );
                    return;
                }
                let mut loaded_count = 0_usize;
                let mut first_error = None;
                for dir in candidates {
                    match self.load_extension_folder(&dir) {
                        Ok(_) => loaded_count += 1,
                        Err(err) => {
                            if first_error.is_none() {
                                first_error = Some(err);
                            }
                        }
                    }
                }
                if let Some(err) = first_error {
                    self.feedback.note(err, Tone::Warning, self.frame_state.now);
                } else {
                    self.feedback.note(
                        format!("Loaded {loaded_count} local UI extension(s) into sandbox."),
                        Tone::Info,
                        self.frame_state.now,
                    );
                }
            }
            ExtensionsAction::ReloadAll => {
                let results = self.reload_all_extensions();
                let ok_count = results.iter().filter(|(_, r)| r.is_ok()).count();
                let err_count = results.len().saturating_sub(ok_count);
                let tone = if err_count > 0 {
                    Tone::Warning
                } else {
                    Tone::Info
                };
                self.feedback.note(
                    format!("Reloaded {ok_count} extension(s) ({err_count} failed)."),
                    tone,
                    self.frame_state.now,
                );
            }
            ExtensionsAction::Reload { id } => {
                let ext_id = id.as_str();
                match self.reload_extension(ext_id) {
                    Ok(()) => self.feedback.note(
                        format!("Reloaded extension {ext_id}."),
                        Tone::Info,
                        self.frame_state.now,
                    ),
                    Err(err) => self.feedback.note(err, Tone::Warning, self.frame_state.now),
                }
            }
            ExtensionsAction::ToggleEnabled { id, enabled } => {
                let ext_id = id.as_str().to_owned();
                self.edit_preferences(|prefs| {
                    prefs.extensions.set_enabled(ext_id.clone(), enabled);
                });
                self.extension_host.set_enabled(&ext_id, enabled);
                if enabled {
                    if self.extension_host.record(&ext_id).is_none() {
                        if let Some(entry) = self
                            .preferences()
                            .extensions()
                            .entries
                            .get(&ext_id)
                            .cloned()
                        {
                            self.extension_host.sync_entry_from_pref(&ext_id, &entry);
                        }
                    }
                    self.sync_registry_for_extension(&ext_id, true);
                } else {
                    self.registry
                        .unregister_extension_actions_preserving_overrides(&ext_id);
                }
            }
            ExtensionsAction::ToggleAutoReload { enabled, .. } => {
                self.edit_preferences(|prefs| {
                    prefs.extensions.auto_reload = enabled;
                });
                self.extension_host.set_auto_reload(enabled);
            }
            ExtensionsAction::SetTier3Consent { id, granted } => {
                let ext_id = id.as_str().to_owned();
                if granted {
                    if self.extension_host.record(&ext_id).is_none() {
                        if let Some(entry) = self
                            .preferences()
                            .extensions()
                            .entries
                            .get(&ext_id)
                            .cloned()
                        {
                            self.extension_host.sync_entry_from_pref(&ext_id, &entry);
                        }
                    }
                    let Some(rec) = self.extension_host.record(&ext_id).cloned() else {
                        self.feedback.note(
                            format!(
                                "Load extension {ext_id} manifest before granting Tier 3 consent."
                            ),
                            Tone::Warning,
                            self.frame_state.now,
                        );
                        return;
                    };
                    if rec.error_note.is_some() {
                        self.feedback.note(
                            format!(
                                "Fix manifest errors on {ext_id} before granting Tier 3 consent."
                            ),
                            Tone::Warning,
                            self.frame_state.now,
                        );
                        return;
                    }
                    let grant = ExtensionTrustGrant {
                        granted_tier: PrefExtensionTier::Trusted,
                        capabilities: rec.manifest.capabilities.clone(),
                        verified_digest: Some(rec.digest.clone()),
                    };
                    self.extension_host.set_trust(&ext_id, Some(grant.clone()));
                    self.edit_preferences(|prefs| {
                        prefs.extensions.grant_trust(ext_id, grant);
                    });
                } else {
                    self.extension_host.set_trust(&ext_id, None);
                    self.edit_preferences(|prefs| {
                        prefs.extensions.revoke_trust(&ext_id);
                    });
                }
            }
            ExtensionsAction::Remove { id } => {
                let ext_id = id.as_str().to_owned();
                self.edit_preferences(|prefs| {
                    prefs.extensions.entries.remove(&ext_id);
                });
                self.registry.unregister_extension_actions(&ext_id);
                self.extension_host.remove(&ext_id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use purloom_ui::views::PreferencesTab;
    use purloom_ui::{ActionRef, TextSystem, Ui};

    use super::*;
    use crate::editor::ActionId;
    use crate::studio::Services;

    #[test]
    fn cross_scope_shadowed_non_yieldable_action_is_not_customized_and_reset_conflict_surfaces_toast(
    ) {
        let mut wb = Workbench::blank(Services::headless());
        let play_stop = ActionId::builtin("play_stop");
        let toggle_loop = ActionId::builtin("toggle_loop");
        let tool_ptr = ActionId::builtin("tool_pointer");

        wb.set_shortcut_overrides(vec![
            (toggle_loop.clone(), vec!["1".parse().unwrap()]),
            (play_stop.clone(), vec!["J".parse().unwrap()]),
        ])
        .unwrap();

        assert_eq!(wb.action_shortcut_label("tool_pointer"), None);
        assert!(!wb.registry.has_explicit_override(&tool_ptr));
        assert!(wb.registry.has_explicit_override(&toggle_loop));

        let mut ui = Ui::new(TextSystem::bundled());
        let mut modal = PreferencesModal::new(PreferencesTab::Shortcuts);
        ui.begin_frame(1280, 720, 0.1, &[]);
        let _ = wb.draw_preferences_dialog(&mut ui, &mut modal, false);
        let _ = ui.end_frame();

        wb.set_shortcut_overrides(vec![
            (play_stop.clone(), vec!["J".parse().unwrap()]),
            (toggle_loop, vec!["Space".parse().unwrap()]),
        ])
        .unwrap();

        let toasts_before = wb.toast_count();
        let should_close = wb.apply_preferences_action(
            &mut ui,
            &mut modal,
            PreferencesAction::ResetShortcut(ActionRef::from_static("play_stop")),
        );
        assert!(!should_close);
        assert_eq!(wb.toast_count(), toasts_before + 1);
        assert!(wb
            .status_message()
            .is_some_and(|msg| msg.contains("conflicts")));
        assert_eq!(wb.action_shortcut_label("play_stop").as_deref(), Some("J"));
    }
}
