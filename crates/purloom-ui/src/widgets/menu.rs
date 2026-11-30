use purloom_gfx::{Command, Point, Rect};

use super::{one_line, snapped, window_rect};
use crate::layout::{extent, inset, tidy};
use crate::paint::frosted_surface;
use crate::theme::{
    MENU_CHECK_RADIUS, MENU_MAX_WIDTH, MENU_MIN_WIDTH, MENU_ROW_HEIGHT, MENU_SEPARATOR_HEIGHT,
    SPACE_1, SPACE_2, SPACE_3, SPACE_6, TEXT_13,
};
use crate::{Button, Event, Key, TextLayout, Ui, WidgetId};

pub const MAX_MENU_ITEMS: usize = 64;
const SCRIM: u64 = 0;
const PANEL: u64 = 1;
const FIRST_ROW: u64 = 2;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MenuItem {
    pub label: String,
    pub shortcut: Option<String>,
    pub enabled: bool,
    pub checked: Option<bool>,
    pub separator_after: bool,
}

/// Keep one per menu across frames; the caller opens the menu by setting `open` and `anchor`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MenuState {
    pub open: bool,
    pub anchor: Rect,
    pub highlighted: Option<usize>,
}

impl MenuState {
    /// Opens the menu anchored at pointer position `at` (ideal for right-click context menus).
    pub fn open_at(&mut self, at: Point) {
        self.open = true;
        self.anchor = Rect::new(at.x, at.y, 0.0, 0.0);
        self.highlighted = None;
    }
}

