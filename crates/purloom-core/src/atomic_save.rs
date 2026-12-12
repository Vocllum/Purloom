use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::{check_file_len, MAX_PROJECT_FILE_BYTES};
use crate::{save_to_string, Project, Result};

const DEFAULT_LOCK_TIMEOUT: Duration = Duration::from_secs(5);
const STALE_EMPTY_LOCK_AGE: Duration = Duration::from_secs(60);
const MAX_STALE_RECLAIMS: usize = 8;

fn in_process_locks() -> &'static (Mutex<BTreeSet<PathBuf>>, Condvar) {
    static LOCKS: OnceLock<(Mutex<BTreeSet<PathBuf>>, Condvar)> = OnceLock::new();
    LOCKS.get_or_init(|| (Mutex::new(BTreeSet::new()), Condvar::new()))
}

fn lock_key(path: &Path) -> PathBuf {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let canonical_parent = fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
    match path.file_name() {
        Some(name) => canonical_parent.join(name),
        None => path.to_path_buf(),
    }
}

fn save_target(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| lock_key(path))
}

struct InProcessLock {
    key: PathBuf,
}

impl InProcessLock {
    fn acquire(path: &Path) -> Self {
        let key = lock_key(path);
        let (mutex, condvar) = in_process_locks();
        let mut held = mutex.lock().unwrap_or_else(|err| err.into_inner());
        while !held.insert(key.clone()) {
            held = condvar.wait(held).unwrap_or_else(|err| err.into_inner());
        }
        Self { key }
    }
}

impl Drop for InProcessLock {
    fn drop(&mut self) {
        let (mutex, condvar) = in_process_locks();
        let mut held = mutex.lock().unwrap_or_else(|err| err.into_inner());
        held.remove(&self.key);
        condvar.notify_all();
    }
}

fn lock_token() -> io::Result<String> {
    static SERIAL: AtomicU64 = AtomicU64::new(0);
    let now_ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos();
    let nonce = SERIAL.fetch_add(1, Ordering::Relaxed);
    Ok(format!(
        "pid={}\ntime_ns={now_ns}\nnonce={nonce}\n",
        std::process::id()
    ))
}

fn parse_lock_pid(contents: &str) -> Option<u32> {
    contents
        .lines()
        .find_map(|line| line.strip_prefix("pid=")?.trim().parse::<u32>().ok())
}

#[cfg(windows)]
fn is_process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    if pid == std::process::id() {
        return true;
    }
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const STILL_ACTIVE: u32 = 259;
    const ERROR_ACCESS_DENIED: u32 = 5;
    type Handle = *mut core::ffi::c_void;

    extern "system" {
        fn OpenProcess(dw_desired_access: u32, b_inherit_handle: i32, dw_process_id: u32)
            -> Handle;
        fn GetExitCodeProcess(h_process: Handle, lp_exit_code: *mut u32) -> i32;
        fn CloseHandle(h_object: Handle) -> i32;
        fn GetLastError() -> u32;
    }

    // SAFETY: Standard Win32 kernel32 process query calls with a valid output pointer and handle close.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return GetLastError() == ERROR_ACCESS_DENIED;
        }
        let mut exit_code: u32 = 0;
        let ok = GetExitCodeProcess(handle, &mut exit_code);
        CloseHandle(handle);
        ok != 0 && exit_code == STILL_ACTIVE
    }
}

#[cfg(unix)]
fn is_process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    if pid == std::process::id() {
        return true;
    }
    let Ok(raw_pid) = i32::try_from(pid) else {
        return false;
    };
    extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    // SAFETY: kill(pid, 0) sends no signal and only checks process existence.
    let rc = unsafe { kill(raw_pid, 0) };
    if rc == 0 {
        return true;
    }
    io::Error::last_os_error().kind() == ErrorKind::PermissionDenied
}

#[cfg(not(any(windows, unix)))]
fn is_process_alive(_pid: u32) -> bool {
    true
}

fn try_reclaim_stale_lock(lock_path: &Path) -> io::Result<bool> {
    let meta = match fs::symlink_metadata(lock_path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(true),
        Err(error) => return Err(error),
    };
    if meta.file_type().is_symlink() {
        return Err(io::Error::new(
            ErrorKind::AlreadyExists,
            "refusing pre-existing save lock symlink",
        ));
    }
    let contents = match fs::read_to_string(lock_path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(true),
        Err(_) => return Ok(false),
    };
    let is_stale = if let Some(pid) = parse_lock_pid(&contents) {
        !is_process_alive(pid)
    } else {
        meta.modified()
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age >= STALE_EMPTY_LOCK_AGE)
    };
    if is_stale {
        remove_if_present(lock_path)?;
        return Ok(true);
    }
    Ok(false)
}

