use std::collections::BTreeMap;
use std::fmt;
use std::fs::File;
use std::io::{self, BufReader, ErrorKind, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use purloom_core::{hash_file, Asset, AssetId};

use crate::durability::hash_regular_file_bounded;
use crate::stretch::StretchCache;
use crate::{
    resample_channels, resampled_frames, Error, Pcm, StretchFailure, StretchMap, WavReader,
};

pub const DEFAULT_BUDGET_BYTES: u64 = 1 << 30;

const SAMPLE_BYTES: u64 = 4;
const MAX_KEPT_CHANNELS: u16 = 2;
const VERIFY_CHUNK_BYTES: usize = 64 * 1024;
const MAX_PROBE_ASSET_BYTES: u64 = 4 * 1024 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AssetIntegrity {
    Ok { bytes: u64 },
    Missing,
    HashMismatch { expected: String, actual: String },
    HeaderMismatch,
    Unreadable(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AssetProbeReport {
    pub results: BTreeMap<AssetId, AssetIntegrity>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AssetFailure {
    Missing,
    Unreadable(String),
    Changed,
    TooLarge { needed: u64, budget: u64 },
    NotLoaded,
}

impl fmt::Display for AssetFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => write!(formatter, "the audio file is missing"),
            Self::Unreadable(reason) => {
                write!(formatter, "the audio file cannot be read: {reason}")
            }
            Self::Changed => write!(
                formatter,
                "the audio file no longer matches the project's record"
            ),
            Self::TooLarge { needed, budget } => write!(
                formatter,
                "cannot fit {needed} decoded audio bytes in the {budget}-byte asset cache"
            ),
            Self::NotLoaded => write!(formatter, "the audio has not been loaded"),
        }
    }
}

impl std::error::Error for AssetFailure {}

type PcmKey = (String, u32);
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct FailureKey {
    hash: String,
    rate: u32,
    path: String,
    channels: u16,
    native_rate: u32,
    frames: i64,
}

struct Entry {
    pcm: Arc<Pcm>,
    used: AtomicU64,
}

pub struct AssetStore {
    media_root: PathBuf,
    budget: u64,
    clock: AtomicU64,
    entries: BTreeMap<PcmKey, Entry>,
    failures: BTreeMap<FailureKey, AssetFailure>,
    verification_failures: BTreeMap<FailureKey, AssetFailure>,
    stretches: Mutex<StretchCache>,
}

impl fmt::Debug for AssetStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AssetStore")
            .field("media_root", &self.media_root)
            .field("budget", &self.budget)
            .field("entries", &self.entries.len())
            .field("resident_bytes", &self.resident_bytes())
            .field("failures", &self.failures.len())
            .finish()
    }
}

impl AssetStore {
    pub fn new(media_root: PathBuf, budget_bytes: u64) -> Self {
        Self {
            media_root,
            budget: budget_bytes,
            clock: AtomicU64::new(0),
            entries: BTreeMap::new(),
            failures: BTreeMap::new(),
            verification_failures: BTreeMap::new(),
            stretches: Mutex::default(),
        }
    }

    pub fn stretched_pcm(
        &self,
        source: &Arc<Pcm>,
        map: &StretchMap,
    ) -> Result<Arc<Pcm>, StretchFailure> {
        self.stretches
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get_or_build(source, map)
    }

    /// Control thread only. Prepared launcher audio shares the ordinary stretch cache budget.
    pub fn launcher_warp_pcm(
        &self,
        source: &Arc<Pcm>,
        key: crate::ContentDigest,
        frames: u64,
        render: impl FnOnce() -> Result<(Pcm, u64), StretchFailure>,
    ) -> Result<(Arc<Pcm>, u64), StretchFailure> {
        let mut cache = match self.stretches.try_lock() {
            Ok(cache) => cache,
            Err(std::sync::TryLockError::WouldBlock) => return Err(StretchFailure::CacheBusy),
            Err(std::sync::TryLockError::Poisoned(error)) => error.into_inner(),
        };
        cache.launcher_warp_pcm(source, key, frames, render)
    }

