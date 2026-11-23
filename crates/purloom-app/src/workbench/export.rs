use std::path::{Path, PathBuf};

use purloom_audio_io::{Dither, OutputFormat};
use purloom_engine::ExportRate;
use purloom_ui::views::{ExportState, ExportView};

use super::{folder_name, format_khz};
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
    subtitle: String,
    footer: String,
    empty: bool,
}

impl ExportDraft {
    pub(super) fn new(
        folder: &Path,
        engine_rate: Option<u32>,
        seconds: Option<f64>,
        empty: bool,
        tempo: &str,
    ) -> Self {
        let engine_rate = engine_rate.unwrap_or(FALLBACK_RATE);
        let length = seconds.map_or_else(String::new, |s| {
            format!(
                "Length: about {} plus any instrument or effect tail. ",
                minutes(s)
            )
        });
        let summary = format!("{length}Current means {engine_rate} Hz.");
        let subtitle = format!(
            "{} \u{b7} {tempo} BPM \u{b7} project at {}",
            folder_name(folder),
            format_khz(engine_rate)
        );
        let mut ui = ExportState::default();
        ui.path
            .edit
            .set_text(&folder.join("mixdown.wav").to_string_lossy());
        let mut draft = Self {
            ui,
            rate: 0,
            depth: 1,
            dither: false,
            problem: None,
            engine_rate,
            summary,
            subtitle,
            footer: String::new(),
            empty,
        };
        draft.refresh_footer();
        draft
    }

    fn refresh_footer(&mut self) {
        let rate = match self.rate {
            0 => format!("{} Hz (current)", self.engine_rate),
            index => RATE_LABELS[index].to_owned(),
        };
        let dither = if self.depth != 2 && self.dither {
            " \u{b7} TPDF dither"
        } else {
            ""
        };
        self.footer = format!(
            "WAV \u{b7} {} \u{b7} {rate}{dither}",
            DEPTH_LABELS[self.depth]
        );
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
        self.refresh_footer();
    }

    pub(super) fn choose_depth(&mut self, index: usize) {
        self.depth = index.min(DEPTH_LABELS.len() - 1);
        self.dither = self.depth == 0;
        self.refresh_footer();
    }

    pub(super) fn set_dither(&mut self, on: bool) {
        self.dither = on;
        self.refresh_footer();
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
            subtitle,
            footer,
            empty,
            ..
        } = self;
        let shown = if *empty {
            Some("There is nothing to export yet. Import audio or write notes first.")
        } else {
            problem.as_deref()
        };
        let view = ExportView {
            subtitle,
            rates: &RATE_LABELS,
            rate: *rate,
            depths: &DEPTH_LABELS,
            depth: *depth,
            dither: *dither,
            dither_enabled: *depth != 2,
            problem: shown,
            summary,
            footer,
            can_export: !*empty,
        };
        (view, ui)
    }
}
