//! Press, drag, scroll, hover-hint, and key dispatch for `V2Workbench`
//! (clicks live in `shell_clicks`).

mod audio_edge;
mod browser_keys;
mod dock_scroll;
mod drag;
mod hints;
mod keys_scroll;
mod press;
mod revert;

pub(super) use drag::ClipDragSession;
pub(crate) use drag::{format_param_readout, snap_ticks_from_label};

use purloom_gfx::Rect;
use purloom_ui_core::{UiEvent, WorkspaceMsg};

use crate::arranger::ArrangerLayout;
use crate::comping::CompLayout;
use crate::device_dock::DockLayout;
use crate::peek::PeekLayout;
use crate::piano_roll::{NoteDrawPreview, PianoRollLayout};
use crate::shell::{ActivePopover, V2Workbench};
use crate::sidebar::{self, SidebarHits};
use crate::snapshot::{AutoPointVm, ControlPhase, ExprLaneKind, V2Action};

pub(super) const MIXER_FADER_CAP_H: f32 = 10.0;
pub(super) const FINE_SLIDER_MUL: f32 = 0.1;

#[derive(Clone, Debug)]
pub(crate) enum ActiveDrag {
    Clip {
        clip_id: u64,
        start_tick: f64,
        cur_tick: f64,
        duplicate: bool,
        drop_track: Option<u64>,
        clip_rect: Rect,
    },
    ClipDraw {
        track_id: u64,
        start_tick: f64,
        cur_len_ticks: f64,
        lane_rect: Rect,
    },
    RangeSelect {
        track_id: u64,
        anchor_tick: f64,
        prev_range: Option<(u64, f64, f64)>,
    },
    TimelinePan {
        start_origin_tick: f64,
        start_scroll_y: f32,
    },
    MinimapScrub {
        start_tick: f64,
        start_origin_tick: f64,
    },
    AutoPoint {
        track_id: u64,
        plot: crate::automation_curve::AutomationPlot,
        start_points: Vec<AutoPointVm>,
        cur_tick: f64,
        cur_val: f32,
    },
    AutoHandle(crate::automation_curve::AutomationHandle),
    PrAutoPoint {
        clip_id: u64,
        plot: crate::automation_curve::AutomationPlot,
        start_points: Vec<AutoPointVm>,
        cur_tick: f64,
        cur_val: f32,
    },
    Knob {
        device_id: u64,
        param_id: u64,
        param_key: String,
        start_val: f32,
        cur_val: f32,
        start_readout: String,
    },
    KnobMod {
        device_id: u64,
        param_id: u64,
        param_key: String,
        knob_rect: Rect,
        start_mod: Option<f32>,
        cur_mod: f32,
    },
    EqBand {
        device_id: u64,
    },
    Fader {
        track_id: u64,
        slot: Rect,
        grab_y: f32,
        start_db: f32,
        cur_norm: f32,
        cur_db: f32,
    },
    TrackGain {
        track_id: u64,
        slider: Rect,
        grab_x: f32,
        start_db: f32,
        cur_norm: f32,
        cur_db: f32,
    },
    TrackPan {
        track_id: u64,
        start_pan: f32,
        cur_pan: f32,
    },
    SendKnob {
        track_id: u64,
        send_idx: usize,
        send_id: u64,
        start_norm: f32,
        start_db: f32,
        cur_norm: f32,
        cur_db: f32,
    },
    Bpm {
        start_bpm: f64,
        cur_bpm: f64,
    },
    Groove {
        start_pct: u32,
        cur_pct_f: f32,
        cur_pct: u32,
    },
    PlayheadScrub {
        start_tick: f64,
        cur_tick: f64,
    },
    Ruler {
        start_tick: f64,
    },
    CompRuler {
        start_tick: f64,
        is_zoom: bool,
    },
    ClipGain {
        clip_id: u64,
        is_comp: bool,
        start_db: f32,
        cur_db: f32,
    },
    ClipTranspose {
        clip_id: u64,
        start_st: i32,
        cur_st_f: f32,
        cur_st: i32,
    },
    ClipFade {
        clip_id: u64,
        is_fade_in: bool,
        is_comp: bool,
        start_ticks: f64,
        start_ms: f32,
        cur_ticks: f64,
        cur_ms: f32,
    },
    CompXfade {
        start_ms: f32,
        cur_ms: f32,
    },
    CompSwipe {
        track_id: u64,
        lane_index: usize,
        lane_rect: Rect,
        start_x: f32,
        cur_x: f32,
    },
    NoteDraw {
        clip_id: u64,
        start_tick: i64,
        key: u8,
        cur_len_ticks: i64,
    },
    NoteEdit {
        clip_id: u64,
        note_id: u64,
        orig_start_tick: i64,
        orig_len_ticks: i64,
        orig_key: u8,
        cur_start_tick: i64,
        cur_len_ticks: i64,
        cur_key: u8,
        resize_right: bool,
    },
    NoteExpr {
        clip_id: u64,
        note_id: u64,
        lane: ExprLaneKind,
        plot: Rect,
        point_idx: Option<usize>,
        orig_vel: u8,
        cur_vel: u8,
        orig_val: f32,
        cur_val: f32,
        orig_mpe_curve: Vec<(f32, f32)>,
    },
    BrowserItem {
        item_id: u64,
        name: String,
    },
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
    DockThumb {
        grab_dx: f32,
        track_x: f32,
        travel: f32,
        max_scroll: f32,
    },
}

