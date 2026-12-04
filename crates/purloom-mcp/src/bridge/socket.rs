#![allow(dead_code)]

use std::fs::{self, DirBuilder, File, Metadata};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt};
use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use super::pairing::{os_random, Pairing, PairingToken, WindowBinding, TOKEN_BYTES};

const HELLO_PREFIX: &[u8; 4] = b"PLB1";
const HELLO_BYTES: usize = HELLO_PREFIX.len() + TOKEN_BYTES;
const HELLO_TIMEOUT: Duration = Duration::from_secs(2);
const SOCKET_NAME: &str = "bridge.sock";
pub(crate) const PAIRING_APPROVED: u8 = 1;

pub(crate) fn pairing_hello(token: &[u8; TOKEN_BYTES]) -> [u8; HELLO_BYTES] {
    let mut hello = [0; HELLO_BYTES];
    hello[..HELLO_PREFIX.len()].copy_from_slice(HELLO_PREFIX);
    hello[HELLO_PREFIX.len()..].copy_from_slice(token);
    hello
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PairingRequest {
    pub client_id: [u8; 16],
    pub binding: WindowBinding,
    pub peer_uid: u32,
}

pub(crate) enum PairingDecision {
    Approve,
    Deny,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ApprovedConnection(PairingRequest);

impl ApprovedConnection {
    pub(crate) fn identity(self) -> PairingRequest {
        self.0
    }
}

pub(crate) struct WindowSocket<C> {
    binding: WindowBinding,
    clock: C,
    endpoint: Option<Endpoint>,
}

impl<C: Fn() -> Instant> WindowSocket<C> {
    pub(crate) fn new(binding: WindowBinding, clock: C) -> Self {
        Self {
            binding,
            clock,
            endpoint: None,
        }
    }

    pub(crate) fn enable(&mut self, directory: &Path) -> io::Result<()> {
        if self.endpoint.is_some() {
            return Err(ErrorKind::AlreadyExists.into());
        }
        self.endpoint = Some(Endpoint::bind(directory)?);
        Ok(())
    }

    pub(crate) fn socket_path(&self) -> Option<&Path> {
        self.endpoint
            .as_ref()
            .map(|endpoint| endpoint.socket.path.as_path())
    }

    pub(crate) fn stop(&mut self) {
        self.endpoint = None;
    }

    pub(crate) fn set_binding(&mut self, binding: WindowBinding) {
        if binding == self.binding {
            return;
        }
        if binding.app_instance != self.binding.app_instance
            || binding.window != self.binding.window
        {
            self.stop();
        } else if let Some(endpoint) = &mut self.endpoint {
            endpoint.peer = None;
            endpoint.pairing = Pairing::default();
        }
        self.binding = binding;
    }

    pub(crate) fn issue_token(&mut self) -> io::Result<PairingToken> {
        let binding = self.binding;
        let now = (self.clock)();
        let endpoint = self.live_endpoint()?;
        endpoint.reap(now)?;
        if matches!(
            endpoint.peer,
            Some(Peer::AwaitingApproval { .. } | Peer::Authorized { .. })
        ) {
            return Err(ErrorKind::AlreadyExists.into());
        }
        let token = endpoint.pairing.issue(binding, now)?;
        endpoint.peer = None;
        Ok(token)
    }

    pub(crate) fn poll_pairing(&mut self) -> io::Result<Option<PairingRequest>> {
        if self.endpoint.is_none() {
            return Ok(None);
        }
        let binding = self.binding;
        let now = (self.clock)();
        let endpoint = self.live_endpoint()?;
        endpoint.reap(now)?;
        let uid = endpoint.socket.directory.uid;
        endpoint.accept(uid, now)?;
        endpoint.read_hello(binding, uid, now)
    }

    pub(crate) fn resolve_pairing(
        &mut self,
        request: PairingRequest,
        decide: impl FnOnce(PairingRequest) -> PairingDecision,
    ) -> io::Result<Option<ApprovedConnection>> {
        let now = (self.clock)();
        if !self.live_endpoint()?.awaiting(request, now)? {
            return Ok(None);
        }
        let decision = decide(request);
        let now = (self.clock)();
        let endpoint = self.live_endpoint()?;
        if !endpoint.awaiting(request, now)? {
            return Ok(None);
        }
        let Some(Peer::AwaitingApproval { mut stream, .. }) = endpoint.peer.take() else {
            return Ok(None);
        };
        if matches!(decision, PairingDecision::Deny) {
            return Ok(None);
        }
        stream.write_all(&[PAIRING_APPROVED])?;
        let connection = ApprovedConnection(request);
        endpoint.peer = Some(Peer::Authorized { stream, connection });
        Ok(Some(connection))
    }

    pub(crate) fn is_authorized(&mut self, connection: ApprovedConnection) -> bool {
        self.with_connection(connection, |_| Ok(())).is_ok()
    }

    pub(crate) fn read(
        &mut self,
        connection: ApprovedConnection,
        buffer: &mut [u8],
    ) -> io::Result<usize> {
        self.with_connection(connection, |mut stream| {
            let count = stream.read(buffer)?;
            if count == 0 && !buffer.is_empty() {
                return Err(ErrorKind::NotConnected.into());
            }
            Ok(count)
        })
    }

    pub(crate) fn write(
        &mut self,
        connection: ApprovedConnection,
        buffer: &[u8],
    ) -> io::Result<usize> {
        self.with_connection(connection, |mut stream| stream.write(buffer))
    }

    fn with_connection<T>(
        &mut self,
        connection: ApprovedConnection,
        operate: impl FnOnce(&UnixStream) -> io::Result<T>,
    ) -> io::Result<T> {
        let now = (self.clock)();
        let endpoint = self.live_endpoint()?;
        endpoint.reap(now)?;
        let Some(Peer::Authorized {
            stream,
            connection: current,
        }) = &endpoint.peer
        else {
            return Err(ErrorKind::NotConnected.into());
        };
        if connection != *current {
            return Err(ErrorKind::NotConnected.into());
        }
        let result = operate(stream);
        if matches!(&result, Err(error) if !matches!(error.kind(), ErrorKind::Interrupted | ErrorKind::WouldBlock))
        {
            endpoint.peer = None;
        }
        result
    }

    fn live_endpoint(&mut self) -> io::Result<&mut Endpoint> {
        if let Some(endpoint) = &self.endpoint {
            if let Err(error) = endpoint.socket.validate() {
                self.stop();
                return Err(error);
            }
        }
        self.endpoint
            .as_mut()
            .ok_or_else(|| ErrorKind::NotConnected.into())
    }
}

struct Endpoint {
    listener: UnixListener,
    peer: Option<Peer>,
    pairing: Pairing,
    socket: SocketPath,
}

enum Peer {
    Handshake {
        stream: UnixStream,
        bytes: [u8; HELLO_BYTES],
        filled: usize,
        expires_at: Instant,
    },
    AwaitingApproval {
        stream: UnixStream,
        request: PairingRequest,
        expires_at: Instant,
    },
    Authorized {
        stream: UnixStream,
        connection: ApprovedConnection,
    },
}

impl Peer {
    fn is_stale(&self, now: Instant) -> io::Result<bool> {
        let (stream, expired) = match self {
            Self::Handshake {
                stream, expires_at, ..
            }
            | Self::AwaitingApproval {
                stream, expires_at, ..
            } => (stream, now >= *expires_at),
            Self::Authorized { stream, .. } => (stream, false),
        };
        if expired {
            return Ok(true);
        }
        platform::peer_closed(stream)
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum BindPhase {
    DirectoryPinned,
    SocketCreated,
    SocketBound,
}

impl Endpoint {
    fn bind(directory: &Path) -> io::Result<Self> {
        Self::bind_with(directory, |_| ())
    }

    fn bind_with(directory: &Path, mut observe: impl FnMut(BindPhase)) -> io::Result<Self> {
        let (Some(parent), Some(name)) = (directory.parent(), directory.file_name()) else {
            return Err(ErrorKind::InvalidInput.into());
        };
        if !directory.is_absolute()
            || directory
                .components()
                .any(|part| part == Component::ParentDir)
        {
            return Err(ErrorKind::InvalidInput.into());
        }
        let directory = parent.join(name);
        let path = directory.join(SOCKET_NAME);
        let _ = SocketAddr::from_pathname(&path)?;
        let directory = PrivateDirectory::open(directory)?;
        observe(BindPhase::DirectoryPinned);
        let entry = directory.entry();
        let listener = UnixListener::bind_addr(&SocketAddr::from_pathname(&entry)?)?;
        let socket = SocketPath::claim(directory, path, entry)?;
        observe(BindPhase::SocketCreated);
        socket.tighten()?;
        observe(BindPhase::SocketBound);
        socket.validate()?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener,
            peer: None,
            pairing: Pairing::default(),
            socket,
        })
    }

    fn accept(&mut self, required_uid: u32, now: Instant) -> io::Result<()> {
        let (stream, _) = match self.listener.accept() {
            Ok(accepted) => accepted,
            Err(error)
                if matches!(error.kind(), ErrorKind::Interrupted | ErrorKind::WouldBlock) =>
            {
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        if self.peer.is_some() {
            return Ok(());
        }
        if platform::peer_uid(&stream)? != required_uid {
            return Err(ErrorKind::PermissionDenied.into());
        }
        stream.set_nonblocking(true)?;
        self.peer = Some(Peer::Handshake {
            stream,
            bytes: [0; HELLO_BYTES],
            filled: 0,
            expires_at: now + HELLO_TIMEOUT,
        });
        Ok(())
    }

    fn read_hello(
        &mut self,
        binding: WindowBinding,
        uid: u32,
        now: Instant,
    ) -> io::Result<Option<PairingRequest>> {
        let Some(Peer::Handshake {
            stream,
            bytes,
            filled,
            ..
        }) = &mut self.peer
        else {
            return Ok(None);
        };
        while *filled < HELLO_BYTES {
            match stream.read(&mut bytes[*filled..]) {
                Ok(0) => {
                    self.peer = None;
                    return Ok(None);
                }
                Ok(count) => *filled += count,
                Err(error)
                    if matches!(error.kind(), ErrorKind::Interrupted | ErrorKind::WouldBlock) =>
                {
                    return Ok(None);
                }
                Err(error) => {
                    self.peer = None;
                    return Err(error);
                }
            }
        }
        let Some(Peer::Handshake { stream, bytes, .. }) = self.peer.take() else {
            return Ok(None);
        };
        let Some(token) = bytes
            .strip_prefix(HELLO_PREFIX)
            .and_then(|token| token.try_into().ok())
        else {
            return Ok(None);
        };
        if platform::peer_closed(&stream)? {
            return Ok(None);
        }
        let Some(expires_at) = self.pairing.claim(binding, token, now) else {
            return Ok(None);
        };
        let request = PairingRequest {
            client_id: os_random()?,
            binding,
            peer_uid: uid,
        };
        self.peer = Some(Peer::AwaitingApproval {
            stream,
            request,
            expires_at,
        });
        Ok(Some(request))
    }

    fn awaiting(&mut self, request: PairingRequest, now: Instant) -> io::Result<bool> {
        self.reap(now)?;
        Ok(
            matches!(&self.peer, Some(Peer::AwaitingApproval { request: current, .. }) if request == *current),
        )
    }

    fn reap(&mut self, now: Instant) -> io::Result<()> {
        if let Some(peer) = &self.peer {
            let stale = peer.is_stale(now);
            if !matches!(stale, Ok(false)) {
                self.peer = None;
            }
            stale?;
        }
        Ok(())
    }
}

struct PrivateDirectory {
    path: PathBuf,
    pin: File,
    uid: u32,
    identity: (u64, u64),
    created: bool,
}

impl PrivateDirectory {
    fn open(path: PathBuf) -> io::Result<Self> {
        let mut builder = DirBuilder::new();
        builder.mode(0o700);
        let created = match builder.create(&path) {
            Ok(()) => true,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => false,
            Err(error) => return Err(error),
        };
        let directory = Self::pin(path.clone(), created).inspect_err(|_| {
            if created {
                let _ = fs::remove_dir(&path);
            }
        })?;
        directory.validate()?;
        Ok(directory)
    }

    fn pin(path: PathBuf, created: bool) -> io::Result<Self> {
        let listed = fs::symlink_metadata(&path)?;
        if !listed.is_dir() {
            return Err(ErrorKind::PermissionDenied.into());
        }
        let pin = File::open(&path)?;
        let opened = pin.metadata()?;
        if file_identity(&listed) != file_identity(&opened) {
            return Err(ErrorKind::PermissionDenied.into());
        }
        Ok(Self {
            uid: platform::effective_uid(),
            identity: file_identity(&opened),
            path,
            pin,
            created,
        })
    }

    fn entry(&self) -> PathBuf {
        platform::directory_entry(&self.pin, &self.path, SOCKET_NAME)
    }

    fn validate(&self) -> io::Result<()> {
        let metadata = fs::symlink_metadata(&self.path)?;
        if !metadata.is_dir()
            || metadata.uid() != self.uid
            || metadata.mode() & 0o7777 != 0o700
            || file_identity(&metadata) != self.identity
            || platform::has_extended_acl(&self.pin)?
        {
            return Err(ErrorKind::PermissionDenied.into());
        }
        Ok(())
    }

    fn is_same_directory(&self) -> bool {
        matches!(fs::symlink_metadata(&self.path), Ok(metadata)
            if metadata.is_dir() && file_identity(&metadata) == self.identity)
    }
}

impl Drop for PrivateDirectory {
    fn drop(&mut self) {
        if self.created && self.is_same_directory() {
            let _ = fs::remove_dir(&self.path);
        }
    }
}

struct SocketPath {
    directory: PrivateDirectory,
    path: PathBuf,
    entry: PathBuf,
    identity: (u64, u64),
}

impl SocketPath {
    fn claim(directory: PrivateDirectory, path: PathBuf, entry: PathBuf) -> io::Result<Self> {
        let metadata = fs::symlink_metadata(&entry)?;
        if !metadata.file_type().is_socket() || metadata.uid() != directory.uid {
            return Err(ErrorKind::PermissionDenied.into());
        }
        Ok(Self {
            identity: file_identity(&metadata),
            directory,
            path,
            entry,
        })
    }

    fn is_claimed(&self, metadata: &Metadata) -> bool {
        metadata.file_type().is_socket()
            && metadata.uid() == self.directory.uid
            && file_identity(metadata) == self.identity
    }

    fn tighten(&self) -> io::Result<()> {
        self.directory.validate()?;
        if !self.is_claimed(&fs::symlink_metadata(&self.entry)?) {
            return Err(ErrorKind::PermissionDenied.into());
        }
        platform::tighten(&self.directory.pin, SOCKET_NAME, |metadata| {
            self.is_claimed(metadata)
        })
    }

    fn validate(&self) -> io::Result<()> {
        self.directory.validate()?;
        let metadata = fs::symlink_metadata(&self.path)?;
        if !self.is_claimed(&metadata) || metadata.mode() & 0o7777 != 0o600 {
            return Err(ErrorKind::PermissionDenied.into());
        }
        Ok(())
    }
}

impl Drop for SocketPath {
    fn drop(&mut self) {
        if matches!(fs::symlink_metadata(&self.entry), Ok(metadata) if self.is_claimed(&metadata)) {
            let _ = fs::remove_file(&self.entry);
        }
    }
}

fn file_identity(metadata: &Metadata) -> (u64, u64) {
    (metadata.dev(), metadata.ino())
}

mod platform {
    #[cfg(target_os = "linux")]
    use std::ffi::c_ulong;
    #[cfg(target_os = "macos")]
    use std::ffi::{c_char, CString};
    use std::ffi::{c_int, c_short, c_uint, c_void};
    #[cfg(target_os = "linux")]
    use std::fs::{self, OpenOptions, Permissions};
    use std::fs::{File, Metadata};
    use std::io;
    use std::os::fd::AsRawFd;
    #[cfg(target_os = "linux")]
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    use std::os::unix::net::UnixStream;
    use std::path::{Path, PathBuf};

    const POLLERR: c_short = 0x0008;
    const POLLHUP: c_short = 0x0010;
    const POLLNVAL: c_short = 0x0020;
    #[cfg(target_os = "linux")]
    const POLLRDHUP: c_short = 0x2000;
    #[cfg(target_os = "linux")]
    const PEER_HANGUP: c_short = POLLHUP | POLLRDHUP;
    #[cfg(target_os = "macos")]
    const PEER_HANGUP: c_short = POLLHUP;

    #[cfg(target_os = "linux")]
    type PollCount = c_ulong;
    #[cfg(target_os = "macos")]
    type PollCount = c_uint;

    #[cfg(target_os = "macos")]
    type Mode = u16;

    #[cfg(target_os = "linux")]
    const O_PATH: c_int = 0o10_000_000;
    // Linux O_NOFOLLOW differs by ABI: 0o100000 on arm and aarch64, 0o400000 on x86 and the generic ABIs.
    #[cfg(all(target_os = "linux", any(target_arch = "arm", target_arch = "aarch64")))]
    const O_NOFOLLOW: c_int = 0o100_000;
    #[cfg(all(
        target_os = "linux",
        not(any(target_arch = "arm", target_arch = "aarch64"))
    ))]
    const O_NOFOLLOW: c_int = 0o400_000;

    #[repr(C)]
    struct PollFd {
        fd: c_int,
        events: c_short,
        revents: c_short,
    }

    extern "C" {
        fn geteuid() -> c_uint;
        fn poll(fds: *mut PollFd, count: PollCount, timeout: c_int) -> c_int;
    }

    pub(super) fn effective_uid() -> u32 {
        // SAFETY: geteuid takes no arguments and returns the process's effective UID.
        unsafe { geteuid() }
    }

    #[cfg(target_os = "linux")]
    fn proc_fd(file: &File) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()))
    }

    #[cfg(target_os = "linux")]
    pub(super) fn directory_entry(pin: &File, _path: &Path, name: &str) -> PathBuf {
        proc_fd(pin).join(name)
    }

    #[cfg(target_os = "linux")]
    pub(super) fn tighten(
        pin: &File,
        name: &str,
        claimed: impl Fn(&Metadata) -> bool,
    ) -> io::Result<()> {
        let inode = OpenOptions::new()
            .read(true)
            .custom_flags(O_PATH | O_NOFOLLOW)
            .open(proc_fd(pin).join(name))?;
        if !claimed(&inode.metadata()?) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        fs::set_permissions(proc_fd(&inode), Permissions::from_mode(0o600))
    }

    // Darwin refuses to open a socket inode (EOPNOTSUPP), so the entry is tightened by name relative to the pinned directory.
    #[cfg(target_os = "macos")]
    pub(super) fn tighten(
        pin: &File,
        name: &str,
        _claimed: impl Fn(&Metadata) -> bool,
    ) -> io::Result<()> {
        const AT_SYMLINK_NOFOLLOW: c_int = 0x20;
        extern "C" {
            fn fchmodat(fd: c_int, path: *const c_char, mode: Mode, flag: c_int) -> c_int;
        }
        let name = CString::new(name).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        // SAFETY: The pin is a live directory FD and name is a NUL-terminated entry name that outlives the call.
        if unsafe { fchmodat(pin.as_raw_fd(), name.as_ptr(), 0o600, AT_SYMLINK_NOFOLLOW) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    pub(super) fn directory_entry(_pin: &File, path: &Path, name: &str) -> PathBuf {
        path.join(name)
    }

    #[cfg(target_os = "macos")]
    pub(super) fn has_extended_acl(directory: &File) -> io::Result<bool> {
        const ACL_TYPE_EXTENDED: c_int = 0x100;
        extern "C" {
            fn acl_get_fd_np(fd: c_int, kind: c_int) -> *mut c_void;
            fn acl_free(object: *mut c_void) -> c_int;
        }
        // SAFETY: The FD is a live directory FD and a non-null result is an ACL that this function owns.
        let acl = unsafe { acl_get_fd_np(directory.as_raw_fd(), ACL_TYPE_EXTENDED) };
        if acl.is_null() {
            let error = io::Error::last_os_error();
            return match error.kind() {
                io::ErrorKind::NotFound => Ok(false),
                _ => Err(error),
            };
        }
        // SAFETY: The ACL came from acl_get_fd_np above and is not used again.
        unsafe { acl_free(acl) };
        Ok(true)
    }

    // Linux POSIX ACL entries are capped by the group bits, which the exact 0700 check requires to be zero.
    #[cfg(target_os = "linux")]
    pub(super) fn has_extended_acl(_directory: &File) -> io::Result<bool> {
        Ok(false)
    }

    pub(super) fn peer_closed(stream: &UnixStream) -> io::Result<bool> {
        let mut descriptor = PollFd {
            fd: stream.as_raw_fd(),
            events: PEER_HANGUP,
            revents: 0,
        };
        // SAFETY: descriptor is one initialized pollfd and stream keeps its FD open during poll.
        if unsafe { poll(&mut descriptor, 1, 0) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(descriptor.revents & (PEER_HANGUP | POLLERR | POLLNVAL) != 0)
    }

    #[cfg(target_os = "macos")]
    pub(super) fn peer_uid(stream: &UnixStream) -> io::Result<u32> {
        extern "C" {
            fn getpeereid(socket: c_int, euid: *mut u32, egid: *mut u32) -> c_int;
        }
        let mut uid = 0;
        let mut gid = 0;
        // SAFETY: The FD is a live Unix stream and both output pointers refer to writable 32-bit IDs.
        if unsafe { getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(uid)
    }

    #[cfg(target_os = "linux")]
    pub(super) fn peer_uid(stream: &UnixStream) -> io::Result<u32> {
        const SOL_SOCKET: c_int = 1;
        const SO_PEERCRED: c_int = 17;

        #[repr(C)]
        struct UCred {
            pid: c_int,
            uid: u32,
            gid: u32,
        }

        extern "C" {
            fn getsockopt(
                socket: c_int,
                level: c_int,
                option: c_int,
                value: *mut c_void,
                length: *mut u32,
            ) -> c_int;
        }

        let mut credentials = UCred {
            pid: 0,
            uid: 0,
            gid: 0,
        };
        let size = std::mem::size_of::<UCred>() as u32;
        let mut length = size;
        // SAFETY: The live stream FD and the writable ucred and socklen_t match the Linux ABI.
        let status = unsafe {
            getsockopt(
                stream.as_raw_fd(),
                SOL_SOCKET,
                SO_PEERCRED,
                (&mut credentials as *mut UCred).cast(),
                &mut length,
            )
        };
        if status != 0 {
            return Err(io::Error::last_os_error());
        }
        if length != size {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(credentials.uid)
    }
}

#[cfg(test)]
mod tests;
