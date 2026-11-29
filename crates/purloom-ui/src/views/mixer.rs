mod layout;
mod master;
mod model;
mod strip;
mod taper;
#[cfg(test)]
mod tests;

use purloom_gfx::{Command, Point, Rect};

use super::grip::grip_steps;
use super::{gain_text, pan_text};
use crate::layout::{inset, split_bottom, split_left, split_right, split_top, tidy};
use crate::theme::{SPACE_2, TEXT_10, TEXT_11, TEXT_12, TEXT_13};
use crate::{Align, Axis, Fader, Material, Slider, Ui, WidgetId};

use layout::{
    LEGACY_BAR_HEIGHT, LEGACY_DEVICE_ROW, LEGACY_HEADER, LEGACY_MASTER_WIDTH,
    LEGACY_MAX_DEVICE_ROWS, LEGACY_STRIP_WIDTH,
};
use master::{draw_cue_strip, draw_legacy_master_strip, draw_master_strip};
use model::LegacyControl;
use strip::{draw_channel_strip, draw_pill_toggle, latest_press_modifiers, snapped_rect, CONSOLE};

pub use layout::{mixer_strip_rect, page_strip_rect, strip_geometry};
pub use model::{MixStrip, MixerAction, MixerState, MixerView, StripGeometry};
pub use taper::{fader_gain, fader_unit};

#[allow(unused_imports)]
pub use layout::{
    channel_strip_layout, console_layout, cue_strip_layout, master_strip_layout,
    visible_console_strips, ChannelStripLayout, ConsoleLayout, ConsoleStripSlot, CueStripLayout,
    GroupBracketSpan, InsertSlotLayout, MasterStripLayout, SendRowLayout,
};
#[allow(unused_imports)]
pub use model::{
    ChannelStripView, CueStripView, InsertSlotView, MasterStripView, MeterTelemetry,
    MixerConsoleAction, MixerConsoleState, MixerConsoleView, MixerDeviceKey, MixerSection,
    MixerTrackKey, MonitorMode, PdcLatency, SectionVisibility, SendSlotView, SendTap, StripDensity,
    StripKind, PEAK_HOLD_DECAY_DB_PER_SEC, PEAK_HOLD_SECONDS,
};
#[allow(unused_imports)]
pub use taper::{
    format_db_readout, format_gain_db_short, format_gain_db_tabular, format_lufs_readout,
    format_pdc_badge, format_pdc_detail, format_stereo_width, segmented_db_to_unit,
    segmented_gain_to_unit, segmented_unit_to_db, segmented_unit_to_gain, FADER_MAX_DB,
    FADER_MIN_DB, FADER_SCALE_MARKS_DB, FADER_UNITY_DB, FADER_UNITY_UNIT,
};

const MIXER: WidgetId = WidgetId::new("mixer");
const BAR: WidgetId = MIXER.child(1);
const SELECT: u64 = 100;
const MUTE: u64 = 200;
const SOLO: u64 = 300;
const ARM: u64 = 400;
const PAN: u64 = 500;
const FADER: u64 = 600;
const DEVICES: u64 = 700;

const CONSOLE_SCROLLBAR: WidgetId = CONSOLE.child(10);
const CONSOLE_DENSITY: WidgetId = CONSOLE.child(11);
const CONSOLE_SECTION_BASE: u64 = 20;

impl Ui {
    /// Legacy mixer page entry point preserved 100% compatible with existing callers and tests.
    pub fn mixer_page(
        &mut self,
        area: Rect,
        view: &MixerView,
        state: &mut MixerState,
    ) -> Vec<MixerAction> {
        let area = tidy(area);
        let mut actions = Vec::new();
        if area.width <= 0.0 || area.height <= 0.0 {
            return actions;
        }
        let p = self.theme().palette;
        self.scene().push(Command::Rect {
            rect: area,
            radius: 0.0,
            color: p.shell_base,
        });
        let (bar, body) = split_bottom(area, LEGACY_BAR_HEIGHT);
        let (master_area, strips_area) = split_right(body, LEGACY_MASTER_WIDTH + SPACE_2);
        let content = view.strips.len() as f32 * (LEGACY_STRIP_WIDTH + SPACE_2) + SPACE_2;
        let wheel = self.wheel_over(strips_area);
        if wheel != 0.0 {
            state.scroll.offset =
                crate::wheel_offset(content, strips_area.width, state.scroll.offset, wheel);
        }
        self.scrollbar(
            BAR,
            Rect::new(strips_area.x, bar.y, strips_area.width, LEGACY_BAR_HEIGHT),
            Axis::Horizontal,
            content,
            strips_area.width,
            &mut state.scroll,
        );
        self.push_clip(strips_area);
        for (index, strip) in view.strips.iter().enumerate() {
            let rect = mixer_strip_rect(
                Rect::new(
                    strips_area.x,
                    strips_area.y,
                    strips_area.width,
                    strips_area.height + LEGACY_BAR_HEIGHT,
                ),
                index,
                state.scroll.offset,
            );
            if rect.right() < strips_area.x || rect.x > strips_area.right() {
                continue;
            }
            self.legacy_mixer_strip(rect, index, strip, state, &mut actions);
        }
        if view.strips.is_empty() {
            self.label(
                strips_area,
                "Add a track to see its channel strip",
                TEXT_12,
                p.text_muted,
                Align::Center,
            );
        }
        self.pop_clip();
        if let Some(levels) = view.master {
            draw_legacy_master_strip(self, master_area, levels);
        }
        actions
    }

