use std::collections::BTreeSet;

use purloom_core::{
    Clip, ClipId, ClipWarpSpec, Command, History, NoteClip, Project, ShareMode, Tick, TrackId,
    WarpPin, WarpStretchMode, MAX_TIME,
};

use super::drag::Drag;
use super::geometry::step_at;
use super::{Applied, Editor, Scene, ViewContext};

pub(super) mod dormant_split;
mod loop_split;

pub(crate) fn is_plain_loop(project: &Project, clip: &Clip) -> bool {
    loop_split::plain_loop(project, clip).is_some()
}

pub(super) const TAKE_SPLIT_HINT: &str = "所选片段属于录音分轨，请先合成分轨或并轨到新音轨。";

fn selected_clips(editor: &Editor, project: &Project) -> Vec<Clip> {
    let found = editor.selection.clips.iter();
    found
        .filter_map(|id| project.clips().get(id).copied())
        .collect()
}

fn selected_note_clips<'a>(editor: &Editor, project: &'a Project) -> Vec<&'a NoteClip> {
    editor
        .selection
        .note_clips
        .iter()
        .filter_map(|id| project.note_clip(*id))
        .collect()
}

fn split_note_command(clip: &NoteClip, at: Tick) -> Option<Command> {
    let end = clip.start.0.checked_add(clip.length.0)?;
    (clip.start < at && at.0 < end).then_some(Command::SplitNoteClip { id: clip.id, at })
}

fn shared_room(project: &Project, clips: &[Clip], phrases: &[&NoteClip], wanted: i64) -> i64 {
    let audio: BTreeSet<ClipId> = clips.iter().map(|clip| clip.id).collect();
    let notes: BTreeSet<ClipId> = phrases.iter().map(|clip| clip.id).collect();
    let Some(anchor) = audio.first().or(notes.first()).copied() else {
        return wanted;
    };
    Drag::begin(project, (&audio, &notes), anchor).map_or(0, |drag| drag.limit_delta(wanted))
}

fn removal(project: &Project, tracks: &BTreeSet<TrackId>) -> Vec<Command> {
    let notes = project.note_clips().values();
    let mut commands: Vec<_> = notes
        .filter(|clip| tracks.contains(&clip.track))
        .map(|clip| Command::RemoveNoteClip { id: clip.id })
        .collect();
    for &id in tracks {
        let clips = project.clips_on_track(id);
        commands.extend(clips.map(|clip| Command::RemoveClip { id: clip.id }));
        commands.extend(
            project
                .launcher_on_track(id)
                .map(|(slot, _)| Command::ClearLauncherSlot { slot }),
        );
        commands.push(Command::RemoveTrack { id });
    }
    commands
}

fn natural_clip_ticks(project: &Project, clip: &Clip) -> Option<i64> {
    let rate = project.assets().get(&clip.asset)?.sample_rate;
    let native = project.tempo_map().at_rate(rate).ok()?;
    let start_frame = native.frame_at(clip.start);
    let end_tick = native.ceil_tick_at(start_frame.saturating_add(clip.source_frames));
    Some((end_tick.0 - clip.start.0).max(1))
}

fn normalized_warp_pins(
    project: &Project,
    clip: &Clip,
    end: Tick,
) -> Option<(WarpStretchMode, Vec<WarpPin>)> {
    let spec = project
        .clip_warp_spec(clip.id)
        .filter(|w| w.mode != WarpStretchMode::Off)?;
    if spec.pins.is_empty() {
        return Some((spec.mode, Vec::new()));
    }
    let src_start = u64::try_from(clip.source_offset).ok()?;
    let src_len = u64::try_from(clip.source_frames).ok()?;
    let src_end = src_start.checked_add(src_len)?;
    let asset_abs = clip.source_offset > 0
        && (spec.pins.iter().all(|pin| pin.source_frame >= src_start)
            || spec.pins.iter().any(|pin| pin.source_frame > src_len));
    let mut raw: Vec<WarpPin> = Vec::with_capacity(spec.pins.len());
    for &pin in &spec.pins {
        let abs_frame = if asset_abs {
            pin.source_frame
        } else {
            src_start.saturating_add(pin.source_frame)
        };
        if abs_frame < src_start || abs_frame > src_end {
            continue;
        }
        if let Some(prev) = raw.last() {
            if abs_frame <= prev.source_frame || pin.song_tick <= prev.song_tick {
                continue;
            }
        }
        raw.push(WarpPin {
            source_frame: abs_frame,
            song_tick: pin.song_tick,
            locked: pin.locked,
        });
    }
    if clip.stretch_length.is_none()
        && raw.first().is_some_and(|pin| pin.source_frame == src_start)
        && raw.last().is_some_and(|pin| pin.source_frame == src_end)
    {
        let origin = raw[0].song_tick.0;
        for pin in &mut raw {
            pin.song_tick = Tick(clip.start.0 + (pin.song_tick.0 - origin));
        }
    }
    if clip.stretch_length.is_some() && !raw.is_empty() {
        let stretch_ticks = (end.0 - clip.start.0).max(1);
        let first = raw[0];
        let last = raw[raw.len() - 1];
        let needs_remap = raw.iter().any(|pin| {
            let rel = pin.song_tick.0 - clip.start.0;
            rel < 0
                || (pin.source_frame < src_end && rel >= stretch_ticks)
                || (pin.source_frame == src_end && rel != stretch_ticks)
                || (pin.source_frame == src_start && rel != 0)
        });
        if needs_remap {
            let first_rel = first.song_tick.0 - clip.start.0;
            let last_rel = last.song_tick.0 - clip.start.0;
            let pin_t0 = if first.source_frame == src_start {
                first_rel
            } else {
                0.min(first_rel)
            };
            let natural_ticks = natural_clip_ticks(project, clip).unwrap_or(stretch_ticks);
            let pin_t1 = if last.source_frame == src_end {
                last_rel
            } else {
                natural_ticks.max(last_rel.saturating_add(1))
            };
            if pin_t1 > pin_t0 {
                let span = (pin_t1 - pin_t0) as f64;
                let mut remapped: Vec<WarpPin> = Vec::with_capacity(raw.len());
                for pin in raw {
                    let rel = pin.song_tick.0 - clip.start.0;
                    let mapped_rel =
                        (((rel - pin_t0) as f64 / span) * (stretch_ticks as f64)).round() as i64;
                    let mapped_tick = Tick(
                        clip.start
                            .0
                            .saturating_add(mapped_rel.clamp(0, stretch_ticks))
                            .clamp(0, MAX_TIME),
                    );
                    if pin.source_frame < src_end && mapped_tick >= end {
                        continue;
                    }
                    if let Some(prev) = remapped.last() {
                        if pin.source_frame <= prev.source_frame || mapped_tick <= prev.song_tick {
                            continue;
                        }
                    }
                    remapped.push(WarpPin {
                        source_frame: pin.source_frame,
                        song_tick: mapped_tick,
                        locked: pin.locked,
                    });
                }
                raw = remapped;
            }
        }
    }
    Some((spec.mode, raw))
}

