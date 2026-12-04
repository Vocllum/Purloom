use super::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod pressure;

#[cfg(unix)]
mod live {
    use std::fs;
    use std::io::{BufReader, BufWriter};
    use std::net::Shutdown;
    use std::os::unix::net::UnixStream;
    use std::sync::atomic::AtomicUsize;
    use std::time::Duration;

    use crate::fixtures::{support::Directory, verify_sha256};
    use crate::{session, sha256};

    use super::*;

    static INPUT_CALLS: AtomicUsize = AtomicUsize::new(0);
    static PREVIEW_READS: AtomicUsize = AtomicUsize::new(0);

    fn guarded_services() -> Services {
        let mut services = session::headless();
        assert!(services.playback.is_none());
        services.input = Some(Box::new(|| {
            INPUT_CALLS.fetch_add(1, Ordering::Relaxed);
            Err("unexpected input factory call".into())
        }));
        services.preview = Some(Box::new(|_| {
            PREVIEW_READS.fetch_add(1, Ordering::Relaxed);
            Err("unexpected preview media read".into())
        }));
        services
    }

    const WAIT: Duration = Duration::from_secs(5);

    struct Client {
        input: BufReader<UnixStream>,
        output: BufWriter<UnixStream>,
        done: Receiver<io::Result<()>>,
    }

    impl Client {
        fn new(services: fn() -> Services, runner: Runner) -> Self {
            let (client, server) = UnixStream::pair().unwrap();
            client.set_read_timeout(Some(WAIT)).unwrap();
            let server_reader = server.try_clone().unwrap();
            let (finished, done) = mpsc::channel();
            thread::spawn(move || {
                let _ = finished.send(serve_with(
                    server_reader,
                    server,
                    Roots::default(),
                    services,
                    runner,
                ));
            });
            let mut client = Self {
                input: BufReader::new(client.try_clone().unwrap()),
                output: BufWriter::new(client),
                done,
            };
            client.request(
                1,
                "initialize",
                json!({"protocolVersion": VERSION, "capabilities": {},
                "clientInfo": {"name": "fixture", "version": "1"}}),
            );
            assert_eq!(client.receive(1)["result"]["protocolVersion"], VERSION);
            client.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
            client.tool(2, "open_session", json!({}));
            assert_eq!(
                client.receive(2)["result"]["structuredContent"]["mode"],
                "R"
            );
            client
        }

        fn send(&mut self, value: Value) {
            serde_json::to_writer(&mut self.output, &value).unwrap();
            self.output.write_all(b"\n").unwrap();
            self.output.flush().unwrap();
        }

        fn request(&mut self, id: u32, method: &str, params: Value) {
            self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        }

        fn tool(&mut self, id: u32, name: &str, arguments: Value) {
            self.request(
                id,
                "tools/call",
                json!({"name": name, "arguments": arguments}),
            );
        }

        fn receive(&mut self, id: u32) -> Value {
            let mut line = String::new();
            assert_ne!(self.input.read_line(&mut line).unwrap(), 0);
            assert!(line.ends_with('\n'));
            let response: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(response["jsonrpc"], "2.0");
            assert_eq!(response["id"], id);
            response
        }

        fn error(&mut self, id: u32, code: &str) {
            let result = &self.receive(id)["result"];
            assert_eq!(result["isError"], true);
            assert_eq!(result["structuredContent"]["error"]["code"], code);
            assert!(result["structuredContent"].get("sha256").is_none());
        }

        fn eof(self) {
            self.output.get_ref().shutdown(Shutdown::Write).unwrap();
            self.done.recv_timeout(WAIT).unwrap().unwrap();
        }
    }

