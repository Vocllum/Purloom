use std::sync::{Arc, Mutex, PoisonError};

use midir::{Ignore, MidiInput, MidiInputConnection};
use purloom_engine::MidiSender;

use crate::midi_inputs::{MidiBackend, MidiConnection, MidiError, MidiStreamDecoder, PortInfo};

const CLIENT_NAME: &str = "Purloom Studio";
const CONNECTION_NAME: &str = "purloom input";

struct CallbackState {
    sender: Option<MidiSender>,
    decoder: MidiStreamDecoder,
}

type SharedSender = Arc<Mutex<CallbackState>>;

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
        .sender
        .take()
        .expect("the sender is taken back once, after the callback has stopped")
}

fn on_message(_stamp_us: u64, bytes: &[u8], shared: &mut SharedSender) {
    if let Ok(mut slot) = shared.try_lock() {
        let CallbackState {
            sender: Some(sender),
            decoder,
        } = &mut *slot
        else {
            return;
        };
        decoder.feed(bytes, |msg| sender.push_raw(msg));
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
        let shared: SharedSender = Arc::new(Mutex::new(CallbackState {
            sender: Some(sender),
            decoder: MidiStreamDecoder::default(),
        }));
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

#[cfg(test)]
mod tests {
    use purloom_engine::{ManualClock, MidiPorts, Telemetry};

    use super::*;

    #[test]
    fn on_message_normalizes_running_status_realtime_and_common_reset() {
        let clock = Arc::new(ManualClock::new(0));
        let telemetry = Arc::new(Telemetry::new());
        let (mut ports, _consumers) = MidiPorts::new(clock, Arc::clone(&telemetry));
        let sender = ports.take_sender(0).unwrap();
        let mut shared: SharedSender = Arc::new(Mutex::new(CallbackState {
            sender: Some(sender),
            decoder: MidiStreamDecoder::default(),
        }));

        // Note On + running status second note + interleaved 0xF8 realtime.
        on_message(10, &[0x90, 60, 100, 0xF8, 64, 90], &mut shared);
        assert_eq!(telemetry.midi_accepted(), 2);
        assert_eq!(telemetry.midi_unsupported(), 1);
        assert_eq!(telemetry.midi_invalid(), 0);

        // Tune Request (0xF6) clears running status, so trailing data byte is invalid.
        on_message(20, &[0xF6, 60], &mut shared);
        assert_eq!(telemetry.midi_unsupported(), 2);
        assert_eq!(telemetry.midi_invalid(), 1);

        let reclaimed = reclaim(&shared);
        assert_eq!(reclaimed.slot(), 0);
        assert!(ports.return_sender(0, reclaimed).is_ok());
    }
}
