use crate::sim;

use std::sync::Arc;

use purloom_app::{MidiError, MidiInputs};
use purloom_engine::{ManualClock, MidiConsumers, MidiPorts, Telemetry, MAX_MIDI_PORTS};
use sim::{Log, SimMidi};

const SECOND: u64 = 1_000_000_000;

struct Rig {
    clock: Arc<ManualClock>,
    midi: SimMidi,
    inputs: MidiInputs,
    kept: Vec<MidiConsumers>,
}

fn rig() -> Rig {
    let clock = Arc::new(ManualClock::new(0));
    let midi = SimMidi::new(Log::default());
    let inputs = MidiInputs::new(midi.backend(), clock.clone());
    Rig {
        clock,
        midi,
        inputs,
        kept: Vec::new(),
    }
}

impl Rig {
    fn ports(&mut self) -> (MidiPorts, Arc<Telemetry>) {
        let telemetry = Arc::new(Telemetry::new());
        let (ports, consumers) = MidiPorts::new(self.clock.clone(), Arc::clone(&telemetry));
        self.kept.push(consumers);
        (ports, telemetry)
    }

    fn bind(&mut self) -> Arc<Telemetry> {
        let (ports, telemetry) = self.ports();
        self.inputs.bind(ports);
        telemetry
    }

