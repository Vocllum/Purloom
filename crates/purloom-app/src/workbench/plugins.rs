use std::path::{Path, PathBuf};

use purloom_plugin_host::{
    plugin_format_status, OutOfProcessWorkerProbe, PluginDescriptor, PluginFormat,
    PluginFormatStatus, PluginScanCache, PluginScanner, QuarantineReason, QuarantinedPlugin,
    ScanReport, ScannerConfig,
};
use purloom_ui::views::Tone;

use super::Workbench;
use crate::preferences::PluginsPreferences;
use crate::studio::ExternalPluginRef;

#[derive(Default)]
pub(super) struct PluginScannerState {
    cache_path: Option<PathBuf>,
    cache: PluginScanCache,
    last_report: Option<ScanReport>,
    last_error: Option<String>,
}

impl PluginScannerState {
    pub(super) fn set_cache_path(&mut self, path: Option<PathBuf>) {
        self.cache_path = path.clone();
        if let Some(path) = path {
            if let Ok(cache) = PluginScanCache::load_or_default(&path) {
                self.cache = cache;
            }
        }
    }

    pub(super) fn clap_status_label() -> String {
        match plugin_format_status(PluginFormat::Clap) {
            PluginFormatStatus::Supported { detail, .. } => format!("CLAP: Supported — {detail}"),
            PluginFormatStatus::UnimplementedStub { detail } => {
                format!("CLAP: UnimplementedStub — {detail}")
            }
        }
    }

    pub(super) fn vst3_status_label() -> String {
        match plugin_format_status(PluginFormat::Vst3) {
            PluginFormatStatus::UnimplementedStub { detail } => {
                format!("VST3: UnimplementedStub — {detail}")
            }
            PluginFormatStatus::Supported { detail, .. } => {
                format!("VST3: Supported — {detail}")
            }
        }
    }

