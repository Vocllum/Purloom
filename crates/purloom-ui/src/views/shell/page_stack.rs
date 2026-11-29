use purloom_gfx::{Color, Command, Rect};

use crate::icons::draw_icon;
use crate::layout::{inset, split_left, tidy};
use crate::theme::{
    HOVER_SECONDS, RADIUS_CONTROL, RADIUS_PILL, SPACE_1, SPACE_2, SPACE_3, TEXT_10, TEXT_12,
};
use crate::{Align, Event, Icon, Key, Modifiers, Ui, WidgetId};

const HOVER_CHANNEL: u8 = 0;

/// Maximum history depth retained in `PageStack::back` (`fe-shell-blueprint.md` §4.3).
pub const MAX_PAGE_HISTORY: usize = 32;

const NAV_BUTTON_SIDE: f32 = 24.0;
const CHIP_PAD_X: f32 = 8.0;
const SWATCH_RADIUS: f32 = 3.5;
const SEPARATOR_WIDTH: f32 = 14.0;
const ELLIPSIS_WIDTH: f32 = 22.0;

/// One navigable page or nested editing scope in the center workspace.
///
/// Implements `Default` (`Arrangement`) so `PageStack` derives `Default` cleanly (`G3`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum PageCrumb {
    #[default]
    Arrangement,
    Mixer,
    LauncherFull,
    DeviceGraph {
        device: u64,
        suite_path: Vec<u64>,
    },
    ContainerClip(u64),
    ClipDetail(u64),
    AudioClip(u64),
    NoteClip(u64),
}

impl PageCrumb {
    /// True for top-level workspace pages that anchor a breadcrumb trail.
    pub fn is_root(&self) -> bool {
        matches!(self, Self::Arrangement | Self::Mixer | Self::LauncherFull)
    }

    /// Stable entity id referenced by this page, if any.
    pub fn target_id(&self) -> Option<u64> {
        match self {
            Self::Arrangement | Self::Mixer | Self::LauncherFull => None,
            Self::DeviceGraph { device, .. } => Some(*device),
            Self::ContainerClip(id)
            | Self::ClipDetail(id)
            | Self::AudioClip(id)
            | Self::NoteClip(id) => Some(*id),
        }
    }

    /// Default display word for the footer view indicator and fallback breadcrumb labels.
    pub fn default_label(&self) -> &'static str {
        match self {
            Self::Arrangement => "Arrangement",
            Self::Mixer => "Mixer",
            Self::LauncherFull => "Launcher",
            Self::DeviceGraph { .. } => "Device Graph",
            Self::ContainerClip(_) => "Container",
            Self::ClipDetail(_) => "Clip Detail",
            Self::AudioClip(_) => "Audio Clip",
            Self::NoteClip(_) => "Note Clip",
        }
    }
}

/// Center-page navigation stack with browser-style back/forward history and breadcrumb trails.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PageStack {
    pub back: Vec<PageCrumb>,
    pub current: PageCrumb,
    pub forward: Vec<PageCrumb>,
}

impl PageStack {
    pub fn new(initial: PageCrumb) -> Self {
        Self {
            back: Vec::new(),
            current: initial,
            forward: Vec::new(),
        }
    }

