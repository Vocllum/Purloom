use std::cell::Cell;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use purloom_core::{
    hash_file, is_forbidden_character, is_reserved_device_name, path_key, Asset, AssetId, Command,
    Project, MAX_COMPONENT_BYTES,
};

use crate::{PyramidBuilder, Result, WavReader, WaveformPyramid};

pub(crate) const MEDIA_DIR: &str = "media";
const MAX_EXTENSION_BYTES: usize = 16;

thread_local! {
    static LISTINGS: Cell<usize> = const { Cell::new(0) };
    static HASHES: Cell<usize> = const { Cell::new(0) };
}

#[doc(hidden)]
pub fn import_counts() -> (usize, usize) {
    (LISTINGS.get(), HASHES.get())
}

#[derive(Clone, Debug, PartialEq)]
pub struct ImportedWav {
    pub rel_path: String,
    pub content_hash: String,
    pub channels: u16,
    pub sample_rate: u32,
    pub frames: i64,
    pub pyramid: WaveformPyramid,
    /// The project's asset that already holds this content at this path; apply [`ImportedWav::add_asset`] only when it is `None`.
    pub existing: Option<AssetId>,
}

impl ImportedWav {
    pub fn add_asset(&self) -> Command {
        Command::AddAsset {
            rel_path: self.rel_path.clone(),
            content_hash: self.content_hash.clone(),
            channels: self.channels,
            sample_rate: self.sample_rate,
            frames: self.frames,
        }
    }
}

/// Copies `source` into the project's media folder and measures it at its native rate; the caller applies [`ImportedWav::add_asset`].
pub fn import_wav(project_dir: &Path, source: &Path) -> Result<ImportedWav> {
    import_wav_into(project_dir, source, &Project::new())
}

pub fn import_wav_into(
    project_dir: &Path,
    source: &Path,
    project: &Project,
) -> Result<ImportedWav> {
    WavReader::new(BufReader::new(File::open(source)?))?;
    let media_dir = project_dir.join(MEDIA_DIR);
    fs::create_dir_all(&media_dir)?;
    let staged = Staged::copy_from(source, &media_dir)?;

    let mut wav = measure(&staged.path)?;
    let name = portable_name(source);
    (wav.rel_path, wav.existing) = place(staged, project_dir, project, &name, &wav.content_hash)?;
    Ok(wav)
}

pub(crate) fn measure(path: &Path) -> Result<ImportedWav> {
    let mut reader = WavReader::new(BufReader::new(File::open(path)?))?;
    let spec = reader.spec();
    let mut pyramid = PyramidBuilder::new(spec.channels);
    let frames = reader.stream(|chunk| {
        pyramid.push(chunk);
        Ok(())
    })?;
    let frames = i64::try_from(frames).map_err(|_| crate::Error::Malformed("audio too long"))?;
    Ok(ImportedWav {
        rel_path: String::new(),
        content_hash: hash_file(path)?,
        channels: spec.channels,
        sample_rate: spec.sample_rate,
        frames,
        pyramid: pyramid.finish(),
        existing: None,
    })
}

pub(crate) struct Staged {
    pub(crate) path: PathBuf,
}

impl Staged {
    fn copy_from(source: &Path, media_dir: &Path) -> Result<Self> {
        let (staged, mut target) = Self::create(media_dir, "import")?;
        io::copy(&mut File::open(source)?, &mut target)?;
        target.sync_all()?;
        Ok(staged)
    }

    pub(crate) fn create(media_dir: &Path, prefix: &str) -> Result<(Self, File)> {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = media_dir.join(format!(
                ".{prefix}-{}-{}.partial",
                std::process::id(),
                SERIAL.fetch_add(1, Ordering::Relaxed)
            ));
            let target = match File::create_new(&path) {
                Ok(file) => file,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.into()),
            };
            return Ok((Self { path }, target));
        }
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

struct Names<'a> {
    on_disk: HashMap<String, String>,
    in_project: HashMap<String, &'a Asset>,
}

impl<'a> Names<'a> {
    fn collect(media_dir: &Path, project: &'a Project) -> io::Result<Self> {
        LISTINGS.set(LISTINGS.get() + 1);
        let mut on_disk = HashMap::new();
        for entry in fs::read_dir(media_dir)? {
            if let Ok(name) = entry?.file_name().into_string() {
                on_disk.entry(path_key(&name)).or_insert(name);
            }
        }
        let in_project = project
            .assets()
            .values()
            .map(|asset| (path_key(&asset.rel_path), asset))
            .collect();
        Ok(Self {
            on_disk,
            in_project,
        })
    }

