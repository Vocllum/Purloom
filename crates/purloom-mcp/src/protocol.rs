#[cfg(test)]
mod tests;
mod tools;
mod writer;

use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::Arc;
use std::thread;
use std::time::Instant;

use purloom_app::studio::Services;
use serde_json::{json, Value};

use crate::evidence::{Artifact, Error, CANCELLED};
use crate::session::{self, Mode, Session};
use tools::{Job, Operation, Tool, Work};

const VERSION: &str = "2025-11-25";
const MAX_LINE: usize = 64 * 1024;
const TIMEOUT: Error = Error("TIMEOUT", "The evidence job reached its deadline");

#[derive(Default)]
pub(crate) struct Roots {
    mode: Mode,
    project: Option<PathBuf>,
    export: Option<PathBuf>,
}

impl Roots {
    pub(crate) fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Self, &'static str> {
        let mut roots = Self::default();
        let mut mode_seen = false;
        let mut args = args.into_iter();
        while let Some(flag) = args.next() {
            if flag.to_str() == Some("--mode") {
                if mode_seen {
                    return Err("mode flag was repeated");
                }
                let value = args.next().ok_or("mode flag needs R or P")?;
                roots.mode = match value.to_str() {
                    Some("R") => Mode::R,
                    Some("P") => Mode::P,
                    _ => return Err("mode must be R or P"),
                };
                mode_seen = true;
                continue;
            }
            let target =
                match flag.to_str() {
                    Some("--project-root") => &mut roots.project,
                    Some("--export-root") => &mut roots.export,
                    _ => return Err(
                        "usage: purloom-mcp [--mode R|P] [--project-root DIR] [--export-root DIR]",
                    ),
                };
            if target.is_some() {
                return Err("a root flag was repeated");
            }
            let path = args.next().ok_or("a root flag needs a directory")?;
            let path =
                std::fs::canonicalize(path).map_err(|_| "could not resolve a configured root")?;
            if !path.is_dir() {
                return Err("a configured root is not a directory");
            }
            *target = Some(path);
        }
        Ok(roots)
    }

    pub(crate) fn startup_message(&self) -> String {
        format!(
            "purloom-mcp mode={} project_root={:?} export_root={:?}",
            self.mode.as_str(),
            self.project,
            self.export
        )
    }

    fn names(&self) -> Value {
        json!({"project": self.project.as_ref().map(|_| "project"), "export": self.export.as_ref().map(|_| "export")})
    }
}

enum Event {
    Line(Vec<u8>),
    InputEnded(io::Result<()>),
    Completed(Result<Report, Error>),
    OutputFailed,
}

struct Report {
    fields: Value,
    fault: Option<Error>,
}

type Runner = Arc<dyn Fn(Job, &AtomicBool) -> Result<Artifact, Error> + Send + Sync>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Connection {
    New,
    Initializing,
    Ready,
}

struct Delivery {
    id: Value,
    revision: Option<u64>,
    deadline: Instant,
}

struct Running {
    cancel: Arc<AtomicBool>,
    delivery: Option<Delivery>,
}

struct Server {
    output: writer::Output,
    events: SyncSender<Event>,
    connection: Connection,
    roots: Roots,
    services: fn() -> Services,
    runner: Runner,
    session: Option<Session>,
    running: Option<Running>,
}

pub(crate) fn serve<R: Read + Send + 'static, W: Write + Send + 'static>(
    input: R,
    output: W,
    roots: Roots,
    services: fn() -> Services,
) -> io::Result<()> {
    serve_with(input, output, roots, services, Arc::new(Job::run))
}

fn serve_with<R: Read + Send + 'static, W: Write + Send + 'static>(
    input: R,
    output: W,
    roots: Roots,
    services: fn() -> Services,
    runner: Runner,
) -> io::Result<()> {
    let (events, receiver) = mpsc::sync_channel(16);
    let output = writer::Output::start(output, events.clone())?;
    let input_events = events.clone();
    thread::Builder::new()
        .name("mcp-stdio".into())
        .spawn(move || {
            let status = read_input(BufReader::new(input), &input_events);
            let _ = input_events.send(Event::InputEnded(status));
        })?;
    let mut server = Server {
        output,
        events,
        roots,
        services,
        runner,
        connection: Connection::New,
        session: None,
        running: None,
    };
    let result = server.listen(receiver);
    if let Some(running) = server.running {
        running.cancel.store(true, Ordering::Release);
    }
    server.output.close(result)
}

