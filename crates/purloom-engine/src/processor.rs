use std::f32::consts::FRAC_PI_4;

use rtrb::{Consumer, Producer, PushError};

use crate::voice::{NoteOn, Voice};
use crate::{EngineConfig, RenderPlan};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LoopRange {
    pub(crate) start: i64,
    pub(crate) end: i64,
}

pub(crate) enum Command {
    Play,
    Stop,
    Seek(i64),
    Loop(Option<LoopRange>),
    Swap(Box<RenderPlan>),
}

pub struct Processor {
    plan: Box<RenderPlan>,
    commands: Consumer<Command>,
    retired: Producer<Box<RenderPlan>>,
    voices: Vec<Voice>,
    notes_started: u64,
    position: i64,
    playing: bool,
    looping: Option<LoopRange>,
}

impl Processor {
    pub(crate) fn new(
        config: EngineConfig,
        plan: Box<RenderPlan>,
        commands: Consumer<Command>,
        retired: Producer<Box<RenderPlan>>,
    ) -> Self {
        Self {
            plan,
            commands,
            retired,
            voices: (0..config.voices)
                .map(|_| Voice::new(config.sample_rate))
                .collect(),
            notes_started: 0,
            position: 0,
            playing: false,
            looping: None,
        }
    }

    pub fn position(&self) -> i64 {
        self.position
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }

    pub fn active_voices(&self) -> usize {
        self.voices.iter().filter(|voice| voice.is_active()).count()
    }

    pub fn notes_started(&self) -> u64 {
        self.notes_started
    }

    /// Overwrites `out` with interleaved stereo frames; queued commands apply first.
    pub fn process(&mut self, out: &mut [f32]) {
        // Real-time: runs on the audio thread. No allocation, locks or frees; plans are moved
        // to the retire queue instead of dropped, and work is bounded by voices × frames.
        self.apply_commands();
        out.fill(0.0);
        let frames = out.len() / 2;
        let mut done = 0;
        while done < frames {
            let span = if self.playing {
                self.trigger_due_notes();
                self.frames_until_next_event(frames - done)
            } else {
                frames - done
            };
            let block = &mut out[done * 2..(done + span) * 2];
            for voice in self.voices.iter_mut().filter(|voice| voice.is_active()) {
                voice.render(block);
            }
            done += span;
            if self.playing {
                self.advance(span);
            }
        }
    }

    fn apply_commands(&mut self) {
        while let Ok(command) = self.commands.pop() {
            match command {
                Command::Play => {
                    self.playing = true;
                    self.rewind_cursors();
                }
                Command::Stop => {
                    self.playing = false;
                    self.release_all();
                }
                Command::Seek(frame) => {
                    self.position = frame;
                    self.rewind_cursors();
                    self.release_all();
                }
                Command::Loop(range) => self.looping = range,
                Command::Swap(plan) => {
                    let replaced = std::mem::replace(&mut self.plan, plan);
                    self.rewind_cursors();
                    if let Err(PushError::Full(replaced)) = self.retired.push(replaced) {
                        // Real-time: never free on the audio thread. Engine admits at most as many
                        // plans as the retire queue holds, so this branch only guards that bound.
                        std::mem::forget(replaced);
                    }
                }
            }
        }
    }

    fn advance(&mut self, frames: usize) {
        self.position += frames as i64;
        if let Some(range) = self.looping {
            if self.position == range.end {
                self.position = range.start;
                self.rewind_cursors();
            }
        }
    }

    fn rewind_cursors(&mut self) {
        let position = self.position;
        let plan = &mut *self.plan;
        for (track, cursor) in plan.tracks.iter().zip(plan.cursors.iter_mut()) {
            *cursor = track.notes.partition_point(|note| note.start < position);
        }
    }

    fn release_all(&mut self) {
        for voice in &mut self.voices {
            voice.release();
        }
    }

    fn trigger_due_notes(&mut self) {
        for index in 0..self.plan.tracks.len() {
            while let Some(note) = self.due_note(index) {
                self.plan.cursors[index] += 1;
                self.start_voice(note);
            }
        }
    }

    fn due_note(&self, index: usize) -> Option<NoteOn> {
        let track = &self.plan.tracks[index];
        let note = track.notes.get(self.plan.cursors[index])?;
        if note.start > self.position {
            return None;
        }
        // Equal-power sine pan law.
        let left = ((1.0 - track.pan) * FRAC_PI_4).sin() * track.gain;
        let right = ((1.0 + track.pan) * FRAC_PI_4).sin() * track.gain;
        Some(NoteOn {
            instrument: track.instrument,
            pitch: note.pitch,
            velocity: note.velocity,
            gate: note.length,
            left,
            right,
        })
    }

    fn start_voice(&mut self, note: NoteOn) {
        let index = self
            .voices
            .iter()
            .position(|voice| !voice.is_active())
            .unwrap_or_else(|| self.oldest_voice());
        self.notes_started += 1;
        self.voices[index].start(note, self.notes_started);
    }

    fn oldest_voice(&self) -> usize {
        self.voices
            .iter()
            .enumerate()
            .min_by_key(|(_, voice)| (!voice.is_released(), voice.serial()))
            .map_or(0, |(index, _)| index)
    }

    fn frames_until_next_event(&self, limit: usize) -> usize {
        let mut next = self.position + limit as i64;
        for (track, &cursor) in self.plan.tracks.iter().zip(&self.plan.cursors) {
            if let Some(note) = track.notes.get(cursor) {
                next = next.min(note.start);
            }
        }
        if let Some(range) = self.looping {
            if self.position < range.end {
                next = next.min(range.end);
            }
        }
        (next - self.position).max(1) as usize
    }
}
