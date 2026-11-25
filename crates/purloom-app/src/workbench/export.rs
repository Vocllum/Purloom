use std::ops::Range;
use std::path::{Path, PathBuf};

use purloom_audio_io::{Dither, OutputFormat};
use purloom_core::{LoopRange, Project, Tick, MAX_TIME};
use purloom_engine::{ExportRange, ExportRate};
use purloom_ui::timeline::position_text;
use purloom_ui::views::{ExportState, ExportView, RangeChoice};

use super::{folder_name, format_khz};
use crate::timeline_map::meters_for_ui;
use crate::ExportRequest;

pub(super) const RATE_LABELS: [&str; 6] = [
    "Current", "44.1 kHz", "48 kHz", "88.2 kHz", "96 kHz", "192 kHz",
];
pub(super) const DEPTH_LABELS: [&str; 3] = ["16-bit", "24-bit", "32-bit float"];
const FALLBACK_RATE: u32 = 48_000;
const WHOLE: usize = 0;
const LOOP: usize = 1;
const NO_LOOP: &str = "Drag the strip under the ruler to set a loop first.";
const BAD_LOOP: &str = "The saved loop range is not valid. Set it again.";
const LOOP_CHANGED: &str = "The loop range changed. Open Export again.";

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

fn clock(seconds: f64) -> String {
    let hundredths = (seconds.max(0.0) * 100.0).round() as u64;
    format!(
        "{}:{:02}.{:02}",
        hundredths / 6_000,
        hundredths / 100 % 60,
        hundredths % 100
    )
}

fn loop_ticks(range: Option<LoopRange>) -> Result<Range<Tick>, &'static str> {
    let range = range.ok_or(NO_LOOP)?;
    let valid = range.start.0 >= 0 && range.start < range.end && range.end.0 <= MAX_TIME;
    if valid {
        Ok(range.start..range.end)
    } else {
        Err(BAD_LOOP)
    }
}

fn describe_loop(project: &Project, ticks: &Range<Tick>, engine_rate: u32) -> String {
    let meters = meters_for_ui(project.meter_map());
    let start = position_text(ticks.start.0, &meters);
    let end = position_text(ticks.end.0, &meters);
    let times = project.tempo_map().at_rate(engine_rate).map_or_else(
        |_| String::new(),
        |map| {
            let at = |tick: Tick| map.frame_at(tick) as f64 / f64::from(engine_rate);
            let (from, to) = (at(ticks.start), at(ticks.end));
            format!(
                " ({} to {}), {} long",
                clock(from),
                clock(to),
                clock(to - from)
            )
        },
    );
    format!(
        "Loop {start} to {end}{times}. No lead-in or tail is added. Current means {engine_rate} Hz."
    )
}

#[derive(Debug)]
pub(super) struct ExportDraft {
    pub(super) ui: ExportState,
    ranges: [RangeChoice<'static>; 2],
    range: usize,
    looped: Option<LoopRange>,
    rate: usize,
    depth: usize,
    dither: bool,
    pub(super) problem: Option<String>,
    engine_rate: u32,
    whole_summary: String,
    loop_summary: String,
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
        project: &Project,
    ) -> Self {
        let engine_rate = engine_rate.unwrap_or(FALLBACK_RATE);
        let length = seconds.map_or_else(String::new, |s| {
            format!(
                "Length: about {} plus any instrument or effect tail. ",
                minutes(s)
            )
        });
        let looped = project.loop_range();
        let ticks = loop_ticks(looped);
        let whole_summary = match &ticks {
            Ok(_) => format!("{length}Current means {engine_rate} Hz."),
            Err(hint) => format!("{length}Current means {engine_rate} Hz. {hint}"),
        };
        let loop_summary = match &ticks {
            Ok(ticks) if empty => format!(
                "{} The project has no sound yet, so the file will be silent.",
                describe_loop(project, ticks, engine_rate)
            ),
            Ok(ticks) => describe_loop(project, ticks, engine_rate),
            Err(hint) => (*hint).to_owned(),
        };
        let ranges = [
            RangeChoice {
                label: "Whole arrangement",
                enabled: true,
            },
            RangeChoice {
                label: "Loop range",
                enabled: ticks.is_ok(),
            },
        ];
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
            ranges,
            range: WHOLE,
            looped,
            rate: 0,
            depth: 1,
            dither: false,
            problem: None,
            engine_rate,
            whole_summary,
            loop_summary,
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
        let range = if self.range == LOOP {
            " \u{b7} Loop range"
        } else {
            ""
        };
        self.footer = format!(
            "WAV \u{b7} {} \u{b7} {rate}{dither}{range}",
            DEPTH_LABELS[self.depth]
        );
    }

