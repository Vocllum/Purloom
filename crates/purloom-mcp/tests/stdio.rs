mod support;

use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use purloom_core::{open_project, save_to_string, MAX_TIME};
use serde_json::{json, Value};
use support::Directory;

const WAIT: Duration = Duration::from_secs(40);

struct Client {
    child: Child,
    input: Option<ChildStdin>,
    lines: Receiver<Vec<u8>>,
    requests: File,
    replies: File,
    id: u32,
}

impl Client {
    fn new(cwd: &Path, evidence: &Path, args: &[&str]) -> Self {
        let requests = File::create(evidence.join("stdin.jsonl")).unwrap();
        let replies = File::create(evidence.join("stdout.jsonl")).unwrap();
        let stderr = File::create(evidence.join("stderr.txt")).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_purloom-mcp"))
            .args(args)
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
            requests,
            replies,
            id: 0,
        }
    }

    fn send(&mut self, request: &Value) {
        let mut line = serde_json::to_vec(request).unwrap();
        line.push(b'\n');
        self.requests.write_all(&line).unwrap();
        let input = self.input.as_mut().unwrap();
        input.write_all(&line).unwrap();
        input.flush().unwrap();
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params}));
        let line = self.lines.recv_timeout(WAIT).unwrap();
        self.replies.write_all(&line).unwrap();
        assert_eq!(line.last(), Some(&b'\n'));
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
            "clientInfo": {"name": "lotus-46-verifier", "version": "1"}}),
        );
        assert_eq!(handshake["protocolVersion"], "2025-11-25");
        assert_eq!(handshake["serverInfo"]["name"], "purloom-mcp");
        assert!(handshake["capabilities"]["tools"].is_object());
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
        assert!(result["structuredContent"].get("sha256").is_none());
    }

    fn finish(mut self, evidence: &Path) {
        self.input.take();
        let deadline = Instant::now() + WAIT;
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            assert!(
                Instant::now() < deadline,
                "server did not exit on stdin EOF"
            );
            thread::sleep(Duration::from_millis(5));
        };
        fs::write(evidence.join("exit.txt"), format!("{:?}\n", status.code())).unwrap();
        match self.lines.recv_timeout(WAIT) {
            Ok(line) => {
                self.replies.write_all(&line).unwrap();
                panic!(
                    "unexpected stdout following the final reply: {}",
                    String::from_utf8_lossy(&line)
                );
            }
            Err(error) => assert_eq!(error, mpsc::RecvTimeoutError::Disconnected),
        }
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

fn assert_hash(value: &Value) {
    let hash = value.as_str().unwrap();
    assert_eq!(hash.len(), 64);
    assert!(hash
        .bytes()
        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)));
}

#[test]
fn eof_drains_complete_responses_in_order() {
    let directory = Directory::new("ordered-stdout");
    let mut client = Client::new(directory.path(), directory.path(), &[]);
    client.initialize();
    for id in 2..14 {
        client.send(&json!({"jsonrpc":"2.0","id":id,"method":"ping"}));
    }
    client.input.take();
    for id in 2..14 {
        let frame = client.lines.recv_timeout(WAIT).unwrap();
        client.replies.write_all(&frame).unwrap();
        assert_eq!(frame.last(), Some(&b'\n'));
        assert_eq!(
            serde_json::from_slice::<Value>(&frame).unwrap(),
            json!({"jsonrpc":"2.0","id":id,"result":{}})
        );
    }
    client.finish(directory.path());
}

fn cwd_entries(cwd: &Path) -> Vec<String> {
    let mut entries = fs::read_dir(cwd)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    entries.sort();
    entries
}

