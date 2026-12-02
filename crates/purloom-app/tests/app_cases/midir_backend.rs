// moved attr: [cfg(any(windows, target_os = "macos", feature = "linux-audio"))]
use std::sync::Arc;

use purloom_app::{MidiBackend, MidirBackend};
use purloom_engine::{ManualClock, MidiPorts, Telemetry};

#[test]
fn a_machine_without_midi_is_an_error_value_and_one_with_midi_lists_its_ports() {
    match MidirBackend::new() {
        Ok(mut backend) => {
            let ports = backend.ports().expect("listing ports does not fail");
            for port in &ports {
                assert!(!port.id.is_empty());
            }
        }
        Err(error) => assert!(!error.to_string().is_empty()),
    }
}

#[test]
fn a_port_that_does_not_exist_gives_the_sender_back() {
    let Ok(mut backend) = MidirBackend::new() else {
        return;
    };
    let (mut ports, _consumers) =
        MidiPorts::new(Arc::new(ManualClock::new(0)), Arc::new(Telemetry::new()));
    let sender = ports.take_sender(3).unwrap();
    let (error, sender) = match backend.connect("no such port", sender) {
        Err(failed) => failed,
        Ok(_) => panic!("a port that does not exist cannot be connected"),
    };
    assert!(!error.to_string().is_empty());
    assert_eq!(sender.slot(), 3);
    assert!(ports.return_sender(3, sender).is_ok());
}
