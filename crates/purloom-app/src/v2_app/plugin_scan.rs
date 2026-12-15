use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

use purloom_audio_io::{atomic_write_bytes_with, WriteHook, WriteStep};
use purloom_features::shell::ShellDialogSlot;
use purloom_plugin_host::{
    OutOfProcessWorkerProbe, PluginProbeBackend, PluginScanCache, PluginScanner, ProbeOutcome,
    ScanError, ScanReport, ScannerConfig,
};

use super::{V2Controller, V2SettingsRuntime};
use crate::studio::Polled;

enum ScanEvent {
    BeforePublish(mpsc::Sender<()>),
    Complete(Result<(PluginScanCache, ScanReport), String>),
}

pub(super) struct PluginScanJob {
    source: Arc<ScanSource>,
    events: mpsc::Receiver<ScanEvent>,
    local_generation: u64,
    settings_epoch: Option<u64>,
}

struct ScanSource {
    config: ScannerConfig,
    cache: PluginScanCache,
    cancelled: AtomicBool,
}

impl Drop for PluginScanJob {
    fn drop(&mut self) {
        self.source.cancelled.store(true, Ordering::Release);
    }
}

struct CancellableProbe<'a, P> {
    probe: P,
    source: &'a ScanSource,
}

impl<P: PluginProbeBackend> PluginProbeBackend for CancellableProbe<'_, P> {
    fn probe_clap(&mut self, path: &Path) -> Result<ProbeOutcome, ScanError> {
        self.source.check(path)?;
        self.probe.probe_clap(path)
    }

    fn probe_vst3(&mut self, path: &Path) -> Result<ProbeOutcome, ScanError> {
        self.source.check(path)?;
        self.probe.probe_vst3(path)
    }
}

struct CacheCommit<'a> {
    source: &'a ScanSource,
    events: &'a mpsc::Sender<ScanEvent>,
    path: &'a Path,
    baseline: &'a PluginScanCache,
}

impl WriteHook for CacheCommit<'_> {
    fn before(&mut self, step: WriteStep, _: Option<&mut std::fs::File>) -> io::Result<()> {
        if step == WriteStep::TargetRename {
            let (tx, rx) = mpsc::channel();
            self.events
                .send(ScanEvent::BeforePublish(tx))
                .map_err(|_| io::Error::other("扫描已取消"))?;
            rx.recv().map_err(|_| io::Error::other("扫描已取消"))?;
            self.source.check_cache(self.path, self.baseline)?;
        }
        Ok(())
    }
}

impl ScanSource {
    fn check(&self, path: &Path) -> Result<(), ScanError> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(ScanError::Io {
                path: path.to_owned(),
                source: io::Error::new(io::ErrorKind::Interrupted, "扫描已取消"),
            });
        }
        Ok(())
    }

    fn check_cache(&self, path: &Path, baseline: &PluginScanCache) -> io::Result<()> {
        if PluginScanCache::load_or_default(path).map_err(io::Error::other)? != *baseline {
            return Err(io::Error::other("扫描缓存已变更，请重新扫描。"));
        }
        self.check(path).map_err(io::Error::other)
    }

    fn scan<P: PluginProbeBackend>(
        &self,
        probe: P,
        events: &mpsc::Sender<ScanEvent>,
    ) -> Result<(PluginScanCache, ScanReport), String> {
        let mut config = self.config.clone();
        let target = config.cache_path.take();
        if self.cancelled.load(Ordering::Acquire) {
            return Err("扫描已取消".to_owned());
        }
        let disk_cache = target
            .as_deref()
            .map(PluginScanCache::load_or_default)
            .transpose()
            .map_err(|err| err.to_string())?;
        let baseline = disk_cache.as_ref().unwrap_or(&self.cache);
        let mut scanner = PluginScanner::with_probe(
            config,
            CancellableProbe {
                probe,
                source: self,
            },
        )
        .map_err(|err| err.to_string())?;
        *scanner.cache_mut() = baseline.clone();
        let report = scanner.scan().map_err(|err| err.to_string())?;
        let cache = std::mem::take(scanner.cache_mut());
        if let Some(path) = &target {
            self.check(path).map_err(|err| err.to_string())?;
            if cache != *baseline {
                if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
                    std::fs::create_dir_all(dir).map_err(|err| err.to_string())?;
                }
                let data = cache.encode_bytes().map_err(|err| err.to_string())?;
                atomic_write_bytes_with(
                    path,
                    &data,
                    &mut CacheCommit {
                        source: self,
                        events,
                        path,
                        baseline,
                    },
                )
                .map_err(|err| err.to_string())?;
            } else {
                self.check_cache(path, baseline)
                    .map_err(|err| err.to_string())?;
            }
        }
        Ok((cache, report))
    }
}

impl V2SettingsRuntime {
    pub(super) fn plugin_scan_config(&self) -> ScannerConfig {
        let mut config = ScannerConfig::default()
            .with_custom_paths(self.profile.clap_search_paths.clone())
            .with_include_default_paths(self.profile.include_default_clap_paths);
        config.cache_path = self.scan_cache_path.clone();
        config
    }
}

impl V2Controller {
    pub(super) fn start_plugin_scan(&mut self) {
        let config = self.settings_runtime.plugin_scan_config();
        let probe = OutOfProcessWorkerProbe::new(config.probe_timeout);
        self.begin_plugin_scan(config, probe);
    }

