use crate::lifecycle_support;
use crate::studio_exec_support;

use std::fs;
use std::path::PathBuf;

use lifecycle_support::{expected_new_project, pcm16, Temp};
use purloom_app::lifecycle::{project_file, Choice, Intent};
use purloom_app::studio::{Jobs, Question, Request, Studio, StudioEvent};
use purloom_app::{AppAction, Applied};
use purloom_core::{Command, Project};
use studio_exec_support::{ctx, notices, on_disk, project_in, shape, sources, Rig, BUSY};

const SAVE_RUNNING: &str = "the project is already being saved";

#[test]
fn hostile_requests_end_in_one_notice_a_consistent_document_and_a_studio_that_takes_the_next_one() {
    let temp = Temp::new("hostile");
    let t = |name: &str| temp.join(name);
    let home = project_in(&temp, "home");
    fs::create_dir(t("broken")).unwrap();
    fs::write(project_file(&t("broken")), "{ not json").unwrap();
    fs::create_dir(t("newer")).unwrap();
    let version = u64::MAX;
    let future =
        format!(r#"{{"format":"purloom-project","version":{version},"min_reader":{version}}}"#);
    let newer_notice = format!("cannot open \"newer\": the project needs format version {version}");
    fs::write(project_file(&t("newer")), future).unwrap();
    fs::create_dir(t("busy")).unwrap();
    fs::write(t("busy").join("x"), b"x").unwrap();
    fs::create_dir(t("plain.wav")).unwrap();
    fs::write(t("junk.wav"), vec![b'x'; 64]).unwrap();
    fs::write(t("cut.wav"), b"RIFF").unwrap();
    let open = |folder: PathBuf| Request::Open { folder };
    let import = |name: &str| Request::Import {
        files: vec![t(name)],
    };
    let cases = vec![
        (
            open(t("absent")),
            "cannot open \"absent\": the project file is missing",
        ),
        (
            open(t("broken")),
            "cannot open \"broken\": the project file is not valid JSON (",
        ),
        (open(t("newer")), newer_notice.as_str()),
        (open(PathBuf::new()), "\"\" holds no project.purloom file"),
        (open(t("junk.wav")), "cannot open \"junk.wav\": "),
        (
            Request::New { folder: t("busy") },
            "\"busy\" is not empty; choose an empty folder",
        ),
        (
            Request::New {
                folder: home.clone(),
            },
            "\"home\" already holds a project; open it instead",
        ),
        (
            Request::New {
                folder: t("junk.wav"),
            },
            "\"junk.wav\" is not a folder",
        ),
        (import("plain.wav"), "plain.wav: not a file"),
        (
            import("junk.wav"),
            "junk.wav: not a WAV file (no RIFF signature)",
        ),
        (
            import("cut.wav"),
            "cut.wav: not a WAV file: the header ends early",
        ),
        (import("absent.wav"), "absent.wav: cannot be imported ("),
    ];
    for (request, text) in cases {
        let mut rig = Rig::open(&home);
        let before = rig.studio.project().snapshot();
        let applied = rig.studio.request(request.clone());
        rig.idle();
        let events = rig.studio.take_events();
        let found = notices(&events);
        assert!(
            found.len() == 1 && found[0].starts_with(text),
            "{request:?}: {found:?}"
        );
        assert!(applied.message.is_none_or(|message| message == found[0]));
        let imported = events.contains(&StudioEvent::ImportFinished {
            added: 0,
            skipped: 1,
        });
        assert_eq!(imported, matches!(request, Request::Import { .. }));
        assert_eq!(rig.studio.project(), &before);
        assert_eq!(rig.studio.folder(), Some(home.as_path()));
        assert!(!rig.studio.is_dirty() && rig.studio.question().is_none());
        assert!(rig.studio.jobs() == Jobs::default() && rig.studio.is_open());
        rig.studio.request(Request::Save);
        rig.idle();
        assert_eq!(rig.studio.take_events(), [StudioEvent::Saved]);
    }
}

#[test]
fn a_project_imports_its_own_media_and_opens_its_own_folder_again() {
    let temp = Temp::new("own");
    let (mut rig, folder) = (Rig::empty(), temp.join("p"));
    rig.studio.request(Request::New {
        folder: folder.clone(),
    });
    let a = sources(&temp.join("in")).remove(0);
    rig.studio.request(Request::Import { files: vec![a] });
    rig.idle();
    let own = folder.join("media").join("a.wav");
    rig.studio.request(Request::Import { files: vec![own] });
    rig.idle();
    let project = rig.studio.project();
    let counts = (
        project.assets().len(),
        project.tracks().len(),
        project.clips().len(),
    );
    assert_eq!(counts, (1, 2, 2));
    let finished = StudioEvent::ImportFinished {
        added: 1,
        skipped: 0,
    };
    let events = rig.studio.take_events();
    assert_eq!(events[1..], [finished.clone(), finished]);
    let open = Request::Open {
        folder: folder.clone(),
    };
    rig.studio.request(open.clone());
    let then = Intent::Open;
    assert_eq!(rig.studio.question(), Some(Question::SaveChanges { then }));
    rig.studio.answer(Choice::Discard);
    rig.idle();
    assert_eq!(rig.studio.project(), &expected_new_project());
    assert!(!rig.studio.is_dirty() && rig.studio.statuses().is_empty());
    rig.studio.request(open);
    rig.idle();
    let opened = |folder: &PathBuf| StudioEvent::Opened {
        folder: folder.clone(),
    };
    assert_eq!(rig.studio.take_events(), [opened(&folder), opened(&folder)]);
}

struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn pick(&mut self, items: &[PathBuf]) -> PathBuf {
        items[self.below(items.len())].clone()
    }
}

