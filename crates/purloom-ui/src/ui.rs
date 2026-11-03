use std::collections::HashMap;

use purloom_gfx::{Point, Rect, Scene};

use crate::theme::SHELL_BASE;
use crate::{Event, Modifiers, TextSystem, WidgetId};

const DOUBLE_CLICK_SECONDS: f64 = 0.4;
const DOUBLE_CLICK_DISTANCE: f32 = 4.0;
const FINE_DRAG: f32 = 0.1;

/// What happened to one widget during the events of the current frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Interaction {
    pub hovered: bool,
    pub active: bool,
    pub pressed: bool,
    pub double_clicked: bool,
    pub released: bool,
    pub clicked: bool,
    /// Pointer movement while active, scaled down while Shift is held.
    pub drag: Point,
    pub wheel: f32,
    pub modifiers: Modifiers,
}

struct LastPress {
    time: f64,
    at: Point,
    target: Option<WidgetId>,
}

/// Immediate-mode interface context. Events are resolved against the hit regions of the
/// previous frame, which is what the user saw when acting.
pub struct Ui {
    text: TextSystem,
    scene: Scene,
    scale: f32,
    now: Option<f64>,
    elapsed: f32,
    pointer: Option<Point>,
    modifiers: Modifiers,
    active: Option<WidgetId>,
    last_press: Option<LastPress>,
    shown: Vec<(WidgetId, Rect)>,
    building: Vec<(WidgetId, Rect)>,
    interactions: HashMap<WidgetId, Interaction>,
    animations: HashMap<(WidgetId, u8), f32>,
}

impl Ui {
    pub fn new(text: TextSystem) -> Self {
        Self {
            text,
            scene: Scene::new(1, 1, SHELL_BASE),
            scale: 1.0,
            now: None,
            elapsed: 0.0,
            pointer: None,
            modifiers: Modifiers::default(),
            active: None,
            last_press: None,
            shown: Vec::new(),
            building: Vec::new(),
            interactions: HashMap::new(),
            animations: HashMap::new(),
        }
    }

    /// Device pixels per logical pixel for later frames; events stay in logical pixels.
    pub fn set_scale(&mut self, scale: f32) {
        if scale.is_finite() && scale > 0.0 {
            self.scale = scale;
        }
    }

    /// `width` and `height` are logical pixels; `now` is in seconds and must not decrease.
    pub fn begin_frame(&mut self, width: u32, height: u32, now: f64, events: &[Event]) {
        let device = |logical: u32| (logical as f32 * self.scale).ceil() as u32;
        self.scene = Scene::with_scale(device(width), device(height), self.scale, SHELL_BASE);
        self.elapsed = self
            .now
            .map_or(0.0, |previous| (now - previous).max(0.0) as f32);
        self.now = Some(now);
        self.building.clear();
        self.interactions.clear();
        for event in events {
            self.apply(*event);
        }
        let hovered = match self.active {
            Some(active) => Some(active),
            None => self.pointer.and_then(|at| self.topmost(at)),
        };
        if let Some(id) = hovered {
            self.entry(id).hovered = true;
        }
        if let Some(id) = self.active {
            self.entry(id).active = true;
        }
    }

    pub fn end_frame(&mut self) -> Scene {
        std::mem::swap(&mut self.shown, &mut self.building);
        std::mem::replace(&mut self.scene, Scene::new(1, 1, SHELL_BASE))
    }

    pub fn scene(&mut self) -> &mut Scene {
        &mut self.scene
    }

    pub fn text(&mut self) -> &mut TextSystem {
        &mut self.text
    }

    pub(crate) fn parts(&mut self) -> (&mut Scene, &mut TextSystem) {
        (&mut self.scene, &mut self.text)
    }

    pub fn is_dragging(&self) -> bool {
        self.active.is_some()
    }

    /// Registers `rect` as the hit region of `id` for the next frame and returns this frame's events.
    pub fn interact(&mut self, id: WidgetId, rect: Rect) -> Interaction {
        self.building.push((id, rect));
        let mut interaction = self.interactions.get(&id).copied().unwrap_or_default();
        interaction.modifiers = self.modifiers;
        interaction
    }

    /// Moves an animated value linearly toward `target` over `seconds`; starts at `target`.
    pub fn ease(&mut self, id: WidgetId, channel: u8, target: f32, seconds: f32) -> f32 {
        let elapsed = self.elapsed;
        let value = self.animations.entry((id, channel)).or_insert(target);
        let step = if seconds > 0.0 {
            elapsed / seconds
        } else {
            f32::INFINITY
        };
        *value += (target - *value).clamp(-step, step);
        *value
    }

    fn entry(&mut self, id: WidgetId) -> &mut Interaction {
        self.interactions.entry(id).or_default()
    }

    fn topmost(&self, at: Point) -> Option<WidgetId> {
        self.shown
            .iter()
            .rev()
            .find(|(_, rect)| rect.contains(at))
            .map(|(id, _)| *id)
    }

    fn region(&self, id: WidgetId) -> Option<Rect> {
        self.shown
            .iter()
            .rev()
            .find(|(shown, _)| *shown == id)
            .map(|(_, rect)| *rect)
    }

    fn move_to(&mut self, at: Point) {
        if let (Some(active), Some(from)) = (self.active, self.pointer) {
            let scale = if self.modifiers.shift { FINE_DRAG } else { 1.0 };
            let drag = &mut self.entry(active).drag;
            drag.x += (at.x - from.x) * scale;
            drag.y += (at.y - from.y) * scale;
        }
        self.pointer = Some(at);
    }

    fn apply(&mut self, event: Event) {
        match event {
            Event::PointerMoved(at) => self.move_to(at),
            Event::PointerPressed { at, modifiers } => {
                self.modifiers = modifiers;
                self.move_to(at);
                let target = self.topmost(at);
                let now = self.now.unwrap_or_default();
                let repeated = self.last_press.as_ref().is_some_and(|last| {
                    last.target == target
                        && now - last.time <= DOUBLE_CLICK_SECONDS
                        && (at.x - last.at.x).hypot(at.y - last.at.y) <= DOUBLE_CLICK_DISTANCE
                });
                self.last_press = (!repeated).then_some(LastPress {
                    time: now,
                    at,
                    target,
                });
                if let Some(id) = target {
                    self.active = Some(id);
                    let interaction = self.entry(id);
                    interaction.pressed = true;
                    interaction.double_clicked = repeated;
                }
            }
            Event::PointerReleased { at } => {
                self.move_to(at);
                if let Some(id) = self.active.take() {
                    let inside = self.region(id).is_some_and(|rect| rect.contains(at));
                    let interaction = self.entry(id);
                    interaction.released = true;
                    interaction.clicked = inside;
                }
            }
            Event::Wheel {
                at,
                lines,
                modifiers,
            } => {
                self.modifiers = modifiers;
                self.pointer = Some(at);
                if let Some(id) = self.active.or_else(|| self.topmost(at)) {
                    self.entry(id).wheel += lines;
                }
            }
            Event::ModifiersChanged(modifiers) => self.modifiers = modifiers,
            Event::PointerLeft => {
                if self.active.is_none() {
                    self.pointer = None;
                }
            }
        }
    }
}
