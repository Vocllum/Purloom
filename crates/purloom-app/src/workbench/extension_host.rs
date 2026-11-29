use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use purloom_ui::views::{ExtensionContribution, ExtensionStatus, FooterExtensionSlot, PaneHeader};

use crate::editor::{ActionDescriptor, ActionRegistry};
use crate::extensions::{BridgeAuditEntry, ExtensionRecord, ExtensionRuntime};
use crate::preferences::{ExtensionEntryPreference, ExtensionTier, ExtensionTrustGrant};
use crate::studio::Studio;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionPaneRender {
    pub title: String,
    pub subtitle: String,
    pub lines: Vec<String>,
    pub action_id: Option<String>,
    pub action_label: Option<String>,
}

#[allow(dead_code)]
pub trait ExtensionUiSurface {
    fn footer_slots(&self) -> Vec<FooterExtensionSlot<'_>>;
    fn pane_header(&self, ext_pane_id: u32) -> PaneHeader<'_>;
    fn render_pane_summary(&self, ext_pane_id: u32) -> Option<ExtensionPaneRender>;
    fn trigger_footer_slot(&mut self, slot_index: usize) -> Option<String>;
}

#[derive(Default)]
pub struct ExtensionHost {
    runtime: ExtensionRuntime,
    load_errors: BTreeMap<String, String>,
    staged_local_folder: Option<PathBuf>,
}

impl ExtensionHost {
    pub fn invoke(
        &mut self,
        studio: &mut Studio,
        _registry: &ActionRegistry,
        extension_id: &str,
        command: &str,
    ) -> Result<Option<String>, String> {
        self.runtime.invoke(studio, extension_id, command)
    }

    pub fn load_from_dir(&mut self, dir: &Path) -> Result<String, String> {
        let id = self.runtime.load_from_dir(dir)?;
        self.load_errors.remove(&id);
        Ok(id)
    }

    pub fn reload(&mut self, id: &str, source_path: Option<&Path>) -> Result<(), String> {
        if self.runtime.record(id).is_some() {
            match self.runtime.reload(id) {
                Ok(()) => {
                    self.load_errors.remove(id);
                    Ok(())
                }
                Err(err) => {
                    self.load_errors.insert(id.to_owned(), err.clone());
                    Err(err)
                }
            }
        } else if let Some(path) = source_path {
            match self.runtime.load_from_dir(path) {
                Ok(loaded_id) if loaded_id == id => {
                    self.load_errors.remove(id);
                    Ok(())
                }
                Ok(other) => {
                    let err = format!("manifest id {other:?} does not match {id:?}");
                    self.load_errors.insert(id.to_owned(), err.clone());
                    Err(err)
                }
                Err(err) => {
                    self.load_errors.insert(id.to_owned(), err.clone());
                    Err(err)
                }
            }
        } else {
            Err(format!("extension {id:?} has no local source path"))
        }
    }

    pub fn reload_all(&mut self) -> Vec<(String, Result<(), String>)> {
        let results = self.runtime.reload_all();
        for (id, res) in &results {
            match res {
                Ok(()) => {
                    self.load_errors.remove(id);
                }
                Err(err) => {
                    self.load_errors.insert(id.clone(), err.clone());
                }
            }
        }
        results
    }

    pub fn record(&self, id: &str) -> Option<&ExtensionRecord> {
        self.runtime.record(id)
    }

    pub fn load_error(&self, id: &str) -> Option<&str> {
        self.runtime
            .record(id)
            .and_then(|rec| rec.error_note.as_deref())
            .or_else(|| self.load_errors.get(id).map(String::as_str))
    }

    pub fn set_enabled(&mut self, id: &str, enabled: bool) {
        self.runtime.set_enabled(id, enabled);
    }

    pub fn set_trust(&mut self, id: &str, trust: Option<ExtensionTrustGrant>) {
        self.runtime.set_trust(id, trust);
    }

    pub fn set_auto_reload(&mut self, enabled: bool) {
        self.runtime.set_auto_reload(enabled);
    }

    pub fn auto_reload(&self) -> bool {
        self.runtime.auto_reload()
    }

    pub fn remove(&mut self, id: &str) {
        self.runtime.remove(id);
        self.load_errors.remove(id);
    }

    pub fn sync_entry_from_pref(&mut self, id: &str, pref: &ExtensionEntryPreference) {
        self.runtime.sync_from_pref(id, pref);
    }

    pub fn status_for(&self, id: &str, pref_enabled: bool) -> ExtensionStatus {
        if self.load_error(id).is_some() {
            return ExtensionStatus::Error;
        }
        self.runtime.status_for(id, pref_enabled)
    }

    pub fn ui_contributions(
        &self,
        id: &str,
        fallback_tier: ExtensionTier,
    ) -> Vec<ExtensionContribution> {
        self.runtime.ui_contributions(id, fallback_tier)
    }

    pub fn action_descriptors(&self, id: &str) -> Vec<ActionDescriptor> {
        self.runtime.action_descriptors(id)
    }

    pub fn bridge_audit_log(&self) -> &[BridgeAuditEntry] {
        self.runtime.bridge_audit_log()
    }

    pub fn active_theme_overrides(&self) -> BTreeMap<String, String> {
        self.runtime.active_theme_overrides()
    }

    pub fn set_staged_local_folder(&mut self, path: Option<PathBuf>) {
        self.staged_local_folder = path;
    }

    pub fn staged_local_folder(&self) -> Option<&Path> {
        self.staged_local_folder.as_deref()
    }

    pub fn loaded_ids(&self) -> Vec<String> {
        self.runtime.records().keys().cloned().collect()
    }

    pub fn footer_slots(&self) -> Vec<FooterExtensionSlot<'_>> {
        self.runtime.footer_slots()
    }

    pub fn pane_header(&self, ext_pane_id: u32) -> PaneHeader<'_> {
        self.runtime.pane_header(ext_pane_id)
    }

    pub fn render_pane_summary(&self, ext_pane_id: u32) -> Option<ExtensionPaneRender> {
        self.runtime.render_pane_summary(ext_pane_id)
    }

    pub fn trigger_footer_slot(&mut self, slot_index: usize) -> Option<String> {
        self.runtime.trigger_footer_slot(slot_index)
    }
}

impl ExtensionUiSurface for ExtensionHost {
    fn footer_slots(&self) -> Vec<FooterExtensionSlot<'_>> {
        self.runtime.footer_slots()
    }

    fn pane_header(&self, ext_pane_id: u32) -> PaneHeader<'_> {
        self.runtime.pane_header(ext_pane_id)
    }

    fn render_pane_summary(&self, ext_pane_id: u32) -> Option<ExtensionPaneRender> {
        self.runtime.render_pane_summary(ext_pane_id)
    }

    fn trigger_footer_slot(&mut self, slot_index: usize) -> Option<String> {
        self.runtime.trigger_footer_slot(slot_index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio::Services;

    #[test]
    fn default_extension_host_surface_and_invoke_behave_honestly() {
        let mut host = ExtensionHost::default();
        assert!(host.footer_slots().is_empty());
        assert!(!host.pane_header(0).has_content);
        assert!(host.render_pane_summary(0).is_none());
        assert!(host.trigger_footer_slot(0).is_none());

        let mut studio = Studio::empty(Services::headless());
        let registry = ActionRegistry::builtins();
        let msg = host
            .invoke(&mut studio, &registry, "acme.ext", "ping")
            .unwrap()
            .unwrap();
        assert!(msg.contains("sandbox"));
    }
}
