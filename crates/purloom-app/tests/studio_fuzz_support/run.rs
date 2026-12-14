use std::thread;
use std::time::Instant;

use purloom_app::legacy_domain::views::ArrangementAction as Act;
use purloom_app::legacy_domain::views::ControlPhase;
use purloom_app::lifecycle::{Choice, Generation};
use purloom_app::studio::{Jobs, Request, Studio, EVENT_LIMIT};
use purloom_app::{AppAction as A, Applied, BackendEvent, ExportRequest, ViewContext};
use purloom_core::{Command, Project, TrackMix};

use super::generate;
use super::{Dice, Pool};
use crate::studio_e2e_support::device::MS;
use crate::studio_e2e_support::gestures::{ctx, NONE};
use crate::studio_e2e_support::{stalled, Session, WATCHDOG};

#[derive(Debug)]
pub enum Op {
    Request(Request),
    Answer(Choice),
    Apply(Act, ViewContext),
    Perform(A, ViewContext),
    Commit(Command),
    Rename(String),
    CancelRename,
    Undo,
    Redo,
    PlayStart(f64),
    Poll(f64),
    Export(ExportRequest),
    CancelExport,
    Device(usize),
    Peaks,
    RestartAudio,
    Flood,
}

pub struct Seen {
    pub open: bool,
    pub generation: Generation,
    pub edits: u64,
    pub project: Project,
    pub jobs: Jobs,
    pub dirty: bool,
    pub undo_len: usize,
    pub redo_len: usize,
    pub dropped: u64,
    pub devices: usize,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub opened: usize,
    pub saved: usize,
    pub imported: usize,
    pub finished: usize,
    pub stopped: usize,
    pub exits: usize,
    pub floods: usize,
    pub refused: usize,
    pub answered: usize,
    pub edited_while_saving: usize,
    pub replaced_while_exporting: usize,
    pub replaced_while_importing: usize,
}

pub struct Run {
    pub seed: u64,
    pub dice: Dice,
    pub pool: Pool,
    pub session: Session,
    pub tally: Tally,
    pub steps: usize,
    pub epoch: u64,
    pub save_epoch: Option<u64>,
    pub exporting: bool,
    pub exited: bool,
    pub exit_steps: usize,
    pub now: f64,
    pub recent: Vec<String>,
}

impl Run {
    pub fn new(seed: u64) -> Self {
        let pool = Pool::new(&format!("fuzz-{seed}"));
        Self {
            seed,
            dice: Dice(seed),
            pool,
            session: Session::new("fuzz-session", 44_100),
            tally: Tally::default(),
            steps: 0,
            epoch: 0,
            save_epoch: None,
            exporting: false,
            exited: false,
            exit_steps: 0,
            now: 0.0,
            recent: Vec::new(),
        }
    }

    pub fn trail(&self) -> String {
        format!("seed {}\n{}", self.seed, self.recent.join("\n"))
    }

    pub fn stall_report(&self, what: &str) -> String {
        format!("{what}\n{}", self.trail())
    }

    pub fn stall(&self, what: &str) -> ! {
        stalled(&self.stall_report(what))
    }

    pub fn seen(&self) -> Seen {
        let studio = &self.session.studio;
        Seen {
            open: studio.is_open(),
            generation: studio.generation(),
            edits: studio.edits(),
            project: studio.project().snapshot(),
            jobs: studio.jobs(),
            dirty: studio.is_dirty(),
            undo_len: studio.history().undo_len(),
            redo_len: studio.history().redo_len(),
            dropped: studio.dropped_events(),
            devices: self.session.devices.count(),
        }
    }

