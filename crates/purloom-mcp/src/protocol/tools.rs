use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use purloom_app::studio::{ProposalId, Services};
use purloom_app::{SNAPSHOT_HEIGHT, SNAPSHOT_WIDTH};
use purloom_audio_io::OutputFormat;
use purloom_core::{Command, Project, Tick, MAX_SAMPLE_RATE, MAX_TIME, MIN_SAMPLE_RATE};
use purloom_engine::{ExportRange, ExportRate, ExportSettings, Tail, EXPORT_RATES};
use serde_json::{json, Value};

use crate::cleanroom;
use crate::evidence::{self, Artifact, Error, INVALID_RANGE};
use crate::proposal;
use crate::session::{Mode, OpenSource};

const TIMEOUT_MS: u64 = 30_000;
const MAX_WIDTH: u32 = 1920;
const MAX_HEIGHT: u32 = 1200;
const INVALID_ARGUMENTS: Error = Error(
    "INVALID_ARGUMENTS",
    "Arguments do not match the tool schema",
);

pub(super) enum Tool {
    OpenSession,
    Inspect,
    RenderExport,
    SnapshotUi,
    InspectRouting,
    InspectDeviceCatalog,
    InspectTimeline,
    VerifyCleanroomManifest,
    ProposeCommands,
    InspectProposal,
    ListProposals,
    AuditionProposal,
    DiscardProposal,
}

pub(super) enum Work {
    Open(OpenSource),
    Inspect,
    InspectRouting,
    InspectDeviceCatalog {
        kind: Option<String>,
        include_ports: bool,
        include_session_devices: bool,
    },
    InspectTimeline {
        sample_rate: Option<u32>,
    },
    Evidence(Operation, Duration),
    ProposeCommands {
        expected_revision: u64,
        label: String,
        commands: Vec<Command>,
        operation_id: Option<u64>,
    },
    InspectProposal {
        proposal_id: ProposalId,
    },
    ListProposals,
    AuditionProposal {
        proposal_id: ProposalId,
        duration_secs: f32,
    },
    DiscardProposal {
        proposal_id: ProposalId,
    },
}

pub(super) enum Operation {
    Export(ExportSettings),
    Snapshot { width: u32, height: u32 },
    CleanroomVerify { include_docs_research: bool },
}

pub(super) struct Job {
    pub(super) project: Option<Project>,
    pub(super) operation: Operation,
    pub(super) services: fn() -> Services,
}

impl Job {
    pub(super) fn run(self, cancel: &AtomicBool) -> Result<Artifact, Error> {
        match self.operation {
            Operation::Export(settings) => {
                let project = self
                    .project
                    .ok_or(Error("NO_SESSION", "Open the built-in sample first"))?;
                if !project.assets().is_empty() {
                    return Err(Error(
                        "UNAVAILABLE",
                        "Sample jobs do not read media from disk",
                    ));
                }
                evidence::render(&project, PathBuf::new(), &settings, cancel)
            }
            Operation::Snapshot { width, height } => {
                let project = self
                    .project
                    .ok_or(Error("NO_SESSION", "Open the built-in sample first"))?;
                if !project.assets().is_empty() {
                    return Err(Error(
                        "UNAVAILABLE",
                        "Sample jobs do not read media from disk",
                    ));
                }
                evidence::snapshot(project, width, height, self.services, cancel)
            }
            Operation::CleanroomVerify {
                include_docs_research,
            } => cleanroom::verify(include_docs_research, cancel),
        }
    }
}

impl Tool {
    pub(super) fn authorize(name: &str, mode: Mode) -> Result<Self, Error> {
        match name {
            "open_session" => Ok(Self::OpenSession),
            "inspect" => Ok(Self::Inspect),
            "render_export" => Ok(Self::RenderExport),
            "snapshot_ui" => Ok(Self::SnapshotUi),
            "inspect_routing" => Ok(Self::InspectRouting),
            "inspect_device_catalog" => Ok(Self::InspectDeviceCatalog),
            "inspect_timeline" => Ok(Self::InspectTimeline),
            "verify_cleanroom_manifest" => Ok(Self::VerifyCleanroomManifest),
            "propose_commands" if mode == Mode::P => Ok(Self::ProposeCommands),
            "inspect_proposal" if mode == Mode::P => Ok(Self::InspectProposal),
            "list_proposals" if mode == Mode::P => Ok(Self::ListProposals),
            "audition_proposal" if mode == Mode::P => Ok(Self::AuditionProposal),
            "discard_proposal" if mode == Mode::P => Ok(Self::DiscardProposal),
            "propose_commands" | "inspect_proposal" | "list_proposals" | "audition_proposal"
            | "discard_proposal" => Err(Error(
                "PERMISSION_DENIED",
                "Proposal tools are only authorized when running in Mode P",
            )),
            _ => Err(Error(
                "PERMISSION_DENIED",
                "Mode R authorizes only the listed sample tools",
            )),
        }
    }