    fn begin_plugin_scan<P: PluginProbeBackend + 'static>(
        &mut self,
        config: ScannerConfig,
        probe: P,
    ) {
        if self.plugin_scan.is_some() {
            self.record_notice("正在处理上次扫描，请稍候。");
            return;
        }
        if self.should_close {
            return;
        }
        if self.studio.insert_job_pending() {
            self.record_notice("请等待当前插件操作结束后再扫描。");
            return;
        }
        self.invalidate_plugin_scan();
        self.settings_runtime.last_scan_report = None;
        self.settings_runtime.last_scan_error = None;
        let source = Arc::new(ScanSource {
            config,
            cache: self.settings_runtime.scan_cache.clone(),
            cancelled: AtomicBool::new(false),
        });
        let worker = Arc::clone(&source);
        let (tx, events) = mpsc::channel();
        match std::thread::Builder::new()
            .name("lotus-plugin-scan".into())
            .spawn(move || {
                let result = worker.scan(probe, &tx);
                let _ = tx.send(ScanEvent::Complete(result));
            }) {
            Ok(_) => {
                let settings = &self.workbench.settings_state;
                self.plugin_scan = Some(PluginScanJob {
                    source,
                    events,
                    local_generation: self.studio.local_scan_generation(),
                    settings_epoch: settings.open.then_some(settings.plugin_picker_epoch),
                });
                self.record_notice("正在扫描 CLAP / VST3。");
            }
            Err(err) => self.scan_error(err.to_string()),
        }
    }

    fn scan_error(&mut self, err: String) {
        self.record_error(format!("插件扫描失败：{err}"));
        self.settings_runtime.last_scan_error = Some(err);
    }

    pub(super) fn invalidate_plugin_scan(&mut self) {
        self.workbench.settings_state.invalidate_plugin_picker();
        if let Some(job) = &self.plugin_scan {
            job.source.cancelled.store(true, Ordering::Release);
        }
        self.studio.clear_local_insert_scan();
    }

    pub(super) fn poll_plugin_scan(&mut self, now_s: f64, polled: &mut Polled) {
        let Some(job) = &self.plugin_scan else { return };
        let runtime = &self.settings_runtime;
        let source = &job.source;
        let settings = &self.workbench.settings_state;
        if polled.exit
            || self.should_close
            || job.local_generation != self.studio.local_scan_generation()
            || job
                .settings_epoch
                .is_some_and(|epoch| !settings.open || epoch != settings.plugin_picker_epoch)
            || source.config.cache_path != runtime.scan_cache_path
            || source.config.search_paths != runtime.profile.clap_search_paths
            || source.config.include_default_paths != runtime.profile.include_default_clap_paths
        {
            source.cancelled.store(true, Ordering::Release);
        }
        let event = job.events.try_recv();
        if !matches!(event, Err(mpsc::TryRecvError::Empty)) && source.cache != runtime.scan_cache {
            source.cancelled.store(true, Ordering::Release);
        }
        let cancelled = source.cancelled.load(Ordering::Acquire);
        let result = match event {
            Ok(ScanEvent::Complete(result)) => Some(result),
            Err(mpsc::TryRecvError::Disconnected) => Some(Err("扫描线程意外退出。".to_owned())),
            Ok(ScanEvent::BeforePublish(tx)) => {
                if !cancelled {
                    let _ = tx.send(());
                }
                None
            }
            Err(mpsc::TryRecvError::Empty) => None,
        };
        let Some(result) = result else {
            let next = now_s + 0.04;
            polled.wake_at = Some(polled.wake_at.map_or(next, |prev| prev.min(next)));
            return;
        };
        self.plugin_scan = None;
        polled.wants_frame = true;
        if cancelled {
            self.record_notice("已取消插件扫描。");
            return;
        }
        match result {
            Ok((cache, report)) => {
                let runtime = &mut self.settings_runtime;
                runtime.scan_cache = cache;
                self.studio
                    .use_local_insert_scan(&runtime.scan_cache, &report);
                self.verified_scan_generation = self.studio.local_scan_generation();
                runtime.last_scan_error = None;
                let summary = format!(
                    "插件扫描完成：{} 个已验证，{} 个已隔离。",
                    report.verified.len(),
                    report.quarantined.len()
                );
                runtime.last_scan_report = Some(report);
                self.record_notice(summary);
            }
            Err(err) => self.scan_error(err),
        }
    }

    pub(super) fn sync_plugin_scan_status(&mut self) {
        self.workbench.vm.settings.scan_pending = self.plugin_scan.is_some();
        self.workbench.vm.settings.plugin_job_pending =
            self.studio.insert_job_pending() || self.pending_project.is_some() || self.should_close;
        let summary = &mut self.workbench.vm.settings.clap_scan_summary;
        if let Some(job) = &self.plugin_scan {
            *summary = Some(
                if job.source.cancelled.load(Ordering::Acquire) {
                    "正在取消扫描…"
                } else {
                    "正在扫描 CLAP / VST3，关闭设置可取消"
                }
                .to_owned(),
            );
        }
        if let (Some(ShellDialogSlot::PluginScan { status }), Some(text)) =
            (&mut self.workbench.active_dialog, summary)
        {
            status.clone_from(text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{studio::Services, v2_app::V2HeadlessApp};
    use purloom_features::{dialogs_settings::SettingsTab, V2Action};
    use purloom_plugin_host::{make_mock_descriptor, PluginFormat, QuarantineReason};
    use std::path::PathBuf;
    use std::thread;
    use std::time::{Duration, Instant};

    const LIMIT: Duration = Duration::from_secs(5);

    struct BarrierProbe {
        ui: thread::ThreadId,
        entered: mpsc::Sender<()>,
        release: mpsc::Receiver<()>,
    }

    impl PluginProbeBackend for BarrierProbe {
        fn probe_clap(&mut self, path: &Path) -> Result<ProbeOutcome, ScanError> {
            assert_ne!(thread::current().id(), self.ui);
            if path.ends_with("bad.clap") {
                return Ok(ProbeOutcome::Failed(QuarantineReason::NoDescriptorsFound));
            }
            self.entered.send(()).unwrap();
            self.release.recv_timeout(LIMIT).unwrap();
            let mut desc = make_mock_descriptor(1, "org.lotus.fixture", PluginFormat::Clap, 0);
            desc.path = path.to_owned();
            Ok(ProbeOutcome::Verified(vec![desc]))
        }
    }

    fn scanning() -> (V2HeadlessApp, mpsc::Sender<()>, PathBuf) {
        let mut app = V2HeadlessApp::new_starter(Services::headless()).unwrap();
        let ctrl = app.controller_mut();
        let root = ctrl.owned_starter_dir.as_ref().unwrap().join("settings");
        let plugins = root.join("fixture");
        std::fs::create_dir_all(&plugins).unwrap();
        for name in ["good.clap", "bad.clap"] {
            std::fs::write(plugins.join(name), b"offline fixture").unwrap();
        }
        let mut rt = V2SettingsRuntime::in_directory(&root);
        let cache = rt.scan_cache_path.clone().unwrap();
        rt.profile.include_default_clap_paths = false;
        rt.profile.clap_search_paths = vec![plugins];
        ctrl.set_settings_runtime(rt);
        ctrl.workbench.open_preferences_tab(SettingsTab::Extensions);
        let (entered, wait) = mpsc::channel();
        let (resume, release) = mpsc::channel();
        ctrl.begin_plugin_scan(
            ctrl.settings_runtime.plugin_scan_config(),
            BarrierProbe {
                ui: thread::current().id(),
                entered,
                release,
            },
        );
        wait.recv_timeout(LIMIT).unwrap();
        (app, resume, cache)
    }

    fn settle(ctrl: &mut V2Controller) {
        let deadline = Instant::now() + LIMIT;
        while ctrl.plugin_scan.is_some() {
            assert!(Instant::now() < deadline, "{:?}", ctrl.last_error());
            ctrl.poll_and_sync(2.0);
            thread::yield_now();
        }
    }

    #[test]
    fn n3v_chosen_plugin_roots_require_a_manual_scan_and_persist_without_electing_the_wrong_row() {
        let mut app = V2HeadlessApp::new_starter(Services::headless()).unwrap();
        let ctrl = app.controller_mut();
        let prefs = ctrl
            .owned_starter_dir
            .as_ref()
            .unwrap()
            .join("plugin settings");
        let first = prefs.join("原生 空间");
        let second = prefs.join("第二组");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        let mut dialogs = crate::QueuedV2Dialogs::default();
        for answer in [
            None,
            Some(first.clone()),
            Some(first.clone()),
            Some(second.clone()),
        ] {
            dialogs.queue_plugin_folder(answer);
        }
        ctrl.dialogs = Box::new(dialogs);
        let mut rt = V2SettingsRuntime::in_directory(&prefs);
        rt.profile.include_default_clap_paths = false;
        let cache = rt.scan_cache_path.clone().unwrap();
        ctrl.set_settings_runtime(rt);
        ctrl.dispatch_actions(&[V2Action::OpenSettings(SettingsTab::Extensions)]);
        for count in [0, 1, 1, 2] {
            ctrl.dispatch_actions(&[V2Action::AddPluginSearchPath]);
            assert_eq!(ctrl.settings_runtime.profile.clap_search_paths.len(), count);
            assert!(ctrl.plugin_scan.is_none());
            assert!(!cache.exists());
        }
        let reload = || V2SettingsRuntime::in_directory(&prefs).profile;
        assert_eq!(
            reload().clap_search_paths,
            [&first, &second].map(|p| p.to_path_buf())
        );
        assert!(!reload().include_default_clap_paths);
        let remove = |index: usize, p: &Path| V2Action::RemovePluginSearchPath {
            index,
            path: p.display().to_string(),
        };
        ctrl.dispatch_actions(&[remove(0, &second)]);
        assert_eq!(reload().clap_search_paths.len(), 2);
        ctrl.dispatch_actions(&[remove(0, &first), remove(0, &first)]);
        assert_eq!(
            reload().clap_search_paths.as_slice(),
            std::slice::from_ref(&second)
        );
        assert_eq!(
            ctrl.settings_runtime.profile.clap_search_paths,
            reload().clap_search_paths
        );
        assert!(first.is_dir() && second.is_dir());
        assert!(ctrl.plugin_scan.is_none());
    }

    #[test]
    fn n3v_real_add_button_uses_the_queued_picker_once_and_preserves_the_session() {
        use purloom_features::dialogs_settings::ID_SETTINGS_ADD_FOLDER;
        use purloom_ui_core::{InputEvent, Modifiers, PointerButton};
        let mut app = V2HeadlessApp::new_starter(Services::headless()).unwrap();
        let ctrl = app.controller_mut();
        let root = ctrl.owned_starter_dir.as_ref().unwrap().join("两个 空格");
        std::fs::create_dir(&root).unwrap();
        let mut dialogs = crate::QueuedV2Dialogs::default();
        dialogs.queue_plugin_folder(Some(root.clone()));
        dialogs.queue_plugin_folder(Some(root.join("missing")));
        ctrl.dialogs = Box::new(dialogs);
        ctrl.set_settings_runtime(V2SettingsRuntime::in_memory());
        ctrl.dispatch_actions(&[V2Action::OpenSettings(SettingsTab::Extensions)]);
        let revision = ctrl.studio().revision();
        let _ = ctrl.step_logical(760, 480, 2., 0.016, &[], 0.);
        let pos = ctrl
            .workbench
            .hit_stack()
            .get(ID_SETTINGS_ADD_FOLDER)
            .unwrap()
            .rect
            .center();
        let tap = |time| {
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
        };
        let step = ctrl.step_logical(760, 480, 2., 0.016, &[tap(0.1), tap(0.18)].concat(), 0.2);
        assert_eq!(step.frame.actions, [V2Action::AddPluginSearchPath]);
        assert_eq!(
            ctrl.settings_runtime.profile.clap_search_paths,
            std::slice::from_ref(&root)
        );
        assert_eq!(
            ctrl.dialogs.pick_plugin_folder(),
            Some(root.join("missing"))
        );
        assert_eq!(ctrl.studio().revision(), revision);
        assert!(ctrl.workbench.settings_state.open);
        assert!(ctrl.plugin_scan.is_none());
    }

    #[test]
    fn n3v_late_picker_cannot_target_reopened_settings_changed_paths_or_project_prompts() {
        let mut app = V2HeadlessApp::new_starter(Services::headless()).unwrap();
        let ctrl = app.controller_mut();
        let root = ctrl
            .owned_starter_dir
            .as_ref()
            .unwrap()
            .join("folder-ticket");
        std::fs::create_dir_all(&root).unwrap();
        ctrl.set_settings_runtime(V2SettingsRuntime::in_memory());
        ctrl.workbench.open_plugin_scan("扫描");
        assert!(ctrl.begin_plugin_folder().is_none());
        ctrl.workbench.open_preferences_tab(SettingsTab::Extensions);
        let old = ctrl.begin_plugin_folder().unwrap();
        ctrl.workbench.close_dialog();
        assert!(ctrl.begin_plugin_folder().is_none());
        ctrl.workbench.open_preferences_tab(SettingsTab::Extensions);
        ctrl.finish_plugin_folder(old.resolve(Ok(Some(root.clone()))));
        assert!(ctrl.settings_runtime.profile.clap_search_paths.is_empty());
        let old = ctrl.begin_plugin_folder().unwrap();
        ctrl.set_settings_runtime(V2SettingsRuntime::in_memory());
        ctrl.finish_plugin_folder(old.resolve(Ok(Some(root.clone()))));
        assert!(ctrl.settings_runtime.profile.clap_search_paths.is_empty());
        let old = ctrl.begin_plugin_folder().unwrap();
        ctrl.settings_runtime.profile.include_default_clap_paths =
            !ctrl.settings_runtime.profile.include_default_clap_paths;
        ctrl.finish_plugin_folder(old.resolve(Ok(Some(root.clone()))));
        assert!(ctrl.settings_runtime.profile.clap_search_paths.is_empty());
        let old = ctrl.begin_plugin_folder().unwrap();
        ctrl.pending_project = Some(super::super::PendingProject::Unsaved(
            crate::studio::Request::Close,
        ));
        assert!(ctrl.begin_plugin_folder().is_none());
        ctrl.finish_plugin_folder(old.resolve(Ok(Some(root.clone()))));
        assert!(ctrl.settings_runtime.profile.clap_search_paths.is_empty());
        ctrl.pending_project = None;
        for path in [root.join("missing"), PathBuf::from("relative")] {
            let current = ctrl.begin_plugin_folder().unwrap();
            ctrl.finish_plugin_folder(current.resolve(Ok(Some(path))));
            assert!(ctrl.settings_runtime.profile.clap_search_paths.is_empty());
        }
        ctrl.settings_runtime.prefs_path = Some(root.clone());
        let current = ctrl.begin_plugin_folder().unwrap();
        ctrl.finish_plugin_folder(current.resolve(Ok(Some(root.clone()))));
        assert!(ctrl.settings_runtime.profile.clap_search_paths.is_empty());
        assert!(root.is_dir());
    }

    #[test]
    fn n3v_removal_revokes_insert_authority_only_once_persisted_and_keeps_quarantine() {
        let (mut app, resume, cache) = scanning();
        let ctrl = app.controller_mut();
        resume.send(()).unwrap();
        settle(ctrl);
        let desc = ctrl
            .settings_runtime
            .last_scan_report
            .as_ref()
            .unwrap()
            .verified[0]
            .clone();
        let original = std::fs::read(&cache).unwrap();
        let root = ctrl.settings_runtime.profile.clap_search_paths[0].clone();
        let remove = V2Action::RemovePluginSearchPath {
            index: 0,
            path: root.display().to_string(),
        };
        let target = ctrl.settings_runtime.prefs_path.replace(root.clone());
        ctrl.dispatch_actions(std::slice::from_ref(&remove));
        assert!(ctrl.studio.has_local_insert_candidate(&desc));
        assert!(ctrl.settings_runtime.last_scan_report.is_some());
        assert_eq!(
            ctrl.settings_runtime.profile.clap_search_paths,
            std::slice::from_ref(&root)
        );
        ctrl.settings_runtime.prefs_path = target;
        ctrl.dispatch_actions(&[remove]);
        assert!(!ctrl.studio.has_local_insert_candidate(&desc));
        assert!(ctrl.settings_runtime.last_scan_report.is_none());
        assert!(ctrl.settings_runtime.profile.clap_search_paths.is_empty());
        assert_eq!(
            ctrl.settings_runtime.scan_cache.quarantined_plugins().len(),
            1
        );
        assert_eq!(std::fs::read(cache).unwrap(), original);
        assert!(root.join("good.clap").is_file());
        assert!(ctrl.plugin_scan.is_none());
    }

    #[test]
    fn n3v_another_window_changed_the_scope_before_add_remove_or_toggle() {
        use crate::preferences::Preferences;
        for action in ["add", "remove", "defaults"] {
            let (mut app, resume, cache) = scanning();
            let ctrl = app.controller_mut();
            resume.send(()).unwrap();
            settle(ctrl);
            let desc = ctrl
                .settings_runtime
                .last_scan_report
                .as_ref()
                .unwrap()
                .verified[0]
                .clone();
            let root = cache.parent().unwrap();
            let old = ctrl.settings_runtime.profile.clap_search_paths[0].clone();
            let candidate = root.join("chosen");
            let newer = root.join("newer");
            std::fs::create_dir(&candidate).unwrap();
            std::fs::create_dir(&newer).unwrap();
            ctrl.settings_runtime.persist_profile().unwrap();
            let target = ctrl.settings_runtime.prefs_path.clone().unwrap();
            let ticket = (action == "add").then(|| ctrl.begin_plugin_folder().unwrap());
            let (mut disk, notices) = Preferences::load(&target);
            assert!(notices.is_empty());
            let mut plugins = disk.plugins().clone();
            if action == "remove" {
                plugins.include_default_clap_paths = !plugins.include_default_clap_paths;
            } else {
                plugins.clap_search_paths = vec![newer];
            }
            disk.set_plugins(plugins.clone());
            disk.save(&target).unwrap();
            let saved = std::fs::read(&target).unwrap();
            assert!(ctrl.studio.has_local_insert_candidate(&desc));
            match ticket {
                Some(request) => ctrl.finish_plugin_folder(request.resolve(Ok(Some(candidate)))),
                None if action == "remove" => {
                    ctrl.dispatch_actions(&[V2Action::RemovePluginSearchPath {
                        index: 0,
                        path: old.display().to_string(),
                    }])
                }
                None => ctrl.dispatch_actions(&[V2Action::ToggleDefaultClapPaths]),
            }
            assert_eq!(std::fs::read(&target).unwrap(), saved, "{action}");
            assert_eq!(
                ctrl.settings_runtime.profile.clap_search_paths,
                plugins.clap_search_paths
            );
            assert_eq!(
                ctrl.settings_runtime.profile.include_default_clap_paths,
                plugins.include_default_clap_paths
            );
            assert!(!ctrl.studio.has_local_insert_candidate(&desc));
            assert!(ctrl.settings_runtime.last_scan_report.is_none());
            assert!(ctrl.plugin_scan.is_none());
            assert!(ctrl.last_error().is_some());
            ctrl.dispatch_actions(&[V2Action::ToggleDefaultClapPaths]);
            let (updated, _) = Preferences::load(&target);
            assert_eq!(
                updated.plugins().clap_search_paths,
                plugins.clap_search_paths
            );
            assert_ne!(
                updated.plugins().include_default_clap_paths,
                plugins.include_default_clap_paths
            );
        }
    }

    #[test]
    fn n3v_other_preferences_and_plugin_roots_merge_without_lost_updates() {
        use crate::preferences::Preferences;
        let mut app = V2HeadlessApp::new_starter(Services::headless()).unwrap();
        let ctrl = app.controller_mut();
        let root = ctrl
            .owned_starter_dir
            .as_ref()
            .unwrap()
            .join("cross-window");
        let newer = root.join("newer");
        let chosen = root.join("chosen");
        std::fs::create_dir_all(&newer).unwrap();
        std::fs::create_dir(&chosen).unwrap();
        let mut rt = V2SettingsRuntime::in_directory(&root);
        let stale = V2SettingsRuntime::in_directory(&root);
        let target = rt.prefs_path.clone().unwrap();
        ctrl.add_clap_search_path(&mut rt, newer.clone()).unwrap();
        stale.persist_profile().unwrap();
        let (mut disk, _) = Preferences::load(&target);
        assert_eq!(
            disk.plugins().clap_search_paths,
            std::slice::from_ref(&newer)
        );
        let workers = disk.set_dag_workers(2);
        disk.save(&target).unwrap();
        ctrl.add_clap_search_path(&mut rt, chosen.clone()).unwrap();
        let (latest, _) = Preferences::load(&target);
        assert_eq!(latest.dag_workers(), workers);
        assert_eq!(latest.plugins().clap_search_paths, [newer, chosen]);
    }

    #[test]
    fn n3v_picker_cannot_change_a_running_scan() {
        let (mut app, resume, _) = scanning();
        let ctrl = app.controller_mut();
        assert!(ctrl.begin_plugin_folder().is_none());
        let saved = ctrl.settings_runtime.profile.clap_search_paths.clone();
        ctrl.dispatch_actions(&[V2Action::RemovePluginSearchPath {
            index: 0,
            path: saved[0].display().to_string(),
        }]);
        assert_eq!(ctrl.settings_runtime.profile.clap_search_paths, saved);
        resume.send(()).unwrap();
        settle(ctrl);
        assert!(ctrl.settings_runtime.last_scan_report.is_some());
    }

    #[test]
    fn n3l_pending_scan_does_not_block_the_ui_or_start_twice_and_adopts_only_on_completion() {
        let (mut app, resume, cache) = scanning();
        let ctrl = app.controller_mut();
        let first = Arc::clone(&ctrl.plugin_scan.as_ref().unwrap().source);
        let polled = ctrl.poll_and_sync(1.0);
        assert!(ctrl.workbench.vm.settings.scan_pending);
        assert!(polled.wake_at.is_some_and(|t| t <= 1.05));
        assert!(ctrl
            .workbench
            .vm
            .settings
            .clap_scan_summary
            .as_deref()
            .unwrap()
            .contains("正在扫描"));
        assert!(ctrl.settings_runtime.last_scan_report.is_none());
        assert!(!cache.exists());
        let (entered, other) = mpsc::channel();
        let (_, release) = mpsc::channel();
        ctrl.begin_plugin_scan(
            ctrl.settings_runtime.plugin_scan_config(),
            BarrierProbe {
                ui: thread::current().id(),
                entered,
                release,
            },
        );
        assert!(Arc::ptr_eq(
            &first,
            &ctrl.plugin_scan.as_ref().unwrap().source
        ));
        assert!(matches!(
            other.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        ));
        resume.send(()).unwrap();
        settle(ctrl);
        assert!(!ctrl.workbench.vm.settings.scan_pending);
        let report = ctrl.settings_runtime.last_scan_report.as_ref().unwrap();
        assert_eq!((report.verified.len(), report.quarantined.len()), (1, 1));
        assert_eq!(
            PluginScanCache::load(&cache).unwrap(),
            ctrl.settings_runtime.scan_cache
        );
        let desc = report.verified[0].clone();
        assert!(ctrl.studio.has_local_insert_candidate(&desc));
        ctrl.dispatch_actions(&[V2Action::ToggleDefaultClapPaths]);
        assert!(!ctrl.studio.has_local_insert_candidate(&desc));
        assert_eq!(
            ctrl.settings_runtime.scan_cache.quarantined_plugins().len(),
            1
        );
    }

    #[test]
    fn n3v_rejects_unusable_search_roots_without_losing_existing_preferences() {
        let mut app = V2HeadlessApp::new_starter(Services::headless()).unwrap();
        let ctrl = app.controller_mut();
        let root = ctrl.owned_starter_dir.as_ref().unwrap().join("roots");
        std::fs::create_dir(&root).unwrap();
        let file = root.join("not a folder");
        std::fs::write(&file, b"unchanged").unwrap();
        let mut rt = V2SettingsRuntime::in_memory();
        for invalid in [
            PathBuf::from("relative"),
            file.clone(),
            root.join("missing"),
            root.ancestors().last().unwrap().to_path_buf(),
        ] {
            assert!(ctrl.add_clap_search_path(&mut rt, invalid).is_err());
            assert!(rt.profile.clap_search_paths.is_empty());
        }
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let raw = root.join(std::ffi::OsStr::from_bytes(b"bad-\xff"));
            std::fs::create_dir(&raw).unwrap();
            assert!(ctrl.add_clap_search_path(&mut rt, raw).is_err());
            assert!(rt.profile.clap_search_paths.is_empty());
        }
        assert_eq!(std::fs::read(file).unwrap(), b"unchanged");
    }

    #[test]
    fn n3v_aliases_of_the_same_root_are_not_fresh_scopes() {
        let mut app = V2HeadlessApp::new_starter(Services::headless()).unwrap();
        let ctrl = app.controller_mut();
        let root = ctrl.owned_starter_dir.as_ref().unwrap().join("插件 音效");
        std::fs::create_dir_all(root.join("child")).unwrap();
        let mut rt = V2SettingsRuntime::in_memory();
        ctrl.add_clap_search_path(&mut rt, root.clone()).unwrap();
        ctrl.add_clap_search_path(&mut rt, root.join("child").join(".."))
            .unwrap();
        #[cfg(unix)]
        {
            let alias = root.with_file_name("alias");
            std::os::unix::fs::symlink(&root, &alias).unwrap();
            ctrl.add_clap_search_path(&mut rt, alias).unwrap();
            let disk = root.with_file_name("disk");
            std::os::unix::fs::symlink("/", &disk).unwrap();
            assert!(ctrl.add_clap_search_path(&mut rt, disk).is_err());
        }
        assert_eq!(rt.profile.clap_search_paths, [root]);
    }

    #[test]
    fn n3v_failed_save_cannot_mutate_scope_or_clobber_unreadable_preferences() {
        let mut app = V2HeadlessApp::new_starter(Services::headless()).unwrap();
        let ctrl = app.controller_mut();
        let root = ctrl.owned_starter_dir.as_ref().unwrap().join("protected");
        std::fs::create_dir(&root).unwrap();
        let mut rt = V2SettingsRuntime::in_memory();
        let broken = root.join("settings.json");
        std::fs::write(&broken, b"{bad").unwrap();
        rt.prefs_path = Some(broken.clone());
        assert!(ctrl.add_clap_search_path(&mut rt, root.clone()).is_err());
        assert_eq!(std::fs::read(&broken).unwrap(), b"{bad");
        assert!(rt.profile.clap_search_paths.is_empty());
        rt.profile.clap_search_paths.push(root.clone());
        assert!(ctrl.remove_clap_search_path(&mut rt, 0).is_err());
        assert_eq!(rt.profile.clap_search_paths, [root]);
        assert_eq!(std::fs::read(broken).unwrap(), b"{bad");
    }

    #[test]
    fn n3l_late_scan_cannot_publish_after_path_roundtrip_runtime_switch_or_cancel() {
        for case in [
            "paths", "runtime", "cancel", "reopen", "local", "backend", "exit",
        ] {
            let (mut app, resume, cache) = scanning();
            let ctrl = app.controller_mut();
            match case {
                "paths" => ctrl.dispatch_actions(&[
                    V2Action::ToggleDefaultClapPaths,
                    V2Action::ToggleDefaultClapPaths,
                ]),
                "runtime" => ctrl.set_settings_runtime(V2SettingsRuntime::in_memory()),
                "cancel" => ctrl.workbench.close_dialog(),
                "reopen" => {
                    ctrl.workbench.close_dialog();
                    ctrl.workbench.open_preferences_tab(SettingsTab::Extensions);
                }
                "local" => assert!(ctrl.studio.scan_external_plugins(&[]).is_empty()),
                "backend" => ctrl.studio.configure_plugin_worker(Default::default()),
                "exit" => ctrl.should_close = true,
                _ => unreachable!(),
            }
            ctrl.poll_and_sync(1.0);
            resume.send(()).unwrap();
            settle(ctrl);
            assert!(ctrl.settings_runtime.scan_cache.is_empty(), "{case}");
            assert!(ctrl.settings_runtime.last_scan_report.is_none(), "{case}");
            assert!(!cache.exists(), "{case}");
        }
    }

    #[test]
    fn n3l_newer_quarantine_cache_wins_even_while_publish_is_pending() {
        let (mut app, resume, path) = scanning();
        let ctrl = app.controller_mut();
        resume.send(()).unwrap();
        let job = ctrl.plugin_scan.as_ref().unwrap();
        let ScanEvent::BeforePublish(tx) = job.events.recv_timeout(LIMIT).unwrap() else {
            panic!("expected a staged cache")
        };
        let mut newer = PluginScanCache::new();
        newer.insert(purloom_plugin_host::CacheEntry::Quarantined {
            path: path.with_file_name("blocked.clap"),
            blake3_hex: "ab".repeat(32),
            size_bytes: 1,
            mtime_unix_secs: 0,
            mtime_subsec_nanos: 0,
            reason: QuarantineReason::NoDescriptorsFound,
            quarantined_at_unix_s: 1,
        });
        newer.save_atomic(&path).unwrap();
        tx.send(()).unwrap();
        settle(ctrl);
        assert_eq!(PluginScanCache::load(&path).unwrap(), newer);
        assert!(ctrl.settings_runtime.last_scan_error.is_some());
        assert!(ctrl.settings_runtime.last_scan_report.is_none());
    }

    fn cancel_after_cache_publication(quarantine: bool) {
        use purloom_plugin_host::CacheEntry;

        let (mut app, resume, path) = scanning();
        let ctrl = app.controller_mut();
        resume.send(()).unwrap();
        let job = ctrl.plugin_scan.as_ref().unwrap();
        let ScanEvent::BeforePublish(tx) = job.events.recv_timeout(LIMIT).unwrap() else {
            panic!("expected a staged cache")
        };
        tx.send(()).unwrap();
        let deadline = Instant::now() + LIMIT;
        while !path.exists() {
            assert!(Instant::now() < deadline, "cache was not published");
            thread::yield_now();
        }
        let mut disk = PluginScanCache::load(&path).unwrap();
        let [desc]: [purloom_plugin_host::PluginDescriptor; 1] =
            disk.verified_descriptors().try_into().unwrap();
        if quarantine {
            let Some(CacheEntry::Verified(rec)) = disk.remove(&desc.path) else {
                panic!("expected a verified entry")
            };
            let fp = rec.fingerprint;
            disk.insert(CacheEntry::Quarantined {
                path: rec.path,
                blake3_hex: fp.blake3_hex,
                size_bytes: fp.size_bytes,
                mtime_unix_secs: fp.mtime_unix_secs,
                mtime_subsec_nanos: fp.mtime_subsec_nanos,
                reason: QuarantineReason::NoDescriptorsFound,
                quarantined_at_unix_s: 1,
            });
            disk.save_atomic(&path).unwrap();
        }
        ctrl.workbench.close_dialog();
        settle(ctrl);
        assert!(!ctrl.studio.has_local_insert_candidate(&desc));
        assert!(ctrl.settings_runtime.last_scan_report.is_none());
        assert_eq!(PluginScanCache::load(&path).unwrap(), disk);
        if quarantine {
            assert!(ctrl
                .settings_runtime
                .scan_cache
                .verified_descriptors()
                .is_empty());
            return;
        }

        ctrl.dispatch_actions(&[V2Action::OpenSettings(SettingsTab::Extensions)]);
        assert!(!ctrl.studio.has_local_insert_candidate(&desc));
        let (entered, _probe_rx) = mpsc::channel();
        let (resume, release) = mpsc::channel();
        resume.send(()).unwrap();
        ctrl.begin_plugin_scan(
            ctrl.settings_runtime.plugin_scan_config(),
            BarrierProbe {
                ui: thread::current().id(),
                entered,
                release,
            },
        );
        settle(ctrl);
        assert!(
            ctrl.settings_runtime.last_scan_error.is_none(),
            "{:?}",
            ctrl.settings_runtime.last_scan_error
        );
        let report = ctrl.settings_runtime.last_scan_report.as_ref().unwrap();
        assert_eq!(report.verified.as_slice(), std::slice::from_ref(&desc));
        assert_eq!(report.quarantined.len(), 1);
        assert!(ctrl.studio.has_local_insert_candidate(&desc));
        assert_eq!(
            PluginScanCache::load(&path).unwrap(),
            ctrl.settings_runtime.scan_cache
        );
    }

    #[test]
    fn n3u_scan_cancel_after_publish_allows_explicit_retry_but_does_not_authorize() {
        cancel_after_cache_publication(false);
    }

    #[test]
    fn n3u_scan_cancel_after_publish_does_not_overwrite_newer_quarantine() {
        cancel_after_cache_publication(true);
    }

    #[test]
    fn n3w_cached_rows_never_appear_as_current_results_or_follow_a_closed_panel() {
        let (mut app, resume, _) = scanning();
        let ctrl = app.controller_mut();
        resume.send(()).unwrap();
        settle(ctrl);
        assert_eq!(ctrl.vm().settings.clap_plugins.len(), 2);

        ctrl.workbench.close_dialog();
        ctrl.poll_and_sync(2.1);
        assert!(ctrl.vm().settings.clap_plugins.is_empty());
        ctrl.workbench.open_preferences_tab(SettingsTab::Extensions);
        ctrl.poll_and_sync(2.2);
        assert_eq!(ctrl.vm().settings.clap_plugins.len(), 2);

        ctrl.dispatch_actions(&[
            V2Action::ToggleDefaultClapPaths,
            V2Action::ToggleDefaultClapPaths,
        ]);
        ctrl.poll_and_sync(2.3);
        assert!(ctrl.settings_runtime.last_scan_report.is_none());
        assert!(ctrl.vm().settings.clap_plugins.is_empty());
        assert!(ctrl
            .vm()
            .settings
            .clap_scan_summary
            .as_deref()
            .unwrap()
            .contains("请重新扫描"));

        ctrl.settings_runtime.profile.clap_search_paths.clear();
        ctrl.start_plugin_scan();
        settle(ctrl);
        assert_eq!(
            ctrl.settings_runtime
                .last_scan_report
                .as_ref()
                .unwrap()
                .discovered_candidates,
            0
        );
        assert_eq!(ctrl.settings_runtime.scan_cache.len(), 2);
        assert!(ctrl.vm().settings.clap_plugins.is_empty());
    }

    #[test]
    fn n3u_stale_unquarantine_cannot_erase_another_quarantined_entry() {
        let (mut app, resume, path) = scanning();
        let ctrl = app.controller_mut();
        resume.send(()).unwrap();
        settle(ctrl);
        let mut newer = PluginScanCache::load(&path).unwrap();
        let bad = newer.quarantined_plugins()[0].path.clone();
        newer.insert(purloom_plugin_host::CacheEntry::Quarantined {
            path: bad.with_file_name("another.clap"),
            blake3_hex: "12".repeat(32),
            size_bytes: 1,
            mtime_unix_secs: 0,
            mtime_subsec_nanos: 0,
            reason: QuarantineReason::NoDescriptorsFound,
            quarantined_at_unix_s: 2,
        });
        newer.save_atomic(&path).unwrap();
        let mut rt = std::mem::replace(&mut ctrl.settings_runtime, V2SettingsRuntime::in_memory());
        let result = ctrl.unquarantine_clap_plugin(&mut rt, &bad);
        assert_eq!(PluginScanCache::load(&path).unwrap(), newer);
        assert!(result.is_err());
        assert_eq!(rt.scan_cache.quarantined_plugins()[0].path, bad);
    }
}