    fn asset(&self, candidate: &str) -> Option<&'a Asset> {
        let key = path_key(&format!("{MEDIA_DIR}/{candidate}"));
        self.in_project.get(&key).copied()
    }

    fn file(&self, candidate: &str) -> Option<&str> {
        self.on_disk.get(&path_key(candidate)).map(String::as_str)
    }
}

fn place(
    staged: Staged,
    project_dir: &Path,
    project: &Project,
    name: &str,
    content_hash: &str,
) -> Result<(String, Option<AssetId>)> {
    let media_dir = project_dir.join(MEDIA_DIR);
    let names = Names::collect(&media_dir, project)?;
    for attempt in 1u64.. {
        let candidate = numbered(name, attempt);
        if let Some(asset) = names.asset(&candidate) {
            if asset.content_hash == content_hash {
                let target = project_dir.join(&asset.rel_path);
                if let Some(folder) = target.parent() {
                    fs::create_dir_all(folder)?;
                }
                create_if_missing(&staged.path, &target)?;
                return Ok((asset.rel_path.clone(), Some(asset.id)));
            }
        } else if let Some(existing) = names.file(&candidate) {
            if hash_existing(&media_dir.join(existing))? == content_hash {
                return Ok((format!("{MEDIA_DIR}/{existing}"), None));
            }
        } else {
            match link_or_copy_new(&staged.path, &media_dir.join(&candidate)) {
                Ok(()) => return Ok((format!("{MEDIA_DIR}/{candidate}"), None)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
    unreachable!("u64 candidates exhausted")
}

pub(crate) fn place_recording(staged: &Staged, media: &Path, project: &Project) -> Result<String> {
    place_new_recording(staged, media, project, "Recording.wav")
}

pub(crate) fn place_new_recording(
    staged: &Staged,
    media: &Path,
    project: &Project,
    name: &str,
) -> Result<String> {
    let names = Names::collect(media, project)?;
    for attempt in 1u64.. {
        let candidate = numbered(name, attempt);
        if names.asset(&candidate).is_none() && names.file(&candidate).is_none() {
            match link_or_copy_new(&staged.path, &media.join(&candidate)) {
                Ok(()) => return Ok(format!("{MEDIA_DIR}/{candidate}")),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
    unreachable!("u64 candidates exhausted")
}

fn hash_existing(path: &Path) -> Result<String> {
    HASHES.set(HASHES.get() + 1);
    Ok(hash_file(path)?)
}

fn create_if_missing(from: &Path, to: &Path) -> io::Result<()> {
    match link_or_copy_new(from, to) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        result => result,
    }
}

fn link_or_copy_new(from: &Path, to: &Path) -> io::Result<()> {
    match fs::hard_link(from, to) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => {
            let mut target = File::create_new(to)?;
            let copied = File::open(from)
                .and_then(|mut source| io::copy(&mut source, &mut target))
                .and_then(|_| target.sync_all());
            if copied.is_err() {
                drop(target);
                let _ = fs::remove_file(to);
            }
            copied
        }
        result => result,
    }
}

fn portable_name(source: &Path) -> String {
    let name: String = source
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
        .chars()
        .map(|character| {
            if is_forbidden_character(character) || character == '/' {
                '_'
            } else {
                character
            }
        })
        .collect();
    // Windows drops trailing dots and spaces from names, so keep them out of stored paths.
    let name = name.trim_end_matches(['.', ' ']);
    if name.is_empty() {
        return "audio.wav".to_owned();
    }
    if is_reserved_device_name(name) {
        format!("_{name}")
    } else {
        name.to_owned()
    }
}

fn numbered(name: &str, attempt: u64) -> String {
    let (stem, extension) = match name.rfind('.') {
        Some(dot) if dot > 0 && name.len() - dot <= MAX_EXTENSION_BYTES => name.split_at(dot),
        _ => (name, ""),
    };
    let suffix = if attempt == 1 {
        String::new()
    } else {
        format!("-{attempt}")
    };
    let mut keep = stem
        .len()
        .min(MAX_COMPONENT_BYTES - suffix.len() - extension.len());
    while !stem.is_char_boundary(keep) {
        keep -= 1;
    }
    let kept = &stem[..keep];
    let kept = if suffix.is_empty() && extension.is_empty() {
        kept.trim_end_matches(['.', ' '])
    } else {
        kept
    };
    format!("{kept}{suffix}{extension}")
}
