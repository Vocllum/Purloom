use super::model::PdcLatency;

/// Legacy cube-root fader maximum gain (+12 dB = 4.0 linear).
const LEGACY_MAX_GAIN: f32 = 4.0;

/// Minimum audible fader scale mark in dB (positions at or below clamp to `0.0` / `-inf`).
pub const FADER_MIN_DB: f32 = -60.0;
/// Maximum fader boost in dB (`+6.0 dB` ≈ `1.9953` linear gain).
pub const FADER_MAX_DB: f32 = 6.0;
/// Unity gain in dB (`0.0 dB` = `1.0` linear gain).
pub const FADER_UNITY_DB: f32 = 0.0;
/// Normalized position of unity (`0.0 dB`) on the segmented commercial taper.
pub const FADER_UNITY_UNIT: f32 = 0.78;
/// Commercial console dB tick marks along the fader scale.
pub const FADER_SCALE_MARKS_DB: [f32; 5] = [-60.0, -24.0, -6.0, 0.0, 6.0];

/// Commercial segmented dB taper breakpoints `(db, normalized_unit)`:
/// `-60 dB -> 0.00`, `-24 dB -> 0.25`, `-6 dB -> 0.60`, `0 dB -> 0.78`, `+6 dB -> 1.00`.
const SEGMENTS: [(f32, f32); 5] = [
    (FADER_MIN_DB, 0.00),
    (-24.0, 0.25),
    (-6.0, 0.60),
    (FADER_UNITY_DB, FADER_UNITY_UNIT),
    (FADER_MAX_DB, 1.00),
];

/// Legacy cube-root taper preserved verbatim for backward compatibility with existing callers.
pub fn fader_unit(gain: f32) -> f32 {
    if gain.is_nan() {
        return 0.0;
    }
    (gain.clamp(0.0, LEGACY_MAX_GAIN) / LEGACY_MAX_GAIN).cbrt()
}

/// Inverse of legacy `fader_unit`, preserved verbatim for backward compatibility.
pub fn fader_gain(unit: f32) -> f32 {
    if unit.is_nan() {
        return 0.0;
    }
    LEGACY_MAX_GAIN * unit.clamp(0.0, 1.0).powi(3)
}

/// Maps a level in dB onto `[0.0, 1.0]` using the commercial segmented console taper
/// (`-60 / -24 / -6 / 0 / +6 dB` -> `0.00 / 0.25 / 0.60 / 0.78 / 1.00`).
pub fn segmented_db_to_unit(db: f32) -> f32 {
    if !db.is_finite() {
        return if db.is_sign_positive() && db.is_infinite() {
            1.0
        } else {
            0.0
        };
    }
    if db <= SEGMENTS[0].0 {
        return 0.0;
    }
    if db >= SEGMENTS[SEGMENTS.len() - 1].0 {
        return 1.0;
    }
    for pair in SEGMENTS.windows(2) {
        let (db0, u0) = pair[0];
        let (db1, u1) = pair[1];
        if db <= db1 {
            let t = (db - db0) / (db1 - db0);
            return (u0 + t * (u1 - u0)).clamp(0.0, 1.0);
        }
    }
    1.0
}

/// Maps a normalized fader position in `[0.0, 1.0]` back to dB in `[-60.0, +6.0]`.
pub fn segmented_unit_to_db(unit: f32) -> f32 {
    if unit.is_nan() || unit <= 0.0 {
        return FADER_MIN_DB;
    }
    if unit >= 1.0 {
        return FADER_MAX_DB;
    }
    for pair in SEGMENTS.windows(2) {
        let (db0, u0) = pair[0];
        let (db1, u1) = pair[1];
        if unit <= u1 {
            let t = (unit - u0) / (u1 - u0);
            return db0 + t * (db1 - db0);
        }
    }
    FADER_MAX_DB
}

/// Maps linear gain (`0.0` = silence, `1.0` = `0.0 dB`, `~1.995` = `+6.0 dB`) onto `[0.0, 1.0]`
/// using the segmented commercial dB taper.
pub fn segmented_gain_to_unit(gain: f32) -> f32 {
    if gain.is_nan() || gain <= 0.0 {
        return 0.0;
    }
    if !gain.is_finite() {
        return 1.0;
    }
    let db = 20.0 * gain.log10();
    segmented_db_to_unit(db)
}

