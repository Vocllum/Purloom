#[path = "../studio_table_route/note_edits.rs"]
mod note_edits;
use crate::playback_sim;
use crate::route_support;
use crate::table_support;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use playback_sim::sim::Sim;
use playback_sim::{Scene, SimPlayback, MS};
use purloom_app::studio::{Services, Studio};
use purloom_app::{LivePlayback, LiveStats, PlaybackPort, PlaybackState, PlaybackStatus};
use purloom_core::{ChangeSet, ClipId, Command, DeviceId, LoopRange, Project, Tick, TrackId};
use purloom_engine::ManualClock;
use route_support::{bits, equals, Dice, RATE};
use table_support::{note, offline_at, synth_track};

struct Port {
    live: Rc<RefCell<LivePlayback>>,
    seen: Rc<RefCell<Vec<ChangeSet>>>,
}

impl PlaybackPort for Port {
    fn play_from(&mut self, tick: Tick) {
        self.live.borrow_mut().play_from(tick);
    }

    fn stop(&mut self) -> Tick {
        self.live.borrow_mut().stop()
    }

    fn seek(&mut self, tick: Tick) {
        self.live.borrow_mut().seek(tick);
    }

    fn set_loop(&mut self, range: Option<LoopRange>) {
        self.live.borrow_mut().set_loop(range);
    }

    fn project_changed(&mut self, project: &Project, changes: &ChangeSet) {
        self.seen.borrow_mut().push(changes.clone());
        self.live.borrow_mut().project_changed(project, changes);
    }

    fn poll(&mut self) {
        self.live.borrow_mut().poll();
    }

    fn status(&mut self) -> PlaybackStatus {
        self.live.borrow_mut().status()
    }

    fn take_peaks(&mut self) -> [f32; 2] {
        self.live.borrow_mut().take_peaks()
    }
}

struct Synth {
    track: TrackId,
    suite: DeviceId,
    clip: ClipId,
}

struct Lab {
    studio: Studio,
    live: Rc<RefCell<LivePlayback>>,
    sim: Sim,
    clock: Arc<ManualClock>,
    seen: Rc<RefCell<Vec<ChangeSet>>>,
    scene: Scene,
    heard: Vec<u32>,
    synths: [Synth; 2],
    empty: TrackId,
}

impl Lab {
    fn new(name: &str) -> Self {
        let mut scene = Scene::new(name);
        let (a, b) = (
            synth_track(&mut scene, "A", 0.1, &[note(0, 100, 60)]),
            synth_track(&mut scene, "B", 0.1, &[note(40, 100, 64)]),
        );
        Self::from_scene(scene, [a, b])
    }

    fn from_scene(mut scene: Scene, synths: [(TrackId, DeviceId, ClipId); 2]) -> Self {
        let empty = TrackId(scene.project.next_id());
        scene.run(Command::AddTrack {
            name: "E".to_owned(),
        });
        let synths = synths.map(|(track, suite, clip)| Synth { track, suite, clip });
        let project = scene.project.snapshot();
        let folder = scene.dir.clone();
        let SimPlayback {
            live, clock, sim, ..
        } = SimPlayback::with(RATE, &project, &scene, |_| {});
        let live = Rc::new(RefCell::new(live));
        let seen = Rc::new(RefCell::new(Vec::new()));
        let mut studio =
            Studio::from_project(project, BTreeMap::new(), folder, Services::headless());
        let port = Port {
            live: Rc::clone(&live),
            seen: Rc::clone(&seen),
        };
        studio.attach_playback(Box::new(port));
        seen.borrow_mut().clear();
        let mut lab = Self {
            studio,
            live,
            sim,
            clock,
            seen,
            scene,
            heard: Vec::new(),
            synths,
            empty,
        };
        lab.until(|status| status.state == PlaybackState::Running && !status.compiling);
        lab
    }

    fn until(&mut self, done: impl Fn(&PlaybackStatus) -> bool) {
        for round in 0..2_000_000 {
            self.live.borrow_mut().poll();
            let status = self.live.borrow_mut().status();
            if done(&status) {
                return;
            }
            if round % 1_000 == 999 && self.sim.live_streams() > 0 {
                self.render(1);
            }
            std::thread::yield_now();
        }
        panic!("gave up waiting");
    }

    fn render(&mut self, frames: usize) {
        let out = self.sim.render(frames).expect("a stream is open");
        self.heard.extend(bits(&out));
    }

