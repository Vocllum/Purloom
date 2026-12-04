use std::ffi::c_int;
use std::fs::{self, File};
use std::os::fd::{AsFd, AsRawFd};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use crate::fixtures::support::Directory;

use super::*;

const PROBE_LIMIT: Duration = Duration::from_secs(5);
const CHILD_ENV: &str = "PURLOOM_MCP_TEST_STDOUT_PRESSURE";
const F_GETFL: c_int = 3;
const F_SETFL: c_int = 4;
#[cfg(target_os = "macos")]
const O_NONBLOCK: c_int = 0x4;
#[cfg(target_os = "linux")]
const O_NONBLOCK: c_int = 0x800;

unsafe extern "C" {
    fn fcntl(fd: c_int, command: c_int, ...) -> c_int;
}

struct PipeWitness {
    pipe: File,
    directory: PathBuf,
    blocked: bool,
}

impl Write for PipeWitness {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.blocked {
            return self.pipe.write(bytes);
        }
        let fd = self.pipe.as_raw_fd();
        // SAFETY: fd belongs to the live file and F_GETFL takes no third argument.
        let flags = unsafe { fcntl(fd, F_GETFL) };
        if flags < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: fd is live and F_SETFL takes an integer status mask.
        if unsafe { fcntl(fd, F_SETFL, flags | O_NONBLOCK) } < 0 {
            return Err(io::Error::last_os_error());
        }
        let attempt = self.pipe.write(bytes);
        // SAFETY: fd is live and flags is the integer status mask previously read.
        if unsafe { fcntl(fd, F_SETFL, flags) } < 0 {
            return Err(io::Error::last_os_error());
        }
        if matches!(&attempt, Err(error) if error.kind() == io::ErrorKind::WouldBlock) {
            fs::write(self.directory.join("blocked"), "OS pipe returned EAGAIN\n")?;
            self.blocked = true;
            return self.pipe.write(bytes);
        }
        attempt
    }

    fn flush(&mut self) -> io::Result<()> {
        self.pipe.flush()
    }
}

#[test]
fn pipe_child() {
    let Some(directory) = std::env::var_os(CHILD_ENV).map(PathBuf::from) else {
        return;
    };
    let job_dir = directory.clone();
    let runner: Runner = Arc::new(move |_, cancel| {
        fs::write(job_dir.join("job-started"), "runner entered\n").unwrap();
        let deadline = Instant::now() + PROBE_LIMIT * 4;
        while !cancel.load(Ordering::Acquire) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(2));
        }
        if cancel.load(Ordering::Acquire) {
            fs::write(
                job_dir.join("job-cancelled"),
                "runner observed cancellation\n",
            )
            .unwrap();
        }
        thread::sleep(PROBE_LIMIT * 2);
        Err(CANCELLED)
    });
    let pipe = File::from(io::stdout().as_fd().try_clone_to_owned().unwrap());
    let result = serve_with(
        io::stdin(),
        PipeWitness {
            pipe,
            directory,
            blocked: false,
        },
        Roots::default(),
        session::headless,
        runner,
    );
    if let Err(error) = result {
        eprintln!("fixture: {error}");
        std::process::exit(1);
    }
    std::process::exit(0);
}

struct Reap(Child);

impl Drop for Reap {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn send(input: &mut impl Write, message: Value) {
    let mut frame = serde_json::to_vec(&message).unwrap();
    frame.push(b'\n');
    input.write_all(&frame).unwrap();
}

fn observed(mut condition: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + PROBE_LIMIT;
    loop {
        if condition() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(5));
    }
}

fn probe(case: &str) {
    let directory = Directory::new(case);
    let path = directory.path();
    let mut child = Reap(
        Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "protocol::tests::pressure::pipe_child",
                "--nocapture",
            ])
            .env(CHILD_ENV, path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(File::create(path.join("stderr.txt")).unwrap())
            .spawn()
            .unwrap(),
    );
    let mut input = child.0.stdin.take().unwrap();
    send(
        &mut input,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
            "protocolVersion": VERSION,"capabilities":{},"clientInfo":{"name":"pipe-fixture","version":"1"}
        }}),
    );
    send(
        &mut input,
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    );
    send(
        &mut input,
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"open_session"}}),
    );
    let timeout_ms = if case == "deadline" { 2_000 } else { 30_000 };
    send(
        &mut input,
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{
            "name":"render_export","arguments":{"timeout_ms":timeout_ms}
        }}),
    );
    let started = observed(|| path.join("job-started").exists());
    for index in 0..8 {
        send(
            &mut input,
            json!({"jsonrpc":"2.0","id":format!("{index}-{}", "x".repeat(60 * 1024)),"method":"ping"}),
        );
    }
    let blocked = observed(|| path.join("blocked").exists());
    let cancelled_before_pressure = path.join("job-cancelled").exists();
    if case == "cancel" {
        send(
            &mut input,
            json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":3}}),
        );
    }
    if case == "overflow" {
        let mut burst = Vec::new();
        for id in 10..40 {
            send(&mut burst, json!({"jsonrpc":"2.0","id":id,"method":"ping"}));
        }
        input.write_all(&burst).unwrap();
    }
    let before_eof = if matches!(case, "cancel" | "deadline") {
        observed(|| path.join("job-cancelled").exists())
    } else {
        false
    };
    let mut status = None;
    if case == "overflow" {
        observed(|| {
            status = child.0.try_wait().unwrap();
            status.is_some()
        });
    }
    let exited_without_eof = status.is_some();
    drop(input);
    let exited = status.is_some()
        || observed(|| {
            status = child.0.try_wait().unwrap();
            status.is_some()
        });
    let cancelled = path.join("job-cancelled").exists();
    let evidence = json!({"case":case,"started":started,"pipe_eagain":blocked,"cancelled_before_pressure":cancelled_before_pressure,
        "cancelled_before_eof":before_eof,"cancelled_at_exit":cancelled,"exited_without_eof":exited_without_eof,
        "exited_without_draining_stdout":exited,"exit_code":status.and_then(|status|status.code())});
    fs::write(path.join("probe.json"), evidence.to_string()).unwrap();
    if !exited {
        child.0.kill().unwrap();
        child.0.wait().unwrap();
    }
    let mut captured = Vec::new();
    child
        .0
        .stdout
        .take()
        .unwrap()
        .read_to_end(&mut captured)
        .unwrap();
    fs::write(path.join("stdout.pipe"), &captured).unwrap();
    assert!(
        started && blocked && !cancelled_before_pressure,
        "invalid fixture: {evidence}"
    );
    if matches!(case, "cancel" | "deadline") {
        assert!(
            before_eof,
            "control did not revoke in-flight work: {evidence}"
        );
    }
    if case == "overflow" {
        assert!(
            exited_without_eof,
            "overflow did not terminate service: {evidence}"
        );
    }
    assert!(
        exited,
        "service did not exit under backpressure: {evidence}"
    );
    assert_eq!(status.unwrap().code(), Some(1));
    let stderr = fs::read_to_string(path.join("stderr.txt")).unwrap();
    let reason = if case == "overflow" {
        "stdout response queue is full"
    } else {
        "stdout response drain timed out"
    };
    assert!(stderr.contains(reason), "{stderr}");
}

#[test]
fn pipe_pressure_does_not_block_client_cancellation() {
    probe("cancel");
}

#[test]
fn pipe_pressure_does_not_block_deadline() {
    probe("deadline");
}

#[test]
fn pipe_pressure_does_not_block_eof() {
    probe("eof");
}

#[test]
fn pipe_pressure_overflow_terminates_service() {
    probe("overflow");
}
