use std::fs::{self, File};
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use purloom_core::{hash_file, Command};

use crate::{resample_to_project_rate, PyramidBuilder, Result, WavReader, WaveformPyramid};

const MEDIA_DIR: &str = "media";

#[derive(Clone, Debug, PartialEq)]
pub struct ImportedWav {
    pub rel_path: String,
    pub content_hash: String,
    pub channels: u16,
    pub frames: i64,
    pub source_rate: u32,
    pub pyramid: WaveformPyramid,
}

impl ImportedWav {
    pub fn add_asset(&self) -> Command {
        Command::AddAsset {
            rel_path: self.rel_path.clone(),
            content_hash: self.content_hash.clone(),
            channels: self.channels,
            frames: self.frames,
        }
    }
}

/// Copies `source` into the project's media folder and measures it; the caller applies [`ImportedWav::add_asset`].
pub fn import_wav(project_dir: &Path, source: &Path) -> Result<ImportedWav> {
    WavReader::new(BufReader::new(File::open(source)?))?;
    let media_dir = project_dir.join(MEDIA_DIR);
    fs::create_dir_all(&media_dir)?;
    let staged = Staged::copy_from(source, &media_dir)?;

    let mut reader = WavReader::new(BufReader::new(File::open(&staged.path)?))?;
    let spec = reader.spec();
    let mut pyramid = PyramidBuilder::new(spec.channels);
    let frames = resample_to_project_rate(&mut reader, |chunk| {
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
        frames,
        source_rate: spec.sample_rate,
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
    let (stem, extension) = match name.rfind('.') {
        Some(dot) if dot > 0 => name.split_at(dot),
        _ => (name, ""),
    };
    for attempt in 1u64.. {
        let candidate = if attempt == 1 {
            name.to_owned()
        } else {
            format!("{stem}-{attempt}{extension}")
        };
        let target = media_dir.join(&candidate);
        match link_or_copy_new(&staged.path, &target) {
            Ok(()) => return Ok(candidate),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                if hash_file(&target)? == content_hash {
                    return Ok(candidate);
                }
            }
            Err(error) => return Err(error.into()),
        }
    }
    unreachable!("u64 candidates exhausted")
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
    let name = source
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name: String = name
        .chars()
        .map(|character| match character {
            '\\' | '/' | ':' | '\0' => '_',
            other => other,
        })
        .collect();
    if name.is_empty() || name == "." || name == ".." {
        "audio.wav".to_owned()
    } else {
        name
    }
}