    pub(super) fn scan_clap(&mut self, prefs: &PluginsPreferences) -> Result<ScanReport, String> {
        let mut config = ScannerConfig::default()
            .with_custom_paths(prefs.clap_search_paths.clone())
            .with_include_default_paths(prefs.include_default_clap_paths);
        if let Some(path) = &self.cache_path {
            config = config.with_cache_path(path);
        }
        let mut scanner = match PluginScanner::<OutOfProcessWorkerProbe>::new(config) {
            Ok(scanner) => scanner,
            Err(err) => {
                let msg = err.to_string();
                self.last_error = Some(msg.clone());
                return Err(msg);
            }
        };
        if self.cache_path.is_none() && !self.cache.is_empty() {
            *scanner.cache_mut() = self.cache.clone();
        }
        match scanner.scan() {
            Ok(report) => {
                self.cache = scanner.cache().clone();
                if let Some(path) = &self.cache_path {
                    let _ = self.cache.save_atomic(path);
                }
                self.last_error = None;
                self.last_report = Some(report.clone());
                Ok(report)
            }
            Err(err) => {
                let msg = err.to_string();
                self.last_error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    pub(super) fn unquarantine(&mut self, path: &Path) -> bool {
        let removed = self.cache.unquarantine(path);
        if removed {
            if let Some(cache_path) = &self.cache_path {
                let _ = self.cache.save_atomic(cache_path);
            }
        }
        removed
    }

    pub(super) fn verified(&self) -> Vec<PluginDescriptor> {
        self.cache.verified_descriptors()
    }

    pub(super) fn quarantined(&self) -> Vec<QuarantinedPlugin> {
        self.cache.quarantined_plugins()
    }

    pub(super) fn cache_hits(&self) -> (usize, usize) {
        self.last_report.as_ref().map_or((0, 0), |r| {
            (r.cache_hits_verified, r.cache_hits_quarantined)
        })
    }

    pub(super) fn scan_summary(&self) -> Option<String> {
        if let Some(err) = &self.last_error {
            return Some(format!("CLAP scan failed: {err}"));
        }
        if let Some(report) = &self.last_report {
            return Some(format!(
                "CLAP: {} verified, {} quarantined ({} cached)",
                report.verified.len(),
                report.quarantined.len(),
                report.cache_hits_verified + report.cache_hits_quarantined
            ));
        }
        let verified = self.cache.verified_descriptors().len();
        let quarantined = self.cache.quarantined_plugins().len();
        if verified > 0 || quarantined > 0 {
            Some(format!(
                "CLAP: {verified} verified, {quarantined} quarantined"
            ))
        } else {
            None
        }
    }

    pub(super) fn external_plugin_refs(&self) -> Vec<ExternalPluginRef> {
        self.verified()
            .into_iter()
            .map(|desc| ExternalPluginRef {
                uid: desc.stable_id,
                display_name: desc.name,
                path: desc.path,
                tags: vec![desc.vendor, "clap".to_owned(), "plugin".to_owned()],
            })
            .collect()
    }
}

pub(super) fn format_quarantine_reason(reason: &QuarantineReason) -> String {
    match reason {
        QuarantineReason::LoadFailed(msg) => format!("Load failed: {msg}"),
        QuarantineReason::ProbeCrashed { exit_code, detail } => match exit_code {
            Some(code) => format!("Probe crashed (exit {code}): {detail}"),
            None => format!("Probe crashed: {detail}"),
        },
        QuarantineReason::ProbeTimedOut { timeout_ms } => {
            format!("Probe timed out after {timeout_ms} ms")
        }
        QuarantineReason::InvalidProbeOutput(msg) => format!("Invalid probe output: {msg}"),
        QuarantineReason::NoDescriptorsFound => "No CLAP descriptors found".to_owned(),
    }
}

impl Workbench {
    pub fn set_plugin_scan_cache_path(&mut self, path: Option<PathBuf>) {
        self.plugins.set_cache_path(path);
        self.browser.refresh_library(&self.studio, &self.plugins);
        self.frame_state.touched += 1;
    }

    pub fn scan_clap_plugins(&mut self) -> Result<ScanReport, String> {
        let prefs = self.preferences().plugins.clone();
        let result = self.plugins.scan_clap(&prefs);
        match &result {
            Ok(report) => {
                let message = format!(
                    "CLAP scan complete: {} verified, {} quarantined ({} cached).",
                    report.verified.len(),
                    report.quarantined.len(),
                    report.cache_hits_verified + report.cache_hits_quarantined
                );
                self.feedback
                    .note(message, Tone::Info, self.frame_state.now);
            }
            Err(err) => {
                self.feedback.note(
                    format!("CLAP scan error: {err}"),
                    Tone::Warning,
                    self.frame_state.now,
                );
            }
        }
        self.browser.refresh_library(&self.studio, &self.plugins);
        self.frame_state.touched += 1;
        result
    }

    pub fn add_clap_search_path(&mut self, path: PathBuf) {
        if path.as_os_str().is_empty() {
            return;
        }
        self.edit_preferences(|prefs| {
            if !prefs.plugins.clap_search_paths.contains(&path) {
                prefs.plugins.clap_search_paths.push(path);
            }
        });
        self.frame_state.touched += 1;
    }

    pub fn remove_clap_search_path(&mut self, index: usize) {
        self.edit_preferences(|prefs| {
            if index < prefs.plugins.clap_search_paths.len() {
                prefs.plugins.clap_search_paths.remove(index);
            }
        });
        self.frame_state.touched += 1;
    }

    pub fn set_include_default_clap_paths(&mut self, include: bool) {
        self.edit_preferences(|prefs| {
            prefs.plugins.include_default_clap_paths = include;
        });
        self.frame_state.touched += 1;
    }

    pub fn unquarantine_clap_plugin(&mut self, path: &Path) -> bool {
        let removed = self.plugins.unquarantine(path);
        if removed {
            self.browser.refresh_library(&self.studio, &self.plugins);
            self.feedback.note(
                format!("Removed {} from plugin quarantine.", path.display()),
                Tone::Info,
                self.frame_state.now,
            );
            self.frame_state.touched += 1;
        }
        removed
    }

    pub fn verified_clap_plugins(&self) -> Vec<PluginDescriptor> {
        self.plugins.verified()
    }

    pub fn quarantined_clap_plugins(&self) -> Vec<QuarantinedPlugin> {
        self.plugins.quarantined()
    }
}
