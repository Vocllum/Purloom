mod common;

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::sync::Arc;

use common::{sine, Encoding, TestDirectory, WavBuilder};
use purloom_audio_io::{
    AssetFailure, AssetIntegrity, AssetStore, ContentDigest, IndexStatus, SidecarError,
    SidecarIntegrity, SidecarKind, SidecarVault, WriteHook, WriteStep,
};
use purloom_core::{Asset, AssetId};

const RATE: u32 = 48_000;

struct FaultHook {
    fail_on_call: usize,
    target_step: WriteStep,
    seen: usize,
}

impl FaultHook {
    fn fail_on(step: WriteStep, call_index: usize) -> Self {
        Self {
            fail_on_call: call_index,
            target_step: step,
            seen: 0,
        }
    }
}

impl WriteHook for FaultHook {
    fn before(&mut self, step: WriteStep, _staged: Option<&mut File>) -> io::Result<()> {
        if step == self.target_step {
            let current = self.seen;
            self.seen += 1;
            if current == self.fail_on_call {
                return Err(io::Error::other(format!(
                    "injected fault at {step:?} #{current}"
                )));
            }
        }
        Ok(())
    }
}

#[test]
fn sidecar_vault_deduplicates_shards_and_tracks_provenance_and_release() {
    let dir = TestDirectory::new();
    let mut vault = SidecarVault::open(dir.path()).unwrap();

    let payload = b"purloom-sidecar-blob-payload";
    let first = vault
        .put_bytes(SidecarKind::PluginOpaque, Some("device-1"), payload)
        .unwrap();
    assert!(!first.deduplicated);
    assert_eq!(first.ref_count, 1);
    assert_eq!(first.byte_len, payload.len() as u64);
    assert!(first
        .rel_path
        .starts_with(&format!("blobs/{}/", first.digest.shard())));
    assert!(vault.blob_path(&first.digest).is_file());

    let second = vault
        .put_bytes(SidecarKind::PluginOpaque, Some("device-2"), payload)
        .unwrap();
    assert!(second.deduplicated);
    assert_eq!(second.digest, first.digest);
    assert_eq!(second.ref_count, 2);

    // Reopen from disk and confirm index + provenance survived atomically.
    drop(vault);
    let mut reopened = SidecarVault::open(dir.path()).unwrap();
    let record = reopened.records().get(&first.digest).unwrap();
    assert_eq!(record.ref_count, 2);
    assert_eq!(record.kind, SidecarKind::PluginOpaque);
    assert!(record.provenance.contains("device-1"));
    assert!(record.provenance.contains("device-2"));
    assert_eq!(reopened.get_bytes(&first.digest).unwrap(), payload);

    assert_eq!(
        reopened
            .release(&first.digest, Some("device-1"), true)
            .unwrap(),
        1
    );
    assert!(reopened.blob_path(&first.digest).is_file());

    // Release to 0 without pruning keeps blob & record.
    assert_eq!(
        reopened
            .release(&first.digest, Some("device-2"), false)
            .unwrap(),
        0
    );
    assert!(reopened.blob_path(&first.digest).is_file());
    assert_eq!(reopened.get_bytes(&first.digest).unwrap(), payload);

    // Re-add then release with prune_unreferenced = true removes both record and blob.
    let re_put = reopened
        .put_bytes(SidecarKind::PluginOpaque, Some("device-3"), payload)
        .unwrap();
    assert!(re_put.deduplicated);
    assert_eq!(re_put.ref_count, 1);
    assert_eq!(
        reopened
            .release(&first.digest, Some("device-3"), true)
            .unwrap(),
        0
    );
    assert!(!reopened.blob_path(&first.digest).exists());
    assert!(matches!(
        reopened.get_bytes(&first.digest),
        Err(SidecarError::NotFound(_))
    ));
}

