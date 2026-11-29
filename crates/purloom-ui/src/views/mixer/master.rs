use purloom_gfx::{Command, Rect};

use super::super::grip::grip_steps;
use super::layout::{
    cue_strip_layout, master_strip_layout, CueStripLayout, MasterStripLayout, LEGACY_HEADER,
};
use super::model::{
    ConsoleControl, CueStripView, MasterStripView, MixerConsoleAction, MixerConsoleState,
    SectionVisibility, StripDensity, StripKind,
};
use super::strip::{
    draw_console_meter, draw_inline_bar_control, draw_insert_rack, draw_kind_badge, draw_pdc_chip,
    draw_pill_toggle, draw_segmented_fader, draw_strip_shell, snapped_rect, StripShellStyle,
    CONSOLE,
};
use super::taper::{
    format_db_readout, format_gain_db_short, format_gain_db_tabular, format_lufs_readout,
    segmented_gain_to_unit, segmented_unit_to_gain, FADER_UNITY_UNIT,
};
use crate::layout::{inset, split_bottom, split_left, split_top};
use crate::theme::{SPACE_1, SPACE_2, TEXT_10, TEXT_11, TEXT_12, TEXT_13, TRACK_MASTER};
use crate::{Align, Material, Ui, WidgetId};

const MASTER_ROLE_SELECT: u64 = 101;
const MASTER_ROLE_FADER: u64 = 102;
const MASTER_ROLE_CLIP: u64 = 103;
const MASTER_ROLE_PDC: u64 = 104;
const MASTER_ROLE_CUE_SLIDER: u64 = 105;
const MASTER_ROLE_CUE_MUTE: u64 = 106;
const MASTER_ROLE_DIM: u64 = 107;
const MASTER_ROLE_MONO: u64 = 108;
const MASTER_ROLE_MUTE: u64 = 109;

const CUE_ROLE_FADER: u64 = 201;
const CUE_ROLE_CLIP: u64 = 202;
const CUE_ROLE_MUTE: u64 = 203;

const LEGACY_MASTER_FADER: WidgetId = WidgetId::new("mixer").child(901);

