use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};

use crate::durability::{
    atomic_write_bytes, atomic_write_bytes_with, atomic_write_stream_with,
    hash_regular_file_bounded, is_regular_non_symlink, NoopWriteHook, WriteHook, TEMP_SUFFIX,
};

const INDEX_MAGIC: &[u8; 8] = b"PLMSIDX\0";
const INDEX_VERSION: u32 = 1;
const INDEX_HEADER_BYTES: usize = 8 + 4 + 8 + 32;
const MAX_INDEX_BYTES: u64 = 32 * 1024 * 1024;
const MAX_SIDECAR_ENTRIES: usize = 1_000_000;
const MAX_BLOB_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_PROVENANCE_TAGS: usize = 10_000;
const MAX_PROVENANCE_BYTES: usize = 4_096;
const INDEX_FILE_NAME: &str = "sidecar.idx";
const BLOBS_DIR_NAME: &str = "blobs";

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContentDigest([u8; 32]);

impl ContentDigest {
    pub fn from_bytes(bytes: &[u8]) -> Self {
        Self(*blake3::hash(bytes).as_bytes())
    }

    pub const fn from_raw(raw: [u8; 32]) -> Self {
        Self(raw)
    }

    pub fn from_hex(hex: &str) -> Result<Self, SidecarError> {
        let bytes = hex.as_bytes();
        if bytes.len() != 64 {
            return Err(SidecarError::InvalidDigest(format!(
                "expected 64 hex characters, got {}",
                bytes.len()
            )));
        }
        let mut raw = [0_u8; 32];
        for (i, slot) in raw.iter_mut().enumerate() {
            let hi = hex_nibble(bytes[i * 2]).ok_or_else(|| {
                SidecarError::InvalidDigest("digest contains non-hex characters".to_owned())
            })?;
            let lo = hex_nibble(bytes[i * 2 + 1]).ok_or_else(|| {
                SidecarError::InvalidDigest("digest contains non-hex characters".to_owned())
            })?;
            *slot = (hi << 4) | lo;
        }
        Ok(Self(raw))
    }

    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn to_hex(&self) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut out = String::with_capacity(64);
        for &b in &self.0 {
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
        out
    }

    pub fn shard(&self) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let b = self.0[0];
        let mut out = String::with_capacity(2);
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
        out
    }

    pub fn rel_blob_path(&self) -> String {
        format!("{BLOBS_DIR_NAME}/{}/{}.bin", self.shard(), self.to_hex())
    }
}

impl fmt::Debug for ContentDigest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "ContentDigest({})", self.to_hex())
    }
}

impl fmt::Display for ContentDigest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.to_hex())
    }
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum SidecarKind {
    MediaBlob = 1,
    WaveformPyramid = 2,
    WarpMap = 3,
    PluginOpaque = 4,
    Custom = 255,
}