    fn legacy_mixer_strip(
        &mut self,
        rect: Rect,
        index: usize,
        strip: &MixStrip,
        state: &mut MixerState,
        actions: &mut Vec<MixerAction>,
    ) {
        let p = self.theme().palette;
        let id = |base: u64| MIXER.child(base + index as u64);
        self.panel(rect, Material::Raised);
        if strip.selected {
            self.scene().push(Command::Outline {
                rect,
                radius: crate::theme::RADIUS_PANEL,
                width: 2.0,
                color: p.accent_selection,
            });
        }
        let g = strip_geometry(rect, strip.devices.len());
        let inner = inset(rect, SPACE_2, SPACE_2);
        let (head, _) = split_top(inner, LEGACY_HEADER);
        self.scene().push(Command::Rect {
            rect: Rect::new(head.x, head.y + 3.0, 6.0, head.height - 6.0),
            radius: 2.0,
            color: strip.color,
        });
        let hit = self.interact(id(SELECT), g.name);
        self.label(
            g.name,
            &strip.name,
            TEXT_13.medium(),
            p.text_primary,
            Align::Start,
        );
        if hit.clicked {
            actions.push(MixerAction::Select {
                track: index,
                modifiers: hit.modifiers,
            });
        }
        let mute = self.toggle(id(MUTE), g.mute, "M", strip.mute);
        let solo = self.toggle(id(SOLO), g.solo, "S", strip.solo);
        if mute.clicked {
            actions.push(MixerAction::Mute(index));
        }
        if solo.clicked {
            actions.push(MixerAction::Solo {
                track: index,
                modifiers: latest_press_modifiers(self),
            });
        }
        if strip.can_arm {
            let arm = self.toggle(id(ARM), g.arm, "R", strip.armed);
            if arm.clicked {
                actions.push(MixerAction::Arm(index));
            }
        } else {
            self.label(g.arm, "R", TEXT_11, p.text_disabled, Align::Center);
        }
        if let Some(text) = &strip.arm_note {
            let ink = if strip.armed {
                p.accent_record
            } else {
                p.text_muted
            };
            self.label(g.note, text, TEXT_10, ink, Align::Start);
        }
        let shown_pan = strip.pan.clamp(-1.0, 1.0);
        let pan = self.slider(
            id(PAN),
            g.pan,
            &Slider {
                value: (shown_pan + 1.0) / 2.0,
                default: 0.5,
                bipolar: true,
                color: strip.color,
            },
        );
        for (phase, unit) in grip_steps(
            &mut state.held,
            LegacyControl::Pan(index),
            (shown_pan + 1.0) / 2.0,
            &pan,
        ) {
            actions.push(MixerAction::Pan {
                track: index,
                pan: unit * 2.0 - 1.0,
                phase,
            });
        }
        let shown = pan.changed.map_or(shown_pan, |unit| unit * 2.0 - 1.0);
        self.label(
            g.pan_text,
            &pan_text(shown),
            TEXT_11.mono(),
            p.text_secondary,
            Align::Center,
        );
        let unit = fader_unit(strip.gain);
        let fader = self.fader(
            id(FADER),
            g.fader,
            &Fader {
                value: unit,
                default: fader_unit(1.0),
                display: &gain_text(strip.gain),
                color: strip.color,
            },
        );
        for (phase, value) in grip_steps(&mut state.held, LegacyControl::Gain(index), unit, &fader)
        {
            actions.push(MixerAction::Gain {
                track: index,
                gain: fader_gain(value),
                phase,
            });
        }
        if g.meter.height >= 1.0 {
            match strip.level_db {
                Some(levels) => self.meter(g.meter, levels),
                None => self.meter_idle(g.meter),
            }
        }
        self.legacy_device_list(g.devices, index, strip, actions);
    }

