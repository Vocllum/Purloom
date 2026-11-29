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
