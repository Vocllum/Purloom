use super::*;
use std::cell::Cell;
use std::os::unix::fs::symlink;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const WAIT: Duration = Duration::from_secs(2);
const BINDING: WindowBinding = WindowBinding {
    app_instance: 1,
    window: 2,
    generation: 3,
};

struct Directory(PathBuf);

impl Directory {
    fn new() -> Self {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
        let directory =
            Path::new("/tmp").join(format!("plb-{}-{nonce:x}-{serial:x}", std::process::id()));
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
fn replacing_the_live_directory_with_a_symlink_revokes_without_unlinking_the_target() {
    let root = Directory::new();
    let mut window = WindowSocket::new(BINDING, Instant::now);
    let run = root.join("run");
    window.enable(&run).unwrap();
    let token = window.issue_token().unwrap();
    let mut client = present(&window, &token);
    let request = window.poll_pairing().unwrap().unwrap();
    let connection = approve(&mut window, &mut client, request);

    let moved = root.join("moved");
    fs::rename(&run, &moved).unwrap();
    symlink(&moved, &run).unwrap();
    assert_eq!(
        window.poll_pairing().unwrap_err().kind(),
        ErrorKind::PermissionDenied
    );
    assert_revoked(&mut window, connection);
    assert_closed(&mut client);
    assert!(fs::symlink_metadata(&run).unwrap().file_type().is_symlink());
    assert!(moved.join(SOCKET_NAME).exists());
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
