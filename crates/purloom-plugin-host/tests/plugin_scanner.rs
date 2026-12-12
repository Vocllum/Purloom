use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use purloom_plugin_host::{
    default_clap_search_paths, default_clap_search_paths_for_target, discover_clap_candidates,
    fingerprint_clap_candidate, make_mock_descriptor, plugin_format_status, CacheEntry,
    OutOfProcessWorkerProbe, PluginDescriptor, PluginFormat, PluginFormatStatus,
    PluginProbeBackend, PluginScanCache, PluginScanner, ProbeOutcome, QuarantineReason, ScanError,
    ScannerConfig,
};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempTestDir {
    path: PathBuf,
}

impl TempTestDir {
    fn new(label: &str) -> Self {
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("purloom-scanner-{label}-{pid}-{seq}"));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp test dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempTestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn worker_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_purloom-plugin-worker"))
}

fn is_pid_alive(pid: u32) -> bool {
    #[cfg(windows)]
    {
        let output = Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
            .output()
            .expect("invoke tasklist");
        let stdout = String::from_utf8_lossy(&output.stdout);
        stdout.contains(&format!("\"{pid}\""))
    }
    #[cfg(unix)]
    {
        Command::new("kill")
            .args(["-0", &pid.to_string()])
            .status()
            .is_ok_and(|s| s.success())
    }
}

struct CountingMockProbe {
    responses: HashMap<PathBuf, ProbeOutcome>,
    probe_calls: Vec<PathBuf>,
}

impl CountingMockProbe {
    fn new() -> Self {
        Self {
            responses: HashMap::new(),
            probe_calls: Vec::new(),
        }
    }

    fn set_verified(&mut self, path: PathBuf, descriptor: PluginDescriptor) {
        self.responses
            .insert(path, ProbeOutcome::Verified(vec![descriptor]));
    }
}

impl PluginProbeBackend for CountingMockProbe {
    fn probe_clap(&mut self, path: &Path) -> Result<ProbeOutcome, ScanError> {
        self.probe_calls.push(path.to_path_buf());
        match self.responses.get(path) {
            Some(outcome) => Ok(outcome.clone()),
            None => Ok(ProbeOutcome::Failed(QuarantineReason::LoadFailed(format!(
                "unmocked plugin path: {}",
                path.display()
            )))),
        }
    }
}