    fn legacy_device_list(
        &mut self,
        list: Rect,
        index: usize,
        strip: &MixStrip,
        actions: &mut Vec<MixerAction>,
    ) {
        let p = self.theme().palette;
        if strip.devices.is_empty() {
            self.label(list, "No devices", TEXT_10, p.text_disabled, Align::Start);
            return;
        }
        let hit = self.interact(MIXER.child(DEVICES + index as u64), list);
        if hit.clicked {
            actions.push(MixerAction::Devices(index));
        }
        for (row, name) in strip
            .devices
            .iter()
            .take(LEGACY_MAX_DEVICE_ROWS)
            .enumerate()
        {
            let line = Rect::new(
                list.x,
                list.y + row as f32 * LEGACY_DEVICE_ROW,
                list.width,
                LEGACY_DEVICE_ROW,
            );
            let more =
                row + 1 == LEGACY_MAX_DEVICE_ROWS && strip.devices.len() > LEGACY_MAX_DEVICE_ROWS;
            let text = if more {
                format!("{name} +{}", strip.devices.len() - LEGACY_MAX_DEVICE_ROWS)
            } else {
                name.clone()
            };
            self.label(line, &text, TEXT_10, p.text_secondary, Align::Start);
        }
    }

    /// Commercial-grade DAW Mixer Console page:
    /// - Dual `StripDensity::{Normal (100px / Master 124px), Compact (72px / Master 96px)}`
    /// - Structured channel strips (top 3px bar, header + fold + kind badge + PDC chip, inserts rack
    ///   with bypass strikethrough + `+`, dynamic N-sends with pre/post tap + level bar + `+`,
    ///   Pan + Stereo Width, segmented dB fader `-60/-24/-6/0/+6 dB`, real-telemetry stereo Peak+RMS+Clip meter,
    ///   Footer M/S/R/Mon/Cue)
    /// - Group folder hierarchy (brackets + child tint + transitive collapse)
    /// - Separated Return / FX Bus bank, optional pinned Cue Bus strip, and full pinned Master strip
    ///   with real fader, stereo Peak/RMS/LUFS readout, master inserts, PDC, and Cue/Audition control.
    pub fn mixer_console_page(
        &mut self,
        area: Rect,
        view: &MixerConsoleView,
        state: &mut MixerConsoleState,
    ) -> Vec<MixerConsoleAction> {
        let area = tidy(area);
        let mut actions = Vec::new();
        if area.width <= 0.0 || area.height <= 0.0 {
            return actions;
        }

        let p = self.theme().palette;
        self.scene().push(Command::Rect {
            rect: area,
            radius: 0.0,
            color: p.shell_base,
        });

        let density = view.density.unwrap_or(state.density);
        let sections = view.sections.unwrap_or(state.sections);
        let layout = console_layout(area, view, density, state.scroll.offset);

        if layout.toolbar.height > 0.0 {
            self.draw_console_toolbar(&layout, view, density, sections, state, &mut actions);
        }

        let wheel = self.wheel_over(layout.strips_viewport);
        if wheel != 0.0 {
            state.scroll.offset = crate::wheel_offset(
                layout.content_width,
                layout.strips_viewport.width,
                state.scroll.offset,
                wheel,
            );
        }
        self.scrollbar(
            CONSOLE_SCROLLBAR,
            layout.scrollbar,
            Axis::Horizontal,
            layout.content_width,
            layout.strips_viewport.width,
            &mut state.scroll,
        );

        // Recompute strip x positions after wheel/scrollbar scroll update so rendering is crisp
        let layout = console_layout(area, view, density, state.scroll.offset);

        self.push_clip(layout.strips_viewport);

        for bracket in &layout.group_brackets {
            if bracket.rect.right() < layout.strips_viewport.x
                || bracket.rect.x > layout.strips_viewport.right()
            {
                continue;
            }
            let r = snapped_rect(bracket.rect);
            self.scene().push(Command::Rect {
                rect: r,
                radius: 1.5,
                color: bracket.color.with_alpha(0.75),
            });
            for tick_x in [r.x, (r.right() - 2.0).max(r.x)] {
                self.scene().push(Command::Rect {
                    rect: Rect::new(tick_x, r.y, 2.0, r.height + 2.0),
                    radius: 0.0,
                    color: bracket.color,
                });
            }
        }

        let (regular, return_strips) = visible_console_strips(view.strips, view.returns);
        let ordered: Vec<&ChannelStripView> = regular.into_iter().chain(return_strips).collect();

        for (slot, strip) in layout.visible_strips.iter().zip(ordered.iter()) {
            if slot.rect.right() < layout.strips_viewport.x
                || slot.rect.x > layout.strips_viewport.right()
            {
                continue;
            }
            draw_channel_strip(
                self,
                slot.rect,
                strip,
                density,
                sections,
                state,
                &mut actions,
            );
        }

        if let Some(sep) = layout.returns_separator {
            if sep.right() >= layout.strips_viewport.x && sep.x <= layout.strips_viewport.right() {
                let cx = sep.center().x.round();
                self.scene().push(Command::Line {
                    from: Point::new(cx, sep.y + 8.0),
                    to: Point::new(cx, (sep.bottom() - 8.0).max(sep.y + 8.0)),
                    width: 1.5,
                    color: p.border_strong,
                });
            }
        }

        if layout.visible_strips.is_empty() {
            self.label(
                layout.strips_viewport,
                "Add a track to see its channel strip",
                TEXT_12,
                p.text_muted,
                Align::Center,
            );
        }
        self.pop_clip();

        if let (Some(cue_rect), Some(cue)) = (layout.cue_rect, view.cue) {
            draw_cue_strip(self, cue_rect, cue, density, state, &mut actions);
        }

        let div_x = layout.master_divider.center().x.round();
        self.scene().push(Command::Line {
            from: Point::new(div_x, layout.master_divider.y),
            to: Point::new(div_x, layout.master_divider.bottom()),
            width: 1.5,
            color: p.border_strong,
        });
        draw_master_strip(
            self,
            layout.master_rect,
            view.master,
            density,
            sections,
            state,
            &mut actions,
        );

        actions
    }

