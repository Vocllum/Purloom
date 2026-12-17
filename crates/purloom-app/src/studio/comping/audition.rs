use std::collections::{BTreeMap, BTreeSet, VecDeque};

use purloom_core::{ChangeSet, ClipId, Command, LaneId, Project, TrackId, MAX_TIME};

use super::{resolve_take_lane_clip, take_clip_ids, Studio};
use crate::editor::Applied;

const NO_SOURCE: &str = "此 take 没有可试听的音频。MIDI take 试听未启用。";
const LEGACY_MEMBERSHIP: &str = "此旧版 take 的录音归属无法在试听时完整保留。未切换试听。";
const NON_AUDIO_WINDOW: &str = "所选录音与同一 take 的非音频区间重叠。未切换试听。";

impl Studio {
    pub(in crate::studio) fn comp_audition_edits(
        &self,
        track: TrackId,
        selected: LaneId,
    ) -> Result<Vec<Command>, &'static str> {
        let lanes: Vec<_> = self
            .project
            .take_lanes()
            .values()
            .filter(|lane| lane.track == track)
            .collect();
        let index = lanes
            .iter()
            .position(|lane| lane.id == selected)
            .ok_or(NO_SOURCE)?;
        let lane = lanes[index];
        if lane
            .source_clip
            .is_some_and(|id| self.project.note_clip(id).is_some())
        {
            return Err(NO_SOURCE);
        }
        let id = resolve_take_lane_clip(&self.project, lane).ok_or(NO_SOURCE)?;
        let (lo, hi) = self.take_lane_span(track, index).ok_or(NO_SOURCE)?;
        if lo.0 < 0 || hi <= lo || hi.0 > MAX_TIME {
            return Err(NO_SOURCE);
        }

        let mut remaining: BTreeSet<_> = lanes
            .iter()
            .flat_map(|lane| take_clip_ids(lane))
            .filter(|id| self.project.clips().contains_key(id))
            .collect();
        remaining.remove(&id);
        for source in lanes.iter().filter_map(|lane| lane.source_clip) {
            remaining.remove(&source);
        }
        let mut available = BTreeMap::<ClipId, Vec<LaneId>>::new();
        for lane in &lanes {
            if lane.source_clip.is_some() {
                continue;
            }
            let needed: BTreeSet<_> = lane
                .active_ranges
                .iter()
                .map(|&(_, _, clip)| clip)
                .filter(|clip| remaining.contains(clip))
                .collect();
            for clip in needed {
                available.entry(clip).or_default().push(lane.id);
            }
        }
        let mut commands = Vec::new();
        for &clip in remaining
            .iter()
            .filter(|&clip| !available.contains_key(clip))
        {
            let mut props = self
                .project
                .clip_mix_props(clip)
                .copied()
                .unwrap_or_default();
            if !props.muted {
                props.muted = true;
                commands.push(Command::SetClipMixProps {
                    clip,
                    props: Some(props),
                });
            }
        }
        let links = available.values().map(Vec::len).sum::<usize>();
        let mut budget = links.saturating_mul(4);
        let mut markers = BTreeMap::new();
        for missing in available.keys().copied() {
            if !reserve_marker(&available, missing, &mut markers, &mut budget) {
                return Err(LEGACY_MEMBERSHIP);
            }
        }

