use purloom_engine::{ArmedMidiCapture, MidiCaptureError, RecentMidi};

use super::{Host, Session, SessionState};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MidiRouting {
    Unarmed,
    Pending,
    NoInstrument,
    Routed,
    Unavailable,
}

impl Host {
    fn playable_arm(&self, wanted: Option<u64>) -> Option<u64> {
        wanted.filter(|&bus| self.banks.accepts_notes(bus))
    }

    fn flush_arm(&mut self, wanted: Option<u64>) {
        let target = self.playable_arm(wanted);
        if target == self.armed {
            return;
        }
        let callbacks = self.telemetry.callbacks();
        if self.arm_refused_at == Some(callbacks) {
            return;
        }
        if self.control.arm(target).is_ok() {
            self.armed = target;
            self.arm_refused_at = None;
        } else {
            self.arm_refused_at = Some(callbacks);
        }
    }
}

impl Session {
    pub(crate) fn arm_midi(&mut self, bus: Option<u64>) {
        self.midi_arm = bus;
        self.flush_midi_arm();
    }

    pub(super) fn flush_midi_arm(&mut self) {
        if self.state() == SessionState::Running {
            if let Some(host) = self.host.as_mut() {
                host.flush_arm(self.midi_arm);
            }
        }
        let _ = self.midi_history();
    }

    fn capture_track(&self) -> Option<u64> {
        let track = self.midi_arm?;
        let host = self.host.as_ref()?;
        (self.midi_routing() == MidiRouting::Routed
            && !host.stream.released()
            && host.telemetry.recording_cutoff_ns().is_none())
        .then_some(track)
    }

    pub(super) fn midi_history(&mut self) -> Option<&mut ArmedMidiCapture> {
        let track = self.capture_track();
        let history = self.host.as_mut()?.history.as_mut()?;
        history.arm(track);
        Some(history)
    }

    pub(super) fn poll_midi_inputs(&mut self) {
        let track = self.capture_track();
        if let Some(inputs) = self.midi.as_mut() {
            let history = self.host.as_mut().and_then(|host| host.history.as_mut());
            inputs.poll_connections(|| {
                if let Some(history) = history {
                    history.arm(None);
                    history.arm(track);
                }
            });
        }
    }

    pub(crate) fn drain_midi_capture(&mut self) -> bool {
        if !self.midi.as_ref().is_some_and(|m| m.has_connections())
            || self.capture_track().is_none()
        {
            return false;
        }
        if let Some(history) = self.host.as_mut().and_then(|host| host.history.as_mut()) {
            history.poll();
            return true;
        }
        false
    }

    pub(crate) fn recent_midi(
        &mut self,
        track: u64,
    ) -> Result<Option<RecentMidi>, MidiCaptureError> {
        self.poll_midi_inputs();
        self.midi_history()
            .ok_or(MidiCaptureError::Unavailable)?
            .snapshot(track)
    }

    pub(crate) fn consume_midi(&mut self, recent: &RecentMidi) {
        if let Some(history) = self.midi_history() {
            history.consume(recent);
        }
    }

    pub(crate) fn midi_routing(&self) -> MidiRouting {
        let host = self
            .host
            .as_ref()
            .filter(|_| self.state() == SessionState::Running);
        let Some(wanted) = self.midi_arm else {
            return if host.is_some_and(|host| host.armed.is_some()) {
                MidiRouting::Pending
            } else {
                MidiRouting::Unarmed
            };
        };
        match host {
            Some(host) if host.playable_arm(Some(wanted)) != host.armed => MidiRouting::Pending,
            Some(host) if host.armed == Some(wanted) => MidiRouting::Routed,
            Some(_) if self.version > self.answered || self.pending_retry().is_some() => {
                MidiRouting::Pending
            }
            Some(_) => MidiRouting::NoInstrument,
            None if matches!(
                self.state(),
                SessionState::Starting | SessionState::Rebuilding
            ) =>
            {
                MidiRouting::Pending
            }
            None => MidiRouting::Unavailable,
        }
    }
}
