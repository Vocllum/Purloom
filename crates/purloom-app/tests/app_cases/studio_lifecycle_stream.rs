use crate::studio_support;

use std::collections::BTreeSet;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};

use purloom_app::lifecycle::{Choice, Intent};
use purloom_app::studio::{Act, Input, Lifecycle, Question, Replacement};
use studio_support::*;

const SEEDS: [u64; 8] = [
    1,
    42,
    7_777,
    90_210,
    123_456,
    8_675_309,
    20_261_116,
    314_159_265,
];
const STEPS: usize = 20_000;

struct SplitMix64(u64);

impl SplitMix64 {
    fn word(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: usize) -> usize {
        (self.word() % bound as u64) as usize
    }

    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    New(u8),
    Open(u8),
    Close,
}

impl Kind {
    fn intent(self) -> Intent {
        match self {
            Kind::New(_) => Intent::New,
            Kind::Open(_) => Intent::Open,
            Kind::Close => Intent::Close,
        }
    }

    fn of(intent: Intent) -> Kind {
        match intent {
            Intent::New => Kind::New(0),
            Intent::Open => Kind::Open(0),
            Intent::Close => Kind::Close,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Ev {
    Request(Kind, bool),
    Save(bool),
    Import(usize, bool),
    Answer(Choice),
    Edited,
    Saved(u64, u64, bool),
    Opened(u64, bool),
    Imported(u64),
    Created(bool),
}

impl Ev {
    fn with_ok(self, ok: bool) -> Ev {
        match self {
            Ev::Saved(generation, edits, _) => Ev::Saved(generation, edits, ok),
            Ev::Opened(generation, _) => Ev::Opened(generation, ok),
            Ev::Created(_) => Ev::Created(ok),
            other => other,
        }
    }
}

fn dir(folder: u8) -> String {
    format!("d{folder}")
}

fn input(ev: Ev) -> Input {
    match ev {
        Ev::Request(Kind::New(folder), dirty) => new_in(&dir(folder), dirty),
        Ev::Request(Kind::Open(folder), dirty) => open_in(&dir(folder), dirty),
        Ev::Request(Kind::Close, dirty) => close(dirty),
        Ev::Save(dirty) => save_with(dirty),
        Ev::Import(count, dirty) => import_with(count, dirty),
        Ev::Answer(choice) => answer(choice),
        Ev::Edited => edited(),
        Ev::Saved(generation, edits, ok) => saved(generation, edits, ok),
        Ev::Opened(generation, ok) => opened(generation, "d0", ok),
        Ev::Imported(generation) => imported(generation, "d0", 2),
        Ev::Created(ok) => created(ok),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Job {
    Save(u64, u64, Option<Kind>),
    Open(u64),
    Create(u8),
    Import(u64),
}

impl Job {
    fn delivery(self, ok: bool) -> Ev {
        match self {
            Job::Save(generation, edits, _) => Ev::Saved(generation, edits, ok),
            Job::Open(generation) => Ev::Opened(generation, ok),
            Job::Create(_) => Ev::Created(ok),
            Job::Import(generation) => Ev::Imported(generation),
        }
    }

    fn answers(self, ev: Ev) -> bool {
        self.delivery(true) == ev.with_ok(true)
    }

    fn live(self, generation: u64) -> bool {
        match self {
            Job::Save(g, ..) | Job::Import(g) => g == generation,
            Job::Open(_) | Job::Create(_) => true,
        }
    }
}

fn saving(job: &Job) -> bool {
    matches!(job, Job::Save(..))
}

fn replacing(job: &Job) -> bool {
    matches!(job, Job::Open(_) | Job::Create(_))
}

type State = (bool, Option<Question>, u64, u64, bool);

fn state_of(l: &Lifecycle) -> State {
    (
        l.busy(),
        l.question(),
        l.generation().0,
        l.edits(),
        l.is_open(),
    )
}

#[derive(Default)]
struct Naive {
    open: bool,
    exited: bool,
    generation: u64,
    edits: u64,
    asking: Option<Kind>,
    jobs: Vec<Job>,
}

impl Naive {
    fn has(&self, wanted: fn(&Job) -> bool) -> bool {
        self.jobs.iter().any(wanted)
    }

    fn run(&mut self, kind: Kind) -> Vec<Act> {
        match kind {
            Kind::New(folder) => {
                self.jobs.push(Job::Create(folder));
                vec![create(&dir(folder))]
            }
            Kind::Open(folder) => {
                self.jobs.push(Job::Open(self.generation + 1));
                vec![submit_open(self.generation + 1, &dir(folder))]
            }
            Kind::Close => {
                let (generation, edits) = (self.generation, self.edits);
                *self = Naive {
                    exited: true,
                    generation,
                    edits,
                    ..Naive::default()
                };
                vec![Act::Exit]
            }
        }
    }

    fn replace(&mut self, generation: u64) {
        self.open = true;
        self.generation = generation;
        self.edits = 0;
        self.jobs.retain(replacing);
    }

    fn submit_save(&mut self, then: Option<Kind>) -> Vec<Act> {
        let (generation, edits) = (self.generation, self.edits);
        self.jobs.push(Job::Save(generation, edits, then));
        vec![submit_save(generation, edits, then.map(Kind::intent))]
    }

    fn step(&mut self, ev: Ev) -> Vec<Act> {
        if self.exited {
            return Vec::new();
        }
        match ev {
            Ev::Edited => {
                self.edits += 1;
                Vec::new()
            }
            Ev::Request(kind, dirty) => {
                if self.asking.is_some() || self.has(saving) || self.has(replacing) {
                    vec![notice(BUSY)]
                } else if self.open && dirty {
                    self.asking = Some(kind);
                    vec![ask(kind.intent())]
                } else {
                    self.run(kind)
                }
            }
            Ev::Save(_) if !self.open => vec![notice(NO_PROJECT)],
            Ev::Save(_) if self.has(saving) => vec![notice(SAVE_RUNNING)],
            Ev::Save(_) if self.asking.is_some() || self.has(replacing) => vec![notice(BUSY)],
            Ev::Save(_) => self.submit_save(None),
            Ev::Import(..) if !self.open => vec![notice(NO_PROJECT)],
            Ev::Import(0, _) => Vec::new(),
            Ev::Import(..) if self.has(replacing) => vec![notice(BUSY)],
            Ev::Import(count, _) => {
                self.jobs.push(Job::Import(self.generation));
                vec![submit_import(self.generation, count)]
            }
            Ev::Answer(choice) => match (self.asking.take(), choice) {
                (Some(kind), Choice::Discard) => self.run(kind),
                (Some(kind), Choice::Save) => self.submit_save(Some(kind)),
                _ => Vec::new(),
            },
            Ev::Saved(..) | Ev::Opened(..) | Ev::Created(_) | Ev::Imported(_) => {
                match self.jobs.iter().position(|job| job.answers(ev)) {
                    Some(at) => {
                        let job = self.jobs.remove(at);
                        self.finish(job, ev)
                    }
                    None => Vec::new(),
                }
            }
        }
    }

    fn finish(&mut self, job: Job, ev: Ev) -> Vec<Act> {
        match (job, ev) {
            (Job::Save(_, edits, then), Ev::Saved(_, _, ok)) => {
                let unchanged = ok && self.edits == edits;
                let mut acts = match (ok, unchanged) {
                    (_, true) => vec![Act::MarkSaved],
                    (false, _) => vec![notice(SAVE_FAILED)],
                    _ => Vec::new(),
                };
                match then {
                    Some(kind) if unchanged => acts.extend(self.run(kind)),
                    Some(_) if ok => acts.push(notice(CHANGED)),
                    _ => {}
                }
                acts
            }
            (Job::Open(generation), Ev::Opened(_, true)) => {
                self.replace(generation);
                vec![replace_opened("d0")]
            }
            (Job::Open(_), _) => vec![notice(OPEN_FAILED)],
            (Job::Create(folder), Ev::Created(true)) => {
                self.replace(self.generation + 1);
                vec![replace_created(&dir(folder))]
            }
            (Job::Create(_), _) => vec![notice(CREATE_FAILED)],
            (Job::Import(_), _) => vec![commit_import("d0", 2)],
            _ => Vec::new(),
        }
    }

    fn state(&self) -> State {
        let question = self.asking.map(|kind| Question::SaveChanges {
            then: kind.intent(),
        });
        let busy = !self.jobs.is_empty() || self.asking.is_some();
        (busy, question, self.generation, self.edits, self.open)
    }
}

struct Harness {
    real: Lifecycle,
    naive: Naive,
    flights: Vec<Job>,
    rng: SplitMix64,
    seen: BTreeSet<&'static str>,
    seed: u64,
    events: usize,
}

impl Harness {
    fn fresh(&mut self) {
        let open = self.rng.chance(50);
        self.real = if open {
            Lifecycle::with_project()
        } else {
            Lifecycle::new()
        };
        self.naive = Naive {
            open,
            ..Naive::default()
        };
        self.flights.clear();
    }

    fn stray(&mut self) -> Ev {
        let generation = self.rng.below(self.real.generation().0 as usize + 3) as u64;
        let edits = self.rng.below(self.real.edits() as usize + 2) as u64;
        let ok = self.rng.chance(50);
        match self.rng.below(4) {
            0 => Ev::Saved(generation, edits, ok),
            1 => Ev::Opened(generation, ok),
            2 => Ev::Imported(generation),
            _ => Ev::Created(ok),
        }
    }

    fn pick(&mut self) -> Ev {
        let roll = self.rng.below(100);
        if roll < 30 && !self.flights.is_empty() {
            let at = self.rng.below(self.flights.len());
            return self.flights[at].delivery(!self.rng.chance(20));
        }
        if roll < 36 {
            return self.stray();
        }
        let folder = self.rng.below(3) as u8;
        let dirty = self.rng.chance(60);
        let choices = [Choice::Save, Choice::Discard, Choice::Cancel];
        match self.rng.below(100) {
            0..=21 => Ev::Edited,
            22..=31 => Ev::Save(dirty),
            32..=41 => Ev::Import(self.rng.below(3), dirty),
            42..=49 => Ev::Request(Kind::New(folder), dirty),
            50..=59 => Ev::Request(Kind::Open(folder), dirty),
            60..=61 => Ev::Request(Kind::Close, dirty),
            _ if self.real.question().is_none() && !self.rng.chance(15) => Ev::Edited,
            _ => Ev::Answer(choices[self.rng.below(3)]),
        }
    }

    fn apply(&mut self, ev: Ev) {
        self.events += 1;
        if let Err(failure) = catch_unwind(AssertUnwindSafe(|| self.check(ev))) {
            eprintln!("seed {}, event {}: {ev:?}", self.seed, self.events);
            resume_unwind(failure);
        }
    }

    fn check(&mut self, ev: Ev) {
        let (generation, edits, open) = (
            self.real.generation().0,
            self.real.edits(),
            self.real.is_open(),
        );
        let question = self.real.question();
        let asked_for = self.flights.iter().any(|flight| flight.answers(ev));
        let replacing_before = self.flights.iter().any(replacing);
        let blocked = question.is_some()
            || self
                .flights
                .iter()
                .any(|job| job.live(generation) && !matches!(job, Job::Import(_)));
        let acts = self.real.step(input(ev));
        assert_eq!(acts, self.naive.step(ev), "{ev:?}");
        assert_eq!(state_of(&self.real), self.naive.state(), "{ev:?}");

        let replaced = acts
            .iter()
            .filter(|act| matches!(act, Act::Replace(_)))
            .count();
        let (now, edits_now) = (self.real.generation().0, self.real.edits());
        assert!(replaced <= 1, "{ev:?}");
        if replaced == 1 {
            assert!(now > generation && edits_now == 0, "{ev:?}");
        } else {
            assert!(now == generation && edits_now >= edits, "{ev:?}");
        }
        let old = match ev {
            Ev::Saved(g, ..) | Ev::Imported(g) => g < generation,
            Ev::Opened(g, _) => g <= generation,
            _ => false,
        };
        assert!(!old || acts.is_empty(), "{ev:?} {acts:?}");
        let exit_allowed = match ev {
            Ev::Request(Kind::Close, dirty) => {
                let asks = dirty && open;
                !blocked && !asks
            }
            Ev::Answer(Choice::Discard) => {
                question
                    == Some(Question::SaveChanges {
                        then: Intent::Close,
                    })
            }
            Ev::Saved(g, e, true) => {
                (g, e) == (generation, edits)
                    && self.flights.contains(&Job::Save(g, e, Some(Kind::Close)))
            }
            _ => false,
        };
        for act in &acts {
            match (act, ev) {
                (Act::MarkSaved, Ev::Saved(g, e, true)) => {
                    assert!(asked_for && (g, e) == (generation, edits), "{ev:?}");
                }
                (Act::CommitImport { .. }, Ev::Imported(g)) => {
                    assert!(asked_for && g == generation, "{ev:?}");
                }
                (Act::Replace(Replacement::Opened(_)), Ev::Opened(_, true))
                | (Act::Replace(Replacement::Created { .. }), Ev::Created(true)) => {
                    assert!(asked_for, "{ev:?}");
                }
                (Act::Exit, _) => assert!(exit_allowed, "{ev:?}"),
                (Act::MarkSaved | Act::CommitImport { .. } | Act::Replace(_), _) => {
                    panic!("{act:?} after {ev:?}")
                }
                _ => {}
            }
        }
        self.track(ev, &acts);
        self.check_exclusion(&acts, replacing_before);
        if acts.contains(&Act::Exit) {
            self.flights.clear();
        }
        self.note(&acts);
    }

    fn track(&mut self, ev: Ev, acts: &[Act]) {
        if let Some(at) = self.flights.iter().position(|flight| flight.answers(ev)) {
            self.flights.remove(at);
        }
        for act in acts {
            self.flights.extend(match act {
                Act::SubmitSave {
                    generation,
                    edits,
                    then,
                } => Some(Job::Save(generation.0, *edits, then.map(Kind::of))),
                Act::SubmitOpen { generation, .. } => Some(Job::Open(generation.0)),
                Act::CreateProject { folder } => {
                    Some(Job::Create(folder.to_str().unwrap()[1..].parse().unwrap()))
                }
                Act::SubmitImport { generation, .. } => Some(Job::Import(generation.0)),
                _ => None,
            });
        }
    }

    fn check_exclusion(&self, acts: &[Act], replacing_before: bool) {
        let now = self.real.generation().0;
        let live: Vec<Job> = self
            .flights
            .iter()
            .copied()
            .filter(|job| job.live(now))
            .collect();
        let saves = live.iter().filter(|job| saving(job)).count();
        let replaces = live.iter().filter(|job| replacing(job)).count();
        let guarded = live
            .iter()
            .any(|job| matches!(job, Job::Save(_, _, Some(_))));
        let asking = self.real.question().is_some();
        assert!(saves <= 1 && replaces <= 1, "{acts:?}");
        assert!(!asking || saves + replaces == 0, "{acts:?}");
        assert!(!guarded || replaces == 0, "{acts:?}");
        let begins = acts
            .iter()
            .any(|act| matches!(act, Act::CreateProject { .. } | Act::SubmitOpen { .. }));
        assert!(!begins || !replacing_before, "{acts:?}");
        let submits = acts
            .iter()
            .any(|act| matches!(act, Act::SubmitSave { .. } | Act::SubmitImport { .. }));
        assert!(!submits || !replacing_before, "{acts:?}");
        assert!(
            !(begins || acts.contains(&Act::Exit)) || saves == 0,
            "{acts:?}"
        );
    }

    fn note(&mut self, acts: &[Act]) {
        for act in acts {
            self.seen.extend(match act {
                Act::MarkSaved => Some("marked"),
                Act::CommitImport { .. } => Some("committed"),
                Act::Replace(Replacement::Created { .. }) => Some("created"),
                Act::Replace(Replacement::Opened(_)) => Some("opened"),
                Act::Exit => Some("exited"),
                Act::Ask(_) => Some("asked"),
                Act::Notice(text) if text == CHANGED => Some("changed"),
                _ => None,
            });
        }
        if let [Act::MarkSaved, Act::CreateProject { .. } | Act::SubmitOpen { .. } | Act::Exit] =
            acts
        {
            self.seen.insert("resumed");
        }
    }

    fn drain(&mut self) {
        for _ in 0..200 {
            if self.real.question().is_some() {
                self.apply(Ev::Answer(Choice::Cancel));
            } else if let Some(&flight) = self.flights.first() {
                self.apply(flight.delivery(true));
            } else {
                break;
            }
        }
        let quiet = !self.real.busy() && self.real.question().is_none();
        assert!(
            quiet && self.flights.is_empty(),
            "seed {}: the guard is stuck",
            self.seed
        );
    }
}

fn run(seed: u64) -> BTreeSet<&'static str> {
    let mut h = Harness {
        real: Lifecycle::new(),
        naive: Naive::default(),
        flights: Vec::new(),
        rng: SplitMix64(seed),
        seen: BTreeSet::new(),
        seed,
        events: 0,
    };
    h.fresh();
    let mut inert = 0;
    for step in 0..STEPS {
        let ev = h.pick();
        h.apply(ev);
        inert = if h.naive.exited { inert + 1 } else { 0 };
        if step % 500 == 499 {
            h.drain();
        }
        if inert == 4 {
            h.fresh();
        }
    }
    h.drain();
    h.seen
}

#[test]
fn the_random_stream_agrees_with_the_naive_table_and_keeps_its_invariants() {
    let cases = [
        "marked",
        "committed",
        "created",
        "opened",
        "exited",
        "asked",
        "changed",
        "resumed",
    ];
    for seed in SEEDS {
        let seen = run(seed);
        for case in cases {
            assert!(seen.contains(case), "seed {seed} never reached {case}");
        }
    }
}