    pub fn choose(&mut self) -> Op {
        if self.exporting && self.dice.chance(25) {
            let jobs = self.session.studio.jobs();
            if jobs.asking {
                return Op::Answer(Choice::Discard);
            }
            if !jobs.opening && !jobs.saving {
                return Op::Request(Request::New {
                    folder: self.pool.fresh_folder(),
                });
            }
        }
        let project = self.session.studio.project();
        let dice = &mut self.dice;
        match dice.below(100) {
            0..=6 => Op::Request(Request::New {
                folder: self.pool.folder(dice),
            }),
            7..=12 => Op::Request(Request::Open {
                folder: self.pool.folder(dice),
            }),
            13..=18 => Op::Request(Request::Save),
            19..=26 => Op::Request(Request::Import {
                files: self.pool.drop_of(dice),
            }),
            27..=31 => Op::Request(Request::Close),
            32..=36 => Op::Answer(generate::choice(dice)),
            37..=55 => Op::Apply(
                generate::arrangement(dice, project),
                generate::context(dice),
            ),
            56..=65 => Op::Perform(generate::action(dice), generate::context(dice)),
            66..=70 => Op::Commit(generate::command(dice, project)),
            71 => Op::Rename(generate::name(dice)),
            72 => Op::CancelRename,
            73..=75 => Op::Undo,
            76..=77 => Op::Redo,
            78 => Op::PlayStart(generate::tick(dice)),
            79..=88 => Op::Poll(self.poll_time()),
            89..=90 => self.export_op(),
            91..=92 => Op::CancelExport,
            93..=96 => Op::Device(dice.below(4)),
            97 => Op::RestartAudio,
            98 => Op::Flood,
            _ => Op::Peaks,
        }
    }

    fn poll_time(&mut self) -> f64 {
        if self.dice.chance(4) {
            return self.dice.pick(&[f64::NAN, f64::INFINITY, -1.0, 1e300, 0.0]);
        }
        self.now += self.dice.below(300) as f64 / 100.0;
        self.now
    }

    fn export_op(&mut self) -> Op {
        let project = self.session.studio.project();
        let end = project
            .clips()
            .keys()
            .filter_map(|id| project.clip_end(*id))
            .map(|t| t.0);
        let long = end.max().unwrap_or(0) > 6_000;
        let name = format!("mix-{}.wav", self.dice.below(4));
        let mut output = self.pool.outputs.join(name);
        match self.dice.below(8) {
            0 => output = self.pool.outputs.join("missing folder").join("mix.wav"),
            1 => output = self.pool.outputs.clone(),
            2 => {
                let folder = self.session.studio.folder().map(|f| f.to_path_buf());
                output = folder.map_or(output, |folder| folder.join("project.purloom"));
            }
            _ => {}
        }
        if long {
            return Op::CancelExport;
        }
        Op::Export(generate::export_request(&mut self.dice, output))
    }

    pub fn execute(&mut self, op: &Op) -> (Applied, bool) {
        let studio = &mut self.session.studio;
        let applied = match op {
            Op::Request(request) => studio.request(request.clone()),
            Op::Answer(choice) => studio.answer(*choice),
            Op::Apply(action, context) => studio.apply(*action, *context),
            Op::Perform(action, context) => {
                let allowed = studio.can(*action);
                let applied = studio.perform(*action, *context);
                let needs = Studio::needs(*action).is_some();
                let handed_back = applied.deferred == Some(*action);
                let view = matches!(
                    action,
                    A::ZoomIn | A::ZoomOut | A::GridFiner | A::GridCoarser | A::ToggleAdaptiveGrid
                );
                assert!(
                    (allowed || !applied.changed)
                        && (!handed_back || needs || view)
                        && (!needs || handed_back || applied.message.is_some()),
                    "{action:?} gave {applied:?} where can is {allowed}\n{}",
                    self.trail()
                );
                applied
            }
            Op::Commit(command) => studio.commit(command.clone()),
            Op::Rename(name) => studio.commit_rename(name.clone()),
            Op::Undo => studio.undo(),
            Op::Redo => studio.redo(),
            Op::Export(request) => studio.start_export(request.clone()),
            Op::CancelRename => {
                studio.cancel_rename();
                Applied::default()
            }
            Op::PlayStart(tick) => {
                studio.set_play_start(*tick);
                Applied::default()
            }
            Op::CancelExport => {
                studio.cancel_export();
                Applied::default()
            }
            Op::Poll(now) => return (Applied::default(), self.poll(*now)),
            Op::Device(kind) => {
                self.device_event(*kind);
                Applied::default()
            }
            Op::Peaks => {
                let peaks = studio.take_peaks();
                assert!(
                    peaks.iter().all(|peak| peak.is_finite() && *peak >= 0.0),
                    "meter peaks {peaks:?}\n{}",
                    self.trail()
                );
                Applied::default()
            }
            Op::RestartAudio => {
                studio.restart_audio();
                Applied::default()
            }
            Op::Flood => {
                self.flood();
                Applied::default()
            }
        };
        let studio = &mut self.session.studio;
        studio.take_context_menu();
        studio.take_reveal();
        (applied, false)
    }

