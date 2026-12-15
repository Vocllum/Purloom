use purloom_gfx::{Point, Rect, SpringSpec};
use purloom_ui_core::{InputEvent, PointerButton, WidgetId};

use super::ActiveDrag;
use crate::device_dock::{self, DockLayout};
use crate::shell::{V2Workbench, ANIM_DOCK_SCROLL};

const WHEEL_PX_PER_UNIT: f32 = 1.5;
const WHEEL_LATCH_SECS: f32 = 0.3;

fn follow_spring() -> SpringSpec {
    SpringSpec::new(0.09, 1.0).with_rest_epsilons(0.5, 20.0)
}

impl V2Workbench {
    pub(super) fn set_dock_scroll(&mut self, value: f32, max: f32) {
        self.springs.remove(ANIM_DOCK_SCROLL);
        self.vm.dock_scroll_x = value.clamp(0.0, max);
    }

    pub(super) fn wheel_scrolls_dock(
        &mut self,
        id: WidgetId,
        delta: Point,
        dock: &Option<DockLayout>,
    ) -> bool {
        let Some(dock) = dock.as_ref().filter(|d| d.max_scroll_x > 0.0) else {
            return false;
        };
        if !device_dock::dock_owns_wheel(dock, id) {
            return false;
        }
        let on_the_bar =
            id == device_dock::ID_DOCK_SCROLL_AREA || id == device_dock::ID_DOCK_SCROLLBAR;
        let sideways = delta.x.abs() > delta.y.abs();
        if !(on_the_bar || sideways || self.dock_wheel_latch > 0.0) {
            return false;
        }
        let step = if sideways {
            delta.x
        } else {
            delta.y * WHEEL_PX_PER_UNIT
        };
        let from = self.vm.dock_scroll_x.clamp(0.0, dock.max_scroll_x);
        self.set_dock_scroll(from - step, dock.max_scroll_x);
        self.dock_wheel_latch = WHEEL_LATCH_SECS;
        true
    }

    pub(super) fn begin_dock_thumb_drag(&mut self, pos: Point, dock: &Option<DockLayout>) {
        let Some(dock) = dock.as_ref() else {
            return;
        };
        let Some(bar) = dock.scrollbar else {
            return;
        };
        let on_thumb = pos.x >= bar.thumb.x && pos.x <= bar.thumb.right();
        self.drag = Some(ActiveDrag::DockThumb {
            grab_dx: if on_thumb {
                pos.x - bar.thumb.x
            } else {
                bar.thumb.width * 0.5
            },
            track_x: bar.track.x,
            travel: bar.track.width - bar.thumb.width,
            max_scroll: dock.max_scroll_x,
        });
        self.move_dock_thumb(pos.x);
    }

    pub(super) fn move_dock_thumb(&mut self, x: f32) {
        if let Some(ActiveDrag::DockThumb {
            grab_dx,
            track_x,
            travel,
            max_scroll,
        }) = self.drag
        {
            let along = if travel > 0.0 {
                ((x - grab_dx - track_x) / travel).clamp(0.0, 1.0)
            } else {
                0.0
            };
            self.set_dock_scroll(along * max_scroll, max_scroll);
        }
    }

    pub(super) fn follow_dock_focus(&mut self, id: WidgetId, dock: &Option<DockLayout>) {
        let Some(dock) = dock.as_ref().filter(|d| d.max_scroll_x > 0.0) else {
            return;
        };
        let Some((card, control)) = device_dock::dock_focus_target(dock, id) else {
            return;
        };
        let target = if card.width + 2.0 * device_dock::DOCK_SCROLL_EDGE <= dock.body.width {
            card
        } else {
            control
        };
        self.reveal_in_dock(dock, target);
    }

    pub(crate) fn follow_dock_selection(&mut self, dock: &DockLayout) {
        let id = self.vm.selected_device_id;
        if id == 0 {
            self.dock_followed_device = 0;
            return;
        }
        if (id == self.dock_followed_device
            && (dock.body.width - self.dock_followed_width).abs() < 0.5)
            || self.input.captured().is_some()
            || self.dock_pan.is_some()
        {
            return;
        }
        let Some(rect) = dock
            .cards
            .iter()
            .find(|card| card.device_id == id)
            .map(|card| card.rect)
        else {
            return;
        };
        self.dock_followed_device = id;
        self.dock_followed_width = dock.body.width;
        self.reveal_in_dock(dock, rect);
    }

    fn reveal_in_dock(&mut self, dock: &DockLayout, rect: Rect) {
        let Some(to) = device_dock::dock_scroll_to_reveal(dock, rect) else {
            return;
        };
        let from = self.vm.dock_scroll_x.clamp(0.0, dock.max_scroll_x);
        if (to - from).abs() < 0.01 {
            return;
        }
        if self.springs.get(ANIM_DOCK_SCROLL).is_none() {
            self.springs.set(ANIM_DOCK_SCROLL, from);
        }
        self.dock_spring_track = self.vm.selected_track_id;
        self.springs
            .animate_to(ANIM_DOCK_SCROLL, to, follow_spring());
    }

    pub(crate) fn pan_dock_with_middle_button(
        &mut self,
        ev: InputEvent,
        dock: &Option<DockLayout>,
    ) -> bool {
        match ev {
            InputEvent::PointerDown {
                pos,
                button: PointerButton::Middle,
                ..
            } => {
                if self.input.captured().is_some() {
                    return false;
                }
                let Some(dock) = dock
                    .as_ref()
                    .filter(|d| d.max_scroll_x > 0.0 && d.body.contains(pos))
                else {
                    return false;
                };
                self.springs.remove(ANIM_DOCK_SCROLL);
                self.dock_pan = Some((pos.x, self.vm.dock_scroll_x.clamp(0.0, dock.max_scroll_x)));
                true
            }
            InputEvent::PointerMove { pos, .. } => {
                if let (Some((start_x, start_scroll)), Some(dock)) = (self.dock_pan, dock.as_ref())
                {
                    self.set_dock_scroll(start_scroll - (pos.x - start_x), dock.max_scroll_x);
                }
                false
            }
            InputEvent::PointerUp {
                button: PointerButton::Middle,
                ..
            } => self.dock_pan.take().is_some(),
            InputEvent::PointerCancel => {
                self.dock_pan = None;
                false
            }
            _ => false,
        }
    }
}