impl TryFrom<u8> for SidecarKind {
    type Error = SidecarError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            1 => Ok(Self::MediaBlob),
            2 => Ok(Self::WaveformPyramid),
            3 => Ok(Self::WarpMap),
            4 => Ok(Self::PluginOpaque),
            255 => Ok(Self::Custom),
            other => Err(SidecarError::CorruptIndex(format!(
                "unknown sidecar kind tag {other}"
            ))),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SidecarRecord {
    pub digest: ContentDigest,
    pub byte_len: u64,
    pub kind: SidecarKind,
    pub ref_count: u64,
    pub provenance: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PutOutcome {
    pub digest: ContentDigest,
    pub rel_path: String,
    pub byte_len: u64,
    pub deduplicated: bool,
    pub ref_count: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IndexStatus {
    Ok,
    Missing,
    Corrupt(String),
    Unreadable(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidecarIntegrity {
    Ok {
        byte_len: u64,
    },
    Missing,
    Truncated {
        expected: u64,
        actual: u64,
    },
    SizeMismatch {
        expected: u64,
        actual: u64,
    },
    HashMismatch {
        expected: ContentDigest,
        actual: ContentDigest,
    },
    Unreadable(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VaultProbeReport {
    pub index_status: IndexStatus,
    pub entries: BTreeMap<ContentDigest, SidecarIntegrity>,
    pub orphan_blobs: Vec<String>,
    pub orphan_temps: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RebuildReport {
    pub recovered_blobs: usize,
    pub corrupt_blobs: Vec<String>,
    pub total_bytes: u64,
}

#[derive(Debug)]
pub enum SidecarError {
    Io(io::Error),
    InvalidDigest(String),
    InvalidProvenance(String),
    CorruptIndex(String),
    NotFound(ContentDigest),
    IntegrityFailure {
        digest: ContentDigest,
        detail: SidecarIntegrity,
    },
    LimitExceeded(&'static str),
}

impl fmt::Display for SidecarError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "sidecar I/O error: {error}"),
            Self::InvalidDigest(reason) => write!(formatter, "invalid sidecar digest: {reason}"),
            Self::InvalidProvenance(reason) => {
                write!(formatter, "invalid sidecar provenance tag: {reason}")
            }
            Self::CorruptIndex(reason) => write!(formatter, "corrupt sidecar index: {reason}"),
            Self::NotFound(digest) => write!(formatter, "sidecar blob {digest} not found"),
            Self::IntegrityFailure { digest, detail } => {
                write!(
                    formatter,
                    "sidecar blob {digest} failed integrity check: {detail:?}"
                )
            }
            Self::LimitExceeded(reason) => write!(formatter, "sidecar limit exceeded: {reason}"),
        }
    }
}

impl std::error::Error for SidecarError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for SidecarError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

#[derive(Debug)]
pub struct SidecarVault {
    root: PathBuf,
    entries: BTreeMap<ContentDigest, SidecarRecord>,
}

impl SidecarVault {
    pub fn open(root: impl AsRef<Path>) -> Result<Self, SidecarError> {
        let root = root.as_ref().to_path_buf();
        ensure_vault_dirs(&root)?;

        let index_path = root.join(INDEX_FILE_NAME);
        let entries = match fs::symlink_metadata(&index_path) {
            Ok(_) => read_and_decode_index(&index_path)?,
            Err(error) if error.kind() == ErrorKind::NotFound => BTreeMap::new(),
            Err(error) => return Err(SidecarError::Io(error)),
        };

        Ok(Self { root, entries })
    }

    pub fn rebuild_index(root: impl AsRef<Path>) -> Result<(Self, RebuildReport), SidecarError> {
        let root = root.as_ref().to_path_buf();
        ensure_vault_dirs(&root)?;

        let index_path = root.join(INDEX_FILE_NAME);
        let existing_entries = match fs::symlink_metadata(&index_path) {
            Ok(meta) => {
                if meta.file_type().is_symlink() || !meta.is_file() {
                    return Err(SidecarError::Io(io::Error::new(
                        ErrorKind::InvalidInput,
                        "sidecar index is a symlink or non-regular file",
                    )));
                }
                match read_and_decode_index(&index_path) {
                    Ok(entries) => entries,
                    Err(
                        SidecarError::CorruptIndex(_)
                        | SidecarError::LimitExceeded(_)
                        | SidecarError::InvalidDigest(_),
                    ) => BTreeMap::new(),
                    Err(error) => return Err(error),
                }
            }
            Err(error) if error.kind() == ErrorKind::NotFound => BTreeMap::new(),
            Err(error) => return Err(SidecarError::Io(error)),
        };

        let mut vault = Self {
            root,
            entries: existing_entries,
        };
        let report = vault.rebuild_index_from_blobs()?;
        Ok((vault, report))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn records(&self) -> &BTreeMap<ContentDigest, SidecarRecord> {
        &self.entries
    }

    pub fn blob_path(&self, digest: &ContentDigest) -> PathBuf {
        self.root
            .join(BLOBS_DIR_NAME)
            .join(digest.shard())
            .join(format!("{}.bin", digest.to_hex()))
    }

    pub fn put_bytes(
        &mut self,
        kind: SidecarKind,
        provenance: Option<&str>,
        bytes: &[u8],
    ) -> Result<PutOutcome, SidecarError> {
        self.put_bytes_with_hook(kind, provenance, bytes, &mut NoopWriteHook)
    }

    pub fn put_bytes_with_hook(
        &mut self,
        kind: SidecarKind,
        provenance: Option<&str>,
        bytes: &[u8],
        hook: &mut impl WriteHook,
    ) -> Result<PutOutcome, SidecarError> {
        validate_provenance(provenance)?;
        let byte_len = bytes.len() as u64;
        if byte_len > MAX_BLOB_BYTES {
            return Err(SidecarError::LimitExceeded("blob exceeds maximum size"));
        }

        let digest = ContentDigest::from_bytes(bytes);
        let blob_path = self.blob_path(&digest);
        let deduplicated = self.blob_matches_on_disk(&blob_path, byte_len, &digest)?;
        if !deduplicated {
            ensure_shard_dir(&self.root, &digest)?;
            atomic_write_bytes_with(&blob_path, bytes, hook)?;
        }

        self.record_put(digest, byte_len, kind, provenance, deduplicated, hook)
    }

    pub fn put_file(
        &mut self,
        kind: SidecarKind,
        provenance: Option<&str>,
        source: &Path,
    ) -> Result<PutOutcome, SidecarError> {
        self.put_file_with_hook(kind, provenance, source, &mut NoopWriteHook)
    }

    pub fn put_file_with_hook(
        &mut self,
        kind: SidecarKind,
        provenance: Option<&str>,
        source: &Path,
        hook: &mut impl WriteHook,
    ) -> Result<PutOutcome, SidecarError> {
        validate_provenance(provenance)?;
        let (byte_len, hex) = hash_regular_file_bounded(source, MAX_BLOB_BYTES)?;
        let digest = ContentDigest::from_hex(&hex)?;
        let blob_path = self.blob_path(&digest);
        let deduplicated = self.blob_matches_on_disk(&blob_path, byte_len, &digest)?;

        if !deduplicated {
            ensure_shard_dir(&self.root, &digest)?;
            let mut src = File::open(source)?;
            let written_hex = atomic_write_stream_with(
                &blob_path,
                |writer| {
                    io::copy(&mut src, writer)?;
                    Ok(())
                },
                hook,
            )?;
            if written_hex != hex {
                let _ = fs::remove_file(&blob_path);
                return Err(SidecarError::IntegrityFailure {
                    digest,
                    detail: SidecarIntegrity::HashMismatch {
                        expected: digest,
                        actual: ContentDigest::from_hex(&written_hex)?,
                    },
                });
            }
        }

        self.record_put(digest, byte_len, kind, provenance, deduplicated, hook)
    }

    pub fn get_bytes(&self, digest: &ContentDigest) -> Result<Vec<u8>, SidecarError> {
        let blob_path = self.blob_path(digest);
        let meta = match fs::symlink_metadata(&blob_path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return Err(SidecarError::NotFound(*digest));
            }
            Err(error) => return Err(SidecarError::Io(error)),
        };

        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(SidecarError::IntegrityFailure {
                digest: *digest,
                detail: SidecarIntegrity::Unreadable(
                    "blob is a symlink or non-regular file".to_owned(),
                ),
            });
        }

        let actual_len = meta.len();
        if actual_len > MAX_BLOB_BYTES {
            return Err(SidecarError::LimitExceeded("blob exceeds maximum size"));
        }

        if let Some(record) = self.entries.get(digest) {
            if actual_len < record.byte_len {
                return Err(SidecarError::IntegrityFailure {
                    digest: *digest,
                    detail: SidecarIntegrity::Truncated {
                        expected: record.byte_len,
                        actual: actual_len,
                    },
                });
            }
            if actual_len > record.byte_len {
                return Err(SidecarError::IntegrityFailure {
                    digest: *digest,
                    detail: SidecarIntegrity::SizeMismatch {
                        expected: record.byte_len,
                        actual: actual_len,
                    },
                });
            }
        }

        let mut bytes = Vec::with_capacity(actual_len as usize);
        File::open(&blob_path)?.read_to_end(&mut bytes)?;

        let actual_digest = ContentDigest::from_bytes(&bytes);
        if actual_digest != *digest {
            return Err(SidecarError::IntegrityFailure {
                digest: *digest,
                detail: SidecarIntegrity::HashMismatch {
                    expected: *digest,
                    actual: actual_digest,
                },
            });
        }

        Ok(bytes)
    }

    pub fn release(
        &mut self,
        digest: &ContentDigest,
        provenance: Option<&str>,
        prune_unreferenced: bool,
    ) -> Result<u64, SidecarError> {
        validate_provenance(provenance)?;
        if !self.entries.contains_key(digest) {
            return Err(SidecarError::NotFound(*digest));
        }

        let mut candidate = self.entries.clone();
        let new_ref_count = {
            let record = candidate.get_mut(digest).expect("entry checked");
            record.ref_count = record.ref_count.saturating_sub(1);
            if let Some(tag) = provenance {
                record.provenance.remove(tag);
            }
            record.ref_count
        };

        let should_prune = new_ref_count == 0 && prune_unreferenced;
        if should_prune {
            candidate.remove(digest);
        }

        let encoded = encode_index(&candidate)?;
        atomic_write_bytes(&self.root.join(INDEX_FILE_NAME), &encoded)?;
        self.entries = candidate;

        if should_prune {
            let blob_path = self.blob_path(digest);
            if is_regular_non_symlink(&blob_path)? {
                fs::remove_file(&blob_path)?;
            }
        }

        Ok(new_ref_count)
    }

    pub fn probe(&self) -> VaultProbeReport {
        let index_path = self.root.join(INDEX_FILE_NAME);
        let index_status = match fs::symlink_metadata(&index_path) {
            Ok(_) => match read_and_decode_index(&index_path) {
                Ok(_) => IndexStatus::Ok,
                Err(SidecarError::CorruptIndex(reason)) => IndexStatus::Corrupt(reason),
                Err(SidecarError::LimitExceeded(reason)) => IndexStatus::Corrupt(reason.to_owned()),
                Err(error) => IndexStatus::Unreadable(error.to_string()),
            },
            Err(error) if error.kind() == ErrorKind::NotFound => IndexStatus::Missing,
            Err(error) => IndexStatus::Unreadable(error.to_string()),
        };

        let mut entries = BTreeMap::new();
        for (digest, record) in &self.entries {
            let blob_path = self.blob_path(digest);
            let status = probe_blob(&blob_path, *digest, record.byte_len);
            entries.insert(*digest, status);
        }

        let mut orphan_blobs = Vec::new();
        let mut orphan_temps = Vec::new();
        collect_vault_anomalies(
            &self.root,
            &self.entries,
            &mut orphan_blobs,
            &mut orphan_temps,
        );
        orphan_blobs.sort();
        orphan_temps.sort();

        VaultProbeReport {
            index_status,
            entries,
            orphan_blobs,
            orphan_temps,
        }
    }

    pub fn cleanup_orphan_temps(&self) -> io::Result<Vec<String>> {
        let mut removed = Vec::new();
        cleanup_temps_in_dir(&self.root, "", &mut removed)?;
        let blobs_dir = self.root.join(BLOBS_DIR_NAME);
        if let Ok(meta) = fs::symlink_metadata(&blobs_dir) {
            if !meta.file_type().is_symlink() && meta.is_dir() {
                for entry in fs::read_dir(&blobs_dir)? {
                    let entry = entry?;
                    let file_name = entry.file_name().to_string_lossy().into_owned();
                    let path = entry.path();
                    if let Ok(entry_meta) = fs::symlink_metadata(&path) {
                        if !entry_meta.file_type().is_symlink() && entry_meta.is_dir() {
                            let rel_prefix = format!("{BLOBS_DIR_NAME}/{file_name}/");
                            cleanup_temps_in_dir(&path, &rel_prefix, &mut removed)?;
                        } else if !entry_meta.file_type().is_symlink()
                            && entry_meta.is_file()
                            && file_name.ends_with(TEMP_SUFFIX)
                        {
                            fs::remove_file(&path)?;
                            removed.push(format!("{BLOBS_DIR_NAME}/{file_name}"));
                        }
                    }
                }
            }
        }
        removed.sort();
        Ok(removed)
    }

    pub fn rebuild_index_from_blobs(&mut self) -> Result<RebuildReport, SidecarError> {
        let blobs_dir = self.root.join(BLOBS_DIR_NAME);
        let mut rebuilt = BTreeMap::new();
        let mut corrupt_blobs = Vec::new();
        let mut total_bytes: u64 = 0;

        if let Ok(dir_entries) = fs::read_dir(&blobs_dir) {
            for shard_entry in dir_entries {
                let shard_entry = shard_entry?;
                let shard_name = shard_entry.file_name().to_string_lossy().into_owned();
                let shard_path = shard_entry.path();
                let Ok(shard_meta) = fs::symlink_metadata(&shard_path) else {
                    continue;
                };
                if shard_meta.file_type().is_symlink() || !shard_meta.is_dir() {
                    if !shard_name.ends_with(TEMP_SUFFIX) {
                        corrupt_blobs.push(format!("{BLOBS_DIR_NAME}/{shard_name}"));
                    }
                    continue;
                }

                for file_entry in fs::read_dir(&shard_path)? {
                    let file_entry = file_entry?;
                    let file_name = file_entry.file_name().to_string_lossy().into_owned();
                    if file_name.ends_with(TEMP_SUFFIX) {
                        continue;
                    }
                    let rel = format!("{BLOBS_DIR_NAME}/{shard_name}/{file_name}");
                    let path = file_entry.path();
                    let Some(expected_digest) = parse_blob_filename(&shard_name, &file_name) else {
                        corrupt_blobs.push(rel);
                        continue;
                    };
                    match hash_regular_file_bounded(&path, MAX_BLOB_BYTES) {
                        Ok((byte_len, actual_hex)) => {
                            if actual_hex == expected_digest.to_hex() {
                                let existing = self.entries.get(&expected_digest);
                                let record = SidecarRecord {
                                    digest: expected_digest,
                                    byte_len,
                                    kind: existing.map_or(SidecarKind::MediaBlob, |r| r.kind),
                                    ref_count: existing.map_or(1, |r| r.ref_count.max(1)),
                                    provenance: existing
                                        .map_or_else(BTreeSet::new, |r| r.provenance.clone()),
                                };
                                total_bytes = total_bytes.saturating_add(byte_len);
                                rebuilt.insert(expected_digest, record);
                            } else {
                                corrupt_blobs.push(rel);
                            }
                        }
                        Err(_) => {
                            corrupt_blobs.push(rel);
                        }
                    }
                }
            }
        }

        corrupt_blobs.sort();
        let encoded = encode_index(&rebuilt)?;
        atomic_write_bytes(&self.root.join(INDEX_FILE_NAME), &encoded)?;
        self.entries = rebuilt;

        Ok(RebuildReport {
            recovered_blobs: self.entries.len(),
            corrupt_blobs,
            total_bytes,
        })
    }

    fn blob_matches_on_disk(
        &self,
        blob_path: &Path,
        expected_len: u64,
        digest: &ContentDigest,
    ) -> Result<bool, SidecarError> {
        let meta = match fs::symlink_metadata(blob_path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(SidecarError::Io(error)),
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(SidecarError::IntegrityFailure {
                digest: *digest,
                detail: SidecarIntegrity::Unreadable(
                    "existing blob path is a symlink or non-regular file".to_owned(),
                ),
            });
        }
        if meta.len() != expected_len {
            return Ok(false);
        }
        match hash_regular_file_bounded(blob_path, MAX_BLOB_BYTES) {
            Ok((len, hex)) => Ok(len == expected_len && hex == digest.to_hex()),
            Err(_) => Ok(false),
        }
    }

    fn record_put(
        &mut self,
        digest: ContentDigest,
        byte_len: u64,
        kind: SidecarKind,
        provenance: Option<&str>,
        deduplicated: bool,
        hook: &mut impl WriteHook,
    ) -> Result<PutOutcome, SidecarError> {
        let mut candidate = self.entries.clone();
        if !candidate.contains_key(&digest) && candidate.len() >= MAX_SIDECAR_ENTRIES {
            return Err(SidecarError::LimitExceeded(
                "maximum sidecar index entry count reached",
            ));
        }

        let ref_count = {
            let entry = candidate.entry(digest).or_insert_with(|| SidecarRecord {
                digest,
                byte_len,
                kind,
                ref_count: 0,
                provenance: BTreeSet::new(),
            });
            entry.ref_count = entry.ref_count.saturating_add(1);
            if let Some(tag) = provenance {
                if !entry.provenance.contains(tag) && entry.provenance.len() >= MAX_PROVENANCE_TAGS
                {
                    return Err(SidecarError::LimitExceeded(
                        "maximum provenance tags per sidecar record reached",
                    ));
                }
                entry.provenance.insert(tag.to_owned());
            }
            entry.ref_count
        };

        let encoded = encode_index(&candidate)?;
        atomic_write_bytes_with(&self.root.join(INDEX_FILE_NAME), &encoded, hook)?;
        self.entries = candidate;

        Ok(PutOutcome {
            digest,
            rel_path: digest.rel_blob_path(),
            byte_len,
            deduplicated,
            ref_count,
        })
    }
}

fn ensure_vault_dirs(root: &Path) -> Result<(), SidecarError> {
    match fs::symlink_metadata(root) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(SidecarError::Io(io::Error::new(
                    ErrorKind::InvalidInput,
                    "sidecar vault root must be a regular non-symlink directory",
                )));
            }
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {
            fs::create_dir_all(root)?;
        }
        Err(error) => return Err(SidecarError::Io(error)),
    }

    let blobs_dir = root.join(BLOBS_DIR_NAME);
    match fs::symlink_metadata(&blobs_dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(SidecarError::Io(io::Error::new(
                    ErrorKind::InvalidInput,
                    "sidecar blobs directory must be a regular non-symlink directory",
                )));
            }
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {
            fs::create_dir_all(&blobs_dir)?;
        }
        Err(error) => return Err(SidecarError::Io(error)),
    }
    Ok(())
}

fn ensure_shard_dir(root: &Path, digest: &ContentDigest) -> Result<(), SidecarError> {
    let shard_dir = root.join(BLOBS_DIR_NAME).join(digest.shard());
    match fs::symlink_metadata(&shard_dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(SidecarError::Io(io::Error::new(
                    ErrorKind::InvalidInput,
                    "blob shard path is a symlink or non-directory",
                )));
            }
            Ok(())
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {
            fs::create_dir_all(&shard_dir)?;
            Ok(())
        }
        Err(error) => Err(SidecarError::Io(error)),
    }
}