pub(crate) fn warped_clip_end(project: &Project, clip: &Clip) -> Option<Tick> {
    if let Some(end) = project.complete_warp_clip_end(clip.id, None) {
        return Some(end);
    }
    let base_end = project.clip_end(clip.id)?;
    if clip.stretch_length.is_some() {
        return Some(base_end);
    }
    let Some(spec) = project
        .clip_warp_spec(clip.id)
        .filter(|w| w.mode != WarpStretchMode::Off && !w.pins.is_empty())
    else {
        return Some(base_end);
    };
    let src_start = u64::try_from(clip.source_offset).ok()?;
    let src_len = u64::try_from(clip.source_frames).ok()?;
    let src_end = src_start.checked_add(src_len)?;
    let asset_abs = clip.source_offset > 0
        && (spec.pins.iter().all(|pin| pin.source_frame >= src_start)
            || spec.pins.iter().any(|pin| pin.source_frame > src_len));
    let last_valid = spec.pins.iter().rev().find_map(|&pin| {
        let abs_frame = if asset_abs {
            pin.source_frame
        } else {
            src_start.saturating_add(pin.source_frame)
        };
        (abs_frame >= src_start && abs_frame <= src_end).then_some((abs_frame, pin.song_tick))
    });
    match last_valid {
        Some((abs_frame, song_tick)) if abs_frame == src_end && song_tick > clip.start => {
            Some(song_tick)
        }
        Some((_, song_tick)) if song_tick >= base_end => {
            Some(Tick(song_tick.0.saturating_add(1).min(MAX_TIME)))
        }
        _ => Some(base_end),
    }
}

pub(super) fn warped_source_frame_at(project: &Project, clip: &Clip, at: Tick) -> Option<i64> {
    let end = warped_clip_end(project, clip)?;
    if at < clip.start || at > end {
        return None;
    }
    let src_end = clip.source_offset.checked_add(clip.source_frames)?;
    if at == clip.start {
        return Some(clip.source_offset);
    }
    if at == end {
        return Some(src_end);
    }
    if let Some((_, pins)) = normalized_warp_pins(project, clip, end) {
        if !pins.is_empty() {
            let src_start_u = u64::try_from(clip.source_offset).ok()?;
            let src_end_u = u64::try_from(src_end).ok()?;
            let mut knots: Vec<WarpPin> = Vec::with_capacity(pins.len() + 2);
            if pins[0].song_tick > clip.start && pins[0].source_frame > src_start_u {
                knots.push(WarpPin {
                    source_frame: src_start_u,
                    song_tick: clip.start,
                    locked: true,
                });
            }
            for pin in pins {
                if let Some(prev) = knots.last() {
                    if pin.source_frame <= prev.source_frame || pin.song_tick <= prev.song_tick {
                        continue;
                    }
                }
                knots.push(pin);
            }
            if knots
                .last()
                .is_none_or(|prev| prev.song_tick < end && prev.source_frame < src_end_u)
            {
                knots.push(WarpPin {
                    source_frame: src_end_u,
                    song_tick: end,
                    locked: true,
                });
            }
            if at <= knots[0].song_tick {
                return i64::try_from(knots[0].source_frame).ok();
            }
            let last = knots[knots.len() - 1];
            if at >= last.song_tick {
                return i64::try_from(last.source_frame).ok();
            }
            let idx = knots.partition_point(|pin| pin.song_tick <= at);
            let left = knots[idx - 1];
            let right = knots[idx];
            if at == left.song_tick {
                return i64::try_from(left.source_frame).ok();
            }
            if at == right.song_tick {
                return i64::try_from(right.source_frame).ok();
            }
            let span = (right.song_tick.0 - left.song_tick.0) as f64;
            if span <= 0.0 {
                return i64::try_from(left.source_frame).ok();
            }
            let t = (at.0 - left.song_tick.0) as f64 / span;
            let frame = (left.source_frame as f64
                + (right.source_frame - left.source_frame) as f64 * t)
                .round() as i64;
            let lo = i64::try_from(left.source_frame).ok()?;
            let hi = i64::try_from(right.source_frame).ok()?;
            return Some(frame.clamp(lo, hi));
        }
    }
    if let Some(frame) = clip.stretch_source_frame_at(at) {
        return Some(frame);
    }
    let rate = project.assets().get(&clip.asset)?.sample_rate;
    let native = project.tempo_map().at_rate(rate).ok()?;
    let delta = native.frame_at(at) - native.frame_at(clip.start);
    clip.source_offset.checked_add(delta)
}

