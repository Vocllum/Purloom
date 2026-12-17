use std::mem;
use std::num::NonZeroU64;
use std::sync::Arc;

use purloom_audio_io::Pcm;
use purloom_dsp::Ramp;
use rtrb::{Producer, PushError};

use super::{add_clip, add_warped_clip};
use crate::plan::{BusWarpClip, PlanBus, PlanClip, WarpVoice, MAX_OVERLAP, MIX_BLOCK_FRAMES};

pub(crate) struct Source {
    pub(crate) id: u64,
    pub(crate) placement: [u8; 32],
    pub(crate) muted: bool,
}

/// Source clock of a transformed take, independent of its audible slice and fade clock.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TakeRead {
    pub(crate) offset: u64,
    pub(crate) frames: NonZeroU64,
}

#[derive(Debug, Default)]
struct TakeRows {
    cuts: Vec<(u32, i64)>,
    pages: Vec<(u64, usize)>,
    reads: Vec<TakeRead>,
}

impl TakeRows {
    fn push(&mut self, index: u32, end: i64, read: Option<TakeRead>) {
        self.cuts.push((index, end));
        let Some(read) = read else {
            return;
        };
        let page = index as usize / 64;
        if page >= self.pages.len() {
            self.pages.resize(page + 1, (0, self.reads.len()));
        }
        self.pages[page].0 |= 1u64 << (index % 64);
        self.reads.push(read);
    }

    // RT: one mask and one rank lookup, even when unrelated comp cuts split the block.
    fn read(&self, index: u32) -> Option<TakeRead> {
        let &(mask, first) = self.pages.get(index as usize / 64)?;
        let bit = 1u64 << (index % 64);
        if mask & bit == 0 {
            return None;
        }
        let rank = (mask & (bit - 1)).count_ones() as usize;
        self.reads.get(first + rank).copied()
    }
}

#[derive(Debug, Default)]
pub(crate) struct ClipOrigins {
    ends: Vec<u32>,
    members: Vec<(i64, u64)>,
    takes: Option<Box<TakeRows>>,
}

impl ClipOrigins {
    pub(crate) fn len(&self) -> usize {
        self.ends.len()
    }

    pub(crate) fn row(&self, index: u32) -> &[(i64, u64)] {
        let index = index as usize;
        let Some(&end) = self.ends.get(index) else {
            return &[];
        };
        let start = if index == 0 {
            0
        } else {
            self.ends.get(index - 1).copied().unwrap_or_default()
        };
        self.members
            .get(start as usize..end as usize)
            .unwrap_or_default()
    }

    fn read(&self, index: u32) -> Option<TakeRead> {
        self.takes.as_deref()?.read(index)
    }

    pub(crate) fn release_end(&self, index: u32) -> i64 {
        let Some(rows) = &self.takes else {
            return i64::MAX;
        };
        rows.cuts
            .binary_search_by_key(&index, |&(row, _)| row)
            .ok()
            .and_then(|at| rows.cuts.get(at))
            .map_or(i64::MAX, |&(_, end)| end)
    }

    pub(crate) fn push_comp(
        &mut self,
        first: (i64, u64),
        release_end: i64,
        read: Option<TakeRead>,
    ) {
        let index = self.len() as u32;
        self.push(first, std::iter::empty());
        self.takes
            .get_or_insert_default()
            .push(index, release_end, read);
    }

    pub(crate) fn push(
        &mut self,
        first: (i64, u64),
        following: impl IntoIterator<Item = (i64, u64)>,
    ) {
        let mut tail = first;
        for next in following {
            if tail.0 != next.0 {
                self.members.push(tail);
            }
            tail = next;
        }
        self.members.push(tail);
        self.ends.push(self.members.len() as u32);
    }
}

#[derive(Clone, Copy)]
struct Gate {
    index: u32,
    id: u64,
    until: i64,
    level: Ramp,
}

impl Gate {
    fn retarget(&mut self, value: f32, at: i64, frames: u32) {
        let duration = (self.until - at).clamp(1, i64::from(frames)) as u32;
        self.level.set_target(value, duration);
    }

    fn finished(self, at: i64) -> bool {
        at >= self.until || self.level.value() == self.level.target()
    }
}

struct Release {
    gate: Gate,
    read: Option<TakeRead>,
    clip: PlanClip,
    warp: Option<Box<WarpVoice>>,
}

impl Release {
    fn empty(pcm: Arc<Pcm>) -> Self {
        Self {
            gate: Gate {
                index: 0,
                id: 0,
                until: 0,
                level: Ramp::new(0.0),
            },
            read: None,
            clip: PlanClip {
                pcm,
                start: 0,
                pcm_start: 0,
                frames: 0,
                fade_in: 0,
                fade_out: 0,
                gain: 0.0,
                fade_in_curve: 0.0,
                fade_out_curve: 0.0,
                reverse: false,
                loop_frames: None,
                pitch_semitones: 0.0,
            },
            warp: None,
        }
    }
}