fn validate_provenance(provenance: Option<&str>) -> Result<(), SidecarError> {
    if let Some(tag) = provenance {
        if tag.is_empty() {
            return Err(SidecarError::InvalidProvenance(
                "provenance tag must not be empty".to_owned(),
            ));
        }
        if tag.len() > MAX_PROVENANCE_BYTES {
            return Err(SidecarError::InvalidProvenance(format!(
                "provenance tag exceeds {MAX_PROVENANCE_BYTES} bytes"
            )));
        }
    }
    Ok(())
}

fn encode_index(entries: &BTreeMap<ContentDigest, SidecarRecord>) -> Result<Vec<u8>, SidecarError> {
    let entry_count = u32::try_from(entries.len())
        .map_err(|_| SidecarError::LimitExceeded("too many sidecar index entries"))?;
    let mut payload = Vec::new();
    payload.extend_from_slice(&entry_count.to_le_bytes());

    for record in entries.values() {
        let prov_count = u32::try_from(record.provenance.len())
            .map_err(|_| SidecarError::LimitExceeded("too many provenance tags"))?;
        payload.extend_from_slice(record.digest.as_bytes());
        payload.extend_from_slice(&record.byte_len.to_le_bytes());
        payload.push(record.kind as u8);
        payload.extend_from_slice(&record.ref_count.to_le_bytes());
        payload.extend_from_slice(&prov_count.to_le_bytes());
        for tag in &record.provenance {
            let tag_bytes = tag.as_bytes();
            let tag_len = u32::try_from(tag_bytes.len())
                .map_err(|_| SidecarError::LimitExceeded("provenance tag too long"))?;
            payload.extend_from_slice(&tag_len.to_le_bytes());
            payload.extend_from_slice(tag_bytes);
        }
    }

    let total_len = INDEX_HEADER_BYTES as u64 + payload.len() as u64;
    if total_len > MAX_INDEX_BYTES {
        return Err(SidecarError::LimitExceeded(
            "encoded sidecar index exceeds size budget",
        ));
    }

    let payload_len = payload.len() as u64;
    let payload_hash = blake3::hash(&payload);
    let mut out = Vec::with_capacity(INDEX_HEADER_BYTES + payload.len());
    out.extend_from_slice(INDEX_MAGIC);
    out.extend_from_slice(&INDEX_VERSION.to_le_bytes());
    out.extend_from_slice(&payload_len.to_le_bytes());
    out.extend_from_slice(payload_hash.as_bytes());
    out.extend_from_slice(&payload);
    Ok(out)
}