fn source_window_start(project: &Project, clip: &Clip, forward_start: i64, frames: i64) -> i64 {
    if project
        .clip_mix_props(clip.id)
        .is_some_and(|mix| mix.reverse)
    {
        clip.source_offset + (clip.source_frames - frames) - (forward_start - clip.source_offset)
    } else {
        forward_start
    }
}

fn rebase_warp_spec_for_span(
    project: &Project,
    clip: &Clip,
    clip_end: Tick,
    span_start: Tick,
    span_end: Tick,
    span_source_offset: i64,
    span_source_frames: i64,
) -> Option<ClipWarpSpec> {
    let (mode, pins) = normalized_warp_pins(project, clip, clip_end)?;
    if pins.is_empty() {
        return Some(ClipWarpSpec {
            mode,
            pins: Vec::new(),
        });
    }
    let span_src_start = u64::try_from(span_source_offset).ok()?;
    let span_src_len = u64::try_from(span_source_frames).ok()?;
    let span_src_end = span_src_start.checked_add(span_src_len)?;
    let mut rebased: Vec<WarpPin> = Vec::with_capacity(pins.len() + 2);
    let start_pin = pins
        .iter()
        .find(|pin| pin.song_tick == span_start && pin.source_frame == span_src_start)
        .copied()
        .unwrap_or(WarpPin {
            source_frame: span_src_start,
            song_tick: span_start,
            locked: true,
        });
    rebased.push(start_pin);
    for pin in &pins {
        if pin.song_tick > span_start
            && pin.song_tick < span_end
            && pin.source_frame > span_src_start
            && pin.source_frame < span_src_end
        {
            if let Some(prev) = rebased.last() {
                if pin.source_frame <= prev.source_frame || pin.song_tick <= prev.song_tick {
                    continue;
                }
            }
            rebased.push(*pin);
        }
    }
    let end_pin = pins
        .iter()
        .find(|pin| pin.song_tick == span_end && pin.source_frame == span_src_end)
        .copied()
        .unwrap_or(WarpPin {
            source_frame: span_src_end,
            song_tick: span_end,
            locked: true,
        });
    if let Some(prev) = rebased.last() {
        if end_pin.source_frame > prev.source_frame && end_pin.song_tick > prev.song_tick {
            rebased.push(end_pin);
        }
    }
    let offset = source_window_start(project, clip, span_source_offset, span_source_frames) as u64;
    for pin in &mut rebased {
        pin.source_frame = offset + (pin.source_frame - span_src_start);
    }
    let spec = ClipWarpSpec {
        mode,
        pins: rebased,
    };
    spec.validate().ok()?;
    Some(spec)
}

#[allow(dead_code)]
pub(crate) fn trim_warped_clip_commands(
    project: &Project,
    clip: &Clip,
    new_start: Tick,
    new_end: Tick,
) -> Option<Vec<Command>> {
    let old_end = warped_clip_end(project, clip)?;
    if !(clip.start <= new_start && new_start < new_end && new_end <= old_end) {
        return None;
    }
    if (new_start, new_end) == (clip.start, old_end) {
        return Some(Vec::new());
    }
    let new_offset = warped_source_frame_at(project, clip, new_start)?;
    let new_src_end = warped_source_frame_at(project, clip, new_end)?;
    let new_frames = new_src_end.checked_sub(new_offset)?;
    if new_frames <= 0 {
        return None;
    }
    let has_warp_pins = project
        .clip_warp_spec(clip.id)
        .is_some_and(|w| w.mode != WarpStretchMode::Off && !w.pins.is_empty());
    let mut commands = Vec::new();
    if has_warp_pins && project.share_mode(clip.id) != ShareMode::Independent {
        commands.push(Command::MakeClipUnique { id: clip.id });
    }
    let source_offset = source_window_start(project, clip, new_offset, new_frames);
    if clip.stretch_length.is_some() {
        if !has_warp_pins && source_offset == new_offset {
            commands.push(Command::CropStretchedClip {
                id: clip.id,
                start: new_start,
                end: new_end,
            });
        } else {
            commands.push(Command::SetClipStretch {
                id: clip.id,
                length: None,
            });
            commands.push(Command::TrimClip {
                id: clip.id,
                start: new_start,
                source_offset,
                source_frames: new_frames,
            });
            commands.push(Command::SetClipStretch {
                id: clip.id,
                length: Some(Tick(new_end.0 - new_start.0)),
            });
            if let Some(warp) = rebase_warp_spec_for_span(
                project, clip, old_end, new_start, new_end, new_offset, new_frames,
            ) {
                commands.push(Command::SetClipWarpSpec {
                    clip: clip.id,
                    warp: Some(warp),
                });
            }
        }
    } else {
        commands.push(Command::TrimClip {
            id: clip.id,
            start: new_start,
            source_offset,
            source_frames: new_frames,
        });
        if has_warp_pins {
            commands.push(Command::SetClipStretch {
                id: clip.id,
                length: Some(Tick(new_end.0 - new_start.0)),
            });
            if let Some(warp) = rebase_warp_spec_for_span(
                project, clip, old_end, new_start, new_end, new_offset, new_frames,
            ) {
                commands.push(Command::SetClipWarpSpec {
                    clip: clip.id,
                    warp: Some(warp),
                });
            }
        }
    }
    if let Some(&orig_mix) = project.clip_mix_props(clip.id) {
        let trimmed = orig_mix.with_fades_clamped_to(Tick(new_end.0 - new_start.0));
        if trimmed != orig_mix {
            commands.push(Command::SetClipMixProps {
                clip: clip.id,
                props: (!trimmed.is_default()).then_some(trimmed),
            });
        }
    }
    Some(commands)
}

