mod common;
#[path = "common/gen.rs"]
mod gen;
#[path = "common/naive.rs"]
mod naive;
mod notes_common;
#[path = "common/open.rs"]
mod open;

use std::collections::{BTreeMap, BTreeSet};

use gen::{fixture, SplitMix64};
use naive::MAX_TIME;
use notes_common::*;
use open::open_from_string;
use purloom_core::*;

const SEEDS: [u64; 8] = [1, 2, 3, 0xC0FFEE, 0xDEADBEEF, 7_777, 31_337, 0x5EED];
const STEPS: usize = 2_000;
#[rustfmt::skip]
const REQUIRED: [&str; 15] = [
    "AddNoteClip", "MoveNoteClip", "ResizeNoteClip", "RemoveNoteClip", "AddNotes", "RemoveNotes", "SetNotes", "Batch",
    "empty set", "changed", "old", "rejected", "saved", "undone", "redone",
];

fn note_diff(before: &Project, after: &Project) -> BTreeSet<u64> {
    let (a, b) = (before.note_clips(), after.note_clips());
    let changed = a.iter().filter(|(id, clip)| b.get(id) != Some(clip));
    let added = b.keys().filter(|id| !a.contains_key(id));
    changed
        .map(|(id, _)| id.0)
        .chain(added.map(|id| id.0))
        .collect()
}

fn span(random: &mut SplitMix64, longest: usize) -> (i64, i64) {
    let normal = (
        120 * random.choose(40) as i64,
        1 + random.choose(longest) as i64,
    );
    let mut odd = |normal: i64, weird: [i64; 4]| match random.choose(30) {
        0 => weird[random.choose(4)],
        _ => normal,
    };
    let start = odd(normal.0, [-1, MAX_TIME, MAX_TIME - 5, i64::MAX]);
    (start, odd(normal.1, [0, -3, i64::MAX, MAX_TIME]))
}

fn new_notes(random: &mut SplitMix64, most: usize) -> Vec<Item> {
    let byte = |random: &mut SplitMix64| match random.choose(40) {
        0 => 128 + random.choose(128) as u8,
        _ => random.choose(128) as u8,
    };
    (0..random.choose(most + 1))
        .map(|_| {
            let (start, length) = span(random, 960);
            (start, length, byte(random), byte(random))
        })
        .collect()
}

fn note_command(project: &Project, random: &mut SplitMix64) -> Command {
    let clips: Vec<u64> = project.note_clips().keys().map(|id| id.0).collect();
    let tracks: Vec<u64> = project.tracks().iter().map(|track| track.id.0).collect();
    let mut pick = |items: &[u64], bogus: u64| match random.choose(15) {
        0 => bogus,
        _ if items.is_empty() => bogus,
        _ => items[random.choose(items.len())],
    };
    let (track, clip) = (pick(&tracks, 9_001), pick(&clips, 9_002));
    let (start, length) = span(random, 2_000);
    match random.choose(100) {
        0..=11 => clip_on(track, start, length),
        12..=19 => mv(clip, start),
        20..=25 => resize(clip, length),
        26..=29 => drop_clip(clip),
        30..=59 => add(clip, &new_notes(random, 6)),
        60..=74 => {
            let held = project
                .note_clip(ClipId(clip))
                .map(NoteClip::notes)
                .unwrap_or(&[]);
            let mut ids: Vec<u64> = held.iter().map(|note| note.id.0).collect();
            ids.retain(|_| random.choose(3) == 0);
            match (random.choose(15), ids.first().copied()) {
                (0, _) => ids.push(9_003),
                (1, Some(first)) => ids.push(first),
                _ => {}
            }
            remove(clip, &ids)
        }
        75..=84 => set(clip, &new_notes(random, 5)),
        _ => Command::Batch(vec![
            clip_on(track, 0, 4_000),
            add(project.next_id(), &new_notes(random, 4)),
        ]),
    }
}

struct Entry {
    notes: Vec<u64>,
    created: Option<Vec<u64>>,
    projects: [Project; 2],
}

struct Stream {
    project: Project,
    history: History,
    random: SplitMix64,
    stacks: [Vec<Entry>; 2],
    seen: BTreeMap<String, usize>,
}

