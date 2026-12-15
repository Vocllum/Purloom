use purloom_devices::{Domain, Event, EventKind, Slope};

use super::build::{
    GraphPlan, GraphStats, Node, TemporalBlockBuf, TemporalSampleBuf, TemporalTarget,
};
use super::run::push_sorted;
use super::STEAL_FADE_FRAMES;

pub(super) const ATTACK_LANES: usize = 3;
const MAX_NOTE_ON: u32 = 256;
const FADE: i64 = STEAL_FADE_FRAMES as i64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum State {
    Free,
    Held,
    Released,
    Stealing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct VoiceAt {
    pub region: u16,
    pub voice: u16,
}

// Audio thread: coalesce a full fade's expression stream in-place; never
// queue it on the outgoing voice or allocate storage per input event.
#[derive(Clone, Copy)]
pub(super) struct PendingNote {
    onset: Event,
    bend: Option<f32>,
    timbre: Option<f32>,
    pressure: Option<f32>,
}

impl PendingNote {
    fn new(onset: Event) -> Self {
        Self {
            onset,
            bend: None,
            timbre: None,
            pressure: None,
        }
    }

    fn remember(&mut self, event: Event) {
        match event.kind {
            EventKind::PitchBend => self.bend = Some(event.value),
            EventKind::Timbre => self.timbre = Some(event.value),
            EventKind::Pressure => self.pressure = Some(event.value),
            _ => {}
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct VoiceSlot {
    pub state: State,
    pub note: u64,
    pub key: u8,
    pub serial: u64,
    pub sustained: bool,
    pub fresh: bool,
    pub attack: Option<PendingNote>,
    pub pending: Option<PendingNote>,
    pub since: i64,
}

pub(super) struct Region {
    pub id: u64,
    pub kind: &'static str,
    pub version: u32,
    pub voices: Box<[VoiceSlot]>,
    pub members: Box<[u32]>,
    pub inputs: Box<[(u32, u16)]>,
    pub root: bool,
    pub note_keys: [u8; 2],
    pub pedal: bool,
    pub serial: u64,
    pub accepted: u32,
    pub busy: u32,
    pub fading: u32,
    pub fresh: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct AllocLink {
    pub src: u32,
    pub port: u16,
    pub region: u16,
}

impl Region {
    fn set_state(&mut self, voice: usize, state: State) {
        let Some(slot) = self.voices.get_mut(voice) else {
            return;
        };
        let was = std::mem::replace(&mut slot.state, state);
        let busy = |s: State| u32::from(s != State::Free);
        let fading = |s: State| u32::from(s == State::Stealing);
        self.busy = (self.busy + busy(state)).saturating_sub(busy(was));
        self.fading = (self.fading + fading(state)).saturating_sub(fading(was));
    }

    fn oldest(&self, state: State) -> Option<usize> {
        let all = self.voices.iter().enumerate();
        let of = all.filter(|(_, slot)| slot.state == state);
        of.min_by_key(|(_, slot)| slot.serial)
            .map(|(voice, _)| voice)
    }

    fn pick(&self) -> Option<(usize, bool)> {
        if let Some(free) = self.voices.iter().position(|s| s.state == State::Free) {
            return Some((free, false));
        }
        let victim = self
            .oldest(State::Released)
            .or_else(|| self.oldest(State::Held));
        victim.map(|voice| (voice, true))
    }

    fn holding(&self, note: u64) -> Option<usize> {
        self.voices.iter().position(|slot| match slot.state {
            State::Held => slot.note == note,
            State::Stealing => slot
                .pending
                .is_some_and(|pending| pending.onset.note == note),
            State::Free | State::Released => false,
        })
    }

    fn next_fade(&self) -> i64 {
        let ends = self.voices.iter().filter(|s| s.state == State::Stealing);
        let ends = ends.map(|slot| slot.since.saturating_add(FADE));
        ends.min().unwrap_or(i64::MAX)
    }
}

fn restart(
    node: &mut Node,
    temporal_blocks: &mut [TemporalBlockBuf],
    temporal_samples: &mut [TemporalSampleBuf],
) {
    if let Some(module) = node.module.as_mut() {
        module.reset();
    }
    let count = node.ports.len();
    for input in &mut node.inputs[..count] {
        input.queue.clear();
        input.due = 0;
        input.slope = Slope::default();
    }
    for out in &mut node.outputs[..count] {
        out.slope = Slope::default();
        out.last = 0.0;
        out.events.clear();
    }
    for &(_, target) in node.temporal_writes.iter() {
        match target {
            TemporalTarget::Block(idx) => {
                if let Some(buf) = temporal_blocks.get_mut(idx as usize) {
                    buf.reset();
                }
            }
            TemporalTarget::Sample(idx) => {
                if let Some(buf) = temporal_samples.get_mut(idx as usize) {
                    buf.reset();
                }
            }
        }
    }
}

pub(super) fn flatten_controls(node: &mut Node) {
    let controls = node.ports.iter().map(|info| info.domain == Domain::Control);
    for (out, control) in node.outputs.iter_mut().zip(controls) {
        if control {
            out.slope = Slope {
                from: out.last,
                to: out.last,
            };
        }
    }
}

struct Starts {
    notes: [u64; MAX_NOTE_ON as usize],
    len: usize,
}

impl Starts {
    fn new() -> Self {
        Self {
            notes: [0; MAX_NOTE_ON as usize],
            len: 0,
        }
    }

    fn add(&mut self, note: u64) {
        if let Some(cell) = self.notes.get_mut(self.len) {
            *cell = note;
            self.len += 1;
        }
    }

    fn has(&self, note: u64) -> bool {
        let seen = self.notes.get(..self.len);
        seen.is_some_and(|seen| seen.contains(&note))
    }
}

struct Ctx<'a> {
    region: &'a mut Region,
    nodes: &'a mut [Node],
    temporal_blocks: &'a mut [TemporalBlockBuf],
    temporal_samples: &'a mut [TemporalSampleBuf],
    stats: &'a mut GraphStats,
    now: i64,
}

impl Ctx<'_> {
    fn send(&mut self, voice: usize, event: Event) {
        let reserve = usize::from(event.kind == EventKind::NoteOff);
        for &(first, port) in self.region.inputs.iter() {
            let node = self.nodes.get_mut(first as usize + voice);
            let Some(input) = node.and_then(|node| node.inputs.get_mut(usize::from(port))) else {
                continue;
            };
            if !push_sorted(&mut input.queue, event, input.limit + reserve) {
                self.stats.dropped_events += 1;
            }
        }
    }

    fn begin(&mut self, voice: usize, event: Event, sustained: bool) {
        let Some(slot) = self.region.voices.get_mut(voice) else {
            return;
        };
        slot.note = event.note;
        slot.key = event.key;
        slot.sustained = sustained;
        slot.attack = slot.pending.take();
        slot.since = self.now;
        let newly = !std::mem::replace(&mut slot.fresh, true);
        self.region.fresh += u32::from(newly);
        self.region.set_state(voice, State::Held);
        for &first in self.region.members.iter() {
            if let Some(node) = self.nodes.get_mut(first as usize + voice) {
                restart(node, self.temporal_blocks, self.temporal_samples);
            }
        }
        self.send(voice, event);
    }

    fn take_serial(&mut self) -> u64 {
        let serial = self.region.serial;
        self.region.serial = serial.wrapping_add(1);
        serial
    }

    fn note_on(&mut self, event: Event) {
        if self.region.accepted >= MAX_NOTE_ON {
            self.stats.dropped_events += 1;
            return;
        }
        self.region.accepted += 1;
        if self.region.holding(event.note).is_some() {
            return;
        }
        let serial = self.take_serial();
        match self.region.pick() {
            Some((voice, false)) => {
                if let Some(slot) = self.region.voices.get_mut(voice) {
                    slot.serial = serial;
                }
                self.begin(voice, event, false);
            }
            Some((voice, true)) => self.steal(voice, event, serial),
            None => self.replace(event, serial),
        }
    }

    fn steal(&mut self, voice: usize, event: Event, serial: u64) {
        let now = self.now;
        if let Some(slot) = self.region.voices.get_mut(voice) {
            slot.pending = Some(PendingNote::new(event));
            slot.serial = serial;
            slot.sustained = false;
            slot.since = now;
        }
        self.region.set_state(voice, State::Stealing);
        self.stats.steals += 1;
    }

    fn replace(&mut self, event: Event, serial: u64) {
        let Some(voice) = self.region.oldest(State::Stealing) else {
            return;
        };
        if let Some(slot) = self.region.voices.get_mut(voice) {
            let replaced = slot.pending.replace(PendingNote::new(event)).is_some();
            slot.serial = serial;
            slot.sustained = false;
            self.stats.dropped_events += u64::from(replaced);
        }
    }

    fn release(&mut self, voice: usize, release_velocity: f32) {
        let now = self.now;
        let Some(slot) = self.region.voices.get_mut(voice) else {
            return;
        };
        slot.sustained = false;
        slot.since = now;
        let off = Event {
            frame: now,
            kind: EventKind::NoteOff,
            note: slot.note,
            key: slot.key,
            value: release_velocity,
        };
        self.region.set_state(voice, State::Released);
        self.send(voice, off);
    }

    fn note_off(&mut self, event: Event) {
        let Some(voice) = self.region.holding(event.note) else {
            return;
        };
        let pedal = self.region.pedal;
        let Some(slot) = self.region.voices.get_mut(voice) else {
            return;
        };
        if pedal {
            slot.sustained = true;
        } else if slot.state == State::Stealing {
            slot.pending = None;
        } else {
            self.release(voice, event.value);
        }
    }

    fn sustain(&mut self, event: Event) {
        self.region.pedal = event.value >= 0.5;
        if self.region.pedal {
            return;
        }
        for voice in 0..self.region.voices.len() {
            let Some(slot) = self.region.voices.get(voice).copied() else {
                break;
            };
            if !slot.sustained {
                continue;
            }
            if slot.state == State::Stealing {
                self.cancel(voice);
            } else {
                self.release(voice, 0.0);
            }
        }
    }

    fn all_notes_off(&mut self) {
        for voice in 0..self.region.voices.len() {
            match self.region.voices.get(voice).map(|slot| slot.state) {
                Some(State::Held) => self.release(voice, 0.0),
                Some(State::Stealing) => self.cancel(voice),
                _ => {}
            }
        }
    }

    fn cancel(&mut self, voice: usize) {
        if let Some(slot) = self.region.voices.get_mut(voice) {
            slot.pending = None;
            slot.sustained = false;
        }
    }

    fn all_sound_off(&mut self) {
        let now = self.now;
        for voice in 0..self.region.voices.len() {
            let Some(slot) = self.region.voices.get_mut(voice) else {
                break;
            };
            slot.pending = None;
            slot.sustained = false;
            if matches!(slot.state, State::Held | State::Released) {
                slot.since = now;
                self.region.set_state(voice, State::Stealing);
            }
        }
    }

    fn trigger(&mut self, event: Event) {
        for voice in 0..self.region.voices.len() {
            let state = self.region.voices.get(voice).map(|slot| slot.state);
            if matches!(state, Some(State::Held | State::Released)) {
                self.send(voice, event);
            }
        }
    }

    fn group(&mut self, group: &[Event]) {
        let [low, high] = self.region.note_keys;
        let accepts = |key| (low..=high).contains(&key);
        let mut starts = Starts::new();
        for event in group {
            match event.kind {
                EventKind::NoteOn if accepts(event.key) => starts.add(event.note),
                EventKind::NoteOn => {}
                EventKind::NoteOff if starts.has(event.note) => {}
                EventKind::NoteOff => self.note_off(*event),
                EventKind::Sustain => self.sustain(*event),
                EventKind::AllNotesOff => self.all_notes_off(),
                EventKind::AllSoundOff => self.all_sound_off(),
                EventKind::Trigger => self.trigger(*event),
                EventKind::PitchBend | EventKind::Timbre | EventKind::Pressure => {}
            }
        }
        let mut starts = Starts::new();
        for event in group {
            match event.kind {
                EventKind::NoteOn if accepts(event.key) => {
                    starts.add(event.note);
                    self.note_on(*event);
                }
                EventKind::NoteOff if starts.has(event.note) => self.note_off(*event),
                _ => {}
            }
        }
        for event in group {
            if matches!(
                event.kind,
                EventKind::PitchBend | EventKind::Timbre | EventKind::Pressure
            ) {
                if let Some(voice) = self.region.holding(event.note) {
                    let slot = &mut self.region.voices[voice];
                    if slot.state == State::Held {
                        if let Some(attack) = slot.attack.as_mut() {
                            attack.remember(*event);
                        } else {
                            self.send(voice, *event);
                        }
                    } else if let Some(pending) = slot.pending.as_mut() {
                        pending.remember(*event);
                    }
                }
            }
        }
    }

    fn apply(&mut self, events: &[Event]) {
        let mut start = 0;
        while let Some(first) = events.get(start) {
            let rest = events.get(start..).unwrap_or_default();
            let end = start + rest.iter().take_while(|e| e.frame == first.frame).count();
            self.group(events.get(start..end).unwrap_or_default());
            start = end;
        }
    }

    fn fades(&mut self) {
        for voice in 0..self.region.voices.len() {
            let Some(slot) = self.region.voices.get(voice).copied() else {
                break;
            };
            if slot.state != State::Stealing || self.now < slot.since.saturating_add(FADE) {
                continue;
            }
            match slot.pending {
                Some(pending) => {
                    let onset = Event {
                        frame: self.now,
                        ..pending.onset
                    };
                    self.begin(voice, onset, slot.sustained);
                }
                None => self.region.set_state(voice, State::Free),
            }
        }
    }

    fn prime_attacks(&mut self) {
        // Audio thread: materialize the three initial values only after live
        // events have used their queue budget, never at the expense of a key
        // release or trigger. The plan preallocates this contiguous scratch.
        for (voice, slot) in self.region.voices.iter_mut().enumerate() {
            let Some(attack) = slot.attack.take() else {
                continue;
            };
            let values: [(_, _); ATTACK_LANES] = [
                (EventKind::PitchBend, attack.bend),
                (EventKind::Timbre, attack.timbre),
                (EventKind::Pressure, attack.pressure),
            ];
            for &(first, port) in self.region.inputs.iter() {
                let node = self.nodes.get_mut(first as usize + voice);
                let Some(input) = node.and_then(|node| node.inputs.get_mut(usize::from(port)))
                else {
                    continue;
                };
                let queue = &mut input.queue;
                let Some(on) = queue.iter().position(|event| {
                    event.kind == EventKind::NoteOn && event.note == attack.onset.note
                }) else {
                    continue;
                };
                for (kind, value) in values.into_iter().rev() {
                    if let Some(value) = value {
                        if queue.len() < queue.capacity() {
                            queue.insert(
                                on + 1,
                                Event {
                                    frame: self.now,
                                    kind,
                                    value,
                                    ..attack.onset
                                },
                            );
                        } else {
                            self.stats.dropped_events += 1;
                        }
                    }
                }
            }
        }
    }

    fn free_idle(&mut self) {
        for voice in 0..self.region.voices.len() {
            let Some(slot) = self.region.voices.get(voice) else {
                break;
            };
            if slot.state != State::Released {
                continue;
            }
            let elapsed = self.now.saturating_sub(slot.since).max(0) as u64;
            let modules = self.region.members.iter().filter_map(|&first| {
                let node = self.nodes.get(first as usize + voice)?;
                node.module.as_ref()
            });
            let (mut idle, mut tail) = (true, 0);
            for module in modules {
                idle &= !module.active();
                tail = tail.max(module.tail_frames());
            }
            if idle || elapsed >= tail {
                self.region.set_state(voice, State::Free);
            }
        }
    }

    fn release_all(&mut self) {
        self.region.pedal = false;
        self.all_notes_off();
    }
}

impl GraphPlan {
    fn ctx(&mut self, region: usize, now: i64) -> Option<Ctx<'_>> {
        let Self {
            regions,
            nodes,
            temporal_blocks,
            temporal_samples,
            stats,
            ..
        } = self;
        Some(Ctx {
            region: regions.get_mut(region)?,
            nodes,
            temporal_blocks,
            temporal_samples,
            stats,
            now,
        })
    }

    pub(super) fn begin_voices(&mut self) {
        for region in self.regions.iter_mut() {
            region.accepted = 0;
        }
    }

    pub(super) fn voices_free_idle(&mut self, now: i64) {
        for index in 0..self.regions.len() {
            if self
                .regions
                .get(index)
                .is_some_and(|region| region.busy > 0)
            {
                if let Some(mut ctx) = self.ctx(index, now) {
                    ctx.free_idle();
                }
            }
        }
    }

    pub(super) fn voices_fade(&mut self, now: i64) {
        for index in 0..self.regions.len() {
            if self
                .regions
                .get(index)
                .is_some_and(|region| region.fading > 0)
            {
                if let Some(mut ctx) = self.ctx(index, now) {
                    ctx.fades();
                }
            }
        }
    }

    pub(super) fn voices_release(&mut self, now: i64, restart: bool) {
        self.release_due = false;
        let shift = if restart {
            now.saturating_sub(self.cursor)
        } else {
            0
        };
        for region in self.regions.iter_mut() {
            let timed =
                |slot: &&mut VoiceSlot| matches!(slot.state, State::Released | State::Stealing);
            for slot in region.voices.iter_mut().filter(timed) {
                slot.since = slot.since.saturating_add(shift);
            }
        }
        for index in 0..self.regions.len() {
            if let Some(mut ctx) = self.ctx(index, now) {
                ctx.release_all();
            }
        }
    }

    pub(super) fn voices_host(&mut self, events: &[Event], now: i64) {
        for index in 0..self.regions.len() {
            if let Some(mut ctx) = self.ctx(index, now) {
                if ctx.region.root {
                    ctx.apply(events);
                }
                if ctx.region.fresh != 0 {
                    ctx.prime_attacks();
                }
            }
        }
    }

    pub(super) fn voices_routed(&mut self, now: i64) {
        for link in 0..self.alloc.len() {
            let Some(&AllocLink { src, port, region }) = self.alloc.get(link) else {
                continue;
            };
            let mut batch = std::mem::take(&mut self.batch);
            batch.clear();
            let out = self.nodes.get(src as usize);
            if let Some(out) = out.and_then(|node| node.outputs.get(usize::from(port))) {
                batch.extend_from_slice(out.events.as_slice());
            }
            for event in batch.iter_mut() {
                event.frame = event.frame.min(now);
            }
            if let Some(mut ctx) = self.ctx(usize::from(region), now) {
                ctx.apply(&batch);
            }
            self.batch = batch;
        }
    }

    // Real-time: audio thread. Walks the voice slots and the events queued on node ports once and allocates nothing.
    pub(crate) fn sounding_notes(&self) -> impl Iterator<Item = (u64, u8)> + '_ {
        let voices = self.regions.iter().flat_map(|region| region.voices.iter());
        let held = voices.filter_map(|slot| match slot.state {
            State::Held => Some((slot.note, slot.key)),
            State::Stealing => slot
                .pending
                .map(|pending| (pending.onset.note, pending.onset.key)),
            State::Free | State::Released => None,
        });
        let queued = self.nodes.iter().flat_map(|node| {
            let count = node.ports.len();
            let waiting = node.inputs[..count].iter().flat_map(|input| &input.queue);
            waiting.chain(
                node.outputs[..count]
                    .iter()
                    .flat_map(|out| out.events.as_slice()),
            )
        });
        let starts = queued.filter(|event| event.kind == EventKind::NoteOn);
        held.chain(starts.map(|event| (event.note, event.key)))
    }

    pub(super) fn voices_next_fade(&self) -> i64 {
        let ends = self.regions.iter().filter(|region| region.fading > 0);
        ends.map(Region::next_fade).min().unwrap_or(i64::MAX)
    }

    pub(super) fn voices_end_first_segment(&mut self) {
        for region in self.regions.iter_mut().filter(|region| region.fresh > 0) {
            region.voices.iter_mut().for_each(|slot| slot.fresh = false);
            region.fresh = 0;
        }
    }

    pub(super) fn voices_track(&mut self) {
        let busy: u32 = self.regions.iter().map(|region| region.busy).sum();
        self.stats.max_active_voices = self.stats.max_active_voices.max(busy);
    }

    pub(super) fn adopt_regions(&mut self, old: &GraphPlan) {
        let (mut old_i, mut new_i) = (0, 0);
        while old_i < old.region_order.len() && new_i < self.region_order.len() {
            let old_idx = old.region_order[old_i] as usize;
            let new_idx = self.region_order[new_i] as usize;
            let (Some(previous), Some(region)) =
                (old.regions.get(old_idx), self.regions.get_mut(new_idx))
            else {
                break;
            };
            match previous.id.cmp(&region.id) {
                std::cmp::Ordering::Less => old_i += 1,
                std::cmp::Ordering::Greater => new_i += 1,
                std::cmp::Ordering::Equal => {
                    if (region.kind, region.version) == (previous.kind, previous.version) {
                        for (to, from) in region.voices.iter_mut().zip(previous.voices.iter()) {
                            *to = VoiceSlot {
                                fresh: false,
                                ..*from
                            };
                        }
                        region.pedal = previous.pedal;
                        region.serial = previous.serial;
                        let count = |state: State| {
                            let live = region.voices.iter().filter(|slot| slot.state == state);
                            live.count() as u32
                        };
                        region.fading = count(State::Stealing);
                        region.busy = region.voices.len() as u32 - count(State::Free);
                    }
                    old_i += 1;
                    new_i += 1;
                }
            }
        }
    }
}

pub(super) fn slot_of(regions: &[Region], at: Option<VoiceAt>) -> Option<&VoiceSlot> {
    let at = at?;
    let region = regions.get(usize::from(at.region))?;
    region.voices.get(usize::from(at.voice))
}

pub(super) fn paused(regions: &[Region], at: Option<VoiceAt>) -> bool {
    slot_of(regions, at).is_some_and(|slot| slot.state == State::Free || slot.fresh)
}
