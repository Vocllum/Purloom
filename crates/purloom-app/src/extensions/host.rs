use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::legacy_domain::views::{
    ExtensionContribution, ExtensionStatus, FooterExtensionSlot, PaneHeader,
};

use crate::editor::{ActionDescriptor, ActionScope};
use crate::legacy_domain::ExtensionPaneRender;
use crate::preferences::{ExtensionEntryPreference, ExtensionTier, ExtensionTrustGrant};
use crate::studio::Studio;

use super::manifest::{load_extension_from_dir, ExtensionCommandMode, ExtensionContributionKind};
use super::sandbox::{ExtensionRecord, SandboxGate};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BridgeAuditEntry {
    pub extension_id: String,
    pub command: String,
    pub action: String,
    pub digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FooterSlotEntry {
    full_id: String,
    extension_id: String,
    label: String,
    value: String,
    command: Option<String>,
    active: bool,
    interactive: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PanelEntry {
    extension_id: String,
    extension_name: String,
    pane_id: u32,
    title: String,
    subtitle: String,
    lines: Vec<String>,
    action_id: Option<String>,
    action_label: Option<String>,
}

#[derive(Default)]
pub struct ExtensionRuntime {
    records: BTreeMap<String, ExtensionRecord>,
    footer_slots: Vec<FooterSlotEntry>,
    panels: BTreeMap<u32, PanelEntry>,
    auto_reload: bool,
    bridge_audit_log: Vec<BridgeAuditEntry>,
}

impl ExtensionRuntime {
    pub fn load_from_dir(&mut self, dir: &Path) -> Result<String, String> {
        let loaded = load_extension_from_dir(dir).map_err(|e| e.to_string())?;
        let id = loaded.manifest.id.clone();
        let (enabled, trust) = match self.records.get(&id) {
            Some(prev) => (prev.enabled, prev.trust.clone()),
            None => (true, None),
        };
        let record = ExtensionRecord {
            manifest: loaded.manifest,
            source_dir: loaded.source_dir,
            digest: loaded.computed_digest,
            digest_verified: loaded.digest_verified,
            enabled,
            trust,
            error_note: None,
        };
        self.records.insert(id.clone(), record);
        self.rebuild_surfaces();
        Ok(id)
    }

    pub fn reload(&mut self, id: &str) -> Result<(), String> {
        let Some(existing) = self.records.get(id).cloned() else {
            return Err(format!("extension {id:?} is not loaded"));
        };
        match load_extension_from_dir(&existing.source_dir) {
            Ok(loaded) => {
                if loaded.manifest.id != id {
                    let msg = format!(
                        "manifest id changed from {id:?} to {:?}",
                        loaded.manifest.id
                    );
                    if let Some(rec) = self.records.get_mut(id) {
                        rec.error_note = Some(msg.clone());
                    }
                    self.rebuild_surfaces();
                    return Err(msg);
                }
                let record = ExtensionRecord {
                    manifest: loaded.manifest,
                    source_dir: loaded.source_dir,
                    digest: loaded.computed_digest,
                    digest_verified: loaded.digest_verified,
                    enabled: existing.enabled,
                    trust: existing.trust,
                    error_note: None,
                };
                self.records.insert(id.to_owned(), record);
                self.rebuild_surfaces();
                Ok(())
            }
            Err(err) => {
                let msg = err.to_string();
                if let Some(rec) = self.records.get_mut(id) {
                    rec.error_note = Some(msg.clone());
                }
                self.rebuild_surfaces();
                Err(msg)
            }
        }
    }

    pub fn reload_all(&mut self) -> Vec<(String, Result<(), String>)> {
        let ids: Vec<String> = self.records.keys().cloned().collect();
        ids.into_iter()
            .map(|id| {
                let res = self.reload(&id);
                (id, res)
            })
            .collect()
    }

    pub fn record(&self, id: &str) -> Option<&ExtensionRecord> {
        self.records.get(id)
    }

    pub fn records(&self) -> &BTreeMap<String, ExtensionRecord> {
        &self.records
    }

    pub fn set_enabled(&mut self, id: &str, enabled: bool) {
        if let Some(rec) = self.records.get_mut(id) {
            rec.enabled = enabled;
            self.rebuild_surfaces();
        }
    }

    pub fn set_trust(&mut self, id: &str, trust: Option<ExtensionTrustGrant>) {
        if let Some(rec) = self.records.get_mut(id) {
            rec.trust = trust;
            self.rebuild_surfaces();
        }
    }

    pub fn set_auto_reload(&mut self, enabled: bool) {
        self.auto_reload = enabled;
    }

    pub fn auto_reload(&self) -> bool {
        self.auto_reload
    }

    pub fn remove(&mut self, id: &str) -> Option<ExtensionRecord> {
        let removed = self.records.remove(id);
        self.rebuild_surfaces();
        removed
    }

    pub fn sync_from_pref(&mut self, id: &str, pref: &ExtensionEntryPreference) {
        if let Some(rec) = self.records.get_mut(id) {
            rec.enabled = pref.enabled;
            rec.trust = pref.trust.clone();
            self.rebuild_surfaces();
            return;
        }
        if let Some(path) = pref.source_path.as_deref() {
            let dir = Path::new(path);
            if dir.is_dir() {
                if let Ok(loaded_id) = self.load_from_dir(dir) {
                    if loaded_id == id {
                        if let Some(rec) = self.records.get_mut(id) {
                            rec.enabled = pref.enabled;
                            rec.trust = pref.trust.clone();
                        }
                        self.rebuild_surfaces();
                    }
                }
            }
        }
    }

    pub fn status_for(&self, id: &str, pref_enabled: bool) -> ExtensionStatus {
        if let Some(rec) = self.records.get(id) {
            if rec.error_note.is_some() {
                return ExtensionStatus::Error;
            }
            if rec.enabled && pref_enabled {
                ExtensionStatus::Active
            } else {
                ExtensionStatus::Disabled
            }
        } else if pref_enabled {
            ExtensionStatus::Active
        } else {
            ExtensionStatus::Disabled
        }
    }

    pub fn ui_contributions(
        &self,
        id: &str,
        fallback_tier: ExtensionTier,
    ) -> Vec<ExtensionContribution> {
        if let Some(rec) = self.records.get(id) {
            rec.manifest
                .contributions
                .iter()
                .map(|c| c.to_ui())
                .collect()
        } else {
            match fallback_tier {
                ExtensionTier::ThemeData => vec![ExtensionContribution::Theme],
                ExtensionTier::SandboxedUi => {
                    vec![ExtensionContribution::Command, ExtensionContribution::Panel]
                }
                ExtensionTier::Trusted => vec![
                    ExtensionContribution::Command,
                    ExtensionContribution::Panel,
                    ExtensionContribution::ExternalBridge,
                ],
            }
        }
    }

    pub fn action_descriptors(&self, id: &str) -> Vec<ActionDescriptor> {
        let Some(rec) = self.records.get(id) else {
            return Vec::new();
        };
        if !rec.enabled || rec.error_note.is_some() {
            return Vec::new();
        }
        if rec.manifest.tier == ExtensionTier::ThemeData {
            return Vec::new();
        }
        rec.manifest
            .commands
            .iter()
            .map(|cmd| {
                let group = cmd.group.as_deref().unwrap_or(rec.manifest.name.as_str());
                let mut desc = ActionDescriptor::extension(
                    &rec.manifest.id,
                    &cmd.command,
                    &cmd.title,
                    group,
                    cmd.scope,
                )
                .with_capability(&cmd.capability)
                .with_works_without_project(cmd.recipe.is_empty());
                if !cmd.search_keywords.is_empty() {
                    desc = desc.with_search_keywords(
                        cmd.search_keywords
                            .iter()
                            .cloned()
                            .map(Cow::Owned)
                            .collect(),
                    );
                }
                desc
            })
            .collect()
    }

    pub fn invoke(
        &mut self,
        studio: &mut Studio,
        extension_id: &str,
        command: &str,
    ) -> Result<Option<String>, String> {
        if self.auto_reload && self.records.contains_key(extension_id) {
            let _ = self.reload(extension_id);
        }
        let Some(record) = self.records.get(extension_id) else {
            return Ok(Some(format!(
                "Extension command {extension_id}.{command} requires a loaded sandbox manifest."
            )));
        };
        let outcome = SandboxGate::authorize_and_execute(record, command, studio)
            .map_err(|e| e.to_string())?;
        if let Some(action) = &outcome.bridge_action {
            self.bridge_audit_log.push(BridgeAuditEntry {
                extension_id: extension_id.to_owned(),
                command: command.to_owned(),
                action: action.clone(),
                digest: record.digest.clone(),
            });
        }
        Ok(outcome.message)
    }

    pub fn bridge_audit_log(&self) -> &[BridgeAuditEntry] {
        &self.bridge_audit_log
    }

    pub fn active_theme_overrides(&self) -> BTreeMap<String, String> {
        let mut overrides = BTreeMap::new();
        for rec in self.records.values() {
            if !rec.enabled || rec.error_note.is_some() {
                continue;
            }
            if let Some(theme) = &rec.manifest.theme {
                for (k, v) in &theme.token_overrides {
                    overrides.insert(k.clone(), v.clone());
                }
            }
        }
        overrides
    }

    pub fn footer_slots(&self) -> Vec<FooterExtensionSlot<'_>> {
        self.footer_slots
            .iter()
            .map(|slot| FooterExtensionSlot {
                id: &slot.full_id,
                label: &slot.label,
                value: &slot.value,
                active: slot.active,
            })
            .collect()
    }

    pub fn pane_header(&self, ext_pane_id: u32) -> PaneHeader<'_> {
        match self.panels.get(&ext_pane_id) {
            Some(panel) => PaneHeader::new(&panel.title).with_badge(&panel.extension_name),
            None => PaneHeader::empty("Extension"),
        }
    }

    pub fn render_pane_summary(&self, ext_pane_id: u32) -> Option<ExtensionPaneRender> {
        self.panels
            .get(&ext_pane_id)
            .map(|panel| ExtensionPaneRender {
                title: panel.title.clone(),
                subtitle: panel.subtitle.clone(),
                lines: panel.lines.clone(),
                action_id: panel.action_id.clone(),
                action_label: panel.action_label.clone(),
            })
    }

    pub fn trigger_footer_slot(&mut self, slot_index: usize) -> Option<String> {
        let slot = self.footer_slots.get_mut(slot_index)?;
        if !slot.interactive {
            return None;
        }
        let command = slot.command.as_deref()?;
        slot.active = !slot.active;
        Some(format!("ext.{}.{command}", slot.extension_id))
    }

    fn rebuild_surfaces(&mut self) {
        self.footer_slots.clear();
        self.panels.clear();

        for (ext_id, rec) in &self.records {
            if !rec.enabled || rec.error_note.is_some() {
                continue;
            }
            let interactive = rec.manifest.tier != ExtensionTier::ThemeData
                && (rec.manifest.tier != ExtensionTier::Trusted || rec.has_valid_tier3_consent());

            let allows_footer = rec.manifest.contributions.is_empty()
                || rec
                    .manifest
                    .contributions
                    .contains(&ExtensionContributionKind::FooterWidget);
            if allows_footer {
                for w in &rec.manifest.footer_widgets {
                    let cmd = if interactive { w.command.clone() } else { None };
                    self.footer_slots.push(FooterSlotEntry {
                        full_id: format!("ext.{ext_id}.{}", w.id),
                        extension_id: ext_id.clone(),
                        label: w.label.clone(),
                        value: w.value.clone(),
                        command: cmd.clone(),
                        active: w.active,
                        interactive: interactive && cmd.is_some(),
                    });
                }
            }

            if rec.manifest.tier != ExtensionTier::ThemeData
                && (rec.manifest.contributions.is_empty()
                    || rec
                        .manifest
                        .contributions
                        .contains(&ExtensionContributionKind::Panel))
            {
                for panel in &rec.manifest.panels {
                    let action_id = if interactive {
                        panel
                            .action_command
                            .as_ref()
                            .map(|cmd| format!("ext.{ext_id}.{cmd}"))
                    } else {
                        None
                    };
                    self.panels.insert(
                        panel.pane_id,
                        PanelEntry {
                            extension_id: ext_id.clone(),
                            extension_name: rec.manifest.name.clone(),
                            pane_id: panel.pane_id,
                            title: panel.title.clone(),
                            subtitle: panel.subtitle.clone(),
                            lines: panel.lines.clone(),
                            action_id,
                            action_label: panel.action_label.clone(),
                        },
                    );
                }
            }
        }
    }
}

pub fn discover_extension_dirs(root: &Path) -> Vec<std::path::PathBuf> {
    let mut dirs = Vec::new();
    if root.join(super::manifest::MANIFEST_FILENAME).is_file() {
        dirs.push(root.to_path_buf());
        return dirs;
    }
    let Ok(read_dir) = std::fs::read_dir(root) else {
        return dirs;
    };
    let mut candidates = BTreeSet::new();
    for entry in read_dir.flatten() {
        let path = entry.path();
        if path.is_dir() && path.join(super::manifest::MANIFEST_FILENAME).is_file() {
            candidates.insert(path);
        }
    }
    dirs.extend(candidates);
    dirs
}

#[allow(dead_code)]
fn _command_mode_marker(mode: ExtensionCommandMode) -> &'static str {
    match mode {
        ExtensionCommandMode::Commit => "commit",
        ExtensionCommandMode::Propose => "propose",
    }
}

#[allow(dead_code)]
fn _scope_marker(scope: ActionScope) -> ActionScope {
    scope
}