    pub fn current(&self) -> &PageCrumb {
        &self.current
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    /// Navigates to `crumb`. No-op if already on `crumb`; clears `forward` and caps `back` at `MAX_PAGE_HISTORY`.
    pub fn push(&mut self, crumb: PageCrumb) -> bool {
        if self.current == crumb {
            return false;
        }
        let previous = std::mem::replace(&mut self.current, crumb);
        self.back.push(previous);
        if self.back.len() > MAX_PAGE_HISTORY {
            let overflow = self.back.len() - MAX_PAGE_HISTORY;
            self.back.drain(0..overflow);
        }
        self.forward.clear();
        true
    }

    /// Steps into a nested suite/rack inside a modular `DeviceGraph`.
    pub fn step_into_suite(&mut self, device: u64, suite: u64) -> bool {
        let next = match &self.current {
            PageCrumb::DeviceGraph {
                device: cur_device,
                suite_path,
            } if *cur_device == device => {
                let mut path = suite_path.clone();
                path.push(suite);
                PageCrumb::DeviceGraph {
                    device,
                    suite_path: path,
                }
            }
            _ => PageCrumb::DeviceGraph {
                device,
                suite_path: vec![suite],
            },
        };
        self.push(next)
    }

    /// Moves one step backward in history.
    pub fn back(&mut self) -> Option<&PageCrumb> {
        let prev = self.back.pop()?;
        let old = std::mem::replace(&mut self.current, prev);
        self.forward.push(old);
        Some(&self.current)
    }

    /// Moves one step forward in history.
    pub fn forward(&mut self) -> Option<&PageCrumb> {
        let next = self.forward.pop()?;
        let old = std::mem::replace(&mut self.current, next);
        self.back.push(old);
        Some(&self.current)
    }

    /// Steps out of a drill-down page (invoked on unconsumed `Esc`).
    /// Does nothing when already on a top-level root page (`Arrangement`, `Mixer`, `LauncherFull`).
    pub fn pop(&mut self) -> Option<PageCrumb> {
        if self.current.is_root() {
            return None;
        }
        if let PageCrumb::DeviceGraph { device, suite_path } = &self.current {
            if !suite_path.is_empty() {
                let parent = PageCrumb::DeviceGraph {
                    device: *device,
                    suite_path: suite_path[..suite_path.len() - 1].to_vec(),
                };
                if self.back.last() == Some(&parent) {
                    let old = self.current.clone();
                    let _ = self.back();
                    return Some(old);
                }
                let old = std::mem::replace(&mut self.current, parent);
                self.forward.push(old.clone());
                return Some(old);
            }
        }
        let old = self.current.clone();
        if self.back().is_some() {
            Some(old)
        } else {
            let replaced = std::mem::replace(&mut self.current, PageCrumb::Arrangement);
            self.forward.push(replaced.clone());
            Some(replaced)
        }
    }

    /// Active breadcrumb trail from the nearest root page through `self.current`.
    pub fn crumbs(&self) -> Vec<&PageCrumb> {
        if self.current.is_root() {
            return vec![&self.current];
        }
        let start = self.back.iter().rposition(PageCrumb::is_root).unwrap_or(0);
        let mut trail: Vec<&PageCrumb> = self.back[start..].iter().collect();
        trail.push(&self.current);
        trail
    }

    /// Jumps directly to `crumb_index` inside `self.crumbs()`, preserving displaced pages on `forward`.
    pub fn pop_to(&mut self, crumb_index: usize) -> bool {
        let trail_len = self.crumbs().len();
        if trail_len <= 1 || crumb_index >= trail_len - 1 {
            return false;
        }
        let steps = (trail_len - 1) - crumb_index;
        let mut moved = false;
        for _ in 0..steps {
            if self.back().is_some() {
                moved = true;
            } else {
                break;
            }
        }
        moved
    }

    /// Prunes entries whose underlying targets were deleted or undone (`fe-shell-blueprint.md` §4.3).
    pub fn retain_valid(&mut self, is_valid: impl Fn(&PageCrumb) -> bool) {
        self.back.retain(|c| is_valid(c));
        self.forward.retain(|c| is_valid(c));
        dedup_consecutive(&mut self.back);
        dedup_consecutive(&mut self.forward);

        if !is_valid(&self.current) {
            self.current = self.back.pop().unwrap_or(PageCrumb::Arrangement);
            self.forward.clear();
        }
        while self.back.last() == Some(&self.current) {
            self.back.pop();
        }
        while self.forward.last() == Some(&self.current) {
            self.forward.pop();
        }
    }
}

fn dedup_consecutive(items: &mut Vec<PageCrumb>) {
    let mut write = 0usize;
    for read in 0..items.len() {
        if write == 0 || items[write - 1] != items[read] {
            if write != read {
                items[write] = items[read].clone();
            }
            write += 1;
        }
    }
    items.truncate(write);
}

/// Platform-neutral key tokens for `PageStack` navigation (`G2`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PageNavKey {
    BracketLeft,
    BracketRight,
    Left,
    Right,
    Escape,
    Other(u32),
}

