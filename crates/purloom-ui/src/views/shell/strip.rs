use purloom_gfx::{Command, Point, Rect};

use crate::layout::{inset, split_bottom, split_right, tidy};
use crate::paint::tactile_pill;
use crate::theme::{
    ControlCraft, HOVER_SECONDS, PRESS_SECONDS, RADIUS_CONTROL, RADIUS_PILL, SPACE_3, SPACE_4,
    TEXT_10, TEXT_12,
};
use crate::{Align, Button, Icon, MenuItem, MenuState, Ui, WidgetId};

const STRIP: WidgetId = WidgetId::new("shell.strip");
const BAR: WidgetId = STRIP.child(0);
const MENU: WidgetId = STRIP.child(1);
const PINS: WidgetId = STRIP.child(2);
const MORE: WidgetId = STRIP.child(3);
const OVERFLOW: WidgetId = STRIP.child(4);
const DIRTY_RADIUS: f32 = 3.5;
const NAME_SHARE: f32 = 0.4;
const NAME_RESERVE: f32 = 96.0;
const NAME_MIN: f32 = 24.0;
const MORE_HINT: &str = "More commands";
const PIN_SIZE: f32 = 24.0;
const PIN_GAP: f32 = 4.0;
const PIN_TOP: f32 = 3.0;
const HOVER_CHANNEL: u8 = 0;
const PRESS_CHANNEL: u8 = 1;