    fn settle(&mut self) {
        self.clock.advance(60 * MS);
        self.until(|status| !status.compiling);
        self.render(512);
        self.until(|status| !status.compiling);
    }

    fn stats(&self) -> LiveStats {
        self.live.borrow().stats()
    }

    fn model(&self) -> Vec<u32> {
        offline_at(self.studio.project(), &self.scene.dir, RATE)
    }

    fn frame(&self) -> usize {
        self.heard.len() / 2
    }
}

const WINDOW: i64 = 2_000;
const LAST: i64 = 3_000;

fn window_note(dice: &mut Dice) -> purloom_core::NewNote {
    note(
        WINDOW + dice.below(500) as i64,
        20 + dice.below(180) as i64,
        48 + dice.below(24) as u8,
    )
}

fn points(dice: &mut Dice, range: (f64, f64)) -> Vec<purloom_core::LanePoint> {
    let mut ticks: Vec<i64> = (0..2 + dice.below(3))
        .map(|_| dice.below(LAST as usize) as i64)
        .collect();
    ticks.sort_unstable();
    ticks.dedup();
    let value =
        |dice: &mut Dice| range.0 + (range.1 - range.0) * (dice.below(1_001) as f64 / 1_000.0);
    ticks
        .into_iter()
        .map(|tick| table_support::point(tick, value(dice)))
        .collect()
}

fn lane_target(lab: &Lab, dice: &mut Dice) -> (purloom_core::Target, (f64, f64)) {
    let synth = &lab.synths[dice.below(2)];
    let target = match dice.below(3) {
        0 => cutoff(synth.suite),
        1 => purloom_core::Target::Gain(synth.track),
        _ => purloom_core::Target::Pan(synth.track),
    };
    let range = range_of(&target);
    (target, range)
}

fn range_of(target: &purloom_core::Target) -> (f64, f64) {
    match target {
        purloom_core::Target::Param(_) => (0.0, 1.0),
        purloom_core::Target::Gain(_) => (0.0, 0.2),
        purloom_core::Target::Pan(_) => (-1.0, 1.0),
    }
}

fn cutoff(device: DeviceId) -> purloom_core::Target {
    purloom_core::Target::Param(purloom_core::Addr {
        device,
        key: route_support::key("cutoff"),
    })
}

fn window_notes(project: &Project, clip: ClipId) -> Vec<purloom_core::NoteId> {
    let rows = project.note_clip(clip).map_or(&[][..], |clip| clip.notes());
    rows.iter()
        .filter(|row| row.start.0 >= WINDOW)
        .map(|row| row.id)
        .collect()
}

fn random_edit(lab: &Lab, dice: &mut Dice) -> Option<Command> {
    let project = lab.studio.project();
    let synth = &lab.synths[dice.below(2)];
    let lanes: Vec<_> = project.lanes().keys().copied().collect();
    let lane = lanes.get(dice.below(lanes.len().max(1))).copied();
    let kept = window_notes(project, synth.clip);
    let victim = kept.get(dice.below(kept.len().max(1))).copied();
    let clip = synth.clip;
    let add = |dice: &mut Dice| Command::AddNotes {
        clip,
        notes: (0..1 + dice.below(3)).map(|_| window_note(dice)).collect(),
    };
    Some(match (dice.below(100), lane, victim) {
        (0..=19, ..) | (20..=44, _, None) => add(dice),
        (20..=34, _, Some(id)) => Command::RemoveNotes {
            clip,
            ids: vec![id],
        },
        (35..=44, _, Some(id)) => Command::Batch(vec![
            Command::RemoveNotes {
                clip,
                ids: vec![id],
            },
            Command::AddNotes {
                clip,
                notes: vec![window_note(dice)],
            },
        ]),
        (45..=54, ..) => {
            let (target, range) = lane_target(lab, dice);
            Command::AddLane {
                target,
                points: points(dice, range),
            }
        }
        (55..=59, Some(id), _) => Command::RemoveLane { id },
        (60..=64, Some(id), _) => {
            let (target, _) = lane_target(lab, dice);
            Command::RetargetLane { id, target }
        }
        (65..=74, Some(id), _) => {
            let lane = project.lane(id)?;
            let rows = lane.points();
            let from = dice.below(rows.len() + 1);
            let to = from + dice.below(rows.len() - from + 1);
            let low = from.checked_sub(1).map_or(0, |at| rows[at].tick.0 + 1);
            let high = rows.get(to).map_or(LAST, |next| next.tick.0 - 1);
            let range = range_of(&lane.target);
            let fresh = (low..=high).contains(&low) && dice.below(4) > 0;
            let tick = low + dice.below((high - low + 1).max(1) as usize) as i64;
            let value = range.0 + (range.1 - range.0) * dice.below(1_001) as f64 / 1_000.0;
            let insert = if fresh {
                vec![table_support::point(tick, value)]
            } else {
                Vec::new()
            };
            Command::EditLane {
                id,
                remove: from..to,
                insert,
            }
        }
        (75..=84, ..) => Command::SetDeviceParam {
            id: synth.suite,
            key: route_support::key("cutoff"),
            value: dice.below(1_001) as f64 / 1_000.0,
        },
        (95..=96, ..) => Command::AddTrack {
            name: format!("T{}", project.tracks().len()),
        },
        (85..=94, ..) => {
            let mix = project.tracks().iter().find(|t| t.id == lab.empty)?.mix;
            let (gain, pan) = (
                dice.below(101) as f32 / 100.0,
                dice.below(201) as f32 / 100.0 - 1.0,
            );
            let mix = purloom_core::TrackMix { gain, pan, ..mix };
            Command::SetTrackMix { id: lab.empty, mix }
        }
        (97..=99, ..) => {
            let mix = project.tracks().iter().find(|t| t.id == lab.empty)?.mix;
            let mix = purloom_core::TrackMix {
                mute: !mix.mute,
                ..mix
            };
            Command::SetTrackMix { id: lab.empty, mix }
        }
        _ => return None,
    })
}