pub(super) fn split_commands(
    project: &Project,
    clip: &Clip,
    at: Tick,
    rate: Option<u32>,
    copy_source: Option<ClipId>,
) -> Result<Option<Vec<Command>>, &'static str> {
    let mut next_id = project.next_id();
    split_commands_with_next_id(project, clip, at, &mut next_id, rate, copy_source)
}

fn split_commands_with_next_id(
    project: &Project,
    clip: &Clip,
    at: Tick,
    next_id: &mut u64,
    rate: Option<u32>,
    copy_source: Option<ClipId>,
) -> Result<Option<Vec<Command>>, &'static str> {
    let Some(end) = warped_clip_end(project, clip) else {
        return Ok(None);
    };
    if !(clip.start < at && at < end) {
        return Ok(None);
    }
    if !project.tempo_map().is_constant_between(clip.start, end)
        && project.complete_warp_clip_end(clip.id, None).is_some()
    {
        return Err("变速锚点跨过了速度变化，分割会导致声音错位。此次未分割。");
    }
    if dormant_split::guarded(project, clip) {
        return dormant_split::preserve(project, clip, at, end, next_id, rate, copy_source)
            .map(Some);
    }
    let loop_offsets = loop_split::source_offsets(project, clip, at, rate)?;
    Ok(build_split(project, clip, at, end, next_id, loop_offsets))
}

fn build_split(
    project: &Project,
    clip: &Clip,
    at: Tick,
    end: Tick,
    next_id: &mut u64,
    loop_offsets: Option<(i64, i64)>,
) -> Option<Vec<Command>> {
    let active_warp = project
        .clip_warp_spec(clip.id)
        .filter(|w| w.mode != WarpStretchMode::Off);
    let has_warp_pins = active_warp.is_some_and(|w| !w.pins.is_empty());
    let split_frame = warped_source_frame_at(project, clip, at)?;
    let source_end = clip.source_offset.checked_add(clip.source_frames)?;
    if !(clip.source_offset < split_frame && split_frame < source_end) {
        return None;
    }
    let first = split_frame - clip.source_offset;
    let rest = source_end - split_frame;
    let (left_offset, right_offset) = loop_offsets.unwrap_or_else(|| {
        (
            source_window_start(project, clip, clip.source_offset, first),
            source_window_start(project, clip, split_frame, rest),
        )
    });
    let right_id = ClipId(*next_id);
    *next_id = next_id.checked_add(1)?;

    let mut commands = Vec::new();
    if clip.stretch_length.is_none() && active_warp.is_none() {
        commands.push(Command::TrimClip {
            id: clip.id,
            start: clip.start,
            source_offset: left_offset,
            source_frames: first,
        });
        commands.push(Command::AddClip {
            track: clip.track,
            asset: clip.asset,
            start: at,
            source_offset: right_offset,
            source_frames: rest,
        });
    } else if clip.stretch_length.is_some() && !has_warp_pins && right_offset == split_frame {
        commands.push(Command::SplitStretchedClip { id: clip.id, at });
        if let Some(spec) = active_warp {
            commands.push(Command::SetClipWarpSpec {
                clip: right_id,
                warp: Some(spec.clone()),
            });
        }
    } else {
        let left_warp = rebase_warp_spec_for_span(
            project,
            clip,
            end,
            clip.start,
            at,
            clip.source_offset,
            first,
        );
        let right_warp = rebase_warp_spec_for_span(project, clip, end, at, end, split_frame, rest);
        if project.share_mode(clip.id) != ShareMode::Independent {
            commands.push(Command::MakeClipUnique { id: clip.id });
        }
        if clip.stretch_length.is_some() && clip.stretch_source_frame_at(at) == Some(right_offset) {
            commands.push(Command::SplitStretchedClip { id: clip.id, at });
        } else {
            if clip.stretch_length.is_some() {
                commands.push(Command::SetClipStretch {
                    id: clip.id,
                    length: None,
                });
            }
            commands.push(Command::TrimClip {
                id: clip.id,
                start: clip.start,
                source_offset: left_offset,
                source_frames: first,
            });
            commands.push(Command::SetClipStretch {
                id: clip.id,
                length: Some(Tick(at.0 - clip.start.0)),
            });
            commands.push(Command::AddClip {
                track: clip.track,
                asset: clip.asset,
                start: at,
                source_offset: right_offset,
                source_frames: rest,
            });
            commands.push(Command::SetClipStretch {
                id: right_id,
                length: Some(Tick(end.0 - at.0)),
            });
        }
        if let Some(warp) = left_warp {
            commands.push(Command::SetClipWarpSpec {
                clip: clip.id,
                warp: Some(warp),
            });
        }
        if let Some(warp) = right_warp {
            commands.push(Command::SetClipWarpSpec {
                clip: right_id,
                warp: Some(warp),
            });
        }
    }

    let split_in_core = commands
        .iter()
        .any(|command| matches!(command, Command::SplitStretchedClip { .. }));
    if let Some(&orig_mix) = project.clip_mix_props(clip.id).filter(|_| !split_in_core) {
        let (left_mix, right_mix) =
            orig_mix.split_at_lengths(Tick(at.0 - clip.start.0), Tick(end.0 - at.0));
        if left_mix != orig_mix {
            commands.push(Command::SetClipMixProps {
                clip: clip.id,
                props: (!left_mix.is_default()).then_some(left_mix),
            });
        }
        if !right_mix.is_default() {
            commands.push(Command::SetClipMixProps {
                clip: right_id,
                props: Some(right_mix),
            });
        }
    }
    if let Some(color) = project.clip_color(clip.id) {
        commands.push(Command::SetClipColor {
            clip: right_id,
            color: Some(color),
        });
    }
    Some(commands)
}

