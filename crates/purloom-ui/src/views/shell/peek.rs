use purloom_gfx::{Command, Point, Rect};

use super::dock_tree::{DockEdge, DockError, DockOp, DockTree, DropTarget, PaneId};
use crate::layout::{inset, split_right, split_top, tidy};
use crate::paint::frosted_surface;
use crate::theme::{
    CONTROL_COMPACT, DRAG_THRESHOLD_PX, SPACE_1, SPACE_2, SPACE_3, TEXT_11, TEXT_12, TEXT_13,
};
use crate::{Align, ButtonKind, CursorIcon, Event, Icon, Key, Modifiers, Ui, WidgetId};

/// Maximum number of floating/pinned Peek cards simultaneously open (`R2-F02` / blueprint §4.4).
pub const MAX_FLOATING_PEEKS: usize = 3;
/// Minimum floating Peek editor dimensions (`fe-shell-blueprint.md` §4.4 & seq #11).
pub const PEEK_MIN_WIDTH: f32 = 360.0;
pub const PEEK_MIN_HEIGHT: f32 = 220.0;
pub const PEEK_DEFAULT_WIDTH: f32 = 440.0;
pub const PEEK_DEFAULT_HEIGHT: f32 = 280.0;
/// Maximum pointer travel for `Alt+Click` to trigger Peek (larger travel is `Alt+Drag` slip).
pub const PEEK_ALT_CLICK_MAX_TRAVEL: f32 = DRAG_THRESHOLD_PX;
pub const PEEK_HEADER_HEIGHT: f32 = 30.0;
const PEEK_RADIUS: f32 = 14.0;
const PEEK_RESIZE_HANDLE: f32 = 14.0;

/// Stable identifier of a Peek card instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PeekId(pub u64);

/// Captured domain entity shown inside a Peek card.
/// Once captured, a Peek card NEVER silently retargets to a different entity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PeekTarget {
    Device(u64),
    Clip(u64),
    Track(u64),
}

impl PeekTarget {
    pub const fn kind_label(self) -> &'static str {
        match self {
            Self::Device(_) => "Device",
            Self::Clip(_) => "Clip",
            Self::Track(_) => "Track",
        }
    }

    pub const fn entity_id(self) -> u64 {
        match self {
            Self::Device(id) | Self::Clip(id) | Self::Track(id) => id,
        }
    }
}

/// Floating placement of a Peek card.
///
/// Per `G14`, docking a Peek moves it into a `DockTree` leaf as `PaneKind::Peek(PeekId)` and
/// removes it from floating `PeekStack::cards`, so placement is never modeled in two places.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PeekAnchor {
    Floating(Rect),
    Pinned(Rect),
}

impl PeekAnchor {
    pub const fn rect(self) -> Rect {
        match self {
            Self::Floating(rect) | Self::Pinned(rect) => rect,
        }
    }

    pub const fn is_pinned(self) -> bool {
        matches!(self, Self::Pinned(_))
    }

    pub fn with_rect(self, rect: Rect) -> Self {
        match self {
            Self::Floating(_) => Self::Floating(rect),
            Self::Pinned(_) => Self::Pinned(rect),
        }
    }
}

/// State of a floating or pinned Target-Captured Peek card.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PeekCardState {
    pub id: PeekId,
    pub target: PeekTarget,
    pub anchor: PeekAnchor,
    pub stale: bool,
}

/// Alias matching `fe-shell-blueprint.md` §4.4 naming.
pub type PeekCard = PeekCardState;

impl PeekCardState {
    pub const fn is_pinned(&self) -> bool {
        self.anchor.is_pinned()
    }

    pub const fn rect(&self) -> Rect {
        self.anchor.rect()
    }

    pub fn set_rect(&mut self, rect: Rect) {
        self.anchor = self.anchor.with_rect(rect);
    }
}

/// Target identity & staleness metadata for a Peek card whose placement is owned by `DockTree`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DockedPeekRecord {
    pub id: PeekId,
    pub target: PeekTarget,
    pub stale: bool,
}

/// Errors from `PeekStack` lifecycle operations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PeekError {
    /// All `MAX_FLOATING_PEEKS` (3) floating slots are pinned and cannot be evicted.
    AllSlotsPinned,
    NotFound(PeekId),
    AlreadyDocked(PeekId),
    NotDocked(PeekId),
    InvalidDropTarget,
    Dock(DockError),
}