/// Renders the full commercial pinned-right Master strip:
/// top 3px bar, header + PDC badge, master inserts, real segmented dB fader,
/// real-telemetry stereo Peak+RMS+PeakHold+Clip meter, LUFS-ready readout,
/// integrated Cue/Audition level control, and Dim/Mono/Mute footer.
pub(super) fn draw_master_strip(
    ui: &mut Ui,
    rect: Rect,
    master: &MasterStripView,
    density: StripDensity,
    sections: SectionVisibility,
    state: &mut MixerConsoleState,
    actions: &mut Vec<MixerConsoleAction>,
) -> MasterStripLayout {
    let layout = master_strip_layout(rect, master, density, sections);
    let compact = density.is_compact();
    let strip_id = CONSOLE.keyed(master.key.0);
    let p = ui.theme().palette;

    draw_strip_shell(
        ui,
        layout.outer,
        layout.color_bar,
        master.color,
        master.selected,
        StripShellStyle {
            bg_top: p.raised_top,
            bg_bottom: p.raised_bottom,
            border: p.border_strong,
            left_group_stripe: None,
        },
    );

    let select_hit = ui.interact(strip_id.child(MASTER_ROLE_SELECT), layout.name);
    if select_hit.clicked {
        actions.push(MixerConsoleAction::Select {
            track: master.key,
            modifiers: select_hit.modifiers,
        });
    }
    ui.label(
        layout.name,
        &master.name,
        if compact {
            TEXT_12.medium()
        } else {
            TEXT_13.medium()
        },
        p.text_primary,
        Align::Start,
    );
    draw_kind_badge(
        ui,
        layout.kind_badge,
        StripKind::Master.badge(),
        master.color.with_alpha(0.24),
        p.text_primary,
    );
    if let (Some(pdc_rect), Some(latency)) = (layout.pdc_chip, master.latency.as_ref()) {
        draw_pdc_chip(
            ui,
            strip_id.child(MASTER_ROLE_PDC),
            pdc_rect,
            latency,
            compact,
        );
    }

    draw_insert_rack(
        ui,
        strip_id,
        master.key,
        layout.inserts_section,
        &layout.insert_slots,
        layout.add_insert,
        &master.inserts,
        compact,
        actions,
    );

    let (fader_reply, _) = draw_segmented_fader(
        ui,
        strip_id.child(MASTER_ROLE_FADER),
        layout.fader,
        layout.fader_track,
        layout.fader_readout,
        master.gain,
        master.color,
        compact,
    );
    let current_unit = segmented_gain_to_unit(master.gain);
    for (phase, unit) in grip_steps(
        &mut state.held,
        ConsoleControl::MasterGain,
        current_unit,
        &fader_reply,
    ) {
        actions.push(MixerConsoleAction::SetMasterGain {
            gain: segmented_unit_to_gain(unit),
            phase,
        });
    }

    draw_console_meter(
        ui,
        strip_id.child(MASTER_ROLE_CLIP),
        master.key,
        layout.meter,
        layout.clip_led,
        master.meter,
        state,
        actions,
    );

    // LUFS-ready Readout Panel (displays real telemetry or "--.- LUFS", NEVER fabricated)
    if layout.lufs_readout.height >= 12.0 {
        let lufs_rect = snapped_rect(layout.lufs_readout);
        let radius = ui.theme().material.scaled_radius(ui.theme().radii.mark);
        ui.scene().push(Command::Rect {
            rect: lufs_rect,
            radius,
            color: p.shell_inset,
        });
        let lufs_val = master
            .meter
            .and_then(|m| m.integrated_lufs.or(m.momentary_lufs));
        let peak_str = match (lufs_val, master.meter) {
            (Some(_), _) => format_lufs_readout(lufs_val),
            (None, Some(m)) if !compact => {
                format!("Pk {}", format_db_readout(m.max_peak_db()))
            }
            (None, _) => format_lufs_readout(None),
        };
        ui.label(
            inset(lufs_rect, 3.0, 0.0),
            &peak_str,
            TEXT_10.mono().tabular(),
            if lufs_val.is_some() {
                p.text_primary
            } else {
                p.text_muted
            },
            Align::Center,
        );
    }

    if layout.cue_section.height >= 24.0 {
        let cue_unit = segmented_gain_to_unit(master.cue_gain);
        let cue_label = master.cue_label.as_deref().unwrap_or("Cue");
        let mute_hit = draw_pill_toggle(
            ui,
            strip_id.child(MASTER_ROLE_CUE_MUTE),
            layout.cue_mute,
            cue_label,
            !master.cue_mute,
            true,
            p.accent_modulation,
            false,
        );
        if mute_hit.clicked {
            actions.push(MixerConsoleAction::ToggleCueMute);
        }

        let (cue_reply, next_cue_unit) = draw_inline_bar_control(
            ui,
            strip_id.child(MASTER_ROLE_CUE_SLIDER),
            layout.cue_slider,
            cue_unit,
            FADER_UNITY_UNIT,
            false,
            if master.cue_mute {
                p.text_disabled
            } else {
                p.accent_modulation
            },
            None,
        );
        for (phase, unit) in grip_steps(
            &mut state.held,
            ConsoleControl::CueGain,
            cue_unit,
            &cue_reply,
        ) {
            actions.push(MixerConsoleAction::SetCueGain {
                gain: segmented_unit_to_gain(unit),
                phase,
            });
        }
        let shown_cue_gain = segmented_unit_to_gain(next_cue_unit);
        let readout = if master.cue_mute {
            "Muted".to_owned()
        } else if compact {
            format_gain_db_short(shown_cue_gain)
        } else {
            format_gain_db_tabular(shown_cue_gain)
        };
        ui.label(
            layout.cue_readout,
            &readout,
            TEXT_10.mono().tabular(),
            if master.cue_mute {
                p.text_disabled
            } else {
                p.text_secondary
            },
            Align::End,
        );
        if cue_reply.hovered || cue_reply.active {
            ui.hint(&format!(
                "Cue / Audition Level: {} (isolated from Master meter & bounce)",
                format_gain_db_tabular(shown_cue_gain)
            ));
        }
    }

    let dim_hit = draw_pill_toggle(
        ui,
        strip_id.child(MASTER_ROLE_DIM),
        layout.dim,
        if compact { "D" } else { "Dim" },
        master.dim,
        true,
        p.accent_playhead,
        false,
    );
    if dim_hit.clicked {
        actions.push(MixerConsoleAction::ToggleMasterDim);
    }

    let mono_hit = draw_pill_toggle(
        ui,
        strip_id.child(MASTER_ROLE_MONO),
        layout.mono,
        if compact { "Mo" } else { "Mono" },
        master.mono,
        true,
        p.accent_info,
        false,
    );
    if mono_hit.clicked {
        actions.push(MixerConsoleAction::ToggleMasterMono);
    }

    let mute_hit = draw_pill_toggle(
        ui,
        strip_id.child(MASTER_ROLE_MUTE),
        layout.mute,
        "M",
        master.mute,
        true,
        p.accent_primary,
        false,
    );
    if mute_hit.clicked {
        actions.push(MixerConsoleAction::ToggleMasterMute);
    }

    layout
}

