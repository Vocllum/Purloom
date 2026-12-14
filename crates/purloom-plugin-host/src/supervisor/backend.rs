use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use crate::ipc::WorkerPluginSpec;
use crate::scanner::{
    OutOfProcessWorkerProbe, PluginFormatStatus, PluginScanCache, PluginScanner, ScanReport,
    ScannerConfig,
};
use crate::types::{
    PluginDescriptor, PluginError, PluginFormat, PluginHostBackend, PluginInstance,
};

use super::{PluginWorkerSupervisor, SupervisorConfig, WorkerBridgeInstance, WorkerStateReader};

/// [`PluginHostBackend`] backed by real [`PluginWorkerSupervisor`] OS subprocesses
/// (`purloom-plugin-worker`), connected to the RT audio thread via lock-free SPSC
/// ring buffers and a dedicated non-RT bridge thread.
pub struct WorkerSupervisorBackend {
    config: SupervisorConfig,
    overrides: BTreeMap<String, WorkerPluginSpec>,
    probe_cache: PluginScanCache,
    scan_cache: PluginScanCache,
    ambiguous: BTreeMap<PathBuf, BTreeSet<String>>,
    state_reader: Option<WorkerStateReader>,
}

impl WorkerSupervisorBackend {
    #[must_use]
    pub fn new(config: SupervisorConfig) -> Self {
        Self {
            config,
            overrides: BTreeMap::new(),
            probe_cache: PluginScanCache::new(),
            scan_cache: PluginScanCache::new(),
            ambiguous: BTreeMap::new(),
            state_reader: None,
        }
    }

    #[must_use]
    pub fn with_spec_override(
        mut self,
        stable_id: impl Into<String>,
        spec: WorkerPluginSpec,
    ) -> Self {
        self.overrides.insert(stable_id.into(), spec);
        self
    }

    pub fn set_spec_override(&mut self, stable_id: impl Into<String>, spec: WorkerPluginSpec) {
        self.overrides.insert(stable_id.into(), spec);
    }

    #[must_use]
    pub fn config(&self) -> &SupervisorConfig {
        &self.config
    }

    /// Takes the read-only handle for the most recent successful instantiation attempt.
    pub fn take_state_reader(&mut self) -> Option<WorkerStateReader> {
        self.state_reader.take()
    }

    pub fn resolve_spec(&self, desc: &PluginDescriptor) -> Result<WorkerPluginSpec, PluginError> {
        if let Some(spec) = self.overrides.get(&desc.stable_id) {
            return Ok(spec.clone());
        }
        match desc.format {
            PluginFormat::Clap => Ok(WorkerPluginSpec::Clap {
                path: desc.path.clone(),
                stable_id: desc.stable_id.clone(),
            }),
            PluginFormat::Vst3 => Ok(WorkerPluginSpec::Vst3 {
                path: desc.path.clone(),
                stable_id: desc.stable_id.clone(),
            }),
        }
    }

    /// Revoke restore candidates without altering worker instances or quarantine records.
    pub fn clear_verified_scan(&mut self) {
        self.scan_cache = PluginScanCache::new();
        self.ambiguous.clear();
    }

