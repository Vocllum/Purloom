use purloom_gfx::Rect;
use purloom_widgets::layout_track_msr;

use super::{ChannelStripLayout, StudioViewModel, TrackKindVm, TrackVm};

pub(super) struct StripMetrics {
    dense: bool,
    stacked: bool,
    two_rows: bool,
    header: f32,
    inserts: usize,
    row_height: f32,
    controls_y: f32,
    fader_y: f32,
    readout_height: f32,
    buttons_y: f32,
}

impl StripMetrics {
    pub(super) fn new(vm: &StudioViewModel, height: f32, strip_width: f32) -> Self {
        let dense = height < 154.0;
        let stacked = height >= 280.0;
        let header = if dense {
            22.0
        } else if vm.mixer_show_io {
            40.0
        } else {
            24.0
        };
        let row_height = if dense { 24.0 } else { 32.0 };
        let readout_height = if stacked {
            38.0
        } else if dense {
            18.0
        } else {
            20.0
        };
        let buttons_y = height - if dense { 22.0 } else { 24.0 };
        let available = buttons_y - readout_height;
        let spacing = if dense { 2.0 } else { 4.0 };
        let top = header + spacing;
        let base = top + row_height + if dense { 2.0 } else { 6.0 };
        let inserts = if vm.mixer_show_inserts && !dense {
            ((available - base - 50.0) / 20.0).floor().clamp(0.0, 3.0) as usize
        } else {
            0
        };
        let controls_y = top + 20.0 * inserts as f32;
        let fader_y = base + 20.0 * inserts as f32;
        let two_rows = vm.mixer_show_sends && strip_width < 112.0 && available - fader_y >= 102.0;
        Self {
            dense,
            stacked,
            two_rows,
            header,
            inserts,
            row_height,
            controls_y,
            fader_y: fader_y + if two_rows { 32.0 } else { 0.0 },
            readout_height,
            buttons_y,
        }
    }

    pub(super) fn layout(&self, tr: &TrackVm, r: Rect, vm: &StudioViewModel) -> ChannelStripLayout {
        let master = tr.kind == TrackKindVm::Master;
        let sends =
            vm.mixer_show_sends && !matches!(tr.kind, TrackKindVm::Return | TrackKindVm::Master);
        let mut insert_rects = [(0, Rect::ZERO); 3];
        let rows = if master {
            self.inserts.min(
                ((self.fader_y - self.header - 62.0) / 20.0)
                    .floor()
                    .max(0.0) as usize,
            )
        } else {
            self.inserts
        };
        let count = tr.inserts.len().min(rows);
        for (i, slot) in insert_rects.iter_mut().take(count).enumerate() {
            let id = tr.insert_states.get(i).map_or_else(
                || tr.id.wrapping_mul(100).wrapping_add(i as u64 + 1),
                |(did, _, _)| *did,
            );
            *slot = (
                id,
                Rect::new(
                    r.x + 6.0,
                    r.y + self.header + 2.0 + i as f32 * 20.0,
                    r.width - 12.0,
                    16.0,
                ),
            );
        }

        let ky = r.y + self.controls_y;
        let h = self.row_height;
        let (fx_rect, room_rect, pan_rect) = if master {
            (None, None, Rect::ZERO)
        } else if sends && self.two_rows {
            let width = (r.width - 10.0) * 0.5;
            (
                Some(Rect::new(r.x + 4.0, ky, width, 31.0)),
                Some(Rect::new(r.x + 6.0 + width, ky, width, 31.0)),
                Rect::new(r.x + 4.0, ky + 32.0, r.width - 8.0, 31.0),
            )
        } else if sends {
            let w = (r.width - 8.0) / 3.0;
            let knob = |i: f32| Rect::new(r.x + 4.0 + i * w, ky, w, h);
            (Some(knob(0.0)), Some(knob(1.0)), knob(2.0))
        } else {
            (
                None,
                None,
                Rect::new(
                    r.x + 6.0,
                    ky + if self.two_rows { 16.0 } else { 0.0 },
                    r.width - 12.0,
                    h,
                ),
            )
        };

        let fader_h = (self.buttons_y - self.readout_height - self.fader_y).max(24.0);
        let fader_rect = Rect::new(
            r.x + 2.0,
            r.y + self.fader_y,
            (r.width - 20.0).max(34.0),
            fader_h,
        );
        let meter_rect = Rect::new(r.right() - 16.0, fader_rect.y + 4.0, 10.0, fader_h - 8.0);
        let num_y = fader_rect.bottom() + if self.dense { 2.0 } else { 4.0 };
        let inner_w = r.width - 12.0;
        let (db_rect, pk_rect) = if self.stacked {
            (
                Rect::new(r.x + 6.0, num_y, inner_w, 13.0),
                Rect::new(r.x + 6.0, num_y + 17.0, inner_w, 13.0),
            )
        } else {
            let w = (inner_w - 4.0) * 0.5;
            (
                Rect::new(r.x + 6.0, num_y, w, 14.0),
                Rect::new(r.x + 10.0 + w, num_y, w, 14.0),
            )
        };
        let msr = layout_track_msr(
            Rect::new(r.center().x - 30.0, r.y + self.buttons_y, 60.0, 18.0),
            false,
        );
        ChannelStripLayout {
            track_id: tr.id,
            rect: r,
            header_rect: Rect::new(r.x, r.y, r.width, self.header),
            fader_rect,
            meter_rect,
            fx_rect,
            room_rect,
            pan_rect,
            db_rect,
            pk_rect,
            stacked_readout: self.stacked,
            mute_rect: msr.mute,
            solo_rect: msr.solo,
            arm_rect: msr.arm,
            insert_rects,
            insert_count: count as u8,
        }
    }
}

impl ChannelStripLayout {
    pub(super) fn msr_bounds(&self) -> Rect {
        Rect::new(
            self.mute_rect.x,
            self.mute_rect.y,
            self.arm_rect.right() - self.mute_rect.x,
            self.mute_rect.height,
        )
    }
}