/// Manages floating/pinned Peek cards (capped at 3) and coordinates docking/undocking with `DockTree`.
#[derive(Clone, Debug, PartialEq)]
pub struct PeekStack {
    cards: Vec<PeekCardState>,
    docked: Vec<DockedPeekRecord>,
    next_id: u64,
}

impl Default for PeekStack {
    fn default() -> Self {
        Self::new()
    }
}

impl PeekStack {
    pub fn new() -> Self {
        Self {
            cards: Vec::new(),
            docked: Vec::new(),
            next_id: 1,
        }
    }

    pub fn cards(&self) -> &[PeekCardState] {
        &self.cards
    }

    pub fn docked_records(&self) -> &[DockedPeekRecord] {
        &self.docked
    }

    pub fn floating_count(&self) -> usize {
        self.cards.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cards.is_empty() && self.docked.is_empty()
    }

    pub fn get(&self, id: PeekId) -> Option<&PeekCardState> {
        self.cards.iter().find(|card| card.id == id)
    }

    pub fn get_docked(&self, id: PeekId) -> Option<&DockedPeekRecord> {
        self.docked.iter().find(|rec| rec.id == id)
    }

    /// Returns `(target, stale)` for a Peek card whether floating or docked in `DockTree`.
    pub fn target_of(&self, id: PeekId) -> Option<(PeekTarget, bool)> {
        if let Some(card) = self.get(id) {
            Some((card.target, card.stale))
        } else {
            self.get_docked(id).map(|rec| (rec.target, rec.stale))
        }
    }

    /// Opens a floating Peek card for `target`.
    /// - Re-focuses an existing non-stale card for the same `target` instead of duplicating.
    /// - Enforces minimum size `360x220` clamped inside `viewport`.
    /// - When at the 3-card cap, replaces the newest unpinned card (`fe-shell-blueprint.md` §4.4).
    /// - If all 3 floating cards are pinned, returns `Err(PeekError::AllSlotsPinned)`.
    pub fn open(
        &mut self,
        target: PeekTarget,
        preferred_rect: Rect,
        viewport: Rect,
    ) -> Result<PeekId, PeekError> {
        if let Some(pos) = self
            .cards
            .iter()
            .position(|card| card.target == target && !card.stale)
        {
            let id = self.cards[pos].id;
            self.bring_to_front(id);
            return Ok(id);
        }
        if let Some(rec) = self
            .docked
            .iter()
            .find(|rec| rec.target == target && !rec.stale)
        {
            return Ok(rec.id);
        }

        let rect = clamp_peek_rect(preferred_rect, viewport);
        if self.cards.len() >= MAX_FLOATING_PEEKS {
            let Some(victim) = self.cards.iter().rposition(|card| !card.is_pinned()) else {
                return Err(PeekError::AllSlotsPinned);
            };
            self.cards.remove(victim);
        }

        let id = PeekId(self.next_id);
        self.next_id = self.next_id.saturating_add(1);
        self.cards.push(PeekCardState {
            id,
            target,
            anchor: PeekAnchor::Floating(rect),
            stale: false,
        });
        Ok(id)
    }

    pub fn pin(&mut self, id: PeekId) -> Result<(), PeekError> {
        let card = self
            .cards
            .iter_mut()
            .find(|card| card.id == id)
            .ok_or(PeekError::NotFound(id))?;
        card.anchor = PeekAnchor::Pinned(card.anchor.rect());
        Ok(())
    }

    pub fn unpin(&mut self, id: PeekId) -> Result<(), PeekError> {
        let card = self
            .cards
            .iter_mut()
            .find(|card| card.id == id)
            .ok_or(PeekError::NotFound(id))?;
        card.anchor = PeekAnchor::Floating(card.anchor.rect());
        Ok(())
    }

    pub fn toggle_pin(&mut self, id: PeekId) -> Result<bool, PeekError> {
        let card = self
            .cards
            .iter_mut()
            .find(|card| card.id == id)
            .ok_or(PeekError::NotFound(id))?;
        let next_pinned = !card.is_pinned();
        let rect = card.anchor.rect();
        card.anchor = if next_pinned {
            PeekAnchor::Pinned(rect)
        } else {
            PeekAnchor::Floating(rect)
        };
        Ok(next_pinned)
    }