    /// Replace the restore candidates, never the running workers or the probe/quarantine cache.
    /// Pass the report and cache from the same completed, local scan. The report carries no digest:
    /// before loading, the host must still fingerprint the selected binary off the UI thread.
    pub fn adopt_verified_scan(&mut self, cache: &PluginScanCache, report: &ScanReport) {
        self.clear_verified_scan();
        let mut packages = BTreeMap::<&PathBuf, Vec<&PluginDescriptor>>::new();
        for desc in &report.verified {
            packages.entry(&desc.path).or_default().push(desc);
        }
        if packages.len().checked_add(report.quarantined.len())
            != Some(report.discovered_candidates)
            || report.cache_hits_verified > packages.len()
            || report.cache_hits_quarantined > report.quarantined.len()
            || report
                .cache_hits_verified
                .checked_add(report.cache_hits_quarantined)
                .and_then(|n| n.checked_add(report.probed_count))
                != Some(report.discovered_candidates)
        {
            return;
        }
        let quarantined: BTreeSet<_> = report.quarantined.iter().map(|q| &q.path).collect();
        let mut seen = BTreeMap::new();
        for (path, mut found) in packages {
            let Some(crate::CacheEntry::Verified(record)) = cache.get(path) else {
                continue;
            };
            let format = found[0].format;
            let expected = match format {
                PluginFormat::Clap => "clap",
                PluginFormat::Vst3 => "vst3",
            };
            let mut statuses = report.format_statuses.iter().filter(|(f, _)| *f == format);
            if quarantined.contains(path)
                || record.path != *path
                || record.fingerprint.size_bytes == 0
                || record.fingerprint.mtime_subsec_nanos >= 1_000_000_000
                || !path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case(expected))
                || !matches!(
                    statuses.next(),
                    Some((
                        _,
                        PluginFormatStatus::Supported {
                            out_of_process: true,
                            ..
                        }
                    ))
                )
                || statuses.next().is_some()
                || record.descriptors.len() != found.len()
                || record
                    .descriptors
                    .iter()
                    .any(|d| d.path != *path || d.format != format)
            {
                continue;
            }
            let Ok(hash) = blake3::Hash::from_hex(&record.fingerprint.blake3_hex) else {
                continue;
            };
            // Require the entire bundle, including siblings that could shadow a VST3 class by name.
            let mut cached = record.descriptors.iter().collect::<Vec<_>>();
            for descriptors in [&mut found, &mut cached] {
                descriptors.sort_by(|a, b| a.stable_id.cmp(&b.stable_id).then(a.id.cmp(&b.id)));
            }
            if found != cached {
                continue;
            }
            for desc in cached {
                let key = (format, &desc.stable_id, &desc.version, *hash.as_bytes());
                if let Some(other) = seen.insert(key, path) {
                    if other != path {
                        for source in [other, path] {
                            self.ambiguous
                                .entry(source.clone())
                                .or_default()
                                .insert(desc.stable_id.clone());
                        }
                    }
                }
            }
            self.scan_cache
                .insert(crate::CacheEntry::Verified(record.clone()));
        }
    }

    pub fn verified_descriptors(&self) -> impl Iterator<Item = &PluginDescriptor> {
        self.scan_cache
            .entries()
            .values()
            .flat_map(|entry| match entry {
                crate::CacheEntry::Verified(record) => record.descriptors.as_slice(),
                crate::CacheEntry::Quarantined { .. } => &[],
            })
            .filter(|desc| self.verified_binary_hash(desc).is_some())
    }

    /// Returns the last verified scan hash, not a fresh check of the file on disk.
    #[must_use]
    pub fn verified_binary_hash(&self, desc: &PluginDescriptor) -> Option<[u8; 32]> {
        if desc.stable_id.trim().is_empty()
            || desc.path.as_os_str().is_empty()
            || self.overrides.contains_key(&desc.stable_id)
            || self
                .ambiguous
                .get(&desc.path)
                .is_some_and(|ids| ids.contains(&desc.stable_id))
        {
            return None;
        }
        let crate::CacheEntry::Verified(record) = self.scan_cache.get(&desc.path)? else {
            return None;
        };
        if record.path != desc.path
            || record
                .descriptors
                .iter()
                .any(|d| d.path != desc.path || d.format != desc.format)
        {
            return None;
        }
        // The VST3 worker also accepts a name in place of a stable ID.
        let mut candidates = record.descriptors.iter().filter(|d| {
            d.stable_id == desc.stable_id
                || d.id == desc.id
                || (desc.format == PluginFormat::Vst3 && d.name == desc.stable_id)
        });
        if candidates.next() != Some(desc) || candidates.next().is_some() {
            return None;
        }
        let hash = blake3::Hash::from_hex(record.fingerprint.blake3_hex.as_str()).ok()?;
        Some(*hash.as_bytes())
    }
}

