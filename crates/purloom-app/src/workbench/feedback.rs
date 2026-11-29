use std::collections::BTreeMap;

use purloom_core::TrackId;
use purloom_ui::views::Tone;
use purloom_ui::{ToastKind, Toasts};

use super::names::display_text;
use crate::studio::{NoticeKind, StudioEvent};
use crate::ExportSummary;

const NOTE_SECONDS: f64 = 12.0;
const METER_FLOOR_DB: f32 = -90.0;
const METER_FALL_DB_PER_SECOND: f32 = 24.0;
const MOVING_ABOVE_FLOOR_DB: f32 = 0.5;
const SILENT_PEAK: f32 = 1.0e-6;
const METER_WAKE_SECONDS: f64 = 1.0 / 30.0;
const WAKE_SLACK: f64 = 1.0e-9;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Report {
    pub title: String,
    pub lines: Vec<String>,
}

#[derive(Debug)]
struct Note {
    text: String,
    tone: Tone,
    born: f64,
}

#[derive(Debug)]
pub(super) struct Meter {
    held: [f32; 2],
    clock: Option<f64>,
}

impl Default for Meter {
    fn default() -> Self {
        Self {
            held: [METER_FLOOR_DB; 2],
            clock: None,
        }
    }
}

fn peak_db(peak: f32) -> f32 {
    if peak.is_finite() && peak > SILENT_PEAK {
        20.0 * peak.log10()
    } else {
        METER_FLOOR_DB
    }
}

fn lifts_a_meter(peaks: [f32; 2]) -> bool {
    peaks
        .iter()
        .any(|peak| peak_db(*peak) > METER_FLOOR_DB + MOVING_ABOVE_FLOOR_DB)
}

impl Meter {
    pub(super) fn feed(&mut self, now: f64, peaks: [f32; 2]) {
        let elapsed = self
            .clock
            .map_or(0.0, |before| (now - before).clamp(0.0, 1.0));
        self.clock = Some(now);
        for (held, peak) in self.held.iter_mut().zip(peaks) {
            let fallen = *held - METER_FALL_DB_PER_SECOND * elapsed as f32;
            *held = peak_db(peak).max(fallen).max(METER_FLOOR_DB);
        }
    }

    pub(super) fn levels(&self) -> [f32; 2] {
        self.held
    }

    pub(super) fn moving(&self) -> bool {
        self.held
            .iter()
            .any(|level| *level > METER_FLOOR_DB + MOVING_ABOVE_FLOOR_DB)
    }

    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }
}

#[derive(Debug, Default)]
pub(super) struct TrackMeters {
    meters: BTreeMap<TrackId, Meter>,
    probed: Option<f64>,
    live: bool,
}

impl TrackMeters {
    pub(super) fn feed(&mut self, now: f64, readings: &[(TrackId, [f32; 2])]) {
        let current: BTreeMap<TrackId, [f32; 2]> = readings.iter().copied().collect();
        self.meters.retain(|track, _| current.contains_key(track));
        for (track, peaks) in current {
            self.meters.entry(track).or_default().feed(now, peaks);
        }
    }

    pub(super) fn levels(&self, track: TrackId) -> Option<[f32; 2]> {
        self.meters.get(&track).map(Meter::levels)
    }

    pub(super) fn moving(&self) -> bool {
        self.meters.values().any(Meter::moving)
    }

    pub(super) fn active(&self) -> bool {
        self.live || self.moving()
    }

    pub(super) fn all_levels(&self) -> Vec<(TrackId, [f32; 2])> {
        self.meters
            .iter()
            .map(|(track, meter)| (*track, meter.levels()))
            .collect()
    }

    pub(super) fn watch(
        &mut self,
        now: f64,
        readings: impl FnOnce() -> Vec<(TrackId, [f32; 2])>,
    ) -> f64 {
        let sampled = match self.probed {
            Some(at) if now >= at && now < at + METER_WAKE_SECONDS - WAKE_SLACK => at,
            _ => {
                self.live = readings().iter().any(|(_, peaks)| lifts_a_meter(*peaks));
                self.probed = Some(now);
                now
            }
        };
        sampled + METER_WAKE_SECONDS
    }

    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }
}

#[derive(Debug, Default)]
pub(super) struct Feedback {
    pub(super) toasts: Toasts,
    note: Option<Note>,
    pub(super) meter: Meter,
    pub(super) tracks: TrackMeters,
}

fn file_label(path: &std::path::Path) -> String {
    path.file_name().map_or_else(
        || display_text(&path.to_string_lossy()),
        |name| display_text(&name.to_string_lossy()),
    )
}

fn tone_of(kind: NoticeKind) -> Tone {
    match kind {
        NoticeKind::Info => Tone::Info,
        NoticeKind::Warning => Tone::Warning,
        NoticeKind::Error => Tone::Error,
    }
}