pub(crate) struct SaveLock {
    lock_path: PathBuf,
    token: String,
    target: PathBuf,
    _in_process: InProcessLock,
}

impl SaveLock {
    fn acquire(path: &Path, timeout: Duration) -> io::Result<Self> {
        let target = save_target(path);
        let in_process = InProcessLock::acquire(&target);
        let lock_path = suffixed_path(&target, ".lock");
        let start = Instant::now();
        let mut backoff_ms = 1_u64;
        let mut reclaims = 0_usize;
        loop {
            if let Ok(meta) = fs::symlink_metadata(&lock_path) {
                if meta.file_type().is_symlink() {
                    return Err(io::Error::new(
                        ErrorKind::AlreadyExists,
                        "refusing pre-existing save lock symlink",
                    ));
                }
            }
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&lock_path)
            {
                Ok(mut file) => {
                    let token = lock_token()?;
                    if let Err(error) = file.write_all(token.as_bytes()).and_then(|()| file.flush())
                    {
                        drop(file);
                        let _ = remove_if_present(&lock_path);
                        return Err(error);
                    }
                    drop(file);
                    return Ok(Self {
                        lock_path,
                        token,
                        target,
                        _in_process: in_process,
                    });
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                    if reclaims < MAX_STALE_RECLAIMS && try_reclaim_stale_lock(&lock_path)? {
                        reclaims += 1;
                        continue;
                    }
                    let elapsed = start.elapsed();
                    if elapsed >= timeout {
                        return Err(io::Error::new(
                            ErrorKind::WouldBlock,
                            "project save lock is busy",
                        ));
                    }
                    let remaining = timeout.saturating_sub(elapsed);
                    std::thread::sleep(Duration::from_millis(backoff_ms).min(remaining));
                    backoff_ms = (backoff_ms * 2).min(25);
                }
                Err(error) => return Err(error),
            }
        }
    }
}

impl SaveLock {
    fn target(&self) -> &Path {
        &self.target
    }
}

impl Drop for SaveLock {
    fn drop(&mut self) {
        if fs::read_to_string(&self.lock_path).ok().as_deref() == Some(self.token.as_str()) {
            let _ = remove_if_present(&self.lock_path);
        }
    }
}

pub(crate) fn with_save_lock<T>(path: &Path, action: impl FnOnce(&Path) -> Result<T>) -> Result<T> {
    let lock = SaveLock::acquire(path, DEFAULT_LOCK_TIMEOUT)?;
    action(lock.target())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SaveStep {
    DataTempCreate,
    DataWrite,
    DataSync,
    BackupTempCreate,
    BackupWrite,
    BackupSync,
    PreviousBackupTempCreate,
    PreviousBackupWrite,
    PreviousBackupSync,
    BackupRename,
    TargetRename,
    #[cfg(unix)]
    DirectorySync,
}

trait SaveSteps {
    fn before(&mut self, step: SaveStep, destination: Option<&mut File>) -> io::Result<()>;
}

struct FileSystemSteps;

impl SaveSteps for FileSystemSteps {
    fn before(&mut self, _step: SaveStep, _destination: Option<&mut File>) -> io::Result<()> {
        Ok(())
    }
}

struct ParentDirectory {
    #[cfg(unix)]
    file: File,
}

impl ParentDirectory {
    fn open(path: &Path) -> io::Result<Self> {
        #[cfg(unix)]
        let file = File::open(
            path.parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new(".")),
        )?;
        #[cfg(not(unix))]
        let _ = path;
        Ok(Self {
            #[cfg(unix)]
            file,
        })
    }

    fn sync(&self) -> io::Result<()> {
        #[cfg(unix)]
        self.file.sync_all()?;
        Ok(())
    }
}

fn is_regular_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_file())
}

fn is_absent_or_regular_file(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Ok(meta) => meta.file_type().is_file(),
        Err(error) => error.kind() == ErrorKind::NotFound,
    }
}