impl Default for WorkerSupervisorBackend {
    fn default() -> Self {
        Self::new(SupervisorConfig::default())
    }
}

impl PluginHostBackend for WorkerSupervisorBackend {
    fn scan(&mut self, paths: &[PathBuf]) -> Vec<PluginDescriptor> {
        self.clear_verified_scan();
        let config = ScannerConfig::only_paths(paths.to_vec());
        let mut probe = OutOfProcessWorkerProbe::new(config.probe_timeout);
        if let Some(binary) = &self.config.worker_binary {
            probe = probe.with_worker_binary(binary);
        }
        let Ok(mut scanner) = PluginScanner::with_probe(config, probe) else {
            return Vec::new();
        };
        std::mem::swap(scanner.cache_mut(), &mut self.probe_cache);
        let report = scanner.scan();
        if let Ok(report) = &report {
            self.adopt_verified_scan(scanner.cache(), report);
        }
        self.probe_cache = std::mem::take(scanner.cache_mut());
        report.map(|report| report.verified).unwrap_or_default()
    }

    fn instantiate(
        &mut self,
        desc: &PluginDescriptor,
        rate: u32,
        max_frames: u32,
    ) -> Result<Box<dyn PluginInstance>, PluginError> {
        self.state_reader = None;
        let spec = self.resolve_spec(desc)?;
        let cfg = SupervisorConfig {
            sample_rate: rate,
            max_block_size: max_frames,
            ..self.config.clone()
        };
        let supervisor = PluginWorkerSupervisor::spawn(cfg, spec)?;
        let bridge = WorkerBridgeInstance::from_supervisor(supervisor)?;
        self.state_reader = Some(bridge.state_reader());
        Ok(Box::new(bridge))
    }
}

#[cfg(test)]
mod n3a_identity {
    use super::*;
    use crate::{
        make_mock_descriptor, CacheEntry, FileFingerprint, PluginScanRecord, QuarantineReason,
    };

    fn scan(format: PluginFormat) -> (PluginDescriptor, PluginScanRecord) {
        let mut desc = make_mock_descriptor(1, "test.snapshot", format, 0);
        desc.path = match format {
            PluginFormat::Clap => "cache-only/nonexistent.clap",
            PluginFormat::Vst3 => "cache-only/nonexistent.vst3",
        }
        .into();
        let record = PluginScanRecord {
            path: desc.path.clone(),
            fingerprint: FileFingerprint {
                size_bytes: 6,
                mtime_unix_secs: 1,
                mtime_subsec_nanos: 0,
                blake3_hex: blake3::hash(b"binary").to_hex().to_string(),
            },
            descriptors: vec![desc.clone()],
            scanned_at_unix_s: 1,
        };
        (desc, record)
    }

    fn report(records: &[&PluginScanRecord]) -> ScanReport {
        ScanReport {
            discovered_candidates: records.len(),
            verified: records
                .iter()
                .flat_map(|record| record.descriptors.iter().cloned())
                .collect(),
            quarantined: Vec::new(),
            cache_hits_verified: records.len(),
            cache_hits_quarantined: 0,
            probed_count: 0,
            format_statuses: [PluginFormat::Clap, PluginFormat::Vst3]
                .map(|format| (format, crate::plugin_format_status(format)))
                .into(),
        }
    }

