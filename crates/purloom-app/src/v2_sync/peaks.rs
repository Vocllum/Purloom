use purloom_core::{ClipId, KeySignatureSpec, LaneId, Tick, TrackId, MAX_TIME};
use purloom_features::{ChordVm, ClipKindVm, StudioViewModel};
use purloom_ui_core::PPQ;

use crate::studio::Studio;
use crate::waveforms::PyramidState;

use super::V2SyncState;

const WAVEFORM_COLUMNS: usize = 256;
const COMP_TAKE_PEAK_COLUMNS: usize = 256;
const MASTER_WAVEFORM_COLUMNS: usize = 512;

pub(super) fn ready_waveform_count(studio: &Studio) -> usize {
    studio
        .project()
        .assets()
        .keys()
        .filter(|&&aid| matches!(studio.waveform_state(aid), Some(PyramidState::Ready(_))))
        .count()
}

pub(super) fn needs_waveform_refresh(studio: &Studio, vm: &StudioViewModel) -> bool {
    let project = studio.project();
    let clip_needs = vm.clips.iter().any(|c| {
        c.kind == ClipKindVm::Audio
            && c.peaks.is_empty()
            && project
                .clips()
                .get(&ClipId(c.id))
                .and_then(|clip| studio.waveform_state(clip.asset))
                .is_some_and(|st| matches!(st, PyramidState::Ready(_)))
    });
    if clip_needs {
        return true;
    }
    vm.comp_takes.iter().any(|t| {
        t.peaks.is_empty()
            && t.source_clip_id
                .and_then(|cid| project.clips().get(&ClipId(cid)))
                .and_then(|clip| studio.waveform_state(clip.asset))
                .is_some_and(|st| matches!(st, PyramidState::Ready(_)))
    })
}

pub(super) fn sync_clip_peaks(studio: &Studio, vm: &mut StudioViewModel) {
    for clip_vm in &mut vm.clips {
        if clip_vm.kind != ClipKindVm::Audio {
            continue;
        }
        let peaks = studio.clip_peaks(ClipId(clip_vm.id), WAVEFORM_COLUMNS);
        if !peaks.is_empty() {
            clip_vm.peaks = peaks;
        }
    }
}

pub(super) fn sync_comp_audition(studio: &Studio, vm: &mut StudioViewModel) {
    let audition_idx = studio.audition_take_lane(TrackId(vm.selected_track_id));
    vm.comp_audition = audition_idx.is_some();
    for (idx, take) in vm.comp_takes.iter_mut().enumerate() {
        take.solo = audition_idx == Some(idx);
    }
}

pub(super) fn sync_comp_takes(studio: &Studio, vm: &mut StudioViewModel) {
    sync_comp_audition(studio, vm);
    for take in &mut vm.comp_takes {
        take.peaks = studio.take_lane_peaks(LaneId(take.id), COMP_TAKE_PEAK_COLUMNS);
    }
}

pub(super) fn sync_comp_clip_props(
    studio: &Studio,
    prev: &StudioViewModel,
    next: &mut StudioViewModel,
    gen_changed: bool,
) {
    let ref_clip_id = next
        .comp_takes
        .iter()
        .filter_map(|t| t.source_clip_id)
        .next()
        .or_else(|| {
            (next.selected_clip_id != 0
                && studio
                    .project()
                    .clips()
                    .contains_key(&ClipId(next.selected_clip_id)))
            .then_some(next.selected_clip_id)
        });
    if let Some(mix) = ref_clip_id.and_then(|cid| studio.project().clip_mix_props(ClipId(cid))) {
        let bpm = next.bpm.max(20.0);
        let ticks_to_ms =
            |ticks: i64| -> f32 { ((ticks.max(0) as f64 / PPQ) * (60_000.0 / bpm)) as f32 };
        next.comp_clip_gain_db = mix.gain_db;
        next.comp_fade_in_ms = ticks_to_ms(mix.fade_in_ticks.0);
        next.comp_fade_out_ms = ticks_to_ms(mix.fade_out_ticks.0);
        return;
    }
    if !gen_changed {
        next.comp_clip_gain_db = prev.comp_clip_gain_db;
        next.comp_fade_in_ms = prev.comp_fade_in_ms;
        next.comp_fade_out_ms = prev.comp_fade_out_ms;
    }
}

pub(super) fn master_peak_range(vm: &StudioViewModel) -> (Tick, Tick) {
    let origin = if vm.arranger_origin_tick.is_finite() {
        vm.arranger_origin_tick.max(0.0)
    } else {
        0.0
    };
    let bar_ticks = vm.bar_ticks().max(1.0);
    let span = f64::from(vm.visible_bars.max(4)) * bar_ticks;
    let start_i64 = (origin.round() as i64).clamp(0, MAX_TIME - 1);
    let span_i64 = (span.round() as i64).max(1);
    let end_i64 = start_i64.saturating_add(span_i64).min(MAX_TIME);
    (Tick(start_i64), Tick(end_i64.max(start_i64 + 1)))
}