    pub(super) fn summary(&self) -> &str {
        if self.range == LOOP {
            &self.loop_summary
        } else {
            &self.whole_summary
        }
    }

    pub(super) fn set_path(&mut self, path: &Path) {
        self.ui.path.edit.set_text(&path.to_string_lossy());
        self.problem = None;
    }

    pub(super) fn path(&self) -> PathBuf {
        PathBuf::from(self.ui.path.edit.text().trim())
    }

    pub(super) fn choose_range(&mut self, index: usize) {
        let index = index.min(self.ranges.len() - 1);
        if index == LOOP {
            if let Err(hint) = loop_ticks(self.looped) {
                self.problem = Some(hint.to_owned());
                return;
            }
        }
        self.range = index;
        self.problem = None;
        self.refresh_footer();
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

    pub(super) fn request(&self, current: Option<LoopRange>) -> Result<ExportRequest, String> {
        let typed = self.ui.path.edit.text().trim();
        if typed.is_empty() {
            return Err("Type where the file should go.".to_owned());
        }
        let range = if self.range == LOOP {
            let ticks = loop_ticks(self.looped).map_err(str::to_owned)?;
            if current != self.looped {
                return Err(LOOP_CHANGED.to_owned());
            }
            ExportRange::Ticks(ticks)
        } else {
            ExportRange::Arrangement
        };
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
            range,
        })
    }

    pub(super) fn parts(&mut self) -> (ExportView<'_>, &mut ExportState) {
        let Self {
            ui,
            ranges,
            range,
            rate,
            depth,
            dither,
            problem,
            whole_summary,
            loop_summary,
            subtitle,
            footer,
            empty,
            ..
        } = self;
        let blocked = *empty && *range == WHOLE;
        let shown = if blocked {
            Some("There is nothing to export yet. Import audio or write notes first.")
        } else {
            problem.as_deref()
        };
        let summary = if *range == LOOP {
            loop_summary
        } else {
            whole_summary
        };
        let view = ExportView {
            subtitle,
            ranges,
            range: *range,
            rates: &RATE_LABELS,
            rate: *rate,
            depths: &DEPTH_LABELS,
            depth: *depth,
            dither: *dither,
            dither_enabled: *depth != 2,
            problem: shown,
            summary,
            footer,
            can_export: !blocked,
        };
        (view, ui)
    }
}

#[cfg(test)]
mod tests {
    use purloom_core::{Command, History};

    use super::*;

    const SPAN: (i64, i64) = (3_840, 11_520);

    fn project_with(range: Option<(i64, i64)>) -> Project {
        let mut project = Project::new();
        if let Some((start, end)) = range {
            let range = LoopRange {
                start: Tick(start),
                end: Tick(end),
            };
            let command = Command::SetLoopRange(Some(range));
            History::new().do_(&mut project, command).unwrap();
        }
        project
    }

    fn draft(project: &Project) -> ExportDraft {
        let folder = Path::new("/music/Song");
        ExportDraft::new(folder, Some(48_000), Some(12.0), false, "120", project)
    }

    fn span() -> Option<LoopRange> {
        project_with(Some(SPAN)).loop_range()
    }

    #[test]
    fn a_new_draft_asks_for_the_whole_arrangement_even_when_a_loop_is_saved() {
        let project = project_with(Some(SPAN));
        let draft = draft(&project);
        assert_eq!(
            draft.request(span()).unwrap().range,
            ExportRange::Arrangement
        );
        assert!(draft.ranges[LOOP].enabled && draft.ranges[WHOLE].enabled);
        assert_eq!(
            draft.summary(),
            "Length: about 0:12 plus any instrument or effect tail. Current means 48000 Hz."
        );
        assert!(!draft.footer.contains("Loop"));
    }

