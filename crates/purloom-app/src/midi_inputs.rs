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
        self.scan(|| {});
    }

    /// Scans for new and vanished ports when the scan interval has passed.
    pub fn poll(&mut self) {
        self.poll_connections(|| {});
    }

    pub(crate) fn has_connections(&self) -> bool {
        !self.connected.is_empty()
    }

    pub(crate) fn poll_connections(&mut self, disconnected: impl FnOnce()) {
        if self.clock.now_ns() >= self.next_scan_ns {
            self.scan(disconnected);
        }
    }

    /// Closes every connection, sends All Notes Off on each and gives the senders back to their slots.
    pub fn close_all(&mut self) {
        if let Some(ports) = self.ports.as_mut() {
            for connected in std::mem::take(&mut self.connected) {
                release(ports, connected);
            }
        }
        self.refused.clear();
        self.over_capacity.clear();
        self.ports = None;
    }

    pub fn connected_names(&self) -> Vec<String> {
        self.connected
            .iter()
            .map(|connected| connected.name.clone())
            .collect()
    }

    pub fn connected_ports(&self) -> Vec<PortInfo> {
        self.connected
            .iter()
            .map(|connected| PortInfo {
                id: connected.id.clone(),
                name: connected.name.clone(),
            })
            .collect()
    }

    /// Computes `(kept, removed, added)` port lists deterministically by stable `id`,
    /// deduplicating `listed` by first occurrence and updating renamed display names in `kept`.
    pub fn diff_ports(
        connected: &[PortInfo],
        listed: &[PortInfo],
    ) -> (Vec<PortInfo>, Vec<PortInfo>, Vec<PortInfo>) {
        let deduped = deduplicate_ports(listed);
        let mut kept = Vec::new();
        let mut removed = Vec::new();
        for current in connected {
            if let Some(found) = deduped.iter().find(|port| port.id == current.id) {
                kept.push(PortInfo {
                    id: current.id.clone(),
                    name: found.name.clone(),
                });
            } else {
                removed.push(current.clone());
            }
        }
        let added = deduped
            .into_iter()
            .filter(|port| !connected.iter().any(|current| current.id == port.id))
            .collect();
        (kept, removed, added)
    }

    /// Normalizes a packet-aligned MIDI 1.0 byte slice into complete channel/system messages
    /// without heap allocation, preserving only `running_status` across calls.
    ///
    /// For arbitrary byte-split chunks that may break mid-message, mid-SysEx, or mid-System Common,
    /// use [`MidiInputs::normalize_midi_chunk`] instead.
    pub fn normalize_midi_stream(
        running_status: &mut Option<u8>,
        bytes: &[u8],
        emit: impl FnMut(&[u8]),
    ) {
        let mut decoder = MidiStreamDecoder::with_running_status(*running_status);
        decoder.feed(bytes, emit);
        *running_status = decoder.running_status();
    }

    /// Normalizes an arbitrary MIDI 1.0 byte chunk into complete channel/system messages without
    /// heap allocation, preserving partial message, SysEx, and System Common state across byte
    /// splits in `state` (initialize `*state = 0`).
    pub fn normalize_midi_chunk(state: &mut u64, bytes: &[u8], emit: impl FnMut(&[u8])) {
        let mut decoder = MidiStreamDecoder::from_state_u64(*state);
        decoder.feed(bytes, emit);
        *state = decoder.to_state_u64();
    }

    /// Decodes 14-bit MIDI pitch bend `(lsb, msb)` into `(signed -8192..=8191, normalized -1.0..=1.0)`.
    pub fn decode_pitch_bend_14bit(lsb: u8, msb: u8) -> Option<(i16, f32)> {
        if lsb > 0x7F || msb > 0x7F {
            return None;
        }
        let raw = (u16::from(msb) << 7) | u16::from(lsb);
        let signed = raw as i16 - 8192;
        let normalized = if signed < 0 {
            f32::from(signed) / 8192.0
        } else {
            f32::from(signed) / 8191.0
        };
        Some((signed, normalized.clamp(-1.0, 1.0)))
    }

    /// Decodes 7-bit MIDI channel pressure (`0..=127`) into `0.0..=1.0`.
    pub fn decode_channel_pressure(pressure: u8) -> Option<f32> {
        (pressure <= 0x7F).then(|| f32::from(pressure) / 127.0)
    }

    /// Decodes 7-bit MIDI CC 74 (MPE slide/timbre, `0..=127`) into `0.0..=1.0`.
    pub fn decode_cc74_slide(value: u8) -> Option<f32> {
        (value <= 0x7F).then(|| f32::from(value) / 127.0)
    }

    /// Returns true when 0-indexed `channel` belongs to the MPE zone configured by `master_channel` (`0` or `15`).
    pub fn mpe_zone_contains(master_channel: u8, member_count: u8, channel: u8) -> bool {
        if channel > 15 || member_count == 0 {
            return false;
        }
        let members = member_count.min(15);
        match master_channel {
            0 => (1..=members).contains(&channel),
            15 => ((15 - members)..=14).contains(&channel),
            _ => false,
        }
    }

    pub fn take_notices(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notices)
    }

    fn scan(&mut self, disconnected: impl FnOnce()) {
        self.next_scan_ns = self.clock.now_ns().saturating_add(SCAN_INTERVAL_NS);
        let Self {
            backend,
            ports,
            connected,
            refused,
            over_capacity,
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
                deduplicate_ports(&listed)
            }
            Err(error) => {
                if !*listing_failed {
                    notices.push(format!("cannot list MIDI inputs: {error}"));
                }
                *listing_failed = true;
                return;
            }
        };
        let (mut kept, vanished): (Vec<_>, Vec<_>) = std::mem::take(connected)
            .into_iter()
            .partition(|connected| listed.iter().any(|port| port.id == connected.id));
        for open in &mut kept {
            if let Some(updated) = listed.iter().find(|port| port.id == open.id) {
                if open.name != updated.name {
                    open.name.clone_from(&updated.name);
                }
            }
        }
        *connected = kept;
        let removed = !vanished.is_empty();
        for connected in vanished {
            notices.push(format!("MIDI input {} disconnected", connected.name));
            release(ports, connected);
        }
        // A newly connected driver may deliver its first callback inside connect().
        if removed {
            disconnected();
        }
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
                Ok(connection) => {
                    connected.push(Connected {
                        id: port.id.clone(),
                        name: port.name.clone(),
                        connection,
                    });
                }
                Err((error, sender)) => {
                    drop(ports.return_sender(sender.slot(), sender));
                    notices.push(format!("cannot open MIDI input {}: {error}", port.name));
                    refused.insert(port.id.clone());
                }
            }
        }
    }
}