    pub fn ensure(&mut self, asset: &Asset, rate: u32) -> Result<Arc<Pcm>, AssetFailure> {
        let key = pcm_key(asset, rate);
        if let Some(pcm) = self.lookup(&key) {
            return Ok(pcm);
        }
        let failure_key = failure_key(asset, rate);
        match self.failures.get(&failure_key) {
            None | Some(AssetFailure::TooLarge { .. }) => {}
            Some(failure) => return Err(failure.clone()),
        }
        match self.load(asset, rate) {
            Ok(pcm) => Ok(self.insert(key, pcm)),
            Err(failure) => {
                self.failures.insert(failure_key, failure.clone());
                Err(failure)
            }
        }
    }

    pub fn get(&self, asset: &Asset, rate: u32) -> Result<Arc<Pcm>, AssetFailure> {
        if let Some(pcm) = self.lookup(&pcm_key(asset, rate)) {
            return Ok(pcm);
        }
        let record = failure_key(asset, rate);
        Err(self
            .verification_failures
            .get(&record)
            .or_else(|| self.failures.get(&record))
            .cloned()
            .unwrap_or(AssetFailure::NotLoaded))
    }

    pub fn ensure_verified(&mut self, asset: &Asset, rate: u32) -> Result<Arc<Pcm>, AssetFailure> {
        let key = pcm_key(asset, rate);
        let result = match self.lookup(&key) {
            Some(pcm) => checked_path(&self.media_root, asset)
                .and_then(|path| open_checked(&path, asset))
                .map(|_| pcm),
            None => self.load(asset, rate).map(|pcm| self.insert(key, pcm)),
        };
        let record = failure_key(asset, rate);
        match &result {
            Ok(_) => self.verification_failures.remove(&record),
            Err(failure) => self.verification_failures.insert(record, failure.clone()),
        };
        result
    }

    pub fn get_verified(&self, asset: &Asset, rate: u32) -> Result<Arc<Pcm>, AssetFailure> {
        match self.verification_failures.get(&failure_key(asset, rate)) {
            Some(failure) => Err(failure.clone()),
            None => self.get(asset, rate),
        }
    }

    /// Stores `pcm` untouched under `(content_hash, rate)`, ignoring the budget; for tests and sources without a file.
    pub fn insert_synthetic(&mut self, content_hash: &str, rate: u32, pcm: Pcm) -> Arc<Pcm> {
        self.insert((content_hash.to_ascii_lowercase(), rate), pcm)
    }

    /// Drops every entry nobody else holds; returns the bytes freed.
    pub fn evict_unused(&mut self) -> u64 {
        let before = self.resident_bytes();
        self.entries
            .retain(|_, entry| Arc::strong_count(&entry.pcm) > 1);
        before - self.resident_bytes()
    }

    pub fn resident_bytes(&self) -> u64 {
        self.entries
            .values()
            .map(|entry| pcm_bytes(&entry.pcm))
            .sum()
    }

    pub fn forget_failures(&mut self) {
        self.failures.clear();
        self.verification_failures.clear();
    }