fn read_and_decode_index(
    path: &Path,
) -> Result<BTreeMap<ContentDigest, SidecarRecord>, SidecarError> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(SidecarError::Io(io::Error::new(
            ErrorKind::InvalidInput,
            "sidecar index is a symlink or non-regular file",
        )));
    }
    if meta.len() > MAX_INDEX_BYTES {
        return Err(SidecarError::LimitExceeded(
            "sidecar index exceeds maximum size",
        ));
    }

    let mut bytes = Vec::with_capacity(meta.len() as usize);
    File::open(path)?.read_to_end(&mut bytes)?;
    decode_index(&bytes)
}

fn decode_index(bytes: &[u8]) -> Result<BTreeMap<ContentDigest, SidecarRecord>, SidecarError> {
    if bytes.len() < INDEX_HEADER_BYTES {
        return Err(SidecarError::CorruptIndex(
            "sidecar index shorter than header".to_owned(),
        ));
    }
    if &bytes[0..8] != INDEX_MAGIC {
        return Err(SidecarError::CorruptIndex(
            "invalid sidecar index magic".to_owned(),
        ));
    }
    let version = u32::from_le_bytes(bytes[8..12].try_into().expect("slice len 4"));
    if version != INDEX_VERSION {
        return Err(SidecarError::CorruptIndex(format!(
            "unsupported sidecar index version {version}"
        )));
    }
    let payload_len = u64::from_le_bytes(bytes[12..20].try_into().expect("slice len 8"));
    let expected_hash: [u8; 32] = bytes[20..52].try_into().expect("slice len 32");
    let payload = &bytes[52..];
    if payload_len != payload.len() as u64 {
        return Err(SidecarError::CorruptIndex(
            "sidecar index payload length mismatch".to_owned(),
        ));
    }
    if blake3::hash(payload).as_bytes() != &expected_hash {
        return Err(SidecarError::CorruptIndex(
            "sidecar index checksum mismatch".to_owned(),
        ));
    }

    let mut cursor = CursorSlice::new(payload);
    let entry_count = cursor.read_u32()? as usize;
    if entry_count > MAX_SIDECAR_ENTRIES {
        return Err(SidecarError::LimitExceeded(
            "sidecar index entry count exceeds limit",
        ));
    }

    let mut entries = BTreeMap::new();
    let mut previous_digest: Option<ContentDigest> = None;
    for _ in 0..entry_count {
        let digest = ContentDigest::from_raw(cursor.read_32()?);
        if let Some(prev) = previous_digest {
            if digest <= prev {
                return Err(SidecarError::CorruptIndex(
                    "sidecar index entries are not strictly sorted by digest".to_owned(),
                ));
            }
        }
        previous_digest = Some(digest);

        let byte_len = cursor.read_u64()?;
        let kind = SidecarKind::try_from(cursor.read_u8()?)?;
        let ref_count = cursor.read_u64()?;
        let prov_count = cursor.read_u32()? as usize;
        if prov_count > MAX_PROVENANCE_TAGS {
            return Err(SidecarError::LimitExceeded(
                "provenance tag count exceeds limit",
            ));
        }
        let mut provenance = BTreeSet::new();
        for _ in 0..prov_count {
            let tag_len = cursor.read_u32()? as usize;
            if tag_len == 0 || tag_len > MAX_PROVENANCE_BYTES {
                return Err(SidecarError::CorruptIndex(
                    "invalid provenance tag length in index".to_owned(),
                ));
            }
            let raw_tag = cursor.read_slice(tag_len)?;
            let tag = std::str::from_utf8(raw_tag)
                .map_err(|_| SidecarError::CorruptIndex("non-UTF8 provenance tag".to_owned()))?;
            provenance.insert(tag.to_owned());
        }

        entries.insert(
            digest,
            SidecarRecord {
                digest,
                byte_len,
                kind,
                ref_count,
                provenance,
            },
        );
    }

    if !cursor.is_empty() {
        return Err(SidecarError::CorruptIndex(
            "trailing bytes after sidecar index entries".to_owned(),
        ));
    }

    Ok(entries)
}

