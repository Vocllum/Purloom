use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};

use purloom_core::Project;

use crate::import::{measure, place_recording, Staged, MEDIA_DIR};
use crate::wav_writer::CaptureWriter;
use crate::{ImportedWav, Result};

pub struct RecordingWav {
    writer: CaptureWriter<BufWriter<File>>,
    staged: Staged,
    folder: PathBuf,
}

pub struct PreparedRecording {
    staged: Staged,
    folder: PathBuf,
    wav: ImportedWav,
}

pub struct PublishedRecording {
    path: PathBuf,
    wav: Option<ImportedWav>,
}

impl RecordingWav {
    pub fn create(folder: &Path, rate: u32, channels: u16) -> Result<Self> {
        let dir = folder.join(MEDIA_DIR);
        fs::create_dir_all(&dir)?;
        let (staged, file) = Staged::create(&dir, "recording")?;
        let writer = CaptureWriter::new(BufWriter::new(file), rate, channels)?;
        Ok(Self {
            writer,
            staged,
            folder: folder.to_path_buf(),
        })
    }

    pub fn frames(&self) -> u64 {
        self.writer.frames()
    }

    pub fn write_frames(&mut self, samples: &[f32]) -> Result<()> {
        self.writer.write_frames(samples)
    }

    pub fn finish(self) -> Result<PreparedRecording> {
        let frames = self.frames();
        self.finish_prefix(frames)
    }

    /// Finalizes at most `frames` frames, removing any later samples before measuring the file.
    pub fn finish_prefix(self, frames: u64) -> Result<PreparedRecording> {
        let truncate = frames < self.frames();
        let (out, bytes) = self.writer.finish(frames)?;
        if truncate {
            out.get_ref().set_len(bytes)?;
        }
        out.get_ref().sync_all()?;
        drop(out);
        let wav = measure(&self.staged.path)?;
        Ok(PreparedRecording {
            staged: self.staged,
            folder: self.folder,
            wav,
        })
    }
}

impl PreparedRecording {
    pub fn publish(self, project: &Project) -> Result<PublishedRecording> {
        let mut wav = self.wav;
        wav.rel_path = place_recording(&self.staged, &self.folder.join(MEDIA_DIR), project)?;
        let path = self.folder.join(&wav.rel_path);
        Ok(PublishedRecording {
            path,
            wav: Some(wav),
        })
    }
}

impl PublishedRecording {
    pub fn wav(&self) -> &ImportedWav {
        self.wav.as_ref().expect("published recording")
    }

    pub fn keep(mut self) -> ImportedWav {
        self.wav.take().expect("published recording")
    }
}

impl Drop for PublishedRecording {
    fn drop(&mut self) {
        if self.wav.is_some() {
            let _ = fs::remove_file(&self.path);
        }
    }
}