    pub(super) fn parse(self, args: &Value, mode: Mode) -> Result<Work, Error> {
        let object = args.as_object().ok_or(INVALID_ARGUMENTS)?;
        if object.contains_key("path") || object.contains_key("out") {
            return Err(Error(
                "UNAVAILABLE",
                "Project and export paths are not available in the sample server",
            ));
        }
        let allowed: &[_] = match self {
            Self::OpenSession => &["sample"],
            Self::Inspect | Self::InspectRouting | Self::ListProposals => &[],
            Self::RenderExport => &["rate", "format", "range", "timeout_ms"],
            Self::SnapshotUi => &["width", "height", "timeout_ms"],
            Self::InspectDeviceCatalog => &["kind", "include_ports", "include_session_devices"],
            Self::InspectTimeline => &["sample_rate"],
            Self::VerifyCleanroomManifest => &["include_docs_research", "timeout_ms"],
            Self::ProposeCommands => &["expected_revision", "label", "commands", "operation_id"],
            Self::InspectProposal | Self::DiscardProposal => &["proposal_id"],
            Self::AuditionProposal => &["proposal_id", "duration_secs"],
        };
        if object.keys().any(|key| !allowed.contains(&key.as_str())) {
            return Err(INVALID_ARGUMENTS);
        }
        let operation = match self {
            Self::OpenSession => {
                let source = match object.get("sample") {
                    None => OpenSource::Auto,
                    Some(v) if v == "builtin" => OpenSource::Builtin,
                    Some(v) if v == "project_root" && mode == Mode::P => OpenSource::ProjectRoot,
                    _ => return Err(INVALID_ARGUMENTS),
                };
                return Ok(Work::Open(source));
            }
            Self::Inspect => return Ok(Work::Inspect),
            Self::InspectRouting => return Ok(Work::InspectRouting),
            Self::InspectDeviceCatalog => {
                let kind = optional_string(args, "kind")?;
                let include_ports = optional_bool(args, "include_ports", false)?;
                let include_session_devices =
                    optional_bool(args, "include_session_devices", false)?;
                return Ok(Work::InspectDeviceCatalog {
                    kind,
                    include_ports,
                    include_session_devices,
                });
            }
            Self::InspectTimeline => {
                let sample_rate = optional_sample_rate(args, "sample_rate")?;
                return Ok(Work::InspectTimeline { sample_rate });
            }
            Self::ProposeCommands => {
                let expected_revision = args
                    .get("expected_revision")
                    .and_then(Value::as_u64)
                    .ok_or(INVALID_ARGUMENTS)?;
                let label = args
                    .get("label")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_owned)
                    .ok_or(INVALID_ARGUMENTS)?;
                let commands =
                    proposal::parse_commands(args.get("commands").ok_or(INVALID_ARGUMENTS)?)?;
                let operation_id = match args.get("operation_id") {
                    None => None,
                    Some(v) => Some(v.as_u64().filter(|&id| id > 0).ok_or(INVALID_ARGUMENTS)?),
                };
                return Ok(Work::ProposeCommands {
                    expected_revision,
                    label,
                    commands,
                    operation_id,
                });
            }
            Self::InspectProposal => {
                let proposal_id = args
                    .get("proposal_id")
                    .and_then(Value::as_u64)
                    .filter(|&id| id > 0)
                    .ok_or(INVALID_ARGUMENTS)?;
                return Ok(Work::InspectProposal { proposal_id });
            }
            Self::ListProposals => return Ok(Work::ListProposals),
            Self::AuditionProposal => {
                let proposal_id = args
                    .get("proposal_id")
                    .and_then(Value::as_u64)
                    .filter(|&id| id > 0)
                    .ok_or(INVALID_ARGUMENTS)?;
                let duration_secs = match args.get("duration_secs") {
                    None => 1.0_f32,
                    Some(v) => {
                        let secs = v
                            .as_f64()
                            .filter(|s| s.is_finite())
                            .ok_or(INVALID_ARGUMENTS)?;
                        if !(0.01..=10.0).contains(&secs) {
                            return Err(INVALID_ARGUMENTS);
                        }
                        secs as f32
                    }
                };
                return Ok(Work::AuditionProposal {
                    proposal_id,
                    duration_secs,
                });
            }
            Self::DiscardProposal => {
                let proposal_id = args
                    .get("proposal_id")
                    .and_then(Value::as_u64)
                    .filter(|&id| id > 0)
                    .ok_or(INVALID_ARGUMENTS)?;
                return Ok(Work::DiscardProposal { proposal_id });
            }
            Self::RenderExport => Operation::Export(export_settings(args)?),
            Self::SnapshotUi => Operation::Snapshot {
                width: dimension(args, "width", SNAPSHOT_WIDTH, MAX_WIDTH)?,
                height: dimension(args, "height", SNAPSHOT_HEIGHT, MAX_HEIGHT)?,
            },
            Self::VerifyCleanroomManifest => Operation::CleanroomVerify {
                include_docs_research: optional_bool(args, "include_docs_research", true)?,
            },
        };
        let timeout = optional_u64(args, "timeout_ms", TIMEOUT_MS)?;
        if !(1..=TIMEOUT_MS).contains(&timeout) {
            return Err(INVALID_ARGUMENTS);
        }
        Ok(Work::Evidence(operation, Duration::from_millis(timeout)))
    }
}

