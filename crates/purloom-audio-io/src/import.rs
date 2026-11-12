use std::fs::{self, File};
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use purloom_core::{hash_file, Command};

use crate::{PyramidBuilder, Result, WavReader, WaveformPyramid};

const MEDIA_DIR: &str = "media";
const MAX_NAME_BYTES: usize = 255;
const MAX_EXTENSION_BYTES: usize = 16;
const WINDOWS_FORBIDDEN: [char; 9] = ['<', '>', ':', '"', '/', '\\', '|', '?', '*'];
const WINDOWS_DEVICES: [&str; 30] = [
    "CON",
    "PRN",
    "AUX",
    "NUL",
    "COM0",
    "COM1",
    "COM2",
    "COM3",
    "COM4",
    "COM5",
    "COM6",
    "COM7",
    "COM8",
    "COM9",
    "LPT0",
    "LPT1",
    "LPT2",
    "LPT3",
    "LPT4",
    "LPT5",
    "LPT6",
    "LPT7",
    "LPT8",
    "LPT9",
    "COM\u{b9}",
    "COM\u{b2}",
    "COM\u{b3}",
    "LPT\u{b9}",
    "LPT\u{b2}",
    "LPT\u{b3}",
];

#[derive(Clone, Debug, PartialEq)]
pub struct ImportedWav {
    pub rel_path: String,
    pub content_hash: String,
    pub channels: u16,
    pub sample_rate: u32,
    pub frames: i64,
    pub pyramid: WaveformPyramid,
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
    WavReader::new(BufReader::new(File::open(source)?))?;
    let media_dir = project_dir.join(MEDIA_DIR);
    fs::create_dir_all(&media_dir)?;
    let staged = Staged::copy_from(source, &media_dir)?;

    let mut reader = WavReader::new(BufReader::new(File::open(&staged.path)?))?;
    let spec = reader.spec();
    let mut pyramid = PyramidBuilder::new(spec.channels);
    let frames = reader.stream(|chunk| {
        pyramid.push(chunk);
        Ok(())
    })?;
    let frames = i64::try_from(frames).map_err(|_| crate::Error::Malformed("audio too long"))?;
    let content_hash = hash_file(&staged.path)?;
    let file_name = place(staged, &media_dir, &portable_name(source), &content_hash)?;

    Ok(ImportedWav {
        rel_path: format!("{MEDIA_DIR}/{file_name}"),
        content_hash,
        channels: spec.channels,
        sample_rate: spec.sample_rate,
        frames,
        pyramid: pyramid.finish(),
    })
}

struct Staged {
    path: PathBuf,
}

impl Staged {
    fn copy_from(source: &Path, media_dir: &Path) -> Result<Self> {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = media_dir.join(format!(
                ".import-{}-{}.partial",
                std::process::id(),
                SERIAL.fetch_add(1, Ordering::Relaxed)
            ));
            let mut target = match File::create_new(&path) {
                Ok(file) => file,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.into()),
            };
            let staged = Self { path };
            io::copy(&mut File::open(source)?, &mut target)?;
            target.sync_all()?;
            return Ok(staged);
        }
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn place(staged: Staged, media_dir: &Path, name: &str, content_hash: &str) -> Result<String> {
    for attempt in 1u64.. {
        let candidate = numbered(name, attempt);
        let mut taken = existing_name(media_dir, &candidate)?;
        if taken.is_none() {
            match link_or_copy_new(&staged.path, &media_dir.join(&candidate)) {
                Ok(()) => return Ok(candidate),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    taken = existing_name(media_dir, &candidate)?;
                }
                Err(error) => return Err(error.into()),
            }
        }
        if let Some(existing) = taken {
            if hash_file(&media_dir.join(&existing))? == content_hash {
                return Ok(existing);
            }
        }
    }
    unreachable!("u64 candidates exhausted")
}

fn existing_name(media_dir: &Path, candidate: &str) -> io::Result<Option<String>> {
    let folded = candidate.to_lowercase();
    for entry in fs::read_dir(media_dir)? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        if name.to_lowercase() == folded {
            return Ok(Some(name));
        }
    }
    Ok(None)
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
            if character.is_control() || WINDOWS_FORBIDDEN.contains(&character) {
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
    let device = name.split('.').next().unwrap_or_default().trim_end();
    if WINDOWS_DEVICES
        .iter()
        .any(|reserved| reserved.eq_ignore_ascii_case(device))
    {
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
        .min(MAX_NAME_BYTES - suffix.len() - extension.len());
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