fn clear_synth(lab: &mut Lab, index: usize, dice: &mut Dice) {
    let (track, suite) = (lab.synths[index].track, lab.synths[index].suite);
    let targets = [
        cutoff(suite),
        purloom_core::Target::Gain(track),
        purloom_core::Target::Pan(track),
    ];
    for target in &targets {
        let held = lab
            .studio
            .project()
            .lanes()
            .values()
            .any(|lane| lane.target == *target);
        if !held {
            let points = points(dice, range_of(target));
            let target = target.clone();
            lab.studio.commit(Command::AddLane { target, points });
        }
    }
    lab.settle();
    let mix = lab
        .studio
        .project()
        .tracks()
        .iter()
        .find(|t| t.id == track)
        .unwrap()
        .mix;
    let mix = purloom_core::TrackMix {
        gain: 0.17,
        pan: 0.3,
        ..mix
    };
    lab.studio.commit(Command::SetTrackMix { id: track, mix });
    let (key, value) = (route_support::key("cutoff"), 0.77);
    lab.studio.commit(Command::SetDeviceParam {
        id: suite,
        key,
        value,
    });
    lab.settle();
    let lanes: Vec<_> = lab
        .studio
        .project()
        .lanes()
        .iter()
        .filter(|(_, lane)| targets.contains(&lane.target))
        .map(|(id, _)| *id)
        .collect();
    for id in lanes {
        lab.studio.commit(Command::RemoveLane { id });
        lab.settle();
    }
}

fn covered(first: &Project, last: &Project, seen: &[ChangeSet], lab: &Lab) {
    let notes: std::collections::BTreeSet<_> =
        seen.iter().flat_map(|set| set.notes.iter()).collect();
    let lanes: std::collections::BTreeSet<_> =
        seen.iter().flat_map(|set| set.lanes.iter()).collect();
    let params: Vec<_> = seen
        .iter()
        .flat_map(|set| set.params.iter().map(|(target, _)| target))
        .collect();
    for id in first.note_clips().keys().chain(last.note_clips().keys()) {
        assert!(first.note_clip(*id) == last.note_clip(*id) || notes.contains(id));
    }
    for id in first.lanes().keys().chain(last.lanes().keys()) {
        assert!(first.lane(*id) == last.lane(*id) || lanes.contains(id));
    }
    assert!(seen.iter().any(|set| set.global) && first.tracks().len() < last.tracks().len());
    for synth in &lab.synths {
        let target = cutoff(synth.suite);
        let value = |project| purloom_app::stored_value(project, &target);
        let purloom_core::Target::Param(addr) = &target else {
            unreachable!()
        };
        let leaf = purloom_core::Target::Param(last.resolve(addr).unwrap());
        assert!(value(first) == value(last) || params.contains(&&leaf));
    }
    let mix = |project: &Project| {
        project
            .tracks()
            .iter()
            .find(|t| t.id == lab.empty)
            .unwrap()
            .mix
    };
    let (before, after) = (mix(first), mix(last));
    let (gain, pan) = (
        purloom_core::Target::Gain(lab.empty),
        purloom_core::Target::Pan(lab.empty),
    );
    assert!(before.gain == after.gain || params.contains(&&gain));
    assert!(before.pan == after.pan || params.contains(&&pan));
}

