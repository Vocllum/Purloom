use std::borrow::Cow;

use purloom_gfx::{Color, Command, Rect};

use super::ask::{NO_SERVICE, SEARCH_PLACEHOLDER};
use crate::icons::draw_icon;
use crate::layout::{
    column, inset, row, split_bottom, split_left, split_right, split_top, tidy, Size,
};
use crate::paint::tactile_pill;
use crate::theme::{
    ControlCraft, CONTROL_STANDARD, RADIUS_CONTROL, RADIUS_PILL, SPACE_1, SPACE_2, SPACE_3,
    TEXT_10, TEXT_11, TEXT_12, TEXT_13, TRACK_DRUMS, TRACK_INSTRUMENTS, TRACK_TEXTURE,
};
use crate::{
    Align, Axis, ButtonKind, Icon, Scroll, Slider, TextField, Ui, WidgetId, FINE_WHEEL_STEP,
    WHEEL_STEP,
};

const BROWSER: WidgetId = WidgetId::new("shell.browser");
const QUERY: WidgetId = BROWSER.child(1);
const LIST: WidgetId = BROWSER.child(2);
const INSERT: WidgetId = BROWSER.child(3);
const EARLIER: WidgetId = BROWSER.child(4);
const LATER: WidgetId = BROWSER.child(5);
const SUITE: WidgetId = BROWSER.child(6);
const SAMPLE: WidgetId = BROWSER.child(7);
const PREVIEW: WidgetId = BROWSER.child(8);
const VOLUME: WidgetId = BROWSER.child(9);
const VOLUME_MUTE: WidgetId = VOLUME.child(1);
const VOLUME_LEVEL: WidgetId = VOLUME.child(2);
const ASK: WidgetId = BROWSER.child(10);
const CAT_BASE: u64 = 100;
const SCAN_CLAP: WidgetId = BROWSER.child(20);
const SAVE_PRESET: WidgetId = BROWSER.child(21);

const ROW_HEIGHT: f32 = 44.0;
const BAR_WIDTH: f32 = 12.0;
const ICON_SLOT: f32 = 26.0;
const MAX_ROWS_DRAWN: usize = 512;
const PAGER_SIDE: f32 = 28.0;
const PREVIEW_SIDE: f32 = 24.0;
const VOLUME_SLIDER_WIDTH: f32 = 148.0;
const VOLUME_FLOOR_POSITION: f32 = WHEEL_STEP;
const VOLUME_OFF_CUTOFF_POSITION: f32 = VOLUME_FLOOR_POSITION - FINE_WHEEL_STEP / 4.0;
const VOLUME_TEXT_WIDTH: f32 = 56.0;
const VOLUME_HINT: &str = "Double-click to reset to 0 dB.";
const ASK_WIDTH: f32 = 40.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Audio,
    Instrument,
    Effect,
    Plugin,
    Midi,
    Preset,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BrowserCategoryTab {
    #[default]
    All,
    Instruments,
    Effects,
    Plugins,
    Samples,
    Midi,
    Presets,
}

impl BrowserCategoryTab {
    pub const ALL: [Self; 7] = [
        Self::All,
        Self::Instruments,
        Self::Effects,
        Self::Plugins,
        Self::Samples,
        Self::Midi,
        Self::Presets,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Instruments => "Inst",
            Self::Effects => "FX",
            Self::Plugins => "Plugins",
            Self::Samples => "Samples",
            Self::Midi => "MIDI",
            Self::Presets => "Presets",
        }
    }
}

/// How a row's Preview button looks and what pressing it asks for: Preview while idle, Stop otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewMark {
    Idle,
    Loading,
    Playing,
}

