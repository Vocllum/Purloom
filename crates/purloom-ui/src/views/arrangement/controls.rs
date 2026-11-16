use crate::{Modifiers, Response};

use super::headers::MAX_GAIN;
use super::model::{ArrangementAction, ArrangementState, ControlPhase, TrackView};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Param {
    Gain,
    Pan,
}

pub(super) struct Touch {
    id: u64,
    row: usize,
    param: Param,
    reply: Response,
    current: f32,
    double: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Grip {
    id: u64,
    row: usize,
    param: Param,
    last: f32,
    reset: bool,
}

pub(super) struct Reports {
    modifiers: Modifiers,
    actions: Vec<ArrangementAction>,
    touches: Vec<Touch>,
}

fn clean(value: f32, low: f32, high: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(low, high)
    }
}

impl Param {
    pub fn current(self, track: &TrackView) -> f32 {
        match self {
            Self::Gain => clean(track.gain, 0.0, MAX_GAIN),
            Self::Pan => clean(track.pan, -1.0, 1.0),
        }
    }

    fn value(self, unit: f32) -> f32 {
        let unit = clean(unit, 0.0, 1.0);
        match self {
            Self::Gain => unit * MAX_GAIN,
            Self::Pan => unit * 2.0 - 1.0,
        }
    }

    fn action(self, row: usize, value: f32, phase: ControlPhase) -> ArrangementAction {
        match self {
            Self::Gain => ArrangementAction::SetGain {
                track: row,
                gain: value,
                phase,
            },
            Self::Pan => ArrangementAction::SetPan {
                track: row,
                pan: value,
                phase,
            },
        }
    }
}

impl Touch {
    fn value(&self) -> Option<f32> {
        self.reply.changed.map(|unit| self.param.value(unit))
    }

    fn quiet(&self) -> bool {
        let reply = &self.reply;
        !(reply.drag_started || reply.active || reply.drag_ended || reply.drag_cancelled)
    }

    fn begin(&self, out: &mut Vec<ArrangementAction>) -> Option<Grip> {
        let reply = &self.reply;
        let now = self.value();
        let mut grip = Grip {
            id: self.id,
            row: self.row,
            param: self.param,
            last: self.current,
            reset: self.double,
        };
        if self.double {
            out.extend(now.map(|value| grip.say(ControlPhase::Instant, value)));
            return (reply.active && !reply.drag_ended && !reply.drag_cancelled).then_some(grip);
        }
        out.push(grip.say(ControlPhase::Begin, self.current));
        if reply.drag_cancelled {
            grip.close(ControlPhase::Cancel, self.current, out)
        } else if reply.drag_ended && !reply.active {
            grip.close(ControlPhase::End, now.unwrap_or(self.current), out)
        } else {
            if let Some(value) = now {
                grip.last = value;
                out.push(grip.say(ControlPhase::Update, value));
            }
            Some(grip)
        }
    }
}

impl Grip {
    fn say(&self, phase: ControlPhase, value: f32) -> ArrangementAction {
        self.param.action(self.row, value, phase)
    }

    fn close(
        self,
        phase: ControlPhase,
        value: f32,
        out: &mut Vec<ArrangementAction>,
    ) -> Option<Self> {
        if !self.reset {
            out.push(self.say(phase, value));
        }
        None
    }

    fn follow(mut self, owner: Option<&Touch>, out: &mut Vec<ArrangementAction>) -> Option<Self> {
        let Some(touch) = owner else {
            return self.close(ControlPhase::Cancel, self.last, out);
        };
        let reply = &touch.reply;
        self.row = touch.row;
        if reply.drag_ended {
            self.close(ControlPhase::End, touch.value().unwrap_or(self.last), out)
        } else if reply.drag_cancelled || !reply.active {
            self.close(ControlPhase::Cancel, self.last, out)
        } else {
            if let Some(value) = touch.value().filter(|_| !self.reset) {
                self.last = value;
                out.push(self.say(ControlPhase::Update, value));
            }
            Some(self)
        }
    }
}

impl Reports {
    pub fn new(modifiers: Modifiers) -> Self {
        Self {
            modifiers,
            actions: Vec::new(),
            touches: Vec::new(),
        }
    }

    pub fn toggles(&mut self, row: usize, mute: &Response, solo: &Response) {
        if mute.clicked {
            self.actions
                .push(ArrangementAction::ToggleMute { track: row });
        }
        if solo.clicked {
            self.actions.push(ArrangementAction::ToggleSolo {
                track: row,
                modifiers: self.modifiers,
            });
        }
    }

    pub fn slider(&mut self, (row, track): (usize, &TrackView), param: Param, reply: Response) {
        let busy = reply.drag_started
            || reply.drag_ended
            || reply.drag_cancelled
            || reply.active
            || reply.changed.is_some();
        if busy {
            self.touches.push(Touch {
                id: track.id,
                row,
                param,
                double: reply.drag_started && reply.double_clicked,
                reply,
                current: param.current(track),
            });
        }
    }

    pub fn settle(self, state: &mut ArrangementState) -> Vec<ArrangementAction> {
        let Self {
            mut actions,
            touches,
            ..
        } = self;
        let mut grip = state.grip.take();
        if let Some(old) = grip {
            let owner = touches
                .iter()
                .find(|touch| touch.id == old.id && touch.param == old.param);
            grip = old.follow(owner, &mut actions);
        }
        for touch in touches.iter().filter(|touch| touch.reply.drag_started) {
            if grip.is_none() {
                grip = touch.begin(&mut actions);
            }
        }
        for touch in touches.iter().filter(|touch| touch.quiet()) {
            if let (None, Some(value)) = (grip, touch.value()) {
                actions.push(touch.param.action(touch.row, value, ControlPhase::Instant));
            }
        }
        state.grip = grip;
        actions
    }
}