impl Stream {
    fn new(seed: u64) -> Self {
        Self {
            project: fixture(3).0,
            history: History::with_limit(100_000),
            random: SplitMix64(seed),
            stacks: Default::default(),
            seen: BTreeMap::new(),
        }
    }

    fn bump(&mut self, what: impl Into<String>) {
        *self.seen.entry(what.into()).or_default() += 1;
    }

    fn step(&mut self, number: usize) {
        match self.random.choose(100) {
            0..=59 => self.apply_random(),
            60..=79 => self.replay(true),
            _ => self.replay(false),
        }
        validate_project(&self.project).unwrap();
        if number % 200 == 199 {
            let text = save_to_string(&self.project);
            let loaded = open_from_string(&text).unwrap();
            assert!(loaded == self.project && save_to_string(&loaded) == text);
            self.bump("saved");
        }
    }

    fn apply_random(&mut self) {
        let pure = self.random.choose(10) < 7;
        let command = if pure {
            note_command(&self.project, &mut self.random)
        } else {
            gen::random_command(&self.project, &mut self.random, 0)
        };
        let before = self.project.snapshot();
        let mut shadow = before.snapshot();
        let (mut touched, mut valid) = (BTreeSet::new(), true);
        let members = match &command {
            Command::Batch(members) => members.clone(),
            other => vec![other.clone()],
        };
        for member in members.into_iter().filter(|_| pure) {
            let prior = shadow.snapshot();
            valid &= shadow.apply(member).is_ok();
            touched.extend(note_diff(&prior, &shadow));
        }
        let name = format!("{command:?}");
        let name = name.split(['(', ' ']).next().unwrap_or_default().to_owned();
        let Ok(got) = self.history.do_changes(&mut self.project, command) else {
            assert!(!(pure && valid) && self.project == before);
            return self.bump("rejected");
        };
        let created: Vec<u64> = (before.next_id()..self.project.next_id()).collect();
        let touched: Vec<u64> = touched.into_iter().collect();
        if pure {
            assert!(valid && self.project == shadow, "{name}");
            assert_eq!(got, changes(&touched, &created));
            self.bump(if touched.is_empty() {
                "empty set"
            } else {
                "changed"
            });
            self.bump(name);
        } else {
            assert!(got.notes.is_empty());
            self.bump("old");
        }
        let after = self.project.snapshot();
        let entry = Entry {
            notes: touched,
            created: pure.then_some(created),
            projects: [before, after],
        };
        self.stacks[0].push(entry);
        self.stacks[1].clear();
    }

    fn replay(&mut self, undo: bool) {
        let got = match undo {
            true => self.history.undo_changes(&mut self.project),
            false => self.history.redo_changes(&mut self.project),
        };
        let Some(entry) = self.stacks[usize::from(!undo)].pop() else {
            return assert!(got.unwrap().is_none());
        };
        let got = got
            .unwrap()
            .expect("the history holds the step the stream recorded");
        match &entry.created {
            Some(created) => {
                let created: &[u64] = if undo { &[] } else { created };
                assert_eq!(got, changes(&entry.notes, created));
            }
            None => assert!(got.notes.is_empty()),
        }
        assert!(same_modulo_next_id(
            &self.project,
            &entry.projects[usize::from(!undo)]
        ));
        self.stacks[usize::from(undo)].push(entry);
        self.bump(if undo { "undone" } else { "redone" });
    }

    fn finish(&mut self) {
        while self.history.redo(&mut self.project).unwrap() {}
        let end = self.project.snapshot();
        while self.history.undo(&mut self.project).unwrap() {
            validate_project(&self.project).unwrap();
        }
        assert!(same_modulo_next_id(&self.project, &fixture(3).0));
        assert!(self.project.note_clips().is_empty());
        while self.history.redo(&mut self.project).unwrap() {}
        assert!(self.project == end);
    }
}

#[test]
fn seeded_command_streams_keep_the_project_valid_and_every_change_set_equal_to_the_diff() {
    let mut totals: BTreeMap<String, usize> = BTreeMap::new();
    for seed in SEEDS {
        let mut stream = Stream::new(seed);
        (0..STEPS).for_each(|number| stream.step(number));
        stream.finish();
        for (what, count) in stream.seen {
            *totals.entry(what).or_default() += count;
        }
    }
    for what in REQUIRED {
        assert!(totals.get(what) >= Some(&20), "{what}: {totals:?}");
    }
}
