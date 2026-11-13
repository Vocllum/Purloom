use std::collections::BTreeSet;
use std::fmt;
use std::sync::Arc;

use purloom_engine::{Clock, MidiPorts, MidiSender, MAX_MIDI_PORTS};

pub const SCAN_INTERVAL_NS: u64 = 1_000_000_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortInfo {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MidiError(pub String);

impl fmt::Display for MidiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for MidiError {}

/// An open input port; closing it hands the sender back after the platform callback can no longer run.
pub trait MidiConnection {
    fn close(self: Box<Self>) -> MidiSender;
}

/// Ports are named by their stable id, never by name or position.
pub trait MidiBackend {
    fn ports(&mut self) -> Result<Vec<PortInfo>, MidiError>;

    fn connect(
        &mut self,
        id: &str,
        sender: MidiSender,
    ) -> Result<Box<dyn MidiConnection>, (MidiError, MidiSender)>;
}

struct Connected {
    id: String,
    name: String,
    connection: Box<dyn MidiConnection>,
}

/// Keeps one connection per input port, scanning for ports that appear or vanish about once a second.
pub struct MidiInputs {
    backend: Box<dyn MidiBackend>,
    clock: Arc<dyn Clock>,
    ports: Option<MidiPorts>,
    connected: Vec<Connected>,
    refused: BTreeSet<String>,
    over_capacity: BTreeSet<String>,
    cleaning: Vec<MidiSender>,
    next_scan_ns: u64,
    listing_failed: bool,
    notices: Vec<String>,
}

impl MidiInputs {
    pub fn new(backend: Box<dyn MidiBackend>, clock: Arc<dyn Clock>) -> Self {
        Self {
            backend,
            clock,
            ports: None,
            connected: Vec::new(),
            refused: BTreeSet::new(),
            over_capacity: BTreeSet::new(),
            cleaning: Vec::new(),
            next_scan_ns: 0,
            listing_failed: false,
            notices: Vec::new(),
        }
    }

    /// Connects every input port to the senders of `ports`, closing the connections made for earlier ones.
    pub fn bind(&mut self, ports: MidiPorts) {
        self.close_all();
        self.ports = Some(ports);
        self.refused.clear();
        self.over_capacity.clear();
        self.scan();
    }

    /// Scans for new and vanished ports when the scan interval has passed.
    pub fn poll(&mut self) {
        if self.clock.now_ns() >= self.next_scan_ns {
            self.scan();
        }
    }

    /// Closes every connection, sends All Notes Off on each and gives the senders back to their slots.
    pub fn close_all(&mut self) {
        if let Some(ports) = self.ports.as_mut() {
            for connected in std::mem::take(&mut self.connected) {
                release(ports, &mut self.cleaning, connected);
            }
            finish_cleaning(ports, &mut self.cleaning);
        }
        self.cleaning.clear();
        self.ports = None;
    }

    pub fn connected_names(&self) -> Vec<String> {
        self.connected
            .iter()
            .map(|connected| connected.name.clone())
            .collect()
    }

    pub fn take_notices(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notices)
    }

    fn scan(&mut self) {
        self.next_scan_ns = self.clock.now_ns().saturating_add(SCAN_INTERVAL_NS);
        let Self {
            backend,
            ports,
            connected,
            refused,
            over_capacity,
            cleaning,
            listing_failed,
            notices,
            ..
        } = self;
        let Some(ports) = ports.as_mut() else {
            return;
        };
        let listed = match backend.ports() {
            Ok(listed) => {
                *listing_failed = false;
                listed
            }
            Err(error) => {
                if !*listing_failed {
                    notices.push(format!("cannot list MIDI inputs: {error}"));
                }
                *listing_failed = true;
                return;
            }
        };
        let (kept, vanished): (Vec<_>, Vec<_>) = std::mem::take(connected)
            .into_iter()
            .partition(|connected| listed.iter().any(|port| port.id == connected.id));
        *connected = kept;
        for connected in vanished {
            notices.push(format!("MIDI input {} disconnected", connected.name));
            release(ports, cleaning, connected);
        }
        finish_cleaning(ports, cleaning);
        refused.retain(|id| listed.iter().any(|port| port.id == *id));
        over_capacity.retain(|id| listed.iter().any(|port| port.id == *id));
        for port in &listed {
            if connected.iter().any(|open| open.id == port.id) || refused.contains(&port.id) {
                continue;
            }
            let Some(sender) = (0..MAX_MIDI_PORTS).find_map(|slot| ports.take_sender(slot)) else {
                if over_capacity.insert(port.id.clone()) {
                    notices.push(format!(
                        "more than {MAX_MIDI_PORTS} MIDI inputs; {} is not used",
                        port.name
                    ));
                }
                continue;
            };
            over_capacity.remove(&port.id);
            match backend.connect(&port.id, sender) {
                Ok(connection) => connected.push(Connected {
                    id: port.id.clone(),
                    name: port.name.clone(),
                    connection,
                }),
                Err((error, sender)) => {
                    drop(ports.return_sender(sender.slot(), sender));
                    notices.push(format!("cannot open MIDI input {}: {error}", port.name));
                    refused.insert(port.id.clone());
                }
            }
        }
    }
}

fn release(ports: &mut MidiPorts, cleaning: &mut Vec<MidiSender>, connected: Connected) {
    let mut sender = connected.connection.close();
    if sender.all_notes_off() {
        drop(ports.return_sender(sender.slot(), sender));
    } else {
        cleaning.push(sender);
    }
}

fn finish_cleaning(ports: &mut MidiPorts, cleaning: &mut Vec<MidiSender>) {
    for mut sender in std::mem::take(cleaning) {
        if sender.all_notes_off() {
            drop(ports.return_sender(sender.slot(), sender));
        } else {
            cleaning.push(sender);
        }
    }
}