fn deduplicate_ports(listed: &[PortInfo]) -> Vec<PortInfo> {
    let mut seen = BTreeSet::new();
    let mut unique = Vec::with_capacity(listed.len());
    for port in listed {
        if seen.insert(port.id.clone()) {
            unique.push(port.clone());
        }
    }
    unique
}

fn release(ports: &mut MidiPorts, connected: Connected) {
    let mut sender = connected.connection.close();
    sender.all_notes_off();
    drop(ports.return_sender(sender.slot(), sender));
}

/// Zero-allocation MIDI 1.0 byte-stream normalizer handling running status, interleaved
/// System Real-Time (`0xF8..=0xFF`), System Common (`0xF0..=0xF7`), and SysEx framing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct MidiStreamDecoder {
    running_status: Option<u8>,
    active_status: Option<u8>,
    data: [u8; 2],
    expected_data: u8,
    data_len: u8,
    in_sysex: bool,
    system_skip: u8,
}

impl MidiStreamDecoder {
    pub(crate) const fn with_running_status(running_status: Option<u8>) -> Self {
        Self {
            running_status,
            active_status: None,
            data: [0; 2],
            expected_data: 0,
            data_len: 0,
            in_sysex: false,
            system_skip: 0,
        }
    }

    pub(crate) const fn running_status(&self) -> Option<u8> {
        self.running_status
    }

