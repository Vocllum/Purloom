use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use purloom_app::studio::Services;
use purloom_app::{SNAPSHOT_HEIGHT, SNAPSHOT_WIDTH};
use purloom_audio_io::OutputFormat;
use purloom_core::{Project, Tick, MAX_SAMPLE_RATE, MAX_TIME, MIN_SAMPLE_RATE};
use purloom_engine::{ExportRange, ExportRate, ExportSettings, Tail, EXPORT_RATES};
use serde_json::{json, Value};

use crate::cleanroom;
use crate::evidence::{self, Artifact, Error, INVALID_RANGE};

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
}

pub(super) enum Work {
    Open,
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
    pub(super) fn authorize(name: &str) -> Result<Self, Error> {
        match name {
            "open_session" => Ok(Self::OpenSession),
            "inspect" => Ok(Self::Inspect),
            "render_export" => Ok(Self::RenderExport),
            "snapshot_ui" => Ok(Self::SnapshotUi),
            "inspect_routing" => Ok(Self::InspectRouting),
            "inspect_device_catalog" => Ok(Self::InspectDeviceCatalog),
            "inspect_timeline" => Ok(Self::InspectTimeline),
            "verify_cleanroom_manifest" => Ok(Self::VerifyCleanroomManifest),
            _ => Err(Error(
                "PERMISSION_DENIED",
                "Mode R authorizes only the listed sample tools",
            )),
        }
    }

    pub(super) fn parse(self, args: &Value) -> Result<Work, Error> {
        let object = args.as_object().ok_or(INVALID_ARGUMENTS)?;
        if object.contains_key("path") || object.contains_key("out") {
            return Err(Error(
                "UNAVAILABLE",
                "Project and export paths are not available in the sample server",
            ));
        }
        let allowed: &[_] = match self {
            Self::OpenSession => &["sample"],
            Self::Inspect | Self::InspectRouting => &[],
            Self::RenderExport => &["rate", "format", "range", "timeout_ms"],
            Self::SnapshotUi => &["width", "height", "timeout_ms"],
            Self::InspectDeviceCatalog => &["kind", "include_ports", "include_session_devices"],
            Self::InspectTimeline => &["sample_rate"],
            Self::VerifyCleanroomManifest => &["include_docs_research", "timeout_ms"],
        };
        if object.keys().any(|key| !allowed.contains(&key.as_str())) {
            return Err(INVALID_ARGUMENTS);
        }
        let operation = match self {
            Self::OpenSession if object.get("sample").is_none_or(|value| value == "builtin") => {
                return Ok(Work::Open)
            }
            Self::OpenSession => return Err(INVALID_ARGUMENTS),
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

pub(super) fn list() -> Value {
    fn tool(name: &str, description: &str, properties: Value) -> Value {
        json!({"name": name, "description": description,
            "inputSchema": {"type": "object", "properties": properties, "additionalProperties": false},
            "annotations": {"readOnlyHint": true, "openWorldHint": false}})
    }
    let timeout =
        json!({"type": "integer", "minimum": 1, "maximum": TIMEOUT_MS, "default": TIMEOUT_MS});
    json!([
        tool(
            "open_session",
            "Open a new read-only session with the built-in project",
            json!({"sample": {"type": "string", "const": "builtin"}})
        ),
        tool(
            "inspect",
            "Read the current project and its revision and history",
            json!({})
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
            })
        ),
        tool(
            "snapshot_ui",
            "Rasterize a fresh workbench in memory and report the PNG dimensions and SHA-256",
            json!({
                "width": {"type": "integer", "minimum": 1, "maximum": MAX_WIDTH, "default": SNAPSHOT_WIDTH},
                "height": {"type": "integer", "minimum": 1, "maximum": MAX_HEIGHT, "default": SNAPSHOT_HEIGHT},
                "timeout_ms": timeout
            })
        ),
        tool(
            "inspect_routing",
            "Inspect track mix/bus hierarchy, topological mix order, sends, and cue routing",
            json!({})
        ),
        tool(
            "inspect_device_catalog",
            "Inspect built-in DSP module descriptors, factory suites, and optional session devices",
            json!({
                "kind": {"type": "string", "minLength": 1},
                "include_ports": {"type": "boolean", "default": false},
                "include_session_devices": {"type": "boolean", "default": false}
            })
        ),
        tool(
            "inspect_timeline",
            "Inspect tempo/meter segments, loop/fades, object counts, index check, and TimeMap Q96 probe",
            json!({
                "sample_rate": {"type": "integer", "minimum": MIN_SAMPLE_RATE, "maximum": MAX_SAMPLE_RATE}
            })
        ),
        tool(
            "verify_cleanroom_manifest",
            "Scan workspace crates and docs/research for cleanroom boundary compliance",
            json!({
                "include_docs_research": {"type": "boolean", "default": true},
                "timeout_ms": timeout
            })
        )
    ])
}
