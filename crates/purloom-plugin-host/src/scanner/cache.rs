use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::types::{sort_descriptors, PluginDescriptor};

use super::codec::{
    decode_descriptor, decode_fingerprint, decode_quarantine_reason, encode_descriptor,
    encode_fingerprint, encode_quarantine_reason, encode_string, ByteCursor, CACHE_CHECKSUM_LEN,
    CACHE_HEADER_LEN, CACHE_MAGIC, CACHE_TAG_QUARANTINED, CACHE_TAG_VERIFIED, CACHE_VERSION,
    MAX_CACHE_PAYLOAD_BYTES,
};
use super::{FileFingerprint, PluginScanRecord, QuarantineReason, QuarantinedPlugin, ScanError};

static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CacheEntry {
    Verified(PluginScanRecord),
    Quarantined {
        path: PathBuf,
        blake3_hex: String,
        size_bytes: u64,
        mtime_unix_secs: u64,
        mtime_subsec_nanos: u32,
        reason: QuarantineReason,
        quarantined_at_unix_s: u64,
    },
}

impl CacheEntry {
    #[must_use]
    pub fn path(&self) -> &Path {
        match self {
            Self::Verified(rec) => &rec.path,
            Self::Quarantined { path, .. } => path,
        }
    }

    #[must_use]
    pub fn matches_fingerprint(&self, fp: &FileFingerprint) -> bool {
        match self {
            Self::Verified(rec) => &rec.fingerprint == fp,
            Self::Quarantined {
                blake3_hex,
                size_bytes,
                mtime_unix_secs,
                mtime_subsec_nanos,
                ..
            } => {
                blake3_hex == &fp.blake3_hex
                    && *size_bytes == fp.size_bytes
                    && *mtime_unix_secs == fp.mtime_unix_secs
                    && *mtime_subsec_nanos == fp.mtime_subsec_nanos
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PluginScanCache {
    entries: BTreeMap<PathBuf, CacheEntry>,
}

impl PluginScanCache {
    #[must_use]
    pub fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
        }
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[must_use]
    pub fn entries(&self) -> &BTreeMap<PathBuf, CacheEntry> {
        &self.entries
    }

    #[must_use]
    pub fn get(&self, path: &Path) -> Option<&CacheEntry> {
        self.entries.get(path)
    }

    pub fn insert(&mut self, entry: CacheEntry) {
        self.entries.insert(entry.path().to_path_buf(), entry);
    }

    pub fn remove(&mut self, path: &Path) -> Option<CacheEntry> {
        self.entries.remove(path)
    }

    pub fn unquarantine(&mut self, path: &Path) -> bool {
        if matches!(self.entries.get(path), Some(CacheEntry::Quarantined { .. })) {
            self.entries.remove(path);
            return true;
        }
        if let Ok(target_canon) = fs::canonicalize(path) {
            let matching_key = self
                .entries
                .iter()
                .find(|(k, v)| {
                    matches!(v, CacheEntry::Quarantined { .. })
                        && fs::canonicalize(k).is_ok_and(|c| c == target_canon)
                })
                .map(|(k, _)| k.clone());
            if let Some(key) = matching_key {
                self.entries.remove(&key);
                return true;
            }
        }
        false
    }

    #[must_use]
    pub fn verified_descriptors(&self) -> Vec<PluginDescriptor> {
        let mut out = Vec::new();
        for entry in self.entries.values() {
            if let CacheEntry::Verified(record) = entry {
                out.extend(record.descriptors.iter().cloned());
            }
        }
        sort_descriptors(&mut out);
        out
    }

    #[must_use]
    pub fn quarantined_plugins(&self) -> Vec<QuarantinedPlugin> {
        let mut out = Vec::new();
        for entry in self.entries.values() {
            if let CacheEntry::Quarantined {
                path,
                blake3_hex,
                reason,
                quarantined_at_unix_s,
                ..
            } = entry
            {
                out.push(QuarantinedPlugin {
                    path: path.clone(),
                    blake3_hex: blake3_hex.clone(),
                    reason: reason.clone(),
                    quarantined_at_unix_s: *quarantined_at_unix_s,
                });
            }
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        out
    }

    pub fn load(path: &Path) -> Result<Self, ScanError> {
        let bytes = fs::read(path).map_err(|source| ScanError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Self::decode_bytes(&bytes)
    }

    pub fn load_or_default(path: &Path) -> Result<Self, ScanError> {
        match fs::read(path) {
            Ok(bytes) => Self::decode_bytes(&bytes),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Self::new()),
            Err(source) => Err(ScanError::Io {
                path: path.to_path_buf(),
                source,
            }),
        }
    }

    pub fn save_atomic(&self, path: &Path) -> Result<(), ScanError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|source| ScanError::Io {
                    path: parent.to_path_buf(),
                    source,
                })?;
            }
        }
        let encoded = self.encode_bytes()?;
        let seq = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("plugin-scan-cache");
        let tmp_name = format!(".{file_name}.{pid}.{seq}.tmp");
        let tmp_path = match path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent.join(tmp_name),
            _ => PathBuf::from(tmp_name),
        };