#[test]
fn real_subprocess_invalid_clap_quarantines_persists_and_skips_until_changed() {
    let dir = TempTestDir::new("invalid-clap");
    let plugins_dir = dir.path().join("plugins");
    fs::create_dir_all(&plugins_dir).expect("create plugins dir");

    let bad_clap = plugins_dir.join("corrupt-synth.clap");
    let initial_bytes = b"not-a-valid-clap-binary-payload-v1";
    fs::write(&bad_clap, initial_bytes).expect("write invalid clap");
    let expected_hash_v1 = blake3::hash(initial_bytes).to_hex().to_string();

    let cache_path = dir.path().join("cache").join("clap-scan.cache");
    let config = ScannerConfig::only_paths(vec![plugins_dir.clone()])
        .with_cache_path(&cache_path)
        .with_probe_timeout(Duration::from_millis(3_000));

    // Scan 1: real subprocess probe fails to load corrupt .clap, host survives & quarantines it.
    let probe1 =
        OutOfProcessWorkerProbe::new(Duration::from_millis(3_000)).with_worker_binary(worker_bin());
    let mut scanner1 = PluginScanner::with_probe(config.clone(), probe1).expect("init scanner 1");
    let report1 = scanner1.scan().expect("scan 1");

    assert_eq!(report1.discovered_candidates, 1);
    assert!(report1.verified.is_empty());
    assert_eq!(report1.quarantined.len(), 1);
    assert_eq!(report1.probed_count, 1);
    assert_eq!(report1.cache_hits_quarantined, 0);
    assert_eq!(scanner1.probe().spawn_count(), 1);
    assert_eq!(report1.quarantined[0].path, bad_clap);
    assert_eq!(report1.quarantined[0].blake3_hex, expected_hash_v1);
    assert!(matches!(
        report1.quarantined[0].reason,
        QuarantineReason::LoadFailed(_)
    ));
    assert!(cache_path.exists());

    // Verify persisted cache reloads cleanly from disk with the quarantined entry.
    let loaded_cache = PluginScanCache::load(&cache_path).expect("reload cache from disk");
    assert_eq!(loaded_cache.len(), 1);
    assert!(matches!(
        loaded_cache.get(&bad_clap),
        Some(CacheEntry::Quarantined { blake3_hex, .. }) if blake3_hex == &expected_hash_v1
    ));

    // Scan 2 (fresh scanner loaded from disk): unchanged quarantined file must NOT spawn a worker.
    let probe2 =
        OutOfProcessWorkerProbe::new(Duration::from_millis(3_000)).with_worker_binary(worker_bin());
    let mut scanner2 = PluginScanner::with_probe(config.clone(), probe2).expect("init scanner 2");
    let report2 = scanner2.scan().expect("scan 2");

    assert_eq!(report2.discovered_candidates, 1);
    assert_eq!(report2.quarantined.len(), 1);
    assert_eq!(report2.probed_count, 0);
    assert_eq!(report2.cache_hits_quarantined, 1);
    assert_eq!(scanner2.probe().spawn_count(), 0);

    // Explicit unquarantine removes quarantine and triggers a re-probe on the next scan.
    assert!(scanner2.unquarantine(&bad_clap).expect("unquarantine"));
    assert!(!scanner2.unquarantine(&bad_clap).expect("already removed"));
    let report3 = scanner2.scan().expect("scan 3 after unquarantine");
    assert_eq!(report3.probed_count, 1);
    assert_eq!(scanner2.probe().spawn_count(), 1);
    assert_eq!(report3.quarantined.len(), 1);

    // Modifying the file content changes BLAKE3 hash and triggers a fresh re-probe automatically.
    let updated_bytes = b"still-invalid-clap-binary-payload-v2-modified";
    fs::write(&bad_clap, updated_bytes).expect("modify clap bytes");
    let expected_hash_v2 = blake3::hash(updated_bytes).to_hex().to_string();
    assert_ne!(expected_hash_v1, expected_hash_v2);

    let probe4 =
        OutOfProcessWorkerProbe::new(Duration::from_millis(3_000)).with_worker_binary(worker_bin());
    let mut scanner4 = PluginScanner::with_probe(config, probe4).expect("init scanner 4");
    let report4 = scanner4.scan().expect("scan 4 after modification");

    assert_eq!(report4.probed_count, 1);
    assert_eq!(report4.cache_hits_quarantined, 0);
    assert_eq!(scanner4.probe().spawn_count(), 1);
    assert_eq!(report4.quarantined.len(), 1);
    assert_eq!(report4.quarantined[0].blake3_hex, expected_hash_v2);
}