impl Default for MenuState {
    fn default() -> Self {
        Self {
            open: false,
            anchor: Rect::new(0.0, 0.0, 0.0, 0.0),
            highlighted: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MenuResponse {
    pub chosen: Option<usize>,
    pub dismissed: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MenuOptions {
    pub keep_open: bool,
}

struct Popup {
    rect: Rect,
    tops: Vec<f32>,
    shown: usize,
    lead: f32,
    measured: Vec<(TextLayout, Option<TextLayout>)>,
    fit: f32,
}

fn sane(rect: Rect) -> Rect {
    let finite = |value: f32| if value.is_finite() { value } else { 0.0 };
    tidy(Rect::new(
        finite(rect.x),
        finite(rect.y),
        finite(rect.width),
        finite(rect.height),
    ))
}

/// Below `anchor` when it fits, else above, else pushed inside `container`; never outside it.
pub fn place_popup(anchor: Rect, size: (f32, f32), container: Rect) -> Rect {
    let (anchor, container) = (sane(anchor), sane(container));
    let width = extent(size.0).min(container.width);
    let height = extent(size.1).min(container.height);
    let x = anchor.x.max(container.x).min(container.right() - width);
    let below = anchor.bottom();
    let above = anchor.y - height;
    let y = if below + height <= container.bottom() {
        below
    } else if above >= container.y {
        above
    } else {
        container.bottom() - height
    };
    let y = y.max(container.y).min(container.bottom() - height);
    Rect::new(x, y, width, height)
}

fn row_tops(items: &[MenuItem]) -> (Vec<f32>, f32) {
    let mut y = 0.0;
    let tops = items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let top = y;
            y += MENU_ROW_HEIGHT;
            if item.separator_after && index + 1 < items.len() {
                y += MENU_SEPARATOR_HEIGHT;
            }
            top
        })
        .collect();
    (tops, y)
}

fn row_rect(popup: Rect, top: f32) -> Rect {
    Rect::new(popup.x, popup.y + top, popup.width, MENU_ROW_HEIGHT)
}

fn step(items: &[MenuItem], shown: usize, from: Option<usize>, key: Key) -> Option<usize> {
    let rows = || (0..shown).filter(|&row| items[row].enabled);
    match key {
        Key::Home => rows().next(),
        Key::End => rows().last(),
        Key::Down => from
            .and_then(|at| rows().find(|&row| row > at))
            .or_else(|| rows().next()),
        _ => from
            .and_then(|at| rows().filter(|&row| row < at).last())
            .or_else(|| rows().last()),
    }
    .or(from)
}

impl Ui {
    /// Draws the popup of an open menu above the frame; the caller reacts to the response and keeps `state`.
    pub fn menu(
        &mut self,
        id: WidgetId,
        items: &[MenuItem],
        state: &mut MenuState,
    ) -> MenuResponse {
        self.menu_with(id, items, state, MenuOptions::default())
    }

    /// Like `menu`; with `keep_open` a chosen row is reported but the menu stays open on it.
    pub fn menu_with(
        &mut self,
        id: WidgetId,
        items: &[MenuItem],
        state: &mut MenuState,
        options: MenuOptions,
    ) -> MenuResponse {
        if !state.open {
            state.highlighted = None;
            if self.has_focus(id) {
                self.blur();
            }
            return MenuResponse::default();
        }
        let items = &items[..items.len().min(MAX_MENU_ITEMS)];
        let popup = self.popup_for(items, sane(state.anchor));
        let window = window_rect(self);
        self.begin_overlay();
        let scrim = id.child(SCRIM);
        let outside = [Button::Primary, Button::Secondary, Button::Middle]
            .into_iter()
            .any(|button| self.interact_button(scrim, window, button).pressed);
        self.interact(id.child(PANEL), popup.rect);
        let (mut hovered, mut clicked) = (None, None);
        for row in (0..popup.shown).filter(|&row| items[row].enabled) {
            let rect = row_rect(popup.rect, popup.tops[row]).intersect(popup.rect);
            let hit = self.interact(id.child(FIRST_ROW + row as u64), rect);
            if hit.hovered {
                hovered = Some(row);
            }
            if hit.clicked {
                clicked = Some(row);
            }
        }
        let mut response = MenuResponse {
            chosen: if outside { None } else { clicked },
            dismissed: outside,
        };
        let mut highlighted = state
            .highlighted
            .filter(|&row| row < popup.shown && items[row].enabled);
        if self
            .events()
            .iter()
            .any(|event| matches!(event, Event::PointerMoved(_)))
        {
            highlighted = hovered.or(highlighted);
        }
        highlighted = response.chosen.or(highlighted);
        let mut by_space = false;
        for event in self.events() {
            if response.dismissed || (response.chosen.is_some() && !options.keep_open) {
                break;
            }
            let &Event::Key {
                key,
                pressed: true,
                repeat,
                ..
            } = event
            else {
                continue;
            };
            match key {
                Key::Down | Key::Up => highlighted = step(items, popup.shown, highlighted, key),
                _ if repeat => {}
                Key::Home | Key::End => highlighted = step(items, popup.shown, highlighted, key),
                Key::Enter => response.chosen = highlighted,
                Key::Space => {
                    response.chosen = highlighted;
                    by_space = highlighted.is_some();
                }
                Key::Escape => response.dismissed = true,
                _ => {}
            }
        }
        if by_space {
            self.spend_space();
        }
        if response.dismissed && !outside {
            for modal in &mut self.modals {
                modal.escapes = modal.escapes.saturating_sub(1);
            }
        }
        let stays_open = !response.dismissed && (response.chosen.is_none() || options.keep_open);
        if stays_open {
            state.highlighted = highlighted;
            self.focus(id);
            self.draw_popup(items, &popup, highlighted);
        } else {
            state.open = false;
            state.highlighted = None;
            if self.has_focus(id) {
                self.blur();
            }
        }
        self.end_overlay();
        response
    }

    fn popup_for(&mut self, items: &[MenuItem], anchor: Rect) -> Popup {
        let system = self.text();
        let measured: Vec<_> = items
            .iter()
            .map(|item| {
                (
                    system.layout(&one_line(&item.label), TEXT_13, None),
                    item.shortcut
                        .as_deref()
                        .map(|shortcut| system.layout(&one_line(shortcut), TEXT_13, None)),
                )
            })
            .collect();
        let lead = if items.iter().any(|item| item.checked.is_some()) {
            SPACE_6
        } else {
            SPACE_3
        };
        let content = measured
            .iter()
            .map(|(label, shortcut)| {
                label.width() + shortcut.as_ref().map_or(0.0, |s| SPACE_6 + s.width())
            })
            .fold(0.0, f32::max);
        let width = (lead + content + SPACE_3)
            .max(anchor.width)
            .clamp(MENU_MIN_WIDTH, MENU_MAX_WIDTH);
        let (tops, height) = row_tops(items);
        let placed = place_popup(anchor, (width, height), window_rect(self));
        let rect = snapped(placed);
        let shown = tops.iter().take_while(|&&top| top < rect.height).count();
        Popup {
            rect,
            tops,
            shown,
            lead,
            measured,
            fit: placed.width,
        }
    }

    fn draw_popup(&mut self, items: &[MenuItem], popup: &Popup, highlighted: Option<usize>) {
        let rect = popup.rect;
        let theme = self.theme().clone();
        let p = theme.palette;
        let r_ctrl = theme.radius(theme.radii.control);
        let r_panel = theme.radius(theme.radii.panel);
        if rect.width <= 0.0 || rect.height <= 0.0 {
            self.scene().push(Command::Rect {
                rect,
                radius: r_panel,
                color: p.surface_floating,
            });
        } else {
            frosted_surface(self.scene(), rect, r_panel, &theme, false);
        }
        self.push_clip(rect);
        let (scene, system) = self.parts();
        for (index, item) in items.iter().enumerate().take(popup.shown) {
            let row = row_rect(rect, popup.tops[index]);
            let (text, muted) = if item.enabled {
                (p.text_primary, p.text_muted)
            } else {
                (p.text_disabled, p.text_disabled)
            };
            if highlighted == Some(index) {
                scene.push(Command::Rect {
                    rect: inset(row, SPACE_1, 0.0),
                    radius: r_ctrl,
                    color: p.surface_active,
                });
            }
            if item.checked == Some(true) {
                scene.push(Command::Circle {
                    center: Point::new(rect.x + SPACE_3, row.y + MENU_ROW_HEIGHT / 2.0),
                    radius: MENU_CHECK_RADIUS,
                    color: text,
                });
            }
            let y = (row.y + (MENU_ROW_HEIGHT - TEXT_13.line_height) / 2.0).round();
            let (label, shortcut) = &popup.measured[index];
            let reserve = shortcut.as_ref().map_or(0.0, |s| SPACE_6 + s.width());
            let room = (rect.width.max(popup.fit) - popup.lead - SPACE_3 - reserve).max(0.0);
            let fitted;
            let label = if label.width() > room {
                fitted = system.truncated(&one_line(&item.label), TEXT_13, room);
                &fitted
            } else {
                label
            };
            let origin = Point::new((rect.x + popup.lead).round(), y);
            system.draw(scene, label, origin, text);
            if let Some(shortcut) = shortcut {
                let x = (rect.right() - SPACE_3 - shortcut.width()).round();
                system.draw(scene, shortcut, Point::new(x, y), muted);
            }
            if item.separator_after && index + 1 < popup.shown {
                scene.push(Command::Rect {
                    rect: Rect::new(
                        rect.x + SPACE_2,
                        row.bottom() + (MENU_SEPARATOR_HEIGHT - 1.0) / 2.0,
                        (rect.width - 2.0 * SPACE_2).max(0.0),
                        1.0,
                    ),
                    radius: 0.0,
                    color: p.border_subtle,
                });
            }
        }
        self.pop_clip();
    }
}