pub(super) fn sync_master_waveform_peaks(
    studio: &mut Studio,
    vm: &mut StudioViewModel,
    sync: &mut V2SyncState,
) {
    let range = master_peak_range(vm);
    sync.last_master_peak_range = Some(range);
    let peaks = studio.master_waveform_peaks(range.0, range.1, MASTER_WAVEFORM_COLUMNS);
    if peaks
        .iter()
        .any(|&(lo, hi)| lo.abs() > 1.0e-5 || hi.abs() > 1.0e-5)
    {
        vm.master_peaks = peaks;
    } else {
        vm.master_peaks.clear();
    }
}

pub(super) fn sync_chords_and_pr_auto(
    studio: &Studio,
    prev: &StudioViewModel,
    next: &mut StudioViewModel,
    gen_changed: bool,
) {
    sync_chords_for_selected_clip(studio, next);
    let track_auto = next
        .selected_track()
        .map(|t| t.auto_points.clone())
        .unwrap_or_default();
    if !track_auto.is_empty() {
        next.piano_roll_auto = track_auto;
    } else if !gen_changed && next.selected_clip_id == prev.selected_clip_id {
        next.piano_roll_auto = prev.piano_roll_auto.clone();
    } else {
        next.piano_roll_auto.clear();
    }
}

pub(super) fn sync_chords_and_pr_auto_in_place(studio: &Studio, vm: &mut StudioViewModel) {
    sync_chords_for_selected_clip(studio, vm);
    let track_auto = vm
        .selected_track()
        .map(|t| t.auto_points.clone())
        .unwrap_or_default();
    if !track_auto.is_empty() {
        vm.piano_roll_auto = track_auto;
    }
}

fn sync_chords_for_selected_clip(studio: &Studio, vm: &mut StudioViewModel) {
    let clip_id = ClipId(vm.selected_clip_id);
    if vm.selected_clip_id == 0 || studio.project().note_clip(clip_id).is_none() {
        vm.chords.clear();
        return;
    }
    let key_sig = studio
        .key_signature()
        .or_else(|| studio.detect_clip_key_signature(clip_id));
    vm.chords = studio
        .detect_clip_chords(clip_id)
        .into_iter()
        .map(|ch| {
            let start_beat = (ch.start_tick.0 as f64 / PPQ) as f32;
            let len_beats = ((ch.end_tick.0 - ch.start_tick.0).max(1) as f64 / PPQ) as f32;
            let roman = key_sig
                .and_then(|ks| chord_roman_numeral(&ch.label, ks))
                .unwrap_or_default();
            ChordVm {
                name: ch.label,
                roman,
                start_beat,
                len_beats,
            }
        })
        .collect();
}

fn chord_roman_numeral(label: &str, key_sig: KeySignatureSpec) -> Option<String> {
    let bytes = label.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let (root_pc, rest) = if label.len() >= 2 {
        match &label[..2] {
            "C#" | "Db" => (1_u8, &label[2..]),
            "D#" | "Eb" => (3_u8, &label[2..]),
            "F#" | "Gb" => (6_u8, &label[2..]),
            "G#" | "Ab" => (8_u8, &label[2..]),
            "A#" | "Bb" => (10_u8, &label[2..]),
            _ => (parse_natural_pc(bytes[0])?, &label[1..]),
        }
    } else {
        (parse_natural_pc(bytes[0])?, "")
    };

    const DEGREES: [&str; 12] = [
        "I", "bII", "II", "bIII", "III", "IV", "#IV", "V", "bVI", "VI", "bVII", "VII",
    ];
    let semi = (root_pc + 12 - (key_sig.root_pitch_class % 12)) % 12;
    let base = DEGREES[usize::from(semi)];
    let is_minor = (rest.starts_with('m') && !rest.starts_with("maj")) || rest.starts_with("dim");
    let mut numeral = if is_minor {
        let mut s = String::with_capacity(base.len());
        for ch in base.chars() {
            if ch == 'b' || ch == '#' {
                s.push(ch);
            } else {
                s.extend(ch.to_lowercase());
            }
        }
        s
    } else {
        base.to_owned()
    };

    if rest == "dim" || rest == "dim7" || rest == "m7b5" {
        numeral.push('°');
    } else if rest == "aug" {
        numeral.push('+');
    }
    if rest.contains('7') {
        numeral.push('7');
    }
    Some(numeral)
}

fn parse_natural_pc(byte: u8) -> Option<u8> {
    match byte {
        b'C' => Some(0),
        b'D' => Some(2),
        b'E' => Some(4),
        b'F' => Some(5),
        b'G' => Some(7),
        b'A' => Some(9),
        b'B' => Some(11),
        _ => None,
    }
}