struct CursorSlice<'a> {
    bytes: &'a [u8],
}

impl<'a> CursorSlice<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes }
    }

    fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    fn read_slice(&mut self, len: usize) -> Result<&'a [u8], SidecarError> {
        if self.bytes.len() < len {
            return Err(SidecarError::CorruptIndex(
                "unexpected EOF in sidecar index payload".to_owned(),
            ));
        }
        let (head, tail) = self.bytes.split_at(len);
        self.bytes = tail;
        Ok(head)
    }

    fn read_u8(&mut self) -> Result<u8, SidecarError> {
        Ok(self.read_slice(1)?[0])
    }

    fn read_u32(&mut self) -> Result<u32, SidecarError> {
        Ok(u32::from_le_bytes(
            self.read_slice(4)?.try_into().expect("slice len 4"),
        ))
    }

    fn read_u64(&mut self) -> Result<u64, SidecarError> {
        Ok(u64::from_le_bytes(
            self.read_slice(8)?.try_into().expect("slice len 8"),
        ))
    }

    fn read_32(&mut self) -> Result<[u8; 32], SidecarError> {
        Ok(self.read_slice(32)?.try_into().expect("slice len 32"))
    }
}

fn probe_blob(
    blob_path: &Path,
    expected_digest: ContentDigest,
    expected_len: u64,
) -> SidecarIntegrity {
    let meta = match fs::symlink_metadata(blob_path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == ErrorKind::NotFound => return SidecarIntegrity::Missing,
        Err(error) => return SidecarIntegrity::Unreadable(error.to_string()),
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return SidecarIntegrity::Unreadable("blob is a symlink or non-regular file".to_owned());
    }

    let file_len = meta.len();
    if file_len < expected_len {
        return SidecarIntegrity::Truncated {
            expected: expected_len,
            actual: file_len,
        };
    }
    if file_len > expected_len {
        return SidecarIntegrity::SizeMismatch {
            expected: expected_len,
            actual: file_len,
        };
    }

    match hash_regular_file_bounded(blob_path, MAX_BLOB_BYTES) {
        Ok((actual_len, actual_hex)) => {
            if actual_len < expected_len {
                SidecarIntegrity::Truncated {
                    expected: expected_len,
                    actual: actual_len,
                }
            } else if actual_len > expected_len {
                SidecarIntegrity::SizeMismatch {
                    expected: expected_len,
                    actual: actual_len,
                }
            } else if actual_hex != expected_digest.to_hex() {
                match ContentDigest::from_hex(&actual_hex) {
                    Ok(actual) => SidecarIntegrity::HashMismatch {
                        expected: expected_digest,
                        actual,
                    },
                    Err(error) => SidecarIntegrity::Unreadable(error.to_string()),
                }
            } else {
                SidecarIntegrity::Ok {
                    byte_len: actual_len,
                }
            }
        }
        Err(error) => SidecarIntegrity::Unreadable(error.to_string()),
    }
}

