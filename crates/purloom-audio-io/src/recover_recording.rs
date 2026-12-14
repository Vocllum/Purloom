use std::fs::{self, File, Metadata};
use std::io::{Read, Seek, Write};
use std::path::Path;

use purloom_core::Project;

use crate::import::{measure, place_new_recording, Staged, MEDIA_DIR};
use crate::wav_writer::recording_header;
use crate::{Error, ImportedWav, ParentDirectory, Result};

fn capture_name(path: &Path) -> bool {
    let Some((pid, serial)) = path
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix(".recording-"))
        .and_then(|name| name.strip_suffix(".partial"))
        .and_then(|name| name.split_once('-'))
    else {
        return false;
    };
    pid.parse::<u32>()
        .is_ok_and(|p| p != 0 && p.to_string() == pid)
        && serial.parse::<u64>().is_ok_and(|s| s.to_string() == serial)
}

fn ordinary(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    meta.is_file()
}

fn verify_same(before: &Metadata, now: &Metadata) -> Result<()> {
    let changed = Error::Malformed("recording changed during recovery");
    if !ordinary(now) || before.len() != now.len() || before.modified()? != now.modified()? {
        return Err(changed);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (before.dev(), before.ino()) != (now.dev(), now.ino()) {
            return Err(changed);
        }
    }
    Ok(())
}

fn checked_header(file: &mut File, len: u64) -> Result<(Vec<u8>, Vec<u8>, u64)> {
    let mut prefix = [0u8; 28];
    file.read_exact(&mut prefix)?;
    let channels = u16::from_le_bytes([prefix[22], prefix[23]]);
    let rate = u32::from_le_bytes([prefix[24], prefix[25], prefix[26], prefix[27]]);
    let empty = recording_header(rate, channels, 0)?;
    let mut actual = vec![0; empty.len()];
    actual[..prefix.len()].copy_from_slice(&prefix);
    file.read_exact(&mut actual[prefix.len()..])?;
    let bytes = len
        .checked_sub(actual.len() as u64)
        .ok_or(Error::Truncated)?;
    let stride = u64::from(channels) * 4;
    let frames = bytes / stride;
    if frames == 0 {
        return Err(Error::Malformed("no complete recording frames were saved"));
    }
    let repaired = recording_header(rate, channels, frames)?;
    if actual != empty && (actual != repaired || bytes != frames * stride) {
        return Err(Error::Malformed("not an intact recording header"));
    }
    Ok((actual, repaired, frames * stride))
}

fn copy_samples(file: &mut File, output: &mut File, mut bytes: u64) -> Result<()> {
    let mut buf = vec![0; 64 * 1024];
    while bytes != 0 {
        let n = bytes.min(buf.len() as u64) as usize;
        file.read_exact(&mut buf[..n])?;
        if buf[..n]
            .chunks_exact(4)
            .any(|s| !f32::from_le_bytes([s[0], s[1], s[2], s[3]]).is_finite())
        {
            return Err(Error::Malformed("non-finite recording samples"));
        }
        output.write_all(&buf[..n])?;
        bytes -= n as u64;
    }
    Ok(())
}

/// Rescues the complete on-disk frames of one explicitly chosen capture into a fresh WAV.
pub fn recover_recording_into(
    project_dir: &Path,
    source: &Path,
    project: &Project,
) -> Result<ImportedWav> {
    let before = fs::symlink_metadata(source)?;
    if !capture_name(source) || !ordinary(&before) {
        return Err(Error::Malformed("expected a regular interrupted recording"));
    }
    let mut file = File::open(source)?;
    verify_same(&before, &file.metadata()?)?;
    let (original, header, bytes) = checked_header(&mut file, before.len())?;
    let media = project_dir.join(MEDIA_DIR);
    fs::create_dir_all(&media)?;
    if !fs::symlink_metadata(&media)?.is_dir() {
        return Err(Error::Malformed("expected a local media directory"));
    }
    let (staged, mut output) = Staged::create(&media, "recovery")?;
    output.write_all(&header)?;
    copy_samples(&mut file, &mut output, bytes)?;
    output.sync_all()?;
    drop(output);
    let mut wav = measure(&staged.path)?;
    let mut final_header = header;
    file.rewind()?;
    file.read_exact(&mut final_header)?;
    if original != final_header {
        return Err(Error::Malformed("recording changed during recovery"));
    }
    verify_same(&before, &file.metadata()?)?;
    verify_same(&before, &fs::symlink_metadata(source)?)?;
    let parent = ParentDirectory::open(&staged.path)?;
    wav.rel_path = place_new_recording(&staged, &media, project, "Recovered Recording.wav")?;
    parent.sync()?;
    Ok(wav)
}
