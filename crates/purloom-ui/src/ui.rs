use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;

use purloom_gfx::{Command, Point, Rect, Scene};

use crate::theme::Theme;
use crate::{Button, Event, Key, Modifiers, TextSystem, WidgetId};

/// Stable action identifier usable for both built-in (`'static`) and extension (owned) commands.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ActionRef(pub Cow<'static, str>);

impl ActionRef {
    pub const fn from_static(id: &'static str) -> Self {
        Self(Cow::Borrowed(id))
    }

    pub fn from_owned(id: String) -> Self {
        Self(Cow::Owned(id))
    }

    pub fn as_str(&self) -> &str {
        self.0.as_ref()
    }
}

impl From<&'static str> for ActionRef {
    fn from(value: &'static str) -> Self {
        Self::from_static(value)
    }
}

impl From<String> for ActionRef {
    fn from(value: String) -> Self {
        Self::from_owned(value)
    }
}

/// Stable identifier for a high-frequency telemetry slot (playhead, meter, live mod dot, readout).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SlotId(pub u64);

impl SlotId {
    pub const fn new(id: u64) -> Self {
        Self(id)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TelemetrySlotKind {
    Playhead,
    MeterVertical,
    MeterHorizontal,
    ModDot,
    ProgressRing,
    Readout,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RegisteredSlot {
    pub id: SlotId,
    pub rect: Rect,
    pub kind: TelemetrySlotKind,
}

impl WidgetId {
    /// Stable child ID derived from a domain key (e.g. `TrackId`, `ClipId`, `ParamKey` hash).
    pub const fn keyed(self, key: u64) -> Self {
        self.child(key)
    }

    /// Stable child ID derived from a pair of domain keys (e.g. `(track_id, scene)`).
    pub const fn keyed_pair(self, primary: u64, secondary: u64) -> Self {
        self.child(primary).child(secondary)
    }
}

const DOUBLE_CLICK_SECONDS: f64 = 0.4;
const DOUBLE_CLICK_DISTANCE: f32 = 4.0;
const FINE_DRAG: f32 = 0.1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CursorIcon {
    #[default]
    Default,
    Text,
    ResizeHorizontal,
    Grab,
    Grabbing,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Interaction {
    pub hovered: bool,
    pub active: bool,
    pub pressed: bool,
    pub double_clicked: bool,
    pub released: bool,
    pub clicked: bool,
    /// Focus or pointer capture was lost during the press; no release or click follows.
    pub cancelled: bool,
    /// Pointer movement while active, scaled down while Shift is held.
    pub drag: Point,
    pub wheel: f32,
    pub wheel_x: f32,
    pub modifiers: Modifiers,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImeRequest {
    /// The caret rectangle in logical window pixels, one line tall.
    pub area: Rect,
    pub field: WidgetId,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PrimaryPress {
    /// Position of the press in `Ui::events()`, the number `Ui::keyboard_free_at` takes.
    pub index: usize,
    pub at: Point,
    pub outcome: PressOutcome,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PressOutcome {
    Accepted {
        target: Option<WidgetId>,
        keeps_focus: bool,
    },
    /// Another button held the capture, or the target is the capture just lost.
    Rejected,
}

struct LastPress {
    time: f64,
    at: Point,
    target: Option<WidgetId>,
    button: Button,
}

#[derive(Clone, Copy)]
struct PointerCapture {
    id: WidgetId,
    button: Button,
    double_click: bool,
}

#[derive(Default)]
struct PointerHit {
    response: Interaction,
    double_release: bool,
}

struct Layer {
    scene: Scene,
    regions: Vec<(WidgetId, Rect)>,
    clips: Vec<Rect>,
}

#[derive(Default)]
struct ModalInput {
    pending: bool,
    scope: ModalScope,
    shown: Range<usize>,
    building: Range<usize>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum ModalScope {
    #[default]
    Base,
    Reserved,
    Drawing,
    Ended,
}

/// Resolves input against the previous frame's hit regions.
pub struct Ui {
    theme: Theme,
    theme_epoch: u64,
    reduced_motion: bool,
    reduced_transparency: bool,
    text: TextSystem,
    scene: Scene,
    scale: f32,
    size: (u32, u32),
    now: Option<f64>,
    elapsed: f32,
    events: Vec<Event>,
    pointer: Option<Point>,
    modifiers: Modifiers,
    frame_modifiers: Modifiers,
    focus: Option<WidgetId>,
    focus_visible: bool,
    focus_order_prev: Vec<WidgetId>,
    focus_order_building: Vec<WidgetId>,
    blurred: bool,
    space_spent: bool,
    handoff: Option<(usize, Option<WidgetId>)>,
    applying: usize,
    primary_presses: Vec<PrimaryPress>,
    overtaken: Vec<WidgetId>,
    active: Option<PointerCapture>,
    lost: Vec<(WidgetId, Button)>,
    loss_requested: bool,
    cancel_requested: bool,
    dropped_capture: Option<(WidgetId, Button)>,
    hover: Option<WidgetId>,
    last_press: Option<LastPress>,
    clips: Vec<Rect>,
    parked: Layer,
    overlay_depth: usize,
    modal_input: ModalInput,
    pub(crate) modals: Vec<crate::widgets::Dismissal>,
    pub(crate) popovers: Vec<crate::widgets::Dismissal>,
    hint: Option<String>,
    telemetry_slots: Vec<RegisteredSlot>,
    cursor: CursorIcon,
    ime: Option<ImeRequest>,
    clipboard: Option<String>,
    shown: Vec<(WidgetId, Rect)>,
    building: Vec<(WidgetId, Rect)>,
    kept: Vec<WidgetId>,
    keepers: Vec<WidgetId>,
    interactions: HashMap<(WidgetId, Button), PointerHit>,
    wheels: HashMap<WidgetId, Point>,
    wheel_gate: bool,
    animations: HashMap<(WidgetId, u8), f32>,
}

impl Ui {
    pub fn new(text: TextSystem) -> Self {
        let theme = Theme::day();
        let bg = theme.palette.shell_base;
        Self {
            theme,
            theme_epoch: 1,
            reduced_motion: false,
            reduced_transparency: false,
            text,
            scene: Scene::new(1, 1, bg),
            scale: 1.0,
            size: (0, 0),
            now: None,
            elapsed: 0.0,
            events: Vec::new(),
            pointer: None,
            modifiers: Modifiers::default(),
            frame_modifiers: Modifiers::default(),
            focus: None,
            focus_visible: false,
            focus_order_prev: Vec::new(),
            focus_order_building: Vec::new(),
            blurred: false,
            space_spent: false,
            handoff: None,
            applying: 0,
            primary_presses: Vec::new(),
            overtaken: Vec::new(),
            active: None,
            lost: Vec::new(),
            loss_requested: false,
            cancel_requested: false,
            dropped_capture: None,
            hover: None,
            last_press: None,
            clips: Vec::new(),
            parked: Layer {
                scene: Scene::new(1, 1, bg),
                regions: Vec::new(),
                clips: Vec::new(),
            },
            overlay_depth: 0,
            modal_input: ModalInput::default(),
            modals: Vec::new(),
            popovers: Vec::new(),
            hint: None,
            telemetry_slots: Vec::new(),
            cursor: CursorIcon::Default,
            ime: None,
            clipboard: None,
            shown: Vec::new(),
            building: Vec::new(),
            kept: Vec::new(),
            keepers: Vec::new(),
            interactions: HashMap::new(),
            wheels: HashMap::new(),
            wheel_gate: true,
            animations: HashMap::new(),
        }
    }

    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    /// Replaces the active runtime theme and increments `theme_epoch()` when changed.
    pub fn set_theme(&mut self, theme: Theme) {
        if self.theme != theme {
            self.theme = theme;
            self.theme_epoch = self.theme_epoch.wrapping_add(1);
        }
    }

    pub fn theme_epoch(&self) -> u64 {
        self.theme_epoch
    }

    pub fn reduced_motion(&self) -> bool {
        self.reduced_motion
    }

    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.reduced_motion = reduced;
    }

    pub fn reduced_transparency(&self) -> bool {
        self.reduced_transparency
    }

    pub fn set_reduced_transparency(&mut self, reduced: bool) {
        self.reduced_transparency = reduced;
    }

    /// Sets the contextual footer hint for the current frame (last writer wins).
    pub fn hint(&mut self, text: &str) {
        self.hint = Some(text.to_owned());
    }

    pub fn current_hint(&self) -> Option<&str> {
        self.hint.as_deref()
    }

    /// Registers a focusable control in Tab traversal order for the next frame.
    pub fn focusable(&mut self, id: WidgetId) {
        if !self.focus_order_building.contains(&id) {
            self.focus_order_building.push(id);
        }
    }

    /// True when `id` is focused and keyboard focus navigation (e.g. Tab) should highlight it.
    pub fn focus_visible(&self, id: WidgetId) -> bool {
        self.focus_visible && self.has_focus(id)
    }

    /// Registers a high-frequency telemetry slot (playhead, meter, live mod dot, readout) for this frame.
    pub fn register_telemetry_slot(&mut self, id: SlotId, rect: Rect, kind: TelemetrySlotKind) {
        self.telemetry_slots.push(RegisteredSlot { id, rect, kind });
    }

    pub fn telemetry_slots(&self) -> &[RegisteredSlot] {
        &self.telemetry_slots
    }

    /// Device pixels per logical pixel for later frames; events stay in logical pixels.
    pub fn set_scale(&mut self, scale: f32) {
        if scale.is_finite() && scale > 0.0 {
            self.scale = scale;
        }
    }

    /// `width` and `height` are logical pixels; `now` is in seconds and must not decrease.
    pub fn begin_frame(&mut self, width: u32, height: u32, now: f64, events: &[Event]) {
        self.text.begin_frame();
        self.blurred = false;
        self.ime = None;
        self.hint = None;
        self.telemetry_slots.clear();
        self.focus_order_building.clear();
        let bg = self.theme.palette.shell_base;
        let device = |logical: u32| (logical as f32 * self.scale).ceil() as u32;
        let fresh = || Scene::with_scale(device(width), device(height), self.scale, bg);
        self.scene = fresh();
        self.parked.scene = fresh();
        self.size = (width, height);
        self.modals.clear();
        self.popovers.clear();
        self.elapsed = self
            .now
            .map_or(0.0, |previous| (now - previous).max(0.0) as f32);
        self.now = Some(now);
        self.building.clear();
        self.keepers.clear();
        self.primary_presses.clear();
        self.parked.regions.clear();
        self.interactions.clear();
        self.wheels.clear();
        self.clips.clear();
        self.parked.clips.clear();
        self.cursor = CursorIcon::Default;
        let requested = std::mem::take(&mut self.loss_requested).then_some(Event::Focus(false));
        self.events.clear();
        let skip = usize::from(
            !events.is_empty()
                && std::mem::take(&mut self.space_spent)
                && matches!(events.first(), Some(Event::Text(text)) if text == " "),
        );
        self.events
            .extend(events.iter().skip(skip).cloned().chain(requested));
        self.frame_modifiers = self.modifiers;
        let mut applied = std::mem::take(&mut self.events);
        self.handoff = None;
        let previous_scope = self.modal_input.scope;
        let was_modal = !self.modal_input.shown.is_empty();
        let modal = std::mem::take(&mut self.modal_input.pending);
        self.modal_input.scope = if modal {
            ModalScope::Reserved
        } else {
            ModalScope::Base
        };
        let opening = modal && !was_modal;
        if opening {
            self.focus = None;
        } else if was_modal && !modal {
            let shown = std::mem::take(&mut self.modal_input.shown);
            if self.shown[shown.clone()]
                .iter()
                .any(|(id, _)| self.focus == Some(*id))
            {
                self.focus = None;
            }
            self.shown.drain(shown);
        }
        if !modal && previous_scope == ModalScope::Ended {
            applied.retain(|event| !matches!(event, Event::Ime(_)));
        }
        let dropped = if std::mem::take(&mut self.cancel_requested) || modal != was_modal {
            self.drop_capture()
        } else {
            None
        };
        self.dropped_capture = dropped;
        for (index, event) in applied.iter().enumerate() {
            self.applying = index;
            self.apply(event);
        }
        self.events = applied;
        if opening {
            self.events.retain(|event| {
                matches!(
                    event,
                    Event::Key { .. }
                        | Event::Text(_)
                        | Event::ModifiersChanged(_)
                        | Event::Focus(_)
                )
            });
        }
        if let Some(press) = dropped.filter(|press| {
            !self
                .interactions
                .get(press)
                .is_some_and(|hit| hit.response.pressed)
        }) {
            self.lost.push(press);
        }
        while let Some((id, button)) = self.lost.pop() {
            self.wheels.remove(&id);
            let hit = self.interactions.entry((id, button)).or_default();
            *hit = PointerHit {
                response: Interaction {
                    pressed: hit.response.pressed,
                    cancelled: true,
                    ..Interaction::default()
                },
                ..PointerHit::default()
            };
        }
        self.hover = match self.active {
            Some(capture) => Some(capture.id),
            None => self.pointer.and_then(|at| self.topmost(at)),
        };
        if let Some(capture) = self.active {
            self.entry(capture.id, capture.button).active = true;
        }
    }

    pub fn end_frame(&mut self) -> Scene {
        self.overtaken.clear();
        if self.overlay_depth > 0 {
            self.close_overlay();
        }
        self.close_clips();
        let modal = std::mem::take(&mut self.modal_input.building);
        if self.modal_input.scope == ModalScope::Reserved {
            if modal.is_empty() {
                let _ = self.drop_capture();
                self.focus = None;
                self.hover = None;
            }
            self.modal_input.scope = ModalScope::Ended;
        }
        let base = self.building.len();
        self.modal_input.shown = (base + modal.start)..(base + modal.end);
        self.building.append(&mut self.parked.regions);
        let bg = self.theme.palette.shell_base;
        let overlay = std::mem::replace(&mut self.parked.scene, Scene::new(1, 1, bg));
        for command in overlay.commands() {
            self.scene.push(command.clone());
        }
        std::mem::swap(&mut self.shown, &mut self.building);
        std::mem::swap(&mut self.kept, &mut self.keepers);
        std::mem::swap(&mut self.focus_order_prev, &mut self.focus_order_building);
        std::mem::replace(&mut self.scene, Scene::new(1, 1, bg))
    }

    /// Logical size of the current frame; zero before the first `begin_frame`.
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    pub fn now(&self) -> f64 {
        self.now.unwrap_or_default()
    }

    /// Frame timestamp in seconds (passed to `begin_frame`).
    pub fn frame_time(&self) -> f64 {
        self.now()
    }

    /// This scope's input events, with a queued `Focus(false)` from `capture_lost` last.
    pub fn events(&self) -> &[Event] {
        if self.modal_blocks_input() {
            &[]
        } else {
            &self.events
        }
    }

    pub fn gate_wheel(&mut self, open: bool) {
        self.wheel_gate = open;
    }

    pub fn wheel_gate_open(&self) -> bool {
        self.wheel_gate && self.active.is_none()
    }

    pub fn wheel_over(&self, area: Rect) -> f32 {
        if !self.wheel_gate || self.active.is_some() {
            return 0.0;
        }
        self.events()
            .iter()
            .filter_map(|event| match event {
                Event::Wheel { at, dy, .. } if dy.is_finite() && area.contains(*at) => Some(*dy),
                _ => None,
            })
            .sum()
    }

    /// Takes focus for this scope unless a later press of the frame overtook the press of `id`.
    pub fn focus(&mut self, id: WidgetId) {
        if self.modal_input.scope != ModalScope::Reserved && !self.overtaken.contains(&id) {
            self.focus = Some(id);
        }
    }

    pub fn blur(&mut self) {
        if self.modal_input.scope != ModalScope::Reserved {
            self.blurred |= self.focus.take().is_some();
        }
    }

    pub fn focused(&self) -> Option<WidgetId> {
        self.focus
    }

    pub(crate) fn focus_span(&self, id: WidgetId) -> Range<usize> {
        if self.modal_blocks_input() {
            return 0..0;
        }
        let (cut, holder) = self.handoff.unwrap_or((0, None));
        let from = if holder == Some(id) { 0 } else { cut };
        let to = if self.has_focus(id) {
            self.events.len()
        } else {
            cut
        };
        from..to
    }

    pub fn has_focus(&self, id: WidgetId) -> bool {
        self.modal_input.scope != ModalScope::Reserved && self.focus == Some(id)
    }

    pub(crate) fn keep_focus(&mut self, id: WidgetId) {
        self.keepers.push(id);
    }

    /// True when the previous frame's topmost region at `at` is a control whose press leaves the focus alone.
    pub fn keeps_focus_at(&self, at: Point) -> bool {
        self.topmost(at).is_some_and(|id| self.kept.contains(&id))
    }

    /// True while some widget holds the keyboard focus.
    pub fn wants_keyboard(&self) -> bool {
        self.focus.is_some()
    }

    pub fn keyboard_free_at(&self, index: usize) -> bool {
        if self.blurred || self.modal_blocks_input() {
            return false;
        }
        let (cut, holder) = self.handoff.unwrap_or((0, None));
        if index < cut {
            holder.is_none()
        } else {
            self.focus.is_none()
        }
    }

    /// Draws and registers hit regions above the whole frame until the matching `end_overlay`.
    pub fn begin_overlay(&mut self) {
        self.overlay_depth += 1;
        if self.overlay_depth == 1 {
            self.swap_layers();
        }
    }

    /// Ends the innermost open overlay; with none open it does nothing.
    pub fn end_overlay(&mut self) {
        match self.overlay_depth {
            0 => {}
            1 => self.close_overlay(),
            _ => self.overlay_depth -= 1,
        }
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

    pub fn captured_button(&self) -> Option<Button> {
        self.active.map(|capture| capture.button)
    }

    /// The primary presses of the latest frame in event order; empty in a command bar reservation frame.
    pub fn primary_presses(&self) -> &[PrimaryPress] {
        &self.primary_presses
    }

    pub(crate) fn has_capture(&self, id: WidgetId) -> bool {
        self.active.is_some_and(|capture| capture.id == id)
    }

    pub fn needs_frame(&self) -> bool {
        self.is_dragging()
            || self.loss_requested
            || self.cancel_requested
            || self.modal_input.pending
    }

    /// Queues `Event::Focus(false)` behind the events of the next frame.
    pub fn capture_lost(&mut self) {
        self.loss_requested = true;
    }

    /// Ends the pointer capture before the events of the next frame, unlike `capture_lost`.
    pub fn cancel_capture(&mut self) {
        self.cancel_requested = true;
    }

    pub(crate) fn prepare_modal_frame(&mut self) {
        self.modal_input.pending = true;
    }

    pub(crate) fn begin_modal_overlay(&mut self) {
        debug_assert!(self.modal_input.scope == ModalScope::Reserved);
        self.begin_overlay();
        self.modal_input.scope = ModalScope::Drawing;
        self.modal_input.building.start = self.building.len();
    }

    pub(crate) fn end_modal_overlay(&mut self) {
        self.modal_input.building.end = self.building.len();
        self.modal_input.scope = ModalScope::Reserved;
        self.end_overlay();
    }

    fn modal_blocks_input(&self) -> bool {
        matches!(
            self.modal_input.scope,
            ModalScope::Reserved | ModalScope::Ended
        )
    }

    /// Clips drawing and hit regions to `rect` until the matching `pop_clip`.
    pub fn push_clip(&mut self, rect: Rect) {
        let clip = self
            .clips
            .last()
            .map_or(rect, |outer| outer.intersect(rect));
        self.clips.push(clip);
        self.scene.push(Command::PushClip(rect));
    }

    /// Clips drawing to a rounded rectangle and hit regions to `rect` until the matching `pop_clip`.
    pub fn push_rounded_clip(&mut self, rect: Rect, radius: f32) {
        let clip = self
            .clips
            .last()
            .map_or(rect, |outer| outer.intersect(rect));
        self.clips.push(clip);
        self.scene.push(Command::PushRoundedClip { rect, radius });
    }

    pub fn pop_clip(&mut self) {
        if self.clips.pop().is_some() {
            self.scene.push(Command::PopClip);
        }
    }

    /// The last request of a frame wins; every frame starts with `CursorIcon::Default`.
    pub fn request_cursor(&mut self, icon: CursorIcon) {
        self.cursor = icon;
    }

    pub fn cursor(&self) -> CursorIcon {
        self.cursor
    }

    /// Position of the latest event that carried one; `None` before the first and after `PointerLeft` unless a press is held.
    pub fn pointer(&self) -> Option<Point> {
        if self.modal_blocks_input() {
            None
        } else {
            self.pointer
        }
    }

    pub fn ime_request(&self) -> Option<ImeRequest> {
        self.ime
    }

    pub(crate) fn modifiers_at_frame_start(&self) -> Modifiers {
        self.frame_modifiers
    }

    pub(crate) fn capture_dropped_at_frame_start(&self, id: WidgetId, button: Button) -> bool {
        self.dropped_capture == Some((id, button))
    }

    pub(crate) fn spend_space(&mut self) {
        self.space_spent = true;
    }

    pub(crate) fn request_ime(&mut self, request: ImeRequest) {
        if self.has_focus(request.field) {
            self.ime = Some(request);
        }
    }

    pub fn clipboard(&self) -> Option<&str> {
        self.clipboard.as_deref()
    }

    pub fn set_clipboard(&mut self, text: String) {
        self.clipboard = Some(text);
    }

    /// Registers `rect`, cut to the current clip, as the primary-button hit region of `id` for the next frame.
    pub fn interact(&mut self, id: WidgetId, rect: Rect) -> Interaction {
        self.interact_button(id, rect, Button::Primary)
    }

    /// Registers a hit region expanded around `visual.center()` to at least `min_hit × min_hit` px.
    /// Empty, non-finite, or completely clipped visuals never expand into invisible ghost targets.
    pub fn interact_with_slop(&mut self, id: WidgetId, visual: Rect, min_hit: f32) -> Interaction {
        if visual.is_empty()
            || self
                .clips
                .last()
                .is_some_and(|clip| visual.intersect(*clip).is_empty())
        {
            return self.interact_button(id, Rect::ZERO, Button::Primary);
        }
        let min_hit = if min_hit.is_finite() {
            min_hit.max(0.0)
        } else {
            0.0
        };
        let width = visual.width.max(min_hit);
        let height = visual.height.max(min_hit);
        let center = visual.center();
        let expanded = Rect::new(
            center.x - width * 0.5,
            center.y - height * 0.5,
            width,
            height,
        );
        self.interact_button(id, expanded, Button::Primary)
    }

    /// Cycles keyboard focus through widgets registered via `focusable` on Tab / Shift+Tab.
    pub fn handle_tab_navigation(&mut self) -> Option<WidgetId> {
        if self.focus_order_prev.is_empty() || self.modal_blocks_input() {
            return None;
        }
        let tab = self.events().iter().find_map(|event| match event {
            Event::Key {
                key: Key::Tab,
                pressed: true,
                repeat: false,
                modifiers,
            } if !modifiers.control && !modifiers.alt && !modifiers.meta => Some(modifiers.shift),
            _ => None,
        })?;
        let len = self.focus_order_prev.len();
        let next = match self
            .focus
            .and_then(|cur| self.focus_order_prev.iter().position(|id| *id == cur))
        {
            Some(index) => {
                if tab {
                    (index + len - 1) % len
                } else {
                    (index + 1) % len
                }
            }
            None => {
                if tab {
                    len - 1
                } else {
                    0
                }
            }
        };
        let target = self.focus_order_prev[next];
        self.focus = Some(target);
        self.focus_visible = true;
        Some(target)
    }

    pub fn interact_button(&mut self, id: WidgetId, rect: Rect, button: Button) -> Interaction {
        let shape = self.clips.last().map_or(rect, |clip| rect.intersect(*clip));
        self.building.push((id, shape));
        let wheel = self.wheels.get(&id).copied().unwrap_or_default();
        let mut interaction = self
            .interactions
            .get(&(id, button))
            .map(|hit| hit.response)
            .unwrap_or_default();
        interaction.hovered = self.hover == Some(id);
        interaction.wheel = wheel.y;
        interaction.wheel_x = wheel.x;
        interaction.modifiers = self.modifiers;
        interaction
    }

    pub(crate) fn double_click_released(&self, id: WidgetId) -> bool {
        self.interactions
            .get(&(id, Button::Primary))
            .is_some_and(|hit| hit.double_release)
    }

    /// Starts at `target`, then moves toward it at one unit per `seconds` seconds.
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

    fn entry(&mut self, id: WidgetId, button: Button) -> &mut Interaction {
        &mut self.interactions.entry((id, button)).or_default().response
    }

    fn drop_capture(&mut self) -> Option<(WidgetId, Button)> {
        self.last_press = None;
        self.active
            .take()
            .map(|capture| (capture.id, capture.button))
    }

    fn abandon(&mut self) {
        if let Some(capture) = self.active.take() {
            self.lost.push((capture.id, capture.button));
            self.last_press = None;
        }
    }

    fn swap_layers(&mut self) {
        std::mem::swap(&mut self.scene, &mut self.parked.scene);
        std::mem::swap(&mut self.building, &mut self.parked.regions);
        std::mem::swap(&mut self.clips, &mut self.parked.clips);
    }

    fn close_clips(&mut self) {
        while !self.clips.is_empty() {
            self.pop_clip();
        }
    }

    fn close_overlay(&mut self) {
        self.close_clips();
        self.swap_layers();
        self.overlay_depth = 0;
    }

    fn topmost(&self, at: Point) -> Option<WidgetId> {
        self.input_regions()
            .iter()
            .rev()
            .find(|(_, rect)| rect.contains(at))
            .map(|(id, _)| *id)
    }

    pub(crate) fn region(&self, id: WidgetId) -> Option<Rect> {
        self.shown
            .iter()
            .rev()
            .find(|(shown, _)| *shown == id)
            .map(|(_, rect)| *rect)
    }

    fn input_regions(&self) -> &[(WidgetId, Rect)] {
        if self.modal_input.scope != ModalScope::Base {
            &self.shown[self.modal_input.shown.clone()]
        } else {
            &self.shown
        }
    }

    fn move_to(&mut self, at: Point) {
        if let (Some(capture), Some(from)) = (self.active, self.pointer) {
            let scale = if self.modifiers.shift { FINE_DRAG } else { 1.0 };
            let drag = &mut self.entry(capture.id, capture.button).drag;
            drag.x += (at.x - from.x) * scale;
            drag.y += (at.y - from.y) * scale;
        }
        self.pointer = Some(at);
    }

    fn overtake(&mut self, target: Option<WidgetId>) {
        self.overtaken.clear();
        self.overtaken.extend(
            self.interactions
                .iter()
                .filter(|((id, _), hit)| hit.response.pressed && Some(*id) != target)
                .map(|((id, _), _)| *id),
        );
    }

    fn record_press(&mut self, button: Button, at: Point, outcome: PressOutcome) {
        if button == Button::Primary && self.modal_input.scope != ModalScope::Reserved {
            self.primary_presses.push(PrimaryPress {
                index: self.applying,
                at,
                outcome,
            });
        }
    }

    fn press(&mut self, button: Button, at: Point, modifiers: Modifiers) {
        self.focus_visible = false;
        self.modifiers = modifiers;
        self.move_to(at);
        if self.active.is_some_and(|capture| capture.button != button) {
            self.record_press(button, at, PressOutcome::Rejected);
            return;
        }
        self.abandon();
        let target = self.topmost(at);
        if target.is_some_and(|id| self.lost.contains(&(id, button))) {
            self.record_press(button, at, PressOutcome::Rejected);
            return;
        }
        let keeps = target.is_some_and(|id| self.kept.contains(&id));
        self.record_press(
            button,
            at,
            PressOutcome::Accepted {
                target,
                keeps_focus: keeps,
            },
        );
        if self.focus != target && !keeps {
            self.handoff.get_or_insert((self.applying, self.focus));
            self.focus = None;
        }
        self.overtake(target);
        let now = self.now.unwrap_or_default();
        let repeated = self.last_press.as_ref().is_some_and(|last| {
            last.target == target
                && last.button == button
                && now - last.time <= DOUBLE_CLICK_SECONDS
                && (at.x - last.at.x).hypot(at.y - last.at.y) <= DOUBLE_CLICK_DISTANCE
        });
        self.last_press = (!repeated).then_some(LastPress {
            time: now,
            at,
            target,
            button,
        });
        if let Some(id) = target {
            self.active = Some(PointerCapture {
                id,
                button,
                double_click: repeated,
            });
            let interaction = self.entry(id, button);
            interaction.pressed = true;
            interaction.double_clicked = repeated;
        }
    }

    fn release(&mut self, button: Button, at: Point) {
        self.move_to(at);
        if let Some(capture) = self.active.filter(|capture| capture.button == button) {
            self.active = None;
            let inside = self
                .region(capture.id)
                .is_some_and(|rect| rect.contains(at));
            let hit = self.interactions.entry((capture.id, button)).or_default();
            hit.response.released = true;
            hit.response.clicked = inside;
            hit.double_release = inside && capture.double_click;
        }
    }

    fn scroll(&mut self, at: Point, lines: Point, modifiers: Modifiers) {
        self.modifiers = modifiers;
        self.pointer = Some(at);
        let target = self
            .active
            .map(|capture| capture.id)
            .or_else(|| self.topmost(at));
        if let Some(id) = target {
            let wheel = self.wheels.entry(id).or_default();
            wheel.x += lines.x;
            wheel.y += lines.y;
        }
    }

    fn apply(&mut self, event: &Event) {
        match event {
            Event::PointerMoved(at) => self.move_to(*at),
            Event::PointerPressed { at, modifiers } => {
                self.press(Button::Primary, *at, *modifiers);
            }
            Event::ButtonPressed {
                button,
                at,
                modifiers,
            } => self.press(*button, *at, *modifiers),
            Event::PointerReleased { at } => self.release(Button::Primary, *at),
            Event::ButtonReleased { button, at } => self.release(*button, *at),
            Event::Wheel {
                at,
                dx,
                dy,
                modifiers,
            } => self.scroll(*at, Point::new(*dx, *dy), *modifiers),
            Event::ModifiersChanged(modifiers) | Event::Key { modifiers, .. } => {
                self.modifiers = *modifiers;
            }
            Event::PointerLeft => {
                if self.active.is_none() {
                    self.pointer = None;
                }
            }
            Event::Focus(false) => self.abandon(),
            Event::Focus(true)
            | Event::Text(_)
            | Event::Ime(_)
            | Event::FilesHovered(_)
            | Event::FilesDropped(_)
            | Event::FilesCancelled => {}
        }
    }
}