impl Editor {
    pub(crate) fn remove_tracks(
        &mut self,
        project: &mut Project,
        history: &mut History,
        tracks: &[TrackId],
    ) -> Applied {
        let tracks = tracks.iter().copied().collect();
        let commands = removal(project, &tracks);
        self.commit(project, history, Command::Batch(commands))
    }

    pub(super) fn can_split(&self, project: &Project) -> bool {
        let mut audio = false;
        for clip in self
            .selection
            .clips
            .iter()
            .filter_map(|id| project.clips().get(id))
        {
            if is_plain_loop(project, clip) || dormant_split::guarded(project, clip) {
                audio |= clip.start < self.play_start
                    && warped_clip_end(project, clip).is_some_and(|end| self.play_start < end);
                continue;
            }
            let Ok(plan) = split_commands(project, clip, self.play_start, self.split_rate, None)
            else {
                return false;
            };
            audio |= plan.is_some();
        }
        let notes = self
            .selection
            .note_clips
            .iter()
            .filter_map(|id| project.note_clip(*id))
            .any(|clip| split_note_command(clip, self.play_start).is_some());
        audio || notes
    }

    pub(super) fn delete_selection(
        &mut self,
        project: &mut Project,
        history: &mut History,
    ) -> Applied {
        let commands: Vec<Command> = if self.selection.tracks.is_empty() {
            self.selection
                .clips
                .iter()
                .map(|id| Command::RemoveClip { id: *id })
                .chain(
                    self.selection
                        .note_clips
                        .iter()
                        .map(|id| Command::RemoveNoteClip { id: *id }),
                )
                .collect()
        } else {
            removal(project, &self.selection.tracks)
        };
        if commands.is_empty() {
            return Applied::failed(&"nothing is selected to delete");
        }
        match self.submit(project, history, commands) {
            Ok(done) => {
                self.selection.clear();
                done.applied
            }
            Err(refused) => refused,
        }
    }

    pub(super) fn duplicate_selection(
        &mut self,
        project: &mut Project,
        history: &mut History,
    ) -> Applied {
        if !self.selection.has_clips() && !self.selection.tracks.is_empty() {
            return Applied::failed(&"duplicating tracks is not part of W1");
        }
        let clips = selected_clips(self, project);
        let note_clips = selected_note_clips(self, project);
        let end_of = |clip: &Clip| project.clip_end(clip.id).map(|end| end.0);
        let first = clips
            .iter()
            .map(|clip| clip.start.0)
            .chain(note_clips.iter().map(|clip| clip.start.0))
            .min();
        let last = clips
            .iter()
            .filter_map(end_of)
            .chain(
                note_clips
                    .iter()
                    .filter_map(|clip| clip.start.0.checked_add(clip.length.0)),
            )
            .max();
        let (Some(first), Some(last)) = (first, last) else {
            return Applied::failed(&"nothing is selected to duplicate");
        };
        let shift = last - first;
        let commands: Vec<Command> = clips
            .iter()
            .map(|clip| Command::DuplicateAudioClip {
                id: clip.id,
                track: clip.track,
                start: Tick(clip.start.0 + shift),
            })
            .chain(note_clips.iter().map(|clip| Command::DuplicateNoteClip {
                id: clip.id,
                track: clip.track,
                start: Tick(clip.start.0 + shift),
            }))
            .collect();
        match self.submit(project, history, commands) {
            Ok(done) => {
                self.anchor = done.made.last().copied();
                let (made_audio, made_notes): (Vec<_>, Vec<_>) = done
                    .made
                    .into_iter()
                    .partition(|id| project.clips().contains_key(id));
                self.selection.clear();
                self.selection.add(made_audio);
                self.selection.add_note_clips(made_notes);
                done.applied
            }
            Err(refused) => refused,
        }
    }

    pub(super) fn split_at_play_start(
        &mut self,
        project: &mut Project,
        history: &mut History,
    ) -> Applied {
        self.split_at(project, history, self.play_start)
    }

    pub(crate) fn split_at(
        &mut self,
        project: &mut Project,
        history: &mut History,
        at: Tick,
    ) -> Applied {
        let clips = selected_clips(self, project);
        let note_clips = selected_note_clips(self, project);
        let mut next_id = project.next_id();
        let mut commands = Vec::new();
        for clip in &clips {
            let plan = match split_commands_with_next_id(
                project,
                clip,
                at,
                &mut next_id,
                self.split_rate,
                None,
            ) {
                Ok(plan) => plan,
                Err(reason) => return Applied::failed(&reason),
            };
            if let Some(split) = plan {
                if project.clip_referenced_by_take_lane(clip.id) {
                    return Applied::failed(&TAKE_SPLIT_HINT);
                }
                commands.extend(split);
            }
        }
        for clip in note_clips {
            if let Some(split) = split_note_command(clip, at) {
                if project.clip_referenced_by_take_lane(clip.id) {
                    return Applied::failed(&TAKE_SPLIT_HINT);
                }
                commands.push(split);
            }
        }
        if commands.is_empty() {
            return Applied::failed(&"所选片段无法在此位置分割");
        }
        match self.submit(project, history, commands) {
            Ok(done) => {
                self.anchor = done.made.last().copied().or(self.anchor);
                let (made_audio, made_notes): (Vec<_>, Vec<_>) = done
                    .made
                    .into_iter()
                    .partition(|id| project.clips().contains_key(id));
                self.selection.add(made_audio);
                self.selection.add_note_clips(made_notes);
                done.applied
            }
            Err(refused) => refused,
        }
    }