#[derive(Default)]
pub(crate) struct ClipSwitches {
    sources: Box<[Source]>,
    rows: ClipOrigins,
    attacks: Vec<Gate>,
    releases: Box<[Release]>,
    count: usize,
    holds_releases: bool,
    has_muted: bool,
    next: Option<i64>,
}

impl ClipSwitches {
    pub(crate) fn new(sources: Box<[Source]>, rows: ClipOrigins, count: usize) -> Self {
        let has_muted = count != 0;
        let count = if rows.takes.is_none() {
            count
        } else {
            2 * MAX_OVERLAP
        };
        let releases = if count == 0 {
            Box::default()
        } else {
            // RT: swaps exchange storage, including the PCM handle, without a clone or a last drop.
            let empty = Arc::new(Pcm {
                channels: 1,
                frames: 0,
                samples: Box::default(),
            });
            (0..count)
                .map(|_| Release::empty(Arc::clone(&empty)))
                .collect()
        };
        Self {
            sources,
            has_muted,
            attacks: Vec::with_capacity(rows.len().min(MAX_OVERLAP)),
            rows,
            releases,
            ..Self::default()
        }
    }

    pub(crate) fn has_muted(&self) -> bool {
        self.has_muted
    }

    pub(crate) fn take_indices(&self) -> impl Iterator<Item = usize> + '_ {
        self.rows
            .takes
            .iter()
            .flat_map(|t| t.cuts.iter().map(|&(i, _)| i as usize))
    }

    pub(super) fn discontinuous(&self, at: i64) -> bool {
        self.next.is_some_and(|next| next != at)
    }

    pub(super) fn reset(&mut self) {
        self.next = None;
        self.attacks.clear();
        self.count = 0;
    }

    fn source(&self, id: u64) -> Option<&Source> {
        self.sources
            .binary_search_by_key(&id, |source| source.id)
            .ok()
            .map(|i| &self.sources[i])
    }

    fn matches(&self, previous: &Self, id: u64, now_muted: bool) -> Option<bool> {
        let this = self.source(id)?;
        let old = previous.source(id)?;
        (this.muted == now_muted && this.placement == old.placement).then_some(old.muted)
    }

    fn comp_transition(&self, other: &Self, active: &[u32], at: i64) -> (bool, i64) {
        if self.rows.takes.is_none() {
            return (false, i64::MAX);
        }
        let mut changed = false;
        let mut cut = i64::MAX;
        for &index in active {
            let end = self.rows.release_end(index);
            if end == i64::MAX {
                continue;
            }
            if end > at {
                cut = cut.min(end);
            }
            if let Some(&(_, id)) = self.rows.row(index).first() {
                changed |= self.matches(other, id, false) == Some(true);
            }
        }
        (changed, cut)
    }

    fn span(&self, index: u32, at: i64, end: i64) -> Option<Gate> {
        let row = self.rows.row(index);
        let next = row.partition_point(|(start, _)| *start <= at);
        let &(start, id) = row.get(next.checked_sub(1)?)?;
        let until = row.get(next).map_or(end, |&(frame, _)| frame.min(end));
        (start < at && at < until).then_some(Gate {
            index,
            id,
            until,
            level: Ramp::new(1.0),
        })
    }
}

fn voice(warps: &mut [BusWarpClip], index: u32) -> Option<&mut Option<Box<WarpVoice>>> {
    let i = warps
        .binary_search_by_key(&index, |slot| slot.clip_index)
        .ok()?;
    Some(&mut warps[i].voice)
}

fn preserve_voice(
    new: &mut Option<Box<WarpVoice>>,
    old: &mut Option<Box<WarpVoice>>,
    clip: &PlanClip,
    previous: &PlanClip,
    at: i64,
) {
    let (Some(a), Some(b)) = (new.as_deref(), old.as_deref()) else {
        return;
    };
    if b.last_timeline == Some(at)
        && clip.start == previous.start
        && Arc::ptr_eq(&a.player.source().pcm, &b.player.source().pcm)
        && a.key.compatible(&b.key)
    {
        mem::swap(new, old);
    }
}

