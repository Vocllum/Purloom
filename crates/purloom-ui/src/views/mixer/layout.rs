use std::collections::HashMap;

use purloom_gfx::{Color, Rect};

use super::model::{
    ChannelStripView, MasterStripView, MixerConsoleView, MixerSection, MixerTrackKey,
    SectionVisibility, StripDensity, StripGeometry, StripKind,
};
use crate::layout::{inset, row, split_bottom, split_left, split_right, split_top, tidy, Size};
use crate::theme::{SPACE_1, SPACE_2, SPACE_3, TEXT_10, TEXT_11};
use crate::widgets::fader_track;

pub(super) const LEGACY_STRIP_WIDTH: f32 = 116.0;
pub(super) const LEGACY_MASTER_WIDTH: f32 = 96.0;
pub(super) const LEGACY_BAR_HEIGHT: f32 = 12.0;
pub(super) const LEGACY_HEADER: f32 = 24.0;
const LEGACY_TOGGLE: f32 = 26.0;
const LEGACY_SLIDER: f32 = 24.0;
pub(super) const LEGACY_DEVICE_ROW: f32 = 16.0;
pub(super) const LEGACY_MAX_DEVICE_ROWS: usize = 3;
const LEGACY_METER_WIDTH: f32 = 14.0;

pub fn mixer_strip_rect(area: Rect, index: usize, scroll: f32) -> Rect {
    let area = tidy(area);
    let body = Rect::new(
        area.x,
        area.y,
        area.width,
        (area.height - LEGACY_BAR_HEIGHT).max(0.0),
    );
    Rect::new(
        body.x + SPACE_2 + index as f32 * (LEGACY_STRIP_WIDTH + SPACE_2) - scroll,
        body.y + SPACE_2,
        LEGACY_STRIP_WIDTH,
        (body.height - 2.0 * SPACE_2).max(0.0),
    )
}

pub fn page_strip_rect(area: Rect, index: usize, scroll: f32) -> Rect {
    let area = tidy(area);
    let (_, body) = split_bottom(area, LEGACY_BAR_HEIGHT);
    let (_, strips) = split_right(body, LEGACY_MASTER_WIDTH + SPACE_2);
    mixer_strip_rect(
        Rect::new(
            strips.x,
            strips.y,
            strips.width,
            strips.height + LEGACY_BAR_HEIGHT,
        ),
        index,
        scroll,
    )
}

fn legacy_strip_meter(fader: Rect) -> Rect {
    let track = fader_track(fader);
    Rect::new(
        fader.right() - LEGACY_METER_WIDTH,
        track.y,
        LEGACY_METER_WIDTH,
        track.height,
    )
}

pub fn strip_geometry(rect: Rect, devices: usize) -> StripGeometry {
    let inner = inset(rect, SPACE_2, SPACE_2);
    let (head, rest) = split_top(inner, LEGACY_HEADER);
    let (_, name) = split_left(head, 6.0);
    let name = Rect::new(
        name.x + SPACE_2,
        name.y,
        (name.width - SPACE_2).max(0.0),
        name.height,
    );
    let (toggles, rest) = split_top(inset(rest, 0.0, SPACE_1), LEGACY_TOGGLE);
    let cell = |index: f32| {
        Rect::new(
            toggles.x + index * (LEGACY_TOGGLE + SPACE_1),
            toggles.y,
            LEGACY_TOGGLE,
            LEGACY_TOGGLE,
        )
    };
    let (note, rest) = split_top(rest, TEXT_10.line_height + 2.0);
    let (pan, rest) = split_top(inset(rest, 0.0, SPACE_1), LEGACY_SLIDER);
    let (pan_text, rest) = split_top(rest, TEXT_11.line_height);
    let rows = devices.clamp(1, LEGACY_MAX_DEVICE_ROWS) as f32;
    let (list, fader_area) = split_bottom(rest, rows * LEGACY_DEVICE_ROW + SPACE_1);
    let fader = inset(fader_area, SPACE_3, 0.0);
    StripGeometry {
        name,
        mute: cell(0.0),
        solo: cell(1.0),
        arm: cell(2.0),
        note,
        pan,
        pan_text,
        devices: list,
        fader,
        meter: legacy_strip_meter(fader),
    }
}