    pub(super) fn nudge(
        &mut self,
        project: &mut Project,
        history: &mut History,
        ctx: &ViewContext,
        (right, fine): (bool, bool),
    ) -> Applied {
        let clips = selected_clips(self, project);
        let phrases = selected_note_clips(self, project);
        let starts = clips
            .iter()
            .map(|clip| clip.start.0)
            .chain(phrases.iter().map(|clip| clip.start.0));
        let edge = if right { starts.max() } else { starts.min() };
        let Some(edge) = edge else {
            return Applied::failed(&"select clips to move first");
        };
        let scene = Scene {
            project,
            ctx,
            snap: self.snap,
        };
        let step = step_at(&scene, edge).clamp(1, MAX_TIME);
        let step = if fine { (step / 16).max(1) } else { step };
        let wanted = if right { step } else { -step };
        let delta = shared_room(project, &clips, &phrases, wanted);
        if delta == 0 {
            return Applied::failed(&"the selection cannot move further");
        }
        let audio = clips.iter().map(|clip| Command::MoveClip {
            id: clip.id,
            track: clip.track,
            start: Tick(clip.start.0 + delta),
        });
        let notes = phrases.iter().map(|clip| Command::MoveNoteClipTo {
            id: clip.id,
            track: clip.track,
            start: Tick(clip.start.0 + delta),
        });
        let commands = audio.chain(notes).collect();
        self.run(project, history, commands)
    }
}

#[cfg(test)]
mod tests {
    use purloom_core::{
        ClipId, ClipMixProps, ClipWarpSpec, Command, History, Project, Tick, WarpPin,
        WarpStretchMode, PPQ,
    };

    use super::{trim_warped_clip_commands, warped_source_frame_at};
    use crate::editor::Editor;

    fn setup_project(
        rate: u32,
        asset_frames: i64,
        tracks: usize,
    ) -> (Project, purloom_core::AssetId, Vec<purloom_core::TrackId>) {
        let mut project = Project::new();
        let asset = project
            .add_asset("take.wav", "a".repeat(64), 2, rate, asset_frames)
            .unwrap();
        let track_ids = (0..tracks)
            .map(|i| project.add_track(format!("Track {i}")).unwrap())
            .collect();
        (project, asset, track_ids)
    }

    #[test]
    fn warped_clip_split_at_midpoint_preserves_continuous_source_frame_pins_and_mix_props() {
        let (mut project, asset, tracks) = setup_project(48_000, 96_000, 1);
        let clip_id = project
            .add_clip(tracks[0], asset, Tick(PPQ), 0, 48_000)
            .unwrap();
        let mut history = History::new();
        let warp = ClipWarpSpec {
            mode: WarpStretchMode::Beats,
            pins: vec![
                WarpPin {
                    source_frame: 0,
                    song_tick: Tick(PPQ),
                    locked: true,
                },
                WarpPin {
                    source_frame: 12_000,
                    song_tick: Tick(PPQ * 2),
                    locked: false,
                },
                WarpPin {
                    source_frame: 36_000,
                    song_tick: Tick(PPQ * 2 + PPQ / 2),
                    locked: false,
                },
                WarpPin {
                    source_frame: 48_000,
                    song_tick: Tick(PPQ * 3),
                    locked: true,
                },
            ],
        };
        let mix = ClipMixProps {
            fade_in_ticks: Tick(120),
            fade_out_ticks: Tick(240),
            fade_in_curve: 0.4,
            fade_out_curve: -0.25,
            gain_db: -3.5,
            muted: true,
            loop_enabled: false,
            loop_length_ticks: None,
            reverse: true,
            pitch_semitones: 2.0,
        };
        let color = [80, 160, 220, 255];
        project
            .apply(Command::SetClipWarpSpec {
                clip: clip_id,
                warp: Some(warp),
            })
            .unwrap();
        project
            .apply(Command::SetClipMixProps {
                clip: clip_id,
                props: Some(mix),
            })
            .unwrap();
        project
            .apply(Command::SetClipColor {
                clip: clip_id,
                color: Some(color),
            })
            .unwrap();

        let mut editor = Editor::default();
        editor.select_clip_preserving_play_start(&project, clip_id);
        let midpoint = Tick(PPQ * 2);
        editor.set_play_start(midpoint.0 as f64);
        let next_id = ClipId(project.next_id());
        let before = project.snapshot();

        let applied = editor.split_at_play_start(&mut project, &mut history);
        assert!(applied.changed);
        assert_eq!(project.clips().len(), 2);

        let head = project.clips()[&clip_id];
        let tail = project.clips()[&next_id];
        assert_eq!(head.start, Tick(PPQ));
        assert_eq!(head.source_offset, 36_000);
        assert_eq!(head.source_frames, 12_000);
        assert_eq!(tail.start, midpoint);
        assert_eq!(tail.source_offset, 0);
        assert_eq!(tail.source_frames, 36_000);
        assert_eq!(tail.source_offset + tail.source_frames, head.source_offset);
        assert_eq!(project.clip_end(clip_id), Some(midpoint));
        assert_eq!(project.clip_end(next_id), Some(Tick(PPQ * 3)));

        let head_warp = project.clip_warp_spec(clip_id).unwrap();
        let tail_warp = project.clip_warp_spec(next_id).unwrap();
        assert_eq!(head_warp.mode, WarpStretchMode::Beats);
        assert_eq!(tail_warp.mode, WarpStretchMode::Beats);
        assert_eq!(
            head_warp.pins,
            vec![
                WarpPin {
                    source_frame: 36_000,
                    song_tick: Tick(PPQ),
                    locked: true,
                },
                WarpPin {
                    source_frame: 48_000,
                    song_tick: midpoint,
                    locked: false,
                },
            ]
        );
        assert_eq!(
            tail_warp.pins,
            vec![
                WarpPin {
                    source_frame: 0,
                    song_tick: midpoint,
                    locked: false,
                },
                WarpPin {
                    source_frame: 24_000,
                    song_tick: Tick(PPQ * 2 + PPQ / 2),
                    locked: false,
                },
                WarpPin {
                    source_frame: 36_000,
                    song_tick: Tick(PPQ * 3),
                    locked: true,
                },
            ]
        );
        assert_eq!(
            head_warp.pins.first().unwrap().source_frame,
            tail_warp.pins.last().unwrap().source_frame
        );

        let head_mix = project.clip_mix_props(clip_id).unwrap();
        let tail_mix = project.clip_mix_props(next_id).unwrap();
        assert!(head_mix.muted && tail_mix.muted);
        assert_eq!(head_mix.gain_db, -3.5);
        assert_eq!(head_mix.fade_in_ticks, Tick(120));
        assert_eq!(head_mix.fade_out_ticks, Tick(0));
        assert_eq!(head_mix.fade_in_curve, 0.4);
        assert!(head_mix.reverse);
        assert_eq!(head_mix.pitch_semitones, 2.0);
        assert_eq!(tail_mix.gain_db, -3.5);
        assert_eq!(tail_mix.fade_in_ticks, Tick(0));
        assert_eq!(tail_mix.fade_out_ticks, Tick(240));
        assert_eq!(tail_mix.fade_out_curve, -0.25);
        assert!(tail_mix.reverse);
        assert_eq!(tail_mix.pitch_semitones, 2.0);
        assert_eq!(project.clip_color(next_id), Some(color));

        assert!(editor.undo(&mut project, &mut history).changed);
        assert_eq!(project.clips(), before.clips());
        assert_eq!(
            project.clip_warp_spec(clip_id),
            before.clip_warp_spec(clip_id)
        );
        assert_eq!(
            project.clip_mix_props(clip_id),
            before.clip_mix_props(clip_id)
        );
        assert_eq!(project.clip_color(clip_id), before.clip_color(clip_id));
        assert_eq!(project.clip_warp_spec(next_id), None);
        assert_eq!(project.clip_mix_props(next_id), None);
        assert_eq!(project.clip_color(next_id), None);
        assert!(editor.redo(&mut project, &mut history).changed);
        assert_eq!(project.clips().len(), 2);
    }

