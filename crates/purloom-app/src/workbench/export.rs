use std::path::{Path, PathBuf};

use purloom_audio_io::{Dither, OutputFormat};
use purloom_engine::ExportRate;
use purloom_ui::views::{ExportState, ExportView};

use crate::ExportRequest;

pub(super) const RATE_LABELS: [&str; 6] = [
    "Current", "44.1 kHz", "48 kHz", "88.2 kHz", "96 kHz", "192 kHz",
];
pub(super) const DEPTH_LABELS: [&str; 3] = ["16-bit", "24-bit", "32-bit float"];
const FALLBACK_RATE: u32 = 48_000;

fn rate_of(index: usize) -> ExportRate {
    match index {
        1 => ExportRate::Hz(44_100),
        2 => ExportRate::Hz(48_000),
        3 => ExportRate::Hz(88_200),
        4 => ExportRate::Hz(96_000),
        5 => ExportRate::Hz(192_000),
        _ => ExportRate::Current,
    }
}

fn format_of(index: usize) -> OutputFormat {
    match index {
        0 => OutputFormat::Pcm16,
        2 => OutputFormat::Float32,
        _ => OutputFormat::Pcm24,
    }
}

fn minutes(seconds: f64) -> String {
    let whole = seconds.max(0.0).round() as u64;
    format!("{}:{:02}", whole / 60, whole % 60)
}

#[derive(Debug)]
pub(super) struct ExportDraft {
    pub(super) ui: ExportState,
    rate: usize,
    depth: usize,
    dither: bool,
    pub(super) problem: Option<String>,
    engine_rate: u32,
    summary: String,
    empty: bool,
}

impl ExportDraft {
    pub(super) fn new(
        folder: &Path,
        engine_rate: Option<u32>,
        seconds: Option<f64>,
        empty: bool,
    ) -> Self {
        let engine_rate = engine_rate.unwrap_or(FALLBACK_RATE);
        let length = seconds.map_or_else(String::new, |s| {
            format!(", about {} plus any instrument or effect tail", minutes(s))
        });
        let summary = format!(
            "Whole arrangement{length}. Current means {} Hz.",
            engine_rate
        );
        let mut ui = ExportState::default();
        ui.path
            .edit
            .set_text(&folder.join("mixdown.wav").to_string_lossy());
        Self {
            ui,
            rate: 0,
            depth: 1,
            dither: false,
            problem: None,
            engine_rate,
            summary,
            empty,
        }
    }

    pub(super) fn summary(&self) -> &str {
        &self.summary
    }

    pub(super) fn set_path(&mut self, path: &Path) {
        self.ui.path.edit.set_text(&path.to_string_lossy());
        self.problem = None;
    }

    pub(super) fn path(&self) -> PathBuf {
        PathBuf::from(self.ui.path.edit.text().trim())
    }

    pub(super) fn choose_rate(&mut self, index: usize) {
        self.rate = index.min(RATE_LABELS.len() - 1);
    }

    pub(super) fn choose_depth(&mut self, index: usize) {
        self.depth = index.min(DEPTH_LABELS.len() - 1);
        self.dither = self.depth == 0;
    }

    pub(super) fn set_dither(&mut self, on: bool) {
        self.dither = on;
    }

    pub(super) fn request(&self) -> Result<ExportRequest, String> {
        let typed = self.ui.path.edit.text().trim();
        if typed.is_empty() {
            return Err("Type where the file should go.".to_owned());
        }
        let mut output = PathBuf::from(typed);
        if output.extension().is_none() {
            output.set_extension("wav");
        }
        let dither = if self.depth == 2 {
            None
        } else if self.dither {
            Some(Dither::Tpdf)
        } else {
            Some(Dither::None)
        };
        Ok(ExportRequest {
            output,
            engine_rate: self.engine_rate,
            rate: rate_of(self.rate),
            format: format_of(self.depth),
            dither,
        })
    }

    pub(super) fn parts(&mut self) -> (ExportView<'_>, &mut ExportState) {
        let Self {
            ui,
            rate,
            depth,
            dither,
            problem,
            summary,
            empty,
            ..
        } = self;
        let shown = if *empty {
            Some("There is nothing to export yet. Import audio or write notes first.")
        } else {
            problem.as_deref()
        };
        let view = ExportView {
            rates: &RATE_LABELS,
            rate: *rate,
            depths: &DEPTH_LABELS,
            depth: *depth,
            dither: *dither,
            dither_enabled: *depth != 2,
            problem: shown,
            summary,
            can_export: !*empty,
        };
        (view, ui)
    }
}