#[test]
fn a_seeded_stream_of_two_thousand_mixed_edits_ends_at_the_model() {
    let mut lab = Lab::new("studio-stream");
    let first = lab.studio.project().snapshot();
    let setup = lab.stats();
    lab.live.borrow_mut().play_from(Tick(0));
    lab.render(2_048);
    let (mut dice, mut now) = (Dice(0x57_2EA4), 0.0);
    for _ in 0..2_000 {
        if dice.below(100) < 12 {
            let undo = dice.below(2) == 0;
            let _ = if undo {
                lab.studio.undo()
            } else {
                lab.studio.redo()
            };
        } else if let Some(command) = random_edit(&lab, &mut dice) {
            lab.studio.commit(command);
        }
        match dice.below(10) {
            0..=2 => lab.clock.advance(dice.below(70) as u64 * MS),
            3..=5 => {
                lab.clock.advance(60 * MS);
                lab.until(|status| !status.compiling);
            }
            6 => {
                now += 0.1;
                lab.studio.poll(now);
            }
            7 | 8 => lab.render(1 + dice.below(8)),
            _ => {}
        }
    }
    lab.clock.advance(100 * MS);
    lab.settle();
    clear_synth(&mut lab, 0, &mut dice);
    let at = lab.frame();
    assert!(at < 45_000, "the playhead reached {at}");
    lab.render(70_000 - at);
    let seen: Vec<ChangeSet> = lab.seen.borrow().clone();
    covered(&first, lab.studio.project(), &seen, &lab);
    let stats = lab.stats();
    let entries = |pick: fn(&ChangeSet) -> usize| seen.iter().map(pick).sum::<usize>() as u64;
    let tabled = entries(|set| set.notes.len() + set.lanes.len());
    assert_eq!(stats.table_edits + stats.table_fallbacks, tabled);
    let param_entries = entries(|set| set.params.len());
    let routed = (stats.bank_writes - setup.bank_writes) + (stats.bus_targets - setup.bus_targets);
    assert_eq!(routed + (stats.escalated - setup.escalated), param_entries);
    assert!(stats.counters.event_swaps > 0 && stats.counters.lane_swaps > 0);
    assert!(!table_support::silent(&lab.heard, 50_000));
    equals(&lab.heard, &lab.model(), 45_000);
}

#[test]
fn a_stopped_studio_is_woken_while_a_table_waits_for_its_throttle_window_and_until_it_lands() {
    let mut lab = Lab::new("studio-wake");
    lab.clock.advance(60 * MS);
    let before = lab.stats();
    let clip = lab.synths[0].clip;
    for start in [2_000, 2_100] {
        let notes = vec![note(start, 100, 64)];
        assert!(lab.studio.commit(Command::AddNotes { clip, notes }).changed);
    }
    let polled = lab.studio.poll(1.0);
    assert!(polled.wants_frame && polled.wake_at.is_some());
    lab.clock.advance(60 * MS);
    let mut now = 1.0;
    for _ in 0..2_000_000 {
        match lab.studio.poll(now).wake_at {
            Some(at) => now = at,
            None => break,
        }
        std::thread::yield_now();
    }
    let after = lab.stats();
    assert_eq!(after.counters.event_swaps, before.counters.event_swaps + 2);
    assert_eq!(
        (after.requests, after.counters.swaps),
        (before.requests, before.counters.swaps)
    );
    assert!(!lab.studio.wants_frame());
}

#[test]
fn a_notes_edit_on_one_synth_swaps_only_the_event_table_of_that_track() {
    let mut lab = Lab::new("studio-one-table");
    lab.live.borrow_mut().play_from(Tick(0));
    lab.render(2_048);
    lab.clock.advance(60 * MS);
    let before = lab.stats();
    let clip = lab.synths[0].clip;
    let notes = vec![note(2_000, 100, 64)];
    lab.studio.commit(Command::AddNotes { clip, notes });
    lab.settle();
    let after = lab.stats();
    assert_eq!(after.counters.event_swaps, before.counters.event_swaps + 1);
    assert_eq!(after.counters.lane_swaps, before.counters.lane_swaps);
    assert_eq!(after.requests, before.requests);
    lab.render(70_000);
    equals(&lab.heard, &lab.model(), 45_000);
}