#[test]
fn child_stdio_sample_is_read_only_and_fileless() {
    let evidence = Directory::new("stdio");
    let cwd = evidence.path().join("empty-cwd");
    fs::create_dir(&cwd).unwrap();
    let before = cwd_entries(&cwd);
    assert!(before.is_empty());
    let mut client = Client::new(&cwd, evidence.path(), &[]);
    client.initialize();
    assert_eq!(
        fs::read_to_string(evidence.path().join("stderr.txt")).unwrap(),
        "purloom-mcp mode=R project_root=None export_root=None\n"
    );
    let listed = client.request("tools/list", json!({}));
    let tools = listed["tools"].as_array().unwrap();
    assert_eq!(
        tools
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "open_session",
            "inspect",
            "render_export",
            "snapshot_ui",
            "inspect_routing",
            "inspect_device_catalog",
            "inspect_timeline",
            "verify_cleanroom_manifest",
        ]
    );
    assert!(tools
        .iter()
        .all(|tool| tool["annotations"]["readOnlyHint"] == true));
    assert!(tools
        .iter()
        .all(|tool| tool["annotations"]["openWorldHint"] == false));
    assert!(tools
        .iter()
        .all(|tool| tool["inputSchema"]["additionalProperties"] == false));

    let opened = client.success("open_session", json!({"sample": "builtin"}));
    assert_eq!(
        opened,
        json!({"sample": "builtin", "mode": "R", "revision": 1, "roots": {"project": null, "export": null}})
    );
    let project = client.success("inspect", json!({}));
    assert_eq!(project["revision"], opened["revision"]);
    assert_eq!(project["edits"], 0);
    assert_eq!(
        project["history"],
        json!({"undo": 0, "redo": 0, "dirty": false})
    );
    let canonical = project["project_json"].as_str().unwrap();
    let sample_path = evidence.path().join("canonical-sample.json");
    fs::write(&sample_path, canonical).unwrap();
    let verified = open_project(&sample_path).unwrap();
    assert!(verified.asset_statuses.is_empty());
    assert_eq!(save_to_string(&verified.project), canonical);
    assert_eq!(verified.project.tracks()[0].name, "Sample synth");
    assert_eq!(verified.project.note_clips().len(), 1);

    client.failure("undo", json!({"out": "unused"}), "PERMISSION_DENIED");
    client.failure(
        "apply_actions",
        json!({"actions": [{"kind": "undo"}]}),
        "PERMISSION_DENIED",
    );
    assert_eq!(client.success("inspect", json!({})), project);
    for (start, end) in [(-1, 1), (2, 1), (1, 1), (0, MAX_TIME + 1)] {
        client.failure(
            "render_export",
            json!({"range": {"start": start, "end": end}}),
            "INVALID_RANGE",
        );
    }
    client.failure("render_export", json!({"rate": 8000}), "INVALID_RATE");
    client.failure("open_session", json!({"path": sample_path}), "UNAVAILABLE");
    client.failure(
        "open_session",
        json!({"path": "../canonical-sample.json"}),
        "UNAVAILABLE",
    );
    client.failure(
        "render_export",
        json!({"out": "would-be.wav"}),
        "UNAVAILABLE",
    );
    client.failure(
        "snapshot_ui",
        json!({"out": "../would-be.png"}),
        "UNAVAILABLE",
    );

    let wav = client.success("render_export", json!({}));
    let frames = wav["frames"].as_u64().unwrap();
    assert!(frames > 0 && frames <= 48_000 * 60);
    assert_eq!(wav["rate"], 48_000);
    assert_eq!(wav["channels"], 2);
    assert_eq!(wav["bytes"], 44 + 6 * frames);
    let peak = wav["peak"].as_f64().unwrap();
    assert!(peak > 0.0 && peak <= 1.0);
    for field in ["clipped", "sanitized", "audible_errors"] {
        assert_eq!(wav[field], 0);
    }
    assert_eq!(wav["diagnostics"], json!([]));
    assert_hash(&wav["sha256"]);
    assert_eq!(client.success("render_export", json!({})), wav);
    let ranged = client.success("render_export", json!({"range": {"start": 0, "end": 960}}));
    assert_eq!(ranged["frames"], 24_000);
    assert_eq!(ranged["bytes"], 144_044);

    let png = client.success("snapshot_ui", json!({"width": 960, "height": 600}));
    assert_eq!(png["width"], 960);
    assert_eq!(png["height"], 600);
    assert!(png["bytes"].as_u64().unwrap() > 24);
    assert_hash(&png["sha256"]);
    assert_eq!(
        client.success("snapshot_ui", json!({"width": 960, "height": 600})),
        png
    );
    assert_eq!(client.success("inspect", json!({})), project);

    client.finish(evidence.path());
    let after = cwd_entries(&cwd);
    fs::write(
        evidence.path().join("cwd-observations.json"),
        json!({"before": before, "after": after,
        "boundary": "directory listings and rejected path requests; not a syscall trace"})
        .to_string(),
    )
    .unwrap();
    assert_eq!(before, after);
}

#[test]
fn configured_roots_are_canonical_on_stderr_and_aliased_on_stdout() {
    let evidence = Directory::new("configured-roots");
    let project = evidence.path().join("project-media");
    let export = evidence.path().join("export-output");
    fs::create_dir(&project).unwrap();
    fs::create_dir(&export).unwrap();
    let mut client = Client::new(
        evidence.path(),
        evidence.path(),
        &[
            "--project-root",
            "./project-media",
            "--export-root",
            "./export-output",
        ],
    );
    client.initialize();
    assert_eq!(
        fs::read_to_string(evidence.path().join("stderr.txt")).unwrap(),
        format!(
            "purloom-mcp mode=R project_root=Some({:?}) export_root=Some({:?})\n",
            project.canonicalize().unwrap(),
            export.canonicalize().unwrap()
        )
    );
    assert_eq!(
        client.success("open_session", json!({})),
        json!({"sample": "builtin", "mode": "R", "revision": 1, "roots": {"project": "project", "export": "export"}})
    );
    client.failure("open_session", json!({"path": "fixture"}), "UNAVAILABLE");
    client.failure(
        "render_export",
        json!({"out": "fixture.wav"}),
        "UNAVAILABLE",
    );
    client.finish(evidence.path());
    let stdout = fs::read_to_string(evidence.path().join("stdout.jsonl")).unwrap();
    assert!(!stdout.contains("project-media") && !stdout.contains("export-output"));
    assert!(cwd_entries(&project).is_empty() && cwd_entries(&export).is_empty());
}

#[test]
fn invalid_startup_root_uses_stderr_without_starting_protocol() {
    let evidence = Directory::new("bad-root");
    let path = evidence.path().join("not-a-directory");
    fs::write(&path, b"fixture").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_purloom-mcp"))
        .args(["--project-root".as_ref(), path.as_os_str()])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    fs::write(evidence.path().join("stderr.txt"), &result.stderr).unwrap();
    fs::write(evidence.path().join("stdout.jsonl"), &result.stdout).unwrap();
    fs::write(
        evidence.path().join("exit.txt"),
        format!("{:?}\n", result.status.code()),
    )
    .unwrap();
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    assert!(String::from_utf8_lossy(&result.stderr).contains("not a directory"));
    assert!(!String::from_utf8_lossy(&result.stderr).contains(path.to_str().unwrap()));
}