    #[test]
    fn n3g_only_complete_current_bundles_are_visible_and_rehashable() {
        let (first, mut bundle) = scan(PluginFormat::Vst3);
        let (stale, old) = scan(PluginFormat::Clap);
        let mut second = first.clone();
        second.id = crate::PluginId(2);
        second.stable_id = "second.class".into();
        second.name = "Second".into();
        bundle.descriptors.push(second.clone());
        let mut cache = PluginScanCache::new();
        cache.insert(CacheEntry::Verified(old.clone()));
        cache.insert(CacheEntry::Verified(bundle.clone()));
        let mut host = WorkerSupervisorBackend::default();
        host.adopt_verified_scan(&cache, &report(&[&old]));
        assert_eq!(host.verified_descriptors().collect::<Vec<_>>(), [&stale]);
        let mut complete = report(&[&bundle]);
        complete.verified.reverse();
        host.adopt_verified_scan(&cache, &complete);
        assert_eq!(
            host.verified_descriptors().collect::<Vec<_>>(),
            [&first, &second]
        );
        for desc in host.verified_descriptors() {
            assert_eq!(
                host.verified_binary_hash(desc),
                Some(*blake3::hash(b"binary").as_bytes())
            );
        }
        assert_eq!(host.verified_binary_hash(&stale), None);
        host.set_spec_override(second.stable_id.clone(), WorkerPluginSpec::Gain(0.5));
        assert_eq!(host.verified_descriptors().collect::<Vec<_>>(), [&first]);
        host.adopt_verified_scan(&cache, &complete);
        assert!(matches!(
            host.resolve_spec(&second),
            Ok(WorkerPluginSpec::Gain(_))
        ));
        assert_eq!(host.verified_binary_hash(&second), None);
        complete.verified.remove(0);
        host.adopt_verified_scan(&cache, &complete);
        assert_eq!(host.verified_binary_hash(&first), None);
        assert!(host.verified_descriptors().next().is_none());
    }

    #[test]
    fn n3g_inconsistent_identity_report_status_or_quarantine_revoke_the_previous_scan() {
        let (desc, record) = scan(PluginFormat::Clap);
        let mut cache = PluginScanCache::new();
        cache.insert(CacheEntry::Verified(record.clone()));
        let complete = report(&[&record]);
        let mut host = WorkerSupervisorBackend::default();
        let break_report: [fn(&mut ScanReport); 7] = [
            |r| r.verified[0].id = crate::PluginId(71),
            |r| r.verified[0].version.push_str("-changed"),
            |r| r.verified[0].format = PluginFormat::Vst3,
            |r| r.verified[0].path = "other.clap".into(),
            |r| r.verified.push(r.verified[0].clone()),
            |r| {
                r.format_statuses[0].1 = PluginFormatStatus::Supported {
                    out_of_process: false,
                    detail: String::new(),
                }
            },
            |r| r.discovered_candidates += 1,
        ];
        for alter in break_report {
            host.adopt_verified_scan(&cache, &complete);
            assert!(host.verified_binary_hash(&desc).is_some());
            let mut stale = complete.clone();
            alter(&mut stale);
            host.adopt_verified_scan(&cache, &stale);
            assert_eq!(host.verified_binary_hash(&desc), None);
            assert!(host.verified_descriptors().next().is_none());
        }
        cache.insert(CacheEntry::Quarantined {
            path: desc.path.clone(),
            blake3_hex: record.fingerprint.blake3_hex,
            size_bytes: 6,
            mtime_unix_secs: 1,
            mtime_subsec_nanos: 0,
            reason: QuarantineReason::NoDescriptorsFound,
            quarantined_at_unix_s: 2,
        });
        host.adopt_verified_scan(&cache, &complete);
        assert!(host.verified_descriptors().next().is_none());
        assert_eq!(host.verified_binary_hash(&desc), None);
    }