    pub fn probe_asset(&self, asset: &Asset) -> AssetIntegrity {
        if asset.sample_rate == 0 {
            return AssetIntegrity::Unreadable(
                "the asset record has a zero sample rate".to_owned(),
            );
        }
        if asset.frames < 0 {
            return AssetIntegrity::Unreadable("the asset record has a negative length".to_owned());
        }
        let path = match resolve(&self.media_root, &asset.rel_path) {
            Ok(path) => path,
            Err(AssetFailure::Unreadable(reason)) => return AssetIntegrity::Unreadable(reason),
            Err(other) => return AssetIntegrity::Unreadable(other.to_string()),
        };
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == ErrorKind::NotFound => return AssetIntegrity::Missing,
            Err(error) => return AssetIntegrity::Unreadable(error.to_string()),
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            return AssetIntegrity::Unreadable("not a regular non-symlink file".to_owned());
        }
        let (bytes, actual_hash) = match hash_regular_file_bounded(&path, MAX_PROBE_ASSET_BYTES) {
            Ok(result) => result,
            Err(error) if error.kind() == ErrorKind::NotFound => return AssetIntegrity::Missing,
            Err(error) => return AssetIntegrity::Unreadable(error.to_string()),
        };
        if !actual_hash.eq_ignore_ascii_case(&asset.content_hash) {
            return AssetIntegrity::HashMismatch {
                expected: asset.content_hash.to_ascii_lowercase(),
                actual: actual_hash,
            };
        }
        match open_checked(&path, asset) {
            Ok(_) => AssetIntegrity::Ok { bytes },
            Err(AssetFailure::Changed) => AssetIntegrity::HeaderMismatch,
            Err(AssetFailure::Missing) => AssetIntegrity::Missing,
            Err(AssetFailure::Unreadable(reason)) => AssetIntegrity::Unreadable(reason),
            Err(other) => AssetIntegrity::Unreadable(other.to_string()),
        }
    }

    pub fn probe_assets<'a>(
        &self,
        assets: impl IntoIterator<Item = &'a Asset>,
    ) -> AssetProbeReport {
        let mut results = BTreeMap::new();
        for asset in assets {
            results.insert(asset.id, self.probe_asset(asset));
        }
        AssetProbeReport { results }
    }

    fn tick(&self) -> u64 {
        self.clock.fetch_add(1, Ordering::Relaxed)
    }

    fn lookup(&self, key: &PcmKey) -> Option<Arc<Pcm>> {
        let entry = self.entries.get(key)?;
        entry.used.store(self.tick(), Ordering::Relaxed);
        Some(Arc::clone(&entry.pcm))
    }

    fn insert(&mut self, key: PcmKey, pcm: Pcm) -> Arc<Pcm> {
        self.failures
            .retain(|failed, _| !(failed.hash == key.0 && failed.rate == key.1));
        let pcm = Arc::new(pcm);
        let entry = Entry {
            pcm: Arc::clone(&pcm),
            used: AtomicU64::new(self.tick()),
        };
        self.entries.insert(key, entry);
        pcm
    }

    fn load(&mut self, asset: &Asset, rate: u32) -> Result<Pcm, AssetFailure> {
        if let Some(reason) = record_flaw(asset, rate) {
            return Err(AssetFailure::Unreadable(reason.to_owned()));
        }
        let needed = needed_bytes(asset, rate);
        if needed > self.budget || !self.make_room(needed) {
            return Err(AssetFailure::TooLarge {
                needed,
                budget: self.budget,
            });
        }
        let path = checked_path(&self.media_root, asset)?;
        decode(&path, asset, rate, self.budget)
    }

    fn make_room(&mut self, needed: u64) -> bool {
        let mut resident = self.resident_bytes();
        if resident.saturating_add(needed) <= self.budget {
            return true;
        }
        let mut unused: Vec<(u64, PcmKey, u64)> = self
            .entries
            .iter()
            .filter(|(_, entry)| Arc::strong_count(&entry.pcm) == 1)
            .map(|(key, entry)| {
                (
                    entry.used.load(Ordering::Relaxed),
                    key.clone(),
                    pcm_bytes(&entry.pcm),
                )
            })
            .collect();
        let reclaimable: u64 = unused.iter().map(|(_, _, bytes)| bytes).sum();
        if (resident - reclaimable).saturating_add(needed) > self.budget {
            return false;
        }
        unused.sort_unstable();
        for (_, key, bytes) in unused {
            if resident.saturating_add(needed) <= self.budget {
                break;
            }
            self.entries.remove(&key);
            resident -= bytes;
        }
        true
    }
}

pub fn needed_bytes(asset: &Asset, rate: u32) -> u64 {
    let Ok(frames) = u64::try_from(asset.frames) else {
        return 0;
    };
    if asset.sample_rate == 0 || rate == 0 {
        return 0;
    }
    resampled_frames(frames, asset.sample_rate, rate)
        .saturating_mul(u64::from(asset.channels.min(MAX_KEPT_CHANNELS)))
        .saturating_mul(SAMPLE_BYTES)
}

pub fn channels_dropped(asset: &Asset) -> bool {
    asset.channels > MAX_KEPT_CHANNELS
}