pub(super) const TOOLBAR_HEIGHT: f32 = 28.0;
pub(super) const SCROLLBAR_HEIGHT: f32 = 12.0;
pub(super) const COLOR_BAR_HEIGHT: f32 = 3.0;
pub(super) const GROUP_BRACKET_BAND: f32 = 6.0;
pub(super) const RETURNS_SEPARATOR_WIDTH: f32 = 10.0;
pub(super) const MASTER_DIVIDER_WIDTH: f32 = 2.0;
const MIN_FADER_SECTION_HEIGHT: f32 = 96.0;
const MAX_VISIBLE_INSERTS: usize = 3;
const MAX_VISIBLE_SENDS: usize = 6;
const CLIP_LED_HEIGHT: f32 = 5.0;
const CLIP_LED_GAP: f32 = 2.0;
const FADER_READOUT_HEIGHT: f32 = 16.0;
const FADER_CAP_PAD: f32 = 6.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InsertSlotLayout {
    pub row: Rect,
    pub bypass: Rect,
    pub label: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SendRowLayout {
    pub row: Rect,
    pub tap: Rect,
    pub level: Rect,
    pub enable: Rect,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChannelStripLayout {
    pub outer: Rect,
    pub color_bar: Rect,
    pub header: Rect,
    pub fold_toggle: Option<Rect>,
    pub name: Rect,
    pub kind_badge: Rect,
    pub pdc_chip: Option<Rect>,
    pub inserts_section: Rect,
    pub insert_slots: Vec<InsertSlotLayout>,
    pub add_insert: Option<Rect>,
    pub sends_section: Rect,
    pub send_rows: Vec<SendRowLayout>,
    pub add_send: Option<Rect>,
    pub pan_section: Rect,
    pub pan: Rect,
    pub pan_text: Rect,
    pub width: Rect,
    pub width_text: Rect,
    pub fader_section: Rect,
    pub fader: Rect,
    pub fader_track: Rect,
    pub fader_readout: Rect,
    pub meter: Rect,
    pub clip_led: Rect,
    pub footer: Rect,
    pub mute: Rect,
    pub solo: Rect,
    pub arm: Rect,
    pub monitor: Rect,
    pub cue_listen: Rect,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MasterStripLayout {
    pub outer: Rect,
    pub color_bar: Rect,
    pub header: Rect,
    pub name: Rect,
    pub kind_badge: Rect,
    pub pdc_chip: Option<Rect>,
    pub inserts_section: Rect,
    pub insert_slots: Vec<InsertSlotLayout>,
    pub add_insert: Option<Rect>,
    pub fader_section: Rect,
    pub fader: Rect,
    pub fader_track: Rect,
    pub fader_readout: Rect,
    pub meter: Rect,
    pub clip_led: Rect,
    pub lufs_readout: Rect,
    pub cue_section: Rect,
    pub cue_slider: Rect,
    pub cue_mute: Rect,
    pub cue_readout: Rect,
    pub footer: Rect,
    pub dim: Rect,
    pub mono: Rect,
    pub mute: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CueStripLayout {
    pub outer: Rect,
    pub color_bar: Rect,
    pub header: Rect,
    pub name: Rect,
    pub kind_badge: Rect,
    pub source_label: Rect,
    pub fader: Rect,
    pub fader_track: Rect,
    pub fader_readout: Rect,
    pub meter: Rect,
    pub clip_led: Rect,
    pub footer: Rect,
    pub mute: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GroupBracketSpan {
    pub group: MixerTrackKey,
    pub color: Color,
    pub rect: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ConsoleStripSlot {
    pub key: MixerTrackKey,
    pub kind: StripKind,
    pub rect: Rect,
    pub is_return_section: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConsoleLayout {
    pub toolbar: Rect,
    pub density_toggle: Rect,
    pub section_toggles: [(MixerSection, Rect); 4],
    pub total_pdc_rect: Rect,
    pub strips_viewport: Rect,
    pub scrollbar: Rect,
    pub content_width: f32,
    pub returns_separator: Option<Rect>,
    pub cue_rect: Option<Rect>,
    pub master_divider: Rect,
    pub master_rect: Rect,
    pub visible_strips: Vec<ConsoleStripSlot>,
    pub group_brackets: Vec<GroupBracketSpan>,
}

const ZERO_RECT: Rect = Rect::new(0.0, 0.0, 0.0, 0.0);

fn is_hidden_by_ancestor(
    strip: &ChannelStripView,
    by_key: &HashMap<MixerTrackKey, (Option<MixerTrackKey>, bool)>,
    max_hops: usize,
) -> bool {
    let mut cursor = strip.parent;
    let mut hops = 0;
    while let Some(parent_key) = cursor {
        if hops > max_hops {
            break;
        }
        hops += 1;
        let Some(&(grandparent, folded)) = by_key.get(&parent_key) else {
            break;
        };
        if folded {
            return true;
        }
        cursor = grandparent;
    }
    false
}

fn ancestor_group_contains(
    strip: &ChannelStripView,
    group_key: MixerTrackKey,
    by_key: &HashMap<MixerTrackKey, (Option<MixerTrackKey>, bool)>,
    max_hops: usize,
) -> bool {
    if strip.key == group_key {
        return true;
    }
    let mut cursor = strip.parent;
    let mut hops = 0;
    while let Some(parent_key) = cursor {
        if hops > max_hops {
            break;
        }
        hops += 1;
        if parent_key == group_key {
            return true;
        }
        cursor = by_key.get(&parent_key).and_then(|&(gp, _)| gp);
    }
    false
}

/// Partitions visible channel strips into `(tracks_and_groups, returns)` while filtering out
/// descendants of any folded `Group` strip (transitively and cycle-safely).
pub fn visible_console_strips<'a>(
    strips: &'a [ChannelStripView],
    returns: &'a [ChannelStripView],
) -> (Vec<&'a ChannelStripView>, Vec<&'a ChannelStripView>) {
    let mut by_key = HashMap::with_capacity(strips.len());
    for strip in strips {
        by_key.insert(strip.key, (strip.parent, strip.folded));
    }
    let max_hops = strips.len();
    let mut regular = Vec::new();
    let mut return_strips = Vec::new();
    for strip in strips {
        if is_hidden_by_ancestor(strip, &by_key, max_hops) {
            continue;
        }
        if strip.kind.is_return_like() {
            return_strips.push(strip);
        } else {
            regular.push(strip);
        }
    }
    return_strips.extend(returns.iter());
    (regular, return_strips)
}

/// Computes the full commercial mixer console layout for `area`, `density`, and horizontal `scroll_x`.
pub fn console_layout(
    area: Rect,
    view: &MixerConsoleView,
    density: StripDensity,
    scroll_x: f32,
) -> ConsoleLayout {
    let area = tidy(area);
    let scroll_x = if scroll_x.is_finite() {
        scroll_x.max(0.0)
    } else {
        0.0
    };

    let (toolbar, main_area) = if view.show_toolbar && area.height >= TOOLBAR_HEIGHT + 80.0 {
        split_top(area, TOOLBAR_HEIGHT)
    } else {
        (ZERO_RECT, area)
    };

    let tb_inner = inset(toolbar, SPACE_2, 3.0);
    let (density_toggle, tb_rest) = split_left(tb_inner, 118.0_f32.min(tb_inner.width));
    let (_, tb_rest) = split_left(tb_rest, SPACE_2);
    let section_widths: [f32; 4] = [34.0, 44.0, 34.0, 38.0];
    let mut cursor_x = tb_rest.x;
    let mut section_toggles = [(MixerSection::Inserts, ZERO_RECT); 4];
    for (idx, (&section, &w)) in MixerSection::ALL.iter().zip(&section_widths).enumerate() {
        let avail = (tb_rest.right() - cursor_x).max(0.0);
        let width = w.min(avail);
        section_toggles[idx] = (
            section,
            Rect::new(cursor_x, tb_rest.y, width, tb_rest.height),
        );
        cursor_x += width + 3.0;
    }
    let total_pdc_width = (tb_rest.right() - cursor_x).clamp(0.0, 148.0);
    let total_pdc_rect = Rect::new(
        (tb_rest.right() - total_pdc_width).max(cursor_x),
        tb_rest.y,
        total_pdc_width,
        tb_rest.height,
    );

    // Bottom horizontal scrollbar spans only the scrollable strips viewport; pinned Cue & Master stay right.
    let gap = density.strip_gap();
    let master_slot_w = density.master_width() + 2.0 * gap;
    let (master_column, before_master) = split_right(main_area, master_slot_w);
    let (master_divider, before_master) = split_right(before_master, MASTER_DIVIDER_WIDTH);
    let master_rect = Rect::new(
        master_column.x + gap,
        master_column.y + gap,
        (master_column.width - 2.0 * gap).max(0.0),
        (master_column.height - 2.0 * gap).max(0.0),
    );

    let (cue_rect, scroll_column) = if view.cue.is_some() {
        let cue_slot_w = density.cue_width() + gap;
        let (cue_col, rest) = split_right(before_master, cue_slot_w);
        let rect = Rect::new(
            cue_col.x,
            cue_col.y + gap,
            (cue_col.width - gap).max(0.0),
            (cue_col.height - 2.0 * gap).max(0.0),
        );
        (Some(rect), rest)
    } else {
        (None, before_master)
    };

    let (scrollbar, strips_viewport) = split_bottom(scroll_column, SCROLLBAR_HEIGHT);

    let (regular, return_strips) = visible_console_strips(view.strips, view.returns);
    let has_groups = regular
        .iter()
        .any(|s| s.kind.is_group() && !s.folded || s.depth > 0);
    let bracket_top_pad = if has_groups { GROUP_BRACKET_BAND } else { 0.0 };
    let strip_y = strips_viewport.y + gap + bracket_top_pad;
    let strip_h = (strips_viewport.height - 2.0 * gap - bracket_top_pad).max(0.0);
    let strip_w = density.strip_width();

    let mut x = gap;
    let mut visible_strips = Vec::with_capacity(regular.len() + return_strips.len());
    for strip in &regular {
        let rect = Rect::new(strips_viewport.x + x - scroll_x, strip_y, strip_w, strip_h);
        visible_strips.push(ConsoleStripSlot {
            key: strip.key,
            kind: strip.kind,
            rect,
            is_return_section: false,
        });
        x += strip_w + gap;
    }

    let returns_separator = if !regular.is_empty() && !return_strips.is_empty() {
        let sep = Rect::new(
            strips_viewport.x + x - scroll_x,
            strip_y,
            RETURNS_SEPARATOR_WIDTH,
            strip_h,
        );
        x += RETURNS_SEPARATOR_WIDTH + gap;
        Some(sep)
    } else {
        None
    };

    for strip in &return_strips {
        let rect = Rect::new(strips_viewport.x + x - scroll_x, strip_y, strip_w, strip_h);
        visible_strips.push(ConsoleStripSlot {
            key: strip.key,
            kind: strip.kind,
            rect,
            is_return_section: true,
        });
        x += strip_w + gap;
    }

    let content_width = x;

    let mut by_key = HashMap::with_capacity(view.strips.len());
    for strip in view.strips {
        by_key.insert(strip.key, (strip.parent, strip.folded));
    }
    let max_hops = view.strips.len();
    let mut group_brackets = Vec::new();
    for (idx, strip) in regular.iter().enumerate() {
        if !strip.kind.is_group() || strip.folded {
            continue;
        }
        let mut min_x = visible_strips[idx].rect.x;
        let mut max_right = visible_strips[idx].rect.right();
        let mut member_count = 1usize;
        for (other_idx, candidate) in regular.iter().enumerate() {
            if other_idx == idx {
                continue;
            }
            if ancestor_group_contains(candidate, strip.key, &by_key, max_hops) {
                min_x = min_x.min(visible_strips[other_idx].rect.x);
                max_right = max_right.max(visible_strips[other_idx].rect.right());
                member_count += 1;
            }
        }
        if member_count >= 1 && max_right > min_x {
            group_brackets.push(GroupBracketSpan {
                group: strip.key,
                color: strip.color,
                rect: Rect::new(
                    min_x,
                    strips_viewport.y + gap,
                    max_right - min_x,
                    (GROUP_BRACKET_BAND - 2.0).max(2.0),
                ),
            });
        }
    }

    ConsoleLayout {
        toolbar,
        density_toggle,
        section_toggles,
        total_pdc_rect,
        strips_viewport,
        scrollbar,
        content_width,
        returns_separator,
        cue_rect,
        master_divider,
        master_rect,
        visible_strips,
        group_brackets,
    }
}

fn layout_insert_rack(
    area: Rect,
    inserts_count: usize,
    compact: bool,
) -> (Vec<InsertSlotLayout>, Option<Rect>) {
    if area.width <= 0.0 || area.height < 16.0 {
        return (Vec::new(), None);
    }
    let slot_h: f32 = if compact { 17.0 } else { 19.0 };
    let add_h: f32 = 15.0;
    let gap: f32 = 2.0;
    let bypass_w: f32 = if compact { 12.0 } else { 14.0 };

    let (add_rect, slots_area) = if area.height >= add_h {
        let (bottom, top) = split_bottom(area, add_h);
        (Some(bottom), top)
    } else {
        (None, area)
    };

    let max_fit = if slots_area.height >= slot_h {
        (((slots_area.height + gap) / (slot_h + gap)).floor() as usize).min(MAX_VISIBLE_INSERTS)
    } else {
        0
    };
    let count = inserts_count.min(max_fit);
    let mut slots = Vec::with_capacity(count);
    for idx in 0..count {
        let y = slots_area.y + idx as f32 * (slot_h + gap);
        let slot_row = Rect::new(slots_area.x, y, slots_area.width, slot_h);
        let (bypass, label) = split_left(slot_row, bypass_w.min(slot_row.width));
        slots.push(InsertSlotLayout {
            row: slot_row,
            bypass,
            label,
        });
    }
    (slots, add_rect)
}

fn layout_sends_rack(
    area: Rect,
    sends_count: usize,
    allows_sends: bool,
    compact: bool,
) -> (Vec<SendRowLayout>, Option<Rect>) {
    if area.width <= 0.0 || area.height < 16.0 {
        return (Vec::new(), None);
    }
    let row_h: f32 = if compact { 17.0 } else { 19.0 };
    let add_h: f32 = 15.0;
    let gap: f32 = 2.0;
    let tap_w: f32 = if compact { 14.0 } else { 24.0 };
    let enable_w: f32 = 10.0;

    let (add_rect, rows_area) = if allows_sends && area.height >= add_h {
        let (bottom, top) = split_bottom(area, add_h);
        (Some(bottom), top)
    } else {
        (None, area)
    };

    let max_fit = if rows_area.height >= row_h {
        (((rows_area.height + gap) / (row_h + gap)).floor() as usize).min(MAX_VISIBLE_SENDS)
    } else {
        0
    };
    let count = sends_count.min(max_fit);
    let mut rows = Vec::with_capacity(count);
    for idx in 0..count {
        let y = rows_area.y + idx as f32 * (row_h + gap);
        let send_row = Rect::new(rows_area.x, y, rows_area.width, row_h);
        let (tap, rest) = split_left(send_row, tap_w.min(send_row.width));
        let (enable, mid) = split_right(rest, enable_w.min(rest.width));
        let level = inset(mid, 2.0, 0.0);
        rows.push(SendRowLayout {
            row: send_row,
            tap,
            level,
            enable,
        });
    }
    (rows, add_rect)
}

fn layout_fader_and_meter(area: Rect, meter_width: f32) -> (Rect, Rect, Rect, Rect, Rect) {
    if area.width <= 0.0 || area.height <= 0.0 {
        return (ZERO_RECT, ZERO_RECT, ZERO_RECT, ZERO_RECT, ZERO_RECT);
    }
    let (readout, upper) = if area.height >= FADER_READOUT_HEIGHT + 16.0 {
        split_bottom(area, FADER_READOUT_HEIGHT)
    } else {
        (ZERO_RECT, area)
    };
    let (meter_col, fader_col) = split_right(upper, meter_width.min(upper.width * 0.45));
    let fader = Rect::new(
        fader_col.x,
        fader_col.y,
        (fader_col.width - 3.0).max(0.0),
        fader_col.height,
    );
    let fader_track = inset(fader, 0.0, FADER_CAP_PAD.min(fader.height * 0.25));

    let (clip_led, meter_body) = if meter_col.height >= CLIP_LED_HEIGHT + CLIP_LED_GAP + 8.0 {
        let (led, rest) = split_top(meter_col, CLIP_LED_HEIGHT);
        let (_, body) = split_top(rest, CLIP_LED_GAP);
        (led, body)
    } else {
        (ZERO_RECT, meter_col)
    };
    let meter = Rect::new(
        meter_body.x,
        meter_body.y.max(fader_track.y),
        meter_body.width,
        (fader_track.bottom() - meter_body.y.max(fader_track.y)).max(0.0),
    );
    (fader, fader_track, readout, meter, clip_led)
}

/// Computes the exact internal section and control geometry for a commercial channel strip.
pub fn channel_strip_layout(
    rect: Rect,
    strip: &ChannelStripView,
    density: StripDensity,
    sections: SectionVisibility,
) -> ChannelStripLayout {
    let outer = tidy(rect);
    let compact = density.is_compact();
    let pad_x: f32 = if compact { 4.0 } else { 5.0 };
    let sec_gap: f32 = 4.0;

    let (color_bar, body) = split_top(outer, COLOR_BAR_HEIGHT);
    let inner = inset(body, pad_x, 4.0);

    let header_h: f32 = if compact { 36.0 } else { 42.0 };
    let (header, rest) = split_top(inner, header_h);
    let (head_top, head_sub) = split_top(header, if compact { 18.0 } else { 22.0 });
    let (fold_toggle, name) = if strip.kind.is_group() {
        let (chev, title) = split_left(head_top, 16.0);
        (Some(chev), title)
    } else {
        (None, head_top)
    };
    let badge_w: f32 = if compact { 24.0 } else { 30.0 };
    let (kind_badge, sub_rest) = split_left(head_sub, badge_w.min(head_sub.width));
    let has_pdc = sections.pdc
        && strip
            .latency
            .as_ref()
            .is_some_and(|latency| !latency.is_zero());
    let pdc_chip = if has_pdc && sub_rest.width >= 18.0 {
        Some(Rect::new(
            sub_rest.x + 2.0,
            sub_rest.y + 1.0,
            (sub_rest.width - 2.0).max(0.0),
            (sub_rest.height - 2.0).max(0.0),
        ))
    } else {
        None
    };

    let footer_h = if compact { 52.0 } else { 54.0 };
    let (footer, middle) = split_bottom(rest, footer_h);
    let (foot_r1, foot_r2_wrap) = split_top(footer, 24.0);
    let (_, foot_r2) = split_top(foot_r2_wrap, 4.0);
    let foot_r2 = Rect::new(
        foot_r2.x,
        foot_r2.y,
        foot_r2.width,
        24.0_f32.min(foot_r2.height),
    );
    let ms_cells = row(foot_r1, &[Size::Fill(1.0), Size::Fill(1.0)], 4.0);
    let mute = ms_cells.first().copied().unwrap_or(ZERO_RECT);
    let solo = ms_cells.get(1).copied().unwrap_or(ZERO_RECT);
    let util_cells = row(
        foot_r2,
        &[Size::Fill(1.0), Size::Fill(1.0), Size::Fill(1.0)],
        2.0,
    );
    let arm = util_cells.first().copied().unwrap_or(ZERO_RECT);
    let monitor = util_cells.get(1).copied().unwrap_or(ZERO_RECT);
    let cue_listen = util_cells.get(2).copied().unwrap_or(ZERO_RECT);

    // Optional collapsible middle sections (Inserts, Dynamic N-Sends, Pan+Width) allocate from
    // surplus height above `MIN_FADER_SECTION_HEIGHT` so the fader is never crushed.
    let mut cursor = inset(middle, 0.0, 2.0);
    let mut surplus = (cursor.height - MIN_FADER_SECTION_HEIGHT).max(0.0);

    let (inserts_section, insert_slots, add_insert) = if sections.inserts && surplus >= 20.0 {
        let slot_h = if compact { 17.0 } else { 19.0 };
        let wanted_rows = strip.inserts.len().clamp(1, MAX_VISIBLE_INSERTS);
        let desired = if strip.inserts.is_empty() {
            34.0
        } else {
            wanted_rows as f32 * (slot_h + 2.0) + 16.0
        };
        let alloc = desired.min(if compact { 64.0 } else { 76.0 }).min(surplus);
        let (sec, after) = split_top(cursor, alloc);
        let (_, after) = split_top(after, sec_gap.min(after.height));
        cursor = after;
        surplus = (cursor.height - MIN_FADER_SECTION_HEIGHT).max(0.0);
        let (slots, add) = layout_insert_rack(sec, strip.inserts.len(), compact);
        (sec, slots, add)
    } else {
        (ZERO_RECT, Vec::new(), None)
    };

    let show_sends = sections.sends && (strip.allows_sends || !strip.sends.is_empty());
    let (sends_section, send_rows, add_send) = if show_sends && surplus >= 20.0 {
        let row_h = if compact { 17.0 } else { 19.0 };
        let desired_rows = strip.sends.len().min(MAX_VISIBLE_SENDS);
        let add_extra = if strip.allows_sends { 16.0 } else { 0.0 };
        let desired = if desired_rows == 0 {
            20.0
        } else {
            desired_rows as f32 * (row_h + 2.0) + add_extra
        };
        let max_sends_h = if compact { 96.0 } else { 116.0 };
        let alloc = desired.min(max_sends_h).min(surplus);
        let (sec, after) = split_top(cursor, alloc);
        let (_, after) = split_top(after, sec_gap.min(after.height));
        cursor = after;
        surplus = (cursor.height - MIN_FADER_SECTION_HEIGHT).max(0.0);
        let (rows, add) = layout_sends_rack(sec, strip.sends.len(), strip.allows_sends, compact);
        (sec, rows, add)
    } else {
        (ZERO_RECT, Vec::new(), None)
    };

    let (pan_section, pan, pan_text, width, width_text) = if sections.pan && surplus >= 30.0 {
        let full_h: f32 = if compact { 48.0 } else { 54.0 };
        let alloc = full_h.min(surplus);
        let (sec, after) = split_top(cursor, alloc);
        let (_, after) = split_top(after, sec_gap.min(after.height));
        cursor = after;
        if sec.height >= 44.0 {
            let (pan_slider, r) = split_top(sec, 16.0);
            let (pan_lbl, r) = split_top(r, 12.0);
            let (_, r) = split_top(r, 2.0);
            let (width_slider, width_lbl) = split_top(r, 14.0_f32.min(r.height));
            (sec, pan_slider, pan_lbl, width_slider, width_lbl)
        } else {
            let (pan_slider, r) = split_top(sec, 16.0);
            let (_, width_slider) = split_top(r, 2.0);
            (sec, pan_slider, ZERO_RECT, width_slider, ZERO_RECT)
        }
    } else {
        (ZERO_RECT, ZERO_RECT, ZERO_RECT, ZERO_RECT, ZERO_RECT)
    };

    let fader_section = cursor;
    let meter_w = if compact { 12.0 } else { 16.0 };
    let (fader, fader_track, fader_readout, meter, clip_led) =
        layout_fader_and_meter(fader_section, meter_w);

    ChannelStripLayout {
        outer,
        color_bar,
        header,
        fold_toggle,
        name,
        kind_badge,
        pdc_chip,
        inserts_section,
        insert_slots,
        add_insert,
        sends_section,
        send_rows,
        add_send,
        pan_section,
        pan,
        pan_text,
        width,
        width_text,
        fader_section,
        fader,
        fader_track,
        fader_readout,
        meter,
        clip_led,
        footer,
        mute,
        solo,
        arm,
        monitor,
        cue_listen,
    }
}

/// Computes the full commercial Master strip geometry (real fader, stereo Peak/RMS/LUFS, Cue level, Dim/Mono/Mute).
pub fn master_strip_layout(
    rect: Rect,
    master: &MasterStripView,
    density: StripDensity,
    sections: SectionVisibility,
) -> MasterStripLayout {
    let outer = tidy(rect);
    let compact = density.is_compact();
    let pad_x: f32 = if compact { 5.0 } else { 6.0 };
    let sec_gap: f32 = 4.0;

    let (color_bar, body) = split_top(outer, COLOR_BAR_HEIGHT);
    let inner = inset(body, pad_x, 4.0);

    let header_h: f32 = if compact { 36.0 } else { 42.0 };
    let (header, rest) = split_top(inner, header_h);
    let (name, head_sub) = split_top(header, if compact { 18.0 } else { 22.0 });
    let badge_w: f32 = if compact { 26.0 } else { 32.0 };
    let (kind_badge, sub_rest) = split_left(head_sub, badge_w.min(head_sub.width));
    let has_pdc = sections.pdc
        && master
            .latency
            .as_ref()
            .is_some_and(|latency| !latency.is_zero());
    let pdc_chip = if has_pdc && sub_rest.width >= 18.0 {
        Some(Rect::new(
            sub_rest.x + 2.0,
            sub_rest.y + 1.0,
            (sub_rest.width - 2.0).max(0.0),
            (sub_rest.height - 2.0).max(0.0),
        ))
    } else {
        None
    };

    let (footer, rest) = split_bottom(rest, 26.0);
    let foot_cells = row(
        Rect::new(
            footer.x,
            footer.y + 2.0,
            footer.width,
            24.0_f32.min(footer.height),
        ),
        &[Size::Fill(1.0), Size::Fill(1.0), Size::Fill(1.0)],
        3.0,
    );
    let dim = foot_cells.first().copied().unwrap_or(ZERO_RECT);
    let mono = foot_cells.get(1).copied().unwrap_or(ZERO_RECT);
    let mute = foot_cells.get(2).copied().unwrap_or(ZERO_RECT);

    let (cue_section, rest) = if rest.height >= 120.0 {
        let (cue, above) = split_bottom(rest, 40.0);
        let (_, above) = split_bottom(above, sec_gap.min(above.height));
        (cue, above)
    } else {
        (ZERO_RECT, rest)
    };
    let (cue_head, cue_slider) = split_top(cue_section, 16.0);
    let (cue_mute, cue_readout) = split_left(cue_head, if compact { 28.0 } else { 36.0 });

    let (lufs_readout, rest) = if rest.height >= 96.0 {
        let (lufs, above) = split_bottom(rest, 18.0);
        let (_, above) = split_bottom(above, 3.0_f32.min(above.height));
        (lufs, above)
    } else {
        (ZERO_RECT, rest)
    };

    let mut cursor = inset(rest, 0.0, 2.0);
    let surplus = (cursor.height - MIN_FADER_SECTION_HEIGHT).max(0.0);
    let (inserts_section, insert_slots, add_insert) = if sections.inserts && surplus >= 20.0 {
        let slot_h = if compact { 17.0 } else { 19.0 };
        let wanted_rows = master.inserts.len().clamp(1, MAX_VISIBLE_INSERTS);
        let desired = if master.inserts.is_empty() {
            34.0
        } else {
            wanted_rows as f32 * (slot_h + 2.0) + 16.0
        };
        let alloc = desired.min(if compact { 60.0 } else { 76.0 }).min(surplus);
        let (sec, after) = split_top(cursor, alloc);
        let (_, after) = split_top(after, sec_gap.min(after.height));
        cursor = after;
        let (slots, add) = layout_insert_rack(sec, master.inserts.len(), compact);
        (sec, slots, add)
    } else {
        (ZERO_RECT, Vec::new(), None)
    };

    let fader_section = cursor;
    let meter_w = if compact { 16.0 } else { 22.0 };
    let (fader, fader_track, fader_readout, meter, clip_led) =
        layout_fader_and_meter(fader_section, meter_w);

    MasterStripLayout {
        outer,
        color_bar,
        header,
        name,
        kind_badge,
        pdc_chip,
        inserts_section,
        insert_slots,
        add_insert,
        fader_section,
        fader,
        fader_track,
        fader_readout,
        meter,
        clip_led,
        lufs_readout,
        cue_section,
        cue_slider,
        cue_mute,
        cue_readout,
        footer,
        dim,
        mono,
        mute,
    }
}

/// Computes the layout for a standalone Cue / Audition Bus channel strip.
pub fn cue_strip_layout(rect: Rect, density: StripDensity) -> CueStripLayout {
    let outer = tidy(rect);
    let compact = density.is_compact();
    let pad_x = if compact { 4.0 } else { 5.0 };

    let (color_bar, body) = split_top(outer, COLOR_BAR_HEIGHT);
    let inner = inset(body, pad_x, 4.0);

    let header_h = if compact { 36.0 } else { 42.0 };
    let (header, rest) = split_top(inner, header_h);
    let (name, head_sub) = split_top(header, if compact { 18.0 } else { 22.0 });
    let (kind_badge, source_label) = split_left(head_sub, 26.0_f32.min(head_sub.width));

    let (footer, middle) = split_bottom(rest, 26.0);
    let mute = Rect::new(
        footer.x,
        footer.y + 2.0,
        footer.width,
        24.0_f32.min(footer.height),
    );
    let meter_w = if compact { 12.0 } else { 16.0 };
    let (fader, fader_track, fader_readout, meter, clip_led) =
        layout_fader_and_meter(inset(middle, 0.0, 2.0), meter_w);

    CueStripLayout {
        outer,
        color_bar,
        header,
        name,
        kind_badge,
        source_label,
        fader,
        fader_track,
        fader_readout,
        meter,
        clip_led,
        footer,
        mute,
    }
}
