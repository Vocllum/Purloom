use purloom_gfx::Rect;
use purloom_ui::{ImeRequest, WidgetId};

// winit's Windows set_ime_cursor_area adds x + width and y + height as unchecked i32.
const REACH: f64 = 536_870_912.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImeCall {
    Allow(bool),
    Area { x: i32, y: i32, w: u32, h: u32 },
}

/// Turns the frame's `Ui::ime_request` into the window calls that bring the input method up to date.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImeSync {
    shown: Option<Placed>,
}

type Placed = (WidgetId, (i32, i32, u32, u32));

fn physical(area: Rect, scale: f64) -> (i32, i32, u32, u32) {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let device = |logical: f32| (f64::from(logical) * scale).round().clamp(-REACH, REACH);
    (
        device(area.x) as i32,
        device(area.y) as i32,
        device(area.width) as u32,
        device(area.height) as u32,
    )
}

impl ImeSync {
    pub fn is_allowed(&self) -> bool {
        self.shown.is_some()
    }

    /// Disables the input method when a window loses focus or is torn down.
    pub fn reset(&mut self) -> Option<ImeCall> {
        self.shown.take().map(|_| ImeCall::Allow(false))
    }

    pub fn step(&mut self, next: Option<ImeRequest>, scale: f64) -> Vec<ImeCall> {
        let next = next.map(|request| (request.field, physical(request.area, scale)));
        let owner = |placed: Option<Placed>| placed.map(|(field, _)| field);
        let mut calls = Vec::new();
        if owner(self.shown) != owner(next) {
            calls.extend(self.shown.map(|_| ImeCall::Allow(false)));
            calls.extend(next.map(|_| ImeCall::Allow(true)));
        }
        if let Some((_, (x, y, w, h))) = next.filter(|now| Some(*now) != self.shown) {
            calls.push(ImeCall::Area { x, y, w, h });
        }
        self.shown = next;
        calls
    }
}