    pub(crate) const fn from_state_u64(state: u64) -> Self {
        let rs_raw = (state & 0xFF) as u8;
        let running_status = if rs_raw >= 0x80 && rs_raw < 0xF0 {
            Some(rs_raw)
        } else {
            None
        };
        let ac_raw = ((state >> 8) & 0xFF) as u8;
        let active_status = if ac_raw >= 0x80 && ac_raw < 0xF0 {
            Some(ac_raw)
        } else {
            None
        };
        let d0 = ((state >> 16) & 0x7F) as u8;
        let d1 = ((state >> 24) & 0x7F) as u8;
        let expected_raw = ((state >> 32) & 0x03) as u8;
        let expected_data = if expected_raw > 2 { 2 } else { expected_raw };
        let data_len_raw = ((state >> 34) & 0x03) as u8;
        let data_len = if data_len_raw > 1 { 1 } else { data_len_raw };
        let in_sysex = ((state >> 36) & 0x01) != 0;
        let skip_raw = ((state >> 37) & 0x03) as u8;
        let system_skip = if skip_raw > 2 { 2 } else { skip_raw };
        Self {
            running_status,
            active_status,
            data: [d0, d1],
            expected_data,
            data_len,
            in_sysex,
            system_skip,
        }
    }

    pub(crate) const fn to_state_u64(self) -> u64 {
        let rs = match self.running_status {
            Some(b) => b as u64,
            None => 0,
        };
        let ac = match self.active_status {
            Some(b) => b as u64,
            None => 0,
        };
        let d0 = (self.data[0] & 0x7F) as u64;
        let d1 = (self.data[1] & 0x7F) as u64;
        let exp = (self.expected_data & 0x03) as u64;
        let len = (self.data_len & 0x03) as u64;
        let sysex = if self.in_sysex { 1_u64 } else { 0_u64 };
        let skip = (self.system_skip & 0x03) as u64;
        rs | (ac << 8)
            | (d0 << 16)
            | (d1 << 24)
            | (exp << 32)
            | (len << 34)
            | (sysex << 36)
            | (skip << 37)
    }

    #[allow(dead_code)]
    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn feed(&mut self, bytes: &[u8], mut emit: impl FnMut(&[u8])) {
        for &byte in bytes {
            if byte >= 0xF8 {
                // System Real-Time may appear anywhere without altering running status or partial message state.
                emit(&[byte]);
                continue;
            }
            if byte >= 0xF0 {
                // System Common cancels running status and any in-progress channel voice message.
                self.running_status = None;
                self.active_status = None;
                self.expected_data = 0;
                self.data_len = 0;
                match byte {
                    0xF0 => {
                        self.in_sysex = true;
                        self.system_skip = 0;
                        emit(&[byte]);
                    }
                    0xF7 => {
                        self.in_sysex = false;
                        self.system_skip = 0;
                    }
                    0xF1 | 0xF3 => {
                        self.in_sysex = false;
                        self.system_skip = 1;
                        emit(&[byte]);
                    }
                    0xF2 => {
                        self.in_sysex = false;
                        self.system_skip = 2;
                        emit(&[byte]);
                    }
                    0xF4..=0xF6 => {
                        self.in_sysex = false;
                        self.system_skip = 0;
                        emit(&[byte]);
                    }
                    _ => {}
                }
                continue;
            }
            if byte >= 0x80 {
                self.in_sysex = false;
                self.system_skip = 0;
                self.running_status = Some(byte);
                self.active_status = Some(byte);
                self.expected_data = channel_voice_data_len(byte);
                self.data_len = 0;
                continue;
            }
            // Data byte (0x00..=0x7F).
            if self.in_sysex {
                continue;
            }
            if self.system_skip > 0 {
                self.system_skip -= 1;
                continue;
            }
            if self.active_status.is_none() {
                if let Some(status) = self.running_status {
                    self.active_status = Some(status);
                    self.expected_data = channel_voice_data_len(status);
                    self.data_len = 0;
                }
            }
            let Some(status) = self.active_status else {
                // Orphaned data byte with no running status: pass through so invalid count increments.
                emit(&[byte]);
                continue;
            };
            let idx = usize::from(self.data_len);
            self.data[idx] = byte;
            self.data_len += 1;
            if self.data_len >= self.expected_data {
                if self.expected_data == 1 {
                    emit(&[status, self.data[0]]);
                } else {
                    emit(&[status, self.data[0], self.data[1]]);
                }
                self.active_status = None;
                self.data_len = 0;
            }
        }
    }
}

