use std::collections::BTreeSet;

use purloom_audio_io::{
    detect_transients_multiband, AssetStore, MultiBandTransientConfig, Pcm, DEFAULT_BUDGET_BYTES,
};
use purloom_core::{
    eval_curve_progress, ClipId, Command, Error, KeySignatureSpec, NewNote, Note, NoteId,
    SegmentCurve, Tick, TrackId, MAX_NOTE_KEY, MAX_NOTE_VELOCITY, MAX_TIME,
};

use super::{refused, Studio};
use crate::editor::Applied;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScaleKind {
    Major,
    NaturalMinor,
    HarmonicMinor,
    Dorian,
    PentatonicMajor,
    PentatonicMinor,
    Blues,
    Chromatic,
}

impl ScaleKind {
    pub const fn intervals(self) -> &'static [u8] {
        match self {
            Self::Major => &[0, 2, 4, 5, 7, 9, 11],
            Self::NaturalMinor => &[0, 2, 3, 5, 7, 8, 10],
            Self::HarmonicMinor => &[0, 2, 3, 5, 7, 8, 11],
            Self::Dorian => &[0, 2, 3, 5, 7, 9, 10],
            Self::PentatonicMajor => &[0, 2, 4, 7, 9],
            Self::PentatonicMinor => &[0, 3, 5, 7, 10],
            Self::Blues => &[0, 3, 5, 6, 7, 10],
            Self::Chromatic => &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
        }
    }

    pub fn contains_pitch_class(self, root_pitch_class: u8, key: u8) -> bool {
        let root = root_pitch_class % 12;
        let pc = (key % 12 + 12 - root) % 12;
        self.intervals().contains(&pc)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArpPattern {
    Up,
    Down,
    UpDown,
    ChordOrder,
}

#[derive(Clone, Copy, Debug)]
struct SplitMix64(u64);

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn signed_range(&mut self, bound: i64) -> i64 {
        if bound <= 0 {
            return 0;
        }
        let span = (bound as u128).saturating_mul(2).saturating_add(1);
        let offset = (u128::from(self.next_u64()) % span) as i64;
        offset - bound
    }
}

fn clamp_unit_f64(value: f32, fallback: f64) -> f64 {
    if value.is_finite() {
        f64::from(value).clamp(0.0, 1.0)
    } else {
        fallback
    }
}

fn target_notes(notes: &[Note], selected: Option<&BTreeSet<NoteId>>) -> Vec<Note> {
    match selected {
        Some(ids) => notes
            .iter()
            .copied()
            .filter(|note| ids.contains(&note.id))
            .collect(),
        None => notes.to_vec(),
    }
}

pub(super) fn swung_grid_target(start: i64, grid_ticks: i64, swing_ratio: f64) -> i64 {
    let pair_span = grid_ticks.saturating_mul(2);
    let pair = start.div_euclid(pair_span);
    let swing_offset = (swing_ratio * 0.5 * grid_ticks as f64).round() as i64;
    let candidates = [
        pair.saturating_mul(pair_span),
        pair.saturating_mul(pair_span)
            .saturating_add(grid_ticks)
            .saturating_add(swing_offset),
        pair.saturating_add(1).saturating_mul(pair_span),
    ];

    let mut best = candidates[0];
    let mut best_dist = (start - best).abs();
    for candidate in candidates.into_iter().skip(1) {
        let dist = (start - candidate).abs();
        if dist < best_dist || (dist == best_dist && candidate > best) {
            best = candidate;
            best_dist = dist;
        }
    }
    best
}

fn snap_key_to_scale(key: u8, root_pitch_class: u8, scale: ScaleKind) -> u8 {
    let clamped = key.min(MAX_NOTE_KEY);
    if scale.contains_pitch_class(root_pitch_class, clamped) {
        return clamped;
    }
    for delta in 1..=12_u8 {
        if let Some(down) = clamped.checked_sub(delta) {
            if scale.contains_pitch_class(root_pitch_class, down) {
                return down;
            }
        }
        let up = clamped.saturating_add(delta);
        if up <= MAX_NOTE_KEY && scale.contains_pitch_class(root_pitch_class, up) {
            return up;
        }
    }
    clamped
}

