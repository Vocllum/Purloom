use std::ops::Range;

use purloom_gfx::{Color, Command, Point, Rect};

use super::{snapped, GLYPH_REACH};
use crate::layout::{inset, tidy};
use crate::theme::{SPACE_2, TEXT_13};
use crate::{
    CursorIcon, Event, ImeRequest, Interaction, Key, Modifiers, Preedit, TextEdit, Ui, WidgetId,
};

const CARET_WIDTH: f32 = 1.0;
const PREEDIT_LINE: f32 = 1.0;
const CLAUSE_LINE: f32 = 2.0;

/// Keep one per field across frames; `scroll_x` is how far the text is shifted left.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextField {
    pub edit: TextEdit,
    pub scroll_x: f32,
    selecting: bool,
}

impl TextField {
    pub fn new(text: &str) -> Self {
        Self {
            edit: TextEdit::new(text),
            ..Self::default()
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FieldResponse {
    /// The text changed this frame, not only the caret.
    pub changed: bool,
    pub submitted: bool,
    pub cancelled: bool,
    pub tab: bool,
    pub focused: bool,
}

fn allows_text(held: Modifiers) -> bool {
    !held.meta && (!held.control || held.alt)
}

fn scrolled(scroll: f32, caret: f32, content: f32, visible: f32) -> f32 {
    let limit = (content + CARET_WIDTH - visible).max(0.0);
    let reach = (visible - CARET_WIDTH).max(0.0);
    scroll.max(caret - reach).min(caret).clamp(0.0, limit)
}

fn whole(value: f32) -> f32 {
    value.round().clamp(-GLYPH_REACH, GLYPH_REACH)
}

impl Ui {
    pub fn text_field(&mut self, id: WidgetId, rect: Rect, field: &mut TextField) -> FieldResponse {
        let rect = tidy(rect);
        let hidden = rect.width <= 0.0 || rect.height <= 0.0;
        let touch = if hidden {
            Interaction::default()
        } else {
            self.interact(id, rect)
        };
        if touch.pressed {
            self.focus(id);
        }
        let focused = self.has_focus(id);
        let mut response = FieldResponse {
            focused,
            ..FieldResponse::default()
        };
        let inner = snapped(inset(rect, SPACE_2, 0.0));
        if !hidden {
            if !field.scroll_x.is_finite() {
                field.scroll_x = 0.0;
            }
            let origin = whole(inner.x - field.scroll_x);
            let span = self.focus_span(id);
            self.field_events(field, &mut response, &touch, rect, origin, span);
        }
        if !focused {
            field.edit.focus_lost();
        }
        field.selecting &= focused && !hidden;
        if hidden {
            return response;
        }
        if touch.hovered || touch.active {
            self.request_cursor(CursorIcon::Text);
        }
        self.paint_field(id, field, rect, inner);
        response
    }

    fn field_events(
        &mut self,
        field: &mut TextField,
        response: &mut FieldResponse,
        touch: &Interaction,
        rect: Rect,
        origin: f32,
        span: Range<usize>,
    ) {
        let earlier = self.events()[..span.start].iter();
        let mut held = earlier.fold(self.modifiers_at_frame_start(), |held, event| match event {
            Event::Key { modifiers, .. } | Event::ModifiersChanged(modifiers) => *modifiers,
            _ => held,
        });
        for index in span {
            let Some(event) = self.events().get(index).cloned() else {
                break;
            };
            let released = matches!(event, Event::PointerReleased { .. });
            match event {
                Event::PointerPressed { at, modifiers } if touch.pressed && rect.contains(at) => {
                    let byte = self.pick(&field.edit, at.x - origin);
                    field.edit.focus_lost();
                    if touch.double_clicked {
                        field.edit.select_all();
                        field.selecting = false;
                    } else {
                        field.edit.move_to(byte, modifiers.shift);
                        field.selecting = true;
                    }
                }
                Event::PointerMoved(at) | Event::PointerReleased { at } if field.selecting => {
                    let byte = self.pick(&field.edit, at.x - origin);
                    field.edit.move_to(byte, true);
                    field.selecting = !released;
                }
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    repeat,
                } => {
                    held = modifiers;
                    self.field_key(field, response, key, modifiers, repeat);
                }
                Event::Key { modifiers, .. } | Event::ModifiersChanged(modifiers) => {
                    held = modifiers;
                }
                Event::Text(text) if allows_text(held) => {
                    response.changed |= field.edit.insert(&text)
                }
                Event::Ime(ime) => response.changed |= field.edit.ime(&ime),
                Event::Focus(false) => field.edit.focus_lost(),
                _ => {}
            }
        }
        field.selecting &= touch.active;
    }

    fn field_key(
        &mut self,
        field: &mut TextField,
        response: &mut FieldResponse,
        key: Key,
        modifiers: Modifiers,
        repeat: bool,
    ) {
        if field.edit.preedit().is_some() {
            return;
        }
        let command = modifiers.primary() && !modifiers.alt;
        let plain = !modifiers.primary() && !modifiers.alt;
        let (edit, extend) = (&mut field.edit, modifiers.shift);
        match key {
            Key::Left if plain => edit.left(extend),
            Key::Right if plain => edit.right(extend),
            Key::Home if plain => edit.home(extend),
            Key::End if plain => edit.end(extend),
            Key::Backspace if plain => response.changed |= edit.backspace(),
            Key::Delete if plain => response.changed |= edit.delete(),
            Key::Enter if plain => response.submitted = true,
            Key::Escape if plain => response.cancelled = true,
            Key::Tab if plain && !extend && !repeat => response.tab = true,
            Key::A if command => edit.select_all(),
            Key::C | Key::X if command => {
                let cutting = key == Key::X;
                let copied = if cutting { edit.cut() } else { edit.copy() };
                response.changed |= cutting && copied.is_some();
                if let Some(text) = copied {
                    self.set_clipboard(text);
                }
            }
            Key::V if command => {
                if let Some(text) = self.clipboard().map(str::to_owned) {
                    response.changed |= edit.paste(&text);
                }
            }
            _ => {}
        }
    }

    fn pick(&mut self, edit: &TextEdit, x: f32) -> usize {
        let (shown, preedit) = edit.display();
        let at = self.text().layout(&shown, TEXT_13, None).index_at(x);
        at.min(preedit.start).max(at.saturating_sub(preedit.len()))
    }

    fn paint_field(&mut self, id: WidgetId, field: &mut TextField, rect: Rect, inner: Rect) {
        let focused = self.has_focus(id);
        let (shown, preedit) = field.edit.display();
        let layout = self.text().layout(&shown, TEXT_13, None);
        let cursor = match field.edit.preedit() {
            Some(open) => preedit.start + open.caret_range().map_or(preedit.len(), |c| c.end),
            None => field.edit.cursor(),
        };
        let caret = layout.caret_x(cursor);
        field.scroll_x = if focused {
            scrolled(field.scroll_x, caret, layout.width(), inner.width)
        } else {
            0.0
        };
        let left = whole(inner.x - field.scroll_x);
        let line = TEXT_13.line_height;
        let top = whole(rect.y + (rect.height - line) / 2.0);
        let fill = |from: f32, to: f32, y: f32, height: f32, color: Color| Command::Rect {
            rect: Rect::new(left + from.min(to), y, (to - from).abs(), height),
            radius: 0.0,
            color,
        };
        let theme = self.theme().clone();
        let p = theme.palette;
        let dark = theme.is_dark();
        let r_ctrl = theme.radius(theme.radii.control);
        let field_rect = snapped(rect);
        {
            let scene = self.scene();
            // Luminous focus halo (2px subtle accent_selection glow) without adding extra Outlines.
            if focused {
                scene.push(Command::Shadow {
                    rect: field_rect,
                    radius: r_ctrl,
                    blur: 5.0,
                    spread: 1.5,
                    offset: Point::new(0.0, 0.0),
                    color: p
                        .accent_selection
                        .with_alpha(if dark { 0.34 } else { 0.22 }),
                });
            }
            // Clean recessed input well with subtle top inner depth.
            let well_top = p.shell_inset.mix(p.shadow, if dark { 0.20 } else { 0.05 });
            let well_bot = if focused {
                p.surface_panel
                    .mix(p.shell_inset, if dark { 0.55 } else { 0.25 })
            } else {
                p.shell_inset
            };
            scene.push(Command::Gradient {
                rect: field_rect,
                radius: r_ctrl,
                top: well_top,
                bottom: well_bot,
            });
            if field_rect.width > r_ctrl * 2.0 + 2.0 {
                scene.push(Command::Rect {
                    rect: Rect::new(
                        field_rect.x + r_ctrl,
                        field_rect.y + 0.5,
                        field_rect.width - r_ctrl * 2.0,
                        1.0,
                    ),
                    radius: 0.0,
                    color: p.shadow.with_alpha(if dark { 0.35 } else { 0.10 }),
                });
            }
            scene.push(Command::Outline {
                rect: field_rect,
                radius: r_ctrl,
                width: 1.0,
                color: if focused {
                    p.border_focus
                } else {
                    p.border_strong
                },
            });
        }
        self.push_clip(inner);
        if let Some(range) = field.edit.selection().filter(|_| focused) {
            let (from, to) = (layout.caret_x(range.start), layout.caret_x(range.end));
            self.scene()
                .push(fill(from, to, top, line, p.field_selection));
        }
        let (scene, system) = self.parts();
        system.draw(scene, &layout, Point::new(left, top), p.text_primary);
        if !preedit.is_empty() {
            let (from, to) = (layout.caret_x(preedit.start), layout.caret_x(preedit.end));
            let y = top + line - PREEDIT_LINE;
            self.scene()
                .push(fill(from, to, y, PREEDIT_LINE, p.text_primary));
            let clause = field.edit.preedit().and_then(Preedit::caret_range);
            if let Some(clause) = clause.filter(|clause| !clause.is_empty()) {
                let from = layout.caret_x(preedit.start + clause.start);
                let to = layout.caret_x(preedit.start + clause.end);
                let y = top + line - CLAUSE_LINE;
                self.scene()
                    .push(fill(from, to, y, CLAUSE_LINE, p.text_primary));
            }
        }
        if focused {
            let x = (left + caret)
                .round()
                .min(inner.right() - CARET_WIDTH)
                .max(inner.x);
            let area = Rect::new(x, top, CARET_WIDTH, line);
            self.scene().push(Command::Rect {
                rect: area,
                radius: 0.0,
                color: p.text_primary,
            });
            self.request_ime(ImeRequest { area, field: id });
        }
        self.pop_clip();
    }
}