const fn channel_voice_data_len(status: u8) -> u8 {
    match status & 0xF0 {
        0xC0 | 0xD0 => 1,
        _ => 2,
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MpeZone {
    Lower,
    Upper,
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct MpeZoneConfig {
    pub lower_members: u8,
    pub upper_members: u8,
}

#[allow(dead_code)]
impl MpeZoneConfig {
    /// Applies MPE Configuration Message (RPN `0x0006` Data Entry MSB) on master channel `0` or `15`.
    /// Per MPE 1.0 §2.1.1, values `> 15` (`0x10..=0x7F`) are invalid and ignored.
    /// Enforces non-overlapping member channels across Lower and Upper zones.
    pub(crate) fn apply_mcm(&mut self, channel: u8, member_count: u8) -> bool {
        if member_count > 15 {
            return false;
        }
        let count = member_count;
        match channel {
            0 => {
                self.lower_members = count;
                if count == 15 {
                    self.upper_members = 0;
                } else if count > 0 && self.upper_members > 0 {
                    self.upper_members = self.upper_members.min(14 - count);
                }
                true
            }
            15 => {
                self.upper_members = count;
                if count == 15 {
                    self.lower_members = 0;
                } else if count > 0 && self.lower_members > 0 {
                    self.lower_members = self.lower_members.min(14 - count);
                }
                true
            }
            _ => false,
        }
    }

    pub(crate) fn zone_for_member(&self, channel: u8) -> Option<MpeZone> {
        if MidiInputs::mpe_zone_contains(0, self.lower_members, channel) {
            Some(MpeZone::Lower)
        } else if MidiInputs::mpe_zone_contains(15, self.upper_members, channel) {
            Some(MpeZone::Upper)
        } else {
            None
        }
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum MpeEvent {
    NoteOn {
        zone: MpeZone,
        channel: u8,
        key: u8,
        velocity: u8,
    },
    NoteOff {
        zone: MpeZone,
        channel: u8,
        key: u8,
        release_velocity: u8,
    },
    PitchBend {
        zone: MpeZone,
        channel: u8,
        key: Option<u8>,
        raw_14bit: i16,
        normalized: f32,
    },
    ChannelPressure {
        zone: MpeZone,
        channel: u8,
        key: Option<u8>,
        value: f32,
    },
    Slide {
        zone: MpeZone,
        channel: u8,
        key: Option<u8>,
        value: f32,
    },
    ZoneConfigChanged {
        lower_members: u8,
        upper_members: u8,
    },
}

#[allow(dead_code)]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct MpeTracker {
    config: MpeZoneConfig,
    rpn_msb: [Option<u8>; 16],
    rpn_lsb: [Option<u8>; 16],
    active_notes: [Option<u8>; 16],
}

#[allow(dead_code)]
impl MpeTracker {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn config(&self) -> MpeZoneConfig {
        self.config
    }

    pub(crate) fn active_key(&self, channel: u8) -> Option<u8> {
        self.active_notes
            .get(usize::from(channel))
            .copied()
            .flatten()
    }

    pub(crate) fn process(&mut self, msg: &[u8]) -> Option<MpeEvent> {
        let &status = msg.first()?;
        if !(0x80..=0xEF).contains(&status) {
            return None;
        }
        let ch = status & 0x0F;
        let ch_idx = usize::from(ch);
        let msg_type = status & 0xF0;
        let expected = usize::from(channel_voice_data_len(status));
        if msg.len() != 1 + expected || msg[1..].iter().any(|&b| b > 0x7F) {
            return None;
        }

        if msg_type == 0xB0 {
            let cc = msg[1];
            let val = msg[2];
            match cc {
                101 => {
                    self.rpn_msb[ch_idx] = Some(val);
                    if self.rpn_lsb[ch_idx] == Some(0x7F) && val == 0x7F {
                        self.rpn_msb[ch_idx] = None;
                        self.rpn_lsb[ch_idx] = None;
                    }
                    return None;
                }
                100 => {
                    self.rpn_lsb[ch_idx] = Some(val);
                    if self.rpn_msb[ch_idx] == Some(0x7F) && val == 0x7F {
                        self.rpn_msb[ch_idx] = None;
                        self.rpn_lsb[ch_idx] = None;
                    }
                    return None;
                }
                98 | 99 => {
                    self.rpn_msb[ch_idx] = None;
                    self.rpn_lsb[ch_idx] = None;
                    return None;
                }
                6 if self.rpn_msb[ch_idx] == Some(0) && self.rpn_lsb[ch_idx] == Some(6) => {
                    if self.config.apply_mcm(ch, val) {
                        for (idx, key) in self.active_notes.iter_mut().enumerate() {
                            if self.config.zone_for_member(idx as u8).is_none() {
                                *key = None;
                            }
                        }
                        return Some(MpeEvent::ZoneConfigChanged {
                            lower_members: self.config.lower_members,
                            upper_members: self.config.upper_members,
                        });
                    }
                    return None;
                }
                74 => {
                    let zone = self.config.zone_for_member(ch)?;
                    let value = MidiInputs::decode_cc74_slide(val)?;
                    return Some(MpeEvent::Slide {
                        zone,
                        channel: ch,
                        key: self.active_notes[ch_idx],
                        value,
                    });
                }
                _ => return None,
            }
        }

        let zone = self.config.zone_for_member(ch)?;
        match msg_type {
            0x90 if msg[2] > 0 => {
                let key = msg[1];
                self.active_notes[ch_idx] = Some(key);
                Some(MpeEvent::NoteOn {
                    zone,
                    channel: ch,
                    key,
                    velocity: msg[2],
                })
            }
            0x80 | 0x90 => {
                let key = msg[1];
                if self.active_notes[ch_idx] == Some(key) {
                    self.active_notes[ch_idx] = None;
                }
                Some(MpeEvent::NoteOff {
                    zone,
                    channel: ch,
                    key,
                    release_velocity: msg[2],
                })
            }
            0xE0 => {
                let (raw_14bit, normalized) = MidiInputs::decode_pitch_bend_14bit(msg[1], msg[2])?;
                Some(MpeEvent::PitchBend {
                    zone,
                    channel: ch,
                    key: self.active_notes[ch_idx],
                    raw_14bit,
                    normalized,
                })
            }
            0xD0 => {
                let value = MidiInputs::decode_channel_pressure(msg[1])?;
                Some(MpeEvent::ChannelPressure {
                    zone,
                    channel: ch,
                    key: self.active_notes[ch_idx],
                    value,
                })
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn port(id: &str, name: &str) -> PortInfo {
        PortInfo {
            id: id.to_owned(),
            name: name.to_owned(),
        }
    }

    #[test]
    fn decoder_expands_running_status_and_handles_realtime_common_and_sysex() {
        let mut decoder = MidiStreamDecoder::default();
        let mut out: Vec<Vec<u8>> = Vec::new();

        // Running status across NoteOn (0x90), interleaved 0xF8 realtime, and split chunks.
        decoder.feed(&[0x90, 60, 100, 64], |m| out.push(m.to_vec()));
        decoder.feed(&[0xF8, 90, 67, 0], |m| out.push(m.to_vec()));
        assert_eq!(
            out,
            vec![
                vec![0x90, 60, 100],
                vec![0xF8],
                vec![0x90, 64, 90],
                vec![0x90, 67, 0],
            ]
        );
        out.clear();

        // 1-byte Channel Pressure running status + interleaved 0xFE Active Sensing.
        decoder.feed(&[0xD2, 40, 0xFE, 80], |m| out.push(m.to_vec()));
        assert_eq!(out, vec![vec![0xD2, 40], vec![0xFE], vec![0xD2, 80]]);
        out.clear();

        // System Common (0xF6 Tune Request) clears running status -> orphaned data byte emitted raw.
        decoder.feed(&[0xF6, 60], |m| out.push(m.to_vec()));
        assert_eq!(out, vec![vec![0xF6], vec![60]]);
        out.clear();

        // SysEx framing consumes payload and clears running status cleanly.
        decoder.feed(
            &[0x90, 60, 100, 0xF0, 0x7E, 0x7F, 0x06, 0x01, 0xF7, 61],
            |m| out.push(m.to_vec()),
        );
        assert_eq!(out, vec![vec![0x90, 60, 100], vec![0xF0], vec![61]]);
    }

    #[test]
    fn decoder_handles_system_common_data_bytes_without_corrupting_stream() {
        let mut decoder = MidiStreamDecoder::default();
        let mut out: Vec<Vec<u8>> = Vec::new();
        // MTC quarter frame (1 data), Song Position Pointer (2 data), then Note On.
        decoder.feed(&[0xF1, 0x12, 0xF2, 0x01, 0x02, 0x80, 60, 0], |m| {
            out.push(m.to_vec())
        });
        assert_eq!(out, vec![vec![0xF1], vec![0xF2], vec![0x80, 60, 0]]);
    }

    #[test]
    fn mpe_zone_configuration_and_per_note_expression_tracking() {
        let mut tracker = MpeTracker::new();
        // Configure Lower Zone with 7 member channels (1..=7) on master channel 0.
        assert_eq!(tracker.process(&[0xB0, 101, 0]), None);
        assert_eq!(tracker.process(&[0xB0, 100, 6]), None);
        assert_eq!(
            tracker.process(&[0xB0, 6, 7]),
            Some(MpeEvent::ZoneConfigChanged {
                lower_members: 7,
                upper_members: 0
            })
        );
        // Configure Upper Zone with 10 member channels -> clamps Lower Zone to 4 so non-overlapping!
        assert_eq!(tracker.process(&[0xBF, 101, 0]), None);
        assert_eq!(tracker.process(&[0xBF, 100, 6]), None);
        assert_eq!(
            tracker.process(&[0xBF, 6, 10]),
            Some(MpeEvent::ZoneConfigChanged {
                lower_members: 4,
                upper_members: 10
            })
        );
        assert_eq!(tracker.config().zone_for_member(4), Some(MpeZone::Lower));
        assert_eq!(tracker.config().zone_for_member(5), Some(MpeZone::Upper));
        assert_eq!(tracker.config().zone_for_member(0), None);
        assert_eq!(tracker.config().zone_for_member(15), None);

        // NoteOn on Lower member channel 2 binds key 62 for subsequent bend/pressure/slide.
        assert_eq!(
            tracker.process(&[0x92, 62, 110]),
            Some(MpeEvent::NoteOn {
                zone: MpeZone::Lower,
                channel: 2,
                key: 62,
                velocity: 110
            })
        );
        assert_eq!(tracker.active_key(2), Some(62));

        let bend = tracker.process(&[0xE2, 0x00, 0x40]).unwrap();
        assert_eq!(
            bend,
            MpeEvent::PitchBend {
                zone: MpeZone::Lower,
                channel: 2,
                key: Some(62),
                raw_14bit: 0,
                normalized: 0.0
            }
        );

        let press = tracker.process(&[0xD2, 127]).unwrap();
        assert_eq!(
            press,
            MpeEvent::ChannelPressure {
                zone: MpeZone::Lower,
                channel: 2,
                key: Some(62),
                value: 1.0
            }
        );

        let slide = tracker.process(&[0xB2, 74, 0]).unwrap();
        assert_eq!(
            slide,
            MpeEvent::Slide {
                zone: MpeZone::Lower,
                channel: 2,
                key: Some(62),
                value: 0.0
            }
        );

        // NoteOff releases active key.
        assert_eq!(
            tracker.process(&[0x82, 62, 64]),
            Some(MpeEvent::NoteOff {
                zone: MpeZone::Lower,
                channel: 2,
                key: 62,
                release_velocity: 64
            })
        );
        assert_eq!(tracker.active_key(2), None);
    }

    #[test]
    fn diff_ports_deduplicates_preserves_order_and_updates_renames() {
        let connected = vec![port("a", "Old Keys"), port("b", "Pads")];
        let listed = vec![
            port("c", "New Knob"),
            port("a", "Renamed Keys"),
            port("c", "Duplicate Ignored"),
        ];
        let (kept, removed, added) = MidiInputs::diff_ports(&connected, &listed);
        assert_eq!(kept, vec![port("a", "Renamed Keys")]);
        assert_eq!(removed, vec![port("b", "Pads")]);
        assert_eq!(added, vec![port("c", "New Knob")]);
    }

    #[test]
    fn normalize_midi_chunk_preserves_split_note_sysex_and_system_common_state() {
        let mut state = 0_u64;
        let mut out: Vec<Vec<u8>> = Vec::new();

        // Split Note On across calls: [0x90, 60] + [100]
        MidiInputs::normalize_midi_chunk(&mut state, &[0x90, 60], |m| out.push(m.to_vec()));
        assert!(out.is_empty());
        MidiInputs::normalize_midi_chunk(&mut state, &[100], |m| out.push(m.to_vec()));
        assert_eq!(out, vec![vec![0x90, 60, 100]]);
        out.clear();

        // Split SysEx across calls: [0xF0, 0x7E, 0x7F] + [0x06, 0x01, 0xF7]
        MidiInputs::normalize_midi_chunk(&mut state, &[0xF0, 0x7E, 0x7F], |m| out.push(m.to_vec()));
        assert_eq!(out, vec![vec![0xF0]]);
        out.clear();
        MidiInputs::normalize_midi_chunk(&mut state, &[0x06, 0x01, 0xF7], |m| out.push(m.to_vec()));
        assert!(out.is_empty(), "split SysEx leaked payload bytes: {out:?}");

        // Split System Common Song Position Pointer: [0xF2, 0x01] + [0x02]
        MidiInputs::normalize_midi_chunk(&mut state, &[0xF2, 0x01], |m| out.push(m.to_vec()));
        assert_eq!(out, vec![vec![0xF2]]);
        out.clear();
        MidiInputs::normalize_midi_chunk(&mut state, &[0x02], |m| out.push(m.to_vec()));
        assert!(
            out.is_empty(),
            "split System Common leaked data byte: {out:?}"
        );
    }

    #[test]
    fn mpe_tracker_clears_rpn_on_nrpn_and_rejects_mcm_values_above_15() {
        let mut tracker = MpeTracker::new();
        // Select RPN 0x0006 and set Lower Zone to 10 members.
        assert_eq!(tracker.process(&[0xB0, 101, 0]), None);
        assert_eq!(tracker.process(&[0xB0, 100, 6]), None);
        assert_eq!(
            tracker.process(&[0xB0, 6, 10]),
            Some(MpeEvent::ZoneConfigChanged {
                lower_members: 10,
                upper_members: 0,
            })
        );

        // Sending NRPN (CC 99 / CC 98) must clear active RPN 0x0006 so CC 6 does not shrink zone.
        assert_eq!(tracker.process(&[0xB0, 99, 1]), None);
        assert_eq!(tracker.process(&[0xB0, 98, 2]), None);
        assert_eq!(tracker.process(&[0xB0, 6, 1]), None);
        assert_eq!(tracker.config().lower_members, 10);

        // Also CC 98 alone clears active RPN.
        assert_eq!(tracker.process(&[0xB0, 101, 0]), None);
        assert_eq!(tracker.process(&[0xB0, 100, 6]), None);
        assert_eq!(tracker.process(&[0xB0, 98, 0]), None);
        assert_eq!(tracker.process(&[0xB0, 6, 2]), None);
        assert_eq!(tracker.config().lower_members, 10);

        // Re-select RPN 0x0006 and verify values > 15 (0x10..=0x7F) are ignored per MPE 1.0 §2.1.1.
        assert_eq!(tracker.process(&[0xB0, 101, 0]), None);
        assert_eq!(tracker.process(&[0xB0, 100, 6]), None);
        assert_eq!(tracker.process(&[0xB0, 6, 16]), None);
        assert_eq!(tracker.process(&[0xB0, 6, 127]), None);
        assert_eq!(tracker.config().lower_members, 10);
    }
}