fn build_arp_pool(group: &[Note], pattern: ArpPattern, octaves: u8) -> Vec<(u8, u8)> {
    let mut ordered = group.to_vec();
    match pattern {
        ArpPattern::Up | ArpPattern::Down | ArpPattern::UpDown => {
            ordered.sort_by_key(|note| (note.key, note.id));
        }
        ArpPattern::ChordOrder => {
            ordered.sort_by_key(|note| (note.start, note.id));
        }
    }

    let mut expanded = Vec::with_capacity(ordered.len() * usize::from(octaves));
    for oct in 0..octaves {
        let shift = u16::from(oct) * 12;
        for note in &ordered {
            let pitched = u16::from(note.key) + shift;
            if pitched <= u16::from(MAX_NOTE_KEY) {
                expanded.push((pitched as u8, note.velocity));
            }
        }
    }

    if expanded.is_empty() {
        return expanded;
    }

    match pattern {
        ArpPattern::Up | ArpPattern::ChordOrder => expanded,
        ArpPattern::Down => {
            expanded.reverse();
            expanded
        }
        ArpPattern::UpDown => {
            if expanded.len() <= 2 {
                return expanded;
            }
            let turn_len = expanded.len() - 2;
            let mut cycle = Vec::with_capacity(expanded.len() + turn_len);
            cycle.extend_from_slice(&expanded);
            for &item in expanded[1..expanded.len() - 1].iter().rev() {
                cycle.push(item);
            }
            cycle
        }
    }
}

fn arpeggiate_group_notes(
    targets: &[Note],
    step_ticks: i64,
    pattern: ArpPattern,
    octaves: u8,
) -> Vec<NewNote> {
    let mut sorted = targets.to_vec();
    sorted.sort_by_key(|note| (note.start, note.id));

    let mut groups: Vec<Vec<Note>> = Vec::new();
    for note in sorted {
        if let Some(last_group) = groups.last_mut() {
            if last_group[0].start == note.start {
                last_group.push(note);
                continue;
            }
        }
        groups.push(vec![note]);
    }

    let mut out = Vec::new();
    for (idx, group) in groups.iter().enumerate() {
        let span_start = group[0].start.0;
        let raw_end = group
            .iter()
            .map(|note| note.start.0.saturating_add(note.length.0))
            .max()
            .unwrap_or(span_start.saturating_add(1));
        let span_end = match groups.get(idx + 1) {
            Some(next) => raw_end.min(next[0].start.0).max(span_start + 1),
            None => raw_end.max(span_start + 1),
        };
        let pool = build_arp_pool(group, pattern, octaves);
        if pool.is_empty() {
            continue;
        }
        let mut cursor = span_start;
        let mut step_index = 0_usize;
        while cursor < span_end {
            let (key, velocity) = pool[step_index % pool.len()];
            let length = step_ticks.min(span_end - cursor).max(1);
            if cursor <= MAX_TIME && cursor.saturating_add(length) <= MAX_TIME {
                out.push(NewNote {
                    start: Tick(cursor),
                    length: Tick(length),
                    key,
                    velocity,
                });
            }
            cursor = cursor.saturating_add(step_ticks);
            step_index += 1;
        }
    }
    out
}