    #[test]
    fn sample_receipts_match_the_exact_job_bytes_with_io_guards() {
        let dir = Directory::new("job-artifacts");
        let (capture, artifacts) = mpsc::channel();
        let runner = Arc::new(move |job: Job, cancel: &AtomicBool| {
            let result = job.run(cancel)?;
            capture.send(result.bytes.clone()).unwrap();
            Ok(result)
        });
        let mut client = Client::new(guarded_services, runner);
        client.tool(3, "inspect", json!({}));
        let initial = client.receive(3)["result"]["structuredContent"].clone();
        assert_eq!(
            initial["project_json"],
            purloom_core::save_to_string(&session::sample())
        );
        for (id, name, filename, args) in [
            (4, "render_export", "sample.wav", json!({})),
            (
                5,
                "snapshot_ui",
                "sample.png",
                json!({"width": 960, "height": 600}),
            ),
        ] {
            client.tool(id, name, args);
            let response = client.receive(id);
            let result = &response["result"];
            assert_eq!(result["isError"], false, "{response}");
            let bytes = artifacts.recv_timeout(WAIT).unwrap();
            let fields = &result["structuredContent"];
            assert_eq!(fields["bytes"], bytes.len());
            let hash = fields["sha256"].as_str().unwrap();
            assert_eq!(hash, sha256::digest(&bytes));
            verify_sha256(dir.path(), filename, &bytes, hash);
            fs::write(
                dir.path().join(format!("{filename}.receipt.json")),
                fields.to_string(),
            )
            .unwrap();
            if filename.ends_with(".wav") {
                let spec = purloom_audio_io::WavReader::new(bytes.as_slice())
                    .unwrap()
                    .spec();
                assert_eq!(fields["rate"], spec.sample_rate);
                assert_eq!(fields["frames"], spec.frames);
                assert_eq!(fields["channels"], spec.channels);
                assert!(fields["peak"].as_f64().unwrap() > 0.0);
                assert_eq!(fields["clipped"], 0);
                assert_eq!(fields["sanitized"], 0);
                assert_eq!(fields["audible_errors"], 0);
                assert_eq!(spec.format, purloom_audio_io::SampleFormat::Int24);
            } else {
                assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
                for (field, offset) in [("width", 16), ("height", 20)] {
                    assert_eq!(
                        fields[field],
                        u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap())
                    );
                }
                assert_eq!(fields["width"], 960);
                assert_eq!(fields["height"], 600);
            }
        }
        client.tool(6, "inspect", json!({}));
        assert_eq!(client.receive(6)["result"]["structuredContent"], initial);
        let calls = json!({"input_factory_calls": INPUT_CALLS.load(Ordering::Relaxed),
            "preview_read_calls": PREVIEW_READS.load(Ordering::Relaxed), "playback_factory_supplied": false});
        fs::write(
            dir.path().join("injected-boundaries.json"),
            calls.to_string(),
        )
        .unwrap();
        assert_eq!(calls["input_factory_calls"], 0);
        assert_eq!(calls["preview_read_calls"], 0);
        client.eof();
    }

    fn slow() -> (Client, Receiver<mpsc::Sender<()>>, Receiver<bool>) {
        let (started, entered) = mpsc::channel();
        let (finished, stopped) = mpsc::channel();
        let calls = AtomicUsize::new(0);
        let runner = Arc::new(move |_: Job, cancel: &AtomicBool| {
            if calls.fetch_add(1, Ordering::Relaxed) == 0 {
                let (release, wait) = mpsc::channel();
                started.send(release).unwrap();
                wait.recv_timeout(WAIT * 3).unwrap();
                finished.send(cancel.load(Ordering::Acquire)).unwrap();
            } else {
                assert!(!cancel.load(Ordering::Acquire));
            }
            Ok(Artifact {
                bytes: vec![1],
                fields: json!({"sha256": "test-delivery"}),
                fault: None,
            })
        });
        (Client::new(session::headless, runner), entered, stopped)
    }

    #[test]
    fn cancellation_and_timeout_revoke_delivery_without_releasing_the_slot() {
        for code in ["CANCELLED", "TIMEOUT"] {
            let (mut client, entered, stopped) = slow();
            let timeout = if code == "TIMEOUT" { 200 } else { 30_000 };
            client.tool(3, "render_export", json!({"timeout_ms": timeout}));
            let release = entered.recv_timeout(WAIT).unwrap();
            if code == "CANCELLED" {
                client.send(json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 3}}));
            }
            client.error(3, code);
            client.request(4, "ping", json!({}));
            assert_eq!(client.receive(4)["result"], json!({}));
            client.tool(5, "snapshot_ui", json!({}));
            client.error(5, "BUSY");
            release.send(()).unwrap();
            assert!(stopped.recv_timeout(WAIT).unwrap());
            let deadline = Instant::now() + WAIT;
            for id in 6.. {
                assert!(
                    Instant::now() < deadline,
                    "the released worker never returned the slot"
                );
                client.tool(id, "render_export", json!({}));
                let response = client.receive(id);
                let fields = &response["result"]["structuredContent"];
                if response["result"]["isError"] == false {
                    assert_eq!(fields["sha256"], "test-delivery");
                    break;
                }
                assert_eq!(fields["error"]["code"], "BUSY");
                thread::sleep(Duration::from_millis(5));
            }
            client.request(100_000, "ping", json!({}));
            assert_eq!(client.receive(100_000)["result"], json!({}));
            client.eof();
        }
    }

    #[test]
    fn eof_does_not_wait_for_job_cleanup() {
        let (mut client, entered, stopped) = slow();
        client.tool(3, "render_export", json!({}));
        let release = entered.recv_timeout(WAIT).unwrap();
        client.eof();
        release.send(()).unwrap();
        assert!(stopped.recv_timeout(WAIT).unwrap());
    }

    #[test]
    fn cleanroom_verify_runs_without_session_and_supports_cancel_and_timeout() {
        for code in ["CANCELLED", "TIMEOUT"] {
            let (started, entered) = mpsc::channel();
            let (finished, stopped) = mpsc::channel();
            let runner = Arc::new(move |_: Job, cancel: &AtomicBool| {
                let (release, wait) = mpsc::channel();
                started.send(release).unwrap();
                wait.recv_timeout(WAIT * 3).unwrap();
                finished.send(cancel.load(Ordering::Acquire)).unwrap();
                Ok(Artifact {
                    bytes: Vec::new(),
                    fields: json!({"status": "clean"}),
                    fault: None,
                })
            });
            let (client_sock, server_sock) = UnixStream::pair().unwrap();
            client_sock.set_read_timeout(Some(WAIT)).unwrap();
            let server_reader = server_sock.try_clone().unwrap();
            let (finished_srv, done) = mpsc::channel();
            thread::spawn(move || {
                let _ = finished_srv.send(serve_with(
                    server_reader,
                    server_sock,
                    Roots::default(),
                    session::headless,
                    runner,
                ));
            });
            let mut client = Client {
                input: BufReader::new(client_sock.try_clone().unwrap()),
                output: BufWriter::new(client_sock),
                done,
            };
            client.request(
                1,
                "initialize",
                json!({"protocolVersion": VERSION, "capabilities": {},
                "clientInfo": {"name": "cleanroom-cancel", "version": "1"}}),
            );
            assert_eq!(client.receive(1)["result"]["protocolVersion"], VERSION);
            client.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));

            let timeout = if code == "TIMEOUT" { 100 } else { 30_000 };
            client.tool(
                2,
                "verify_cleanroom_manifest",
                json!({"timeout_ms": timeout}),
            );
            let release = entered.recv_timeout(WAIT).unwrap();
            if code == "CANCELLED" {
                client.send(json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 2}}));
            }
            client.error(2, code);
            release.send(()).unwrap();
            assert!(stopped.recv_timeout(WAIT).unwrap());
            client.eof();
        }
    }
}

