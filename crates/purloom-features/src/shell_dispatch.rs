//! Press, drag, scroll, and key dispatch for `V2Workbench` (clicks live in `shell_clicks.rs`).

use purloom_gfx::{Point, Rect};
use purloom_ui_core::{Key, UiEvent, WidgetId, WorkspaceMsg};
use purloom_widgets::{fader_drag_value, fader_norm_to_db, knob_apply_drag, scrub_delta};

use crate::arranger::{self, ArrangerLayout};
use crate::device_dock::{self, DockLayout};
use crate::mixer;
use crate::peek::{self, PeekLayout};
use crate::shell::{V2Workbench, ID_SPLIT_BOTTOM, ID_SPLIT_LEFT, ID_SPLIT_RIGHT};
use crate::snapshot::{V2Action, ViewMode};
use crate::topbar;

#[derive(Clone, Debug)]
pub(crate) enum ActiveDrag {
    Clip {
        clip_id: u64,
        start_tick: f64,
    },
    Knob {
        device_id: u64,
        param_id: u64,
        start_val: f32,
    },
    Fader {
        track_id: u64,
        slot: Rect,
        grab_y: f32,
    },
    TrackGain {
        track_id: u64,
        slider: Rect,
    },
    Bpm {
        start_bpm: f64,
    },
    Ruler,
    Peek {
        peek_id: u64,
        start_offset: [f32; 2],
    },
    SplitLeft {
        start_w: f32,
    },
    SplitRight {
        start_w: f32,
    },
    SplitBottom {
        start_h: f32,
    },
}

impl V2Workbench {
    pub(crate) fn dispatch_ui_events(
        &mut self,
        events: &[UiEvent],
        arr_l: &Option<ArrangerLayout>,
        dock_l: &Option<DockLayout>,
        peek_ls: &[PeekLayout],
        actions: &mut Vec<V2Action>,
    ) {
        for &ev in events {
            match ev {
                UiEvent::Escape => {
                    if self.vm.color_picker_open {
                        self.vm.color_picker_open = false;
                    } else if let Some(oid) = self.overlays.escape() {
                        self.workspace.update(WorkspaceMsg::ClosePeek(oid.0));
                    } else {
                        self.workspace.update(WorkspaceMsg::Escape);
                    }
                }
                UiEvent::Key { key, .. } => match key {
                    Key::Space => {
                        self.vm.playing = !self.vm.playing;
                        actions.push(V2Action::TogglePlay);
                    }
                    Key::Char('1') => self.switch_mode(ViewMode::Arrange, actions),
                    Key::Char('2') => self.switch_mode(ViewMode::Mix, actions),
                    Key::Char('3') => self.switch_mode(ViewMode::Edit, actions),
                    Key::Char('4') => self.switch_mode(ViewMode::Comp, actions),
                    Key::Char('t') | Key::Char('T') => {
                        if self.workspace.update(WorkspaceMsg::CycleTheme) {
                            self.theme_epoch = self.theme_epoch.wrapping_add(1);
                            actions.push(V2Action::SetTheme(self.workspace.theme));
                        }
                    }
                    _ => {}
                },
                UiEvent::Click {
                    id, click_count, ..
                } => {
                    self.handle_click(id, click_count, peek_ls, actions);
                }
                UiEvent::Press { id, pos, .. } => {
                    self.handle_press(id, pos, arr_l, dock_l, peek_ls, actions);
                }
                UiEvent::DragMove { pos, total, .. } => {
                    self.handle_drag_move(pos, total, arr_l, actions);
                }
                UiEvent::DragEnd { .. } | UiEvent::Cancel(_) => self.drag = None,
                UiEvent::Scroll { id, delta, .. } if id == arranger::ID_TIMELINE => {
                    if delta.y > 0.0 && self.vm.visible_bars > 8 {
                        self.vm.visible_bars -= 2;
                    } else if delta.y < 0.0 && self.vm.visible_bars < 48 {
                        self.vm.visible_bars += 2;
                    }
                }
                _ => {}
            }
        }
    }

