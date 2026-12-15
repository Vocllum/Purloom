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
    from_settings: bool,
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
                self.plugin_scan = Some(PluginScanJob {
                    source,
                    events,
                    from_settings: self.workbench.settings_state.open,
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
        if let Some(job) = &self.plugin_scan {
            job.source.cancelled.store(true, Ordering::Release);
        }
        self.studio.clear_local_insert_scan();
    }

    pub(super) fn poll_plugin_scan(&mut self, now_s: f64, polled: &mut Polled) {
        let Some(job) = &self.plugin_scan else { return };
        let runtime = &self.settings_runtime;
        let source = &job.source;
        if polled.exit
            || self.should_close
            || (job.from_settings && !self.workbench.settings_state.open)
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
    fn n3l_late_scan_cannot_publish_after_path_roundtrip_runtime_switch_or_cancel() {
        for case in ["paths", "runtime", "cancel", "exit"] {
            let (mut app, resume, cache) = scanning();
            let ctrl = app.controller_mut();
            match case {
                "paths" => ctrl.dispatch_actions(&[
                    V2Action::ToggleDefaultClapPaths,
                    V2Action::ToggleDefaultClapPaths,
                ]),
                "runtime" => ctrl.set_settings_runtime(V2SettingsRuntime::in_memory()),
                "cancel" => ctrl.workbench.close_dialog(),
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