#[test]
fn real_subprocess_crash_and_hang_watchdog_quarantine_with_zero_leftover_workers() {
    let dir = TempTestDir::new("crash-and-hang");
    let plugins_dir = dir.path().join("plugins");
    fs::create_dir_all(&plugins_dir).expect("create plugins dir");

    let target_clap = plugins_dir.join("unstable.clap");
    fs::write(&target_clap, b"unstable-clap-v1").expect("write unstable clap");

    // 1. Real subprocess crash (std::process::abort inside worker).
    let crash_cache = dir.path().join("crash.cache");
    let crash_config = ScannerConfig::only_paths(vec![plugins_dir.clone()])
        .with_cache_path(&crash_cache)
        .with_probe_timeout(Duration::from_secs(3));
    let crash_probe = OutOfProcessWorkerProbe::new(Duration::from_secs(3))
        .with_worker_binary(worker_bin())
        .with_extra_args(["--probe-simulate-crash"]);

    let mut crash_scanner =
        PluginScanner::with_probe(crash_config, crash_probe).expect("init crash scanner");
    let crash_report = crash_scanner.scan().expect("scan crashing worker");

    assert_eq!(crash_report.discovered_candidates, 1);
    assert!(crash_report.verified.is_empty());
    assert_eq!(crash_report.quarantined.len(), 1);
    assert_eq!(crash_report.probed_count, 1);
    assert!(matches!(
        crash_report.quarantined[0].reason,
        QuarantineReason::ProbeCrashed { .. }
    ));
    let crashed_pid = crash_scanner
        .probe()
        .last_child_pid()
        .expect("recorded crashed pid");
    assert!(
        !is_pid_alive(crashed_pid),
        "crashed worker pid {crashed_pid} must be reaped"
    );

    // 2. Real subprocess hang killed by watchdog well within budget, with zero leftover processes.
    let hang_cache = dir.path().join("hang.cache");
    let watchdog = Duration::from_millis(180);
    let hang_config = ScannerConfig::only_paths(vec![plugins_dir])
        .with_cache_path(&hang_cache)
        .with_probe_timeout(watchdog);
    let hang_probe = OutOfProcessWorkerProbe::new(watchdog)
        .with_worker_binary(worker_bin())
        .with_extra_args(["--probe-simulate-hang-ms", "15000"]);

    let mut hang_scanner =
        PluginScanner::with_probe(hang_config.clone(), hang_probe).expect("init hang scanner");
    let started = Instant::now();
    let hang_report = hang_scanner.scan().expect("scan hanging worker");
    let elapsed = started.elapsed();

    assert!(
        elapsed < Duration::from_millis(2_500),
        "watchdog took too long to terminate hanging probe worker: {elapsed:?}"
    );
    assert_eq!(hang_report.discovered_candidates, 1);
    assert!(hang_report.verified.is_empty());
    assert_eq!(hang_report.quarantined.len(), 1);
    assert_eq!(hang_report.probed_count, 1);
    assert_eq!(
        hang_report.quarantined[0].reason,
        QuarantineReason::ProbeTimedOut { timeout_ms: 180 }
    );
    let hung_pid = hang_scanner
        .probe()
        .last_child_pid()
        .expect("recorded hung pid");
    assert!(
        !is_pid_alive(hung_pid),
        "watchdog-killed worker pid {hung_pid} must not remain running"
    );

    // Second scan reloads persisted hang quarantine cache and spawns 0 workers.
    let probe_after_hang = OutOfProcessWorkerProbe::new(watchdog)
        .with_worker_binary(worker_bin())
        .with_extra_args(["--probe-simulate-hang-ms", "15000"]);
    let mut reloaded =
        PluginScanner::with_probe(hang_config, probe_after_hang).expect("reload hang scanner");
    let report_cached = reloaded.scan().expect("cached scan after hang");
    assert_eq!(report_cached.probed_count, 0);
    assert_eq!(report_cached.cache_hits_quarantined, 1);
    assert_eq!(reloaded.probe().spawn_count(), 0);
}