#[test]
fn cross_platform_cleanroom_verify_supports_cancel_and_timeout_without_session() {
    use std::io::{BufRead, BufReader, Cursor, Read, Write};
    use std::time::Duration;

    use crate::session;

    struct ChanRead {
        rx: Receiver<Vec<u8>>,
        buf: Cursor<Vec<u8>>,
    }

    impl Read for ChanRead {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            loop {
                let n = self.buf.read(out)?;
                if n > 0 {
                    return Ok(n);
                }
                match self.rx.recv() {
                    Ok(chunk) if !chunk.is_empty() => {
                        self.buf = Cursor::new(chunk);
                    }
                    Ok(_) => continue,
                    Err(_) => return Ok(0),
                }
            }
        }
    }

    struct ChanWrite(mpsc::Sender<Vec<u8>>);

    impl Write for ChanWrite {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            self.0
                .send(data.to_vec())
                .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "closed"))?;
            Ok(data.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    const WAIT: Duration = Duration::from_secs(5);
    for code in ["CANCELLED", "TIMEOUT"] {
        let (in_tx, in_rx) = mpsc::channel();
        let (out_tx, out_rx) = mpsc::channel();
        let (started, entered) = mpsc::channel();
        let (finished, stopped) = mpsc::channel();
        let runner = Arc::new(move |_: Job, cancel: &AtomicBool| {
            let (release, wait) = mpsc::channel();
            started.send(release).unwrap();
            wait.recv_timeout(WAIT * 3).unwrap();
            finished.send(cancel.load(Ordering::Acquire)).unwrap();
            Ok(Artifact {
                bytes: Vec::new(),
                fields: json!({"status": "clean"}),
                fault: None,
            })
        });
        let (done_tx, done_rx) = mpsc::channel();
        thread::spawn(move || {
            let _ = done_tx.send(serve_with(
                ChanRead {
                    rx: in_rx,
                    buf: Cursor::new(Vec::new()),
                },
                ChanWrite(out_tx),
                Roots::default(),
                session::headless,
                runner,
            ));
        });

        let mut reader = BufReader::new(ChanRead {
            rx: out_rx,
            buf: Cursor::new(Vec::new()),
        });
        let send = |v: Value| {
            let mut bytes = serde_json::to_vec(&v).unwrap();
            bytes.push(b'\n');
            in_tx.send(bytes).unwrap();
        };
        let mut recv_json = || {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            serde_json::from_str::<Value>(&line).unwrap()
        };

        send(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {"protocolVersion": VERSION, "capabilities": {}, "clientInfo": {"name": "win-test", "version": "1"}}
        }));
        assert_eq!(recv_json()["result"]["protocolVersion"], VERSION);
        send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));

        let timeout = if code == "TIMEOUT" { 100 } else { 30_000 };
        send(json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {"name": "verify_cleanroom_manifest", "arguments": {"timeout_ms": timeout}}
        }));
        let release = entered.recv_timeout(WAIT).unwrap();
        if code == "CANCELLED" {
            send(
                json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 2}}),
            );
        }
        let reply = recv_json();
        assert_eq!(reply["result"]["isError"], true);
        assert_eq!(reply["result"]["structuredContent"]["error"]["code"], code);
        release.send(()).unwrap();
        assert!(stopped.recv_timeout(WAIT).unwrap());
        drop(in_tx);
        done_rx.recv_timeout(WAIT).unwrap().unwrap();
    }
}