fn is_valid_project_file(path: &Path) -> bool {
    if !is_regular_file(path) {
        return false;
    }
    let Ok(source) = super::read_project_source(path) else {
        return false;
    };
    matches!(
        super::load_from_str(&source),
        Ok(_) | Err(crate::Error::UnsupportedVersion { .. })
    )
}

struct SaveTransaction<'a> {
    path: &'a Path,
    backup: PathBuf,
    protect_valid_backup: bool,
    temporary_paths: Vec<PathBuf>,
    target_existed: bool,
    backup_replaced: bool,
    target_replaced: bool,
    target_hash: Option<[u8; 32]>,
    previous_backup: Option<PathBuf>,
    rollback_target: Option<PathBuf>,
    directory: ParentDirectory,
}

impl<'a> SaveTransaction<'a> {
    fn new(path: &'a Path, protect_valid_backup: bool) -> io::Result<Self> {
        Ok(Self {
            path,
            backup: suffixed_path(path, ".bak"),
            protect_valid_backup,
            temporary_paths: Vec::new(),
            target_existed: false,
            backup_replaced: false,
            target_replaced: false,
            target_hash: None,
            previous_backup: None,
            rollback_target: None,
            directory: ParentDirectory::open(path)?,
        })
    }

    fn create_temp(&mut self, role: &str) -> io::Result<(PathBuf, File)> {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        for _ in 0..128 {
            let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
            let path = suffixed_path(
                self.path,
                &format!(".{}-{nonce}-{serial}.{role}.tmp", std::process::id()),
            );
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => {
                    self.temporary_paths.push(path.clone());
                    return Ok((path, file));
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            ErrorKind::AlreadyExists,
            "could not create a unique project temporary file",
        ))
    }

    fn stage_copy(
        &mut self,
        source: &Path,
        role: &str,
        stages: [SaveStep; 3],
        steps: &mut impl SaveSteps,
    ) -> io::Result<PathBuf> {
        let mut source = File::open(source)?;
        steps.before(stages[0], None)?;
        let (path, mut destination) = self.create_temp(role)?;
        steps.before(stages[1], Some(&mut destination))?;
        io::copy(&mut source, &mut destination)?;
        steps.before(stages[2], None)?;
        destination.sync_all()?;
        Ok(path)
    }

    fn run(&mut self, serialized: &str, steps: &mut impl SaveSteps) -> io::Result<()> {
        steps.before(SaveStep::DataTempCreate, None)?;
        let (data_path, mut data) = self.create_temp("data")?;
        steps.before(SaveStep::DataWrite, Some(&mut data))?;
        data.write_all(serialized.as_bytes())?;
        steps.before(SaveStep::DataSync, None)?;
        data.sync_all()?;
        drop(data);

        self.target_existed = path_exists(self.path)?;
        if self.target_existed {
            let preserve_good_backup = self.protect_valid_backup
                && !is_valid_project_file(self.path)
                && is_valid_project_file(&self.backup);
            if preserve_good_backup {
                // Keep a rollback copy of the existing target without clobbering a valid .bak.
                if let Ok(staged) = self.stage_copy(
                    self.path,
                    "target-rollback",
                    [
                        SaveStep::BackupTempCreate,
                        SaveStep::BackupWrite,
                        SaveStep::BackupSync,
                    ],
                    steps,
                ) {
                    self.rollback_target = Some(staged);
                }
            } else {
                let backup_path = self.stage_copy(
                    self.path,
                    "backup",
                    [
                        SaveStep::BackupTempCreate,
                        SaveStep::BackupWrite,
                        SaveStep::BackupSync,
                    ],
                    steps,
                )?;
                if path_exists(&self.backup)? {
                    self.previous_backup = Some(self.stage_copy(
                        &self.backup.clone(),
                        "previous-backup",
                        [
                            SaveStep::PreviousBackupTempCreate,
                            SaveStep::PreviousBackupWrite,
                            SaveStep::PreviousBackupSync,
                        ],
                        steps,
                    )?);
                }
                steps.before(SaveStep::BackupRename, None)?;
                fs::rename(&backup_path, &self.backup)?;
                self.backup_replaced = true;
            }
        }
        steps.before(SaveStep::TargetRename, None)?;
        let written_hash = *blake3::hash(serialized.as_bytes()).as_bytes();
        fs::rename(&data_path, self.path)?;
        self.target_replaced = true;
        self.target_hash = Some(written_hash);
        #[cfg(unix)]
        {
            steps.before(SaveStep::DirectorySync, None)?;
            self.directory.sync()?;
        }
        Ok(())
    }