    #[test]
    fn warped_stretched_clip_split_and_trim_interpolate_across_pins() {
        let (mut project, asset, tracks) = setup_project(48_000, 96_000, 1);
        let clip_id = project
            .add_clip(tracks[0], asset, Tick(0), 0, 48_000)
            .unwrap();
        let mut history = History::new();
        project
            .apply(Command::SetClipStretch {
                id: clip_id,
                length: Some(Tick(PPQ * 4)),
            })
            .unwrap();
        project
            .apply(Command::SetClipWarpSpec {
                clip: clip_id,
                warp: Some(ClipWarpSpec {
                    mode: WarpStretchMode::Polyphonic,
                    pins: vec![
                        WarpPin {
                            source_frame: 12_000,
                            song_tick: Tick(PPQ),
                            locked: false,
                        },
                        WarpPin {
                            source_frame: 42_000,
                            song_tick: Tick(PPQ * 3),
                            locked: false,
                        },
                    ],
                }),
            })
            .unwrap();
        project
            .apply(Command::SetClipMixProps {
                clip: clip_id,
                props: Some(ClipMixProps {
                    gain_db: 1.5,
                    pitch_semitones: -3.0,
                    loop_enabled: true,
                    loop_length_ticks: Some(Tick(PPQ)),
                    ..ClipMixProps::default()
                }),
            })
            .unwrap();

        // Midpoint Tick(PPQ * 2) lies halfway between (12_000, PPQ) and (42_000, PPQ*3) -> 27_000.
        let clip_before = project.clips()[&clip_id];
        assert_eq!(
            warped_source_frame_at(&project, &clip_before, Tick(PPQ * 2)),
            Some(27_000)
        );
        assert_eq!(
            warped_source_frame_at(&project, &clip_before, Tick(PPQ / 2)),
            Some(6_000)
        );

        // Trim [PPQ/2 .. PPQ*3] -> source_offset 6_000, source_frames 36_000 (42_000 - 6_000).
        let trim_cmds =
            trim_warped_clip_commands(&project, &clip_before, Tick(PPQ / 2), Tick(PPQ * 3))
                .unwrap();
        let mut trimmed_project = project.snapshot();
        trimmed_project.apply(Command::Batch(trim_cmds)).unwrap();
        let trimmed = trimmed_project.clips()[&clip_id];
        assert_eq!(trimmed.start, Tick(PPQ / 2));
        assert_eq!(trimmed.source_offset, 6_000);
        assert_eq!(trimmed.source_frames, 36_000);
        assert_eq!(trimmed.stretch_length, Some(Tick(PPQ * 3 - PPQ / 2)));
        assert_eq!(
            trimmed_project.clip_warp_spec(clip_id).unwrap().pins,
            vec![
                WarpPin {
                    source_frame: 6_000,
                    song_tick: Tick(PPQ / 2),
                    locked: true,
                },
                WarpPin {
                    source_frame: 12_000,
                    song_tick: Tick(PPQ),
                    locked: false,
                },
                WarpPin {
                    source_frame: 42_000,
                    song_tick: Tick(PPQ * 3),
                    locked: false,
                },
            ]
        );

        // Split original stretched+warped clip at midpoint PPQ * 2.
        let mut editor = Editor::default();
        editor.select_clip_preserving_play_start(&project, clip_id);
        let right_id = ClipId(project.next_id());
        editor.set_play_start((PPQ * 2) as f64);
        let applied = editor.split_at_play_start(&mut project, &mut history);
        assert!(applied.changed);

        let head = project.clips()[&clip_id];
        let tail = project.clips()[&right_id];
        assert_eq!(head.source_offset, 0);
        assert_eq!(head.source_frames, 27_000);
        assert_eq!(head.stretch_length, Some(Tick(PPQ * 2)));
        assert_eq!(tail.start, Tick(PPQ * 2));
        assert_eq!(tail.source_offset, 27_000);
        assert_eq!(tail.source_frames, 21_000);
        assert_eq!(tail.stretch_length, Some(Tick(PPQ * 2)));
        assert_eq!(
            project.clip_warp_spec(clip_id).unwrap().pins,
            vec![
                WarpPin {
                    source_frame: 0,
                    song_tick: Tick(0),
                    locked: true,
                },
                WarpPin {
                    source_frame: 12_000,
                    song_tick: Tick(PPQ),
                    locked: false,
                },
                WarpPin {
                    source_frame: 27_000,
                    song_tick: Tick(PPQ * 2),
                    locked: true,
                },
            ]
        );
        assert_eq!(
            project.clip_warp_spec(right_id).unwrap().pins,
            vec![
                WarpPin {
                    source_frame: 27_000,
                    song_tick: Tick(PPQ * 2),
                    locked: true,
                },
                WarpPin {
                    source_frame: 42_000,
                    song_tick: Tick(PPQ * 3),
                    locked: false,
                },
                WarpPin {
                    source_frame: 48_000,
                    song_tick: Tick(PPQ * 4),
                    locked: true,
                },
            ]
        );
        let right_mix = project.clip_mix_props(right_id).unwrap();
        assert_eq!(right_mix.gain_db, 1.5);
        assert_eq!(right_mix.pitch_semitones, -3.0);
        assert!(right_mix.loop_enabled);
        assert_eq!(right_mix.loop_length_ticks, Some(Tick(PPQ)));
    }