    fn poll(&mut self, now: f64) -> bool {
        let studio = &mut self.session.studio;
        let polled = studio.poll(now);
        let jobs = studio.jobs();
        let working = jobs.saving
            || jobs.opening
            || jobs.importing > 0
            || jobs.export.is_some()
            || studio.pending_waveforms() > 0;
        let honest = polled.wants_frame || !working;
        let finite = polled.wake_at.is_none_or(f64::is_finite);
        let same = polled.wants_frame == studio.wants_frame();
        assert!(
            honest && finite && same,
            "a poll misreports itself: {polled:?} {jobs:?}\n{}",
            self.trail()
        );
        polled.exit
    }

    fn device_event(&mut self, kind: usize) {
        let Some(device) = self.session.devices.last() else {
            return;
        };
        let streaming = device.sim.live_streams() > 0;
        match kind {
            0 => device.advance(self.dice.below(200) as u64 * MS),
            1 if streaming => {
                let events = [
                    BackendEvent::Lost,
                    BackendEvent::Rebuild,
                    BackendEvent::Rerouted,
                    BackendEvent::Xrun,
                    BackendEvent::Other,
                ];
                device.sim.emit(self.dice.pick(&events));
            }
            2 => device
                .sim
                .set_rate(self.dice.pick(&[44_100, 48_000, 96_000])),
            _ => {
                let _ = device.sim.render(1 + self.dice.below(4_000));
            }
        }
    }

    fn flood(&mut self) {
        let studio = &mut self.session.studio;
        let base = studio.dropped_events();
        let mut notices = 0;
        for _ in 0..300 {
            notices += usize::from(studio.request(Request::Save).message.is_some());
        }
        let events = studio.take_events();
        assert_eq!(
            events.len(),
            notices.min(EVENT_LIMIT),
            "events kept by the flood"
        );
        let dropped = studio.dropped_events() - base;
        assert_eq!(
            dropped,
            notices.saturating_sub(EVENT_LIMIT) as u64,
            "dropped by the flood"
        );
        self.tally.floods += 1;
    }

    pub fn step(&mut self, op: Op) -> Applied {
        self.steps += 1;
        let line = format!("{}: {op:?}", self.steps);
        self.recent.push(line.chars().take(200).collect());
        if self.recent.len() > 30 {
            self.recent.remove(0);
        }
        let before = self.seen();
        let (applied, exit) = self.execute(&op);
        let events = self.session.studio.take_events();
        self.check(&op, before, &applied, events, exit);
        applied
    }

    fn stale_import(&mut self) {
        if !self.ready() {
            return;
        }
        let (old, new) = (self.pool.named("g48.wav"), self.pool.named("g96.wav"));
        self.step(Op::Request(Request::Import { files: vec![old] }));
        let folder = self.pool.fresh_folder();
        self.step(Op::Request(Request::New {
            folder: folder.clone(),
        }));
        if self.session.studio.question().is_some() {
            self.step(Op::Answer(Choice::Discard));
        }
        self.step(Op::Request(Request::Import { files: vec![new] }));
        self.quiesce();
        let studio = &self.session.studio;
        let created = studio.folder() == Some(folder.as_path());
        if created {
            let assets = studio.project().assets().values();
            let names: Vec<_> = assets.map(|asset| asset.rel_path.as_str()).collect();
            assert!(
                !names.contains(&"media/g48.wav"),
                "an import of the replaced document landed in the new one: {names:?}"
            );
        }
    }