    pub fn bring_to_front(&mut self, id: PeekId) -> bool {
        let Some(pos) = self.cards.iter().position(|card| card.id == id) else {
            return false;
        };
        if pos + 1 < self.cards.len() {
            let card = self.cards.remove(pos);
            self.cards.push(card);
        }
        true
    }

    pub fn set_rect(&mut self, id: PeekId, rect: Rect, viewport: Rect) -> Result<Rect, PeekError> {
        let clamped = clamp_peek_rect(rect, viewport);
        let card = self
            .cards
            .iter_mut()
            .find(|card| card.id == id)
            .ok_or(PeekError::NotFound(id))?;
        card.set_rect(clamped);
        Ok(clamped)
    }

    pub fn move_by(&mut self, id: PeekId, delta: Point, viewport: Rect) -> Result<Rect, PeekError> {
        let current = self.get(id).ok_or(PeekError::NotFound(id))?.rect();
        let dx = if delta.x.is_finite() { delta.x } else { 0.0 };
        let dy = if delta.y.is_finite() { delta.y } else { 0.0 };
        let next = Rect::new(
            current.x + dx,
            current.y + dy,
            current.width,
            current.height,
        );
        self.set_rect(id, next, viewport)
    }

    pub fn resize_by(
        &mut self,
        id: PeekId,
        delta: Point,
        viewport: Rect,
    ) -> Result<Rect, PeekError> {
        let current = self.get(id).ok_or(PeekError::NotFound(id))?.rect();
        let dw = if delta.x.is_finite() { delta.x } else { 0.0 };
        let dh = if delta.y.is_finite() { delta.y } else { 0.0 };
        let next = Rect::new(
            current.x,
            current.y,
            (current.width + dw).max(PEEK_MIN_WIDTH),
            (current.height + dh).max(PEEK_MIN_HEIGHT),
        );
        self.set_rect(id, next, viewport)
    }

    /// Docks a floating/pinned Peek card into `dock` (`G14`: moves placement solely into `DockTree`).
    pub fn dock_into(
        &mut self,
        id: PeekId,
        dock: &mut DockTree,
        target: DropTarget,
    ) -> Result<(), PeekError> {
        if matches!(target, DropTarget::Float(_)) {
            return Err(PeekError::InvalidDropTarget);
        }
        if self.docked.iter().any(|rec| rec.id == id) {
            return Err(PeekError::AlreadyDocked(id));
        }
        let pos = self
            .cards
            .iter()
            .position(|card| card.id == id)
            .ok_or(PeekError::NotFound(id))?;

        // Mutate DockTree first so a dock failure never drops the floating card.
        dock.apply(DockOp::Move {
            pane: PaneId::peek(id),
            to: target,
        })
        .map_err(PeekError::Dock)?;

        let card = self.cards.remove(pos);
        self.docked.push(DockedPeekRecord {
            id: card.id,
            target: card.target,
            stale: card.stale,
        });
        Ok(())
    }

    /// Docks a floating/pinned Peek card onto `edge` of the center workspace.
    pub fn dock_to_edge(
        &mut self,
        id: PeekId,
        dock: &mut DockTree,
        edge: DockEdge,
    ) -> Result<(), PeekError> {
        let center_id = dock.center_id();
        self.dock_into(
            id,
            dock,
            DropTarget::Edge {
                node: center_id,
                edge,
            },
        )
    }

    /// Undocks a Peek card from `dock` back into a pinned floating card in `PeekStack`.
    pub fn undock_from(
        &mut self,
        id: PeekId,
        dock: &mut DockTree,
        rect: Rect,
        viewport: Rect,
    ) -> Result<(), PeekError> {
        let pos = self
            .docked
            .iter()
            .position(|rec| rec.id == id)
            .ok_or(PeekError::NotDocked(id))?;

        let victim = if self.cards.len() >= MAX_FLOATING_PEEKS {
            let Some(idx) = self.cards.iter().rposition(|card| !card.is_pinned()) else {
                return Err(PeekError::AllSlotsPinned);
            };
            Some(idx)
        } else {
            None
        };

        let _ = dock.apply(DockOp::Close {
            pane: PaneId::peek(id),
        });
        if let Some(idx) = victim {
            self.cards.remove(idx);
        }
        let rec = self.docked.remove(pos);
        self.cards.push(PeekCardState {
            id: rec.id,
            target: rec.target,
            anchor: PeekAnchor::Pinned(clamp_peek_rect(rect, viewport)),
            stale: rec.stale,
        });
        Ok(())
    }

