use std::f32::consts::FRAC_PI_4;

use rtrb::{Consumer, Producer, PushError};

use crate::bus;
use crate::live::{LiveEvent, LiveState};
use crate::plan::MAX_PLAN_FRAMES;
use crate::transport::Transport;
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

/// Integer counters kept on the audio thread, for tests and export reports.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProcessStats {
    pub sanitized: u64,
    pub lookups: u64,
    pub max_active: u32,
}

pub struct Processor {
    plan: Box<RenderPlan>,
    commands: Consumer<Command>,
    retired: Producer<Box<RenderPlan>>,
    voices: Vec<Voice>,
    live: LiveState,
    scratch_left: Vec<f32>,
    scratch_right: Vec<f32>,
    fade_frames: u32,
    stats: ProcessStats,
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
            live: LiveState::new(config.live),
            scratch_left: vec![0.0; config.scratch_frames],
            scratch_right: vec![0.0; config.scratch_frames],
            fade_frames: config.sample_rate.saturating_add(50) / 100,
            stats: ProcessStats::default(),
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

    pub fn stats(&self) -> ProcessStats {
        self.stats
    }

    /// Overwrites `out` with interleaved stereo frames; queued commands apply first.
    pub fn process(&mut self, out: &mut [f32]) {
        self.process_with(out, &[]);
    }

    /// Like `process`, applying each live event at its frame offset in `out`, in list order; offsets past the end apply after the last frame.
    pub fn process_with(&mut self, out: &mut [f32], events: &[(usize, LiveEvent)]) {
        // Real-time: runs on the audio thread. No allocation, locks or frees; plans are moved
        // to the retire queue instead of dropped, and work is bounded by voices × frames plus
        // buses × frames × MAX_OVERLAP.
        self.apply_commands();
        out.fill(0.0);
        let frames = out.len() / 2;
        let mut done = 0;
        let mut pending = events;
        while done < frames {
            while let Some((&(offset, event), rest)) = pending.split_first() {
                if offset > done {
                    break;
                }
                self.apply_live(event);
                pending = rest;
            }
            let mut limit = (frames - done).min(self.scratch_left.len());
            if let Some(&(offset, _)) = pending.first() {
                limit = limit.min(offset - done);
            }
            let span = if self.playing {
                self.trigger_due_notes();
                self.frames_until_next_event(limit)
            } else {
                limit
            };
            let block = &mut out[done * 2..(done + span) * 2];
            for voice in self.voices.iter_mut().filter(|voice| voice.is_active()) {
                voice.render(block);
            }
            self.mix_buses(block);
            sanitise(block, &mut self.stats);
            done += span;
            if self.playing {
                self.advance(span);
            }
        }
        for &(_, event) in pending {
            self.apply_live(event);
        }
    }

    fn mix_buses(&mut self, block: &mut [f32]) {
        let frames = block.len() / 2;
        let position = self.playing.then_some(self.position);
        let plan = &mut *self.plan;
        let left = &mut self.scratch_left[..frames];
        let right = &mut self.scratch_right[..frames];
        for (bus, state) in plan.buses.iter_mut().zip(plan.bus_state.iter_mut()) {
            bus::render(bus, state, position, block, left, right, &mut self.stats);
        }
    }

    /// Applies a transport change at once; a seek target is held to 0..=2^40 frames.
    pub fn apply_transport(&mut self, request: Transport) {
        match request {
            Transport::Play => {
                self.playing = true;
                self.rewind_cursors();
            }
            Transport::Stop => {
                self.playing = false;
                self.release_all();
            }
            Transport::Seek(frame) => {
                self.position = frame.clamp(0, MAX_PLAN_FRAMES);
                self.rewind_cursors();
                self.release_all();
            }
        }
    }

    fn apply_commands(&mut self) {
        while let Ok(command) = self.commands.pop() {
            match command {
                Command::Play => self.apply_transport(Transport::Play),
                Command::Stop => self.apply_transport(Transport::Stop),
                Command::Seek(frame) => self.apply_transport(Transport::Seek(frame)),
                Command::Loop(range) => self.looping = range,
                Command::Swap(mut plan) => {
                    plan.inherit_from(&self.plan, self.fade_frames);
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
            key: None,
        })
    }

    fn apply_live(&mut self, event: LiveEvent) {
        match event {
            LiveEvent::NoteOn {
                channel,
                pitch,
                velocity,
            } => {
                if let Some(note) = self.live.note(channel, pitch, velocity) {
                    LiveState::retrigger(&mut self.voices, (channel, pitch));
                    self.start_voice(note);
                }
            }
            LiveEvent::NoteOff { channel, pitch } => {
                self.live.note_off(&mut self.voices, channel, pitch);
            }
            LiveEvent::Sustain { channel, down } => {
                self.live.sustain(&mut self.voices, channel, down);
            }
            LiveEvent::AllNotesOff { channel } => {
                self.live.all_notes_off(&mut self.voices, channel);
            }
            LiveEvent::AllSoundOff => self.live.all_sound_off(&mut self.voices),
        }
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

/// Real-time: non-finite samples become 0.0 and are counted; adding 0.0 turns -0.0 into +0.0. Nothing is limited.
fn sanitise(block: &mut [f32], stats: &mut ProcessStats) {
    for sample in block {
        if sample.is_finite() {
            *sample += 0.0;
        } else {
            *sample = 0.0;
            stats.sanitized += 1;
        }
    }
}