fn collect_vault_anomalies(
    root: &Path,
    entries: &BTreeMap<ContentDigest, SidecarRecord>,
    orphan_blobs: &mut Vec<String>,
    orphan_temps: &mut Vec<String>,
) {
    if let Ok(dir) = fs::read_dir(root) {
        for entry in dir.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            if let Ok(meta) = fs::symlink_metadata(&path) {
                if !meta.file_type().is_symlink() && meta.is_file() && name.ends_with(TEMP_SUFFIX) {
                    orphan_temps.push(name);
                }
            }
        }
    }

    let blobs_dir = root.join(BLOBS_DIR_NAME);
    let Ok(shards) = fs::read_dir(&blobs_dir) else {
        return;
    };
    for shard_entry in shards.flatten() {
        let shard_name = shard_entry.file_name().to_string_lossy().into_owned();
        let shard_path = shard_entry.path();
        let Ok(shard_meta) = fs::symlink_metadata(&shard_path) else {
            continue;
        };
        if shard_meta.file_type().is_symlink() || !shard_meta.is_dir() {
            if !shard_meta.file_type().is_symlink()
                && shard_meta.is_file()
                && shard_name.ends_with(TEMP_SUFFIX)
            {
                orphan_temps.push(format!("{BLOBS_DIR_NAME}/{shard_name}"));
            }
            continue;
        }

        let Ok(files) = fs::read_dir(&shard_path) else {
            continue;
        };
        for file_entry in files.flatten() {
            let file_name = file_entry.file_name().to_string_lossy().into_owned();
            let rel = format!("{BLOBS_DIR_NAME}/{shard_name}/{file_name}");
            if file_name.ends_with(TEMP_SUFFIX) {
                if let Ok(meta) = fs::symlink_metadata(file_entry.path()) {
                    if !meta.file_type().is_symlink() && meta.is_file() {
                        orphan_temps.push(rel);
                    }
                }
                continue;
            }
            match parse_blob_filename(&shard_name, &file_name) {
                Some(digest) if entries.contains_key(&digest) => {}
                _ => orphan_blobs.push(rel),
            }
        }
    }
}