#[test]
fn verified_cache_hits_skip_probes_and_incremental_edits_trigger_reprobe() {
    let dir = TempTestDir::new("cache-incremental");
    let root = dir.path().join("clap_root");
    let nested = root.join("vendor").join("sub");
    fs::create_dir_all(&nested).expect("create nested dir");

    let synth_path = root.join("AlphaSynth.clap");
    let fx_path = nested.join("BetaDelay.clap");
    let bundle_path = root.join("GammaBundle.clap");
    let ignored_file = root.join("readme.txt");

    fs::write(&synth_path, b"alpha-v1").expect("write synth");
    fs::write(&fx_path, b"beta-v1").expect("write fx");
    fs::create_dir_all(bundle_path.join("Contents").join("MacOS")).expect("create macos bundle");
    fs::write(
        bundle_path
            .join("Contents")
            .join("MacOS")
            .join("GammaBundle"),
        b"gamma-macho-v1",
    )
    .expect("write bundle binary");
    fs::write(&ignored_file, b"ignored").expect("write ignored");

    // Verify deterministic recursive discovery skips non-.clap files and treats .clap bundle as one unit.
    let discovered = discover_clap_candidates(&[root.clone(), root.clone()]);
    assert_eq!(discovered.len(), 3);
    assert!(discovered.contains(&synth_path));
    assert!(discovered.contains(&fx_path));
    assert!(discovered.contains(&bundle_path));

    let make_desc = |id: u64, stable: &str, name: &str, path: &Path| {
        let mut d = make_mock_descriptor(id, stable, PluginFormat::Clap, 0);
        d.name = name.to_owned();
        d.path = path.to_path_buf();
        d
    };

    let cache_path = dir.path().join("verified.cache");
    let config = ScannerConfig::only_paths(vec![root]).with_cache_path(&cache_path);

    let mut mock1 = CountingMockProbe::new();
    mock1.set_verified(
        synth_path.clone(),
        make_desc(1, "com.purloom.alpha", "Alpha Synth", &synth_path),
    );
    mock1.set_verified(
        fx_path.clone(),
        make_desc(2, "com.purloom.beta", "Beta Delay", &fx_path),
    );
    mock1.set_verified(
        bundle_path.clone(),
        make_desc(3, "com.purloom.gamma", "Gamma Bundle", &bundle_path),
    );

    let mut scanner1 = PluginScanner::with_probe(config.clone(), mock1).expect("init scanner 1");
    let rep1 = scanner1.scan().expect("scan 1");
    assert_eq!(rep1.discovered_candidates, 3);
    assert_eq!(rep1.verified.len(), 3);
    assert_eq!(rep1.quarantined.len(), 0);
    assert_eq!(rep1.probed_count, 3);
    assert_eq!(rep1.cache_hits_verified, 0);
    assert_eq!(scanner1.probe().probe_calls.len(), 3);

    // Scan 2 from fresh scanner loaded from persisted cache: 0 probes, 3 cache hits!
    let mock2 = CountingMockProbe::new();
    let mut scanner2 = PluginScanner::with_probe(config.clone(), mock2).expect("init scanner 2");
    let rep2 = scanner2.scan().expect("scan 2");
    assert_eq!(rep2.discovered_candidates, 3);
    assert_eq!(rep2.verified.len(), 3);
    assert_eq!(rep2.probed_count, 0);
    assert_eq!(rep2.cache_hits_verified, 3);
    assert!(scanner2.probe().probe_calls.is_empty());
    assert_eq!(rep2.verified, rep1.verified);

    // Modify only BetaDelay.clap and verify incremental rescan probes ONLY BetaDelay.clap.
    let fp_before = fingerprint_clap_candidate(&fx_path).expect("fp before");
    fs::write(&fx_path, b"beta-v2-updated-payload").expect("modify fx");
    let fp_after = fingerprint_clap_candidate(&fx_path).expect("fp after");
    assert_ne!(fp_before.blake3_hex, fp_after.blake3_hex);

    let mut mock3 = CountingMockProbe::new();
    let mut updated_beta = make_desc(2, "com.purloom.beta", "Beta Delay 2", &fx_path);
    updated_beta.version = "2.0.0".to_owned();
    mock3.set_verified(fx_path.clone(), updated_beta.clone());

    let mut scanner3 = PluginScanner::with_probe(config, mock3).expect("init scanner 3");
    let rep3 = scanner3.scan().expect("scan 3");
    assert_eq!(rep3.discovered_candidates, 3);
    assert_eq!(rep3.probed_count, 1);
    assert_eq!(rep3.cache_hits_verified, 2);
    assert_eq!(scanner3.probe().probe_calls, vec![fx_path]);
    assert!(rep3.verified.contains(&updated_beta));

    // Verify BLAKE3 integrity checksum detects cache corruption on disk.
    let mut raw = fs::read(&cache_path).expect("read cache bytes");
    let last = raw.len() - 1;
    raw[last] ^= 0xFF;
    fs::write(&cache_path, &raw).expect("corrupt cache file");
    let err = PluginScanCache::load(&cache_path).expect_err("corrupt cache must fail load");
    assert!(matches!(err, ScanError::CorruptCache(_)));
}

