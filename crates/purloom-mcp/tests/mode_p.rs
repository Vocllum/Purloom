mod support;

use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use purloom_core::{save_atomic, Command as CoreCommand, History, Project};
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
    fn new(cwd: &Path, evidence: &Path, args: &[&str]) -> Self {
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
            "clientInfo": {"name": "mode-p-test", "version": "1"}}),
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

    fn failure(&mut self, name: &str, arguments: Value, code: &str) -> Value {
        let result = self.tool(name, arguments);
        assert_eq!(result["isError"], true, "{result}");
        assert_eq!(
            result["structuredContent"]["error"]["code"], code,
            "{result}"
        );
        result["structuredContent"].clone()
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
fn mode_p_stages_auditions_discards_proposals_with_zero_direct_mutation_and_fences_revision() {
    let evidence = Directory::new("mode-p-builtin");
    let cwd = evidence.path().join("cwd");
    fs::create_dir(&cwd).unwrap();

    let mut client = Client::new(&cwd, evidence.path(), &["--mode", "P"]);
    client.initialize();
    assert_eq!(
        fs::read_to_string(evidence.path().join("stderr.txt")).unwrap(),
        "purloom-mcp mode=P project_root=None export_root=None\n"
    );

    let listed = client.request("tools/list", json!({}));
    let names: Vec<&str> = listed["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    for required in [
        "propose_commands",
        "inspect_proposal",
        "list_proposals",
        "audition_proposal",
        "discard_proposal",
    ] {
        assert!(names.contains(&required), "missing Mode P tool {required}");
    }

    let opened = client.success("open_session", json!({"sample": "builtin"}));
    assert_eq!(opened["mode"], "P");
    assert_eq!(opened["revision"], 0);

    let baseline = client.success("inspect", json!({}));
    assert_eq!(baseline["revision"], 0);
    assert_eq!(baseline["edits"], 0);
    let parsed_proj: Value =
        serde_json::from_str(baseline["project_json"].as_str().unwrap()).unwrap();
    let note_clip_id: u64 = parsed_proj["note_clips"][0]["id"].as_u64().unwrap();

    // Stale expected_revision is rejected with structured REVISION_CONFLICT + OperationReceipt.
    let conflict = client.failure(
        "propose_commands",
        json!({
            "expected_revision": 99,
            "label": "Stale proposal",
            "commands": [{"kind": "add_track", "name": "Harmony"}],
        }),
        "REVISION_CONFLICT",
    );
    assert_eq!(conflict["expected_revision"], 99);
    assert_eq!(conflict["current_revision"], 0);
    assert_eq!(conflict["denial"], "REVISION_CONFLICT");
    assert_eq!(conflict["receipt"]["result"], "denied");
    assert_eq!(conflict["receipt"]["reason"], "REVISION_CONFLICT");

    // Matching expected_revision stages a ProposalStageSession without mutating live Project.
    let staged = client.success(
        "propose_commands",
        json!({
            "expected_revision": 0,
            "label": "Add harmony track & chord note",
            "commands": [
                {"kind": "add_track", "name": "Harmony"},
                {"kind": "add_notes", "clip_id": note_clip_id, "notes": [
                    {"start": 0, "length": 480, "key": 64, "velocity": 96},
                    {"start": 0, "length": 480, "key": 67, "velocity": 92}
                ]}
            ]
        }),
    );
    let proposal_id = staged["proposal_id"].as_u64().unwrap();
    assert_eq!(staged["base_revision"], 0);
    assert_eq!(staged["current_revision"], 0);
    assert_eq!(staged["confirmation"], "preview");
    assert_eq!(staged["status"], "staged_pending_acceptance");
    assert_eq!(staged["direct_mutation"], false);
    assert_eq!(staged["diff"]["command_count"], 2);
    assert_eq!(staged["diff"]["notes_added"], 2);
    assert_eq!(staged["diff"]["has_changes"], true);

    // Zero direct mutation: live project, revision, edits, and history are completely untouched.
    assert_eq!(client.success("inspect", json!({})), baseline);

    let listed_proposals = client.success("list_proposals", json!({}));
    assert_eq!(listed_proposals["count"], 1);
    assert_eq!(listed_proposals["proposals"][0]["proposal_id"], proposal_id);
    assert_eq!(listed_proposals["proposals"][0]["stale"], false);

    let inspected = client.success("inspect_proposal", json!({"proposal_id": proposal_id}));
    assert_eq!(inspected["proposal_id"], proposal_id);
    assert_eq!(inspected["diff"]["notes_added"], 2);
    assert!(inspected["scratch_project_json"]
        .as_str()
        .unwrap()
        .contains("Harmony"));

    let audition = client.success(
        "audition_proposal",
        json!({"proposal_id": proposal_id, "duration_secs": 0.25}),
    );
    assert_eq!(audition["proposal_id"], proposal_id);
    assert_eq!(audition["channels"], 2);
    assert!(audition["frames"].as_u64().unwrap() > 0);
    assert!(audition["rms_original"].as_f64().unwrap() > 0.0);
    assert!(audition["rms_staged"].as_f64().unwrap() > 0.0);

    // Still zero direct mutation after inspect + audition.
    assert_eq!(client.success("inspect", json!({})), baseline);

    let discarded = client.success("discard_proposal", json!({"proposal_id": proposal_id}));
    assert_eq!(discarded["discarded"], true);
    assert_eq!(discarded["receipt"]["result"], "denied");
    assert_eq!(discarded["receipt"]["reason"], "CANCELLED");

    let empty_list = client.success("list_proposals", json!({}));
    assert_eq!(empty_list["count"], 0);
    client.failure(
        "inspect_proposal",
        json!({"proposal_id": proposal_id}),
        "PROPOSAL_NOT_FOUND",
    );

    client.finish();
}

#[test]
fn mode_p_clip_mix_proposals_preserve_existing_mute_without_accepting_a_mute_field() {
    use purloom_audio_io::{encode_wav, Dither, OutputFormat};
    use purloom_core::{hash_file, ClipMixProps, Tick};

    let evidence = Directory::new("mode-p-clip-mute");
    let root = evidence.path().join("song");
    let media = root.join("media");
    fs::create_dir_all(&media).unwrap();
    let source = media.join("tone.wav");
    let samples = [0.125; 4_800];
    fs::write(
        &source,
        encode_wav(&samples, 1, 48_000, OutputFormat::Pcm16, Dither::None).unwrap(),
    )
    .unwrap();
    let mut project = Project::new();
    let track = project.add_track("Audio").unwrap();
    let asset = project
        .add_asset(
            "media/tone.wav",
            hash_file(&source).unwrap(),
            1,
            48_000,
            4_800,
        )
        .unwrap();
    let muted = project.add_clip(track, asset, Tick(0), 0, 4_800).unwrap();
    let other = project.add_clip(track, asset, Tick(960), 0, 4_800).unwrap();
    project
        .set_clip_mix_props(
            muted,
            Some(ClipMixProps {
                muted: true,
                gain_db: -3.0,
                fade_in_ticks: Tick(40),
                loop_enabled: true,
                loop_length_ticks: Some(Tick(96)),
                reverse: true,
                pitch_semitones: 4.0,
                ..ClipMixProps::default()
            }),
        )
        .unwrap();
    let song = root.join("project.purloom");
    save_atomic(&project, &song).unwrap();
    let original = fs::read(&song).unwrap();

    let mut client = Client::new(
        evidence.path(),
        evidence.path(),
        &["--mode", "P", "--project-root", root.to_str().unwrap()],
    );
    client.initialize();
    let opened = client.success("open_session", json!({}));
    assert_eq!(opened["sample"], "project_root");
    let baseline = client.success("inspect", json!({}));

    client.failure(
        "propose_commands",
        json!({
            "expected_revision": opened["revision"],
            "label": "Unsupported mute field",
            "commands": [{"kind": "set_clip_mix_props", "clip_id": muted.0, "muted": false}],
        }),
        "INVALID_ARGUMENTS",
    );
    let staged = client.success(
        "propose_commands",
        json!({
            "expected_revision": opened["revision"],
            "label": "Set clip gains and fade",
            "commands": [
                {"kind": "set_clip_mix_props", "clip_id": muted.0, "gain_db": -9.0, "fade_out_ticks": 28},
                {"kind": "set_clip_mix_props", "clip_id": other.0, "gain_db": -6.0},
            ],
        }),
    );
    assert_eq!(staged["direct_mutation"], false);
    assert_eq!(staged["confirmation"], "preview");
    let inspected = client.success(
        "inspect_proposal",
        json!({"proposal_id": staged["proposal_id"]}),
    );
    let scratch: Value =
        serde_json::from_str(inspected["scratch_project_json"].as_str().unwrap()).unwrap();
    let mixes = scratch["production"]["clip_mix"].as_array().unwrap();
    let find_mix = |id| mixes.iter().find(|entry| entry["clip"] == id).unwrap();
    let preserved = find_mix(muted.0);
    assert_eq!(preserved["muted"], true);
    assert_eq!(preserved["gain_db"], -9.0);
    assert_eq!(preserved["fade_out_ticks"], 28);
    assert_eq!(preserved["fade_in_ticks"], 0);
    assert_eq!(preserved["loop_enabled"], false);
    assert!(preserved["loop_length_ticks"].is_null());
    assert_eq!(preserved["reverse"], false);
    assert_eq!(preserved["pitch_semitones"], 0.0);
    let unmuted = find_mix(other.0);
    assert_eq!(unmuted["gain_db"], -6.0);
    assert!(!unmuted["muted"].as_bool().unwrap_or(false));
    assert_eq!(client.success("inspect", json!({})), baseline);
    assert_eq!(fs::read(&song).unwrap(), original);
    client.finish();
}

#[test]
fn mode_p_opens_project_root_and_mode_r_rejects_proposal_tools() {
    let evidence = Directory::new("mode-p-project-root");
    let project_dir = evidence.path().join("my-project");
    fs::create_dir(&project_dir).unwrap();

    let mut project = Project::new();
    let mut history = History::new();
    history
        .do_(
            &mut project,
            CoreCommand::AddTrack {
                name: "DiskLead".to_owned(),
            },
        )
        .unwrap();
    save_atomic(&project, project_dir.join("project.purloom")).unwrap();
    let before_file = fs::read_to_string(project_dir.join("project.purloom")).unwrap();

    let mut client = Client::new(
        evidence.path(),
        evidence.path(),
        &[
            "--mode",
            "P",
            "--project-root",
            project_dir.to_str().unwrap(),
        ],
    );
    client.initialize();

    let opened = client.success("open_session", json!({}));
    assert_eq!(opened["mode"], "P");
    assert_eq!(opened["sample"], "project_root");
    assert_eq!(opened["revision"], 0);

    let routing = client.success("inspect_routing", json!({}));
    assert_eq!(routing["tracks"][0]["name"], "DiskLead");

    let staged = client.success(
        "propose_commands",
        json!({
            "expected_revision": 0,
            "label": "Rename track",
            "commands": [{"kind": "rename_track", "track_id": 1, "name": "ProposedLead"}],
        }),
    );
    assert_eq!(staged["diff"]["has_changes"], true);

    // Neither live in-memory project nor project.purloom on disk is mutated.
    assert_eq!(
        client.success("inspect_routing", json!({}))["tracks"][0]["name"],
        "DiskLead"
    );
    assert_eq!(
        fs::read_to_string(project_dir.join("project.purloom")).unwrap(),
        before_file
    );
    client.finish();

    // Verify Mode R rejects Mode P proposal tools.
    let mode_r_ev = Directory::new("mode-r-reject");
    let mut r_client = Client::new(mode_r_ev.path(), mode_r_ev.path(), &[]);
    r_client.initialize();
    r_client.success("open_session", json!({}));
    for (tool, args) in [
        (
            "propose_commands",
            json!({"expected_revision": 1, "label": "x", "commands": [{"kind": "add_track", "name": "X"}]}),
        ),
        ("inspect_proposal", json!({"proposal_id": 1})),
        ("list_proposals", json!({})),
        ("audition_proposal", json!({"proposal_id": 1})),
        ("discard_proposal", json!({"proposal_id": 1})),
    ] {
        r_client.failure(tool, args, "PERMISSION_DENIED");
    }
    r_client.finish();

    // Verify invalid --mode flag fails on startup.
    let bad = Command::new(env!("CARGO_BIN_EXE_purloom-mcp"))
        .args(["--mode", "X"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("mode must be R or P"));
}