    /// Closes a floating or docked Peek card.
    pub fn close(&mut self, id: PeekId, dock: Option<&mut DockTree>) -> bool {
        if let Some(pos) = self.cards.iter().position(|card| card.id == id) {
            self.cards.remove(pos);
            return true;
        }
        if let Some(pos) = self.docked.iter().position(|rec| rec.id == id) {
            self.docked.remove(pos);
            if let Some(dock) = dock {
                let _ = dock.apply(DockOp::Close {
                    pane: PaneId::peek(id),
                });
            }
            return true;
        }
        false
    }

    /// Closes the topmost unpinned floating card (used in `Esc` precedence chain).
    pub fn close_top_unpinned(&mut self) -> Option<PeekId> {
        let pos = self.cards.iter().rposition(|card| !card.is_pinned())?;
        Some(self.cards.remove(pos).id)
    }

    /// Marks any Peek card whose captured target no longer exists as `stale`.
    /// Strictly NEVER retargets the card to a different item (`fe-shell-blueprint.md` §4.4).
    pub fn mark_stale_unless(&mut self, is_valid: impl Fn(PeekTarget) -> bool) {
        for card in &mut self.cards {
            if !is_valid(card.target) {
                card.stale = true;
            }
        }
        for rec in &mut self.docked {
            if !is_valid(rec.target) {
                rec.stale = true;
            }
        }
    }
}

/// Clamps a Peek card rect to at least `360x220` and keeps it visible inside `viewport`.
pub fn clamp_peek_rect(rect: Rect, viewport: Rect) -> Rect {
    let rect = tidy(rect);
    let viewport = tidy(viewport);
    let width = if viewport.width > 0.0 && viewport.width < PEEK_MIN_WIDTH {
        viewport.width
    } else if viewport.width > 0.0 {
        rect.width.clamp(PEEK_MIN_WIDTH, viewport.width)
    } else {
        rect.width.max(PEEK_MIN_WIDTH)
    };
    let height = if viewport.height > 0.0 && viewport.height < PEEK_MIN_HEIGHT {
        viewport.height
    } else if viewport.height > 0.0 {
        rect.height.clamp(PEEK_MIN_HEIGHT, viewport.height)
    } else {
        rect.height.max(PEEK_MIN_HEIGHT)
    };
    let x = if viewport.width > 0.0 {
        rect.x
            .clamp(viewport.x, (viewport.right() - width).max(viewport.x))
    } else {
        rect.x
    };
    let y = if viewport.height > 0.0 {
        rect.y
            .clamp(viewport.y, (viewport.bottom() - height).max(viewport.y))
    } else {
        rect.y
    };
    Rect::new(x.round(), y.round(), width.round(), height.round())
}

/// Input gesture evaluated for opening a Target-Captured Peek (`G2`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PeekTriggerInput {
    /// `Alt+Click` on a device/clip/track; travel > `PEEK_ALT_CLICK_MAX_TRAVEL` is `Alt+Drag` slip.
    AltClick {
        modifiers: Modifiers,
        travel_px: f32,
    },
    /// Keyboard trigger (`Alt+Enter`); `Key::P` is explicitly NOT a Peek trigger (`G2`: `P` = PlayStop).
    Key {
        key: Key,
        modifiers: Modifiers,
        pressed: bool,
        repeat: bool,
    },
}

/// Returns true iff `trigger` opens a Peek card per errata `G2`:
/// - `Alt+Click` (without Shift/Ctrl/Meta) with pointer travel `<= 4 px`
/// - `Alt+Enter` (without Shift/Ctrl/Meta, non-repeat keydown)
/// - Explicitly false for `P` (PlayStop), `Shift+Click` (multi-select), and `Alt+Drag` (slip).
pub fn should_open_peek(trigger: PeekTriggerInput) -> bool {
    match trigger {
        PeekTriggerInput::AltClick {
            modifiers,
            travel_px,
        } => {
            let travel = if travel_px.is_finite() {
                travel_px.abs()
            } else {
                f32::INFINITY
            };
            modifiers.alt
                && !modifiers.shift
                && !modifiers.control
                && !modifiers.meta
                && travel <= PEEK_ALT_CLICK_MAX_TRAVEL
        }
        PeekTriggerInput::Key {
            key,
            modifiers,
            pressed,
            repeat,
        } => {
            pressed
                && !repeat
                && key == Key::Enter
                && modifiers.alt
                && !modifiers.shift
                && !modifiers.control
                && !modifiers.meta
        }
    }
}

