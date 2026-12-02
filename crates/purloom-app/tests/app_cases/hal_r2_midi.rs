use crate::sim;

use std::sync::Arc;

use purloom_app::{MidiInputs, PortInfo};
use purloom_engine::ManualClock;
use sim::{Log, SimMidi};

const SECOND: u64 = 1_000_000_000;

fn port(id: &str, name: &str) -> PortInfo {
    PortInfo {
        id: id.to_owned(),
        name: name.to_owned(),
    }
}

#[test]
fn normalize_midi_stream_expands_running_status_and_preserves_across_realtime() {
    let mut running = None;
    let mut messages: Vec<Vec<u8>> = Vec::new();
    let raw = [
        0x90, 60, 100,  // Note On ch 0
        0xF8, // System Real-Time Clock (must NOT break running status)
        64, 96,   // Running status Note On ch 0
        0xF6, // Tune Request (System Common clears running status)
        67,   // Orphaned data byte -> passed raw so invalid counter increments
    ];
    MidiInputs::normalize_midi_stream(&mut running, &raw, |msg| messages.push(msg.to_vec()));
    assert_eq!(
        messages,
        vec![
            vec![0x90, 60, 100],
            vec![0xF8],
            vec![0x90, 64, 96],
            vec![0xF6],
            vec![67],
        ]
    );
    assert_eq!(running, None);
}

#[test]
fn mpe_helpers_decode_14bit_bend_pressure_slide_and_zone_membership() {
    assert_eq!(
        MidiInputs::decode_pitch_bend_14bit(0x00, 0x00),
        Some((-8192, -1.0))
    );
    assert_eq!(
        MidiInputs::decode_pitch_bend_14bit(0x00, 0x40),
        Some((0, 0.0))
    );
    assert_eq!(
        MidiInputs::decode_pitch_bend_14bit(0x7F, 0x7F),
        Some((8191, 1.0))
    );
    assert_eq!(MidiInputs::decode_pitch_bend_14bit(0x80, 0x40), None);

    assert_eq!(MidiInputs::decode_channel_pressure(0), Some(0.0));
    assert_eq!(MidiInputs::decode_channel_pressure(127), Some(1.0));
    assert_eq!(MidiInputs::decode_channel_pressure(128), None);

    assert_eq!(MidiInputs::decode_cc74_slide(0), Some(0.0));
    assert_eq!(MidiInputs::decode_cc74_slide(127), Some(1.0));
    assert_eq!(MidiInputs::decode_cc74_slide(200), None);

    // Lower zone master = 0, 7 members -> channels 1..=7.
    assert!(!MidiInputs::mpe_zone_contains(0, 7, 0));
    assert!(MidiInputs::mpe_zone_contains(0, 7, 1));
    assert!(MidiInputs::mpe_zone_contains(0, 7, 7));
    assert!(!MidiInputs::mpe_zone_contains(0, 7, 8));

    // Upper zone master = 15, 4 members -> channels 11..=14.
    assert!(!MidiInputs::mpe_zone_contains(15, 4, 15));
    assert!(MidiInputs::mpe_zone_contains(15, 4, 14));
    assert!(MidiInputs::mpe_zone_contains(15, 4, 11));
    assert!(!MidiInputs::mpe_zone_contains(15, 4, 10));
    assert!(!MidiInputs::mpe_zone_contains(1, 4, 2));
}

#[test]
fn hotplug_handles_duplicate_ids_reorders_renames_and_connected_ports() {
    let clock = Arc::new(ManualClock::new(0));
    let midi = SimMidi::new(Log::default());
    // Add duplicate ID in listing + duplicate display name on distinct IDs.
    midi.add_port("id-1", "Controller");
    midi.add_port("id-1", "Controller Duplicate");
    midi.add_port("id-2", "Controller");

    let mut inputs = MidiInputs::new(midi.backend(), clock.clone());
    let (ports, _consumers) =
        purloom_engine::MidiPorts::new(clock.clone(), Arc::new(purloom_engine::Telemetry::new()));
    inputs.bind(ports);

    assert_eq!(
        inputs.connected_ports(),
        vec![port("id-1", "Controller"), port("id-2", "Controller")]
    );
    assert_eq!(midi.connects(), vec!["id-1".to_owned(), "id-2".to_owned()]);

    // Reorder and rename id-1 without dropping its connection; remove id-2.
    midi.remove_port("id-1");
    midi.remove_port("id-2");
    midi.add_port("id-3", "New Pad");
    midi.add_port("id-1", "Controller Renamed");
    clock.advance(SECOND);
    inputs.poll();

    assert_eq!(midi.closes(), vec!["id-2".to_owned()]);
    assert_eq!(
        inputs.connected_ports(),
        vec![port("id-1", "Controller Renamed"), port("id-3", "New Pad")]
    );
    assert_eq!(
        inputs.connected_names(),
        vec!["Controller Renamed", "New Pad"]
    );
    assert_eq!(
        inputs.take_notices(),
        vec!["MIDI input Controller disconnected"]
    );
}

#[test]
fn normalize_midi_chunk_preserves_split_notes_sysex_and_system_common() {
    let mut state = 0_u64;
    let mut messages: Vec<Vec<u8>> = Vec::new();

    // Split Note On ([0x90, 60] + [100])
    MidiInputs::normalize_midi_chunk(&mut state, &[0x90, 60], |msg| messages.push(msg.to_vec()));
    assert!(messages.is_empty());
    MidiInputs::normalize_midi_chunk(&mut state, &[100], |msg| messages.push(msg.to_vec()));
    assert_eq!(messages, vec![vec![0x90, 60, 100]]);
    messages.clear();

    // Running status preserved across chunk boundaries with interleaved realtime.
    MidiInputs::normalize_midi_chunk(&mut state, &[64, 0xF8], |msg| messages.push(msg.to_vec()));
    assert_eq!(messages, vec![vec![0xF8]]);
    messages.clear();
    MidiInputs::normalize_midi_chunk(&mut state, &[90], |msg| messages.push(msg.to_vec()));
    assert_eq!(messages, vec![vec![0x90, 64, 90]]);
    messages.clear();

    // Split SysEx ([0xF0, 0x7E, 0x7F] + [0x06, 0x01, 0xF7])
    MidiInputs::normalize_midi_chunk(&mut state, &[0xF0, 0x7E, 0x7F], |msg| {
        messages.push(msg.to_vec())
    });
    assert_eq!(messages, vec![vec![0xF0]]);
    messages.clear();
    MidiInputs::normalize_midi_chunk(&mut state, &[0x06, 0x01, 0xF7], |msg| {
        messages.push(msg.to_vec())
    });
    assert!(messages.is_empty());

    // Split System Common ([0xF2, 0x01] + [0x02]) followed by fresh Note Off
    MidiInputs::normalize_midi_chunk(&mut state, &[0xF2, 0x01], |msg| messages.push(msg.to_vec()));
    assert_eq!(messages, vec![vec![0xF2]]);
    messages.clear();
    MidiInputs::normalize_midi_chunk(&mut state, &[0x02, 0x80, 60, 0], |msg| {
        messages.push(msg.to_vec())
    });
    assert_eq!(messages, vec![vec![0x80, 60, 0]]);
}