#[test]
fn sidecar_vault_put_file_streams_and_deduplicates() {
    let dir = TestDirectory::new();
    let vault_dir = dir.path().join("vault");
    let src_path = dir.path().join("source.bin");
    let content = vec![0x5a_u8; 192 * 1024];
    fs::write(&src_path, &content).unwrap();

    let mut vault = SidecarVault::open(&vault_dir).unwrap();
    let first = vault
        .put_file(SidecarKind::WaveformPyramid, Some("asset-7"), &src_path)
        .unwrap();
    assert!(!first.deduplicated);
    assert_eq!(first.byte_len, content.len() as u64);
    assert_eq!(vault.get_bytes(&first.digest).unwrap(), content);

    let second = vault
        .put_file(SidecarKind::WaveformPyramid, Some("asset-8"), &src_path)
        .unwrap();
    assert!(second.deduplicated);
    assert_eq!(second.digest, first.digest);
    assert_eq!(second.ref_count, 2);
}

#[test]
fn sidecar_vault_fault_injection_across_all_write_steps_preserves_durability() {
    let dir = TestDirectory::new();
    let mut vault = SidecarVault::open(dir.path()).unwrap();

    let baseline = b"baseline-committed-blob";
    let base_out = vault
        .put_bytes(SidecarKind::WarpMap, Some("clip-base"), baseline)
        .unwrap();

    // 1) Blob write faults at every WriteStep before TargetRename (call_index = 0 hits blob write).
    for (idx, step) in [
        WriteStep::StageCreate,
        WriteStep::StageWrite,
        WriteStep::StageSync,
        WriteStep::TargetRename,
    ]
    .into_iter()
    .enumerate()
    {
        let payload = format!("uncommitted-blob-{idx}");
        let mut hook = FaultHook::fail_on(step, 0);
        let err = vault
            .put_bytes_with_hook(
                SidecarKind::MediaBlob,
                Some("fail"),
                payload.as_bytes(),
                &mut hook,
            )
            .unwrap_err();
        assert!(matches!(err, SidecarError::Io(_)));
        let digest = ContentDigest::from_bytes(payload.as_bytes());
        assert!(!vault.blob_path(&digest).exists());
        assert!(!vault.records().contains_key(&digest));
    }

    // 2) Index write faults across all 5 WriteSteps (using deduplicated put so step 0 hits sidecar.idx).
    for step in [
        WriteStep::StageCreate,
        WriteStep::StageWrite,
        WriteStep::StageSync,
        WriteStep::TargetRename,
        WriteStep::DirSync,
    ] {
        let mut hook = FaultHook::fail_on(step, 0);
        let err = vault
            .put_bytes_with_hook(
                SidecarKind::WarpMap,
                Some("should-rollback"),
                baseline,
                &mut hook,
            )
            .unwrap_err();
        assert!(matches!(err, SidecarError::Io(_)));
        // In-memory state stays untouched on index write failure.
        assert_eq!(vault.records().get(&base_out.digest).unwrap().ref_count, 1);
        assert!(!vault
            .records()
            .get(&base_out.digest)
            .unwrap()
            .provenance
            .contains("should-rollback"));
    }

    // Note: DirSync fails *after* TargetRename succeeded, so re-opening confirms on-disk index is still valid.
    let reopened = SidecarVault::open(dir.path()).unwrap();
    assert_eq!(reopened.get_bytes(&base_out.digest).unwrap(), baseline);
    assert!(reopened.probe().orphan_temps.is_empty());
}

