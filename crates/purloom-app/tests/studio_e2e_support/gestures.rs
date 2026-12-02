use purloom_app::{Applied, ViewContext};
use purloom_core::ClipId;
use purloom_app::legacy_domain::timeline::{GridMode, Viewport};
use purloom_app::legacy_domain::views::ArrangementAction as Act;
use purloom_app::legacy_domain::views::DragPhase::{Begin, End, Update};
use purloom_app::legacy_domain::views::{ClipEdge, ControlPhase, LoopGrab};
use purloom_app::legacy_domain::Modifiers;

use super::Session;

pub const NONE: Modifiers = Modifiers {
    shift: false,
    control: false,
    alt: false,
    meta: false,
};

pub const SHIFT: Modifiers = Modifiers {
    shift: true,
    ..NONE
};

pub fn ctx() -> ViewContext {
    ViewContext {
        viewport: Viewport {
            left: 0.0,
            scale: 4.0,
        },
        width_px: 1_200.0,
        grid: GridMode {
            adaptive: false,
            step: 15,
        },
        mac: false,
    }
}

pub fn click(clip: ClipId) -> Act {
    let modifiers = NONE;
    Act::ClickClip {
        clip: clip.0,
        modifiers,
    }
}

impl Session {
    pub fn act(&mut self, action: Act) -> Applied {
        self.studio.apply(action, ctx())
    }

    pub fn drag(&mut self, clip: ClipId, travel: (f64, i32), modifiers: Modifiers) -> Applied {
        let (delta_ticks, delta_rows) = travel;
        let step = |phase, delta_ticks, delta_rows| Act::ClipDrag {
            clip: clip.0,
            phase,
            delta_ticks,
            delta_rows,
            modifiers,
        };
        assert_eq!(self.act(step(Begin, 0.0, 0)), Applied::default());
        assert_eq!(
            self.act(step(Update, delta_ticks, delta_rows)),
            Applied::default()
        );
        self.act(step(End, delta_ticks, delta_rows))
    }

    pub fn trim(&mut self, clip: ClipId, edge: ClipEdge, tick: f64) -> Applied {
        let step = |phase| Act::Trim {
            clip: clip.0,
            edge,
            phase,
            tick,
            modifiers: NONE,
        };
        assert_eq!(self.act(step(Begin)), Applied::default());
        assert_eq!(self.act(step(Update)), Applied::default());
        self.act(step(End))
    }

    pub fn loop_range(&mut self, from_tick: f64, to_tick: f64) -> Applied {
        let step = |phase, to_tick| Act::Loop {
            grab: LoopGrab::New,
            phase,
            from_tick,
            to_tick,
            modifiers: NONE,
        };
        assert_eq!(self.act(step(Begin, from_tick)), Applied::default());
        assert_eq!(self.act(step(Update, to_tick)), Applied::default());
        self.act(step(End, to_tick))
    }

    fn control_drag(
        &mut self,
        values: [f32; 3],
        act: impl Fn(f32, ControlPhase) -> Act,
    ) -> Applied {
        let phases = [ControlPhase::Begin, ControlPhase::Update, ControlPhase::End];
        let mut last = Applied::default();
        for (phase, value) in phases.into_iter().zip(values) {
            last = self.act(act(value, phase));
        }
        last
    }

    pub fn gain(&mut self, track: usize, values: [f32; 3]) -> Applied {
        self.control_drag(values, |gain, phase| Act::SetGain { track, gain, phase })
    }

    pub fn pan_drag(&mut self, track: usize, values: [f32; 3]) -> Applied {
        self.control_drag(values, |pan, phase| Act::SetPan { track, pan, phase })
    }

    pub fn pan(&mut self, track: usize, pan: f32) -> Applied {
        let phase = ControlPhase::Instant;
        self.act(Act::SetPan { track, pan, phase })
    }
}