    #[test]
    fn choosing_the_loop_names_its_span_and_requests_exactly_those_ticks() {
        let project = project_with(Some(SPAN));
        let mut draft = draft(&project);
        draft.choose_range(LOOP);
        assert_eq!(
            draft.summary(),
            "Loop 2.1.1 to 4.1.1 (0:02.00 to 0:06.00), 0:04.00 long. \
             No lead-in or tail is added. Current means 48000 Hz."
        );
        assert!(draft.footer.ends_with("Loop range"), "{}", draft.footer);
        let request = draft.request(span()).unwrap();
        assert_eq!(
            request.range,
            ExportRange::Ticks(Tick(SPAN.0)..Tick(SPAN.1))
        );
        draft.choose_range(WHOLE);
        assert_eq!(
            draft.request(span()).unwrap().range,
            ExportRange::Arrangement
        );
        assert!(!draft.footer.contains("Loop"));
    }

    #[test]
    fn without_a_saved_loop_the_choice_stays_off_and_says_how_to_make_one() {
        let project = project_with(None);
        let mut draft = draft(&project);
        assert!(!draft.ranges[LOOP].enabled);
        assert!(draft.summary().ends_with(NO_LOOP), "{}", draft.summary());
        draft.choose_range(LOOP);
        assert_eq!(draft.problem.as_deref(), Some(NO_LOOP));
        assert_eq!(draft.range, WHOLE);
        assert_eq!(draft.request(None).unwrap().range, ExportRange::Arrangement);
    }

    #[test]
    fn a_loop_that_changed_since_the_dialog_opened_is_refused_not_replaced_by_the_whole() {
        let project = project_with(Some(SPAN));
        let mut draft = draft(&project);
        draft.choose_range(LOOP);
        let other = project_with(Some((7_680, 15_360))).loop_range();
        for current in [other, None] {
            assert_eq!(draft.request(current).unwrap_err(), LOOP_CHANGED);
        }
        assert!(draft.request(span()).is_ok());
    }

    #[test]
    fn a_loop_that_is_not_a_forward_span_inside_the_timeline_is_never_requested() {
        let span = |start: i64, end: i64| {
            Some(LoopRange {
                start: Tick(start),
                end: Tick(end),
            })
        };
        for (start, end) in [
            (960, 960),
            (1_920, 960),
            (-1, 960),
            (0, MAX_TIME + 1),
            (i64::MIN, i64::MAX),
        ] {
            assert_eq!(loop_ticks(span(start, end)), Err(BAD_LOOP));
            let mut draft = draft(&project_with(None));
            draft.looped = span(start, end);
            draft.range = LOOP;
            assert_eq!(draft.request(draft.looped).unwrap_err(), BAD_LOOP);
        }
        assert_eq!(loop_ticks(None), Err(NO_LOOP));
        assert_eq!(loop_ticks(span(0, MAX_TIME)), Ok(Tick(0)..Tick(MAX_TIME)));
    }

    #[test]
    fn a_project_without_sound_blocks_only_the_whole_arrangement_not_the_loop() {
        let project = project_with(Some(SPAN));
        let mut draft = ExportDraft::new(
            Path::new("/music/Song"),
            Some(48_000),
            None,
            true,
            "120",
            &project,
        );
        let (view, _) = draft.parts();
        assert!(!view.can_export && view.problem.is_some());
        assert!(view.ranges[LOOP].enabled);
        draft.choose_range(LOOP);
        let (view, _) = draft.parts();
        assert!(view.can_export && view.problem.is_none());
        assert!(
            view.summary
                .ends_with("The project has no sound yet, so the file will be silent."),
            "{}",
            view.summary
        );
        assert_eq!(
            draft.request(span()).unwrap().range,
            ExportRange::Ticks(Tick(SPAN.0)..Tick(SPAN.1))
        );
        draft.choose_range(WHOLE);
        let (view, _) = draft.parts();
        assert!(!view.can_export && view.problem.is_some());
    }

    #[test]
    fn the_clock_rounds_to_hundredths_and_never_shows_sixty_seconds() {
        assert_eq!(clock(0.0), "0:00.00");
        assert_eq!(clock(61.5), "1:01.50");
        assert_eq!(clock(59.999), "1:00.00");
        assert_eq!(clock(-3.0), "0:00.00");
    }
}
