mod layout;
mod master;
mod model;
mod strip;
mod taper;
#[cfg(test)]
mod tests;

use purloom_gfx::{Command, Point, Rect};

use crate::layout::{split_left, tidy};
use crate::theme::{TEXT_10, TEXT_12};
use crate::{Align, Axis, Ui, WidgetId};

use master::{draw_cue_strip, draw_master_strip};
use strip::{draw_channel_strip, draw_pill_toggle, snapped_rect, CONSOLE};

pub use model::{MixStrip, MixerAction};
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

const CONSOLE_SCROLLBAR: WidgetId = CONSOLE.child(10);
const CONSOLE_DENSITY: WidgetId = CONSOLE.child(11);
const CONSOLE_SECTION_BASE: u64 = 20;

impl Ui {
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