    #[test]
    fn multi_clip_warped_split_in_single_batch_assigns_distinct_ids() {
        let (mut project, asset, tracks) = setup_project(48_000, 96_000, 2);
        let c0 = project
            .add_clip(tracks[0], asset, Tick(0), 0, 48_000)
            .unwrap();
        let c1 = project
            .add_clip(tracks[1], asset, Tick(0), 0, 48_000)
            .unwrap();
        project
            .apply(Command::SetClipWarpSpec {
                clip: c0,
                warp: Some(ClipWarpSpec {
                    mode: WarpStretchMode::Beats,
                    pins: vec![
                        WarpPin {
                            source_frame: 0,
                            song_tick: Tick(0),
                            locked: true,
                        },
                        WarpPin {
                            source_frame: 10_000,
                            song_tick: Tick(PPQ),
                            locked: true,
                        },
                        WarpPin {
                            source_frame: 48_000,
                            song_tick: Tick(PPQ * 2),
                            locked: true,
                        },
                    ],
                }),
            })
            .unwrap();
        project
            .apply(Command::SetClipMixProps {
                clip: c0,
                props: Some(ClipMixProps {
                    gain_db: -6.0,
                    ..ClipMixProps::default()
                }),
            })
            .unwrap();
        project
            .apply(Command::SetClipWarpSpec {
                clip: c1,
                warp: Some(ClipWarpSpec {
                    mode: WarpStretchMode::RePitch,
                    pins: vec![
                        WarpPin {
                            source_frame: 0,
                            song_tick: Tick(0),
                            locked: true,
                        },
                        WarpPin {
                            source_frame: 30_000,
                            song_tick: Tick(PPQ),
                            locked: true,
                        },
                        WarpPin {
                            source_frame: 48_000,
                            song_tick: Tick(PPQ * 2),
                            locked: true,
                        },
                    ],
                }),
            })
            .unwrap();
        project
            .apply(Command::SetClipMixProps {
                clip: c1,
                props: Some(ClipMixProps {
                    gain_db: 3.0,
                    reverse: true,
                    ..ClipMixProps::default()
                }),
            })
            .unwrap();

        let mut editor = Editor::default();
        editor.selection.replace([c0, c1]);
        editor.set_play_start(PPQ as f64);
        let right_0 = ClipId(project.next_id());
        let right_1 = ClipId(project.next_id() + 1);
        let mut history = History::new();
        assert!(
            editor
                .split_at_play_start(&mut project, &mut history)
                .changed
        );

        assert_eq!(project.clips()[&right_0].source_offset, 10_000);
        assert_eq!(project.clips()[&right_1].source_offset, 0);
        assert_eq!(
            project.clip_warp_spec(right_0).unwrap().mode,
            WarpStretchMode::Beats
        );
        assert_eq!(
            project.clip_warp_spec(right_1).unwrap().mode,
            WarpStretchMode::RePitch
        );
        assert_eq!(project.clip_mix_props(right_0).unwrap().gain_db, -6.0);
        assert_eq!(project.clip_mix_props(right_1).unwrap().gain_db, 3.0);
        assert!(project.clip_mix_props(right_1).unwrap().reverse);
    }
}