#[derive(Clone, Debug, PartialEq)]
pub struct MenuTitle {
    pub label: String,
    pub items: Vec<MenuItem>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PinGlyph<'a> {
    Icon(Icon),
    Text(&'a str),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PinButton<'a> {
    pub label: &'a str,
    pub shortcut: Option<&'a str>,
    pub glyph: PinGlyph<'a>,
    pub enabled: bool,
    pub on: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StripView<'a> {
    pub menus: &'a [MenuTitle],
    pub project: &'a str,
    pub dirty: bool,
    pub pins: &'a [PinButton<'a>],
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StripState {
    pub open: Option<usize>,
    pub menu: MenuState,
    pub overflow: MenuState,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PinAction {
    Run(usize),
    Menu { index: usize, anchor: Rect },
    Overflow(usize),
}

struct PinHit {
    hovered: bool,
    clicked: bool,
    menu: bool,
}

pub fn pin_capacity(
    strip_width: f32,
    titles_right: f32,
    project_open: bool,
    total: usize,
) -> usize {
    if total == 0 {
        return 0;
    }
    let name = if project_open {
        NAME_RESERVE + SPACE_3
    } else {
        0.0
    };
    let room = strip_width - titles_right - SPACE_3 - name - SPACE_3;
    let fits = ((room + PIN_GAP) / (PIN_SIZE + PIN_GAP)).floor().max(0.0) as usize;
    if total <= fits {
        total
    } else {
        fits.max(1) - 1
    }
}

impl Ui {
    pub fn menu_strip(
        &mut self,
        rect: Rect,
        view: &StripView,
        state: &mut StripState,
    ) -> (Option<(usize, usize)>, Vec<PinAction>) {
        let rect = tidy(rect);
        let (edge, _) = split_bottom(rect, 1.0);
        let theme = self.theme().clone();
        let p = theme.palette;
        let dark = theme.is_dark();
        let strip_fill = if dark {
            p.surface_panel.with_alpha(0.88)
        } else {
            p.surface_panel
        };
        let scene = self.scene();
        scene.push(Command::Rect {
            rect,
            radius: 0.0,
            color: strip_fill,
        });
        scene.push(Command::Rect {
            rect: edge,
            radius: 0.0,
            color: p.border_subtle.with_alpha(if dark { 0.42 } else { 0.65 }),
        });
        let titles: Vec<&str> = view.menus.iter().map(|menu| menu.label.as_str()).collect();
        let anchor = self.menu_bar(BAR, rect, &titles, &mut state.open);
        let (mut pins, shown) = if view.pins.is_empty() {
            if !view.project.is_empty() {
                let (share, _) = split_right(rect, (rect.width * NAME_SHARE).floor());
                let area = inset(share, SPACE_4, 0.0);
                self.project_name(area, area.x, view.project, view.dirty);
            }
            (Vec::new(), 0)
        } else {
            self.pin_strip(rect, view, &titles, state)
        };
        let chosen = self.title_menu(view, state, anchor);
        pins.extend(self.overflow_menu(view, state, shown));
        (chosen, pins)
    }

    fn title_menu(
        &mut self,
        view: &StripView,
        state: &mut StripState,
        anchor: Rect,
    ) -> Option<(usize, usize)> {
        let Some(index) = state.open.filter(|&index| index < view.menus.len()) else {
            state.open = None;
            state.menu.open = false;
            self.menu(MENU, &[], &mut state.menu);
            return None;
        };
        state.menu.open = true;
        state.menu.anchor = anchor;
        let response = self.menu(MENU, &view.menus[index].items, &mut state.menu);
        if response.chosen.is_some() || response.dismissed {
            state.open = None;
        }
        response.chosen.map(|item| (index, item))
    }

    fn pin_strip(
        &mut self,
        rect: Rect,
        view: &StripView,
        titles: &[&str],
        state: &mut StripState,
    ) -> (Vec<PinAction>, usize) {
        let titles_right = self
            .menu_cells(rect, titles)
            .last()
            .map_or(rect.x, |cell| cell.right());
        let total = view.pins.len();
        let project_open = !view.project.is_empty();
        let shown = pin_capacity(rect.width, titles_right - rect.x, project_open, total);
        let cells = shown + usize::from(shown < total);
        let width = (PIN_SIZE + PIN_GAP) * cells as f32 - PIN_GAP;
        let left = (rect.right() - SPACE_3 - width).floor();
        let top = (rect.y + PIN_TOP).floor();
        let cell = |index: usize| {
            Rect::new(
                left + (PIN_SIZE + PIN_GAP) * index as f32,
                top,
                PIN_SIZE,
                PIN_SIZE,
            )
        };
        let mut actions = Vec::new();
        let mut hint = None;
        self.push_clip(rect);
        for (index, pin) in view.pins.iter().enumerate().take(shown) {
            let at = cell(index);
            let hit = self.pin_button(PINS.child(index as u64), at, pin);
            if hit.hovered {
                hint = Some(match pin.shortcut {
                    Some(keys) => format!("{}  {}", pin.label, keys),
                    None => pin.label.to_owned(),
                });
            }
            if hit.clicked {
                actions.push(PinAction::Run(index));
            }
            if hit.menu {
                actions.push(PinAction::Menu { index, anchor: at });
            }
        }
        if shown < total {
            let at = cell(shown);
            let more = self.icon_toggle(MORE, at, Icon::More, state.overflow.open);
            if more.clicked {
                state.overflow.open = !state.overflow.open;
            }
            if more.hovered {
                hint = Some(MORE_HINT.to_owned());
            }
            state.overflow.anchor = at;
        }
        self.pop_clip();
        let name_left = titles_right + SPACE_3;
        let name_right = left - SPACE_3;
        let name_width = (rect.width * NAME_SHARE)
            .floor()
            .min(name_right - name_left)
            .max(0.0);
        if name_width >= NAME_MIN {
            let block = Rect::new(name_right - name_width, rect.y, name_width, rect.height);
            if let Some(hint) = hint {
                let ink = self.theme().palette.text_secondary;
                self.label(block, &hint, TEXT_12.medium(), ink, Align::End);
            } else if project_open {
                let dot = if view.dirty { SPACE_3 } else { 0.0 };
                let text = Rect::new(block.x + dot, block.y, block.width - dot, block.height);
                self.project_name(text, block.x, view.project, view.dirty);
            }
        }
        (actions, shown)
    }

    fn overflow_menu(
        &mut self,
        view: &StripView,
        state: &mut StripState,
        shown: usize,
    ) -> Option<PinAction> {
        let hidden = view.pins.get(shown..).unwrap_or_default();
        if hidden.is_empty() {
            state.overflow.open = false;
        }
        let items: Vec<MenuItem> = if state.overflow.open {
            hidden
                .iter()
                .map(|pin| MenuItem {
                    label: pin.label.to_owned(),
                    shortcut: pin.shortcut.map(str::to_owned),
                    enabled: pin.enabled,
                    checked: pin.on,
                    separator_after: false,
                })
                .collect()
        } else {
            Vec::new()
        };
        let response = self.menu(OVERFLOW, &items, &mut state.overflow);
        response.chosen.map(|row| PinAction::Overflow(shown + row))
    }

    fn pin_button(&mut self, id: WidgetId, rect: Rect, pin: &PinButton) -> PinHit {
        let on = pin.on == Some(true);
        let clicked = match (pin.glyph, pin.enabled) {
            (PinGlyph::Icon(icon), true) => self.icon_toggle(id, rect, icon, on).clicked,
            (PinGlyph::Icon(icon), false) => {
                self.icon_disabled(rect, icon);
                false
            }
            (PinGlyph::Text(text), true) => self.text_pin(id, rect, text, on),
            (PinGlyph::Text(text), false) => {
                self.text_pin_disabled(rect, text);
                false
            }
        };
        let secondary = self.interact_button(id, rect, Button::Secondary);
        PinHit {
            hovered: secondary.hovered,
            clicked,
            menu: secondary.clicked,
        }
    }

    fn text_pin(&mut self, id: WidgetId, rect: Rect, text: &str, on: bool) -> bool {
        let hit = self.interact(id, rect);
        let target = |reached: bool| if reached { 1.0 } else { 0.0 };
        let hover = self.ease(id, HOVER_CHANNEL, target(hit.hovered), HOVER_SECONDS);
        let press = self.ease(id, PRESS_CHANNEL, target(hit.active), PRESS_SECONDS);
        let theme = self.theme().clone();
        let p = theme.palette;
        let r_ctrl = theme.radius(theme.radii.control);
        let ink = if on {
            match theme.craft {
                ControlCraft::ArchitecturalPaper | ControlCraft::OrganicBotanical => {
                    p.text_on_primary
                }
                ControlCraft::SeaGlass => p.accent_primary,
                ControlCraft::MoonlitGlass | ControlCraft::AnodizedAluminum => p.text_primary,
            }
        } else {
            p.text_primary
        };
        tactile_pill(self.scene(), rect, r_ctrl, on, hover, &theme);
        let face = Rect::new(rect.x, rect.y + press.round(), rect.width, rect.height);
        self.label(
            inset(face, 2.0, 0.0),
            text,
            TEXT_10.medium(),
            ink,
            Align::Center,
        );
        hit.clicked
    }

    fn text_pin_disabled(&mut self, rect: Rect, text: &str) {
        let p = self.theme().palette;
        let scene = self.scene();
        scene.push(Command::Rect {
            rect,
            radius: RADIUS_CONTROL,
            color: p.surface_panel,
        });
        scene.push(Command::Outline {
            rect,
            radius: RADIUS_CONTROL,
            width: 1.0,
            color: p.border_subtle.with_alpha(0.65),
        });
        self.label(
            inset(rect, 2.0, 0.0),
            text,
            TEXT_10.medium(),
            p.text_disabled,
            Align::Center,
        );
    }

    fn project_name(&mut self, area: Rect, dot_floor: f32, project: &str, dirty: bool) {
        let theme = self.theme().clone();
        let p = theme.palette;
        let dark = theme.is_dark();
        let style = TEXT_12.medium();
        let width = self.text().truncated(project, style, area.width).width();
        if width > 0.0 && area.width >= 20.0 {
            let dot_x = (area.right() - width - SPACE_3 + DIRTY_RADIUS).max(dot_floor);
            let pill_left = if dirty {
                (dot_x - DIRTY_RADIUS - 6.0).max(dot_floor - 4.0)
            } else {
                (area.right() - width - 8.0).max(area.x)
            };
            let pill_right = (area.right() + 8.0).min(area.right() + SPACE_3 * 0.5);
            let pill_h = 20.0_f32.min((area.height - 6.0).max(0.0));
            if pill_right > pill_left + 8.0 && pill_h >= 12.0 {
                let pill_rect = Rect::new(
                    pill_left.floor(),
                    (area.center().y - pill_h * 0.5).round(),
                    (pill_right - pill_left).ceil(),
                    pill_h,
                );
                self.scene().push(Command::Rect {
                    rect: pill_rect,
                    radius: RADIUS_PILL,
                    color: p.surface_hover.with_alpha(if dark { 0.52 } else { 0.58 }),
                });
                self.scene().push(Command::Outline {
                    rect: pill_rect,
                    radius: RADIUS_PILL,
                    width: 1.0,
                    color: p.border_subtle.with_alpha(if dark { 0.40 } else { 0.55 }),
                });
            }
        }
        self.label(area, project, style, p.text_secondary, Align::End);
        if dirty {
            let x = area.right() - width - SPACE_3 + DIRTY_RADIUS;
            self.scene().push(Command::Circle {
                center: Point::new(x.max(dot_floor), area.center().y),
                radius: DIRTY_RADIUS,
                color: p.accent_playhead,
            });
        }
    }
}