/// Mouse buttons recognized by `PageStack` navigation (`G2`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NavMouseButton {
    Back,
    Forward,
    Primary,
    Secondary,
    Middle,
}

/// Input trigger inspected by `resolve_page_nav`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageNavTrigger {
    Key {
        key: PageNavKey,
        modifiers: Modifiers,
    },
    MouseButton(NavMouseButton),
}

/// Navigation command resolved from keyboard or mouse input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageNavCommand {
    Back,
    Forward,
    Pop,
}

/// Resolves page navigation shortcuts per errata `G2`:
/// - `Ctrl+[` / `Cmd+[` -> `Back`
/// - `Ctrl+]` / `Cmd+]` -> `Forward`
/// - Mouse `Back` / `Forward` -> `Back` / `Forward`
/// - Unconsumed `Escape` -> `Pop`
/// - `Alt+Left` / `Alt+Right` -> **never matched** (reserved for Nudge!)
pub fn resolve_page_nav(
    trigger: PageNavTrigger,
    mac: bool,
    escape_consumed: bool,
) -> Option<PageNavCommand> {
    match trigger {
        PageNavTrigger::MouseButton(NavMouseButton::Back) => Some(PageNavCommand::Back),
        PageNavTrigger::MouseButton(NavMouseButton::Forward) => Some(PageNavCommand::Forward),
        PageNavTrigger::MouseButton(_) => None,
        PageNavTrigger::Key { key, modifiers } => match key {
            PageNavKey::BracketLeft
                if modifiers.primary_for(mac) && !modifiers.alt && !modifiers.shift =>
            {
                Some(PageNavCommand::Back)
            }
            PageNavKey::BracketRight
                if modifiers.primary_for(mac) && !modifiers.alt && !modifiers.shift =>
            {
                Some(PageNavCommand::Forward)
            }
            PageNavKey::Escape
                if !escape_consumed
                    && !modifiers.control
                    && !modifiers.meta
                    && !modifiers.alt
                    && !modifiers.shift =>
            {
                Some(PageNavCommand::Pop)
            }
            // G2: Alt+Left / Alt+Right belong to Nudge and must never trigger PageStack.
            PageNavKey::Left | PageNavKey::Right => None,
            _ => None,
        },
    }
}

/// Adapter mapping `purloom_ui::Event` onto `PageNavCommand` without colliding with `Alt+Left`/`Alt+Right`.
pub fn resolve_page_nav_event(
    event: &Event,
    mac: bool,
    escape_consumed: bool,
) -> Option<PageNavCommand> {
    match event {
        Event::Key {
            key,
            pressed: true,
            repeat: false,
            modifiers,
        } => {
            let nav_key = match *key {
                Key::Escape => PageNavKey::Escape,
                Key::Left => PageNavKey::Left,
                Key::Right => PageNavKey::Right,
                Key::Other(code) if code == u32::from(b'[') => PageNavKey::BracketLeft,
                Key::Other(code) if code == u32::from(b']') => PageNavKey::BracketRight,
                _ => return None,
            };
            resolve_page_nav(
                PageNavTrigger::Key {
                    key: nav_key,
                    modifiers: *modifiers,
                },
                mac,
                escape_consumed,
            )
        }
        _ => None,
    }
}

/// Display metadata for one breadcrumb chip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CrumbView<'a> {
    pub label: &'a str,
    pub color: Option<Color>,
    pub badge: Option<&'a str>,
}

impl<'a> CrumbView<'a> {
    pub const fn new(label: &'a str) -> Self {
        Self {
            label,
            color: None,
            badge: None,
        }
    }

    pub const fn with_color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }

    pub const fn with_badge(mut self, badge: &'a str) -> Self {
        self.badge = Some(badge);
        self
    }
}

/// Rendered entry inside a middle-ellipsis-truncated breadcrumb trail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BreadcrumbSlot {
    Crumb(usize),
    Ellipsis,
}

