use std::f32::consts::FRAC_PI_4;

use crate::voice::{NoteOn, Voice};
use crate::Instrument;

pub(crate) const MIDI_CHANNELS: usize = 16;
const MAX_PITCH: u8 = 127;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveEvent {
    NoteOn {
        channel: u8,
        pitch: u8,
        velocity: u8,
    },
    NoteOff {
        channel: u8,
        pitch: u8,
    },
    Sustain {
        channel: u8,
        down: bool,
    },
    AllNotesOff {
        channel: u8,
    },
    AllSoundOff,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LiveConfig {
    pub instrument: Instrument,
    pub gain: f32,
    pub pan: f32,
}

impl Default for LiveConfig {
    fn default() -> Self {
        Self {
            instrument: Instrument::Pluck,
            gain: 0.5,
            pan: 0.0,
        }
    }
}

impl LiveConfig {
    pub(crate) fn is_valid(&self) -> bool {
        self.gain.is_finite() && self.gain >= 0.0 && (-1.0..=1.0).contains(&self.pan)
    }
}

pub(crate) struct LiveState {
    instrument: Instrument,
    left: f32,
    right: f32,
    pedal: [bool; MIDI_CHANNELS],
}

impl LiveState {
    pub(crate) fn new(config: LiveConfig) -> Self {
        // Equal-power sine pan law, as for plan tracks.
        Self {
            instrument: config.instrument,
            left: ((1.0 - config.pan) * FRAC_PI_4).sin() * config.gain,
            right: ((1.0 + config.pan) * FRAC_PI_4).sin() * config.gain,
            pedal: [false; MIDI_CHANNELS],
        }
    }

    pub(crate) fn note(&self, channel: u8, pitch: u8, velocity: u8) -> Option<NoteOn> {
        if usize::from(channel) >= MIDI_CHANNELS || pitch > MAX_PITCH {
            return None;
        }
        Some(NoteOn {
            instrument: self.instrument,
            pitch,
            velocity: f32::from(velocity.min(MAX_PITCH)) / 127.0,
            gate: i64::MAX,
            left: self.left,
            right: self.right,
            key: Some((channel, pitch)),
        })
    }

    // Real-time: audio thread. Walks the voice pool once per call; no allocation.
    pub(crate) fn retrigger(voices: &mut [Voice], key: (u8, u8)) {
        for voice in voices.iter_mut().filter(|voice| voice.is_held_by(key)) {
            voice.release();
        }
    }

    pub(crate) fn note_off(&self, voices: &mut [Voice], channel: u8, pitch: u8) {
        let Some(&pedal) = self.pedal.get(usize::from(channel)) else {
            return;
        };
        let key = (channel, pitch);
        for voice in voices
            .iter_mut()
            .filter(|voice| voice.is_held_by(key) && !voice.is_sustained())
        {
            if pedal {
                voice.sustain();
            } else {
                voice.release();
            }
        }
    }

    pub(crate) fn sustain(&mut self, voices: &mut [Voice], channel: u8, down: bool) {
        let Some(pedal) = self.pedal.get_mut(usize::from(channel)) else {
            return;
        };
        *pedal = down;
        if !down {
            for voice in voices
                .iter_mut()
                .filter(|voice| voice.is_sustained() && voice.channel() == Some(channel))
            {
                voice.release();
            }
        }
    }

    pub(crate) fn all_notes_off(&mut self, voices: &mut [Voice], channel: u8) {
        let Some(pedal) = self.pedal.get_mut(usize::from(channel)) else {
            return;
        };
        *pedal = false;
        for voice in voices
            .iter_mut()
            .filter(|voice| voice.is_active() && voice.channel() == Some(channel))
        {
            voice.release();
        }
    }

    pub(crate) fn all_sound_off(&mut self, voices: &mut [Voice]) {
        self.pedal = [false; MIDI_CHANNELS];
        for voice in voices
            .iter_mut()
            .filter(|voice| voice.is_active() && voice.key().is_some())
        {
            voice.silence();
        }
    }
}