struct World {
    temp: Temp,
    open: Vec<PathBuf>,
    new: Vec<PathBuf>,
    files: Vec<PathBuf>,
}

fn world() -> World {
    let temp = Temp::new("stream");
    let t = |name: &str| temp.join(name);
    let (p0, p1) = (project_in(&temp, "p0"), project_in(&temp, "p1"));
    let mut rig = Rig::open(&p1);
    rig.studio.request(Request::Import {
        files: sources(&t("in")).drain(..2).collect(),
    });
    rig.idle();
    rig.studio.request(Request::Save);
    rig.idle();
    for (name, body) in [("broken", "{ not json"), ("newer", "{\"version\":2}")] {
        fs::create_dir(t(name)).unwrap();
        fs::write(project_file(&t(name)), body).unwrap();
    }
    fs::create_dir(t("bare")).unwrap();
    fs::create_dir(t("busy")).unwrap();
    fs::write(t("busy").join("x"), b"x").unwrap();
    fs::create_dir(t("dir.wav")).unwrap();
    fs::write(t("junk.wav"), vec![b'x'; 64]).unwrap();
    fs::write(t("empty.wav"), b"").unwrap();
    fs::write(t("a.wav"), pcm16(11_025, 44_100, 1)).unwrap();
    fs::write(t("b.wav"), pcm16(4_800, 48_000, 2)).unwrap();
    let open = ["broken", "newer", "bare", "absent"].map(t);
    let new = ["busy", "bare", "broken"].map(t);
    let files = [
        "a.wav",
        "b.wav",
        "junk.wav",
        "empty.wav",
        "dir.wav",
        "absent.wav",
    ]
    .map(t);
    World {
        open: [vec![p0.clone(), p1, p0.clone()], open.to_vec()].concat(),
        new: [vec![p0], new.to_vec()].concat(),
        files: files.to_vec(),
        temp,
    }
}

fn quiet(studio: &Studio) -> bool {
    let jobs = studio.jobs();
    !jobs.saving && !jobs.opening && jobs.importing == 0
}

type Log = Vec<(usize, u64, Option<String>)>;