/// Convenience check for keyboard `Event`s (`Alt+Enter` only; never `Key::P`).
pub fn should_open_peek_from_event(event: &Event) -> bool {
    match event {
        Event::Key {
            key,
            pressed,
            repeat,
            modifiers,
        } => should_open_peek(PeekTriggerInput::Key {
            key: *key,
            modifiers: *modifiers,
            pressed: *pressed,
            repeat: *repeat,
        }),
        _ => false,
    }
}

/// User interactions emitted by a rendered floating/pinned Peek card frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PeekCardAction {
    Focus(PeekId),
    TogglePin(PeekId),
    DockToEdge { id: PeekId, edge: DockEdge },
    ExpandToPage(PeekId),
    Close(PeekId),
    MoveBy { id: PeekId, delta: Point },
    ResizeBy { id: PeekId, delta: Point },
}

impl Ui {
    /// Renders a floating or pinned Peek card shell (`PANE-1` E4 elevation, radius 14) and invokes
    /// `draw_body` for live (non-stale) targets. Stale targets render an explicit stale banner + Close.
    pub fn peek_card(
        &mut self,
        id: WidgetId,
        card: &PeekCardState,
        title: &str,
        draw_body: impl FnOnce(&mut Ui, Rect),
    ) -> Vec<PeekCardAction> {
        let mut actions = Vec::new();
        let rect = tidy(card.rect());
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return actions;
        }
        let theme = self.theme().clone();
        let palette = theme.palette;
        let dark = theme.is_dark();
        let radius = theme.radius(PEEK_RADIUS);
        let reduced_transparency = self.reduced_transparency();

        // Focus capture on press anywhere inside the card.
        let card_hit = self.interact(id.child(0), rect);
        if card_hit.pressed {
            actions.push(PeekCardAction::Focus(card.id));
        }

        // D29 restrained frosted floating surface (opaque fallback on ReducedTransparency).
        frosted_surface(
            self.scene(),
            rect,
            PEEK_RADIUS,
            &theme,
            reduced_transparency,
        );
        if card.stale || card.is_pinned() {
            let accent = if card.stale {
                palette.accent_record
            } else {
                palette.accent_selection
            };
            self.scene().push(Command::Outline {
                rect,
                radius,
                width: 1.5,
                color: accent.with_alpha(0.85),
            });
        }

        self.push_rounded_clip(rect, radius);
        let (header, body) = split_top(rect, PEEK_HEADER_HEIGHT);
        let sep_pad = SPACE_2.min(header.width * 0.15);
        self.scene().push(Command::Rect {
            rect: Rect::new(
                header.x + sep_pad,
                header.bottom() - 1.0,
                (header.width - sep_pad * 2.0).max(0.0),
                1.0,
            ),
            radius: 0.0,
            color: palette
                .border_subtle
                .with_alpha(if dark { 0.42 } else { 0.58 }),
        });

        // Header controls (right-to-left): Close, Expand, Dock Bottom, Pin.
        let header_inner = inset(header, SPACE_2, 0.0);
        let btn_y = (header_inner.y + (header_inner.height - CONTROL_COMPACT) * 0.5).round();

        let (close_slot, rest) = split_right(header_inner, CONTROL_COMPACT);
        let close_rect = Rect::new(close_slot.x, btn_y, CONTROL_COMPACT, CONTROL_COMPACT);
        let close_reply = self.icon_button(id.child(1), close_rect, Icon::Close);
        if close_reply.hovered {
            self.hint("Close Peek");
        }
        if close_reply.clicked {
            actions.push(PeekCardAction::Close(card.id));
        }