    pub fn burst(&mut self) {
        self.uncounted(|run| {
            run.scripted();
            run.quiesce();
        });
    }

    fn scripted(&mut self) {
        let rows = self.session.studio.project().tracks().len();
        match self.dice.below(5) {
            0 => self.stale_import(),
            1 => self.clean_save(),
            2 => self.export_replaced(),
            3 => self.save_then_undo(),
            _ if rows == 0 => self.save_then_undo(),
            _ => self.mix_group(rows),
        }
    }

    fn ready(&mut self) -> bool {
        self.quiesce();
        !self.exited
    }

    fn clean_save(&mut self) {
        if self.ready() {
            self.step(Op::Request(Request::Save));
            self.quiesce();
        }
    }

    fn replaced(&mut self) {
        let folder = self.pool.fresh_folder();
        self.step(Op::Request(Request::New { folder }));
        if self.session.studio.question().is_some() {
            self.step(Op::Answer(Choice::Discard));
        }
    }

    fn export_replaced(&mut self) {
        if !self.ready() {
            return;
        }
        let folder = self.pool.folders[0].clone();
        self.step(Op::Request(Request::Open { folder }));
        if self.session.studio.question().is_some() {
            self.step(Op::Answer(Choice::Discard));
        }
        self.quiesce();
        let output = self.pool.outputs.join("replaced.wav");
        let request = generate::export_request(&mut self.dice, output);
        self.step(Op::Export(request));
        self.replaced();
        self.quiesce();
    }

    fn save_then_undo(&mut self) {
        let name = generate::name(&mut self.dice);
        self.step(Op::Commit(Command::AddTrack { name }));
        self.step(Op::Request(Request::Save));
        self.step(Op::Undo);
    }

    fn mix_group(&mut self, rows: usize) {
        let row = self.dice.below(rows);
        let id = self.session.studio.project().tracks()[row].id;
        let gain = self.dice.below(30) as f32 / 10.0;
        let phase = |phase| {
            Op::Apply(
                Act::SetGain {
                    track: row,
                    gain,
                    phase,
                },
                ctx(),
            )
        };
        self.step(phase(ControlPhase::Begin));
        let refused = self.dice.chance(30);
        let gain = if refused {
            self.dice.pick(&[4.5, 9.0, f32::NAN, -1.0])
        } else {
            gain
        };
        let mix = TrackMix {
            gain,
            ..TrackMix::default()
        };
        let committed = self.step(Op::Commit(Command::SetTrackMix { id, mix }));
        let end = match self.dice.below(4) {
            0 => Op::Perform(A::Escape, ctx()),
            1 => Op::Apply(
                Act::ClickEmpty {
                    track: None,
                    tick: 0.0,
                    modifiers: NONE,
                },
                ctx(),
            ),
            2 => Op::Apply(
                Act::ClickClip {
                    clip: 1,
                    modifiers: NONE,
                },
                ctx(),
            ),
            _ => phase(ControlPhase::Cancel),
        };
        let ended = self.step(end);
        assert!(
            !refused || committed.changed || !ended.changed,
            "the end of a mix group changed the document after a refused commit\n{}",
            self.trail()
        );
    }

    pub fn quiesce(&mut self) {
        let deadline = Instant::now() + WATCHDOG;
        loop {
            if self.session.studio.question().is_some() {
                self.step(Op::Answer(Choice::Cancel));
            }
            if self.session.studio.jobs().importing > 0 {
                self.step(Op::Perform(A::Escape, ctx()));
            }
            let now = self.poll_time();
            self.step(Op::Poll(if now.is_finite() { now } else { self.now }));
            let studio = &self.session.studio;
            let jobs = studio.jobs();
            let idle = !jobs.saving && !jobs.opening && jobs.importing == 0;
            if idle && jobs.export.is_none() && studio.question().is_none() {
                return;
            }
            if Instant::now() > deadline {
                self.stall("the fuzzed studio quiesces");
            }
            thread::yield_now();
        }
    }
}