fn stream(seed: u64, seen: &mut [usize; 7]) -> Log {
    let mut log = Vec::new();
    let (world, mut dice) = (world(), Dice(seed));
    let (mut rig, mut shown, mut closing) = (Rig::empty(), shape(&Project::new()), false);
    for step in 0..150 {
        let (generation, edits) = (rig.studio.generation(), rig.studio.edits());
        let mut messages = Vec::new();
        for turn in 0..1 + dice.below(3) {
            let (roll, coin) = (dice.below(40), dice.below(2) == 0);
            let asked = rig.studio.question().is_some() && coin;
            let (before, start) = (rig.studio.jobs(), rig.studio.generation());
            let mut applied = Applied::default();
            match if asked { 26 } else { roll } {
                0..=5 => {
                    let hostile = dice.below(4) == 0;
                    let folder = match hostile {
                        true => dice.pick(&world.new),
                        false => world.temp.join(format!("new{seed}-{step}-{turn}")),
                    };
                    applied = rig.studio.request(Request::New { folder });
                }
                6..=11 => {
                    let folder = dice.pick(&world.open);
                    applied = rig.studio.request(Request::Open { folder });
                }
                12..=15 => applied = rig.studio.request(Request::Save),
                16 | 17 => applied = rig.studio.perform(AppAction::SaveProject, ctx()),
                18..=24 => {
                    let count = 1 + dice.below(3);
                    let mut files: Vec<PathBuf> =
                        (0..count).map(|_| dice.pick(&world.files)).collect();
                    let with_own = dice.below(2) == 0;
                    let own = rig.studio.folder().map(|folder| folder.join("media/a.wav"));
                    files.extend(own.filter(|_| with_own));
                    applied = rig.studio.request(Request::Import { files });
                }
                25 => {
                    closing = true;
                    applied = rig.studio.request(Request::Close);
                }
                26..=29 => {
                    let choice = [Choice::Save, Choice::Discard, Choice::Cancel][dice.below(3)];
                    applied = rig.studio.answer(choice);
                }
                30..=35 => {
                    let name = format!("t{step}-{turn}");
                    let before = rig.studio.project().snapshot();
                    let edit = rig.studio.commit(Command::AddTrack { name: name.clone() });
                    assert_eq!(edit.changed, rig.studio.is_open());
                    if edit.changed {
                        let mut expected = before;
                        expected.apply(Command::AddTrack { name }).unwrap();
                        shown = shape(&expected);
                    }
                }
                _ => {}
            }
            log.push((
                if asked { 26 } else { roll },
                dice.0,
                applied.message.clone(),
            ));
            if let Some(message) = applied.message {
                let refusal = message == BUSY || message == SAVE_RUNNING;
                assert!(!refusal || before != Jobs::default(), "{message}");
                messages.push(message);
            }
            if rig.studio.generation() != start {
                break;
            }
        }
        let jobs = rig.studio.jobs();
        let working = jobs.saving || jobs.opening || jobs.importing > 0;
        let loading = rig.studio.pending_waveforms() > 0;
        assert_eq!(rig.studio.wants_frame(), working || loading);
        assert!(!jobs.asking || !(jobs.saving || jobs.opening));
        rig.wait(quiet);
        rig.clock += 1.0;
        let exit = rig.studio.poll(rig.clock).exit;
        let events = rig.studio.take_events();
        let found = notices(&events);
        assert!(messages.iter().all(|text| found.contains(&text.as_str())));
        let replaced = events.iter().rev().find_map(|event| match event {
            StudioEvent::Opened { folder } => Some(folder.clone()),
            _ => None,
        });
        let studio = &rig.studio;
        seen[0] += usize::from(replaced.is_some());
        seen[1] += usize::from(events.contains(&StudioEvent::Saved));
        seen[2] += found.len();
        seen[3] += usize::from(studio.question().is_some());
        seen[4] += usize::from(exit);
        seen[5] += usize::from(studio.is_dirty());
        if let Some(folder) = replaced {
            let disk = on_disk(&folder);
            assert_eq!(studio.project(), &disk);
            assert_eq!(studio.folder(), Some(folder.as_path()));
            assert!(!studio.is_dirty() && studio.edits() == 0 && studio.history().undo_len() == 0);
            shown = shape(&disk);
        } else {
            let added = |event: &StudioEvent| match event {
                StudioEvent::ImportFinished { added, .. } => *added,
                _ => 0,
            };
            let grown: usize = events.iter().map(added).sum();
            let now = shape(studio.project());
            if grown == 0 {
                assert_eq!(now, shown);
            } else {
                seen[6] += 1;
                assert_eq!(now.1.len(), shown.1.len() + grown);
                assert_eq!(now.2.len(), shown.2.len() + grown);
            }
            let after = events
                .iter()
                .rposition(|event| *event == StudioEvent::Saved);
            let idle = after.is_some_and(|at| events[at..].iter().all(|e| added(e) == 0));
            if idle {
                assert_eq!(&on_disk(studio.folder().unwrap()), studio.project());
            }
            shown = now;
        }
        assert!(studio.is_open() == studio.folder().is_some() || exit);
        assert!(!studio.is_dirty() || studio.is_open());
        assert!(studio.generation() >= generation);
        assert!(studio.generation() > generation || studio.edits() >= edits);
        if exit {
            assert!(closing);
            (rig, shown, closing) = (Rig::empty(), shape(&Project::new()), false);
        }
    }
    rig.idle();
    if rig.studio.poll(rig.clock).exit {
        assert!(closing);
        return log;
    }
    if rig.studio.question().is_some() {
        rig.studio.answer(Choice::Cancel);
    }
    assert!(rig.studio.jobs() == Jobs::default());
    let home = world.open[0].clone();
    let applied = rig.studio.request(Request::Open {
        folder: home.clone(),
    });
    assert_eq!(applied, Applied::default());
    if rig.studio.question().is_some() {
        rig.studio.answer(Choice::Discard);
    }
    rig.idle();
    assert_eq!(rig.studio.folder(), Some(home.as_path()));
    assert!(!rig.studio.is_dirty() && rig.studio.question().is_none());
    log
}

#[test]
fn a_seeded_stream_of_requests_answers_edits_and_polls_keeps_the_document_exact() {
    let mut seen = [0_usize; 7];
    for seed in [1, 7, 42, 99, 2_024, 31_337, 1_000_003, 0xDEAD_BEEF] {
        stream(seed, &mut seen);
    }
    assert!(seen.iter().all(|count| *count >= 4), "{seen:?}");
}

#[test]
fn the_stream_replays_from_its_seed() {
    let (mut first, mut second) = ([0_usize; 7], [0_usize; 7]);
    assert_eq!(stream(2_024, &mut first), stream(2_024, &mut second));
    assert_eq!(first, second);
}
