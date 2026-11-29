use std::path::Path;

use purloom_core::{Meter, MeterMap, Tick};
use purloom_ui::views::{ArrangementAction, ControlPhase, DragPhase, NoteAction, NotesTool, Tone};

use super::names::display_text;
use crate::editor::AppAction;

pub(super) fn format_tempo(bpm: f64) -> String {
    let text = format!("{bpm:.3}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

pub(super) fn single_meter(meters: &MeterMap) -> Option<Meter> {
    match meters.entries() {
        [(Tick(0), meter)] => Some(*meter),
        _ => None,
    }
}

pub(super) fn signature_text(meters: &MeterMap) -> String {
    let first = meters.meter_at(Tick::ZERO);
    let text = format!("{}/{}", first.numerator(), first.denominator());
    match meters.entries().len().saturating_sub(1) {
        0 => text,
        later => format!("{text} +{later}"),
    }
}

pub(super) fn parse_signature(text: &str) -> Option<Meter> {
    let (beats, unit) = text.split_once('/')?;
    let number = |part: &str| {
        let part = part.trim();
        let digits = !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
        part.parse::<u8>().ok().filter(|_| digits)
    };
    Meter::new(number(beats)?, number(unit)?).ok()
}

pub(super) fn grid_label(step: i64, bar: i64) -> String {
    const WHOLE_NOTE: i64 = 3_840;
    if bar > 0 && step >= bar && step % bar == 0 {
        let bars = step / bar;
        return if bars == 1 {
            "1 bar".to_owned()
        } else {
            format!("{bars} bars")
        };
    }
    if step > 0 && WHOLE_NOTE % step == 0 {
        return format!("1/{}", WHOLE_NOTE / step);
    }
    format!("{step} ticks")
}

pub(super) fn visible_note<'a>(
    note: Option<(&'a str, Tone)>,
    chip: Option<&(String, Tone)>,
) -> Option<(&'a str, Tone)> {
    note.filter(|(text, _)| chip.is_none_or(|(shown, _)| shown.as_str() != *text))
}

pub(super) fn format_khz(rate: u32) -> String {
    format!("{} kHz", f64::from(rate) / 1000.0)
}

pub(super) fn plural(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("{count} {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

pub(super) fn folder_name(folder: &Path) -> String {
    folder.file_name().map_or_else(
        || display_text(&folder.to_string_lossy()),
        |name| display_text(&name.to_string_lossy()),
    )
}

pub(super) fn tool_id(tool: NotesTool) -> Option<&'static str> {
    AppAction::SetNotesTool(tool).shortcut_id()
}

pub(super) fn during_notes_tool_change(action: NoteAction) -> bool {
    matches!(
        action,
        NoteAction::SetTool { .. }
            | NoteAction::Draw {
                phase: ControlPhase::Cancel,
                ..
            }
            | NoteAction::Erase {
                phase: ControlPhase::Cancel,
                ..
            }
            | NoteAction::Velocity {
                phase: ControlPhase::Cancel,
                ..
            }
            | NoteAction::Move {
                phase: DragPhase::Cancel,
                ..
            }
            | NoteAction::Resize {
                phase: DragPhase::Cancel,
                ..
            }
            | NoteAction::Zoom { .. }
            | NoteAction::ScrollTimeline { .. }
    )
}

pub(super) fn replaces_selection(action: &ArrangementAction, mac: bool) -> bool {
    let modifiers = match action {
        ArrangementAction::ClickClip { modifiers, .. }
        | ArrangementAction::ClickEmpty { modifiers, .. }
        | ArrangementAction::Marquee { modifiers, .. }
        | ArrangementAction::ClickTrack { modifiers, .. } => modifiers,
        _ => return false,
    };
    !(modifiers.shift || modifiers.primary_for(mac))
}
