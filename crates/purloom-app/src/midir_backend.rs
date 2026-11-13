use std::sync::{Arc, Mutex, PoisonError};

use midir::{Ignore, MidiInput, MidiInputConnection};
use purloom_engine::MidiSender;

use crate::midi_inputs::{MidiBackend, MidiConnection, MidiError, PortInfo};

const CLIENT_NAME: &str = "Purloom Studio";
const CONNECTION_NAME: &str = "purloom input";

type SharedSender = Arc<Mutex<Option<MidiSender>>>;

pub struct MidirBackend {
    listing: MidiInput,
}

impl MidirBackend {
    pub fn new() -> Result<Self, MidiError> {
        open_input().map(|listing| Self { listing })
    }
}

fn open_input() -> Result<MidiInput, MidiError> {
    let mut input = MidiInput::new(CLIENT_NAME).map_err(|error| MidiError(error.to_string()))?;
    input.ignore(Ignore::All);
    Ok(input)
}

fn reclaim(shared: &SharedSender) -> MidiSender {
    shared
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
        .expect("the sender is taken back once, after the callback has stopped")
}

fn on_message(_stamp_us: u64, bytes: &[u8], shared: &mut SharedSender) {
    if let Ok(mut slot) = shared.try_lock() {
        if let Some(sender) = slot.as_mut() {
            sender.push_raw(bytes);
        }
    }
}

impl MidiBackend for MidirBackend {
    fn ports(&mut self) -> Result<Vec<PortInfo>, MidiError> {
        Ok(self
            .listing
            .ports()
            .iter()
            .filter_map(|port| {
                let name = self.listing.port_name(port).ok()?;
                Some(PortInfo {
                    id: port.id(),
                    name,
                })
            })
            .collect())
    }

    fn connect(
        &mut self,
        id: &str,
        sender: MidiSender,
    ) -> Result<Box<dyn MidiConnection>, (MidiError, MidiSender)> {
        let input = match open_input() {
            Ok(input) => input,
            Err(error) => return Err((error, sender)),
        };
        let Some(port) = input.find_port_by_id(id) else {
            return Err((MidiError(format!("the MIDI input {id} is gone")), sender));
        };
        let shared: SharedSender = Arc::new(Mutex::new(Some(sender)));
        match input.connect(&port, CONNECTION_NAME, on_message, Arc::clone(&shared)) {
            Ok(connection) => Ok(Box::new(MidirConnection { connection, shared })),
            Err(error) => Err((MidiError(error.to_string()), reclaim(&shared))),
        }
    }
}

struct MidirConnection {
    connection: MidiInputConnection<SharedSender>,
    shared: SharedSender,
}

impl MidiConnection for MidirConnection {
    fn close(self: Box<Self>) -> MidiSender {
        let Self { connection, shared } = *self;
        drop(connection.close());
        reclaim(&shared)
    }
}