fn plural(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("{count} {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

fn peak_text(peak: f32) -> String {
    if peak.is_finite() && peak > SILENT_PEAK {
        format!("{:.1} dBFS", 20.0 * peak.log10())
    } else {
        "silent".to_owned()
    }
}

fn export_report(summary: &ExportSummary) -> Report {
    let mut lines = vec![
        display_text(&summary.path.to_string_lossy()),
        format!(
            "{:.2} s at {} Hz, peak {}",
            summary.seconds,
            summary.rate,
            peak_text(summary.peak)
        ),
    ];
    if summary.clipped > 0 {
        lines.push(format!(
            "{} were clipped.",
            plural(summary.clipped as usize, "sample")
        ));
    }
    if summary.sanitized > 0 {
        lines.push(format!(
            "{} replaced with silence.",
            plural(summary.sanitized as usize, "invalid sample")
        ));
    }
    if summary.audible_errors > 0 {
        lines.push(format!(
            "{} reported while rendering.",
            plural(summary.audible_errors, "sound problem")
        ));
    }
    lines.extend(summary.notes.iter().map(|note| display_text(note)));
    Report {
        title: "Export finished".to_owned(),
        lines,
    }
}

impl Feedback {
    pub(super) fn note(&mut self, text: impl Into<String>, tone: Tone, now: f64) {
        self.note = Some(Note {
            text: text.into(),
            tone,
            born: now,
        });
    }

    pub(super) fn current_note(&self, now: f64) -> Option<(&str, Tone)> {
        let note = self.note.as_ref()?;
        (now - note.born < NOTE_SECONDS || now < note.born)
            .then_some((note.text.as_str(), note.tone))
    }

    pub(super) fn note_deadline(&self) -> Option<f64> {
        self.note.as_ref().map(|note| note.born + NOTE_SECONDS)
    }

    pub(super) fn toast(&mut self, text: &str, kind: ToastKind, now: f64) {
        self.toasts.push(text, kind, now);
    }

    fn notice(&mut self, kind: NoticeKind, text: &str, now: f64) {
        let toast = if kind == NoticeKind::Info {
            ToastKind::Info
        } else {
            ToastKind::Error
        };
        self.toasts.push(text, toast, now);
        self.note(display_text(text), tone_of(kind), now);
    }

    pub(super) fn absorb(&mut self, events: Vec<StudioEvent>, now: f64) -> Vec<Report> {
        let mut reports = Vec::new();
        let mut batch: Option<(usize, usize, Vec<String>)> = None;
        for event in events {
            match event {
                StudioEvent::ImportFinished { added, skipped } => {
                    self.finish_import(batch.take(), now, &mut reports);
                    batch = Some((added, skipped, Vec::new()));
                }
                StudioEvent::Notice { kind, text } => match batch.as_mut() {
                    Some((_, _, lines)) => lines.push(text),
                    None => self.notice(kind, &text, now),
                },
                StudioEvent::Saved => self.toast("Saved", ToastKind::Info, now),
                StudioEvent::SuiteSaveFinished { path, result, .. } => match result {
                    Ok(()) => {
                        let text = format!("Saved suite {}", file_label(&path));
                        self.toast(&text, ToastKind::Info, now);
                    }
                    Err(text) => self.notice(NoticeKind::Error, &text, now),
                },
                StudioEvent::SuiteInsertFinished { path, result, .. } => match result {
                    Ok(_) => {
                        let text = format!("Inserted suite {}", file_label(&path));
                        self.toast(&text, ToastKind::Info, now);
                    }
                    Err(text) => self.notice(NoticeKind::Error, &text, now),
                },
                StudioEvent::ExportFinished(summary) => reports.push(export_report(&summary)),
                StudioEvent::ExportFailed(lines) => reports.push(Report {
                    title: "Export failed".to_owned(),
                    lines: lines.iter().map(|line| display_text(line)).collect(),
                }),
                StudioEvent::ExportCancelled => {
                    self.toast("Export cancelled", ToastKind::Info, now);
                }
                _ => {}
            }
        }
        self.finish_import(batch, now, &mut reports);
        reports
    }

    fn finish_import(
        &mut self,
        batch: Option<(usize, usize, Vec<String>)>,
        now: f64,
        reports: &mut Vec<Report>,
    ) {
        let Some((added, skipped, lines)) = batch else {
            return;
        };
        if skipped == 0 {
            let text = format!("Imported {}", plural(added, "file"));
            self.toast(&text, ToastKind::Info, now);
            for line in lines {
                self.notice(NoticeKind::Warning, &line, now);
            }
            return;
        }
        let total = added + skipped;
        let mut report = vec![format!("Imported {added} of {}.", plural(total, "file"))];
        report.extend(lines.iter().map(|line| display_text(line)));
        let title = if added == 0 {
            "Nothing was imported"
        } else {
            "Some files were skipped"
        };
        self.note(report[0].clone(), Tone::Warning, now);
        reports.push(Report {
            title: title.to_owned(),
            lines: report,
        });
    }
}