fn read_input(mut input: impl BufRead, events: &SyncSender<Event>) -> io::Result<()> {
    let mut line = Vec::new();
    let mut oversized = false;
    loop {
        let buffer = input.fill_buf()?;
        if buffer.is_empty() {
            return Ok(());
        }
        let newline = buffer.iter().position(|&byte| byte == b'\n');
        let size = newline.unwrap_or(buffer.len());
        if !oversized && line.len() + size <= MAX_LINE {
            line.extend_from_slice(&buffer[..size]);
        } else {
            oversized = true;
        }
        input.consume(size + usize::from(newline.is_some()));
        if newline.is_some() {
            let message = if oversized {
                line.clear();
                Vec::new()
            } else {
                std::mem::take(&mut line)
            };
            if events.send(Event::Line(message)).is_err() {
                return Ok(());
            }
            oversized = false;
        }
    }
}

impl Server {
    fn listen(&mut self, receiver: Receiver<Event>) -> io::Result<()> {
        loop {
            self.expire()?;
            let deadline = self
                .running
                .as_ref()
                .and_then(|job| job.delivery.as_ref())
                .map(|delivery| delivery.deadline);
            let event = match deadline {
                Some(deadline) => match receiver
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                {
                    Ok(event) => event,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => return Ok(()),
                },
                None => match receiver.recv() {
                    Ok(event) => event,
                    Err(_) => return Ok(()),
                },
            };
            if let Event::InputEnded(status) = event {
                return status;
            }
            self.expire()?;
            match event {
                Event::Line(bytes) => self.line(&bytes)?,
                Event::Completed(result) => self.complete(result)?,
                Event::OutputFailed => return Err(writer::disconnected()),
                Event::InputEnded(_) => unreachable!(),
            }
        }
    }