    fn rotate_backup_generations(&self) {
        if !self.backup_replaced {
            return;
        }
        let Some(previous) = &self.previous_backup else {
            return;
        };
        let bak1 = suffixed_path(self.path, ".bak.1");
        let bak2 = suffixed_path(self.path, ".bak.2");
        if self.protect_valid_backup
            && is_valid_project_file(&bak1)
            && !is_valid_project_file(previous)
        {
            return;
        }
        if is_regular_file(&bak1) && is_absent_or_regular_file(&bak2) {
            let _ = fs::rename(&bak1, &bak2);
        }
        if is_absent_or_regular_file(&bak1) {
            let _ = fs::rename(previous, &bak1);
            let _ = self.directory.sync();
        }
    }

    fn rollback(&mut self) -> io::Result<()> {
        if self.target_replaced {
            if let Some(expected_hash) = self.target_hash {
                let mut current = File::open(self.path)?;
                let mut hasher = blake3::Hasher::new();
                hasher.update_reader(&mut current)?;
                if hasher.finalize().as_bytes() != &expected_hash {
                    return Err(io::Error::other(
                        "target file changed externally before rollback",
                    ));
                }
            }
            if self.target_existed {
                if let Some(rollback_target) = &self.rollback_target {
                    fs::rename(rollback_target, self.path)?;
                } else {
                    fs::rename(&self.backup, self.path)?;
                }
            } else {
                fs::remove_file(self.path)?;
            }
        }
        if self.backup_replaced {
            match &self.previous_backup {
                Some(previous) => fs::rename(previous, &self.backup)?,
                None => remove_if_present(&self.backup)?,
            }
        }
        if self.target_replaced || self.backup_replaced {
            self.directory.sync()?;
        }
        Ok(())
    }

    fn cleanup(&self) -> io::Result<()> {
        for path in &self.temporary_paths {
            remove_if_present(path)?;
        }
        Ok(())
    }

    fn recover(&mut self, original: io::Error) -> io::Error {
        if let Err(error) = self.rollback() {
            return io::Error::other(format!("{original}; project rollback failed: {error}"));
        }
        if let Err(error) = self.cleanup() {
            return io::Error::other(format!(
                "{original}; temporary file cleanup failed: {error}"
            ));
        }
        original
    }
}

fn save_serialized_unlocked(
    serialized: &str,
    limit: u64,
    path: &Path,
    protect_valid_backup: bool,
    steps: &mut impl SaveSteps,
) -> Result<()> {
    check_file_len(serialized.len() as u64, limit)?;
    sweep_dead_temp_files(path);
    let mut transaction = SaveTransaction::new(path, protect_valid_backup)?;
    if let Err(error) = transaction.run(serialized, steps) {
        return Err(transaction.recover(error).into());
    }
    transaction.rotate_backup_generations();
    if let Err(error) = transaction.cleanup() {
        return Err(transaction.recover(error).into());
    }
    Ok(())
}

#[cfg(test)]
fn save_serialized(
    serialized: &str,
    limit: u64,
    path: &Path,
    steps: &mut impl SaveSteps,
) -> Result<()> {
    check_file_len(serialized.len() as u64, limit)?;
    with_save_lock(path, |target| {
        save_serialized_unlocked(serialized, limit, target, true, steps)
    })
}

#[cfg(test)]
fn save_atomic_with(project: &Project, path: &Path, steps: &mut impl SaveSteps) -> Result<()> {
    crate::validate_project(project)?;
    save_serialized(
        &save_to_string(project),
        MAX_PROJECT_FILE_BYTES,
        path,
        steps,
    )
}

pub(super) fn save_atomic_unlocked(project: &Project, path: &Path) -> Result<()> {
    save_serialized_unlocked(
        &save_to_string(project),
        MAX_PROJECT_FILE_BYTES,
        path,
        true,
        &mut FileSystemSteps,
    )
}

pub(super) fn save_text_unlocked(serialized: &str, path: &Path) -> Result<()> {
    save_serialized_unlocked(
        serialized,
        MAX_PROJECT_FILE_BYTES,
        path,
        false,
        &mut FileSystemSteps,
    )
}