pub(crate) fn adopt(new: &mut PlanBus, old: &mut PlanBus, at: i64, frames: u32) {
    if frames == 0 || old.switches.next != Some(at) || !new.launcher.is_arranger() {
        return;
    }
    let was = &mut old.switches;
    let now = &mut new.switches;
    now.next = Some(at);
    let previous = old.map.active_in(old.map.locate(at));
    let incoming = new.map.active_in(new.map.locate(at));
    // DSP: changing one take can also replace the adjacent take's entire fade envelope.
    let (off, left) = was.comp_transition(now, previous, at);
    let (on, right) = now.comp_transition(was, incoming, at);
    let comp_frames = (left.min(right) - at).clamp(1, i64::from(frames)) as u32;
    let transition = on || off;
    for &index in incoming {
        let clip = &new.clips[index as usize];
        let Some(mut gate) = now.span(index, at, clip.end()) else {
            continue;
        };
        let Some(was_muted) = now.matches(was, gate.id, false) else {
            continue;
        };
        let comp = transition && now.rows.release_end(index) != i64::MAX;
        if was_muted {
            let tail = was.releases[..was.count]
                .iter_mut()
                .find(|release| release.gate.id == gate.id);
            if let Some(tail) = tail {
                gate.level = tail.gate.level;
                if let Some(v) = voice(&mut new.warps, index) {
                    preserve_voice(v, &mut tail.warp, clip, &tail.clip, at);
                }
            } else {
                gate.level.jump(0.0);
            }
            gate.retarget(1.0, at, if comp { comp_frames } else { frames });
        } else if comp {
            gate.level.jump(0.0);
            gate.retarget(1.0, at, comp_frames);
        } else {
            if let Some(v) = voice(&mut new.warps, index) {
                for &prior in previous {
                    let prior_clip = &old.clips[prior as usize];
                    if was
                        .span(prior, at, prior_clip.end())
                        .is_some_and(|span| span.id == gate.id)
                    {
                        if let Some(old_voice) = voice(&mut old.warps, prior) {
                            preserve_voice(v, old_voice, clip, prior_clip, at);
                        }
                        break;
                    }
                }
            }
            let Some(attack) = was.attacks.iter().find(|attack| attack.id == gate.id) else {
                continue;
            };
            gate.level = attack.level;
        }
        if !gate.finished(at) && now.attacks.len() < now.attacks.capacity() {
            now.attacks.push(gate);
        }
    }

    if now.releases.is_empty() {
        return;
    }
    for &index in previous {
        let clip = &mut old.clips[index as usize];
        let Some(mut gate) = was.span(index, at, clip.end()) else {
            continue;
        };
        let cut = was.rows.release_end(index);
        let comp = transition && cut != i64::MAX;
        if now.matches(was, gate.id, true) != Some(false)
            && !(comp && now.matches(was, gate.id, false) == Some(false))
        {
            continue;
        }
        if cut > at || !comp {
            gate.until = gate.until.min(cut);
        }
        if gate.until <= at {
            continue;
        }
        let Some(slot) = now.releases.get_mut(now.count) else {
            break;
        };
        if let Some(attack) = was.attacks.iter().find(|attack| attack.index == index) {
            gate.level = attack.level;
        }
        gate.retarget(0.0, at, if comp { comp_frames } else { frames });
        slot.gate = gate;
        slot.read = was.rows.read(index);
        mem::swap(&mut slot.clip, clip);
        if let Some(player) = voice(&mut old.warps, index) {
            mem::swap(&mut slot.warp, player);
        }
        now.count += 1;
    }
    for index in 0..was.count {
        let id = was.releases[index].gate.id;
        if now.matches(was, id, true) != Some(true) && now.matches(was, id, false) != Some(false) {
            continue;
        }
        let Some(slot) = now.releases.get_mut(now.count) else {
            break;
        };
        mem::swap(slot, &mut was.releases[index]);
        now.count += 1;
    }
    now.holds_releases = now.count != 0;
    if new.warp_scratch_l.is_empty()
        && now.releases[..now.count]
            .iter()
            .any(|slot| slot.warp.is_some())
    {
        mem::swap(&mut new.warp_scratch_l, &mut old.warp_scratch_l);
        mem::swap(&mut new.warp_scratch_r, &mut old.warp_scratch_r);
    }
}

pub(crate) struct RetiredAudio {
    releases: Box<[Release]>,
    slot: Option<Box<crate::launcher::SlotAudio>>,
}

// RT: transfer a whole bus at once. If control is late, keep ownership and retry next callback.
pub(crate) fn retire_finished(bus: &mut PlanBus, queue: &mut Producer<RetiredAudio>) -> bool {
    let state = &mut bus.switches;
    if !state.holds_releases && bus.launcher.outgoing.is_none() {
        return false;
    }
    if state.count != 0 || bus.launcher.fading_out() {
        return true;
    }
    let sources = RetiredAudio {
        releases: mem::take(&mut state.releases),
        slot: bus.launcher.outgoing.take(),
    };
    if let Err(PushError::Full(sources)) = queue.push(sources) {
        state.releases = sources.releases;
        bus.launcher.outgoing = sources.slot;
        return true;
    }
    state.holds_releases = false;
    false
}