#[test]
fn sidecar_vault_detects_truncation_corruption_missing_and_symlink_tampering() {
    let dir = TestDirectory::new();
    let mut vault = SidecarVault::open(dir.path()).unwrap();

    let b1 = vault
        .put_bytes(SidecarKind::MediaBlob, Some("b1"), b"1234567890")
        .unwrap();
    let b2 = vault
        .put_bytes(SidecarKind::MediaBlob, Some("b2"), b"abcdefghij")
        .unwrap();
    let b3 = vault
        .put_bytes(SidecarKind::MediaBlob, Some("b3"), b"klmnopqrst")
        .unwrap();
    let b4 = vault
        .put_bytes(SidecarKind::MediaBlob, Some("b4"), b"uvwxyz0123")
        .unwrap();

    // Truncate b1.
    fs::write(vault.blob_path(&b1.digest), b"1234").unwrap();
    // Same-length bit flip in b2.
    fs::write(vault.blob_path(&b2.digest), b"Xbcdefghij").unwrap();
    // Extra byte appended to b3.
    let mut file = OpenOptions::new()
        .append(true)
        .open(vault.blob_path(&b3.digest))
        .unwrap();
    file.write_all(b"!").unwrap();
    drop(file);
    // Delete b4.
    fs::remove_file(vault.blob_path(&b4.digest)).unwrap();

    let report = vault.probe();
    assert_eq!(report.index_status, IndexStatus::Ok);
    assert_eq!(
        report.entries.get(&b1.digest),
        Some(&SidecarIntegrity::Truncated {
            expected: 10,
            actual: 4,
        })
    );
    assert!(matches!(
        report.entries.get(&b2.digest),
        Some(SidecarIntegrity::HashMismatch { .. })
    ));
    assert_eq!(
        report.entries.get(&b3.digest),
        Some(&SidecarIntegrity::SizeMismatch {
            expected: 10,
            actual: 11,
        })
    );
    assert_eq!(
        report.entries.get(&b4.digest),
        Some(&SidecarIntegrity::Missing)
    );

    assert!(matches!(
        vault.get_bytes(&b1.digest),
        Err(SidecarError::IntegrityFailure {
            detail: SidecarIntegrity::Truncated { .. },
            ..
        })
    ));
    assert!(matches!(
        vault.get_bytes(&b2.digest),
        Err(SidecarError::IntegrityFailure {
            detail: SidecarIntegrity::HashMismatch { .. },
            ..
        })
    ));
    assert!(matches!(
        vault.get_bytes(&b3.digest),
        Err(SidecarError::IntegrityFailure {
            detail: SidecarIntegrity::SizeMismatch { .. },
            ..
        })
    ));
    assert!(matches!(
        vault.get_bytes(&b4.digest),
        Err(SidecarError::NotFound(_))
    ));

    // Corrupt sidecar.idx: probe reports Corrupt and open refuses rather than overwriting.
    let idx_path = dir.path().join("sidecar.idx");
    let mut raw_idx = fs::read(&idx_path).unwrap();
    raw_idx[0] = b'X';
    fs::write(&idx_path, &raw_idx).unwrap();
    assert!(matches!(
        vault.probe().index_status,
        IndexStatus::Corrupt(_)
    ));
    assert!(matches!(
        SidecarVault::open(dir.path()),
        Err(SidecarError::CorruptIndex(_))
    ));
}

#[cfg(unix)]
#[test]
fn sidecar_vault_rejects_symlink_to_dev_zero_without_hanging() {
    use std::os::unix::fs::symlink;

    let dir = TestDirectory::new();
    let mut vault = SidecarVault::open(dir.path()).unwrap();
    let out = vault
        .put_bytes(SidecarKind::MediaBlob, None, b"real-data")
        .unwrap();
    let blob_path = vault.blob_path(&out.digest);
    fs::remove_file(&blob_path).unwrap();
    symlink("/dev/zero", &blob_path).unwrap();

    let vault_dir = dir.path().to_path_buf();
    let digest = out.digest;
    common::within_ten_seconds("probing symlinked blob", move || {
        let vault = SidecarVault::open(&vault_dir).unwrap();
        let report = vault.probe();
        assert!(matches!(
            report.entries.get(&digest),
            Some(SidecarIntegrity::Unreadable(_))
        ));
        assert!(matches!(
            vault.get_bytes(&digest),
            Err(SidecarError::IntegrityFailure {
                detail: SidecarIntegrity::Unreadable(_),
                ..
            })
        ));
    });
}

