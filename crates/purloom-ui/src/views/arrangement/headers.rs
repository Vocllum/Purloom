use purloom_gfx::Rect;

use crate::layout::{column, inset, row, split_left, Size};
use crate::theme::{
    BORDER_SUBTLE, CONTROL_COMPACT, SPACE_1, SPACE_2, SPACE_3, SURFACE_ACTIVE, SURFACE_PANEL,
    TEXT_13, TEXT_PRIMARY, TRACK_ROW_HEIGHT,
};
use crate::{Align, Slider, Ui, WidgetId};

use super::frame::{bottom_line, fill, one_line, Frame};
use super::model::{ArrangementOutput, TrackView};

const COLOR_BAR: f32 = 4.0;
const SWITCH_WIDTH: f32 = 40.0;
const VERTICAL_PAD: f32 = 7.0;
const UNITY_GAIN: f32 = 0.25;
const MAX_GAIN: f32 = 4.0;
const MUTE_LABEL: &str = "M";
const SOLO_LABEL: &str = "S";
const MUTE: u64 = 1;
const SOLO: u64 = 2;
const GAIN: u64 = 3;
const PAN: u64 = 4;

fn track_id(track: &TrackView) -> WidgetId {
    super::HEADER_ID.child(track.id)
}

fn cell(ui: &mut Ui, cell: Rect, track: &TrackView) {
    let background = if track.selected {
        SURFACE_ACTIVE
    } else {
        SURFACE_PANEL
    };
    fill(ui, cell, background);
    fill(ui, bottom_line(cell), BORDER_SUBTLE);
    let (bar, body) = split_left(cell, COLOR_BAR);
    fill(
        ui,
        Rect::new(bar.x, bar.y, bar.width, bar.height - 1.0),
        track.color,
    );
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
    let id = track_id(track);
    ui.label(
        top[0],
        &one_line(&track.name),
        TEXT_13.medium(),
        TEXT_PRIMARY,
        Align::Start,
    );
    ui.toggle(id.child(MUTE), top[1], MUTE_LABEL, track.mute);
    ui.toggle(id.child(SOLO), top[2], SOLO_LABEL, track.solo);
    let gain = Slider {
        value: track.gain / MAX_GAIN,
        default: UNITY_GAIN,
        bipolar: false,
        color: track.color,
    };
    let pan = Slider {
        value: (track.pan + 1.0) / 2.0,
        default: 0.5,
        bipolar: true,
        color: track.color,
    };
    ui.slider(id.child(GAIN), sliders[0], &gain);
    ui.slider(id.child(PAN), sliders[1], &pan);
}

pub(super) fn draw(ui: &mut Ui, f: &Frame, output: &mut ArrangementOutput) {
    let headers = f.layout.headers;
    ui.push_clip(Rect::new(headers.x, f.area.y, headers.width, f.area.height));
    for index in f.tracks.clone() {
        let rect = Rect::new(headers.x, f.row_top(index), headers.width, TRACK_ROW_HEIGHT);
        if f.text {
            cell(ui, rect, &f.view.tracks[index]);
        }
        output.headers.push((index, rect));
    }
    ui.pop_clip();
}