/// Computes which breadcrumb chips fit in `available_width`, collapsing middle entries into `Ellipsis`
/// while preserving the root (index 0) and active leaf (last index).
pub fn plan_breadcrumb_slots(
    chip_widths: &[f32],
    available_width: f32,
    separator_width: f32,
    ellipsis_width: f32,
) -> Vec<BreadcrumbSlot> {
    let n = chip_widths.len();
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        return vec![BreadcrumbSlot::Crumb(0)];
    }

    let available = if available_width.is_finite() {
        available_width.max(0.0)
    } else {
        0.0
    };
    let sep = if separator_width.is_finite() {
        separator_width.max(0.0)
    } else {
        0.0
    };
    let ell = if ellipsis_width.is_finite() {
        ellipsis_width.max(0.0)
    } else {
        0.0
    };

    let total: f32 = chip_widths.iter().map(|w| w.max(0.0)).sum::<f32>() + sep * (n - 1) as f32;
    if total <= available {
        return (0..n).map(BreadcrumbSlot::Crumb).collect();
    }

    if n == 2 {
        return vec![BreadcrumbSlot::Crumb(0), BreadcrumbSlot::Crumb(1)];
    }

    // Reserve root (0), ellipsis, and active leaf (n - 1); pull in as many trailing ancestors as fit.
    let first_w = chip_widths[0].max(0.0);
    let last_w = chip_widths[n - 1].max(0.0);
    let mut used = first_w + sep + ell + sep + last_w;
    let mut kept_tail: Vec<usize> = vec![n - 1];

    for idx in (1..n - 1).rev() {
        let extra = chip_widths[idx].max(0.0) + sep;
        if used + extra <= available {
            used += extra;
            kept_tail.push(idx);
        } else {
            break;
        }
    }
    kept_tail.reverse();

    let mut slots = Vec::with_capacity(kept_tail.len() + 2);
    slots.push(BreadcrumbSlot::Crumb(0));
    if kept_tail.first().copied().unwrap_or(n - 1) > 1 {
        slots.push(BreadcrumbSlot::Ellipsis);
    }
    for idx in kept_tail {
        slots.push(BreadcrumbSlot::Crumb(idx));
    }
    slots
}

/// Interaction output from `Ui::breadcrumbs`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BreadcrumbAction {
    Back,
    Forward,
    JumpTo(usize),
}