#[test]
fn sidecar_vault_orphan_cleanup_and_rebuild_index_recover_after_disaster() {
    let dir = TestDirectory::new();
    let mut vault = SidecarVault::open(dir.path()).unwrap();
    let a = vault
        .put_bytes(SidecarKind::MediaBlob, Some("a"), b"valid-alpha")
        .unwrap();
    let b = vault
        .put_bytes(SidecarKind::WarpMap, Some("b"), b"valid-beta")
        .unwrap();

    // Plant orphan .s2tmp files plus foreign .partial / user files.
    let root_tmp = dir.path().join(".sidecar.idx.1-1-1.s2tmp");
    let shard_dir = dir.path().join("blobs").join(a.digest.shard());
    let shard_tmp = shard_dir.join(".partial.2-2-2.s2tmp");
    let foreign_partial = dir.path().join(".import-1-1.partial");
    let user_note = dir.path().join("notes.txt");
    fs::write(&root_tmp, b"stale").unwrap();
    fs::write(&shard_tmp, b"stale").unwrap();
    fs::write(&foreign_partial, b"foreign-partial").unwrap();
    fs::write(&user_note, b"keep-user-file").unwrap();

    let report = vault.probe();
    assert_eq!(report.orphan_temps.len(), 2);

    let removed = vault.cleanup_orphan_temps().unwrap();
    assert_eq!(removed.len(), 2);
    assert!(!root_tmp.exists());
    assert!(!shard_tmp.exists());
    assert!(foreign_partial.exists());
    assert!(user_note.exists());

    // Delete sidecar.idx and plant one corrupt blob file; rebuild_index_from_blobs recovers valid blobs.
    fs::remove_file(dir.path().join("sidecar.idx")).unwrap();
    let bogus_digest = ContentDigest::from_bytes(b"corrupt-content");
    let bogus_dir = dir.path().join("blobs").join(bogus_digest.shard());
    fs::create_dir_all(&bogus_dir).unwrap();
    let bogus_path = bogus_dir.join(format!("{}.bin", bogus_digest.to_hex()));
    fs::write(&bogus_path, b"not-matching-its-filename-digest").unwrap();

    drop(vault);
    let mut recovered = SidecarVault::open(dir.path()).unwrap();
    assert_eq!(recovered.records().len(), 0);
    let rebuild = recovered.rebuild_index_from_blobs().unwrap();
    assert_eq!(rebuild.recovered_blobs, 2);
    assert_eq!(rebuild.corrupt_blobs.len(), 1);
    assert_eq!(
        rebuild.total_bytes,
        (b"valid-alpha".len() + b"valid-beta".len()) as u64
    );

    drop(recovered);
    let reopened = SidecarVault::open(dir.path()).unwrap();
    assert_eq!(reopened.records().len(), 2);
    assert_eq!(reopened.get_bytes(&a.digest).unwrap(), b"valid-alpha");
    assert_eq!(reopened.get_bytes(&b.digest).unwrap(), b"valid-beta");
}

#[test]
fn asset_store_probe_assets_is_nondestructive_and_classifies_all_states() {
    let dir = TestDirectory::new();
    let wav_ok = WavBuilder::new(1, RATE, Encoding::Float32).build(&sine(480, 1, RATE, 440.0, 0.5));
    let wav_other =
        WavBuilder::new(2, RATE, Encoding::Float32).build(&sine(240, 2, RATE, 440.0, 0.5));

    fs::write(dir.path().join("ok.wav"), &wav_ok).unwrap();
    fs::write(dir.path().join("bad-hash.wav"), &wav_ok).unwrap();
    fs::write(dir.path().join("bad-header.wav"), &wav_other).unwrap();

    let ok_hash = blake3::hash(&wav_ok).to_hex().to_string();
    let other_hash = blake3::hash(&wav_other).to_hex().to_string();

    let a_ok = Asset {
        id: AssetId(1),
        rel_path: "ok.wav".to_owned(),
        content_hash: ok_hash.clone(),
        channels: 1,
        sample_rate: RATE,
        frames: 480,
    };
    let a_hash = Asset {
        id: AssetId(2),
        rel_path: "bad-hash.wav".to_owned(),
        content_hash: "0".repeat(64),
        channels: 1,
        sample_rate: RATE,
        frames: 480,
    };
    let a_header = Asset {
        id: AssetId(3),
        rel_path: "bad-header.wav".to_owned(),
        content_hash: other_hash,
        channels: 1, // file has 2 channels
        sample_rate: RATE,
        frames: 240,
    };
    let a_missing = Asset {
        id: AssetId(4),
        rel_path: "missing.wav".to_owned(),
        content_hash: "f".repeat(64),
        channels: 1,
        sample_rate: RATE,
        frames: 480,
    };
    let a_traversal = Asset {
        id: AssetId(5),
        rel_path: "../escape.wav".to_owned(),
        content_hash: ok_hash,
        channels: 1,
        sample_rate: RATE,
        frames: 480,
    };

    let mut store = AssetStore::new(dir.path().to_path_buf(), 1 << 24);
    let cached: Arc<_> = store.ensure(&a_ok, RATE).unwrap();
    let resident_before = store.resident_bytes();
    assert_eq!(
        store.ensure(&a_missing, RATE).unwrap_err(),
        AssetFailure::Missing
    );

    let report = store.probe_assets([&a_ok, &a_hash, &a_header, &a_missing, &a_traversal]);
    assert_eq!(
        report.results.get(&AssetId(1)),
        Some(&AssetIntegrity::Ok {
            bytes: wav_ok.len() as u64,
        })
    );
    assert!(matches!(
        report.results.get(&AssetId(2)),
        Some(AssetIntegrity::HashMismatch { .. })
    ));
    assert_eq!(
        report.results.get(&AssetId(3)),
        Some(&AssetIntegrity::HeaderMismatch)
    );
    assert_eq!(
        report.results.get(&AssetId(4)),
        Some(&AssetIntegrity::Missing)
    );
    assert!(matches!(
        report.results.get(&AssetId(5)),
        Some(AssetIntegrity::Unreadable(_))
    ));

    // Confirm probe_assets did not disturb resident cache or failure records.
    assert_eq!(store.resident_bytes(), resident_before);
    assert!(Arc::ptr_eq(&cached, &store.get(&a_ok, RATE).unwrap()));
    assert_eq!(
        store.get(&a_missing, RATE).unwrap_err(),
        AssetFailure::Missing
    );
}