fn pcm_bytes(pcm: &Pcm) -> u64 {
    pcm.samples.len() as u64 * SAMPLE_BYTES
}

fn pcm_key(asset: &Asset, rate: u32) -> PcmKey {
    (asset.content_hash.to_ascii_lowercase(), rate)
}

fn failure_key(asset: &Asset, rate: u32) -> FailureKey {
    FailureKey {
        hash: asset.content_hash.to_ascii_lowercase(),
        rate,
        path: asset.rel_path.clone(),
        channels: asset.channels,
        native_rate: asset.sample_rate,
        frames: asset.frames,
    }
}

fn record_flaw(asset: &Asset, rate: u32) -> Option<&'static str> {
    if rate == 0 {
        Some("the engine sample rate must be positive")
    } else if asset.sample_rate == 0 {
        Some("the asset record has a zero sample rate")
    } else if asset.frames < 0 {
        Some("the asset record has a negative length")
    } else {
        None
    }
}

fn resolve(root: &Path, rel_path: &str) -> Result<PathBuf, AssetFailure> {
    let relative = Path::new(rel_path);
    let plain = !rel_path.is_empty()
        && relative
            .components()
            .all(|part| matches!(part, Component::Normal(_)));
    if plain {
        Ok(root.join(relative))
    } else {
        Err(AssetFailure::Unreadable(
            "the asset path must be a plain relative path inside the project folder".to_owned(),
        ))
    }
}

fn io_failure(error: &io::Error) -> AssetFailure {
    if error.kind() == ErrorKind::NotFound {
        AssetFailure::Missing
    } else {
        AssetFailure::Unreadable(error.to_string())
    }
}

fn unreadable(error: Error) -> AssetFailure {
    AssetFailure::Unreadable(error.to_string())
}

fn verify_hash(path: &Path, asset: &Asset) -> Result<(), AssetFailure> {
    match hash_file(path) {
        Ok(hash) if hash.eq_ignore_ascii_case(&asset.content_hash) => Ok(()),
        Ok(_) => Err(AssetFailure::Changed),
        Err(purloom_core::Error::Io(error)) => Err(io_failure(&error)),
        Err(error) => Err(AssetFailure::Unreadable(error.to_string())),
    }
}

fn checked_path(root: &Path, asset: &Asset) -> Result<PathBuf, AssetFailure> {
    let path = resolve(root, &asset.rel_path)?;
    verify_hash(&path, asset)?;
    Ok(path)
}

fn open_checked(path: &Path, asset: &Asset) -> Result<WavReader<BufReader<File>>, AssetFailure> {
    let file = File::open(path).map_err(|error| io_failure(&error))?;
    checked_header(BufReader::new(file), asset)
}

fn checked_header<R: Read>(inner: R, asset: &Asset) -> Result<WavReader<R>, AssetFailure> {
    let reader = WavReader::new(inner).map_err(unreadable)?;
    let spec = reader.spec();
    if spec.channels != asset.channels
        || spec.sample_rate != asset.sample_rate
        || spec.frames != asset.frames as u64
    {
        return Err(AssetFailure::Changed);
    }
    Ok(reader)
}

fn decode(path: &Path, asset: &Asset, rate: u32, budget: u64) -> Result<Pcm, AssetFailure> {
    decode_opened(&mut open_checked(path, asset)?, rate, budget)
}

fn decode_opened(
    reader: &mut WavReader<impl Read>,
    rate: u32,
    budget: u64,
) -> Result<Pcm, AssetFailure> {
    let spec = reader.spec();
    let kept_channels = usize::from(spec.channels.min(MAX_KEPT_CHANNELS));
    let output_samples =
        resampled_frames(spec.frames, spec.sample_rate, rate).saturating_mul(kept_channels as u64);
    let too_large = AssetFailure::TooLarge {
        needed: output_samples.saturating_mul(SAMPLE_BYTES),
        budget,
    };
    let mut samples = Vec::new();
    samples
        .try_reserve_exact(usize::try_from(output_samples).map_err(|_| too_large.clone())?)
        .map_err(|_| too_large)?;

    resample_channels(reader, rate, MAX_KEPT_CHANNELS, |chunk| {
        let start = samples.len();
        samples.extend_from_slice(chunk);
        for sample in &mut samples[start..] {
            if !sample.is_finite() {
                *sample = 0.0;
            }
        }
        Ok(())
    })
    .map_err(unreadable)?;

    Pcm::new(kept_channels as u8, samples.into_boxed_slice()).ok_or_else(|| {
        AssetFailure::Unreadable("the decoded samples are not a whole number of frames".to_owned())
    })
}