        commands.extend(
            markers
                .into_iter()
                .map(|(id, clip)| Command::SetTakeLaneSourceClip {
                    id,
                    source_clip: Some(clip),
                }),
        );
        for lane in &lanes {
            let mut wanted: Vec<_> = lane
                .active_ranges
                .iter()
                .copied()
                .filter(|&(_, _, id)| !self.project.clips().contains_key(&id))
                .collect();
            if lane.id == selected {
                if wanted.iter().any(|&(a, b, _)| a < hi && lo < b) {
                    return Err(NON_AUDIO_WINDOW);
                }
                wanted.push((lo, hi, id));
                wanted.sort_unstable();
            }
            if wanted != lane.active_ranges {
                commands.push(Command::SetCompRegion {
                    take_lane: lane.id,
                    active_ranges: wanted,
                });
            }
        }
        Ok(commands)
    }

    pub(in crate::studio) fn publish_playback_project(&mut self, changes: &ChangeSet) {
        if self.comp_audition.is_empty() {
            self.audio.project_changed(&self.project, changes);
            return;
        }
        let mut shadow: Option<Project> = None;
        let mut invalid = Vec::new();
        let generation = self.generation();
        for (&track, &(stored, lane)) in &self.comp_audition.solo_lanes {
            if stored != generation
                || self
                    .project
                    .take_lanes()
                    .get(&lane)
                    .is_none_or(|lane| lane.track != track)
            {
                invalid.push((track, None));
                continue;
            }
            match self.comp_audition_edits(track, lane) {
                Ok(edits) if edits.is_empty() => {}
                Ok(edits) => {
                    let model = shadow.get_or_insert_with(|| self.project.snapshot());
                    if let Err(error) = model.apply(Command::Batch(edits)) {
                        invalid.push((track, Some(format!("无法切换 take 试听：{error}"))));
                    }
                }
                Err(reason) => invalid.push((track, Some(reason.to_owned()))),
            }
        }
        let mut adjusted = None;
        for (track, reason) in invalid {
            self.comp_audition.clear_track(track);
            adjusted
                .get_or_insert_with(|| changes.clone())
                .tracks
                .insert(track);
            if let Some(reason) = reason {
                self.warn(reason);
            }
        }
        let changes = adjusted.as_ref().unwrap_or(changes);
        if let Some(shadow) = shadow.filter(|_| !self.comp_audition.is_empty()) {
            self.audio.preview_project_changed(
                &shadow,
                &self.project,
                changes,
                self.comp_audition.token,
            );
        } else {
            self.audio.project_changed(&self.project, changes);
        }
    }

    pub(in crate::studio) fn commit_without_take_audition(
        &mut self,
        track: TrackId,
        command: Command,
    ) -> Applied {
        let old = self.comp_audition.solo_lanes.get(&track).copied();
        let previous_token = self.comp_audition.token;
        self.comp_audition.clear_track(track);
        let result = self.commit(command);
        if !result.changed {
            if let Some(selection) = old {
                self.comp_audition.solo_lanes.insert(track, selection);
                self.comp_audition.token = previous_token;
            }
        }
        result
    }
}

fn reserve_marker(
    available: &BTreeMap<ClipId, Vec<LaneId>>,
    clip: ClipId,
    assigned: &mut BTreeMap<LaneId, ClipId>,
    budget: &mut usize,
) -> bool {
    let Some(direct) = available.get(&clip) else {
        return false;
    };
    for &lane in direct {
        let Some(left) = budget.checked_sub(1) else {
            return false;
        };
        *budget = left;
        if let std::collections::btree_map::Entry::Vacant(entry) = assigned.entry(lane) {
            entry.insert(clip);
            return true;
        }
    }

    let mut pending = VecDeque::from([clip]);
    let mut wanted_by = BTreeMap::new();
    let mut previous = BTreeMap::new();
    while let Some(wants) = pending.pop_front() {
        for &lane in available.get(&wants).into_iter().flatten() {
            let Some(left) = budget.checked_sub(1) else {
                return false;
            };
            *budget = left;
            let std::collections::btree_map::Entry::Vacant(entry) = wanted_by.entry(lane) else {
                continue;
            };
            entry.insert(wants);
            if let Some(&occupied) = assigned.get(&lane) {
                if occupied != clip {
                    if let std::collections::btree_map::Entry::Vacant(parent) =
                        previous.entry(occupied)
                    {
                        parent.insert(lane);
                        pending.push_back(occupied);
                    }
                }
                continue;
            }
            let mut vacant = lane;
            loop {
                let next = wanted_by[&vacant];
                assigned.insert(vacant, next);
                let Some(&former) = previous.get(&next) else {
                    return true;
                };
                vacant = former;
            }
        }
    }
    false
}
