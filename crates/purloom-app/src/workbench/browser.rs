use purloom_core::{AssetId, Command, ModuleKind, Project, Tick, TrackId, SUITE_KIND};
use purloom_engine::factory_def;
use purloom_ui::views::{BrowserAction, BrowserRow, PreviewMark, RowKind};

use super::names::{display_text, track_name};
use crate::editor::Applied;
use crate::lifecycle::Generation;
use crate::studio::{BrowserEntry, BrowserId, PreviewState, Studio};
use purloom_core::AssetStatus;

const PAGE: usize = 40;
const NEEDS_TRACK: &str = "Select a track to put this effect on.";
const GONE: &str = "The browser entry no longer exists.";

#[derive(Default)]
pub(super) struct Browser {
    pub(super) open: bool,
    query: String,
    page: usize,
    selected: Option<BrowserId>,
    entries: Vec<BrowserEntry>,
    more: bool,
    seen: Option<(Generation, u64, String, usize)>,
}

pub(super) struct Inserted {
    pub(super) applied: Applied,
    pub(super) track: Option<TrackId>,
}

fn kind(id: &BrowserId) -> RowKind {
    match id {
        BrowserId::Asset(_) => RowKind::Audio,
        BrowserId::FactorySuite { .. } => RowKind::Instrument,
        BrowserId::FactoryEffect { .. } => RowKind::Effect,
    }
}

fn warning(status: Option<&AssetStatus>) -> Option<String> {
    match status? {
        AssetStatus::Ok => None,
        AssetStatus::Missing => Some("File is missing".to_owned()),
        AssetStatus::HashMismatch => Some("File changed since import".to_owned()),
        AssetStatus::Unreadable(_) => Some("File cannot be read".to_owned()),
    }
}

fn preview_mark(id: &BrowserId, preview: Option<(AssetId, PreviewState)>) -> Option<PreviewMark> {
    let BrowserId::Asset(asset) = id else {
        return None;
    };
    Some(match preview {
        Some((previewed, PreviewState::Loading)) if previewed == *asset => PreviewMark::Loading,
        Some((previewed, PreviewState::Playing)) if previewed == *asset => PreviewMark::Playing,
        _ => PreviewMark::Idle,
    })
}

fn failed(text: &str) -> Inserted {
    Inserted {
        applied: Applied {
            message: Some(text.to_owned()),
            ..Applied::default()
        },
        track: None,
    }
}

fn new_track_commands(
    project: &Project,
    entry: &BrowserEntry,
    track: TrackId,
    start: Tick,
) -> Option<Vec<Command>> {
    let name = track_name(&entry.name);
    let add = Command::AddTrack { name };
    match &entry.id {
        BrowserId::Asset(asset) => {
            let source = project.assets().get(asset)?;
            let clip = Command::AddClip {
                track,
                asset: *asset,
                start,
                source_offset: 0,
                source_frames: source.frames,
            };
            Some(vec![add, clip])
        }
        BrowserId::FactorySuite { kind, version } => {
            let def = factory_def(kind, *version)?.ok()?;
            let device = Command::AddSuiteDevice {
                track,
                position: 0,
                kind: ModuleKind::new(SUITE_KIND).ok()?,
                module_version: def.suite_version,
                params: Default::default(),
                inner: def.suite,
            };
            Some(vec![add, device])
        }
        BrowserId::FactoryEffect { .. } => None,
    }
}

impl Browser {
    pub(super) fn refresh(&mut self, studio: &Studio) {
        let key = (
            studio.generation(),
            studio.edits(),
            self.query.clone(),
            self.page,
        );
        if self.seen.as_ref() == Some(&key) {
            return;
        }
        let mut entries = studio.browser_entries_page(&self.query, self.page * PAGE, PAGE + 1);
        self.more = entries.len() > PAGE;
        entries.truncate(PAGE);
        if self
            .selected
            .as_ref()
            .is_some_and(|id| !entries.iter().any(|entry| &entry.id == id))
        {
            self.selected = None;
        }
        self.entries = entries;
        self.seen = Some(key);
    }

    pub(super) fn rows(&self, preview: Option<(AssetId, PreviewState)>) -> Vec<BrowserRow> {
        self.entries
            .iter()
            .map(|entry| BrowserRow {
                name: display_text(&entry.name),
                detail: display_text(&entry.detail),
                kind: kind(&entry.id),
                warning: warning(entry.status.as_ref()),
                selected: self.selected.as_ref() == Some(&entry.id),
                preview: preview_mark(&entry.id, preview),
            })
            .collect()
    }

    pub(super) fn entries(&self) -> &[BrowserEntry] {
        &self.entries
    }

    pub(super) fn has_earlier(&self) -> bool {
        self.page > 0
    }

    pub(super) fn has_later(&self) -> bool {
        self.more
    }

    pub(super) fn chosen(&self) -> Option<&BrowserEntry> {
        let id = self.selected.as_ref()?;
        self.entries.iter().find(|entry| &entry.id == id)
    }

    pub(super) fn chosen_asset(&self) -> Option<purloom_core::AssetId> {
        match self.chosen()?.id {
            BrowserId::Asset(id) => Some(id),
            _ => None,
        }
    }

    pub(super) fn can_insert(&self, track: Option<TrackId>) -> bool {
        self.chosen().is_some_and(|entry| {
            track.is_some() || !matches!(entry.id, BrowserId::FactoryEffect { .. })
        })
    }

    pub(super) fn target_text(&self, track: Option<(TrackId, &str)>) -> String {
        match (self.chosen().map(|entry| &entry.id), track) {
            (Some(BrowserId::FactoryEffect { .. }), None) => NEEDS_TRACK.to_owned(),
            (_, Some((_, name))) => format!("Insert into {name}"),
            (_, None) => "Insert into a new track".to_owned(),
        }
    }

    pub(super) fn act(&mut self, action: BrowserAction) -> Option<usize> {
        match action {
            BrowserAction::Query(text) => {
                self.query = text;
                self.page = 0;
                None
            }
            BrowserAction::Pick(index) => {
                self.selected = self.entries.get(index).map(|entry| entry.id.clone());
                None
            }
            BrowserAction::Insert(index) => {
                self.selected = self.entries.get(index).map(|entry| entry.id.clone());
                self.selected.as_ref().map(|_| index)
            }
            BrowserAction::Earlier => {
                self.page = self.page.saturating_sub(1);
                None
            }
            BrowserAction::Later => {
                self.page += usize::from(self.more);
                None
            }
            BrowserAction::SuiteFile | BrowserAction::Preview(_) | BrowserAction::StopPreview => {
                None
            }
            BrowserAction::UseSample(index) => {
                self.selected = self.entries.get(index).map(|entry| entry.id.clone());
                None
            }
        }
    }

    pub(super) fn insert(
        &self,
        studio: &mut Studio,
        index: usize,
        track: Option<TrackId>,
        start: Tick,
    ) -> Inserted {
        let Some(entry) = self.entries.get(index) else {
            return failed(GONE);
        };
        if let Some(track) = track {
            let applied = studio.insert_browser_entry(&entry.id, track, start);
            return Inserted {
                applied,
                track: None,
            };
        }
        let created = TrackId(studio.project().next_id());
        let Some(commands) = new_track_commands(studio.project(), entry, created, start) else {
            let missing = matches!(entry.id, BrowserId::FactoryEffect { .. });
            return failed(if missing { NEEDS_TRACK } else { GONE });
        };
        let applied = studio.commit(Command::Batch(commands));
        let track = applied.changed.then_some(created);
        Inserted { applied, track }
    }
}