struct Cancellable<R, C> {
    inner: R,
    cancelled: C,
}

impl<R: Read, C: Fn() -> bool> Read for Cancellable<R, C> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if (self.cancelled)() {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        let count = buffer.len().min(VERIFY_CHUNK_BYTES);
        self.inner.read(&mut buffer[..count])
    }
}

pub struct VerifiedWav<C> {
    reader: WavReader<Cancellable<BufReader<io::Take<File>>, C>>,
    rate: u32,
}

impl<C: Fn() -> bool> VerifiedWav<C> {
    pub fn open(root: &Path, asset: &Asset, rate: u32, cancelled: C) -> Result<Self, AssetFailure> {
        if let Some(reason) = record_flaw(asset, rate) {
            return Err(AssetFailure::Unreadable(reason.to_owned()));
        }
        let path = resolve(root, &asset.rel_path)?;
        let metadata = path.metadata().map_err(|error| io_failure(&error))?;
        if !metadata.is_file() {
            return Err(AssetFailure::Unreadable("not a regular file".to_owned()));
        }
        if cancelled() {
            return Err(io_failure(&ErrorKind::ConnectionAborted.into()));
        }
        let mut file = Cancellable {
            inner: File::open(path).map_err(|error| io_failure(&error))?,
            cancelled,
        };
        let mut buffer = [0; VERIFY_CHUNK_BYTES];
        let mut hash = blake3::Hasher::new();
        loop {
            match file.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => {
                    hash.update(&buffer[..count]);
                }
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(error) => return Err(io_failure(&error)),
            }
        }
        if !hash
            .finalize()
            .to_hex()
            .as_str()
            .eq_ignore_ascii_case(&asset.content_hash)
        {
            return Err(AssetFailure::Changed);
        }
        file.inner
            .seek(SeekFrom::Start(0))
            .map_err(|error| io_failure(&error))?;
        let reader = checked_header(
            Cancellable {
                inner: BufReader::new(file.inner.take(u64::MAX)),
                cancelled: file.cancelled,
            },
            asset,
        )?;
        Ok(Self { reader, rate })
    }

    /// Opens one bounded library sample for audition; project assets must use `open` with their saved digest.
    pub fn open_library_sample(
        path: &Path,
        rate: u32,
        cancelled: C,
    ) -> Result<(Self, crate::WavSpec), AssetFailure> {
        if rate == 0 {
            return Err(AssetFailure::Unreadable(
                "the engine sample rate must be positive".to_owned(),
            ));
        }
        if cancelled() {
            return Err(io_failure(&ErrorKind::ConnectionAborted.into()));
        }
        let inspect = |meta: std::fs::Metadata| {
            if !meta.is_file() {
                return Err(AssetFailure::Unreadable("not a regular file".to_owned()));
            }
            if meta.len() > MAX_PROBE_ASSET_BYTES {
                return Err(AssetFailure::TooLarge {
                    needed: meta.len(),
                    budget: MAX_PROBE_ASSET_BYTES,
                });
            }
            Ok(meta.len())
        };
        let length = inspect(path.symlink_metadata().map_err(|e| io_failure(&e))?)?;
        let file = File::open(path).map_err(|e| io_failure(&e))?;
        if inspect(file.metadata().map_err(|e| io_failure(&e))?)? != length {
            return Err(AssetFailure::Changed);
        }
        let reader = WavReader::new(Cancellable {
            inner: BufReader::new(file.take(length)),
            cancelled,
        })
        .map_err(unreadable)?;
        let spec = reader.spec();
        if spec.frames == 0 {
            return Err(AssetFailure::Unreadable("empty sample".to_owned()));
        }
        Ok((Self { reader, rate }, spec))
    }

    pub fn channels(&self) -> u16 {
        self.reader.spec().channels.min(MAX_KEPT_CHANNELS)
    }

    pub fn total_frames(&self) -> u64 {
        let spec = self.reader.spec();
        resampled_frames(spec.frames, spec.sample_rate, self.rate)
    }

    pub fn decode(mut self, budget: u64) -> Result<Pcm, AssetFailure> {
        decode_opened(&mut self.reader, self.rate, budget)
    }

    pub fn render(mut self, sink: impl FnMut(&[f32]) -> crate::Result<()>) -> crate::Result<u64> {
        resample_channels(&mut self.reader, self.rate, MAX_KEPT_CHANNELS, sink)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::fs;
    use std::io::Cursor;

    use super::*;
    use crate::{encode_wav, Dither, OutputFormat};

    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Self {
            static SERIAL: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "purloom-verified-wav-{}-{}",
                std::process::id(),
                SERIAL.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn stored_wav() -> (Folder, Asset) {
        let folder = Folder::new();
        let bytes =
            encode_wav(&[0.5; 480], 1, 48_000, OutputFormat::Float32, Dither::None).unwrap();
        fs::write(folder.0.join("x.wav"), &bytes).unwrap();
        let asset = Asset {
            id: purloom_core::AssetId(1),
            rel_path: "x.wav".to_owned(),
            content_hash: blake3::hash(&bytes).to_hex().to_string(),
            channels: 1,
            sample_rate: 48_000,
            frames: 480,
        };
        (folder, asset)
    }

    #[cfg(unix)]
    fn cancelled_failure() -> AssetFailure {
        io_failure(&io::ErrorKind::ConnectionAborted.into())
    }

    #[cfg(unix)]
    fn unreadable_wav() -> (Folder, Asset) {
        use std::os::unix::fs::PermissionsExt;

        let (folder, asset) = stored_wav();
        fs::set_permissions(folder.0.join("x.wav"), fs::Permissions::from_mode(0o000)).unwrap();
        (folder, asset)
    }

    #[cfg(unix)]
    #[test]
    fn an_open_cancelled_before_the_file_is_opened_fails_as_cancelled() {
        let (folder, asset) = unreadable_wav();
        let opened = VerifiedWav::open(&folder.0, &asset, 48_000, || true);
        assert_eq!(opened.err(), Some(cancelled_failure()));
    }

    #[cfg(unix)]
    #[test]
    fn the_cancellation_check_runs_before_the_file_is_opened() {
        let (folder, asset) = unreadable_wav();
        let checks = Cell::new(0);
        let opened = VerifiedWav::open(&folder.0, &asset, 48_000, || {
            checks.set(checks.get() + 1);
            true
        });
        assert!(opened.is_err());
        assert!(checks.get() >= 1, "{}", checks.get());
    }

    #[test]
    fn an_open_that_is_never_cancelled_succeeds() {
        let (folder, asset) = stored_wav();
        let opened = VerifiedWav::open(&folder.0, &asset, 48_000, || false).unwrap();
        assert_eq!(opened.total_frames(), 480);
    }

    #[test]
    fn the_next_read_after_cancellation_leaves_the_rest_of_the_file_unread() {
        let cancelled = Cell::new(false);
        let mut reader = Cancellable {
            inner: Cursor::new(vec![1_u8; VERIFY_CHUNK_BYTES * 2]),
            cancelled: || cancelled.get(),
        };
        let mut buffer = vec![0_u8; VERIFY_CHUNK_BYTES * 2];
        assert_eq!(reader.read(&mut buffer).unwrap(), VERIFY_CHUNK_BYTES);
        cancelled.set(true);
        assert_eq!(
            reader.read(&mut buffer).unwrap_err().kind(),
            ErrorKind::ConnectionAborted
        );
        assert_eq!(reader.inner.position(), VERIFY_CHUNK_BYTES as u64);
    }
}
