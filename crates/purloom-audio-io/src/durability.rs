use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const HASH_CHUNK_BYTES: usize = 64 * 1024;
pub(crate) const TEMP_SUFFIX: &str = ".s2tmp";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteStep {
    StageCreate,
    StageWrite,
    StageSync,
    TargetRename,
    DirSync,
}

pub trait WriteHook {
    fn before(&mut self, step: WriteStep, staged: Option<&mut File>) -> io::Result<()>;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct NoopWriteHook;

impl WriteHook for NoopWriteHook {
    fn before(&mut self, _step: WriteStep, _staged: Option<&mut File>) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Debug)]
pub struct ParentDirectory {
    #[cfg(unix)]
    dir: File,
}

impl ParentDirectory {
    pub fn open(target: &Path) -> io::Result<Self> {
        #[cfg(unix)]
        {
            let parent = target
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));
            let dir = File::open(parent)?;
            Ok(Self { dir })
        }
        #[cfg(not(unix))]
        {
            let _ = target;
            Ok(Self {})
        }
    }

    pub fn sync(&self) -> io::Result<()> {
        #[cfg(unix)]
        {
            self.dir.sync_all()?;
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct StagedTemp {
    path: PathBuf,
    committed: bool,
}

impl StagedTemp {
    pub fn create_for(target: &Path) -> io::Result<(Self, File)> {
        static SERIAL: AtomicU64 = AtomicU64::new(0);

        let parent = target
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let name = target
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                io::Error::new(
                    ErrorKind::InvalidInput,
                    "staged target path must have a valid UTF-8 file name",
                )
            })?;

        let pid = std::process::id();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);

        for _ in 0..1_024 {
            let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
            let candidate = parent.join(format!(".{name}.{pid}-{nanos}-{serial}{TEMP_SUFFIX}"));
            match fs::symlink_metadata(&candidate) {
                Ok(_) => continue,
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(file) => {
                    return Ok((
                        Self {
                            path: candidate,
                            committed: false,
                        },
                        file,
                    ));
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }

        Err(io::Error::new(
            ErrorKind::AlreadyExists,
            "exhausted unique staged temporary file attempts",
        ))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn mark_committed(&mut self) {
        self.committed = true;
    }
}

impl Drop for StagedTemp {
    fn drop(&mut self) {
        if !self.committed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

struct HashingWriter<W> {
    inner: W,
    hasher: blake3::Hasher,
}

impl<W: Write> HashingWriter<W> {
    fn new(inner: W) -> Self {
        Self {
            inner,
            hasher: blake3::Hasher::new(),
        }
    }

    fn finish(self) -> String {
        self.hasher.finalize().to_hex().to_string()
    }
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(buf)?;
        if written > 0 {
            self.hasher.update(&buf[..written]);
        }
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

fn reject_non_regular_target(target: &Path) -> io::Result<()> {
    match fs::symlink_metadata(target) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_file() {
                Err(io::Error::new(
                    ErrorKind::InvalidInput,
                    "target path is a symlink or non-regular file",
                ))
            } else {
                Ok(())
            }
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

pub fn atomic_write_bytes(target: &Path, bytes: &[u8]) -> io::Result<()> {
    atomic_write_bytes_with(target, bytes, &mut NoopWriteHook)
}

pub fn atomic_write_bytes_with(
    target: &Path,
    bytes: &[u8],
    hook: &mut impl WriteHook,
) -> io::Result<()> {
    atomic_write_stream_with(target, |writer| writer.write_all(bytes), hook).map(|_| ())
}

pub fn atomic_write_stream_with<W>(
    target: &Path,
    write_fn: W,
    hook: &mut impl WriteHook,
) -> io::Result<String>
where
    W: FnOnce(&mut dyn Write) -> io::Result<()>,
{
    reject_non_regular_target(target)?;

    hook.before(WriteStep::StageCreate, None)?;
    let (mut staged, mut file) = StagedTemp::create_for(target)?;

    hook.before(WriteStep::StageWrite, Some(&mut file))?;
    let digest_hex = {
        let mut writer = HashingWriter::new(&mut file);
        write_fn(&mut writer)?;
        writer.flush()?;
        writer.finish()
    };

    hook.before(WriteStep::StageSync, Some(&mut file))?;
    file.sync_all()?;
    drop(file);

    hook.before(WriteStep::TargetRename, None)?;
    fs::rename(staged.path(), target)?;
    staged.mark_committed();

    hook.before(WriteStep::DirSync, None)?;
    ParentDirectory::open(target)?.sync()?;

    Ok(digest_hex)
}

pub fn is_regular_non_symlink(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(!meta.file_type().is_symlink() && meta.is_file()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

pub fn hash_regular_file_bounded(path: &Path, max_bytes: u64) -> io::Result<(u64, String)> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "path is a symlink or non-regular file",
        ));
    }
    if meta.len() > max_bytes {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "file exceeds maximum allowed size",
        ));
    }

    let mut file = File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = [0_u8; HASH_CHUNK_BYTES];
    let mut total: u64 = 0;

    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => {
                total = total.checked_add(count as u64).ok_or_else(|| {
                    io::Error::new(ErrorKind::InvalidData, "file byte count overflow")
                })?;
                if total > max_bytes {
                    return Err(io::Error::new(
                        ErrorKind::InvalidData,
                        "file exceeds maximum allowed size",
                    ));
                }
                hasher.update(&buffer[..count]);
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }

    Ok((total, hasher.finalize().to_hex().to_string()))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static SERIAL: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "purloom-durability-{label}-{}-{}",
                std::process::id(),
                SERIAL.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct FailAtStep {
        fail_on: WriteStep,
        write_partial: bool,
    }

    impl WriteHook for FailAtStep {
        fn before(&mut self, step: WriteStep, staged: Option<&mut File>) -> io::Result<()> {
            if step == WriteStep::StageSync && self.write_partial {
                if let Some(file) = staged {
                    file.write_all(b"partial-garbage")?;
                }
            }
            if step == self.fail_on {
                return Err(io::Error::other(format!("injected fault at {step:?}")));
            }
            Ok(())
        }
    }

    #[test]
    fn atomic_write_fault_injection_preserves_target_and_cleans_staged_temp() {
        let dir = TempDir::new("fault");
        let target = dir.0.join("data.bin");
        atomic_write_bytes(&target, b"committed-v1").unwrap();

        let foreign = dir.0.join(".data.bin.foreign.s2tmp");
        fs::write(&foreign, b"keep-me").unwrap();

        for step in [
            WriteStep::StageCreate,
            WriteStep::StageWrite,
            WriteStep::StageSync,
            WriteStep::TargetRename,
        ] {
            let mut hook = FailAtStep {
                fail_on: step,
                write_partial: step == WriteStep::StageSync,
            };
            let err = atomic_write_bytes_with(&target, b"uncommitted-v2", &mut hook).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::Other);
            assert_eq!(fs::read(&target).unwrap(), b"committed-v1");
            assert_eq!(fs::read(&foreign).unwrap(), b"keep-me");
            let temp_count = fs::read_dir(&dir.0)
                .unwrap()
                .filter_map(|e| e.ok())
                .filter(|e| e.file_name().to_string_lossy().ends_with(TEMP_SUFFIX))
                .count();
            assert_eq!(
                temp_count, 1,
                "only foreign temp should remain after {step:?}"
            );
        }
    }

    #[test]
    fn staged_temp_drop_only_removes_its_own_file() {
        let dir = TempDir::new("own-drop");
        let target = dir.0.join("target.bin");
        let foreign = dir.0.join(".target.bin.99999-0-0.s2tmp");
        fs::write(&foreign, b"foreign").unwrap();

        {
            let (staged, _file) = StagedTemp::create_for(&target).unwrap();
            assert!(staged.path().exists());
        }

        assert!(foreign.exists());
        let remaining: Vec<_> = fs::read_dir(&dir.0)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(remaining, vec![".target.bin.99999-0-0.s2tmp"]);
    }

    #[cfg(unix)]
    #[test]
    fn probes_and_atomic_writes_reject_symlinks_and_directories() {
        use std::os::unix::fs::symlink;

        let dir = TempDir::new("symlink");
        let real = dir.0.join("real.bin");
        fs::write(&real, b"hello").unwrap();
        let link = dir.0.join("link.bin");
        symlink(&real, &link).unwrap();
        let sub = dir.0.join("sub");
        fs::create_dir(&sub).unwrap();

        assert!(is_regular_non_symlink(&real).unwrap());
        assert!(!is_regular_non_symlink(&link).unwrap());
        assert!(!is_regular_non_symlink(&sub).unwrap());
        assert!(!is_regular_non_symlink(&dir.0.join("missing.bin")).unwrap());

        assert!(hash_regular_file_bounded(&link, 1024).is_err());
        assert!(hash_regular_file_bounded(&sub, 1024).is_err());
        assert!(atomic_write_bytes(&link, b"overwrite").is_err());
        assert_eq!(fs::read(&real).unwrap(), b"hello");
    }
}