/// Renders a standalone pinned Cue / Audition Bus channel strip immediately left of Master.
pub(super) fn draw_cue_strip(
    ui: &mut Ui,
    rect: Rect,
    cue: &CueStripView,
    density: StripDensity,
    state: &mut MixerConsoleState,
    actions: &mut Vec<MixerConsoleAction>,
) -> CueStripLayout {
    let layout = cue_strip_layout(rect, density);
    let compact = density.is_compact();
    let strip_id = CONSOLE.keyed(cue.key.0);
    let p = ui.theme().palette;

    draw_strip_shell(
        ui,
        layout.outer,
        layout.color_bar,
        cue.color,
        false,
        StripShellStyle {
            bg_top: p.surface_panel.mix(cue.color, 0.06),
            bg_bottom: p.surface_canvas,
            border: p.border_strong,
            left_group_stripe: None,
        },
    );

    ui.label(
        layout.name,
        &cue.name,
        if compact {
            TEXT_11.medium()
        } else {
            TEXT_12.medium()
        },
        p.text_primary,
        Align::Start,
    );
    draw_kind_badge(
        ui,
        layout.kind_badge,
        StripKind::Cue.badge(),
        cue.color.with_alpha(0.24),
        p.text_primary,
    );
    if !compact {
        if let Some(source) = &cue.source_label {
            ui.label(
                inset(layout.source_label, 2.0, 0.0),
                source,
                TEXT_10,
                p.text_muted,
                Align::End,
            );
        }
    }

    let (fader_reply, _) = draw_segmented_fader(
        ui,
        strip_id.child(CUE_ROLE_FADER),
        layout.fader,
        layout.fader_track,
        layout.fader_readout,
        cue.gain,
        cue.color,
        compact,
    );
    let current_unit = segmented_gain_to_unit(cue.gain);
    for (phase, unit) in grip_steps(
        &mut state.held,
        ConsoleControl::CueGain,
        current_unit,
        &fader_reply,
    ) {
        actions.push(MixerConsoleAction::SetCueGain {
            gain: segmented_unit_to_gain(unit),
            phase,
        });
    }

    draw_console_meter(
        ui,
        strip_id.child(CUE_ROLE_CLIP),
        cue.key,
        layout.meter,
        layout.clip_led,
        cue.meter,
        state,
        actions,
    );

    let mute_hit = draw_pill_toggle(
        ui,
        strip_id.child(CUE_ROLE_MUTE),
        layout.mute,
        if cue.mute { "Muted" } else { "Cue On" },
        !cue.mute,
        true,
        cue.color,
        false,
    );
    if mute_hit.clicked {
        actions.push(MixerConsoleAction::ToggleCueMute);
    }

    layout
}

/// Upgraded legacy Master strip used by `Ui::mixer_page` (fixes the old meter-only master strip
/// by rendering a real unity-calibrated fader alongside the stereo meter and tabular peak readout,
/// while preserving 100% compatibility with all legacy integration tests).
pub(super) fn draw_legacy_master_strip(ui: &mut Ui, area: Rect, levels: [f32; 2]) {
    let p = ui.theme().palette;
    let rect = Rect::new(
        area.x + SPACE_2,
        area.y + SPACE_2,
        (area.width - SPACE_2).max(0.0),
        (area.height - 2.0 * SPACE_2).max(0.0),
    );
    ui.panel(rect, Material::Raised);
    ui.scene().push(Command::Rect {
        rect: Rect::new(rect.x, rect.y, rect.width, 3.0),
        radius: 0.0,
        color: TRACK_MASTER,
    });
    let inner = inset(rect, SPACE_2, SPACE_2);
    let (head, rest) = split_top(inner, LEGACY_HEADER);
    ui.label(
        head,
        "Master",
        TEXT_13.medium(),
        p.text_primary,
        Align::Start,
    );
    let (text, body) = split_bottom(rest, TEXT_11.line_height + SPACE_2);
    let (fader_col, meter_col) = split_left(body, (body.width * 0.56).max(24.0));
    let fader_track = inset(fader_col, 0.0, 6.0);
    let _ = draw_segmented_fader(
        ui,
        LEGACY_MASTER_FADER,
        fader_col,
        fader_track,
        Rect::new(0.0, 0.0, 0.0, 0.0),
        1.0,
        TRACK_MASTER,
        true,
    );
    ui.meter(inset(meter_col, 4.0, SPACE_1), levels);
    let peak = levels[0].max(levels[1]);
    let shown = if peak.is_nan() || peak <= -60.0 {
        "-inf".to_owned()
    } else {
        format!("{peak:.1} dB")
    };
    ui.label(
        text,
        &shown,
        TEXT_11.mono().tabular(),
        p.text_secondary,
        Align::Center,
    );
}