#[test]
fn sidecar_vault_rebuild_index_recovers_when_index_is_corrupted_on_disk() {
    let dir = TestDirectory::new();
    let mut vault = SidecarVault::open(dir.path()).unwrap();
    let alpha = vault
        .put_bytes(
            SidecarKind::MediaBlob,
            Some("alpha"),
            b"recovered-alpha-data",
        )
        .unwrap();
    let beta = vault
        .put_bytes(SidecarKind::WarpMap, Some("beta"), b"recovered-beta-data")
        .unwrap();
    drop(vault);

    // Plant one corrupt blob and truncate sidecar.idx so SidecarVault::open fails.
    let corrupt_digest = ContentDigest::from_bytes(b"expected-blob");
    let corrupt_dir = dir.path().join("blobs").join(corrupt_digest.shard());
    fs::create_dir_all(&corrupt_dir).unwrap();
    fs::write(
        corrupt_dir.join(format!("{}.bin", corrupt_digest.to_hex())),
        b"tampered-bytes",
    )
    .unwrap();

    let idx_path = dir.path().join("sidecar.idx");
    fs::write(&idx_path, b"bad").unwrap();
    assert!(matches!(
        SidecarVault::open(dir.path()),
        Err(SidecarError::CorruptIndex(_))
    ));

    // SidecarVault::rebuild_index recovers directly without deleting sidecar.idx first.
    let (rebuilt, report) = SidecarVault::rebuild_index(dir.path()).unwrap();
    assert_eq!(report.recovered_blobs, 2);
    assert_eq!(report.corrupt_blobs.len(), 1);
    assert_eq!(
        report.total_bytes,
        (b"recovered-alpha-data".len() + b"recovered-beta-data".len()) as u64
    );
    assert_eq!(rebuilt.records().len(), 2);
    assert_eq!(
        rebuilt.get_bytes(&alpha.digest).unwrap(),
        b"recovered-alpha-data"
    );
    assert_eq!(
        rebuilt.get_bytes(&beta.digest).unwrap(),
        b"recovered-beta-data"
    );
    assert_eq!(rebuilt.probe().index_status, IndexStatus::Ok);
    drop(rebuilt);

    // Fresh open succeeds cleanly after rebuild_index.
    let reopened = SidecarVault::open(dir.path()).unwrap();
    assert_eq!(reopened.records().len(), 2);
    assert_eq!(
        reopened.get_bytes(&alpha.digest).unwrap(),
        b"recovered-alpha-data"
    );
}