        let write_result = (|| -> io::Result<()> {
            let mut file = File::create(&tmp_path)?;
            file.write_all(&encoded)?;
            file.sync_all()?;
            Ok(())
        })();

        if let Err(source) = write_result {
            let _ = fs::remove_file(&tmp_path);
            return Err(ScanError::Io {
                path: tmp_path,
                source,
            });
        }

        if let Err(source) = fs::rename(&tmp_path, path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(ScanError::Io {
                path: path.to_path_buf(),
                source,
            });
        }

        Ok(())
    }

    pub fn encode_bytes(&self) -> Result<Vec<u8>, ScanError> {
        let mut payload = Vec::new();
        let count = u32::try_from(self.entries.len())
            .map_err(|_| ScanError::CorruptCache("too many cache entries".to_owned()))?;
        payload.extend_from_slice(&count.to_le_bytes());

        let mut entry_buf = Vec::new();
        for entry in self.entries.values() {
            entry_buf.clear();
            let tag = match entry {
                CacheEntry::Verified(rec) => {
                    encode_string(&mut entry_buf, &rec.path.to_string_lossy());
                    encode_fingerprint(&mut entry_buf, &rec.fingerprint);
                    entry_buf.extend_from_slice(&rec.scanned_at_unix_s.to_le_bytes());
                    let desc_count = u32::try_from(rec.descriptors.len()).map_err(|_| {
                        ScanError::CorruptCache("too many descriptors in record".to_owned())
                    })?;
                    entry_buf.extend_from_slice(&desc_count.to_le_bytes());
                    for desc in &rec.descriptors {
                        encode_descriptor(&mut entry_buf, desc);
                    }
                    CACHE_TAG_VERIFIED
                }
                CacheEntry::Quarantined {
                    path,
                    blake3_hex,
                    size_bytes,
                    mtime_unix_secs,
                    mtime_subsec_nanos,
                    reason,
                    quarantined_at_unix_s,
                } => {
                    encode_string(&mut entry_buf, &path.to_string_lossy());
                    encode_string(&mut entry_buf, blake3_hex);
                    entry_buf.extend_from_slice(&size_bytes.to_le_bytes());
                    entry_buf.extend_from_slice(&mtime_unix_secs.to_le_bytes());
                    entry_buf.extend_from_slice(&mtime_subsec_nanos.to_le_bytes());
                    entry_buf.extend_from_slice(&quarantined_at_unix_s.to_le_bytes());
                    encode_quarantine_reason(&mut entry_buf, reason);
                    CACHE_TAG_QUARANTINED
                }
            };

            let val_len = u32::try_from(entry_buf.len()).map_err(|_| {
                ScanError::CorruptCache("cache entry exceeds u32 length".to_owned())
            })?;
            payload.push(tag);
            payload.extend_from_slice(&val_len.to_le_bytes());
            payload.extend_from_slice(&entry_buf);
        }

        if payload.len() > MAX_CACHE_PAYLOAD_BYTES {
            return Err(ScanError::CorruptCache(format!(
                "cache payload {} exceeds maximum {}",
                payload.len(),
                MAX_CACHE_PAYLOAD_BYTES
            )));
        }
        let payload_len = u32::try_from(payload.len())
            .map_err(|_| ScanError::CorruptCache("cache payload length overflow".to_owned()))?;

        let mut out = Vec::with_capacity(CACHE_HEADER_LEN + payload.len() + CACHE_CHECKSUM_LEN);
        out.extend_from_slice(&CACHE_MAGIC);
        out.extend_from_slice(&CACHE_VERSION.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&payload_len.to_le_bytes());
        out.extend_from_slice(&payload);
        let checksum = blake3::hash(&out);
        out.extend_from_slice(checksum.as_bytes());
        Ok(out)
    }

    pub fn decode_bytes(bytes: &[u8]) -> Result<Self, ScanError> {
        if bytes.len() < CACHE_HEADER_LEN + CACHE_CHECKSUM_LEN {
            return Err(ScanError::CorruptCache(
                "cache file shorter than header and checksum".to_owned(),
            ));
        }
        if bytes[0..8] != CACHE_MAGIC {
            return Err(ScanError::CorruptCache("invalid cache magic".to_owned()));
        }
        let version = u16::from_le_bytes([bytes[8], bytes[9]]);
        if version != CACHE_VERSION {
            return Err(ScanError::CorruptCache(format!(
                "unsupported cache version {version}"
            )));
        }
        let payload_len = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
        if payload_len > MAX_CACHE_PAYLOAD_BYTES {
            return Err(ScanError::CorruptCache(format!(
                "cache payload length {payload_len} exceeds limit"
            )));
        }
        let expected_total = CACHE_HEADER_LEN
            .checked_add(payload_len)
            .and_then(|v| v.checked_add(CACHE_CHECKSUM_LEN))
            .ok_or_else(|| ScanError::CorruptCache("cache size overflow".to_owned()))?;
        if bytes.len() != expected_total {
            return Err(ScanError::CorruptCache(format!(
                "cache file length {} does not match header expectation {}",
                bytes.len(),
                expected_total
            )));
        }
        let body_end = CACHE_HEADER_LEN + payload_len;
        let computed = blake3::hash(&bytes[..body_end]);
        if computed.as_bytes() != &bytes[body_end..expected_total] {
            return Err(ScanError::CorruptCache(
                "cache BLAKE3 integrity checksum mismatch".to_owned(),
            ));
        }

        let mut cursor = ByteCursor::new(&bytes[CACHE_HEADER_LEN..body_end]);
        let entry_count = cursor.read_u32().map_err(ScanError::CorruptCache)? as usize;
        let mut entries = BTreeMap::new();
        for _ in 0..entry_count {
            let tag = cursor.read_u8().map_err(ScanError::CorruptCache)?;
            let val_len = cursor.read_u32().map_err(ScanError::CorruptCache)? as usize;
            let raw_val = cursor
                .read_exact(val_len)
                .map_err(ScanError::CorruptCache)?;
            let mut ec = ByteCursor::new(raw_val);
            let entry = match tag {
                CACHE_TAG_VERIFIED => {
                    let path = PathBuf::from(ec.read_string().map_err(ScanError::CorruptCache)?);
                    let fingerprint =
                        decode_fingerprint(&mut ec).map_err(ScanError::CorruptCache)?;
                    let scanned_at_unix_s = ec.read_u64().map_err(ScanError::CorruptCache)?;
                    let desc_count = ec.read_u32().map_err(ScanError::CorruptCache)? as usize;
                    let mut descriptors = Vec::with_capacity(desc_count.min(256));
                    for _ in 0..desc_count {
                        descriptors
                            .push(decode_descriptor(&mut ec).map_err(ScanError::CorruptCache)?);
                    }
                    if ec.remaining() != 0 {
                        return Err(ScanError::CorruptCache(
                            "trailing bytes in verified cache entry".to_owned(),
                        ));
                    }
                    CacheEntry::Verified(PluginScanRecord {
                        path,
                        fingerprint,
                        descriptors,
                        scanned_at_unix_s,
                    })
                }
                CACHE_TAG_QUARANTINED => {
                    let path = PathBuf::from(ec.read_string().map_err(ScanError::CorruptCache)?);
                    let blake3_hex = ec.read_string().map_err(ScanError::CorruptCache)?;
                    let size_bytes = ec.read_u64().map_err(ScanError::CorruptCache)?;
                    let mtime_unix_secs = ec.read_u64().map_err(ScanError::CorruptCache)?;
                    let mtime_subsec_nanos = ec.read_u32().map_err(ScanError::CorruptCache)?;
                    let quarantined_at_unix_s = ec.read_u64().map_err(ScanError::CorruptCache)?;
                    let reason =
                        decode_quarantine_reason(&mut ec).map_err(ScanError::CorruptCache)?;
                    if ec.remaining() != 0 {
                        return Err(ScanError::CorruptCache(
                            "trailing bytes in quarantined cache entry".to_owned(),
                        ));
                    }
                    CacheEntry::Quarantined {
                        path,
                        blake3_hex,
                        size_bytes,
                        mtime_unix_secs,
                        mtime_subsec_nanos,
                        reason,
                        quarantined_at_unix_s,
                    }
                }
                other => {
                    return Err(ScanError::CorruptCache(format!(
                        "unknown cache entry tag {other}"
                    )));
                }
            };
            entries.insert(entry.path().to_path_buf(), entry);
        }

        if cursor.remaining() != 0 {
            return Err(ScanError::CorruptCache(
                "trailing bytes after cache entries".to_owned(),
            ));
        }

        Ok(Self { entries })
    }
}