        let (_, rest) = split_right(rest, SPACE_1);
        let (expand_slot, rest) = split_right(rest, CONTROL_COMPACT);
        let expand_rect = Rect::new(expand_slot.x, btn_y, CONTROL_COMPACT, CONTROL_COMPACT);
        if !card.stale {
            let expand_reply = self.icon_button(id.child(2), expand_rect, Icon::Expand);
            if expand_reply.hovered {
                self.hint("Open in full page");
            }
            if expand_reply.clicked {
                actions.push(PeekCardAction::ExpandToPage(card.id));
            }
        } else {
            self.icon_disabled(expand_rect, Icon::Expand);
        }

        let (_, rest) = split_right(rest, SPACE_1);
        let (dock_slot, rest) = split_right(rest, CONTROL_COMPACT);
        let dock_rect = Rect::new(dock_slot.x, btn_y, CONTROL_COMPACT, CONTROL_COMPACT);
        let dock_reply = self.icon_button(id.child(3), dock_rect, Icon::PanelBottom);
        if dock_reply.hovered {
            self.hint("Dock Peek into bottom edge");
        }
        if dock_reply.clicked {
            actions.push(PeekCardAction::DockToEdge {
                id: card.id,
                edge: DockEdge::Bottom,
            });
        }

        let (_, rest) = split_right(rest, SPACE_1);
        let (pin_slot, drag_bar) = split_right(rest, CONTROL_COMPACT);
        let pin_rect = Rect::new(pin_slot.x, btn_y, CONTROL_COMPACT, CONTROL_COMPACT);
        let pin_icon = if card.is_pinned() {
            Icon::PinFilled
        } else {
            Icon::Pin
        };
        let pin_reply = self.icon_toggle(id.child(4), pin_rect, pin_icon, card.is_pinned());
        if pin_reply.hovered {
            self.hint(if card.is_pinned() {
                "Unpin Peek card"
            } else {
                "Pin Peek card (stays open)"
            });
        }
        if pin_reply.clicked {
            actions.push(PeekCardAction::TogglePin(card.id));
        }

        // Dragging the title bar moves the floating/pinned Peek card.
        let drag_hit = self.interact(id.child(5), drag_bar);
        if drag_hit.hovered || drag_hit.active {
            self.request_cursor(if drag_hit.active {
                CursorIcon::Grabbing
            } else {
                CursorIcon::Grab
            });
        }
        if (drag_hit.active || drag_hit.released)
            && (drag_hit.drag.x != 0.0 || drag_hit.drag.y != 0.0)
        {
            actions.push(PeekCardAction::MoveBy {
                id: card.id,
                delta: drag_hit.drag,
            });
        }

        let display_title = if title.is_empty() {
            card.target.kind_label()
        } else {
            title
        };
        self.label(
            inset(drag_bar, SPACE_1, 0.0),
            display_title,
            TEXT_13.medium(),
            palette.text_primary,
            Align::Start,
        );

        let inner_body = inset(body, SPACE_2, SPACE_2);
        if card.stale {
            self.draw_stale_banner(id.child(6), inner_body, card, &mut actions);
        } else {
            draw_body(self, inner_body);
        }

        // Bottom-right resize grip.
        let resize_rect = Rect::new(
            rect.right() - PEEK_RESIZE_HANDLE,
            rect.bottom() - PEEK_RESIZE_HANDLE,
            PEEK_RESIZE_HANDLE,
            PEEK_RESIZE_HANDLE,
        );
        let resize_hit = self.interact(id.child(7), resize_rect);
        let grip_color = if resize_hit.hovered || resize_hit.active {
            palette.accent_selection
        } else {
            palette.text_muted.with_alpha(0.50)
        };
        for offset in [4.0_f32, 8.0] {
            self.scene().push(Command::Line {
                from: Point::new(rect.right() - offset, rect.bottom() - 3.0),
                to: Point::new(rect.right() - 3.0, rect.bottom() - offset),
                width: 1.25,
                color: grip_color,
            });
        }
        if resize_hit.hovered || resize_hit.active {
            self.request_cursor(CursorIcon::ResizeHorizontal);
            self.hint("Drag to resize Peek (min 360x220)");
        }
        if (resize_hit.active || resize_hit.released)
            && (resize_hit.drag.x != 0.0 || resize_hit.drag.y != 0.0)
        {
            actions.push(PeekCardAction::ResizeBy {
                id: card.id,
                delta: resize_hit.drag,
            });
        }