    fn draw_console_toolbar(
        &mut self,
        layout: &ConsoleLayout,
        view: &MixerConsoleView,
        density: StripDensity,
        sections: SectionVisibility,
        state: &mut MixerConsoleState,
        actions: &mut Vec<MixerConsoleAction>,
    ) {
        let p = self.theme().palette;
        let bar = snapped_rect(layout.toolbar);
        self.scene().push(Command::Rect {
            rect: bar,
            radius: 0.0,
            color: p.surface_panel,
        });
        self.scene().push(Command::Line {
            from: Point::new(bar.x, bar.bottom() - 0.5),
            to: Point::new(bar.right(), bar.bottom() - 0.5),
            width: 1.0,
            color: p.border_subtle,
        });

        if layout.density_toggle.width >= 48.0 {
            let (left_half, right_half) =
                split_left(layout.density_toggle, layout.density_toggle.width * 0.5);
            let norm_hit = draw_pill_toggle(
                self,
                CONSOLE_DENSITY.child(0),
                left_half,
                StripDensity::Normal.label(),
                density == StripDensity::Normal,
                true,
                p.accent_selection,
                false,
            );
            let comp_hit = draw_pill_toggle(
                self,
                CONSOLE_DENSITY.child(1),
                right_half,
                StripDensity::Compact.label(),
                density == StripDensity::Compact,
                true,
                p.accent_selection,
                false,
            );
            if norm_hit.clicked && density != StripDensity::Normal {
                state.density = StripDensity::Normal;
                actions.push(MixerConsoleAction::SetDensity(StripDensity::Normal));
            } else if comp_hit.clicked && density != StripDensity::Compact {
                state.density = StripDensity::Compact;
                actions.push(MixerConsoleAction::SetDensity(StripDensity::Compact));
            }
        }

        for (idx, &(section, rect)) in layout.section_toggles.iter().enumerate() {
            if rect.width < 18.0 {
                continue;
            }
            let on = sections.is_visible(section);
            let hit = draw_pill_toggle(
                self,
                CONSOLE.child(CONSOLE_SECTION_BASE + idx as u64),
                rect,
                section.label(),
                on,
                true,
                p.accent_info,
                false,
            );
            if hit.clicked {
                state.sections.toggle(section);
                actions.push(MixerConsoleAction::ToggleSection(section));
            }
        }

        if layout.total_pdc_rect.width >= 48.0 {
            let pdc_text = match view.master.latency.as_ref() {
                Some(lat) if !lat.is_zero() => {
                    format!("PDC {}", format_pdc_badge(lat, false).unwrap_or_default())
                }
                _ => "PDC 0.0 ms".to_owned(),
            };
            let ink = if view
                .master
                .latency
                .as_ref()
                .is_some_and(|lat| lat.constrained)
            {
                p.latency_warn
            } else {
                p.text_muted
            };
            self.label(
                layout.total_pdc_rect,
                &pdc_text,
                TEXT_10.mono().tabular(),
                ink,
                Align::End,
            );
        }
    }
}