fn export_settings(args: &Value) -> Result<ExportSettings, Error> {
    let mut settings = evidence::default_settings();
    if let Some(rate) = args.get("rate") {
        let rate = rate
            .as_u64()
            .and_then(|rate| u32::try_from(rate).ok())
            .filter(|rate| EXPORT_RATES.contains(rate))
            .ok_or(Error(
                "INVALID_RATE",
                "The rate is not supported for export",
            ))?;
        settings.rate = ExportRate::Hz(rate);
    }
    if let Some(format) = args.get("format") {
        settings.format = match format.as_str() {
            Some("pcm16") => OutputFormat::Pcm16,
            Some("pcm24") => OutputFormat::Pcm24,
            Some("float32") => OutputFormat::Float32,
            _ => return Err(INVALID_ARGUMENTS),
        };
    }
    if let Some(range) = args.get("range") {
        let range = range
            .as_object()
            .filter(|object| object.len() == 2)
            .ok_or(INVALID_RANGE)?;
        let tick = |key| {
            range
                .get(key)
                .and_then(Value::as_i64)
                .map(Tick)
                .ok_or(INVALID_RANGE)
        };
        settings.range = ExportRange::Ticks(tick("start")?..tick("end")?);
        settings.tail = Tail::Frames(0);
    }
    evidence::check_range(&settings.range)?;
    Ok(settings)
}

fn optional_u64(args: &Value, field: &str, default: u64) -> Result<u64, Error> {
    args.get(field)
        .map_or(Ok(default), |value| value.as_u64().ok_or(INVALID_ARGUMENTS))
}

fn optional_bool(args: &Value, field: &str, default: bool) -> Result<bool, Error> {
    args.get(field).map_or(Ok(default), |value| {
        value.as_bool().ok_or(INVALID_ARGUMENTS)
    })
}

fn optional_string(args: &Value, field: &str) -> Result<Option<String>, Error> {
    args.get(field)
        .map(|value| {
            value
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .ok_or(INVALID_ARGUMENTS)
        })
        .transpose()
}

fn optional_sample_rate(args: &Value, field: &str) -> Result<Option<u32>, Error> {
    args.get(field)
        .map(|value| {
            value
                .as_u64()
                .and_then(|rate| u32::try_from(rate).ok())
                .filter(|rate| (MIN_SAMPLE_RATE..=MAX_SAMPLE_RATE).contains(rate))
                .ok_or(INVALID_ARGUMENTS)
        })
        .transpose()
}

fn dimension(args: &Value, field: &str, default: u32, max: u32) -> Result<u32, Error> {
    let size = optional_u64(args, field, u64::from(default))?;
    if !(1..=u64::from(max)).contains(&size) {
        return Err(INVALID_ARGUMENTS);
    }
    Ok(size as u32)
}