fn is_dead_temp_of(file: &str, target: &str) -> bool {
    let Some(rest) = file
        .strip_prefix(target)
        .and_then(|rest| rest.strip_prefix('.'))
        .and_then(|rest| rest.strip_suffix(".tmp"))
    else {
        return false;
    };
    let Some((ids, role)) = rest.split_once('.') else {
        return false;
    };
    if !matches!(
        role,
        "data" | "backup" | "previous-backup" | "target-rollback"
    ) {
        return false;
    }
    let parts: Vec<&str> = ids.split('-').collect();
    let [pid, nonce, serial] = parts[..] else {
        return false;
    };
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    digits(nonce) && digits(serial) && pid.parse::<u32>().is_ok_and(|pid| !is_process_alive(pid))
}

fn sweep_dead_temp_files(path: &Path) {
    let Some(target) = path.file_name().and_then(|name| name.to_str()) else {
        return;
    };
    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let is_stale = entry
            .file_name()
            .to_str()
            .is_some_and(|file| is_dead_temp_of(file, target));
        if is_stale && entry.file_type().is_ok_and(|kind| kind.is_file()) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn path_exists(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn suffixed_path(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{save_atomic, Error, InvariantViolation};

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            static SERIAL: AtomicU64 = AtomicU64::new(0);
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "purloom-atomic-save-{}-{nonce}-{}",
                std::process::id(),
                SERIAL.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn entries(&self) -> Vec<std::ffi::OsString> {
            let mut entries: Vec<_> = fs::read_dir(&self.0)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            entries.sort();
            entries
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct FailAt {
        step: SaveStep,
        fired: bool,
        partial_write: bool,
    }

    impl FailAt {
        fn new(step: SaveStep) -> Self {
            Self {
                step,
                fired: false,
                partial_write: false,
            }
        }
    }

    impl SaveSteps for FailAt {
        fn before(&mut self, step: SaveStep, destination: Option<&mut File>) -> io::Result<()> {
            if step == self.step {
                self.fired = true;
                if let Some(destination) = destination {
                    destination.write_all(b"partial stage bytes")?;
                    self.partial_write = true;
                }
                return Err(io::Error::other(format!("injected failure at {step:?}")));
            }
            Ok(())
        }
    }

    fn assert_failure_preserves_files(step: SaveStep) {
        let directory = TestDirectory::new();
        let path = directory.0.join("project.purloom");
        let backup = suffixed_path(&path, ".bak");
        let target_bytes = b"original target\0bytes";
        let backup_bytes = b"older backup\0bytes";
        fs::write(&path, target_bytes).unwrap();
        fs::write(&backup, backup_bytes).unwrap();
        let entries = directory.entries();
        let mut fail = FailAt::new(step);

        assert!(save_atomic_with(&Project::new(), &path, &mut fail).is_err());

        assert!(fail.fired);
        assert_eq!(fs::read(&path).unwrap(), target_bytes);
        assert_eq!(fs::read(&backup).unwrap(), backup_bytes);
        assert_eq!(directory.entries(), entries);
        assert_eq!(
            fail.partial_write,
            matches!(
                step,
                SaveStep::DataWrite | SaveStep::BackupWrite | SaveStep::PreviousBackupWrite
            )
        );
    }

    macro_rules! failure_test {
        ($name:ident, $step:ident) => {
            #[test]
            fn $name() {
                assert_failure_preserves_files(SaveStep::$step);
            }
        };
    }

    failure_test!(data_temp_create_failure_is_atomic, DataTempCreate);
    failure_test!(data_partial_write_failure_is_atomic, DataWrite);
    failure_test!(data_sync_failure_is_atomic, DataSync);
    failure_test!(backup_temp_create_failure_is_atomic, BackupTempCreate);
    failure_test!(backup_partial_write_failure_is_atomic, BackupWrite);
    failure_test!(backup_sync_failure_is_atomic, BackupSync);
    failure_test!(
        previous_backup_create_failure_is_atomic,
        PreviousBackupTempCreate
    );
    failure_test!(
        previous_backup_partial_write_failure_is_atomic,
        PreviousBackupWrite
    );
    failure_test!(previous_backup_sync_failure_is_atomic, PreviousBackupSync);
    failure_test!(backup_rename_failure_is_atomic, BackupRename);
    failure_test!(target_rename_failure_is_atomic, TargetRename);
    #[cfg(unix)]
    failure_test!(directory_sync_failure_is_atomic, DirectorySync);

    #[test]
    fn target_rename_failure_restores_an_initially_absent_backup() {
        let directory = TestDirectory::new();
        let path = directory.0.join("project.purloom");
        fs::write(&path, b"original target").unwrap();
        let entries = directory.entries();
        let mut fail = FailAt::new(SaveStep::TargetRename);

        assert!(save_atomic_with(&Project::new(), &path, &mut fail).is_err());

        assert!(fail.fired);
        assert_eq!(fs::read(&path).unwrap(), b"original target");
        assert_eq!(directory.entries(), entries);
    }

    #[cfg(unix)]
    #[test]
    fn directory_sync_failure_restores_an_initially_absent_target() {
        let directory = TestDirectory::new();
        let path = directory.0.join("project.purloom");
        let backup = suffixed_path(&path, ".bak");
        fs::write(&backup, b"older backup").unwrap();
        let entries = directory.entries();
        let mut fail = FailAt::new(SaveStep::DirectorySync);

        assert!(save_atomic_with(&Project::new(), &path, &mut fail).is_err());

        assert!(fail.fired);
        assert!(!path.exists());
        assert_eq!(fs::read(&backup).unwrap(), b"older backup");
        assert_eq!(directory.entries(), entries);
    }

    #[test]
    fn a_serialization_over_the_limit_is_refused_before_any_file_changes() {
        let directory = TestDirectory::new();
        let path = directory.0.join("project.purloom");
        fs::write(&path, b"original target").unwrap();
        let entries = directory.entries();
        let text = save_to_string(&Project::new());
        let limit = text.len() as u64;

        let refusal = save_serialized(&text, limit - 1, &path, &mut FileSystemSteps);

        assert!(matches!(
            refusal,
            Err(Error::InvariantViolation(InvariantViolation::FileSize))
        ));
        assert_eq!(fs::read(&path).unwrap(), b"original target");
        assert_eq!(directory.entries(), entries);
        save_serialized(&text, limit, &path, &mut FileSystemSteps).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
    }

    #[test]
    fn concurrent_save_waits_for_directory_sync_failure_rollback_before_committing() {
        use std::sync::mpsc;

        struct SyncWaitSteps {
            entered: mpsc::Sender<()>,
            proceed: mpsc::Receiver<()>,
        }

        impl SaveSteps for SyncWaitSteps {
            fn before(
                &mut self,
                step: SaveStep,
                _destination: Option<&mut File>,
            ) -> io::Result<()> {
                #[cfg(unix)]
                if step == SaveStep::DirectorySync {
                    let _ = self.entered.send(());
                    let _ = self.proceed.recv();
                    return Err(io::Error::other("injected directory sync failure"));
                }
                #[cfg(not(unix))]
                if step == SaveStep::TargetRename {
                    let _ = self.entered.send(());
                    let _ = self.proceed.recv();
                    return Err(io::Error::other("injected target rename failure"));
                }
                Ok(())
            }
        }

        let directory = TestDirectory::new();
        let path = directory.0.join("project.purloom");
        let mut initial = Project::new();
        initial.add_track("Initial").unwrap();
        save_atomic(&initial, &path).unwrap();

        let mut writer_a_project = Project::new();
        writer_a_project.add_track("Writer A").unwrap();
        let mut writer_b_project = Project::new();
        writer_b_project.add_track("Writer B").unwrap();
        let expected_b = save_to_string(&writer_b_project);

        let (entered_tx, entered_rx) = mpsc::channel();
        let (proceed_tx, proceed_rx) = mpsc::channel();
        let path_a = path.clone();
        let handle_a = std::thread::spawn(move || {
            let mut steps = SyncWaitSteps {
                entered: entered_tx,
                proceed: proceed_rx,
            };
            save_atomic_with(&writer_a_project, &path_a, &mut steps)
        });

        entered_rx.recv().unwrap();

        let path_b = path.clone();
        let handle_b = std::thread::spawn(move || save_atomic(&writer_b_project, &path_b));

        // Give writer B a brief moment to reach the lock and block on writer A.
        std::thread::sleep(Duration::from_millis(30));
        proceed_tx.send(()).unwrap();

        assert!(handle_a.join().unwrap().is_err());
        handle_b.join().unwrap().unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), expected_b);
        assert!(!suffixed_path(&path, ".lock").exists());
    }

    #[cfg(unix)]
    #[test]
    fn rollback_refuses_to_clobber_target_if_lock_was_bypassed_externally() {
        struct BypassLockAndFailSync {
            lock_path: PathBuf,
            target_path: PathBuf,
            external_bytes: String,
        }

        impl SaveSteps for BypassLockAndFailSync {
            fn before(
                &mut self,
                step: SaveStep,
                _destination: Option<&mut File>,
            ) -> io::Result<()> {
                if step == SaveStep::DirectorySync {
                    let _ = remove_if_present(&self.lock_path);
                    fs::write(&self.target_path, &self.external_bytes)?;
                    return Err(io::Error::other("injected directory sync failure"));
                }
                Ok(())
            }
        }

        let directory = TestDirectory::new();
        let path = directory.0.join("project.purloom");
        let mut p1 = Project::new();
        p1.add_track("One").unwrap();
        save_atomic(&p1, &path).unwrap();

        let mut p2 = Project::new();
        p2.add_track("Two").unwrap();
        let mut p3 = Project::new();
        p3.add_track("Three").unwrap();
        let external_bytes = save_to_string(&p3);

        let mut steps = BypassLockAndFailSync {
            lock_path: suffixed_path(&path, ".lock"),
            target_path: path.clone(),
            external_bytes: external_bytes.clone(),
        };
        assert!(save_atomic_with(&p2, &path, &mut steps).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), external_bytes);
    }

    #[test]
    fn stale_lock_from_dead_pid_is_reclaimed_immediately() {
        let directory = TestDirectory::new();
        let path = directory.0.join("project.purloom");
        let lock_path = suffixed_path(&path, ".lock");

        // Find a guaranteed-dead PID so this test never collides with a live process.
        let dead_pid = (999_996_u32..)
            .step_by(4)
            .find(|&pid| !is_process_alive(pid))
            .expect("dead PID available");
        fs::write(&lock_path, format!("pid={dead_pid}\ntime_ns=1\nnonce=1\n")).unwrap();

        let mut project = Project::new();
        project.add_track("Recovered").unwrap();
        let started = Instant::now();
        save_atomic(&project, &path).unwrap();

        assert!(
            started.elapsed() < Duration::from_secs(1),
            "stale lock took {:?} instead of reclaiming immediately",
            started.elapsed()
        );
        assert!(!lock_path.exists());
        assert_eq!(fs::read_to_string(&path).unwrap(), save_to_string(&project));
    }

    #[test]
    fn live_pid_lock_is_not_reclaimed_and_times_out_with_would_block() {
        let directory = TestDirectory::new();
        let path = directory.0.join("project.purloom");
        let lock_path = suffixed_path(&path, ".lock");
        let live_token = format!("pid={}\ntime_ns=1\nnonce=1\n", std::process::id());
        fs::write(&lock_path, &live_token).unwrap();

        let err = SaveLock::acquire(&path, Duration::from_millis(40))
            .err()
            .expect("live PID lock must block");
        assert_eq!(err.kind(), ErrorKind::WouldBlock);
        assert_eq!(fs::read_to_string(&lock_path).unwrap(), live_token);
    }

    fn dead_pid() -> u32 {
        (999_996_u32..)
            .step_by(4)
            .find(|&pid| !is_process_alive(pid))
            .expect("dead PID available")
    }

    #[test]
    fn a_dead_process_temp_file_is_swept_by_the_next_save() {
        let directory = TestDirectory::new();
        let path = directory.0.join("project.purloom");
        let dead = dead_pid();
        let stale: Vec<PathBuf> = ["data", "backup", "previous-backup", "target-rollback"]
            .iter()
            .map(|role| suffixed_path(&path, &format!(".{dead}-1-0.{role}.tmp")))
            .collect();
        let alive = suffixed_path(&path, &format!(".{}-1-0.data.tmp", std::process::id()));
        let other_target = directory
            .0
            .join(format!("other.purloom.{dead}-1-0.data.tmp"));
        let fixed_name = suffixed_path(&path, ".tmp");
        let lookalike = suffixed_path(&path, &format!(".{dead}-x-0.data.tmp"));
        let kept = [&alive, &other_target, &fixed_name, &lookalike];
        for file in stale.iter().chain(kept) {
            fs::write(file, b"leftover").unwrap();
        }

        save_atomic(&Project::new(), &path).unwrap();

        for file in &stale {
            assert!(!file.exists(), "{} was not swept", file.display());
        }
        for file in kept {
            assert!(file.exists(), "{} was swept", file.display());
        }
    }

    #[test]
    fn the_sweep_leaves_a_directory_with_a_temporary_name_alone() {
        let directory = TestDirectory::new();
        let path = directory.0.join("project.purloom");
        let dead = dead_pid();
        let folder = suffixed_path(&path, &format!(".{dead}-1-0.data.tmp"));
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("inner"), b"untouched").unwrap();
        let stale = suffixed_path(&path, &format!(".{dead}-1-0.backup.tmp"));
        fs::write(&stale, b"leftover").unwrap();

        save_atomic(&Project::new(), &path).unwrap();

        assert!(!stale.exists(), "the sweep did not run");
        assert_eq!(fs::read(folder.join("inner")).unwrap(), b"untouched");
    }

    #[cfg(unix)]
    #[test]
    fn the_sweep_leaves_a_link_with_a_temporary_name_alone() {
        let directory = TestDirectory::new();
        let path = directory.0.join("project.purloom");
        let sentinel = directory.0.join("sentinel");
        fs::write(&sentinel, b"untouched").unwrap();
        let link = suffixed_path(&path, &format!(".{}-1-0.data.tmp", dead_pid()));
        std::os::unix::fs::symlink(&sentinel, &link).unwrap();

        save_atomic(&Project::new(), &path).unwrap();

        assert!(fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(fs::read(&sentinel).unwrap(), b"untouched");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_and_its_target_share_one_save_lock() {
        let directory = TestDirectory::new();
        let real = directory.0.join("real.purloom");
        save_atomic(&Project::new(), &real).unwrap();
        let link = directory.0.join("link.purloom");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let live_token = format!("pid={}\ntime_ns=1\nnonce=1\n", std::process::id());
        fs::write(suffixed_path(&real, ".lock"), &live_token).unwrap();

        let err = SaveLock::acquire(&link, Duration::from_millis(40))
            .err()
            .expect("a link must wait for the lock of the file it points to");

        assert_eq!(err.kind(), ErrorKind::WouldBlock);
        assert!(!suffixed_path(&link, ".lock").exists());
        assert_eq!(
            fs::read_to_string(suffixed_path(&real, ".lock")).unwrap(),
            live_token
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_save_through_a_link_waits_for_the_save_of_its_target() {
        use std::sync::mpsc;

        let directory = TestDirectory::new();
        let real = directory.0.join("real.purloom");
        save_atomic(&Project::new(), &real).unwrap();
        let link = directory.0.join("link.purloom");
        std::os::unix::fs::symlink(&real, &link).unwrap();

        let held = SaveLock::acquire(&real, Duration::from_secs(5)).unwrap();
        let (done_tx, done_rx) = mpsc::channel();
        let waiting = std::thread::spawn({
            let link = link.clone();
            move || {
                let lock = SaveLock::acquire(&link, Duration::from_secs(5));
                done_tx.send(lock.is_ok()).unwrap();
            }
        });

        assert!(
            done_rx.recv_timeout(Duration::from_millis(150)).is_err(),
            "a save through a link took its lock while the target was being saved"
        );
        drop(held);
        assert!(done_rx.recv_timeout(Duration::from_secs(5)).unwrap());
        waiting.join().unwrap();
    }

    #[test]
    fn concurrent_saves_serialize_cleanly_without_corrupting_or_leaking_locks() {
        let directory = TestDirectory::new();
        let path = directory.0.join("project.purloom");
        save_atomic(&Project::new(), &path).unwrap();

        let mut handles = Vec::new();
        for worker in 0..4_u32 {
            let target = path.clone();
            handles.push(std::thread::spawn(move || {
                for iter in 0..8_u32 {
                    let mut project = Project::new();
                    project.add_track(format!("W{worker}-I{iter}")).unwrap();
                    save_atomic(&project, &target).unwrap();
                }
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }

        let reopened = crate::open_project(&path).unwrap().project;
        assert_eq!(reopened.tracks().len(), 1);
        assert!(!suffixed_path(&path, ".lock").exists());
        for entry in directory.entries() {
            let name = entry.to_string_lossy();
            assert!(!name.ends_with(".tmp"), "leaked temp file: {name}");
            assert!(!name.ends_with(".lock"), "leaked lock file: {name}");
        }
    }
}