        self.pop_clip();
        actions
    }

    fn draw_stale_banner(
        &mut self,
        id: WidgetId,
        body: Rect,
        card: &PeekCardState,
        actions: &mut Vec<PeekCardAction>,
    ) {
        let palette = self.theme().palette;
        let msg_rect = Rect::new(
            body.x + SPACE_2,
            body.y + SPACE_3,
            (body.width - 2.0 * SPACE_2).max(0.0),
            TEXT_12.line_height * 2.0,
        );
        self.label(
            msg_rect,
            "Target no longer exists. Peek will not retarget automatically.",
            TEXT_12,
            palette.accent_record,
            Align::Start,
        );
        let detail_rect = Rect::new(
            msg_rect.x,
            msg_rect.bottom() + SPACE_1,
            msg_rect.width,
            TEXT_11.line_height,
        );
        let detail = format!(
            "Original target: {} #{}",
            card.target.kind_label(),
            card.target.entity_id()
        );
        self.label(
            detail_rect,
            &detail,
            TEXT_11,
            palette.text_muted,
            Align::Start,
        );

        let btn_rect = Rect::new(msg_rect.x, detail_rect.bottom() + SPACE_3, 88.0, 28.0);
        if self
            .action_button(id.child(1), btn_rect, "Close", ButtonKind::Plain, true)
            .clicked
        {
            actions.push(PeekCardAction::Close(card.id));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEWPORT: Rect = Rect::new(0.0, 0.0, 1280.0, 720.0);

    #[test]
    fn peek_stack_enforces_3_card_cap_and_replaces_newest_unpinned() {
        let mut stack = PeekStack::new();
        let r = Rect::new(40.0, 40.0, 400.0, 260.0);

        let id1 = stack.open(PeekTarget::Device(1), r, VIEWPORT).unwrap();
        let id2 = stack.open(PeekTarget::Clip(2), r, VIEWPORT).unwrap();
        let id3 = stack.open(PeekTarget::Track(3), r, VIEWPORT).unwrap();
        assert_eq!(stack.floating_count(), 3);

        // Pin card 3; opening card 4 must replace newest UNPINNED card (id2), keeping id1 and pinned id3.
        stack.pin(id3).unwrap();
        let id4 = stack.open(PeekTarget::Device(4), r, VIEWPORT).unwrap();
        assert_eq!(stack.floating_count(), 3);
        assert!(stack.get(id1).is_some());
        assert!(stack.get(id2).is_none());
        assert!(stack.get(id3).is_some());
        assert!(stack.get(id4).is_some());

        // Pin all 3 -> opening a 5th returns AllSlotsPinned without destroying pinned cards.
        stack.pin(id1).unwrap();
        stack.pin(id4).unwrap();
        assert_eq!(
            stack.open(PeekTarget::Clip(5), r, VIEWPORT),
            Err(PeekError::AllSlotsPinned)
        );
        assert_eq!(stack.floating_count(), 3);
    }

    #[test]
    fn peek_enforces_min_size_360x220_and_viewport_clamping() {
        let mut stack = PeekStack::new();
        let tiny = Rect::new(1200.0, 700.0, 100.0, 80.0);
        let id = stack.open(PeekTarget::Clip(9), tiny, VIEWPORT).unwrap();
        let card = stack.get(id).unwrap();
        assert_eq!(card.rect().width, PEEK_MIN_WIDTH);
        assert_eq!(card.rect().height, PEEK_MIN_HEIGHT);
        assert!(card.rect().right() <= VIEWPORT.right());
        assert!(card.rect().bottom() <= VIEWPORT.bottom());

        // Shrinking below minimum clamps cleanly at 360x220.
        let resized = stack
            .resize_by(id, Point::new(-500.0, -500.0), VIEWPORT)
            .unwrap();
        assert_eq!(resized.width, PEEK_MIN_WIDTH);
        assert_eq!(resized.height, PEEK_MIN_HEIGHT);
    }

    #[test]
    fn docking_moves_peek_into_dock_tree_with_single_representation_per_g14() {
        let mut stack = PeekStack::new();
        let mut dock = DockTree::traditional_default();
        let r = Rect::new(80.0, 80.0, 420.0, 260.0);
        let id = stack.open(PeekTarget::Device(11), r, VIEWPORT).unwrap();
        assert_eq!(stack.floating_count(), 1);

        // Dock into bottom edge -> removed from floating cards, added as PaneId::peek(id) in DockTree.
        stack.dock_to_edge(id, &mut dock, DockEdge::Bottom).unwrap();
        assert_eq!(stack.floating_count(), 0);
        assert!(stack.get(id).is_none());
        assert!(dock.find_pane_leaf(PaneId::peek(id)).is_some());
        assert_eq!(dock.validate(), Ok(()));
        assert_eq!(stack.target_of(id), Some((PeekTarget::Device(11), false)));

        // Undock returns it as a pinned floating card and cleans DockTree.
        stack.undock_from(id, &mut dock, r, VIEWPORT).unwrap();
        assert_eq!(stack.floating_count(), 1);
        assert!(stack.get(id).unwrap().is_pinned());
        assert!(dock.find_pane_leaf(PaneId::peek(id)).is_none());
        assert_eq!(dock.validate(), Ok(()));
    }

    #[test]
    fn stale_target_marks_card_stale_and_never_retargets() {
        let mut stack = PeekStack::new();
        let r = Rect::new(50.0, 50.0, 400.0, 240.0);
        let id = stack.open(PeekTarget::Clip(77), r, VIEWPORT).unwrap();

        // Simulate Clip(77) being deleted while Clip(78) exists.
        stack.mark_stale_unless(|target| target == PeekTarget::Clip(78));
        let card = stack.get(id).unwrap();
        assert!(card.stale);
        assert_eq!(card.target, PeekTarget::Clip(77));
    }

    #[test]
    fn g2_peek_triggers_on_alt_click_and_alt_enter_never_p_or_alt_drag_or_shift_click() {
        let alt = Modifiers {
            alt: true,
            ..Modifiers::default()
        };
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        let alt_shift = Modifiers {
            alt: true,
            shift: true,
            ..Modifiers::default()
        };

        // Alt+Click with <= 4px travel opens Peek.
        assert!(should_open_peek(PeekTriggerInput::AltClick {
            modifiers: alt,
            travel_px: 0.0,
        }));
        assert!(should_open_peek(PeekTriggerInput::AltClick {
            modifiers: alt,
            travel_px: 3.5,
        }));
        // Alt+Drag (slip) must NOT open Peek.
        assert!(!should_open_peek(PeekTriggerInput::AltClick {
            modifiers: alt,
            travel_px: 12.0,
        }));
        // Shift+Click (multi-select) must NOT open Peek.
        assert!(!should_open_peek(PeekTriggerInput::AltClick {
            modifiers: shift,
            travel_px: 0.0,
        }));
        assert!(!should_open_peek(PeekTriggerInput::AltClick {
            modifiers: alt_shift,
            travel_px: 0.0,
        }));
        // Alt+Enter opens Peek.
        assert!(should_open_peek(PeekTriggerInput::Key {
            key: Key::Enter,
            modifiers: alt,
            pressed: true,
            repeat: false,
        }));
        // G2: Key::P is PlayStop and MUST NEVER trigger Peek!
        assert!(!should_open_peek(PeekTriggerInput::Key {
            key: Key::P,
            modifiers: Modifiers::default(),
            pressed: true,
            repeat: false,
        }));
        assert!(!should_open_peek(PeekTriggerInput::Key {
            key: Key::P,
            modifiers: alt,
            pressed: true,
            repeat: false,
        }));

        // Event adapter matches Alt+Enter and rejects P.
        assert!(should_open_peek_from_event(&Event::Key {
            key: Key::Enter,
            pressed: true,
            repeat: false,
            modifiers: alt,
        }));
        assert!(!should_open_peek_from_event(&Event::Key {
            key: Key::P,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::default(),
        }));
    }

    #[test]
    fn close_top_unpinned_skips_pinned_cards_for_escape_precedence() {
        let mut stack = PeekStack::new();
        let r = Rect::new(40.0, 40.0, 400.0, 260.0);
        let id1 = stack.open(PeekTarget::Device(1), r, VIEWPORT).unwrap();
        let id2 = stack.open(PeekTarget::Clip(2), r, VIEWPORT).unwrap();
        stack.pin(id2).unwrap();

        assert_eq!(stack.close_top_unpinned(), Some(id1));
        assert_eq!(stack.floating_count(), 1);
        assert!(stack.get(id2).is_some());
        assert_eq!(stack.close_top_unpinned(), None);
    }
}