    fn after(&mut self, ns: u64) {
        self.clock.advance(ns);
        self.inputs.poll();
    }
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

#[test]
fn binding_connects_every_listed_port_to_a_slot_of_its_own() {
    let mut rig = rig();
    for (id, name) in [("a", "Keys"), ("b", "Pads"), ("c", "Knobs")] {
        rig.midi.add_port(id, name);
    }
    rig.bind();
    assert_eq!(rig.midi.connects(), strings(&["a", "b", "c"]));
    assert_eq!(
        rig.inputs.connected_names(),
        strings(&["Keys", "Pads", "Knobs"])
    );
    let slots: Vec<_> = ["a", "b", "c"]
        .iter()
        .map(|id| rig.midi.slot_of(id).unwrap())
        .collect();
    assert_eq!(slots, vec![0, 1, 2]);
    assert!(rig.inputs.take_notices().is_empty());
}

#[test]
fn ports_are_scanned_once_per_interval_and_new_ones_are_connected() {
    let mut rig = rig();
    rig.midi.add_port("a", "Keys");
    rig.bind();
    assert_eq!(rig.midi.lists(), 1);
    rig.midi.add_port("d", "Late");
    rig.after(SECOND - 1);
    assert_eq!(rig.midi.lists(), 1);
    assert_eq!(rig.midi.connects(), strings(&["a"]));
    rig.after(1);
    assert_eq!(rig.midi.lists(), 2);
    assert_eq!(rig.midi.connects(), strings(&["a", "d"]));
    rig.after(SECOND - 1);
    assert_eq!(rig.midi.lists(), 2);
}

#[test]
fn a_vanished_port_is_closed_with_all_notes_off_and_its_slot_is_used_again() {
    let mut rig = rig();
    rig.midi.add_port("a", "Keys");
    rig.midi.add_port("b", "Pads");
    let telemetry = rig.bind();
    rig.midi.remove_port("a");
    rig.after(SECOND);
    assert_eq!(rig.midi.closes(), strings(&["a"]));
    assert_eq!(telemetry.midi_accepted(), 16);
    assert_eq!(rig.inputs.connected_names(), strings(&["Pads"]));
    assert_eq!(
        rig.inputs.take_notices(),
        strings(&["MIDI input Keys disconnected"])
    );
    rig.midi.add_port("c", "New");
    rig.after(SECOND);
    assert_eq!(rig.midi.slot_of("c"), Some(0));
    assert_eq!(rig.midi.slot_of("b"), Some(1));
}

#[test]
fn a_port_that_cannot_be_opened_is_reported_once_and_gives_its_slot_back() {
    let mut rig = rig();
    rig.midi.fail_connect("x", "the port is in use");
    rig.midi.add_port("x", "Busy pad");
    rig.bind();
    assert!(rig.midi.connects().is_empty());
    assert_eq!(
        rig.inputs.take_notices(),
        strings(&["cannot open MIDI input Busy pad: the port is in use"])
    );
    rig.midi.add_port("y", "Other");
    rig.after(SECOND);
    assert_eq!(rig.midi.slot_of("y"), Some(0));
    rig.after(SECOND);
    rig.after(SECOND);
    assert!(rig.inputs.take_notices().is_empty());
    assert_eq!(rig.midi.connects(), strings(&["y"]));
}

#[test]
fn a_refused_port_is_tried_again_after_it_has_gone_away_and_come_back() {
    let mut rig = rig();
    rig.midi.fail_connect("x", "the port is in use");
    rig.midi.add_port("x", "Busy pad");
    rig.bind();
    rig.inputs.take_notices();
    rig.midi.allow_connect("x");
    rig.after(SECOND);
    assert!(rig.midi.connects().is_empty());
    rig.midi.remove_port("x");
    rig.after(SECOND);
    rig.midi.add_port("x", "Busy pad");
    rig.after(SECOND);
    assert_eq!(rig.midi.connects(), strings(&["x"]));
}

#[test]
fn ports_beyond_the_eighth_are_left_unused_with_one_notice_each() {
    let mut rig = rig();
    for index in 0..MAX_MIDI_PORTS + 2 {
        rig.midi
            .add_port(&format!("p{index}"), &format!("Port {index}"));
    }
    rig.bind();
    assert_eq!(rig.midi.connects().len(), MAX_MIDI_PORTS);
    assert_eq!(
        rig.inputs.take_notices(),
        vec![
            "more than 8 MIDI inputs; Port 8 is not used".to_owned(),
            "more than 8 MIDI inputs; Port 9 is not used".to_owned(),
        ]
    );
    rig.after(SECOND);
    rig.after(SECOND);
    assert!(rig.inputs.take_notices().is_empty());
    assert_eq!(rig.midi.connects().len(), MAX_MIDI_PORTS);
}

#[test]
fn a_port_left_unused_for_lack_of_a_slot_is_connected_when_a_slot_frees_up() {
    let mut rig = rig();
    for index in 0..MAX_MIDI_PORTS + 2 {
        rig.midi
            .add_port(&format!("p{index}"), &format!("Port {index}"));
    }
    rig.bind();
    rig.inputs.take_notices();
    rig.midi.remove_port("p0");
    rig.after(SECOND);
    assert_eq!(rig.midi.connects().len(), MAX_MIDI_PORTS + 1);
    assert_eq!(rig.midi.slot_of("p8"), Some(0));
    assert_eq!(
        rig.inputs.take_notices(),
        vec!["MIDI input Port 0 disconnected".to_owned()]
    );
    rig.after(SECOND);
    assert!(rig.inputs.take_notices().is_empty());
    assert_eq!(rig.midi.slot_of("p9"), None);
}

#[test]
fn closing_everything_sends_all_notes_off_on_each_port_and_stops_scanning() {
    let mut rig = rig();
    for id in ["a", "b", "c"] {
        rig.midi.add_port(id, id);
    }
    let telemetry = rig.bind();
    rig.inputs.close_all();
    assert_eq!(rig.midi.closes(), strings(&["a", "b", "c"]));
    assert_eq!(telemetry.midi_accepted(), 48);
    assert!(rig.inputs.connected_names().is_empty());
    let lists = rig.midi.lists();
    rig.midi.add_port("d", "d");
    rig.after(SECOND);
    rig.after(SECOND);
    assert_eq!(rig.midi.lists(), lists);
    assert_eq!(rig.midi.connects().len(), 3);
}

#[test]
fn a_listing_failure_keeps_the_connections_and_is_reported_once_per_streak() {
    let mut rig = rig();
    rig.midi.add_port("a", "Keys");
    rig.bind();
    rig.midi
        .fail_listing(Some(MidiError("the sequencer went away".to_owned())));
    rig.after(SECOND);
    rig.after(SECOND);
    assert_eq!(
        rig.inputs.take_notices(),
        strings(&["cannot list MIDI inputs: the sequencer went away"])
    );
    assert!(rig.midi.closes().is_empty());
    rig.midi.fail_listing(None);
    rig.after(SECOND);
    assert!(rig.inputs.take_notices().is_empty());
    rig.midi.fail_listing(Some(MidiError("again".to_owned())));
    rig.after(SECOND);
    assert_eq!(
        rig.inputs.take_notices(),
        strings(&["cannot list MIDI inputs: again"])
    );
}

#[test]
fn binding_again_moves_every_connection_to_the_new_ports() {
    let mut rig = rig();
    rig.midi.add_port("a", "Keys");
    rig.midi.add_port("b", "Pads");
    let first = rig.bind();
    rig.midi.send("a", &[0x90, 60, 100]);
    assert_eq!(first.midi_accepted(), 1);
    let second = rig.bind();
    assert_eq!(first.midi_accepted(), 1 + 32);
    assert_eq!(rig.midi.closes(), strings(&["a", "b"]));
    assert_eq!(rig.midi.connects(), strings(&["a", "b", "a", "b"]));
    rig.midi.send("b", &[0x90, 61, 100]);
    assert_eq!(second.midi_accepted(), 1);
    assert_eq!(first.midi_accepted(), 33);
}