impl Ui {
    /// Renders the PageStack navigation strip: Back / Forward controls + middle-truncated breadcrumbs.
    pub fn breadcrumbs(
        &mut self,
        id: WidgetId,
        rect: Rect,
        crumbs: &[CrumbView<'_>],
        can_back: bool,
        can_forward: bool,
    ) -> Option<BreadcrumbAction> {
        let rect = tidy(rect);
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return None;
        }
        let theme = self.theme().clone();
        let palette = theme.palette;
        let dark = theme.is_dark();
        let scene = self.scene();
        scene.push(Command::Rect {
            rect,
            radius: 0.0,
            color: palette
                .surface_panel
                .with_alpha(if dark { 0.56 } else { 0.72 }),
        });
        scene.push(Command::Rect {
            rect: Rect::new(rect.x, rect.bottom() - 1.0, rect.width, 1.0),
            radius: 0.0,
            color: palette
                .border_subtle
                .with_alpha(if dark { 0.30 } else { 0.40 }),
        });

        self.push_clip(rect);
        let inner = inset(
            Rect::new(rect.x, rect.y, rect.width, (rect.height - 1.0).max(0.0)),
            SPACE_3,
            0.0,
        );
        let mut action = None;

        let button_y = (inner.y + (inner.height - NAV_BUTTON_SIDE) * 0.5).round();
        let (back_slot, rest) = split_left(inner, NAV_BUTTON_SIDE);
        let back_rect = Rect::new(back_slot.x, button_y, NAV_BUTTON_SIDE, NAV_BUTTON_SIDE);
        if self
            .crumb_nav_button(
                id.child(1),
                back_rect,
                Icon::ChevronLeft,
                can_back,
                "Back (Ctrl+[ / Mouse Back)",
            )
            .clicked
        {
            action = Some(BreadcrumbAction::Back);
        }

        let (_, rest) = split_left(rest, SPACE_1);
        let (fwd_slot, rest) = split_left(rest, NAV_BUTTON_SIDE);
        let fwd_rect = Rect::new(fwd_slot.x, button_y, NAV_BUTTON_SIDE, NAV_BUTTON_SIDE);
        if self
            .crumb_nav_button(
                id.child(2),
                fwd_rect,
                Icon::ChevronRight,
                can_forward,
                "Forward (Ctrl+] / Mouse Forward)",
            )
            .clicked
        {
            action = Some(BreadcrumbAction::Forward);
        }

        let (_, trail_area) = split_left(rest, SPACE_2);
        if !crumbs.is_empty() && trail_area.width > 0.0 {
            let widths: Vec<f32> = crumbs
                .iter()
                .enumerate()
                .map(|(idx, crumb)| {
                    let style = if idx + 1 == crumbs.len() {
                        TEXT_12.medium()
                    } else {
                        TEXT_12
                    };
                    let text_w = self.text().layout(crumb.label, style, None).width().ceil();
                    let swatch_w = if crumb.color.is_some() {
                        SWATCH_RADIUS * 2.0 + SPACE_1
                    } else {
                        0.0
                    };
                    let badge_w = crumb.badge.map_or(0.0, |badge| {
                        self.text()
                            .layout(badge, TEXT_10.medium(), None)
                            .width()
                            .ceil()
                            + SPACE_2
                            + 6.0
                    });
                    (text_w + swatch_w + badge_w + 2.0 * CHIP_PAD_X).max(32.0)
                })
                .collect();

            let slots =
                plan_breadcrumb_slots(&widths, trail_area.width, SEPARATOR_WIDTH, ELLIPSIS_WIDTH);

            let mut x = trail_area.x;
            for (slot_pos, slot) in slots.iter().enumerate() {
                if slot_pos > 0 {
                    let chev = 10.0_f32;
                    let sep_box = Rect::new(
                        (x + (SEPARATOR_WIDTH - chev) * 0.5).round(),
                        (trail_area.center().y - chev * 0.5).round(),
                        chev,
                        chev,
                    );
                    draw_icon(
                        self.scene(),
                        Icon::ChevronRight,
                        sep_box,
                        palette.text_muted.with_alpha(0.75),
                    );
                    x += SEPARATOR_WIDTH;
                }
                match *slot {
                    BreadcrumbSlot::Ellipsis => {
                        let ell_rect =
                            Rect::new(x, trail_area.y, ELLIPSIS_WIDTH, trail_area.height);
                        self.label(
                            ell_rect,
                            "\u{2026}",
                            TEXT_12,
                            palette.text_muted,
                            Align::Center,
                        );
                        x += ELLIPSIS_WIDTH;
                    }
                    BreadcrumbSlot::Crumb(idx) => {
                        let crumb = crumbs[idx];
                        let is_last = idx + 1 == crumbs.len();
                        let remaining = (trail_area.right() - x).max(0.0);
                        let chip_w = widths[idx].min(remaining);
                        if chip_w <= 4.0 {
                            break;
                        }
                        let chip_h = (trail_area.height - 8.0).clamp(18.0, 22.0);
                        let chip_rect = Rect::new(
                            x,
                            (trail_area.y + (trail_area.height - chip_h) * 0.5).round(),
                            chip_w,
                            chip_h,
                        );
                        let chip_id = id.child(100 + idx as u64);
                        let hit = if is_last {
                            None
                        } else {
                            Some(self.interact(chip_id, chip_rect))
                        };
                        if is_last {
                            self.scene().push(Command::Rect {
                                rect: chip_rect,
                                radius: RADIUS_PILL,
                                color: palette.surface_raised.with_alpha(if dark {
                                    0.85
                                } else {
                                    0.94
                                }),
                            });
                            self.scene().push(Command::Outline {
                                rect: chip_rect,
                                radius: RADIUS_PILL,
                                width: 1.0,
                                color: palette.border_subtle.with_alpha(if dark {
                                    0.55
                                } else {
                                    0.72
                                }),
                            });
                        } else if let Some(hit) = hit {
                            if hit.hovered {
                                self.scene().push(Command::Rect {
                                    rect: chip_rect,
                                    radius: RADIUS_PILL,
                                    color: palette.surface_hover.with_alpha(0.85),
                                });
                                self.hint(&format!("Jump to {}", crumb.label));
                            }
                            if hit.clicked {
                                action = Some(BreadcrumbAction::JumpTo(idx));
                            }
                        }
                        let mut content = inset(chip_rect, CHIP_PAD_X, 0.0);
                        if let Some(color) = crumb.color {
                            self.scene().push(Command::Circle {
                                center: purloom_gfx::Point::new(
                                    content.x + SWATCH_RADIUS,
                                    content.center().y,
                                ),
                                radius: SWATCH_RADIUS,
                                color,
                            });
                            let (_, after) = split_left(content, SWATCH_RADIUS * 2.0 + SPACE_1);
                            content = after;
                        }
                        if let Some(badge) = crumb.badge {
                            let badge_w = self
                                .text()
                                .layout(badge, TEXT_10.medium(), None)
                                .width()
                                .ceil()
                                + 8.0;
                            if content.width > badge_w + 16.0 {
                                let badge_rect = Rect::new(
                                    content.right() - badge_w,
                                    (content.center().y - 7.5).round(),
                                    badge_w,
                                    15.0,
                                );
                                self.scene().push(Command::Rect {
                                    rect: badge_rect,
                                    radius: RADIUS_PILL,
                                    color: palette.shell_inset,
                                });
                                self.label(
                                    inset(badge_rect, 3.0, 0.0),
                                    badge,
                                    TEXT_10.medium(),
                                    palette.text_secondary,
                                    Align::Center,
                                );
                                content.width = (content.width - badge_w - SPACE_1).max(0.0);
                            }
                        }
                        let (style, ink) = if is_last {
                            (TEXT_12.medium(), palette.text_primary)
                        } else {
                            (TEXT_12, palette.text_secondary)
                        };
                        self.label(content, crumb.label, style, ink, Align::Start);
                        x += chip_w;
                    }
                }
            }
        }

        self.pop_clip();
        action
    }