// RT: keep the ordinary mix path unchanged; only a switching source uses the bounded dry buffer.
#[inline(never)]
pub(super) fn mix_transition(
    (clip, read): (&PlanClip, Option<TakeRead>),
    mut warp: Option<&mut WarpVoice>,
    scratch: (&mut [f32], &mut [f32]),
    at: i64,
    left: &mut [f32],
    right: &mut [f32],
    ramp: &mut Ramp,
) {
    mix_ramped(at, left, right, ramp, |frame, l, r| {
        if let Some(player) = warp.as_deref_mut() {
            add_warped_clip(clip, player, scratch.0, scratch.1, frame, l, r);
        } else {
            add_clip(clip, read, frame, l, r);
        }
    });
}

pub(super) fn mix_ramped(
    at: i64,
    left: &mut [f32],
    right: &mut [f32],
    ramp: &mut Ramp,
    mut add: impl FnMut(i64, &mut [f32], &mut [f32]),
) {
    let mut l = [0.0; MIX_BLOCK_FRAMES];
    let mut r = [0.0; MIX_BLOCK_FRAMES];
    let mut done = 0;
    while done < left.len() {
        let n = (left.len() - done).min(MIX_BLOCK_FRAMES);
        let (sl, sr) = (&mut l[..n], &mut r[..n]);
        sl.fill(0.0);
        sr.fill(0.0);
        add(at + done as i64, sl, sr);
        for i in 0..n {
            let level = ramp.next_value();
            left[done + i] += sl[i] * level;
            right[done + i] += sr[i] * level;
        }
        done += n;
    }
}

pub(super) fn attack(bus: &mut PlanBus, index: u32, at: i64, left: &mut [f32], right: &mut [f32]) {
    let clip = &bus.clips[index as usize];
    let read = bus.switches.rows.read(index);
    let warp = voice(&mut bus.warps, index).and_then(Option::as_deref_mut);
    let opening = bus
        .switches
        .attacks
        .iter_mut()
        .find(|gate| gate.index == index && !gate.finished(at));
    if let Some(gate) = opening {
        mix_transition(
            (clip, read),
            warp,
            (&mut bus.warp_scratch_l, &mut bus.warp_scratch_r),
            at,
            left,
            right,
            &mut gate.level,
        );
    } else if let Some(player) = warp {
        add_warped_clip(
            clip,
            player,
            &mut bus.warp_scratch_l,
            &mut bus.warp_scratch_r,
            at,
            left,
            right,
        );
    } else {
        add_clip(clip, read, at, left, right);
    }
}

pub(super) fn finish(bus: &mut PlanBus, at: i64, left: &mut [f32], right: &mut [f32]) {
    let end = at + left.len() as i64;
    let state = &mut bus.switches;
    state.next = Some(end);
    state.attacks.retain(|gate| !gate.finished(end));
    let mut i = 0;
    while i < state.count {
        let release = &mut state.releases[i];
        let n = (release.gate.until - at).clamp(0, left.len() as i64) as usize;
        if n != 0 {
            mix_transition(
                (&release.clip, release.read),
                release.warp.as_deref_mut(),
                (&mut bus.warp_scratch_l, &mut bus.warp_scratch_r),
                at,
                &mut left[..n],
                &mut right[..n],
                &mut release.gate.level,
            );
        }
        if release.gate.finished(end) {
            state.count -= 1;
            state.releases.swap(i, state.count);
        } else {
            i += 1;
        }
    }
}

#[test]
fn take_clock_pages_skip_plain_rows_and_preserve_rank_across_long_gaps() {
    let mut rows = ClipOrigins::default();
    let transformed = |i| matches!(i, 0 | 15 | 63..=128 | 190 | 192 | 4095 | 4096);
    for i in 0..=4200u32 {
        let first = (i64::from(i), u64::from(i) + 1);
        if transformed(i) || i % 3 == 0 {
            let read = transformed(i).then(|| TakeRead {
                offset: u64::from(i) * 5,
                frames: NonZeroU64::new(32_000).unwrap(),
            });
            rows.push_comp(first, i64::from(i) + 2, read);
        } else {
            rows.push(first, std::iter::empty());
        }
    }
    for i in 0..=4200u32 {
        let offset = transformed(i).then_some(u64::from(i) * 5);
        assert_eq!(rows.read(i).map(|take| take.offset), offset, "row {i}");
        let end = if transformed(i) || i % 3 == 0 {
            i64::from(i) + 2
        } else {
            i64::MAX
        };
        assert_eq!(rows.release_end(i), end);
    }
    assert!(rows.read(u32::MAX).is_none());
}