fn slice_pcm_range(pcm: &Pcm, source_offset: i64, source_frames: i64) -> Option<Pcm> {
    let channels = usize::from(pcm.channels);
    if !matches!(channels, 1 | 2) || source_frames <= 0 {
        return None;
    }
    let avail = pcm.available_frames() as usize;
    let start = usize::try_from(source_offset.max(0)).ok()?.min(avail);
    let len = usize::try_from(source_frames).ok()?;
    let end = start.saturating_add(len).min(avail);
    if end <= start {
        return None;
    }
    let slice = pcm.samples[start * channels..end * channels]
        .to_vec()
        .into_boxed_slice();
    Pcm::new(pcm.channels, slice)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransientSliceSpec {
    pub sample_rate: u32,
    pub clip_start: Tick,
    pub clip_length: Tick,
    pub stretch_length: Option<Tick>,
    pub base_pitch: u8,
    pub threshold: f32,
}

/// Pure helper converting PCM transient detections to clip-relative MIDI trigger notes.
pub fn transient_markers_to_notes(
    pcm: &Pcm,
    tempo_map: &purloom_core::TempoMap,
    spec: TransientSliceSpec,
) -> Vec<NewNote> {
    let total_frames = pcm.available_frames();
    if total_frames == 0 || spec.sample_rate == 0 || spec.clip_length.0 <= 0 {
        return Vec::new();
    }
    let threshold_norm = if spec.threshold.is_finite() {
        spec.threshold.clamp(0.0, 1.0)
    } else {
        0.25
    };
    let mut config = MultiBandTransientConfig::with_sample_rate(spec.sample_rate);
    config.sensitivity = (1.0 - threshold_norm).clamp(0.0, 1.0);
    let markers = detect_transients_multiband(pcm, &config);
    if markers.is_empty() {
        return Vec::new();
    }

    let rate_map = match tempo_map.at_rate(spec.sample_rate) {
        Ok(map) => map,
        Err(_) => return Vec::new(),
    };
    let clip_start_frame = rate_map.frame_at(spec.clip_start);
    let max_rel_tick = spec.clip_length.0.saturating_sub(1).max(0);

    // Deduplicate markers landing on the same tick, keeping the strongest transient.
    let mut onset_ticks: Vec<(i64, f32)> = Vec::new();
    for marker in markers {
        if marker.strength < threshold_norm {
            continue;
        }
        let rel_tick = if let Some(stretched) = spec.stretch_length {
            let scaled = (u128::from(marker.frame) * stretched.0.max(1) as u128)
                / u128::from(total_frames.max(1));
            (scaled as i64).clamp(0, max_rel_tick)
        } else {
            let abs_frame = clip_start_frame.saturating_add(marker.frame as i64);
            let abs_tick = rate_map.tick_at(abs_frame);
            (abs_tick.0 - spec.clip_start.0).clamp(0, max_rel_tick)
        };
        if let Some(last) = onset_ticks.last_mut() {
            if last.0 == rel_tick {
                last.1 = last.1.max(marker.strength);
                continue;
            }
        }
        onset_ticks.push((rel_tick, marker.strength));
    }

    let base = u16::from(spec.base_pitch.min(MAX_NOTE_KEY));
    let mut notes = Vec::with_capacity(onset_ticks.len());
    for (idx, &(start_tick, strength)) in onset_ticks.iter().enumerate() {
        let next_tick = onset_ticks
            .get(idx + 1)
            .map_or(spec.clip_length.0, |&(next, _)| next);
        let length = (next_tick - start_tick).max(1).min(MAX_TIME - start_tick);
        let key = base.saturating_add(idx as u16).min(u16::from(MAX_NOTE_KEY)) as u8;
        let vel = (40.0 + 87.0 * f64::from(strength.clamp(0.0, 1.0)))
            .round()
            .clamp(1.0, f64::from(MAX_NOTE_VELOCITY)) as u8;
        notes.push(NewNote {
            start: Tick(start_tick),
            length: Tick(length),
            key,
            velocity: vel,
        });
    }
    notes
}

impl Studio {
    /// Quantizes all notes in `clip_id` to `grid_ticks` with configurable swing (`0.0..=1.0`)
    /// and pull strength (`0.0..=1.0`), committing as one atomic undoable batch.
    pub fn quantize_notes(
        &mut self,
        clip_id: ClipId,
        grid_ticks: i64,
        swing_ratio: f32,
        strength: f32,
    ) -> Applied {
        self.quantize_notes_selected(clip_id, None, grid_ticks, swing_ratio, strength)
    }

    /// Quantizes selected (or all when `None`) notes in `clip_id` as one atomic undoable batch.
    pub fn quantize_notes_selected(
        &mut self,
        clip_id: ClipId,
        selected: Option<&BTreeSet<NoteId>>,
        grid_ticks: i64,
        swing_ratio: f32,
        strength: f32,
    ) -> Applied {
        if !self.is_open() {
            return refused();
        }
        if grid_ticks <= 0 {
            return Applied::failed(&"quantize grid must be positive");
        }
        let Some(clip) = self.project.note_clip(clip_id) else {
            return Applied::failed(&Error::MissingNoteClip(clip_id));
        };
        let swing = clamp_unit_f64(swing_ratio, 0.0);
        let pull = clamp_unit_f64(strength, 1.0);
        let targets = target_notes(clip.notes(), selected);
        if targets.is_empty() || pull == 0.0 {
            return Applied::default();
        }
        let clip_max_start = clip.length.0.saturating_sub(1).max(0);
        let mut edited = Vec::with_capacity(targets.len());
        let mut changed = false;
        for mut note in targets {
            let target = swung_grid_target(note.start.0, grid_ticks, swing);
            let delta = ((target - note.start.0) as f64 * pull).round() as i64;
            let max_start = clip_max_start.min(MAX_TIME.saturating_sub(note.length.0));
            let next_start = note.start.0.saturating_add(delta).clamp(0, max_start);
            if next_start != note.start.0 {
                note.start = Tick(next_start);
                changed = true;
            }
            edited.push(note);
        }
        if !changed {
            return Applied::default();
        }
        self.commit(Command::Batch(vec![Command::EditNotes {
            clip: clip_id,
            notes: edited,
        }]))
    }

    /// Applies deterministic SplitMix64 timing and velocity jitter clamped to clip and MIDI bounds.
    pub fn humanize_notes(
        &mut self,
        clip_id: ClipId,
        seed: u64,
        timing_jitter_ticks: i64,
        velocity_jitter: u8,
    ) -> Applied {
        self.humanize_notes_selected(clip_id, None, seed, timing_jitter_ticks, velocity_jitter)
    }

    /// Applies deterministic SplitMix64 timing and velocity jitter to selected (or all) notes.
    pub fn humanize_notes_selected(
        &mut self,
        clip_id: ClipId,
        selected: Option<&BTreeSet<NoteId>>,
        seed: u64,
        timing_jitter_ticks: i64,
        velocity_jitter: u8,
    ) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let Some(clip) = self.project.note_clip(clip_id) else {
            return Applied::failed(&Error::MissingNoteClip(clip_id));
        };
        let targets = target_notes(clip.notes(), selected);
        let timing_bound = timing_jitter_ticks.saturating_abs();
        if targets.is_empty() || (timing_bound == 0 && velocity_jitter == 0) {
            return Applied::default();
        }

        let mut rng = SplitMix64::new(seed);
        let clip_len = clip.length.0.max(1);
        let clip_max_start = clip_len.saturating_sub(1);
        let mut edited = Vec::with_capacity(targets.len());
        let mut changed = false;

        for mut note in targets {
            let dt = rng.signed_range(timing_bound);
            let dv = rng.signed_range(i64::from(velocity_jitter));
            let next_start = note.start.0.saturating_add(dt).clamp(0, clip_max_start);
            let max_len = (clip_len - next_start)
                .max(1)
                .min(MAX_TIME.saturating_sub(next_start));
            let next_length = note.length.0.clamp(1, max_len);
            let next_vel =
                (i64::from(note.velocity) + dv).clamp(1, i64::from(MAX_NOTE_VELOCITY)) as u8;
            if next_start != note.start.0
                || next_length != note.length.0
                || next_vel != note.velocity
            {
                note.start = Tick(next_start);
                note.length = Tick(next_length);
                note.velocity = next_vel;
                changed = true;
            }
            edited.push(note);
        }
        if !changed {
            return Applied::default();
        }
        self.commit(Command::Batch(vec![Command::EditNotes {
            clip: clip_id,
            notes: edited,
        }]))
    }

    /// Transposes all notes by `semitone_shift` and locks pitches to `(root_pitch_class, scale)`.
    pub fn scale_lock_and_transpose(
        &mut self,
        clip_id: ClipId,
        root_pitch_class: u8,
        scale: ScaleKind,
        semitone_shift: i8,
    ) -> Applied {
        self.scale_lock_and_transpose_selected(
            clip_id,
            None,
            root_pitch_class,
            scale,
            semitone_shift,
        )
    }

    /// Transposes and scale-locks selected (or all) notes in `clip_id`.
    pub fn scale_lock_and_transpose_selected(
        &mut self,
        clip_id: ClipId,
        selected: Option<&BTreeSet<NoteId>>,
        root_pitch_class: u8,
        scale: ScaleKind,
        semitone_shift: i8,
    ) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let Some(clip) = self.project.note_clip(clip_id) else {
            return Applied::failed(&Error::MissingNoteClip(clip_id));
        };
        let targets = target_notes(clip.notes(), selected);
        if targets.is_empty() {
            return Applied::default();
        }
        let mut edited = Vec::with_capacity(targets.len());
        let mut changed = false;
        for mut note in targets {
            let shifted = (i16::from(note.key) + i16::from(semitone_shift))
                .clamp(0, i16::from(MAX_NOTE_KEY)) as u8;
            let locked = snap_key_to_scale(shifted, root_pitch_class, scale);
            if locked != note.key {
                note.key = locked;
                changed = true;
            }
            edited.push(note);
        }
        if !changed {
            return Applied::default();
        }
        self.commit(Command::Batch(vec![Command::EditNotes {
            clip: clip_id,
            notes: edited,
        }]))
    }

    /// Extends (or trims) each note to the next distinct note start minus `gap_ticks` with zero overlap.
    pub fn legato_notes(&mut self, clip_id: ClipId, gap_ticks: i64) -> Applied {
        self.legato_notes_selected(clip_id, None, gap_ticks)
    }

    /// Applies zero-overlap legato to selected (or all) notes in `clip_id`.
    pub fn legato_notes_selected(
        &mut self,
        clip_id: ClipId,
        selected: Option<&BTreeSet<NoteId>>,
        gap_ticks: i64,
    ) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let Some(clip) = self.project.note_clip(clip_id) else {
            return Applied::failed(&Error::MissingNoteClip(clip_id));
        };
        let targets = target_notes(clip.notes(), selected);
        if targets.len() < 2 {
            return Applied::default();
        }
        let gap = gap_ticks.max(0);
        let starts: Vec<i64> = targets.iter().map(|note| note.start.0).collect();

        let mut edited = Vec::with_capacity(targets.len());
        let mut changed = false;
        for mut note in targets {
            let next_pos = starts.partition_point(|&s| s <= note.start.0);
            if let Some(&next_start) = starts.get(next_pos) {
                let span = next_start - note.start.0;
                let max_non_overlapping = span.min(MAX_TIME.saturating_sub(note.start.0));
                let next_len = span
                    .saturating_sub(gap)
                    .clamp(1, max_non_overlapping.max(1));
                if next_len != note.length.0 {
                    note.length = Tick(next_len);
                    changed = true;
                }
            }
            edited.push(note);
        }
        if !changed {
            return Applied::default();
        }
        self.commit(Command::Batch(vec![Command::EditNotes {
            clip: clip_id,
            notes: edited,
        }]))
    }

    /// Applies a smooth linear or curved velocity ramp across all notes using `eval_curve_progress`.
    pub fn velocity_ramp(
        &mut self,
        clip_id: ClipId,
        start_vel: u8,
        end_vel: u8,
        curve_tension: f32,
    ) -> Applied {
        self.velocity_ramp_selected(clip_id, None, start_vel, end_vel, curve_tension)
    }

    /// Applies a smooth velocity ramp across selected (or all) notes in `clip_id`.
    pub fn velocity_ramp_selected(
        &mut self,
        clip_id: ClipId,
        selected: Option<&BTreeSet<NoteId>>,
        start_vel: u8,
        end_vel: u8,
        curve_tension: f32,
    ) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let Some(clip) = self.project.note_clip(clip_id) else {
            return Applied::failed(&Error::MissingNoteClip(clip_id));
        };
        let targets = target_notes(clip.notes(), selected);
        if targets.is_empty() {
            return Applied::default();
        }
        let v0 = f64::from(start_vel.min(MAX_NOTE_VELOCITY));
        let v1 = f64::from(end_vel.min(MAX_NOTE_VELOCITY));
        let curve = SegmentCurve::Curve {
            tension: curve_tension,
        };
        let first_start = targets[0].start.0;
        let last_start = targets[targets.len() - 1].start.0;
        let time_span = last_start - first_start;
        let count = targets.len();

        let mut edited = Vec::with_capacity(count);
        let mut changed = false;
        for (idx, mut note) in targets.into_iter().enumerate() {
            let t = if count == 1 {
                0.0
            } else if time_span > 0 {
                (note.start.0 - first_start) as f64 / time_span as f64
            } else {
                idx as f64 / (count - 1) as f64
            };
            let u = eval_curve_progress(t, curve);
            let next_vel = (v0 + (v1 - v0) * u)
                .round()
                .clamp(0.0, f64::from(MAX_NOTE_VELOCITY)) as u8;
            if next_vel != note.velocity {
                note.velocity = next_vel;
                changed = true;
            }
            edited.push(note);
        }
        if !changed {
            return Applied::default();
        }
        self.commit(Command::Batch(vec![Command::EditNotes {
            clip: clip_id,
            notes: edited,
        }]))
    }

    /// Arpeggiates all notes in `clip_id` across `octaves` with `step_ticks` and `pattern`.
    pub fn arpeggiate_notes(
        &mut self,
        clip_id: ClipId,
        step_ticks: i64,
        pattern: ArpPattern,
        octaves: u8,
    ) -> Applied {
        self.arpeggiate_notes_selected(clip_id, None, step_ticks, pattern, octaves)
    }

    /// Arpeggiates selected (or all) notes in `clip_id` as one atomic undoable batch.
    pub fn arpeggiate_notes_selected(
        &mut self,
        clip_id: ClipId,
        selected: Option<&BTreeSet<NoteId>>,
        step_ticks: i64,
        pattern: ArpPattern,
        octaves: u8,
    ) -> Applied {
        if !self.is_open() {
            return refused();
        }
        if step_ticks <= 0 {
            return Applied::failed(&"arpeggiator step must be positive");
        }
        if octaves == 0 {
            return Applied::failed(&"arpeggiator octaves must be at least 1");
        }
        let Some(clip) = self.project.note_clip(clip_id) else {
            return Applied::failed(&Error::MissingNoteClip(clip_id));
        };
        let targets = target_notes(clip.notes(), selected);
        if targets.is_empty() {
            return Applied::default();
        }
        let generated = arpeggiate_group_notes(&targets, step_ticks, pattern, octaves);
        if generated.is_empty() {
            return Applied::default();
        }
        let commands = match selected {
            None => vec![Command::SetNotes {
                clip: clip_id,
                notes: generated,
            }],
            Some(_) => vec![
                Command::RemoveNotes {
                    clip: clip_id,
                    ids: targets.iter().map(|note| note.id).collect(),
                },
                Command::AddNotes {
                    clip: clip_id,
                    notes: generated,
                },
            ],
        };
        self.commit(Command::Batch(commands))
    }

    /// Detects multiband transients on `audio_clip_id` and creates an aligned MIDI clip on
    /// `target_track_id` in one atomic undoable `Command::Batch`.
    pub fn slice_transients_to_notes(
        &mut self,
        audio_clip_id: ClipId,
        target_track_id: TrackId,
        base_pitch: u8,
        threshold: f32,
    ) -> Applied {
        if !self.is_open() {
            return refused();
        }
        if !self.has_track(target_track_id) {
            return Applied::failed(&Error::MissingTrack(target_track_id));
        }
        let Some(&audio_clip) = self.project.audio_clip(audio_clip_id) else {
            return Applied::failed(&Error::MissingClip(audio_clip_id));
        };
        let Some(asset) = self.project.assets().get(&audio_clip.asset).cloned() else {
            return Applied::failed(&Error::MissingAsset(audio_clip.asset));
        };
        let Some(folder) = self.folder().map(std::path::Path::to_path_buf) else {
            return Applied::failed(&"project has no folder to read audio assets");
        };

        let mut store = AssetStore::new(folder, DEFAULT_BUDGET_BYTES);
        let full_pcm = match store.ensure(&asset, asset.sample_rate) {
            Ok(pcm) => pcm,
            Err(failure) => return Applied::failed(&failure),
        };
        let Some(clip_pcm) = slice_pcm_range(
            &full_pcm,
            audio_clip.source_offset,
            audio_clip.source_frames,
        ) else {
            return Applied::failed(&"audio clip has no readable PCM frames");
        };

        let clip_length = if let Some(stretch) = audio_clip.stretch_length {
            stretch
        } else if let Some(end) = self.project.clip_end(audio_clip_id) {
            Tick((end.0 - audio_clip.start.0).max(1))
        } else {
            let Ok(rate_map) = self.project.tempo_map().at_rate(asset.sample_rate) else {
                return Applied::failed(&"invalid audio asset sample rate");
            };
            let start_frame = rate_map.frame_at(audio_clip.start);
            let end_tick =
                rate_map.ceil_tick_at(start_frame.saturating_add(audio_clip.source_frames));
            Tick((end_tick.0 - audio_clip.start.0).max(1))
        };

        let notes = transient_markers_to_notes(
            &clip_pcm,
            self.project.tempo_map(),
            TransientSliceSpec {
                sample_rate: asset.sample_rate,
                clip_start: audio_clip.start,
                clip_length,
                stretch_length: audio_clip.stretch_length,
                base_pitch,
                threshold,
            },
        );
        if notes.is_empty() {
            return Applied {
                message: Some("no transients detected above threshold".to_owned()),
                ..Applied::default()
            };
        }

        let new_clip_id = ClipId(self.project.next_id());
        self.commit(Command::Batch(vec![
            Command::AddNoteClip {
                track: target_track_id,
                start: audio_clip.start,
                length: clip_length,
            },
            Command::AddNotes {
                clip: new_clip_id,
                notes,
            },
        ]))
    }

    pub fn detect_clip_chords(&self, clip_id: ClipId) -> Vec<DetectedChord> {
        if !self.is_open() {
            return Vec::new();
        }
        let Some(clip) = self.project.note_clip(clip_id) else {
            return Vec::new();
        };
        let notes = clip.notes();
        if notes.is_empty() {
            return Vec::new();
        }

        const ONSET_WINDOW: i64 = 30;
        let mut sorted_starts: Vec<i64> = notes.iter().map(|n| n.start.0).collect();
        sorted_starts.sort_unstable();
        let mut slices: Vec<i64> = Vec::new();
        for s in sorted_starts {
            if let Some(&last) = slices.last() {
                if s - last <= ONSET_WINDOW {
                    continue;
                }
            }
            slices.push(s);
        }

        let mut raw: Vec<DetectedChord> = Vec::new();
        for (idx, &t_start) in slices.iter().enumerate() {
            let t_next = slices.get(idx + 1).copied().unwrap_or(clip.length.0);
            let mut active: Vec<&Note> = notes
                .iter()
                .filter(|n| {
                    let n_end = n.start.0.saturating_add(n.length.0);
                    n.start.0 <= t_start + ONSET_WINDOW && n_end > t_start
                })
                .collect();
            if active.len() < 2 {
                continue;
            }
            active.sort_by_key(|n| n.key);
            let bass_pc = active[0].key % 12;
            let mut pcs = [false; 12];
            for n in &active {
                pcs[usize::from(n.key % 12)] = true;
            }
            let pc_count = pcs.iter().filter(|&&b| b).count();
            if pc_count < 2 {
                continue;
            }
            if let Some(label) = identify_chord(&pcs, bass_pc) {
                let end_tick = t_next.max(t_start + 1).min(clip.length.0);
                if let Some(prev) = raw.last_mut() {
                    if prev.label == label && prev.end_tick.0 >= t_start {
                        prev.end_tick = Tick(end_tick.max(prev.end_tick.0));
                        continue;
                    }
                }
                raw.push(DetectedChord {
                    start_tick: Tick(t_start),
                    end_tick: Tick(end_tick),
                    label,
                });
            }
        }
        raw
    }

    pub fn detect_clip_key_signature(&self, clip_id: ClipId) -> Option<KeySignatureSpec> {
        if !self.is_open() {
            return None;
        }
        let clip = self.project.note_clip(clip_id)?;
        let notes = clip.notes();
        if notes.is_empty() {
            return None;
        }
        let mut weights = [0.0_f64; 12];
        for note in notes {
            let dur = (note.length.0.max(1)) as f64;
            let vel = f64::from(note.velocity.max(1)) / 127.0;
            weights[usize::from(note.key % 12)] += dur * vel;
        }
        let total: f64 = weights.iter().sum();
        if total <= 0.0 {
            return None;
        }

        const MAJOR_PROFILE: [f64; 12] = [
            6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88,
        ];
        const MINOR_PROFILE: [f64; 12] = [
            6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17,
        ];

        let mut best: Option<(f64, KeySignatureSpec)> = None;
        for root in 0_u8..12 {
            for (scale_code, profile) in [(0_u8, &MAJOR_PROFILE), (1_u8, &MINOR_PROFILE)] {
                let score = pearson_correlation(&weights, profile, usize::from(root));
                let candidate = KeySignatureSpec {
                    root_pitch_class: root,
                    scale_code,
                };
                if best.is_none_or(|(best_score, _)| score > best_score) {
                    best = Some((score, candidate));
                }
            }
        }
        best.map(|(_, spec)| spec)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetectedChord {
    pub start_tick: Tick,
    pub end_tick: Tick,
    pub label: String,
}

const NOTE_NAMES: [&str; 12] = [
    "C", "C#", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B",
];

fn identify_chord(pcs: &[bool; 12], bass_pc: u8) -> Option<String> {
    const TEMPLATES: [(&str, &[u8]); 12] = [
        ("", &[0, 4, 7]),
        ("m", &[0, 3, 7]),
        ("maj7", &[0, 4, 7, 11]),
        ("7", &[0, 4, 7, 10]),
        ("m7", &[0, 3, 7, 10]),
        ("dim", &[0, 3, 6]),
        ("aug", &[0, 4, 8]),
        ("sus4", &[0, 5, 7]),
        ("sus2", &[0, 2, 7]),
        ("m7b5", &[0, 3, 6, 10]),
        ("dim7", &[0, 3, 6, 9]),
        ("5", &[0, 7]),
    ];

    let total_pcs = pcs.iter().filter(|&&b| b).count() as i32;
    let mut best_score = i32::MIN;
    let mut best_label: Option<String> = None;

    for root in 0_u8..12 {
        if !pcs[usize::from(root)] {
            continue;
        }
        for &(suffix, intervals) in &TEMPLATES {
            let mut matched = 0_i32;
            let mut missing = 0_i32;
            for &iv in intervals {
                let pc = usize::from((root + iv) % 12);
                if pcs[pc] {
                    matched += 1;
                } else {
                    missing += 1;
                }
            }
            if matched < 2 || (intervals.len() >= 3 && matched < intervals.len() as i32) {
                continue;
            }
            let extra = total_pcs - matched;
            let bass_bonus = i32::from(root == bass_pc) * 2;
            let exact_bonus = i32::from(extra == 0 && missing == 0) * 4;
            let score = matched * 4 - extra * 3 - missing * 3 + bass_bonus + exact_bonus;
            if score > best_score {
                best_score = score;
                best_label = Some(format!("{}{}", NOTE_NAMES[usize::from(root)], suffix));
            }
        }
    }
    best_label
}

fn pearson_correlation(weights: &[f64; 12], profile: &[f64; 12], root: usize) -> f64 {
    let mean_w = weights.iter().sum::<f64>() / 12.0;
    let mean_p = profile.iter().sum::<f64>() / 12.0;
    let mut num = 0.0_f64;
    let mut den_w = 0.0_f64;
    let mut den_p = 0.0_f64;
    for i in 0..12 {
        let dw = weights[(root + i) % 12] - mean_w;
        let dp = profile[i] - mean_p;
        num += dw * dp;
        den_w += dw * dw;
        den_p += dp * dp;
    }
    let denom = (den_w * den_p).sqrt();
    if denom <= 1.0e-12 {
        0.0
    } else {
        num / denom
    }
}