pub(super) fn list(mode: Mode) -> Value {
    fn tool(name: &str, description: &str, properties: Value, read_only: bool) -> Value {
        json!({"name": name, "description": description,
            "inputSchema": {"type": "object", "properties": properties, "additionalProperties": false},
            "annotations": {"readOnlyHint": read_only, "openWorldHint": false}})
    }
    fn required_tool(
        name: &str,
        description: &str,
        properties: Value,
        required: &[&str],
        read_only: bool,
    ) -> Value {
        json!({"name": name, "description": description,
            "inputSchema": {"type": "object", "properties": properties, "required": required, "additionalProperties": false},
            "annotations": {"readOnlyHint": read_only, "openWorldHint": false}})
    }
    let timeout =
        json!({"type": "integer", "minimum": 1, "maximum": TIMEOUT_MS, "default": TIMEOUT_MS});
    let mut entries = vec![
        tool(
            "open_session",
            "Open a new read-only session with the built-in project",
            if mode == Mode::P {
                json!({"sample": {"type": "string", "enum": ["builtin", "project_root"]}})
            } else {
                json!({"sample": {"type": "string", "const": "builtin"}})
            },
            true,
        ),
        tool(
            "inspect",
            "Read the current project and its revision and history",
            json!({}),
            true,
        ),
        tool(
            "render_export",
            "Render a stereo WAV in memory and report its measurements and SHA-256",
            json!({
                "rate": {"type": "integer", "enum": EXPORT_RATES, "default": evidence::DEFAULT_RATE},
                "format": {"type": "string", "enum": ["pcm16", "pcm24", "float32"], "default": "pcm24"},
                "range": {"type": "object", "properties": {"start": {"type": "integer", "minimum": 0, "maximum": MAX_TIME},
                    "end": {"type": "integer", "minimum": 1, "maximum": MAX_TIME}},
                    "required": ["start", "end"], "additionalProperties": false},
                "timeout_ms": timeout
            }),
            true,
        ),
        tool(
            "snapshot_ui",
            "Rasterize a fresh workbench in memory and report the PNG dimensions and SHA-256",
            json!({
                "width": {"type": "integer", "minimum": 1, "maximum": MAX_WIDTH, "default": SNAPSHOT_WIDTH},
                "height": {"type": "integer", "minimum": 1, "maximum": MAX_HEIGHT, "default": SNAPSHOT_HEIGHT},
                "timeout_ms": timeout
            }),
            true,
        ),
        tool(
            "inspect_routing",
            "Inspect track mix/bus hierarchy, topological mix order, sends, and cue routing",
            json!({}),
            true,
        ),
        tool(
            "inspect_device_catalog",
            "Inspect built-in DSP module descriptors, factory suites, and optional session devices",
            json!({
                "kind": {"type": "string", "minLength": 1},
                "include_ports": {"type": "boolean", "default": false},
                "include_session_devices": {"type": "boolean", "default": false}
            }),
            true,
        ),
        tool(
            "inspect_timeline",
            "Inspect tempo/meter segments, loop/fades, object counts, index check, and TimeMap Q96 probe",
            json!({
                "sample_rate": {"type": "integer", "minimum": MIN_SAMPLE_RATE, "maximum": MAX_SAMPLE_RATE}
            }),
            true,
        ),
        tool(
            "verify_cleanroom_manifest",
            "Scan workspace crates and docs/research for cleanroom boundary compliance",
            json!({
                "include_docs_research": {"type": "boolean", "default": true},
                "timeout_ms": timeout
            }),
            true,
        ),
    ];

    if mode == Mode::P {
        entries.extend([
            required_tool(
                "propose_commands",
                "Stage a revision-fenced ProposalStageSession in Mode P without mutating live project state",
                json!({
                    "expected_revision": {"type": "integer", "minimum": 0},
                    "label": {"type": "string", "minLength": 1},
                    "commands": {"type": "array", "minItems": 1, "items": {"type": "object"}},
                    "operation_id": {"type": "integer", "minimum": 1}
                }),
                &["expected_revision", "label", "commands"],
                false,
            ),
            required_tool(
                "inspect_proposal",
                "Inspect a staged ProposalStageSession diff and scratch project snapshot",
                json!({
                    "proposal_id": {"type": "integer", "minimum": 1}
                }),
                &["proposal_id"],
                true,
            ),
            tool(
                "list_proposals",
                "List all pending staged proposals and whether each is stale against live revision",
                json!({}),
                true,
            ),
            required_tool(
                "audition_proposal",
                "Render A/B original vs staged proposal audio window and report RMS/diff metrics",
                json!({
                    "proposal_id": {"type": "integer", "minimum": 1},
                    "duration_secs": {"type": "number", "minimum": 0.01, "maximum": 10.0, "default": 1.0}
                }),
                &["proposal_id"],
                true,
            ),
            required_tool(
                "discard_proposal",
                "Discard a staged ProposalStageSession and record a cancelled grant receipt",
                json!({
                    "proposal_id": {"type": "integer", "minimum": 1}
                }),
                &["proposal_id"],
                false,
            ),
        ]);
    }

    Value::Array(entries)
}