    fn line(&mut self, bytes: &[u8]) -> io::Result<()> {
        let Ok(message) = serde_json::from_slice::<Value>(bytes) else {
            return self.rpc_error(Value::Null, -32700, "Parse error");
        };
        let id = message.get("id").filter(|id| valid_id(id)).cloned();
        if message.get("jsonrpc").and_then(Value::as_str) != Some("2.0")
            || (message.get("id").is_some() && id.is_none())
        {
            return self.rpc_error(Value::Null, -32600, "Invalid request");
        }
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            return self.rpc_error(id.unwrap_or(Value::Null), -32600, "Invalid request");
        };
        let params = message.get("params").cloned().unwrap_or_else(|| json!({}));
        let Some(id) = id else {
            return self.notification(method, &params);
        };
        if !params.is_object() {
            return self.rpc_error(id, -32602, "Invalid parameters");
        }
        if self
            .running
            .as_ref()
            .and_then(|job| job.delivery.as_ref())
            .is_some_and(|delivery| delivery.id == id)
        {
            return self.rpc_error(Value::Null, -32600, "Request ID is already in use");
        }
        match method {
            "initialize" if self.connection == Connection::New => {
                if !params["protocolVersion"].is_string()
                    || !params["capabilities"].is_object()
                    || !params["clientInfo"]["name"].is_string()
                    || !params["clientInfo"]["version"].is_string()
                {
                    return self.rpc_error(id, -32602, "Invalid initialize parameters");
                }
                self.connection = Connection::Initializing;
                self.reply(
                    id,
                    json!({"protocolVersion": VERSION, "capabilities": {"tools": {}},
                    "serverInfo": {"name": "purloom-mcp", "version": env!("CARGO_PKG_VERSION")}}),
                )
            }
            "initialize" => self.rpc_error(id, -32600, "Already initialized"),
            "ping" => self.reply(id, json!({})),
            _ if self.connection != Connection::Ready => {
                self.rpc_error(id, -32002, "Server not initialized")
            }
            "tools/list" => self.reply(id, json!({"tools": tools::list(self.roots.mode)})),
            "tools/call" => self.call(id, &params),
            _ => self.rpc_error(id, -32601, "Method not found"),
        }
    }

    fn notification(&mut self, method: &str, params: &Value) -> io::Result<()> {
        match method {
            "notifications/initialized" if self.connection == Connection::Initializing => {
                self.connection = Connection::Ready
            }
            "notifications/cancelled"
                if self
                    .running
                    .as_ref()
                    .and_then(|job| job.delivery.as_ref())
                    .is_some_and(|delivery| params.get("requestId") == Some(&delivery.id)) =>
            {
                return self.revoke(CANCELLED)
            }
            _ => {}
        }
        Ok(())
    }

    fn call(&mut self, id: Value, params: &Value) -> io::Result<()> {
        let Some(name) = params["name"].as_str() else {
            return self.rpc_error(id, -32602, "A tool name is required");
        };
        let tool = match Tool::authorize(name, self.roots.mode) {
            Ok(tool) => tool,
            Err(error) => return self.tool_reply(id, json!({}), Some(error)),
        };
        let empty = json!({});
        let args = params.get("arguments").unwrap_or(&empty);
        let work = match tool.parse(args, self.roots.mode) {
            Ok(work) => work,
            Err(error) => return self.tool_reply(id, json!({}), Some(error)),
        };
        match work {
            Work::Open(source) => {
                let next_read_revision = self
                    .session
                    .as_ref()
                    .map_or(1, |session| session.revision() + 1);
                self.revoke(CANCELLED)?;
                match Session::open_mode(
                    self.roots.mode,
                    self.roots.project.as_deref(),
                    self.roots.export.as_deref(),
                    source,
                    next_read_revision,
                    self.services,
                ) {
                    Ok(session) => {
                        let rev = session.revision();
                        let sample = session.source_label();
                        self.session = Some(session);
                        self.tool_reply(
                            id,
                            json!({
                                "sample": sample,
                                "mode": self.roots.mode.as_str(),
                                "revision": rev,
                                "roots": self.roots.names()
                            }),
                            None,
                        )
                    }
                    Err(error) => self.tool_reply(id, json!({}), Some(error)),
                }
            }
            Work::Inspect => match &self.session {
                Some(session) => self.tool_reply(id, session.inspect(), None),
                None => self.no_session(id),
            },
            Work::InspectRouting => match &self.session {
                Some(session) => self.tool_reply(id, session.inspect_routing(), None),
                None => self.no_session(id),
            },
            Work::InspectDeviceCatalog {
                kind,
                include_ports,
                include_session_devices,
            } => {
                if include_session_devices && self.session.is_none() {
                    return self.no_session(id);
                }
                let session = if include_session_devices {
                    self.session.as_ref()
                } else {
                    None
                };
                let fields =
                    session::inspect_device_catalog(kind.as_deref(), include_ports, session);
                self.tool_reply(id, fields, None)
            }
            Work::InspectTimeline { sample_rate } => match &self.session {
                Some(session) => match session.inspect_timeline(sample_rate) {
                    Ok(fields) => self.tool_reply(id, fields, None),
                    Err(error) => self.tool_reply(id, json!({}), Some(error)),
                },
                None => self.no_session(id),
            },
            Work::ProposeCommands {
                expected_revision,
                label,
                commands,
                operation_id,
            } => match &mut self.session {
                Some(session) => {
                    match session.propose_commands(expected_revision, label, commands, operation_id)
                    {
                        Ok(fields) => self.tool_reply(id, fields, None),
                        Err((fields, error)) => self.tool_reply(id, fields, Some(error)),
                    }
                }
                None => self.no_session(id),
            },
            Work::InspectProposal { proposal_id } => match &self.session {
                Some(session) => match session.inspect_proposal(proposal_id) {
                    Ok(fields) => self.tool_reply(id, fields, None),
                    Err(error) => self.tool_reply(id, json!({}), Some(error)),
                },
                None => self.no_session(id),
            },
            Work::ListProposals => match &self.session {
                Some(session) => match session.list_proposals() {
                    Ok(fields) => self.tool_reply(id, fields, None),
                    Err(error) => self.tool_reply(id, json!({}), Some(error)),
                },
                None => self.no_session(id),
            },
            Work::AuditionProposal {
                proposal_id,
                duration_secs,
            } => match &self.session {
                Some(session) => match session.audition_proposal(proposal_id, duration_secs) {
                    Ok(fields) => self.tool_reply(id, fields, None),
                    Err(error) => self.tool_reply(id, json!({}), Some(error)),
                },
                None => self.no_session(id),
            },
            Work::DiscardProposal { proposal_id } => match &mut self.session {
                Some(session) => match session.discard_proposal(proposal_id) {
                    Ok(fields) => self.tool_reply(id, fields, None),
                    Err(error) => self.tool_reply(id, json!({}), Some(error)),
                },
                None => self.no_session(id),
            },
            Work::Evidence(operation, timeout) => {
                let requires_session = !matches!(operation, Operation::CleanroomVerify { .. });
                if requires_session && self.session.is_none() {
                    return self.no_session(id);
                }
                if self.running.is_some() {
                    return self.tool_reply(
                        id,
                        json!({}),
                        Some(Error("BUSY", "An evidence job still owns the slot")),
                    );
                }
                let delivery = Delivery {
                    id,
                    revision: self.session.as_ref().map(Session::revision),
                    deadline: Instant::now() + timeout,
                };
                let job = Job {
                    project: if requires_session {
                        self.session
                            .as_ref()
                            .map(|session| session.project().snapshot())
                    } else {
                        None
                    },
                    operation,
                    services: self.services,
                };
                self.start(job, delivery)
            }
        }
    }

    fn start(&mut self, job: Job, delivery: Delivery) -> io::Result<()> {
        let cancel = Arc::new(AtomicBool::new(false));
        let token = Arc::clone(&cancel);
        let events = self.events.clone();
        let run = Arc::clone(&self.runner);
        let spawn = thread::Builder::new()
            .name("mcp-evidence".into())
            .spawn(move || {
                let result =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(job, &token)))
                        .unwrap_or(Err(Error("JOB_FAILED", "The evidence job failed")))
                        .map(
                            |Artifact {
                                 bytes,
                                 fields,
                                 fault,
                             }| {
                                drop(bytes);
                                Report { fields, fault }
                            },
                        );
                let _ = events.send(Event::Completed(result));
            });
        if spawn.is_err() {
            return self.tool_reply(
                delivery.id,
                json!({}),
                Some(Error("UNAVAILABLE", "Could not start the evidence job")),
            );
        }
        self.running = Some(Running {
            cancel,
            delivery: Some(delivery),
        });
        Ok(())
    }

    fn expire(&mut self) -> io::Result<()> {
        if self
            .running
            .as_ref()
            .and_then(|job| job.delivery.as_ref())
            .is_some_and(|delivery| Instant::now() >= delivery.deadline)
        {
            self.revoke(TIMEOUT)?;
        }
        Ok(())
    }

    fn revoke(&mut self, error: Error) -> io::Result<()> {
        if let Some(job) = &mut self.running {
            job.cancel.store(true, Ordering::Release);
            if let Some(delivery) = job.delivery.take() {
                return self.tool_reply(delivery.id, json!({}), Some(error));
            }
        }
        Ok(())
    }

    fn complete(&mut self, result: Result<Report, Error>) -> io::Result<()> {
        let Some(delivery) = self.running.take().and_then(|job| job.delivery) else {
            return Ok(());
        };
        if self.session.as_ref().map(Session::revision) != delivery.revision {
            return self.tool_reply(delivery.id, json!({}), Some(CANCELLED));
        }
        if Instant::now() >= delivery.deadline {
            return self.tool_reply(delivery.id, json!({}), Some(TIMEOUT));
        }
        match result {
            Ok(Report { fields, fault }) => self.tool_reply(delivery.id, fields, fault),
            Err(error) => self.tool_reply(delivery.id, json!({}), Some(error)),
        }
    }

    fn no_session(&mut self, id: Value) -> io::Result<()> {
        self.tool_reply(
            id,
            json!({}),
            Some(Error("NO_SESSION", "Open the built-in sample first")),
        )
    }

    fn tool_reply(&mut self, id: Value, mut fields: Value, fault: Option<Error>) -> io::Result<()> {
        if let Some(Error(code, message)) = fault {
            fields["error"] = json!({"code": code, "message": message});
        }
        self.reply(
            id,
            json!({"isError": fault.is_some(), "structuredContent": fields,
            "content": [{"type": "text", "text": fields.to_string()}]}),
        )
    }

    fn reply(&mut self, id: Value, result: Value) -> io::Result<()> {
        self.send(json!({"jsonrpc": "2.0", "id": id, "result": result}))
    }

    fn rpc_error(&mut self, id: Value, code: i32, message: &str) -> io::Result<()> {
        self.send(json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}))
    }

    fn send(&mut self, message: Value) -> io::Result<()> {
        self.output.send(message)
    }
}

fn valid_id(id: &Value) -> bool {
    id.is_string() || id.is_i64() || id.is_u64()
}