    #[test]
    fn n3g_duplicate_paths_and_hidden_vst3_aliases_cannot_unlock_a_class() {
        let (desc, record) = scan(PluginFormat::Vst3);
        let mut other = record.clone();
        other.path = "second-copy.vst3".into();
        other.descriptors[0].path = other.path.clone();
        let mut cache = PluginScanCache::new();
        cache.insert(CacheEntry::Verified(record.clone()));
        cache.insert(CacheEntry::Verified(other.clone()));
        let mut host = WorkerSupervisorBackend::default();
        host.adopt_verified_scan(&cache, &report(&[&record, &other]));
        assert!(host.verified_descriptors().next().is_none());
        assert_eq!(host.verified_binary_hash(&desc), None);
        assert_eq!(host.verified_binary_hash(&other.descriptors[0]), None);
        host.adopt_verified_scan(&cache, &report(&[&record]));
        assert_eq!(host.verified_descriptors().collect::<Vec<_>>(), [&desc]);
        let mut shadow = record.clone();
        let mut collision = desc.clone();
        collision.stable_id = "conflicting.id".into();
        shadow.descriptors.push(collision);
        cache.insert(CacheEntry::Verified(shadow.clone()));
        host.adopt_verified_scan(&cache, &report(&[&shadow]));
        assert!(host.verified_descriptors().next().is_none());
        let mut shadow = record.clone();
        let mut alias = desc.clone();
        alias.id = crate::PluginId(2);
        alias.name = desc.stable_id.clone();
        alias.stable_id = "another.class".into();
        host.set_spec_override(alias.stable_id.clone(), WorkerPluginSpec::Gain(1.0));
        shadow.descriptors.push(alias);
        cache.insert(CacheEntry::Verified(shadow.clone()));
        for scan in [report(&[&record]), report(&[&shadow])] {
            host.adopt_verified_scan(&cache, &scan);
            assert_eq!(host.verified_binary_hash(&desc), None);
            assert!(host.verified_descriptors().next().is_none());
        }
    }

    #[test]
    fn exact_last_scan_only_without_loading_files_or_substituting_an_override() {
        for format in [PluginFormat::Clap, PluginFormat::Vst3] {
            let (desc, record) = scan(format);
            let mut host = WorkerSupervisorBackend::default();
            assert_eq!(host.verified_binary_hash(&desc), None);
            host.scan_cache.insert(CacheEntry::Verified(record));
            assert_eq!(
                host.verified_binary_hash(&desc),
                Some(*blake3::hash(b"binary").as_bytes())
            );
            let mut changed = desc.clone();
            changed.version.push_str("-other");
            assert_eq!(host.verified_binary_hash(&changed), None);
            changed = desc.clone();
            changed.path = "other/path".into();
            assert_eq!(host.verified_binary_hash(&changed), None);
            host.set_spec_override(desc.stable_id.clone(), WorkerPluginSpec::Gain(1.0));
            assert_eq!(host.verified_binary_hash(&desc), None);
        }
    }

    #[test]
    fn n3g_a_completed_empty_scan_revokes_previous_candidates() {
        let (desc, record) = scan(PluginFormat::Clap);
        let mut host = WorkerSupervisorBackend::default();
        host.scan_cache.insert(CacheEntry::Verified(record));
        assert!(host.verified_binary_hash(&desc).is_some());
        assert!(host.scan(&[]).is_empty());
        assert_eq!(host.verified_binary_hash(&desc), None);
    }

    #[test]
    fn malformed_ambiguous_or_quarantined_records_have_no_trusted_identity() {
        let (desc, record) = scan(PluginFormat::Vst3);
        let mut host = WorkerSupervisorBackend::default();
        let mut broken = record.clone();
        broken.fingerprint.blake3_hex = "not a hash".into();
        host.scan_cache.insert(CacheEntry::Verified(broken));
        assert_eq!(host.verified_binary_hash(&desc), None);
        let mut duplicate = record.clone();
        duplicate.descriptors.push(desc.clone());
        host.scan_cache.insert(CacheEntry::Verified(duplicate));
        assert_eq!(host.verified_binary_hash(&desc), None);
        let mut aliased = record.clone();
        let mut other = desc.clone();
        other.stable_id = "other".into();
        other.name = desc.stable_id.clone();
        aliased.descriptors.insert(0, other);
        host.scan_cache.insert(CacheEntry::Verified(aliased));
        assert_eq!(host.verified_binary_hash(&desc), None);
        host.scan_cache.insert(CacheEntry::Quarantined {
            path: desc.path.clone(),
            blake3_hex: record.fingerprint.blake3_hex,
            size_bytes: 6,
            mtime_unix_secs: 1,
            mtime_subsec_nanos: 0,
            reason: QuarantineReason::NoDescriptorsFound,
            quarantined_at_unix_s: 2,
        });
        assert_eq!(host.verified_binary_hash(&desc), None);
    }
}
