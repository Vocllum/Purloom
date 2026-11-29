mod support;

use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use support::Directory;

const WAIT: Duration = Duration::from_secs(40);

struct Client {
    child: Child,
    input: Option<ChildStdin>,
    lines: Receiver<Vec<u8>>,
    id: u32,
}

impl Client {
    fn new(cwd: &Path, evidence: &Path) -> Self {
        let stderr = File::create(evidence.join("stderr.txt")).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_purloom-mcp"))
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(stderr)
            .spawn()
            .unwrap();
        let input = child.stdin.take();
        let mut reader = BufReader::new(child.stdout.take().unwrap());
        let (sender, lines) = mpsc::channel();
        thread::spawn(move || loop {
            let mut line = Vec::new();
            if reader.read_until(b'\n', &mut line).unwrap() == 0 || sender.send(line).is_err() {
                break;
            }
        });
        Self {
            child,
            input,
            lines,
            id: 0,
        }
    }

    fn send(&mut self, request: &Value) {
        let mut line = serde_json::to_vec(request).unwrap();
        line.push(b'\n');
        let input = self.input.as_mut().unwrap();
        input.write_all(&line).unwrap();
        input.flush().unwrap();
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params}));
        let line = self.lines.recv_timeout(WAIT).unwrap();
        let reply: Value = serde_json::from_slice(&line).unwrap();
        assert_eq!(reply["jsonrpc"], "2.0");
        assert_eq!(reply["id"], self.id);
        assert!(reply.get("error").is_none(), "{reply}");
        reply["result"].clone()
    }

    fn initialize(&mut self) {
        let handshake = self.request(
            "initialize",
            json!({"protocolVersion": "2025-11-25", "capabilities": {},
            "clientInfo": {"name": "m4h-diagnostics-test", "version": "1"}}),
        );
        assert_eq!(handshake["protocolVersion"], "2025-11-25");
        self.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    }

    fn tool(&mut self, name: &str, arguments: Value) -> Value {
        let result = self.request("tools/call", json!({"name": name, "arguments": arguments}));
        assert_eq!(result["content"][0]["type"], "text");
        let text: Value =
            serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(text, result["structuredContent"]);
        result
    }

    fn success(&mut self, name: &str, arguments: Value) -> Value {
        let result = self.tool(name, arguments);
        assert_eq!(result["isError"], false, "{result}");
        result["structuredContent"].clone()
    }

    fn failure(&mut self, name: &str, arguments: Value, code: &str) {
        let result = self.tool(name, arguments);
        assert_eq!(result["isError"], true, "{result}");
        assert_eq!(result["structuredContent"]["error"]["code"], code);
    }

    fn finish(mut self) {
        self.input.take();
        let deadline = Instant::now() + WAIT;
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            assert!(Instant::now() < deadline, "server did not exit");
            thread::sleep(Duration::from_millis(5));
        };
        assert!(status.success());
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[test]
fn diagnostic_tools_enforce_session_schema_and_cleanroom_contracts() {
    let evidence = Directory::new("diag-tools");
    let cwd = evidence.path().join("cwd");
    fs::create_dir(&cwd).unwrap();

    let mut client = Client::new(&cwd, evidence.path());
    client.initialize();

    // Before open_session:
    // 1. inspect_routing and inspect_timeline require a session.
    client.failure("inspect_routing", json!({}), "NO_SESSION");
    client.failure("inspect_timeline", json!({}), "NO_SESSION");

    // 2. inspect_device_catalog works without a session when include_session_devices is false.
    let catalog = client.success("inspect_device_catalog", json!({"include_ports": true}));
    assert!(catalog["builtin_count"].as_u64().unwrap() >= 3);
    assert!(catalog["factory_suite_count"].as_u64().unwrap() >= 4);
    assert!(catalog.get("session_devices").is_none());
    let modules = catalog["modules"].as_array().unwrap();
    assert!(modules.iter().all(|m| m.get("ports").is_some()));

    // Filter by kind
    let filtered = client.success("inspect_device_catalog", json!({"kind": "purloom.gain"}));
    let filtered_modules = filtered["modules"].as_array().unwrap();
    assert!(!filtered_modules.is_empty());
    assert!(filtered_modules.iter().all(|m| m["kind"] == "purloom.gain"));

    // Requesting session devices before open_session fails with NO_SESSION.
    client.failure(
        "inspect_device_catalog",
        json!({"include_session_devices": true}),
        "NO_SESSION",
    );

    // 3. verify_cleanroom_manifest works WITHOUT open_session.
    let crates_only = client.success(
        "verify_cleanroom_manifest",
        json!({"include_docs_research": false}),
    );
    assert_eq!(crates_only["status"], "clean", "{crates_only}");
    assert!(crates_only["crates_scanned_files"].as_u64().unwrap() > 10);
    assert_eq!(crates_only["docs_research_files"], 0);
    assert_eq!(crates_only["violations"], json!([]));

    let with_docs = client.success(
        "verify_cleanroom_manifest",
        json!({"include_docs_research": true}),
    );
    assert!(
        matches!(with_docs["status"].as_str(), Some("clean" | "violation")),
        "{with_docs}"
    );
    assert!(with_docs["crates_scanned_files"].as_u64().unwrap() > 10);
    assert!(with_docs["docs_research_files"].as_u64().unwrap() > 0);
    for violation in with_docs["violations"].as_array().unwrap() {
        let rel = violation["path"].as_str().unwrap();
        assert!(!rel.starts_with('/') && !rel.contains(':'), "{violation}");
    }

    // 4. Open session and test all session-bound diagnostic tools.
    let opened = client.success("open_session", json!({"sample": "builtin"}));
    assert_eq!(opened["revision"], 1);

    let routing = client.success("inspect_routing", json!({}));
    assert_eq!(routing["revision"], 1);
    assert_eq!(routing["track_count"], 1);
    assert_eq!(routing["has_master"], false);
    assert_eq!(routing["any_solo"], false);
    assert_eq!(routing["routing_error"], Value::Null);
    assert_eq!(routing["tracks"][0]["name"], "Sample synth");
    assert_eq!(routing["tracks"][0]["mix"]["audible"], true);
    assert!(routing["topological_order"].is_array());
    assert!(routing["cue_routing"]["cued_tracks"].is_array());

    let catalog_with_session = client.success(
        "inspect_device_catalog",
        json!({"include_session_devices": true}),
    );
    let session_devices = catalog_with_session["session_devices"].as_array().unwrap();
    assert!(!session_devices.is_empty());
    assert_eq!(session_devices[0]["kind"], "purloom.suite");
    assert_eq!(session_devices[0]["is_suite"], true);

    let timeline = client.success("inspect_timeline", json!({"sample_rate": 44_100}));
    assert_eq!(timeline["revision"], 1);
    assert_eq!(timeline["sample_rate"], 44_100);
    assert_eq!(timeline["counts"]["note_clips"], 1);
    assert_eq!(timeline["content_end_tick"], 960);
    assert!(timeline["content_end_frames"].as_i64().unwrap() > 0);
    assert_eq!(timeline["index_check"]["ok"], true);
    assert_eq!(timeline["rate_map_probe"]["segments_roundtrip_ok"], true);
    assert_eq!(timeline["rate_map_probe"]["loop_roundtrip_ok"], true);
    assert_eq!(timeline["rate_map_probe"]["segment_count"], 1);

    // 5. Argument validation & path/out guard across new tools.
    for tool in [
        "inspect_routing",
        "inspect_device_catalog",
        "inspect_timeline",
        "verify_cleanroom_manifest",
    ] {
        client.failure(tool, json!({"path": "secret"}), "UNAVAILABLE");
        client.failure(tool, json!({"out": "secret"}), "UNAVAILABLE");
        client.failure(tool, json!({"unexpected_key": 1}), "INVALID_ARGUMENTS");
    }
    client.failure(
        "inspect_timeline",
        json!({"sample_rate": 100}),
        "INVALID_ARGUMENTS",
    );
    client.failure(
        "inspect_device_catalog",
        json!({"include_ports": "yes"}),
        "INVALID_ARGUMENTS",
    );
    client.failure(
        "verify_cleanroom_manifest",
        json!({"timeout_ms": 0}),
        "INVALID_ARGUMENTS",
    );

    client.finish();
}