#[test]
fn default_clap_search_paths_and_honest_vst3_unimplemented_status() {
    // Verify per-OS standard CLAP discovery directories.
    let win = default_clap_search_paths_for_target(
        "windows",
        Some(r"C:\Program Files\Common Files"),
        Some(r"C:\Users\Alice\AppData\Local"),
        None,
    );
    assert_eq!(
        win,
        vec![
            PathBuf::from(r"C:\Program Files\Common Files").join("CLAP"),
            PathBuf::from(r"C:\Users\Alice\AppData\Local")
                .join("Programs")
                .join("Common")
                .join("CLAP"),
        ]
    );

    let mac = default_clap_search_paths_for_target("macos", None, None, Some("/Users/alice"));
    assert_eq!(
        mac,
        vec![
            PathBuf::from("/Library/Audio/Plug-Ins/CLAP"),
            PathBuf::from("/Users/alice/Library/Audio/Plug-Ins/CLAP"),
        ]
    );

    let linux = default_clap_search_paths_for_target("linux", None, None, Some("/home/alice"));
    assert_eq!(
        linux,
        vec![
            PathBuf::from("/usr/lib/clap"),
            PathBuf::from("/home/alice/.clap"),
        ]
    );

    let active_paths = default_clap_search_paths();
    assert!(!active_paths.is_empty());
    assert!(active_paths.iter().all(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("clap") || n.eq_ignore_ascii_case(".clap"))
    }));

    // Verify dual-format support: both CLAP and VST3 are supported out-of-process.
    let clap_status = plugin_format_status(PluginFormat::Clap);
    assert!(clap_status.is_supported());
    assert!(!clap_status.is_unimplemented_stub());
    assert!(matches!(
        clap_status,
        PluginFormatStatus::Supported {
            out_of_process: true,
            ..
        }
    ));

    let vst3_status = plugin_format_status(PluginFormat::Vst3);
    assert!(vst3_status.is_supported());
    assert!(!vst3_status.is_unimplemented_stub());
    assert!(matches!(
        vst3_status,
        PluginFormatStatus::Supported {
            out_of_process: true,
            ..
        }
    ));

    // Also verify ScanReport surfaces both CLAP and VST3 statuses alongside scan results.
    let dir = TempTestDir::new("format-status");
    let config = ScannerConfig::only_paths(vec![dir.path().to_path_buf()]);
    let mut scanner =
        PluginScanner::with_probe(config, CountingMockProbe::new()).expect("init empty scanner");
    let report = scanner.scan().expect("scan empty dir");
    assert_eq!(report.format_status(PluginFormat::Clap), Some(&clap_status));
    assert_eq!(report.format_status(PluginFormat::Vst3), Some(&vst3_status));
}

#[test]
fn walker_handles_directory_cycles_and_wire_decoder_ignores_plugin_stdout_noise() {
    let dir = TempTestDir::new("symlink-loop");
    let root = dir.path().join("root");
    let sub = root.join("sub");
    fs::create_dir_all(&sub).expect("create sub");

    let plugin = sub.join("CycleSafe.clap");
    fs::write(&plugin, b"cycle-safe-clap").expect("write plugin");

    let loop_link = sub.join("loop_back");
    #[cfg(windows)]
    {
        let _ = Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &loop_link.to_string_lossy(),
                &root.to_string_lossy(),
            ])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    #[cfg(unix)]
    {
        let _ = std::os::unix::fs::symlink(&root, &loop_link);
    }

    let discovered = discover_clap_candidates(&[root]);
    #[cfg(windows)]
    let _ = fs::remove_dir(&loop_link);
    #[cfg(unix)]
    let _ = fs::remove_file(&loop_link);
    assert_eq!(discovered, vec![plugin.clone()]);

    // Verify wire framing tolerates stray stdout text emitted by noisy third-party plugins.
    let mut desc = make_mock_descriptor(7, "com.purloom.noisy", PluginFormat::Clap, 64);
    desc.path = plugin;
    let outcome = ProbeOutcome::Verified(vec![desc]);
    let mut noisy_stdout = b"[plugin debug] hello from DllMain\n".to_vec();
    noisy_stdout.extend_from_slice(&purloom_plugin_host::scanner::encode_probe_wire_output(
        &outcome,
    ));
    let decoded = purloom_plugin_host::scanner::decode_probe_wire_output(&noisy_stdout)
        .expect("decode noisy wire output");
    assert_eq!(decoded, outcome);
}