    fn handle_press(
        &mut self,
        id: WidgetId,
        pos: Point,
        arr_l: &Option<ArrangerLayout>,
        dock_l: &Option<DockLayout>,
        peek_ls: &[PeekLayout],
        actions: &mut Vec<V2Action>,
    ) {
        if id == topbar::ID_BPM_FIELD {
            self.drag = Some(ActiveDrag::Bpm {
                start_bpm: self.vm.bpm,
            });
            return;
        }
        if id == arranger::ID_RULER {
            if let Some(al) = arr_l {
                let tick = al.viewport.x_to_tick(pos.x).max(0.0);
                self.vm.playhead_tick = tick;
                actions.push(V2Action::SetPlayheadTick(tick));
            }
            self.drag = Some(ActiveDrag::Ruler);
            return;
        }
        if id == ID_SPLIT_LEFT {
            self.drag = Some(ActiveDrag::SplitLeft {
                start_w: self.workspace.left_width,
            });
            return;
        }
        if id == ID_SPLIT_RIGHT {
            self.drag = Some(ActiveDrag::SplitRight {
                start_w: self.workspace.right_width,
            });
            return;
        }
        if id == ID_SPLIT_BOTTOM {
            self.drag = Some(ActiveDrag::SplitBottom {
                start_h: self.workspace.bottom_height,
            });
            return;
        }
        for pl in peek_ls {
            if id == peek::ID_PEEK_HEADER_BASE.child(pl.id) {
                if let Some(p) = self.workspace.peeks.iter().find(|p| p.id == pl.id) {
                    self.drag = Some(ActiveDrag::Peek {
                        peek_id: pl.id,
                        start_offset: p.offset,
                    });
                }
                return;
            }
        }
        for clip in &self.vm.clips {
            if id == arranger::ID_CLIP_BASE.child(clip.id) {
                self.drag = Some(ActiveDrag::Clip {
                    clip_id: clip.id,
                    start_tick: clip.start_tick,
                });
                return;
            }
        }
        for dev in &self.vm.devices {
            for p in &dev.params {
                if id == device_dock::ID_DEV_PARAM_BASE.child(p.id)
                    || id == peek::ID_PEEK_KNOB_BASE.child(p.id)
                {
                    self.drag = Some(ActiveDrag::Knob {
                        device_id: dev.id,
                        param_id: p.id,
                        start_val: p.value,
                    });
                    return;
                }
            }
        }
        if let Some(al) = arr_l {
            for row in &al.rows {
                if id == arranger::ID_GAIN_BASE.child(row.track_id) {
                    if let Some(sr) = row.gain_slider {
                        self.drag = Some(ActiveDrag::TrackGain {
                            track_id: row.track_id,
                            slider: sr,
                        });
                        return;
                    }
                }
            }
        }
        if let Some(mx) = dock_l.as_ref().and_then(|d| d.mixer.as_ref()) {
            for st in &mx.strips {
                if id == mixer::ID_MIX_FADER_BASE.child(st.track_id) {
                    self.drag = Some(ActiveDrag::Fader {
                        track_id: st.track_id,
                        slot: st.fader_rect,
                        grab_y: 5.0,
                    });
                    return;
                }
            }
        }
    }

    fn handle_drag_move(
        &mut self,
        pos: Point,
        total: Point,
        arr_l: &Option<ArrangerLayout>,
        actions: &mut Vec<V2Action>,
    ) {
        let fine = self.input.mods.shift;
        match self.drag.clone() {
            Some(ActiveDrag::Bpm { start_bpm }) => {
                let next =
                    (start_bpm + f64::from(scrub_delta(total.y, 1.0, fine))).clamp(40.0, 260.0);
                self.vm.bpm = next;
                actions.push(V2Action::SetBpm(next));
            }
            Some(ActiveDrag::Ruler) => {
                if let Some(al) = arr_l {
                    let tick = al.viewport.x_to_tick(pos.x).max(0.0);
                    self.vm.playhead_tick = tick;
                    actions.push(V2Action::SetPlayheadTick(tick));
                }
            }
            Some(ActiveDrag::Clip {
                clip_id,
                start_tick,
            }) => {
                if let Some(al) = arr_l {
                    let next = (start_tick + f64::from(total.x) / al.viewport.px_per_tick).max(0.0);
                    if let Some(c) = self.vm.clips.iter_mut().find(|c| c.id == clip_id) {
                        c.start_tick = next;
                    }
                    actions.push(V2Action::MoveClip {
                        clip_id,
                        start_tick: next,
                    });
                }
            }
            Some(ActiveDrag::Knob {
                device_id,
                param_id,
                start_val,
            }) => {
                let next = knob_apply_drag(start_val, total.y, fine);
                if let Some(dev) = self.vm.devices.iter_mut().find(|d| d.id == device_id) {
                    if let Some(p) = dev.params.iter_mut().find(|p| p.id == param_id) {
                        p.value = next;
                        p.readout = format!("{:.0}%", next * 100.0);
                        self.workspace.hover_hint =
                            Some(format!("{} › {}  {}", dev.name, p.name, p.readout));
                    }
                }
                actions.push(V2Action::SetDeviceParam {
                    device_id,
                    param_id,
                    value: next,
                });
            }
            Some(ActiveDrag::Fader {
                track_id,
                slot,
                grab_y,
            }) => {
                let db = fader_norm_to_db(fader_drag_value(slot, pos.y, grab_y, 10.0));
                if let Some(t) = self.vm.tracks.iter_mut().find(|t| t.id == track_id) {
                    t.gain_db = db;
                    self.workspace.hover_hint = Some(format!("{} › Fader  {:.1} dB", t.name, db));
                }
                actions.push(V2Action::SetTrackGainDb { track_id, db });
            }
            Some(ActiveDrag::TrackGain { track_id, slider }) => {
                let db =
                    fader_norm_to_db(((pos.x - slider.x) / slider.width.max(1.0)).clamp(0.0, 1.0));
                if let Some(t) = self.vm.tracks.iter_mut().find(|t| t.id == track_id) {
                    t.gain_db = db;
                }
                actions.push(V2Action::SetTrackGainDb { track_id, db });
            }
            Some(ActiveDrag::Peek {
                peek_id,
                start_offset,
            }) => {
                self.workspace.update(WorkspaceMsg::MovePeek(
                    peek_id,
                    [start_offset[0] + total.x, start_offset[1] + total.y],
                ));
            }
            Some(ActiveDrag::SplitLeft { start_w }) => {
                self.workspace
                    .update(WorkspaceMsg::ResizeLeft(start_w + total.x));
            }
            Some(ActiveDrag::SplitRight { start_w }) => {
                self.workspace
                    .update(WorkspaceMsg::ResizeRight(start_w - total.x));
            }
            Some(ActiveDrag::SplitBottom { start_h }) => {
                self.workspace
                    .update(WorkspaceMsg::ResizeBottom(start_h - total.y));
            }
            None => {}
        }
    }
}
