use std::ops::Range;

use purloom_core::{LoopRange, Tick, MAX_TIME};
use purloom_engine::MAX_PLAN_FRAMES;

use super::time_map::TimeMap;

/// The playhead tick if it was playing, tick 0 (1.1.1) if it already stood still.
pub fn stop_play_start(was_playing: bool, position: Tick) -> Tick {
    if was_playing {
        clamp_tick(position)
    } else {
        Tick(0)
    }
}

pub(crate) fn clamp_tick(tick: Tick) -> Tick {
    Tick(tick.0.clamp(0, MAX_TIME))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Seek(i64),
    Loop(Option<Range<i64>>),
    Play,
    Stop,
}

#[derive(Debug, Default)]
pub struct Wanted {
    playing: bool,
    pub(crate) looping: Option<LoopRange>,
    seek: Option<Tick>,
    send_play: bool,
    send_loop: bool,
}

impl Wanted {
    pub fn play_from(&mut self, tick: Tick) {
        self.seek = Some(tick);
        self.playing = true;
        self.send_play = true;
    }

    pub(crate) fn started(&mut self) {
        self.playing = true;
        self.send_play = false;
    }

    pub fn stop(&mut self) {
        self.playing = false;
        self.send_play = true;
    }

    pub fn seek(&mut self, tick: Tick) {
        self.seek = Some(tick);
    }

    pub fn set_loop(&mut self, range: Option<LoopRange>) {
        self.looping = range;
        self.send_loop = true;
    }

    pub(crate) fn seeking(&self) -> bool {
        self.seek.is_some()
    }

    pub fn resend_loop(&mut self) {
        self.send_loop |= self.looping.is_some();
    }

    pub fn restore(&mut self, position: Tick) {
        if self.seek.is_none() && position.0 != 0 {
            self.seek = Some(position);
        }
        self.send_play |= self.playing;
        self.send_loop |= self.looping.is_some();
    }

    /// The next request in the order seek, loop, play or stop; without a rate only a stop goes out.
    pub fn next(&self, time: &TimeMap) -> Option<Step> {
        if time.rate().is_none() {
            return (self.send_play && !self.playing).then_some(Step::Stop);
        }
        if let Some(tick) = self.seek {
            let frame = time.frame_at(tick)?;
            return Some(Step::Seek(frame.clamp(0, MAX_PLAN_FRAMES)));
        }
        if self.send_loop {
            return Some(Step::Loop(
                self.looping.and_then(|range| loop_frames(time, range)),
            ));
        }
        match (self.send_play, self.playing) {
            (false, _) => None,
            (true, true) => Some(Step::Play),
            (true, false) => Some(Step::Stop),
        }
    }

    pub fn done(&mut self, step: &Step) {
        match step {
            Step::Seek(_) => self.seek = None,
            Step::Loop(_) => self.send_loop = false,
            Step::Play | Step::Stop => self.send_play = false,
        }
    }
}

fn loop_frames(time: &TimeMap, range: LoopRange) -> Option<Range<i64>> {
    let start = time.frame_at(range.start)?.clamp(0, MAX_PLAN_FRAMES);
    let end = time.frame_at(range.end)?.clamp(0, MAX_PLAN_FRAMES);
    (start < end).then_some(start..end)
}
