use purloom_gfx::Rect;

use crate::layout::{column, inset, row, split_left, Size};
use crate::theme::{
    BORDER_SUBTLE, CONTROL_COMPACT, SPACE_1, SPACE_2, SPACE_3, SURFACE_ACTIVE, SURFACE_PANEL,
    TEXT_13, TEXT_PRIMARY, TEXT_SECONDARY, TRACK_ROW_HEIGHT,
};
use crate::{Align, Slider, Ui, WidgetId};

use super::controls::{Param, Reports};
use super::frame::{bottom_line, fill, one_line, Frame};
use super::model::{ArrangementOutput, ArrangementState, TrackView};
use super::tracks::{self, Cell};
use super::HEADERS;

const COLOR_BAR: f32 = 4.0;
const SWITCH_WIDTH: f32 = 40.0;
const VERTICAL_PAD: f32 = 7.0;
const UNITY_GAIN: f32 = 0.25;
pub(super) const MAX_GAIN: f32 = 4.0;
const MUTE_LABEL: &str = "M";
const SOLO_LABEL: &str = "S";
const MUTE: u64 = 1;
const SOLO: u64 = 2;
const GAIN: u64 = 3;
const PAN: u64 = 4;

fn track_id(track: &TrackView) -> WidgetId {
    super::HEADER_ID.child(track.id)
}

pub(super) struct Parts {
    pub name: Rect,
    mute: Rect,
    solo: Rect,
    gain: Rect,
    pan: Rect,
}

impl Parts {
    pub fn of(cell: Rect) -> Self {
        let (_, body) = split_left(cell, COLOR_BAR);
        let inner = inset(body, SPACE_2, VERTICAL_PAD);
        let lines = column(
            inner,
            &[Size::Fixed(CONTROL_COMPACT), Size::Fixed(CONTROL_COMPACT)],
            SPACE_2,
        );
        let top = row(
            lines[0],
            &[
                Size::Fill(1.0),
                Size::Fixed(SWITCH_WIDTH),
                Size::Fixed(SWITCH_WIDTH),
            ],
            SPACE_1,
        );
        let sliders = row(lines[1], &[Size::Fill(1.0), Size::Fill(1.0)], SPACE_3);
        Self {
            name: top[0],
            mute: top[1],
            solo: top[2],
            gain: sliders[0],
            pan: sliders[1],
        }
    }
}

fn cell(
    ui: &mut Ui,
    cell: Rect,
    parts: &Parts,
    index: usize,
    track: &TrackView,
    reports: &mut Reports,
) {
    let background = if track.selected {
        SURFACE_ACTIVE
    } else {
        SURFACE_PANEL
    };
    fill(ui, cell, background);
    fill(ui, bottom_line(cell), BORDER_SUBTLE);
    let (bar, _) = split_left(cell, COLOR_BAR);
    fill(
        ui,
        Rect::new(bar.x, bar.y, bar.width, bar.height - 1.0),
        track.color,
    );
    let id = track_id(track);
    let mute = ui.toggle(id.child(MUTE), parts.mute, MUTE_LABEL, track.mute);
    let solo = ui.toggle(id.child(SOLO), parts.solo, SOLO_LABEL, track.solo);
    reports.toggles(index, &mute, &solo);
    let gain = Slider {
        value: Param::Gain.current(track) / MAX_GAIN,
        default: UNITY_GAIN,
        bipolar: false,
        color: track.color,
    };
    let pan = Slider {
        value: (Param::Pan.current(track) + 1.0) / 2.0,
        default: 0.5,
        bipolar: true,
        color: track.color,
    };
    let gain_reply = ui.slider(id.child(GAIN), parts.gain, &gain);
    let gain_shown = gain_reply
        .changed
        .map_or(Param::Gain.current(track), |unit| unit * MAX_GAIN);
    let held_gain = gain_reply.active;
    reports.slider((index, track), Param::Gain, gain_reply);
    let pan_reply = ui.slider(id.child(PAN), parts.pan, &pan);
    let pan_shown = pan_reply
        .changed
        .map_or(Param::Pan.current(track), |unit| unit * 2.0 - 1.0);
    let held_pan = pan_reply.active;
    reports.slider((index, track), Param::Pan, pan_reply);
    let name = one_line(&track.name);
    let (text, color) = if held_gain {
        (format!("Volume {}", gain_text(gain_shown)), TEXT_SECONDARY)
    } else if held_pan {
        (format!("Pan {}", pan_text(pan_shown)), TEXT_SECONDARY)
    } else {
        (name, TEXT_PRIMARY)
    };
    ui.label(parts.name, &text, TEXT_13.medium(), color, Align::Start);
}

/// Linear gain as decibels with one decimal, `-inf dB` for silence.
pub fn gain_text(gain: f32) -> String {
    if gain.is_nan() || gain < 1.0e-4 {
        return "-inf dB".to_owned();
    }
    format!("{:+.1} dB", 20.0 * gain.log10())
}

/// Pan from -1 (left) to 1 (right) as `C`, `L 30` or `R 30` in percent.
pub fn pan_text(pan: f32) -> String {
    let percent = if pan.is_nan() {
        0
    } else {
        (pan.clamp(-1.0, 1.0) * 100.0).round() as i32
    };
    match percent {
        0 => "C".to_owned(),
        negative if negative < 0 => format!("L {}", -negative),
        positive => format!("R {positive}"),
    }
}

pub(super) fn draw(
    ui: &mut Ui,
    f: &Frame,
    state: &mut ArrangementState,
    output: &mut ArrangementOutput,
) {
    let headers = f.layout.headers;
    let touch = ui.interact(HEADERS, headers);
    tracks::run(ui, f, state, &touch, &mut output.actions);
    let mut reports = Reports::new(touch.modifiers);
    let mut cells = Vec::new();
    if !f.tracks.is_empty() {
        ui.push_clip(Rect::new(headers.x, f.area.y, headers.width, f.area.height));
        for index in f.tracks.clone() {
            let rect = Rect::new(headers.x, f.row_top(index), headers.width, TRACK_ROW_HEIGHT);
            let parts = Parts::of(rect);
            if f.text {
                cell(ui, rect, &parts, index, &f.view.tracks[index], &mut reports);
            }
            output.headers.push((index, rect));
            cells.push(Cell::new(f, index, rect, &parts));
        }
        ui.pop_clip();
    }
    output.actions.extend(reports.settle(state));
    state.cells = cells;
}