fn cleanup_temps_in_dir(dir: &Path, rel_prefix: &str, removed: &mut Vec<String>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(TEMP_SUFFIX) {
            continue;
        }
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        if !meta.file_type().is_symlink() && meta.is_file() {
            fs::remove_file(&path)?;
            removed.push(format!("{rel_prefix}{name}"));
        }
    }
    Ok(())
}

fn parse_blob_filename(shard_name: &str, file_name: &str) -> Option<ContentDigest> {
    if shard_name.len() != 2
        || !shard_name
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return None;
    }
    let hex = file_name.strip_suffix(".bin")?;
    if !hex.starts_with(shard_name) || !hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return None;
    }
    ContentDigest::from_hex(hex).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_send_sync<T: Send + Sync>() {}

    #[test]
    fn sidecar_types_are_send_and_sync() {
        assert_send_sync::<SidecarVault>();
        assert_send_sync::<SidecarError>();
        assert_send_sync::<ContentDigest>();
        assert_send_sync::<VaultProbeReport>();
    }

    #[test]
    fn digest_hex_roundtrip_and_shard_layout() {
        let digest = ContentDigest::from_bytes(b"purloom-audio-io");
        let hex = digest.to_hex();
        assert_eq!(hex.len(), 64);
        assert_eq!(
            ContentDigest::from_hex(&hex.to_ascii_uppercase()).unwrap(),
            digest
        );
        assert_eq!(digest.shard(), &hex[..2]);
        assert_eq!(
            digest.rel_blob_path(),
            format!("blobs/{}/{hex}.bin", &hex[..2])
        );
    }

    #[test]
    fn decode_rejects_corrupt_index_payload() {
        let mut entries = BTreeMap::new();
        let digest = ContentDigest::from_bytes(b"payload");
        entries.insert(
            digest,
            SidecarRecord {
                digest,
                byte_len: 7,
                kind: SidecarKind::WarpMap,
                ref_count: 1,
                provenance: BTreeSet::from(["clip-1".to_owned()]),
            },
        );
        let mut encoded = encode_index(&entries).unwrap();
        let last = encoded.len() - 1;
        encoded[last] ^= 0xff;
        assert!(matches!(
            decode_index(&encoded),
            Err(SidecarError::CorruptIndex(_))
        ));
    }
}