impl V2Workbench {
    pub(crate) fn active_note_draw_preview(&self) -> Option<NoteDrawPreview> {
        match &self.drag {
            Some(ActiveDrag::NoteDraw {
                start_tick,
                key,
                cur_len_ticks,
                ..
            }) if self.drag_active => Some(NoteDrawPreview {
                start_tick: *start_tick,
                length_ticks: *cur_len_ticks,
                key: *key,
            }),
            _ => None,
        }
    }

    pub fn has_pointer_capture(&self) -> bool {
        self.input.captured().is_some() || self.dock_pan.is_some()
    }

    pub fn release_automation_drag(&mut self) {
        if !matches!(
            self.drag,
            Some(
                ActiveDrag::Fader { .. }
                    | ActiveDrag::TrackGain { .. }
                    | ActiveDrag::TrackPan { .. }
                    | ActiveDrag::Knob { .. }
                    | ActiveDrag::EqBand { .. }
            )
        ) {
            return;
        }
        self.input.release_capture();
        self.drag = None;
        self.clip_gesture = None;
        self.eq_interactive.dragging = None;
        self.drag_active = false;
        self.workspace.hover_hint = None;
        self.release_press_spring();
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn dispatch_ui_events(
        &mut self,
        events: &[UiEvent],
        inspector: Option<&crate::inspector::InspectorHits>,
        arr_l: &Option<ArrangerLayout>,
        pr_l: &Option<PianoRollLayout>,
        comp_l: &Option<CompLayout>,
        dock_l: &Option<DockLayout>,
        side_l: &Option<SidebarHits>,
        peek_ls: &[PeekLayout],
        actions: &mut Vec<V2Action>,
    ) {
        let mut browser_focus = None;
        for &ev in events {
            if !matches!(ev, UiEvent::Key { .. }) {
                browser_focus = None;
            }
            match ev {
                UiEvent::HoverEnter(id) => {
                    self.handle_hover_enter(id);
                }
                UiEvent::HoverLeave(_) => {
                    self.handle_hover_leave();
                }
                UiEvent::Escape => {
                    if let Some(edit) = self.inline_edit.take() {
                        self.restore_numeric_focus(&edit);
                    } else if self.context_menu.is_some() {
                        self.context_menu = None;
                    } else if self.popover != ActivePopover::None {
                        self.popover = ActivePopover::None;
                    } else if self.vm.color_picker_open {
                        self.vm.color_picker_open = false;
                    } else if self.command_bar_open {
                        self.close_command_bar();
                    } else if matches!(
                        self.input.focus(),
                        Some(sidebar::ID_SEARCH | sidebar::ID_ASSISTANT_INPUT)
                    ) {
                        let mut dummy = Vec::new();
                        self.input.set_focus(None, &mut dummy);
                    } else if let Some(oid) = self.overlays.escape() {
                        self.workspace.update(WorkspaceMsg::ClosePeek(oid.0));
                    } else {
                        self.workspace.update(WorkspaceMsg::Escape);
                    }
                }
                UiEvent::Key { focus, key, mods } => {
                    let focus = browser_focus.take().or(focus);
                    if let (Some(layout), Some(wid)) = (side_l, focus) {
                        if self.handle_browser_key(layout, wid, key, mods, actions) {
                            browser_focus = self.input.focus();
                            continue;
                        }
                    }
                    self.handle_key_event(focus, key, mods, actions);
                }
                UiEvent::Click {
                    id,
                    button,
                    click_count,
                } => {
                    self.release_press_spring();
                    self.handle_click(
                        id,
                        button,
                        click_count,
                        arr_l,
                        pr_l,
                        comp_l,
                        dock_l,
                        peek_ls,
                        actions,
                    );
                    self.drag = None;
                    self.clip_gesture = None;
                    self.drag_active = false;
                }
                UiEvent::Press {
                    id,
                    pos,
                    button,
                    mods,
                    ..
                } => {
                    self.last_press_pos = Some(pos);
                    self.drag = None;
                    self.clip_gesture = None;
                    self.drag_active = false;
                    self.trigger_press_spring();
                    self.handle_press(
                        id, pos, button, mods, arr_l, pr_l, comp_l, dock_l, peek_ls, actions,
                    );
                }
                UiEvent::DragStart { .. } => {
                    self.drag_active = true;
                    self.emit_drag_phase(ControlPhase::Begin, actions);
                }
                UiEvent::DragMove {
                    pos, delta, total, ..
                } => {
                    self.handle_drag_move(pos, delta, total, arr_l, pr_l, comp_l, actions);
                }
                UiEvent::DragEnd { pos, .. } => {
                    self.release_press_spring();
                    self.finish_drag(false, Some(pos), arr_l, comp_l, dock_l, actions);
                }
                UiEvent::Cancel(_) => {
                    self.release_press_spring();
                    self.finish_drag(true, None, arr_l, comp_l, dock_l, actions);
                }
                UiEvent::Scroll { id, delta, mods } => {
                    if self.drag_active
                        && matches!(self.drag.as_ref(), Some(ActiveDrag::Knob { .. }))
                    {
                        continue;
                    }
                    if inspector
                        .is_some_and(|layout| layout.scroll(&mut self.workspace, id, delta.y))
                    {
                        continue;
                    }
                    if !self.wheel_scrolls_dock(id, delta, dock_l) {
                        self.handle_scroll_event(id, delta, mods, arr_l, side_l, actions);
                    }
                }
                UiEvent::FocusChanged(Some(id)) => {
                    self.follow_dock_focus(id, dock_l);
                }
                _ => {}
            }
        }
    }
}
