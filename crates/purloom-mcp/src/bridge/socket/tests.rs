use super::*;
use std::cell::Cell;
use std::fs::Permissions;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const WAIT: Duration = Duration::from_secs(2);
#[cfg(target_os = "macos")]
const SUN_PATH_BYTES: usize = 104;
#[cfg(target_os = "linux")]
const SUN_PATH_BYTES: usize = 108;
const BINDING: WindowBinding = WindowBinding {
    app_instance: 1,
    window: 2,
    generation: 3,
};

struct Directory(PathBuf);

impl Directory {
    fn new() -> Self {
        Self::under(Path::new("/tmp"))
    }

    fn under(base: &Path) -> Self {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
            & 0xff_ffff;
        let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
        let directory = base.join(format!("plb-{}-{nonce:x}-{serial:x}", std::process::id()));
        DirBuilder::new().mode(0o700).create(&directory).unwrap();
        Self(directory)
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[derive(Default)]
struct TestHost {
    approved: Option<PairingRequest>,
}

impl TestHost {
    fn decide(&mut self, request: PairingRequest) -> PairingDecision {
        if self.approved.take() == Some(request) {
            PairingDecision::Approve
        } else {
            PairingDecision::Deny
        }
    }
}

fn window(clock: &Cell<Instant>) -> WindowSocket<impl Fn() -> Instant + '_> {
    WindowSocket::new(BINDING, move || clock.get())
}

fn connect<C: Fn() -> Instant>(window: &WindowSocket<C>) -> UnixStream {
    let stream = UnixStream::connect(window.socket_path().unwrap()).unwrap();
    stream.set_read_timeout(Some(WAIT)).unwrap();
    stream.set_write_timeout(Some(WAIT)).unwrap();
    stream
}

fn present<C: Fn() -> Instant>(window: &WindowSocket<C>, token: &PairingToken) -> UnixStream {
    let mut client = connect(window);
    client.write_all(&pairing_hello(token.as_bytes())).unwrap();
    client
}

fn approve<C: Fn() -> Instant>(
    window: &mut WindowSocket<C>,
    client: &mut UnixStream,
    request: PairingRequest,
) -> ApprovedConnection {
    let mut host = TestHost {
        approved: Some(request),
    };
    let connection = window
        .resolve_pairing(request, |request| host.decide(request))
        .unwrap()
        .unwrap();
    let mut response = [0];
    client.read_exact(&mut response).unwrap();
    assert_eq!(response, [PAIRING_APPROVED]);
    assert_eq!(connection.identity(), request);
    connection
}

fn assert_closed(client: &mut UnixStream) {
    match client.read(&mut [0]) {
        Ok(0) => (),
        Err(error) if error.kind() == ErrorKind::ConnectionReset => (),
        result => panic!("expected peer close without application bytes, got {result:?}"),
    }
}

fn assert_silent(client: &mut UnixStream) {
    client.set_nonblocking(true).unwrap();
    assert_eq!(
        client.read(&mut [0]).unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
    client.set_nonblocking(false).unwrap();
}

fn assert_revoked<C: Fn() -> Instant>(
    window: &mut WindowSocket<C>,
    connection: ApprovedConnection,
) {
    let mut buffer = [0];
    assert_eq!(
        window.read(connection, &mut buffer).unwrap_err().kind(),
        ErrorKind::NotConnected
    );
    assert_eq!(buffer, [0]);
    assert_eq!(
        window.write(connection, b"x").unwrap_err().kind(),
        ErrorKind::NotConnected
    );
    assert!(!window.is_authorized(connection));
}

fn assert_listener_closed(socket: &Path) {
    let deadline = Instant::now() + WAIT;
    while UnixStream::connect(socket).is_ok() {
        assert!(
            Instant::now() < deadline,
            "listener still accepts on {socket:?}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn private_directory(path: &Path) {
    DirBuilder::new().mode(0o700).create(path).unwrap();
}

fn replace_with_symlink(run: &Path, moved: &Path, target: &Path) {
    fs::rename(run, moved).unwrap();
    symlink(target, run).unwrap();
}

fn replace_with_directory(run: &Path, moved: &Path) {
    fs::rename(run, moved).unwrap();
    private_directory(run);
}

fn mode_of(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().mode() & 0o7777
}

#[test]
fn off_enable_and_drop_control_the_listener() {
    let root = Directory::new();
    let run = root.join("run");
    let path = run.join(SOCKET_NAME);
    let mut window = WindowSocket::new(BINDING, Instant::now);
    assert!(window.socket_path().is_none());
    assert!(window.poll_pairing().unwrap().is_none());
    assert!(!run.exists());
    assert!(UnixStream::connect(&path).is_err());

    window.enable(&run).unwrap();
    assert_eq!(window.socket_path(), Some(path.as_path()));
    let directory = fs::symlink_metadata(&run).unwrap();
    assert_eq!(directory.mode() & 0o7777, 0o700);
    assert_eq!(directory.uid(), platform::effective_uid());
    let socket = fs::symlink_metadata(&path).unwrap();
    assert!(socket.file_type().is_socket());
    assert_eq!(socket.mode() & 0o7777, 0o600);
    assert_eq!(socket.uid(), directory.uid());
    let mut client = connect(&window);

    drop(window);
    assert_closed(&mut client);
    let restarted = WindowSocket::new(
        WindowBinding {
            app_instance: 9,
            ..BINDING
        },
        Instant::now,
    );
    assert!(restarted.socket_path().is_none());
    assert!(UnixStream::connect(&path).is_err());
    assert!(!run.exists());
}

#[test]
fn mismatched_kernel_uid_is_refused_before_the_hello() {
    let root = Directory::new();
    let now = Instant::now();
    let clock = Cell::new(now);
    let mut window = window(&clock);
    window.enable(&root.join("run")).unwrap();
    let token = window.issue_token().unwrap();
    let mut rejected = present(&window, &token);

    let endpoint = window.endpoint.as_mut().unwrap();
    let uid = platform::effective_uid();
    assert_eq!(
        endpoint.accept(uid ^ 1, now).unwrap_err().kind(),
        ErrorKind::PermissionDenied
    );
    assert!(endpoint.peer.is_none());
    assert_closed(&mut rejected);

    let mut accepted = present(&window, &token);
    let request = window.poll_pairing().unwrap().unwrap();
    assert_eq!(request.peer_uid, uid);
    assert_eq!(request.binding, BINDING);
    assert!(window.poll_pairing().unwrap().is_none());
    approve(&mut window, &mut accepted, request);
}

#[test]
fn fragmented_hello_waits_for_one_explicit_approval_before_io() {
    let root = Directory::new();
    let clock = Cell::new(Instant::now());
    let mut window = window(&clock);
    let run = root.join("run");
    window.enable(&run).unwrap();
    let token = window.issue_token().unwrap();
    let hello = pairing_hello(token.as_bytes());
    let mut client = connect(&window);
    client.write_all(&hello[..5]).unwrap();
    assert!(window.poll_pairing().unwrap().is_none());
    assert_silent(&mut client);

    client.write_all(&hello[5..]).unwrap();
    let request = window.poll_pairing().unwrap().unwrap();
    assert_revoked(&mut window, ApprovedConnection(request));
    assert_silent(&mut client);
    assert_eq!(
        window.issue_token().err().unwrap().kind(),
        ErrorKind::AlreadyExists
    );
    let mut concurrent = present(&window, &token);
    assert!(window.poll_pairing().unwrap().is_none());
    assert_closed(&mut concurrent);

    let connection = approve(&mut window, &mut client, request);
    assert!(window.is_authorized(connection));
    assert_eq!(
        window.issue_token().err().unwrap().kind(),
        ErrorKind::AlreadyExists
    );
    client.write_all(b"q").unwrap();
    let mut buffer = [0];
    assert_eq!(window.read(connection, &mut buffer).unwrap(), 1);
    assert_eq!(&buffer, b"q");
    assert_eq!(window.write(connection, b"r").unwrap(), 1);
    client.read_exact(&mut buffer).unwrap();
    assert_eq!(&buffer, b"r");

    window.stop();
    assert_revoked(&mut window, connection);
    assert_closed(&mut client);
    assert!(UnixStream::connect(run.join(SOCKET_NAME)).is_err());
    assert!(!run.exists());
}

#[test]
fn host_denial_consumes_the_token_and_ignores_early_payload() {
    let root = Directory::new();
    let clock = Cell::new(Instant::now());
    let mut window = window(&clock);
    window.enable(&root.join("run")).unwrap();
    let token = window.issue_token().unwrap();
    let mut client = present(&window, &token);
    client.write_all(b"queued-before-approval").unwrap();
    let request = window.poll_pairing().unwrap().unwrap();
    assert_silent(&mut client);
    assert_revoked(&mut window, ApprovedConnection(request));
    let mut host = TestHost::default();
    assert!(window
        .resolve_pairing(request, |request| host.decide(request))
        .unwrap()
        .is_none());
    assert_closed(&mut client);

    let mut replay = present(&window, &token);
    assert!(window.poll_pairing().unwrap().is_none());
    assert_closed(&mut replay);
}

#[test]
fn token_expires_before_claim_or_during_approval() {
    let root = Directory::new();
    let start = Instant::now();
    let clock = Cell::new(start);
    let mut window = window(&clock);
    window.enable(&root.join("run")).unwrap();
    let token = window.issue_token().unwrap();
    let expiry = start + Duration::from_secs(60);
    clock.set(expiry);
    let mut expired = present(&window, &token);
    assert!(window.poll_pairing().unwrap().is_none());
    assert_closed(&mut expired);

    let fresh = window.issue_token().unwrap();
    clock.set(expiry + Duration::from_millis(59_999));
    let mut pending = present(&window, &fresh);
    let request = window.poll_pairing().unwrap().unwrap();
    assert!(window
        .resolve_pairing(request, |_| {
            clock.set(expiry + Duration::from_secs(60));
            PairingDecision::Approve
        })
        .unwrap()
        .is_none());
    assert_closed(&mut pending);
    assert_revoked(&mut window, ApprovedConnection(request));
}

#[test]
fn another_window_or_instance_cannot_use_the_token() {
    let root = Directory::new();
    let mut original = WindowSocket::new(BINDING, Instant::now);
    original.enable(&root.join("run")).unwrap();
    let token = original.issue_token().unwrap();

    for binding in [
        WindowBinding {
            window: 7,
            ..BINDING
        },
        WindowBinding {
            app_instance: 7,
            ..BINDING
        },
    ] {
        let mut other = WindowSocket::new(binding, Instant::now);
        other.enable(&root.join("other")).unwrap();
        let own_token = other.issue_token().unwrap();
        let mut rejected = present(&other, &token);
        assert!(other.poll_pairing().unwrap().is_none());
        assert_closed(&mut rejected);
        let mut client = present(&other, &own_token);
        let request = other.poll_pairing().unwrap().unwrap();
        assert_eq!(request.binding, binding);
        approve(&mut other, &mut client, request);
    }

    let mut client = present(&original, &token);
    let request = original.poll_pairing().unwrap().unwrap();
    approve(&mut original, &mut client, request);
}

#[test]
fn disconnect_with_queued_bytes_revokes_the_connection_and_consumed_token() {
    let root = Directory::new();
    let mut window = WindowSocket::new(BINDING, Instant::now);
    window.enable(&root.join("run")).unwrap();
    let token = window.issue_token().unwrap();
    let mut client = present(&window, &token);
    let request = window.poll_pairing().unwrap().unwrap();
    let old = approve(&mut window, &mut client, request);
    client.write_all(b"late").unwrap();
    drop(client);
    assert_revoked(&mut window, old);

    let mut replay = present(&window, &token);
    assert!(window.poll_pairing().unwrap().is_none());
    assert_closed(&mut replay);

    let token = window.issue_token().unwrap();
    let mut current = present(&window, &token);
    let pending = window.poll_pairing().unwrap().unwrap();
    assert!(window
        .resolve_pairing(request, |_| panic!("stale approval"))
        .unwrap()
        .is_none());
    let replacement = approve(&mut window, &mut current, pending);
    assert_ne!(old.identity().client_id, replacement.identity().client_id);
    assert_revoked(&mut window, old);
    assert!(window.is_authorized(replacement));
}

#[test]
fn rebind_revokes_approval_and_scope_changes_close_the_listener() {
    let root = Directory::new();
    let mut window = WindowSocket::new(BINDING, Instant::now);
    let run = root.join("run");
    window.enable(&run).unwrap();
    let token = window.issue_token().unwrap();
    let mut pending = present(&window, &token);
    let request = window.poll_pairing().unwrap().unwrap();
    let next = WindowBinding {
        generation: 4,
        ..BINDING
    };
    window.set_binding(next);
    assert_closed(&mut pending);
    assert!(window
        .resolve_pairing(request, |_| panic!("obsolete generation"))
        .unwrap()
        .is_none());

    let mut replay = present(&window, &token);
    assert!(window.poll_pairing().unwrap().is_none());
    assert_closed(&mut replay);

    let token = window.issue_token().unwrap();
    let mut client = present(&window, &token);
    let request = window.poll_pairing().unwrap().unwrap();
    assert_eq!(request.binding, next);
    let connection = approve(&mut window, &mut client, request);
    window.set_binding(WindowBinding {
        generation: 5,
        ..next
    });
    assert_closed(&mut client);
    assert_revoked(&mut window, connection);

    for binding in [
        WindowBinding { window: 4, ..next },
        WindowBinding {
            app_instance: 4,
            ..next
        },
    ] {
        let token = window.issue_token().unwrap();
        let mut client = present(&window, &token);
        let request = window.poll_pairing().unwrap().unwrap();
        let connection = approve(&mut window, &mut client, request);
        window.set_binding(binding);
        assert_revoked(&mut window, connection);
        assert_closed(&mut client);
        assert!(window.socket_path().is_none());
        assert!(UnixStream::connect(run.join(SOCKET_NAME)).is_err());
        window.enable(&run).unwrap();
    }
}

#[test]
fn stop_closes_pending_connection_and_reenable_requires_a_new_token() {
    let root = Directory::new();
    let mut window = WindowSocket::new(BINDING, Instant::now);
    let run = root.join("run");
    window.enable(&run).unwrap();
    let token = window.issue_token().unwrap();
    let mut pending = present(&window, &token);
    let request = window.poll_pairing().unwrap().unwrap();

    window.stop();
    assert_closed(&mut pending);
    assert!(!run.exists());
    window.enable(&run).unwrap();
    assert!(window
        .resolve_pairing(request, |_| panic!("stale approval"))
        .unwrap()
        .is_none());
    let mut replay = present(&window, &token);
    assert!(window.poll_pairing().unwrap().is_none());
    assert_closed(&mut replay);
}

#[test]
fn incomplete_or_unknown_hello_does_not_block_later_pairing() {
    let root = Directory::new();
    let start = Instant::now();
    let clock = Cell::new(start);
    let mut window = window(&clock);
    window.enable(&root.join("run")).unwrap();
    let token = window.issue_token().unwrap();
    let mut silent = connect(&window);
    assert!(window.poll_pairing().unwrap().is_none());
    clock.set(start + Duration::from_secs(2));
    assert!(window.poll_pairing().unwrap().is_none());
    assert_closed(&mut silent);

    let mut invalid = connect(&window);
    let mut hello = pairing_hello(token.as_bytes());
    hello[0] = b'?';
    invalid.write_all(&hello).unwrap();
    assert!(window.poll_pairing().unwrap().is_none());
    assert_closed(&mut invalid);

    let mut client = present(&window, &token);
    let request = window.poll_pairing().unwrap().unwrap();
    approve(&mut window, &mut client, request);
}

#[test]
fn refusing_unsafe_or_long_socket_paths_leaves_no_listener() {
    let root = Directory::new();
    let mut window = WindowSocket::new(BINDING, Instant::now);
    let long = root.join(&"x".repeat(200));
    assert_eq!(
        window.enable(&long).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert!(!long.exists());

    let exposed = root.join("exposed");
    fs::create_dir(&exposed).unwrap();
    fs::set_permissions(&exposed, Permissions::from_mode(0o750)).unwrap();
    assert_eq!(
        window.enable(&exposed).unwrap_err().kind(),
        ErrorKind::PermissionDenied
    );
    assert!(!exposed.join(SOCKET_NAME).exists());

    let target = root.join("target");
    DirBuilder::new().mode(0o700).create(&target).unwrap();
    let link = root.join("link");
    symlink(&target, &link).unwrap();
    assert_eq!(
        window.enable(&link.join(".")).unwrap_err().kind(),
        ErrorKind::PermissionDenied
    );
    assert!(!target.join(SOCKET_NAME).exists());
    assert!(window.socket_path().is_none());
}

#[test]
fn replacing_the_live_directory_with_a_symlink_revokes_and_removes_only_the_own_socket() {
    let root = Directory::new();
    let mut window = WindowSocket::new(BINDING, Instant::now);
    let run = root.join("run");
    window.enable(&run).unwrap();
    let token = window.issue_token().unwrap();
    let mut client = present(&window, &token);
    let request = window.poll_pairing().unwrap().unwrap();
    let connection = approve(&mut window, &mut client, request);

    let moved = root.join("moved");
    replace_with_symlink(&run, &moved, &moved);
    fs::write(moved.join("keep"), b"keep").unwrap();
    assert_eq!(
        window.poll_pairing().unwrap_err().kind(),
        ErrorKind::PermissionDenied
    );
    assert_revoked(&mut window, connection);
    assert_closed(&mut client);
    assert!(fs::symlink_metadata(&run).unwrap().file_type().is_symlink());
    assert!(!moved.join(SOCKET_NAME).exists());
    assert!(moved.join("keep").is_file());
    assert!(UnixStream::connect(run.join(SOCKET_NAME)).is_err());
}

#[test]
fn stop_keeps_a_preexisting_private_directory_and_failed_bind_preserves_the_socket() {
    let root = Directory::new();
    let run = root.join("run");
    DirBuilder::new().mode(0o700).create(&run).unwrap();
    let mut first = WindowSocket::new(BINDING, Instant::now);
    first.enable(&run).unwrap();
    let mut second = WindowSocket::new(BINDING, Instant::now);
    assert_eq!(
        second.enable(&run).unwrap_err().kind(),
        ErrorKind::AddrInUse
    );
    let _live = connect(&first);

    first.stop();
    assert!(run.is_dir());
    assert!(!run.join(SOCKET_NAME).exists());
    second.enable(&run).unwrap();
}

#[test]
fn directory_swapped_for_a_symlink_before_bind_leaves_no_socket_elsewhere() {
    let root = Directory::new();
    let run = root.join("run");
    let moved = root.join("moved");
    let other = root.join("other");
    private_directory(&other);
    let error = Endpoint::bind_with(&run, |phase| {
        if phase == BindPhase::DirectoryPinned {
            replace_with_symlink(&run, &moved, &other);
        }
    })
    .err()
    .unwrap();

    assert_eq!(error.kind(), ErrorKind::PermissionDenied);
    assert!(!other.join(SOCKET_NAME).exists());
    assert!(!moved.join(SOCKET_NAME).exists());
    assert!(fs::symlink_metadata(&run).unwrap().file_type().is_symlink());
    assert_eq!(mode_of(&other), 0o700);
    assert!(UnixStream::connect(run.join(SOCKET_NAME)).is_err());
}

#[test]
fn directory_replaced_by_another_directory_before_bind_is_refused_and_cleaned() {
    let root = Directory::new();
    let run = root.join("run");
    let moved = root.join("moved");
    let error = Endpoint::bind_with(&run, |phase| {
        if phase == BindPhase::DirectoryPinned {
            replace_with_directory(&run, &moved);
        }
    })
    .err()
    .unwrap();

    assert_eq!(error.kind(), ErrorKind::PermissionDenied);
    assert!(!run.join(SOCKET_NAME).exists());
    assert!(!moved.join(SOCKET_NAME).exists());
    assert!(run.is_dir());
    assert_eq!(mode_of(&run), 0o700);
    assert!(UnixStream::connect(moved.join(SOCKET_NAME)).is_err());
}

#[test]
fn directory_swapped_after_bind_is_refused_and_never_binds_elsewhere() {
    let root = Directory::new();
    let run = root.join("run");
    let moved = root.join("moved");
    let other = root.join("other");
    private_directory(&other);
    let error = Endpoint::bind_with(&run, |phase| {
        if phase == BindPhase::SocketBound {
            replace_with_symlink(&run, &moved, &other);
        }
    })
    .err()
    .unwrap();

    assert!(matches!(
        error.kind(),
        ErrorKind::PermissionDenied | ErrorKind::NotFound
    ));
    assert!(!other.join(SOCKET_NAME).exists());
    assert!(fs::symlink_metadata(&run).unwrap().file_type().is_symlink());
    assert_eq!(mode_of(&other), 0o700);
    assert!(UnixStream::connect(run.join(SOCKET_NAME)).is_err());
    assert!(UnixStream::connect(moved.join(SOCKET_NAME)).is_err());
    #[cfg(target_os = "linux")]
    assert!(!moved.join(SOCKET_NAME).exists());
}

#[test]
fn socket_swapped_after_bind_is_refused_and_no_mode_change_reaches_the_replacement() {
    let root = Directory::new();
    let run = root.join("run");
    let socket = run.join(SOCKET_NAME);
    let stash = root.join("stash.sock");
    let decoy = root.join("decoy");
    fs::write(&decoy, b"decoy").unwrap();
    fs::set_permissions(&decoy, Permissions::from_mode(0o644)).unwrap();
    let error = Endpoint::bind_with(&run, |phase| {
        if phase == BindPhase::SocketBound {
            fs::rename(&socket, &stash).unwrap();
            symlink(&decoy, &socket).unwrap();
        }
    })
    .err()
    .unwrap();

    assert_eq!(error.kind(), ErrorKind::PermissionDenied);
    assert_eq!(mode_of(&decoy), 0o644);
    assert_eq!(fs::read(&decoy).unwrap(), b"decoy");
    assert!(fs::symlink_metadata(&socket)
        .unwrap()
        .file_type()
        .is_symlink());
    assert!(UnixStream::connect(&stash).is_err());
}

#[test]
fn failed_enable_after_bind_removes_the_socket_and_only_a_created_directory() {
    let root = Directory::new();
    let created = root.join("created");
    let existing = root.join("existing");
    private_directory(&existing);
    for run in [&created, &existing] {
        let socket = run.join(SOCKET_NAME);
        let error = Endpoint::bind_with(run, |phase| {
            if phase == BindPhase::SocketBound {
                fs::set_permissions(&socket, Permissions::from_mode(0o666)).unwrap();
            }
        })
        .err()
        .unwrap();

        assert_eq!(error.kind(), ErrorKind::PermissionDenied);
        assert!(!socket.exists());
        assert!(UnixStream::connect(&socket).is_err());
    }
    assert!(!created.exists());
    assert!(existing.is_dir());
    assert_eq!(mode_of(&existing), 0o700);

    let mut window = WindowSocket::new(BINDING, Instant::now);
    window.enable(&existing).unwrap();
    assert_eq!(mode_of(&existing.join(SOCKET_NAME)), 0o600);
}

#[test]
fn stop_never_removes_a_socket_it_did_not_create() {
    let root = Directory::new();
    let run = root.join("run");
    let socket = run.join(SOCKET_NAME);
    let stash = root.join("stash.sock");
    let mut window = WindowSocket::new(BINDING, Instant::now);
    window.enable(&run).unwrap();
    fs::rename(&socket, &stash).unwrap();
    let foreign = UnixListener::bind(&socket).unwrap();
    let foreign_identity = file_identity(&fs::symlink_metadata(&socket).unwrap());

    window.stop();
    let remaining = fs::symlink_metadata(&socket).unwrap();
    assert!(remaining.file_type().is_socket());
    assert_eq!(file_identity(&remaining), foreign_identity);
    UnixStream::connect(&socket).unwrap();
    drop(foreign);
}

#[test]
fn concurrent_enables_and_directory_creations_keep_exact_modes() {
    let root = Directory::new();
    let enabling = AtomicBool::new(true);
    let (wrong, enabled) = std::thread::scope(|scope| {
        let creators: Vec<_> = (0..4)
            .map(|worker| {
                let (root, enabling) = (&root, &enabling);
                scope.spawn(move || {
                    let mut wrong = Vec::new();
                    let mut serial = 0_u64;
                    while enabling.load(Ordering::Relaxed) {
                        let path = root.join(&format!("probe-{worker}-{serial}"));
                        serial += 1;
                        match DirBuilder::new().mode(0o700).create(&path) {
                            Ok(()) if mode_of(&path) == 0o700 => fs::remove_dir(&path).unwrap(),
                            Ok(()) => wrong
                                .push(format!("{path:?} requested 0700, got {:o}", mode_of(&path))),
                            Err(error) => wrong.push(format!("{path:?} not created: {error}")),
                        }
                    }
                    wrong
                })
            })
            .collect();
        let binders: Vec<_> = (0..4)
            .map(|worker| {
                let root = &root;
                scope.spawn(move || {
                    for round in 0..50 {
                        let mut window = WindowSocket::new(BINDING, Instant::now);
                        let run = root.join(&format!("run-{worker}-{round}"));
                        window.enable(&run).unwrap();
                        assert_eq!(mode_of(&run), 0o700);
                        assert_eq!(mode_of(&run.join(SOCKET_NAME)), 0o600);
                        window.stop();
                        assert!(!run.exists());
                    }
                })
            })
            .collect();
        let enabled: Vec<_> = binders.into_iter().map(|binder| binder.join()).collect();
        enabling.store(false, Ordering::Relaxed);
        let wrong: Vec<_> = creators
            .into_iter()
            .flat_map(|creator| creator.join().unwrap())
            .collect();
        (wrong, enabled)
    });

    assert_eq!(wrong, Vec::<String>::new());
    for result in enabled {
        result.unwrap();
    }
}

#[test]
fn the_socket_is_exactly_0600_when_the_bind_completes() {
    let root = Directory::new();
    let run = root.join("run");
    let socket = run.join(SOCKET_NAME);
    let mut phases = Vec::new();
    let endpoint = Endpoint::bind_with(&run, |phase| {
        let mode = fs::symlink_metadata(&socket)
            .ok()
            .map(|metadata| metadata.mode() & 0o7777);
        phases.push((phase, mode));
    })
    .unwrap();

    assert_eq!(phases.len(), 3);
    assert!(phases[0] == (BindPhase::DirectoryPinned, None));
    assert!(phases[1].0 == BindPhase::SocketCreated && phases[1].1.is_some());
    assert!(phases[2] == (BindPhase::SocketBound, Some(0o600)));
    assert_eq!(mode_of(&run), 0o700);
    assert_eq!(mode_of(&socket), 0o600);
    drop(endpoint);
    assert!(!run.exists());
}

#[test]
fn socket_entry_replaced_before_tightening_is_refused_and_left_untouched() {
    type Replace = fn(&Path, &Path, &Path) -> Option<UnixListener>;
    let cases: [(&str, Replace); 4] = [
        ("regular file", |socket, _, _| {
            fs::write(socket, b"replacement").unwrap();
            fs::set_permissions(socket, Permissions::from_mode(0o644)).unwrap();
            None
        }),
        ("symlink to a decoy", |socket, _, decoy| {
            symlink(decoy, socket).unwrap();
            None
        }),
        ("directory", |socket, _, _| {
            fs::create_dir(socket).unwrap();
            fs::set_permissions(socket, Permissions::from_mode(0o755)).unwrap();
            None
        }),
        ("foreign socket", |socket, _, _| {
            let foreign = UnixListener::bind(socket).unwrap();
            fs::set_permissions(socket, Permissions::from_mode(0o755)).unwrap();
            Some(foreign)
        }),
    ];
    for (label, replace) in cases {
        let root = Directory::new();
        let run = root.join("run");
        let socket = run.join(SOCKET_NAME);
        let stash = root.join("stash.sock");
        let decoy = root.join("decoy");
        fs::write(&decoy, b"decoy").unwrap();
        fs::set_permissions(&decoy, Permissions::from_mode(0o644)).unwrap();
        let mut foreign = None;
        let mut before = None;
        let error = Endpoint::bind_with(&run, |phase| {
            if phase == BindPhase::SocketCreated {
                fs::rename(&socket, &stash).unwrap();
                foreign = replace(&socket, &stash, &decoy);
                let metadata = fs::symlink_metadata(&socket).unwrap();
                before = Some((metadata.mode() & 0o7777, file_identity(&metadata)));
            }
        })
        .err()
        .unwrap();

        assert_eq!(error.kind(), ErrorKind::PermissionDenied, "{label}");
        let after = fs::symlink_metadata(&socket).unwrap();
        assert_eq!(
            Some((after.mode() & 0o7777, file_identity(&after))),
            before,
            "{label}: the replacement must keep its inode and mode"
        );
        assert_eq!(mode_of(&decoy), 0o644, "{label}");
        assert_eq!(fs::read(&decoy).unwrap(), b"decoy", "{label}");
        assert_listener_closed(&stash);
        drop(foreign);
    }
}

#[cfg(target_os = "macos")]
fn grant_everyone_write_access(directory: &Path) {
    use std::ffi::{c_char, c_int, c_void, CString};
    use std::os::unix::ffi::OsStrExt;

    const ACL_TYPE_EXTENDED: c_int = 0x100;
    extern "C" {
        fn acl_from_text(text: *const c_char) -> *mut c_void;
        fn acl_set_file(path: *const c_char, kind: c_int, acl: *mut c_void) -> c_int;
        fn acl_free(object: *mut c_void) -> c_int;
    }
    let text = CString::new(
        "!#acl 1\ngroup:ABCDEFAB-CDEF-ABCD-EFAB-CDEF0000000C:everyone:12:allow:write,delete_child\n",
    )
    .unwrap();
    let path = CString::new(directory.as_os_str().as_bytes()).unwrap();
    // SAFETY: Both strings are NUL-terminated and outlive the calls, and the ACL is freed once after use.
    let status = unsafe {
        let acl = acl_from_text(text.as_ptr());
        assert!(!acl.is_null());
        let status = acl_set_file(path.as_ptr(), ACL_TYPE_EXTENDED, acl);
        acl_free(acl);
        status
    };
    assert_eq!(status, 0);
}

#[cfg(target_os = "macos")]
#[test]
fn a_directory_with_an_extra_acl_grant_is_refused_before_any_socket_exists() {
    let root = Directory::new();
    let run = root.join("run");
    private_directory(&run);
    grant_everyone_write_access(&run);
    assert_eq!(mode_of(&run), 0o700);
    let mut window = WindowSocket::new(BINDING, Instant::now);

    assert_eq!(
        window.enable(&run).unwrap_err().kind(),
        ErrorKind::PermissionDenied
    );
    assert!(window.socket_path().is_none());
    assert!(!run.join(SOCKET_NAME).exists());
    assert!(run.is_dir());
}

#[cfg(target_os = "macos")]
#[test]
fn an_acl_grant_added_to_the_live_directory_revokes_the_listener() {
    let root = Directory::new();
    let run = root.join("run");
    let mut window = WindowSocket::new(BINDING, Instant::now);
    window.enable(&run).unwrap();

    grant_everyone_write_access(&run);
    assert_eq!(
        window.poll_pairing().unwrap_err().kind(),
        ErrorKind::PermissionDenied
    );
    assert!(window.socket_path().is_none());
    assert!(!run.join(SOCKET_NAME).exists());
}

fn run_with_socket_path_of(root: &Path, bytes: usize) -> Option<PathBuf> {
    let fixed = root.as_os_str().len() + "//".len() + SOCKET_NAME.len();
    let name = bytes.checked_sub(fixed).filter(|name| *name > 0)?;
    Some(root.join("r".repeat(name)))
}

fn assert_sun_path_budget(root: &Path) {
    let mut window = WindowSocket::new(BINDING, Instant::now);
    let Some(fits) = run_with_socket_path_of(root, SUN_PATH_BYTES - 1) else {
        let run = root.join("r");
        assert_eq!(
            window.enable(&run).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
        assert!(!run.exists());
        return;
    };
    let too_long = run_with_socket_path_of(root, SUN_PATH_BYTES).unwrap();
    assert_eq!(
        window.enable(&too_long).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert!(!too_long.exists());

    window.enable(&fits).unwrap();
    let socket = window.socket_path().unwrap().to_owned();
    assert_eq!(socket.as_os_str().len(), SUN_PATH_BYTES - 1);
    assert_eq!(mode_of(&fits), 0o700);
    assert_eq!(mode_of(&socket), 0o600);
    UnixStream::connect(&socket).unwrap();
    window.stop();
    assert!(!fits.exists());
}

#[test]
fn a_socket_path_at_the_sun_path_limit_binds_and_one_byte_more_is_refused() {
    let root = Directory::new();
    assert_sun_path_budget(&root.0);
}

#[test]
fn the_sun_path_limit_holds_under_the_real_temporary_directory() {
    let root = Directory::under(&std::env::temp_dir());
    assert_sun_path_budget(&root.0);
}