/// A row's Preview button: its look, and an identity that must stay the same from press to release for the press to count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PreviewButton {
    pub mark: PreviewMark,
    pub bind: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrowserRow {
    pub name: String,
    pub detail: String,
    pub kind: RowKind,
    pub warning: Option<String>,
    pub selected: bool,
    pub preview: Option<PreviewButton>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreviewVolume {
    pub db: f32,
    pub muted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrowserView<'a> {
    pub rows: &'a [BrowserRow],
    pub target: &'a str,
    pub can_insert: bool,
    pub can_sample: bool,
    pub earlier: bool,
    pub later: bool,
    pub message: Option<&'a str>,
    pub volume: Option<PreviewVolume>,
    pub category: Option<BrowserCategoryTab>,
    pub can_save_preset: bool,
    pub scan_summary: Option<&'a str>,
    pub vst3_status: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowserAsk {
    NoProject,
    NotConfigured,
    Offline,
    Available,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BrowserState {
    pub query: TextField,
    pub scroll: Scroll,
    pub ask: Option<BrowserAsk>,
    volume_position: Option<f32>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum BrowserAction {
    Query(String),
    Ask {
        query: String,
        previous_focus: Option<WidgetId>,
    },
    SelectCategory(BrowserCategoryTab),
    ScanClapPlugins,
    SaveSelectedDevicePreset,
    Pick(usize),
    Insert(usize),
    UseSample(usize),
    Preview(usize),
    StopPreview,
    SetPreviewVolume(f32),
    ToggleMutePreview,
    ResetPreviewVolume,
    Earlier,
    Later,
    SuiteFile,
}

pub const PREVIEW_VOLUME_FLOOR_DB: f32 = -48.0;

pub fn preview_volume_position(db: f32) -> f32 {
    if db.is_nan() || db == f32::NEG_INFINITY {
        return 0.0;
    }
    let fraction = ((db - PREVIEW_VOLUME_FLOOR_DB) / -PREVIEW_VOLUME_FLOOR_DB).clamp(0.0, 1.0);
    VOLUME_FLOOR_POSITION + fraction * (1.0 - VOLUME_FLOOR_POSITION)
}

pub fn preview_volume_db(position: f32) -> f32 {
    if position.is_nan() || position < VOLUME_OFF_CUTOFF_POSITION {
        return f32::NEG_INFINITY;
    }
    let fraction = (position.clamp(VOLUME_FLOOR_POSITION, 1.0) - VOLUME_FLOOR_POSITION)
        / (1.0 - VOLUME_FLOOR_POSITION);
    normalize_preview_volume_zero(PREVIEW_VOLUME_FLOOR_DB + fraction * -PREVIEW_VOLUME_FLOOR_DB)
}

fn normalize_preview_volume_zero(db: f32) -> f32 {
    if db == 0.0 {
        0.0
    } else {
        db
    }
}

pub fn preview_volume_text(db: f32, muted: bool) -> String {
    if muted {
        "Muted".to_owned()
    } else if db.is_nan() || db == f32::NEG_INFINITY {
        "-inf dB".to_owned()
    } else {
        let db = normalize_preview_volume_zero(db.clamp(PREVIEW_VOLUME_FLOOR_DB, 0.0));
        format!("{db:+.1} dB")
    }
}

fn panel_rows(panel: Rect, volume: bool) -> Vec<Rect> {
    let mut sizes = vec![
        Size::Fixed(TEXT_13.line_height),
        Size::Fixed(CONTROL_STANDARD),
        Size::Fill(1.0),
    ];
    if volume {
        sizes.push(Size::Fixed(CONTROL_STANDARD));
    }
    sizes.push(Size::Fixed(TEXT_11.line_height));
    sizes.push(Size::Fixed(CONTROL_STANDARD));
    column(inset(tidy(panel), SPACE_3, SPACE_2), &sizes, SPACE_2)
}

fn volume_cells(area: Rect) -> [Rect; 3] {
    let cells = row(
        area,
        &[
            Size::Fixed(CONTROL_STANDARD),
            Size::Fixed(VOLUME_SLIDER_WIDTH),
            Size::Fixed(VOLUME_TEXT_WIDTH),
        ],
        SPACE_2,
    );
    [cells[0], cells[1], cells[2]]
}

fn preview_slot(row: Rect) -> Rect {
    let face = inset(row, SPACE_1, 1.0);
    Rect::new(
        face.right() - SPACE_1 - PREVIEW_SIDE,
        face.center().y - PREVIEW_SIDE / 2.0,
        PREVIEW_SIDE,
        PREVIEW_SIDE,
    )
}

pub fn browser_volume_rect(panel: Rect) -> Rect {
    panel_rows(panel, true)[3]
}

pub fn browser_preview_rect(panel: Rect, index: usize, scroll: f32) -> Rect {
    let area = panel_rows(panel, false)[2];
    let (well, _) = split_left(area, (area.width - BAR_WIDTH).max(0.0));
    let top = well.y + index as f32 * ROW_HEIGHT - scroll;
    preview_slot(Rect::new(well.x, top, well.width, ROW_HEIGHT))
}

fn kind_color(kind: RowKind) -> Color {
    match kind {
        RowKind::Audio => TRACK_DRUMS,
        RowKind::Instrument => TRACK_INSTRUMENTS,
        RowKind::Effect | RowKind::Plugin | RowKind::Midi | RowKind::Preset => TRACK_TEXTURE,
    }
}

fn glyph(ui: &mut Ui, slot: Rect, kind: RowKind) {
    let center = slot.center();
    let color = kind_color(kind);
    let p = ui.theme().palette;
    let black_key = if ui.theme().preset.is_dark() {
        p.shell_inset
    } else {
        p.text_primary
    };
    let scene = ui.scene();
    match kind {
        RowKind::Audio => {
            for (index, half) in [3.0_f32, 7.0, 9.0, 5.0, 2.0].into_iter().enumerate() {
                scene.push(Command::Rect {
                    rect: Rect::new(
                        center.x - 9.0 + index as f32 * 4.0,
                        center.y - half,
                        2.0,
                        2.0 * half,
                    ),
                    radius: 1.0,
                    color,
                });
            }
        }
        RowKind::Instrument => {
            scene.push(Command::Rect {
                rect: Rect::new(center.x - 9.0, center.y - 7.0, 18.0, 14.0),
                radius: 2.0,
                color: color.mix(p.text_primary, 0.1),
            });
            for step in 0..4 {
                scene.push(Command::Rect {
                    rect: Rect::new(
                        center.x - 8.0 + step as f32 * 4.5,
                        center.y - 6.0,
                        4.0,
                        12.0,
                    ),
                    radius: 1.0,
                    color: p.highlight,
                });
            }
            for step in [0.0_f32, 1.0, 3.0] {
                scene.push(Command::Rect {
                    rect: Rect::new(center.x - 5.5 + step * 4.5, center.y - 6.0, 3.0, 7.0),
                    radius: 1.0,
                    color: black_key,
                });
            }
        }
        RowKind::Effect | RowKind::Plugin | RowKind::Preset => {
            scene.push(Command::Circle {
                center,
                radius: 8.0,
                color: color.mix(p.text_primary, 0.1),
            });
            scene.push(Command::Line {
                from: center,
                to: purloom_gfx::Point::new(center.x + 4.0, center.y - 5.0),
                width: 2.0,
                color: p.highlight,
            });
        }
        RowKind::Midi => {
            scene.push(Command::Rect {
                rect: Rect::new(center.x - 8.0, center.y - 6.0, 16.0, 12.0),
                radius: 2.0,
                color: color.mix(p.text_primary, 0.15),
            });
            for step in 0..3 {
                scene.push(Command::Rect {
                    rect: Rect::new(center.x - 5.5 + step as f32 * 4.5, center.y - 2.5, 2.5, 5.0),
                    radius: 1.0,
                    color: p.highlight,
                });
            }
        }
    }
}

impl Ui {
    pub fn browser_panel(
        &mut self,
        rect: Rect,
        view: &BrowserView,
        state: &mut BrowserState,
    ) -> Vec<BrowserAction> {
        if view.volume.is_none() {
            state.volume_position = None;
            if self.has_capture(VOLUME_LEVEL) {
                self.cancel_capture();
            }
        }
        let rect = tidy(rect);
        let mut actions = Vec::new();
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return actions;
        }
        let theme = self.theme().clone();
        let p = theme.palette;
        let dark = theme.is_dark();
        let scene = self.scene();
        scene.push(Command::Rect {
            rect,
            radius: 0.0,
            color: p.surface_panel,
        });
        scene.push(Command::Rect {
            rect: Rect::new(rect.x, rect.y, 1.0, rect.height),
            radius: 0.0,
            color: p.border_subtle.with_alpha(if dark { 0.25 } else { 0.35 }),
        });
        self.push_clip(rect);
        let rows = panel_rows(rect, view.volume.is_some());
        let (suite, title) = split_right(rows[0], 104.0);
        let search_icon = Rect::new(title.x, (title.center().y - 6.0).round(), 12.0, 12.0);
        draw_icon(self.scene(), Icon::Search, search_icon, p.text_muted);
        let (_, title_text) = split_left(title, 16.0);
        self.label(
            title_text,
            "Browser",
            TEXT_13.medium(),
            p.text_primary,
            Align::Start,
        );
        let file = Rect::new(suite.x, suite.y - 4.0, suite.width, suite.height + 8.0);
        if self
            .action_button(SUITE, file, "Suite file...", ButtonKind::Plain, true)
            .clicked
        {
            actions.push(BrowserAction::SuiteFile);
        }
        let (query_rect, ask_rect) = if state.ask.is_some() {
            let (ask, rest) = split_right(rows[1], ASK_WIDTH);
            (split_right(rest, SPACE_1).1, Some(ask))
        } else {
            (rows[1], None)
        };
        let before = state.query.edit.text().to_owned();
        let reply = self.text_field(QUERY, query_rect, &mut state.query);
        let query = state.query.edit.text();
        if query.is_empty() && !reply.focused {
            self.label(
                inset(query_rect, SPACE_2, 0.0),
                if state.ask.is_some() {
                    SEARCH_PLACEHOLDER
                } else {
                    "Search instruments, effects, audio"
                },
                TEXT_12,
                p.text_muted,
                Align::Start,
            );
        }
        if query != before.as_str() {
            actions.push(BrowserAction::Query(query.to_owned()));
            state.scroll.offset = 0.0;
        }
        let ask_hint = state.ask.zip(ask_rect).and_then(|(ask, ask_rect)| {
            let enabled = !query.is_empty() && ask != BrowserAsk::NoProject;
            let (kind, hint) = match ask {
                BrowserAsk::NoProject => (ButtonKind::Plain, ""),
                BrowserAsk::NotConfigured => (ButtonKind::Muted, NO_SERVICE),
                BrowserAsk::Offline => (ButtonKind::Muted, "Offline. Search keeps working."),
                BrowserAsk::Available => (ButtonKind::Plain, "Ask Assistant (Tab)"),
            };
            let button = self.action_button_keeping_focus(ASK, ask_rect, "Ask", kind, enabled);
            if enabled && (button.clicked || (reply.focused && reply.tab)) {
                actions.push(BrowserAction::Ask {
                    query: query.to_owned(),
                    previous_focus: self.focused(),
                });
            }
            (button.hovered && self.pointer().is_some_and(|at| ask_rect.contains(at)))
                .then_some(hint)
        });
        let list_area = if let Some(active_cat) = view.category {
            let mut area = rows[2];
            if area.height > 120.0 {
                let (cat_bar, upper) = split_bottom(area, 22.0);
                let (_, upper) = split_bottom(upper, SPACE_1);
                area = upper;
                let mut cx = cat_bar.x;
                let count = BrowserCategoryTab::ALL.len() as f32;
                let tab_w = ((cat_bar.width - (count - 1.0) * 2.0) / count)
                    .floor()
                    .max(24.0);
                for (idx, cat) in BrowserCategoryTab::ALL.iter().enumerate() {
                    let slot = Rect::new(
                        cx,
                        cat_bar.y + 1.0,
                        tab_w.min((cat_bar.right() - cx).max(0.0)),
                        (cat_bar.height - 2.0).max(0.0),
                    );
                    if slot.width < 16.0 {
                        break;
                    }
                    let active = *cat == active_cat;
                    let chip_id = BROWSER.child(CAT_BASE + idx as u64);
                    let hit = self.interact(chip_id, slot);
                    tactile_pill(
                        self.scene(),
                        slot,
                        RADIUS_PILL,
                        active,
                        if hit.hovered { 1.0 } else { 0.0 },
                        &theme,
                    );
                    let ink = if active {
                        match theme.craft {
                            ControlCraft::ArchitecturalPaper | ControlCraft::OrganicBotanical => {
                                p.text_on_primary
                            }
                            ControlCraft::SeaGlass => p.accent_primary,
                            ControlCraft::MoonlitGlass | ControlCraft::AnodizedAluminum => {
                                p.text_primary
                            }
                        }
                    } else {
                        p.text_secondary
                    };
                    self.label(
                        inset(slot, 2.0, 0.0),
                        cat.label(),
                        TEXT_10.medium(),
                        ink,
                        Align::Center,
                    );
                    if hit.clicked {
                        actions.push(BrowserAction::SelectCategory(*cat));
                        state.scroll.offset = 0.0;
                    }
                    cx += slot.width + 2.0;
                }
            }
            if area.height > 110.0 {
                let (tools_bar, upper) = split_bottom(area, 20.0);
                let (_, upper) = split_bottom(upper, SPACE_1);
                area = upper;
                let (scan_btn, tools_rest) = split_left(tools_bar, 88.0);
                let (_, tools_rest) = split_left(tools_rest, SPACE_1);
                let (save_btn, status_area) = split_left(tools_rest, 88.0);
                if self
                    .action_button(SCAN_CLAP, scan_btn, "Scan CLAP", ButtonKind::Plain, true)
                    .clicked
                {
                    actions.push(BrowserAction::ScanClapPlugins);
                }
                if self
                    .action_button(
                        SAVE_PRESET,
                        save_btn,
                        "Save Preset",
                        ButtonKind::Plain,
                        view.can_save_preset,
                    )
                    .clicked
                {
                    actions.push(BrowserAction::SaveSelectedDevicePreset);
                }
                if let Some(summary) = view.scan_summary {
                    if status_area.width > 24.0 {
                        self.label(
                            inset(status_area, SPACE_1, 0.0),
                            summary,
                            TEXT_11,
                            p.text_secondary,
                            Align::End,
                        );
                    }
                }
            }
            if let Some(vst3) = view.vst3_status {
                if active_cat == BrowserCategoryTab::Plugins && area.height > 60.0 {
                    let (vst3_row, upper) = split_bottom(area, 18.0);
                    area = upper;
                    self.label(vst3_row, vst3, TEXT_11, p.text_muted, Align::Start);
                }
            }
            area
        } else {
            rows[2]
        };
        if let Some(action) = self.browser_list(list_area, view, state) {
            actions.push(action);
        }
        let (note_row, button_row) = if view.volume.is_some() {
            (rows[4], rows[5])
        } else {
            (rows[3], rows[4])
        };
        let hint = view.volume.and_then(|volume| {
            self.browser_volume(rows[3], volume, &mut state.volume_position, &mut actions)
        });
        let note = ask_hint.or(view.message).unwrap_or(view.target);
        let ink = if ask_hint.is_none() && view.message.is_some() {
            p.accent_record
        } else {
            p.text_secondary
        };
        match hint {
            Some(text) => self.label(note_row, &text, TEXT_11, p.text_secondary, Align::Start),
            None => self.label(note_row, note, TEXT_11, ink, Align::Start),
        }
        let (insert, rest) = split_right(button_row, 96.0);
        let (sample, pager) = split_right(inset(rest, SPACE_1, 0.0), 88.0);
        let (earlier, rest) = split_left(pager, PAGER_SIDE);
        let (later, _) = split_left(inset(rest, SPACE_1, 0.0), PAGER_SIDE);
        if view.earlier
            && self
                .icon_button(EARLIER, earlier, Icon::ChevronLeft)
                .clicked
        {
            actions.push(BrowserAction::Earlier);
        } else if !view.earlier {
            self.icon_disabled(earlier, Icon::ChevronLeft);
        }
        if view.later && self.icon_button(LATER, later, Icon::ChevronRight).clicked {
            actions.push(BrowserAction::Later);
        } else if !view.later {
            self.icon_disabled(later, Icon::ChevronRight);
        }
        let picked = view.rows.iter().position(|row| row.selected);
        let enabled = view.can_insert && picked.is_some();
        let reply = self.action_button(INSERT, insert, "Insert", ButtonKind::Primary, enabled);
        if let (true, Some(index)) = (reply.clicked, picked) {
            actions.push(BrowserAction::Insert(index));
        }
        let usable = view.can_sample && picked.is_some();
        let reply = self.action_button(SAMPLE, sample, "As sample", ButtonKind::Plain, usable);
        if let (true, Some(index)) = (reply.clicked, picked) {
            actions.push(BrowserAction::UseSample(index));
        }
        self.pop_clip();
        actions
    }

    fn browser_volume(
        &mut self,
        area: Rect,
        volume: PreviewVolume,
        stored_position: &mut Option<f32>,
        actions: &mut Vec<BrowserAction>,
    ) -> Option<Cow<'static, str>> {
        let [mute, level, value] = volume_cells(area);
        let icon = if volume.muted {
            Icon::SpeakerMuted
        } else {
            Icon::Speaker
        };
        if self
            .icon_toggle_keeping_focus(VOLUME_MUTE, mute, icon, volume.muted)
            .clicked
        {
            actions.push(BrowserAction::ToggleMutePreview);
        }
        let position = stored_position
            .filter(|&position| preview_volume_db(position) == volume.db)
            .unwrap_or_else(|| preview_volume_position(volume.db));
        let p = self.theme().palette;
        let slider = Slider {
            value: position,
            default: 1.0,
            bipolar: false,
            color: if volume.muted {
                p.text_disabled
            } else {
                p.accent_selection
            },
        };
        let reply = self.slider_keeping_focus(VOLUME_LEVEL, level, &slider);
        let shown = if reply.double_clicked {
            actions.push(BrowserAction::ResetPreviewVolume);
            *stored_position = Some(slider.default);
            0.0
        } else if let Some(next) = reply.changed {
            let db = preview_volume_db(next);
            if db != volume.db {
                actions.push(BrowserAction::SetPreviewVolume(db));
            }
            *stored_position = Some(next);
            db
        } else {
            *stored_position = Some(position);
            volume.db
        };
        let text = preview_volume_text(shown, volume.muted);
        self.label(value, &text, TEXT_11.mono(), p.text_secondary, Align::End);
        if reply.active {
            Some(Cow::Owned(format!("Preview volume {text}")))
        } else if reply.hovered {
            Some(Cow::Borrowed(VOLUME_HINT))
        } else {
            None
        }
    }

    fn browser_list(
        &mut self,
        area: Rect,
        view: &BrowserView,
        state: &mut BrowserState,
    ) -> Option<BrowserAction> {
        let p = self.theme().palette;
        let (well, bar) = split_left(area, (area.width - BAR_WIDTH).max(0.0));
        self.scene().push(Command::Rect {
            rect: area,
            radius: RADIUS_CONTROL,
            color: p.shell_inset,
        });
        let content = view.rows.len() as f32 * ROW_HEIGHT;
        let touch = self.interact(LIST, well);
        let mut wheel = touch.wheel;
        state.scroll.offset = state
            .scroll
            .offset
            .clamp(0.0, (content - well.height).max(0.0));
        let first = (state.scroll.offset / ROW_HEIGHT).floor().max(0.0) as usize;
        let shown = (well.height / ROW_HEIGHT).ceil() as usize + 1;
        let mut action = None;
        self.push_clip(well);
        for index in (first..view.rows.len()).take(shown.min(MAX_ROWS_DRAWN)) {
            let top = well.y + index as f32 * ROW_HEIGHT - state.scroll.offset;
            let rect = Rect::new(well.x, top, well.width, ROW_HEIGHT);
            let id = LIST.child(1 + index as u64);
            let hit = self.interact(id, rect);
            wheel += hit.wheel;
            if hit.clicked {
                action = Some(if self.double_click_released(id) {
                    BrowserAction::Insert(index)
                } else {
                    BrowserAction::Pick(index)
                });
            }
            if let Some(preview) = self.browser_row(rect, index, &view.rows[index], hit.hovered) {
                action = Some(preview);
            }
        }
        self.pop_clip();
        if view.rows.is_empty() {
            let can_ask = state.ask.is_some_and(|ask| ask != BrowserAsk::NoProject);
            let empty = if can_ask && !state.query.edit.text().is_empty() {
                "No matches. Tab to ask Assistant."
            } else {
                "Nothing matches"
            };
            self.label(well, empty, TEXT_12, p.text_muted, Align::Center);
        }
        if wheel != 0.0 {
            state.scroll.offset =
                crate::wheel_offset(content, well.height, state.scroll.offset, wheel);
        }
        self.scrollbar(
            LIST.child(u64::MAX / 2),
            bar,
            Axis::Vertical,
            content,
            well.height,
            &mut state.scroll,
        );
        action
    }

    fn browser_row(
        &mut self,
        rect: Rect,
        index: usize,
        row: &BrowserRow,
        hovered: bool,
    ) -> Option<BrowserAction> {
        let theme = self.theme().clone();
        let p = theme.palette;
        let dark = theme.is_dark();
        let face = inset(rect, SPACE_1, 1.0);
        let button = row.preview.map(|_| preview_slot(rect));
        let over_button = button.is_some_and(|button| {
            self.pointer()
                .is_some_and(|pointer| button.contains(pointer))
        });
        let hovered = hovered || over_button;
        if row.selected || hovered {
            let color = if row.selected {
                p.surface_active
            } else {
                p.surface_hover
            };
            self.scene().push(Command::Rect {
                rect: face,
                radius: theme.radius(RADIUS_CONTROL),
                color,
            });
        } else if index % 2 == 1 {
            self.scene().push(Command::Rect {
                rect: face,
                radius: theme.radius(RADIUS_CONTROL),
                color: p.surface_panel.with_alpha(if dark { 0.34 } else { 0.45 }),
            });
        }
        if row.selected {
            self.scene().push(Command::Rect {
                rect: Rect::new(
                    face.x + 1.0,
                    face.y + 6.0,
                    3.0,
                    (face.height - 12.0).max(0.0),
                ),
                radius: 1.5,
                color: p.accent_selection,
            });
        }
        let (slot, rest) = split_left(inset(rect, SPACE_2, 0.0), ICON_SLOT);
        glyph(self, slot, row.kind);
        let rest = inset(rest, SPACE_1, 5.0);
        let rest = match button {
            Some(_) => split_left(rest, (rest.width - PREVIEW_SIDE - 2.0 * SPACE_1).max(0.0)).0,
            None => rest,
        };
        let (title, detail) = split_top(rest, TEXT_13.line_height + 1.0);
        self.label(title, &row.name, TEXT_13, p.text_primary, Align::Start);
        match &row.warning {
            Some(warning) => self.label(detail, warning, TEXT_11, p.accent_record, Align::Start),
            None => self.label(detail, &row.detail, TEXT_11, p.text_secondary, Align::Start),
        }
        let (preview, button) = row.preview.zip(button)?;
        let mark = preview.mark;
        if mark != PreviewMark::Idle {
            let cue_color = if mark == PreviewMark::Playing {
                p.accent_run
            } else {
                p.accent_playhead
            };
            self.scene().push(Command::Outline {
                rect: Rect::new(
                    button.x - 1.5,
                    button.y - 1.5,
                    button.width + 3.0,
                    button.height + 3.0,
                ),
                radius: theme.radius(RADIUS_CONTROL) + 1.5,
                width: 1.5,
                color: cue_color.with_alpha(0.85),
            });
        }
        let icon = if mark == PreviewMark::Idle {
            Icon::Play
        } else {
            Icon::Stop
        };
        let on = mark == PreviewMark::Playing;
        let reply = self.icon_toggle_keeping_focus(PREVIEW.child(preview.bind), button, icon, on);
        reply.clicked.then(|| {
            if mark == PreviewMark::Idle {
                BrowserAction::Preview(index)
            } else {
                BrowserAction::StopPreview
            }
        })
    }
}
