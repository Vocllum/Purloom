use std::hash::{DefaultHasher, Hash, Hasher};

use purloom_core::{AssetId, Command, ModuleKind, Project, Tick, TrackId, SUITE_KIND};
use purloom_engine::factory_def;
use purloom_ui::views::{
    BrowserAction, BrowserRow, PreviewButton, PreviewMark, PreviewVolume, RowKind,
};

use super::names::{display_text, track_name};
use crate::editor::Applied;
use crate::lifecycle::Generation;
use crate::studio::{BrowserEntry, BrowserId, PreviewState, PreviewVolumeAction, Studio};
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
    selected_in: Option<Generation>,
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

fn preview_bind(generation: Generation, asset: AssetId, stop: Option<u64>) -> u64 {
    let mut hasher = DefaultHasher::new();
    (generation.0, asset.0, stop).hash(&mut hasher);
    hasher.finish()
}

fn preview_button(
    id: &BrowserId,
    preview: Option<(AssetId, PreviewState)>,
    generation: Generation,
    request: Option<u64>,
) -> Option<PreviewButton> {
    let BrowserId::Asset(asset) = id else {
        return None;
    };
    let (mark, stop) = match preview {
        Some((previewed, PreviewState::Loading)) if previewed == *asset => {
            (PreviewMark::Loading, request)
        }
        Some((previewed, PreviewState::Playing)) if previewed == *asset => {
            (PreviewMark::Playing, request)
        }
        _ => (PreviewMark::Idle, None),
    };
    Some(PreviewButton {
        mark,
        bind: preview_bind(generation, *asset, stop),
    })
}

pub(super) fn preview_volume(studio: &Studio) -> Option<PreviewVolume> {
    (!studio.project().assets().is_empty()).then(|| {
        let volume = studio.preview_volume();
        PreviewVolume {
            db: volume.db(),
            muted: volume.muted(),
        }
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

    pub(super) fn rows(
        &self,
        preview: Option<(AssetId, PreviewState)>,
        generation: Generation,
        request: Option<u64>,
    ) -> Vec<BrowserRow> {
        self.entries
            .iter()
            .map(|entry| BrowserRow {
                name: display_text(&entry.name),
                detail: display_text(&entry.detail),
                kind: kind(&entry.id),
                warning: warning(entry.status.as_ref()),
                selected: self.selected.as_ref() == Some(&entry.id),
                preview: preview_button(&entry.id, preview, generation, request),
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

    pub(super) fn replacement_selection(&self, generation: Generation) -> Option<&BrowserId> {
        if !self.open || self.selected_in != Some(generation) {
            return None;
        }
        match &self.chosen()?.id {
            BrowserId::Asset(_) => None,
            id => Some(id),
        }
    }

    fn select(&mut self, index: usize) {
        self.selected = self.entries.get(index).map(|entry| entry.id.clone());
        self.selected_in = self.seen.as_ref().map(|key| key.0);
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

    pub(super) fn act(&mut self, action: BrowserAction, studio: &mut Studio) -> Option<usize> {
        match action {
            BrowserAction::Query(text) => {
                self.query = text;
                self.page = 0;
                None
            }
            BrowserAction::Pick(index) => {
                self.select(index);
                None
            }
            BrowserAction::Insert(index) => {
                self.select(index);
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
            BrowserAction::Ask { .. }
            | BrowserAction::SuiteFile
            | BrowserAction::Preview(_)
            | BrowserAction::StopPreview => None,
            BrowserAction::SetPreviewVolume(db) => {
                studio.adjust_preview_volume(PreviewVolumeAction::SetDb(db));
                None
            }
            BrowserAction::ToggleMutePreview => {
                studio.adjust_preview_volume(PreviewVolumeAction::ToggleMute);
                None
            }
            BrowserAction::ResetPreviewVolume => {
                studio.adjust_preview_volume(PreviewVolumeAction::Reset);
                None
            }
            BrowserAction::UseSample(index) => {
                self.select(index);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn idle(id: &BrowserId, generation: Generation) -> PreviewButton {
        preview_button(id, None, generation, None).unwrap()
    }

    fn sounding(id: &BrowserId, state: PreviewState, request: u64) -> PreviewButton {
        let playing = Some((AssetId(1), state));
        preview_button(id, playing, Generation(1), Some(request)).unwrap()
    }

    #[test]
    fn a_press_is_bound_to_project_asset_action_and_request() {
        let (a, b) = (BrowserId::Asset(AssetId(1)), BrowserId::Asset(AssetId(2)));
        let generation = Generation(1);
        assert_eq!(idle(&a, generation), idle(&a, generation));
        assert_ne!(idle(&a, generation).bind, idle(&b, generation).bind);
        assert_ne!(idle(&a, generation).bind, idle(&a, Generation(2)).bind);

        let stop = sounding(&a, PreviewState::Playing, 7);
        assert_eq!(stop.mark, PreviewMark::Playing);
        assert_ne!(stop.bind, idle(&a, generation).bind);
        assert_ne!(stop.bind, sounding(&a, PreviewState::Playing, 8).bind);
        assert_eq!(stop.bind, sounding(&a, PreviewState::Loading, 7).bind);
        assert_eq!(
            sounding(&b, PreviewState::Playing, 7).mark,
            PreviewMark::Idle
        );

        let factory = BrowserId::FactoryEffect {
            kind: "purloom.gain".to_owned(),
            version: 1,
        };
        assert_eq!(preview_button(&factory, None, generation, None), None);
    }
}
