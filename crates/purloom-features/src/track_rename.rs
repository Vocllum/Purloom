use purloom_gfx::{Command, Rect};
use purloom_ui_core::{radius, type_scale, InputEvent, Key, TextAlign};
use purloom_widgets::{draw_well, PaintCtx};

use super::{arranger, V2Action, V2Workbench};

pub(super) struct TrackRename {
    id: u64,
    text: String,
    cursor: usize,
    all: bool,
}

impl TrackRename {
    pub(super) fn new(id: u64, name: &str) -> Self {
        Self {
            id,
            text: name.to_owned(),
            cursor: name.len(),
            all: true,
        }
    }

    fn clear_selection(&mut self) {
        if self.all {
            self.text.clear();
            self.cursor = 0;
            self.all = false;
        }
    }

    fn previous(&self) -> usize {
        self.text[..self.cursor]
            .char_indices()
            .next_back()
            .map_or(0, |(at, _)| at)
    }

    fn next(&self) -> usize {
        self.cursor
            + self.text[self.cursor..]
                .chars()
                .next()
                .map_or(0, char::len_utf8)
    }

    pub(super) fn rect(&self, layout: &arranger::ArrangerLayout) -> Option<Rect> {
        let row = layout
            .rows
            .iter()
            .find(|row| !row.is_auto_lane && row.track_id == self.id)?;
        let left = row.fold_btn.map_or(row.header.x + 8.0, |r| r.right() + 2.0);
        let right = row
            .gain_slider
            .or(row.auto_btn)
            .or(row.mute_btn)
            .map_or(row.header.right(), |r| r.x)
            - 4.0;
        let h = (row.header.height - 4.0).clamp(0.0, 24.0);
        let rect = Rect::new(left, row.header.y + 2.0, (right - left).max(0.0), h)
            .intersect(layout.body_rect);
        (rect.width >= 12.0 && rect.height >= 14.0).then_some(rect)
    }

    pub(super) fn paint(&self, ctx: &mut PaintCtx<'_>, rect: Rect) {
        let pal = ctx.palette;
        let r = radius::CONTROL;
        draw_well(rect, r, Some(pal.well), pal, ctx.cmds);
        ctx.cmds.push(Command::Outline {
            rect,
            radius: r,
            width: 1.5,
            color: pal.select,
        });
        let inner = rect.inflate_xy(-4.0, -1.0);
        let style = type_scale::LABEL_13.with_weight(600);
        let width = ctx.text.measure(&self.text, &style).0;
        let caret = ctx.text.measure(&self.text[..self.cursor], &style).0;
        let offset = if self.all {
            0.0
        } else {
            (caret - inner.width + 2.0).max(0.0)
        };
        ctx.cmds.push(Command::PushClip(inner));
        if self.all {
            ctx.cmds.push(Command::Rect {
                rect: Rect::new(inner.x, inner.y, width, inner.height),
                radius: 2.0,
                color: pal.select.with_alpha(0.24),
            });
        } else {
            ctx.cmds.push(Command::Rect {
                rect: Rect::new(
                    inner.x + caret - offset,
                    inner.y + 2.0,
                    1.5,
                    inner.height - 4.0,
                ),
                radius: 0.5,
                color: pal.select,
            });
        }
        let line = Rect::new(
            inner.x - offset,
            inner.y,
            width.max(inner.width) + 2.0,
            inner.height,
        );
        ctx.text.draw_label(
            &self.text,
            &style,
            line,
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
        ctx.cmds.push(Command::PopClip);
    }
}

impl V2Workbench {
    pub fn editing_track_name(&self) -> bool {
        self.track_rename.is_some()
    }

    pub(super) fn handle_track_rename(
        &mut self,
        ev: InputEvent,
        layout: Option<&arranger::ArrangerLayout>,
        actions: &mut Vec<V2Action>,
    ) -> bool {
        let Some(edit) = &mut self.track_rename else {
            return false;
        };
        let Some(rect) = layout.and_then(|l| edit.rect(l)) else {
            self.track_rename = None;
            return false;
        };
        match ev {
            InputEvent::Key {
                key: Key::Escape, ..
            } => self.track_rename = None,
            InputEvent::PointerDown { pos, .. } if rect.contains(pos) => return true,
            InputEvent::Key {
                key: Key::Enter | Key::Tab,
                ..
            }
            | InputEvent::PointerDown { .. } => {
                let name = edit.text.trim();
                if !name.is_empty()
                    && self
                        .vm
                        .tracks
                        .iter()
                        .any(|t| t.id == edit.id && t.name != name)
                {
                    actions.push(V2Action::RenameTrack {
                        track_id: edit.id,
                        name: name.to_owned(),
                    });
                }
                self.track_rename = None;
                return matches!(ev, InputEvent::Key { .. });
            }
            InputEvent::Key { key, mods } => match key {
                Key::Char('a' | 'A' | '\u{1}') if mods.ctrl || mods.meta => edit.all = true,
                Key::Left | Key::Right => {
                    edit.cursor = match (edit.all, key) {
                        (true, Key::Left) => 0,
                        (true, _) => edit.text.len(),
                        (_, Key::Left) => edit.previous(),
                        _ => edit.next(),
                    };
                    edit.all = false;
                }
                Key::Delete => {
                    edit.clear_selection();
                    let at = edit.previous();
                    edit.text.drain(at..edit.cursor);
                    edit.cursor = at;
                }
                Key::Space | Key::Char(_) if !mods.ctrl && !mods.meta => {
                    let c = if let Key::Char(c) = key { c } else { ' ' };
                    if !c.is_control() {
                        edit.clear_selection();
                        edit.text.insert(edit.cursor, c);
                        edit.cursor += c.len_utf8();
                    }
                }
                _ => {}
            },
            InputEvent::Wheel { .. } => return true,
            _ => return false,
        }
        true
    }
}