    fn crumb_nav_button(
        &mut self,
        id: WidgetId,
        rect: Rect,
        icon: Icon,
        enabled: bool,
        hint: &str,
    ) -> crate::Interaction {
        let theme = self.theme().clone();
        let palette = theme.palette;
        let hit = if enabled {
            self.interact(id, rect)
        } else {
            crate::Interaction::default()
        };
        if hit.hovered {
            self.hint(hint);
        }
        let hover = if enabled {
            self.ease(
                id,
                HOVER_CHANNEL,
                if hit.hovered || hit.active { 1.0 } else { 0.0 },
                HOVER_SECONDS,
            )
        } else {
            0.0
        };
        if hover > 0.01 {
            let fill = if hit.active {
                palette.surface_active
            } else {
                palette.surface_hover.with_alpha(hover)
            };
            self.scene().push(Command::Rect {
                rect: inset(rect, 1.0, 1.0),
                radius: theme.radius(RADIUS_CONTROL),
                color: fill,
            });
        }
        let side = 12.0_f32;
        let icon_box = Rect::new(
            (rect.center().x - side * 0.5).round(),
            (rect.center().y - side * 0.5).round(),
            side,
            side,
        );
        let ink = if !enabled {
            palette.text_disabled
        } else if hit.hovered || hit.active {
            palette.text_primary
        } else {
            palette.text_secondary
        };
        draw_icon(self.scene(), icon, icon_box, ink);
        hit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_crumb_and_page_stack_implement_default_fixing_g3() {
        assert_eq!(PageCrumb::default(), PageCrumb::Arrangement);
        let stack = PageStack::default();
        assert_eq!(stack.current, PageCrumb::Arrangement);
        assert!(stack.back.is_empty());
        assert!(stack.forward.is_empty());
        assert!(!stack.can_go_back());
        assert!(!stack.can_go_forward());
    }

    #[test]
    fn push_back_forward_and_history_cap_work() {
        let mut stack = PageStack::default();
        assert!(!stack.push(PageCrumb::Arrangement));
        assert!(stack.push(PageCrumb::ContainerClip(1)));
        assert!(stack.push(PageCrumb::NoteClip(10)));
        assert!(stack.push(PageCrumb::AudioClip(20)));
        assert_eq!(stack.current, PageCrumb::AudioClip(20));
        assert_eq!(stack.back.len(), 3);

        assert_eq!(stack.back(), Some(&PageCrumb::NoteClip(10)));
        assert_eq!(stack.back(), Some(&PageCrumb::ContainerClip(1)));
        assert!(stack.can_go_forward());
        assert_eq!(stack.forward(), Some(&PageCrumb::NoteClip(10)));

        // Pushing clears forward stack.
        assert!(stack.push(PageCrumb::Mixer));
        assert!(!stack.can_go_forward());

        // History cap is bounded at MAX_PAGE_HISTORY (32).
        for id in 0..(MAX_PAGE_HISTORY as u64 + 10) {
            stack.push(PageCrumb::AudioClip(100 + id));
        }
        assert_eq!(stack.back.len(), MAX_PAGE_HISTORY);
    }

    #[test]
    fn breadcrumbs_trail_pop_to_and_nested_device_graph_step_out() {
        let mut stack = PageStack::default();
        stack.push(PageCrumb::Mixer);
        stack.push(PageCrumb::Arrangement);
        stack.push(PageCrumb::DeviceGraph {
            device: 7,
            suite_path: vec![],
        });
        stack.step_into_suite(7, 101);
        stack.step_into_suite(7, 202);

        let trail = stack.crumbs();
        assert_eq!(trail.len(), 4);
        assert_eq!(trail[0], &PageCrumb::Arrangement);
        assert_eq!(
            trail[3],
            &PageCrumb::DeviceGraph {
                device: 7,
                suite_path: vec![101, 202]
            }
        );

        // Esc / pop steps out one suite level at a time.
        let popped = stack.pop();
        assert!(popped.is_some());
        assert_eq!(
            stack.current,
            PageCrumb::DeviceGraph {
                device: 7,
                suite_path: vec![101]
            }
        );

        // Jump straight to root crumb 0 (Arrangement).
        assert!(stack.pop_to(0));
        assert_eq!(stack.current, PageCrumb::Arrangement);
        assert!(stack.can_go_forward());
        // Pop on root is a no-op.
        assert_eq!(stack.pop(), None);
    }

    #[test]
    fn retain_valid_prunes_deleted_targets_and_unwinds_current() {
        let mut stack = PageStack::default();
        stack.push(PageCrumb::ContainerClip(1));
        stack.push(PageCrumb::NoteClip(2));
        stack.push(PageCrumb::AudioClip(3));
        stack.back(); // current = NoteClip(2), forward = [AudioClip(3)]

        // Delete clip 2 and clip 3.
        stack.retain_valid(|c| !matches!(c, PageCrumb::NoteClip(2) | PageCrumb::AudioClip(3)));
        assert_eq!(stack.current, PageCrumb::ContainerClip(1));
        assert!(stack.forward.is_empty());
        assert_eq!(stack.back, vec![PageCrumb::Arrangement]);
    }

    #[test]
    fn g2_shortcuts_use_ctrl_cmd_brackets_and_mouse_never_alt_arrows() {
        let ctrl = Modifiers {
            control: true,
            ..Modifiers::default()
        };
        let cmd = Modifiers {
            meta: true,
            ..Modifiers::default()
        };
        let alt = Modifiers {
            alt: true,
            ..Modifiers::default()
        };

        assert_eq!(
            resolve_page_nav(
                PageNavTrigger::Key {
                    key: PageNavKey::BracketLeft,
                    modifiers: ctrl,
                },
                false,
                false
            ),
            Some(PageNavCommand::Back)
        );
        assert_eq!(
            resolve_page_nav(
                PageNavTrigger::Key {
                    key: PageNavKey::BracketRight,
                    modifiers: cmd,
                },
                true,
                false
            ),
            Some(PageNavCommand::Forward)
        );
        assert_eq!(
            resolve_page_nav(
                PageNavTrigger::MouseButton(NavMouseButton::Back),
                false,
                false
            ),
            Some(PageNavCommand::Back)
        );
        assert_eq!(
            resolve_page_nav(
                PageNavTrigger::MouseButton(NavMouseButton::Forward),
                false,
                false
            ),
            Some(PageNavCommand::Forward)
        );
        // G2: Alt+Left / Alt+Right MUST NOT trigger PageStack (reserved for Nudge).
        assert_eq!(
            resolve_page_nav(
                PageNavTrigger::Key {
                    key: PageNavKey::Left,
                    modifiers: alt,
                },
                false,
                false
            ),
            None
        );
        assert_eq!(
            resolve_page_nav(
                PageNavTrigger::Key {
                    key: PageNavKey::Right,
                    modifiers: alt,
                },
                true,
                false
            ),
            None
        );
        // Escape pops only when not already consumed by higher-precedence cancel/menu/peek.
        assert_eq!(
            resolve_page_nav(
                PageNavTrigger::Key {
                    key: PageNavKey::Escape,
                    modifiers: Modifiers::default(),
                },
                false,
                false
            ),
            Some(PageNavCommand::Pop)
        );
        assert_eq!(
            resolve_page_nav(
                PageNavTrigger::Key {
                    key: PageNavKey::Escape,
                    modifiers: Modifiers::default(),
                },
                false,
                true
            ),
            None
        );
    }

    #[test]
    fn middle_ellipsis_preserves_root_and_active_leaf() {
        let widths = [90.0, 90.0, 90.0, 90.0, 90.0];
        let all = plan_breadcrumb_slots(&widths, 600.0, 14.0, 22.0);
        assert_eq!(all.len(), 5);

        let tight = plan_breadcrumb_slots(&widths, 260.0, 14.0, 22.0);
        assert_eq!(
            tight,
            vec![
                BreadcrumbSlot::Crumb(0),
                BreadcrumbSlot::Ellipsis,
                BreadcrumbSlot::Crumb(4)
            ]
        );
    }

    #[test]
    fn resolve_page_nav_event_and_interactive_breadcrumbs_click_work() {
        let ctrl = Modifiers {
            control: true,
            ..Modifiers::default()
        };
        let alt = Modifiers {
            alt: true,
            ..Modifiers::default()
        };
        assert_eq!(
            resolve_page_nav_event(
                &Event::Key {
                    key: Key::Other(u32::from(b'[')),
                    pressed: true,
                    repeat: false,
                    modifiers: ctrl,
                },
                false,
                false
            ),
            Some(PageNavCommand::Back)
        );
        assert_eq!(
            resolve_page_nav_event(
                &Event::Key {
                    key: Key::Left,
                    pressed: true,
                    repeat: false,
                    modifiers: alt,
                },
                false,
                false
            ),
            None
        );

        let mut ui = Ui::new(crate::TextSystem::bundled());
        let bar = Rect::new(0.0, 0.0, 640.0, 32.0);
        let id = WidgetId::new("test.breadcrumbs");
        let crumbs = [
            CrumbView::new("Arrangement"),
            CrumbView::new("Container 1"),
            CrumbView::new("Note Clip"),
        ];

        // Prime hit regions.
        ui.begin_frame(640, 64, 0.0, &[]);
        assert_eq!(ui.breadcrumbs(id, bar, &crumbs, true, true), None);
        let _ = ui.end_frame();

        // Click Back button (inner starts at x=12, width=24 -> center x=24, y=16).
        let at_back = purloom_gfx::Point::new(24.0, 16.0);
        ui.begin_frame(
            640,
            64,
            0.1,
            &[
                Event::PointerMoved(at_back),
                Event::PointerPressed {
                    at: at_back,
                    modifiers: Modifiers::default(),
                },
                Event::PointerReleased { at: at_back },
            ],
        );
        assert_eq!(
            ui.breadcrumbs(id, bar, &crumbs, true, true),
            Some(BreadcrumbAction::Back)
        );
        let _ = ui.end_frame();
    }
}