/// Maps normalized fader position `[0.0, 1.0]` to linear gain; `unit <= 0.0` maps to true silence (`0.0`).
pub fn segmented_unit_to_gain(unit: f32) -> f32 {
    if unit.is_nan() || unit <= 0.0 {
        return 0.0;
    }
    let clamped = unit.clamp(0.0, 1.0);
    let db = segmented_unit_to_db(clamped);
    if (db - 0.0).abs() <= 1.0e-6 {
        return 1.0;
    }
    10.0_f32.powf(db / 20.0)
}

/// Tabular-friendly mono dB string for a linear gain value (e.g. `"-inf"`, `"-12.0"`, `"0.0"`, `"+3.5"`).
pub fn format_gain_db_tabular(gain: f32) -> String {
    if !gain.is_finite() || gain < 1.0e-3 {
        return "-inf".to_owned();
    }
    let db = 20.0 * gain.log10();
    if db <= FADER_MIN_DB + 0.05 {
        return "-inf".to_owned();
    }
    if db.abs() < 0.05 {
        return "0.0 dB".to_owned();
    }
    format!("{db:+.1} dB")
}

/// Compact tabular dB readout (without the `" dB"` suffix) for narrow strips and send rows.
pub fn format_gain_db_short(gain: f32) -> String {
    if !gain.is_finite() || gain < 1.0e-3 {
        return "-inf".to_owned();
    }
    let db = 20.0 * gain.log10();
    if db <= FADER_MIN_DB + 0.05 {
        return "-inf".to_owned();
    }
    if db.abs() < 0.05 {
        return "0.0".to_owned();
    }
    format!("{db:+.1}")
}

/// Formats a raw dBFS reading for meter peak readouts.
pub fn format_db_readout(db: f32) -> String {
    if !db.is_finite() || db <= FADER_MIN_DB {
        return "-inf dB".to_owned();
    }
    if db.abs() < 0.05 {
        return "0.0 dB".to_owned();
    }
    format!("{db:+.1} dB")
}

/// Formats a LUFS readout from real loudness telemetry, or `"--.- LUFS"` when unavailable.
pub fn format_lufs_readout(lufs: Option<f32>) -> String {
    match lufs {
        Some(value) if value.is_finite() && value > -70.0 => format!("{value:.1} LUFS"),
        _ => "--.- LUFS".to_owned(),
    }
}

/// Formats stereo width (`0.0` = `"MONO"`, `1.0` = `"100%"`, `2.0` = `"200%"`).
pub fn format_stereo_width(width: f32) -> String {
    if !width.is_finite() {
        return "100%".to_owned();
    }
    let pct = (width.clamp(0.0, 2.0) * 100.0).round() as i32;
    if pct <= 0 {
        "MONO".to_owned()
    } else {
        format!("{pct}%")
    }
}

/// Formats a non-zero PDC latency badge in ms or samples (`None` when zero latency).
///
/// Uses clean ASCII units so Geist / Geist Mono always render with zero missing glyphs.
pub fn format_pdc_badge(latency: &PdcLatency, compact: bool) -> Option<String> {
    let samples = latency.total_samples();
    if samples == 0 {
        return None;
    }
    let ms = latency.total_ms();
    if ms < 0.1 {
        return Some(if compact {
            format!("{samples}s")
        } else {
            format!("{samples} smp")
        });
    }
    if ms < 10.0 {
        Some(if compact {
            format!("{ms:.1}m")
        } else {
            format!("{ms:.1} ms")
        })
    } else {
        Some(if compact {
            format!("{ms:.0}m")
        } else {
            format!("{ms:.0} ms")
        })
    }
}

/// Detailed multi-part latency string for contextual footer hints (intrinsic / PDC align / feedback cut).
pub fn format_pdc_detail(latency: &PdcLatency) -> String {
    let total_samples = latency.total_samples();
    let total_ms = latency.total_ms();
    let mut parts = vec![format!("Latency: {total_ms:.1} ms ({total_samples} smp)")];
    if latency.intrinsic_samples > 0 {
        parts.push(format!("Intrinsic {} smp", latency.intrinsic_samples));
    }
    if latency.pdc_align_samples > 0 {
        parts.push(format!("PDC Align {} smp", latency.pdc_align_samples));
    }
    if latency.feedback_cut_samples > 0 {
        parts.push(format!("Feedback Cut {} smp", latency.feedback_cut_samples));
    }
    if let Some(contributor) = &latency.worst_contributor {
        parts.push(format!("Worst: {contributor}"));
    }
    if latency.constrained {
        parts.push("Compensation constrained".to_owned());
    }
    parts.join(" | ")
}
