use std::thread;
use std::time::Instant;

use purloom_app::lifecycle::{project_file, Choice};
use purloom_app::studio::{Request, StudioEvent, EVENT_LIMIT};
use purloom_app::{
    AppAction as A, Applied, ExportRequest, PlaybackState, PlaybackStatus, PyramidState,
};
use purloom_audio_io::OutputFormat;
use purloom_core::{open_project, save_atomic};
use purloom_engine::{ExportRange, ExportRate};

use super::run::{Op, Run, Seen, Tally};
use crate::studio_e2e_support::{same_modulo_ids, Session, WATCHDOG};

const NO_STUCK_GUARD: &str = "the guard is stuck";

pub fn panicked(text: &str) -> bool {
    text.contains("internal error") || text.contains("panicked")
}

impl Run {
    pub fn check(
        &mut self,
        op: &Op,
        before: Seen,
        applied: &Applied,
        events: Vec<StudioEvent>,
        exit: bool,
    ) {
        let epoch_before = self.epoch;
        let (mut opened, mut saved, mut ends, mut imports) = (0, 0, 0, 0);
        for event in &events {
            match event {
                StudioEvent::Opened { folder } => {
                    opened += 1;
                    assert_eq!(
                        Some(folder.as_path()),
                        self.session.studio.folder(),
                        "{op:?}"
                    );
                }
                StudioEvent::Saved => saved += 1,
                StudioEvent::ImportFinished { added, .. } => imports += usize::from(*added > 0),
                StudioEvent::ExportFinished(_) => {
                    ends += 1;
                    self.tally.finished += 1;
                }
                StudioEvent::ExportCancelled => {
                    ends += 1;
                    self.tally.stopped += 1;
                }
                StudioEvent::ExportFailed(lines) => {
                    lines.iter().for_each(|line| self.no_panic(line));
                    ends += 1;
                    self.tally.stopped += 1;
                }
                StudioEvent::Notice { text, .. } => self.no_panic(text),
                _ => {}
            }
        }
        self.no_panic_in_state();
        if saved > 0 {
            assert_eq!(
                (saved, self.save_epoch),
                (1, Some(epoch_before)),
                "a save marked clean: {}",
                self.trail()
            );
            self.tally.saved += 1;
        }
        let studio = &self.session.studio;
        assert!(events.len() <= EVENT_LIMIT && studio.dropped_events() >= before.dropped);
        assert!(
            imports == 0 || before.jobs.importing > 0,
            "an import committed without a current import in flight: {}",
            self.trail()
        );
        let awaiting = before.jobs.opening || before.jobs.saving;
        assert!(
            opened == 0
                || awaiting
                || matches!(
                    op,
                    Op::Request(Request::New { .. }) | Op::Answer(Choice::Discard)
                ),
            "a document replaced without a New, a Discard, an open or a save in flight: {}",
            self.trail()
        );
        self.tally.answered += usize::from(matches!(op, Op::Answer(_)) && before.jobs.asking);
        self.check_cancel(op, &before);
        self.check_close(op, &before);
        self.check_undo_redo(op, &before, applied);
        let delta = u64::from(applied.changed) + imports as u64;
        self.tally.edited_while_saving += usize::from(before.jobs.saving && applied.changed);
        if studio.generation() == before.generation {
            assert_eq!(
                opened, 0,
                "an Opened event without a new generation: {op:?}"
            );
            assert_eq!(studio.edits(), before.edits + delta, "edits after {op:?}");
            if delta == 0 {
                assert!(
                    studio.project() == &before.project,
                    "the document changed without a change: {}",
                    self.trail()
                );
            }
            self.epoch += delta;
        } else {
            assert_eq!(studio.generation(), before.generation.next(), "{op:?}");
            assert_eq!(opened, 1, "{op:?}");
            let folder = studio.folder().expect("a folder after a replacement");
            let disk = open_project(&project_file(folder)).expect("the file of a replaced project");
            assert!(
                studio.is_open() && studio.edits() == 0 && !studio.is_dirty(),
                "{op:?}"
            );
            assert_eq!(
                (studio.history().undo_len(), studio.history().redo_len()),
                (0, 0)
            );
            assert!(
                &disk.project == studio.project(),
                "the new document is not the file: {op:?}"
            );
            assert_eq!(studio.statuses().len(), studio.project().assets().len());
            assert_eq!(self.session.devices.count(), before.devices + 1);
            self.save_epoch = None;
            self.epoch += 1;
            self.tally.opened += 1;
            self.tally.replaced_while_exporting += usize::from(before.jobs.export.is_some());
            self.tally.replaced_while_importing += usize::from(before.jobs.importing > 0);
        }
        self.tally.imported += imports;
        let settled = saved > 0 && imports == 0 && !applied.changed;
        if settled && studio.generation() == before.generation {
            assert!(
                !studio.is_dirty(),
                "dirty right after a Saved event: {}",
                self.trail()
            );
        }
        let jobs = studio.jobs();
        if !before.jobs.saving && jobs.saving {
            self.save_epoch = Some(self.epoch);
        }
        if !jobs.saving {
            self.save_epoch = None;
        }
        if matches!(op, Op::Export(_)) && applied.message.is_none() && !applied.changed {
            assert!(!self.exporting, "a second export job started: {op:?}");
            self.exporting = true;
        }
        assert!(ends <= 1, "{ends} export ends: {op:?}");
        if ends == 1 {
            assert!(self.exporting, "an export end without a job: {op:?}");
            self.exporting = false;
        }
        if opened == 1 && before.jobs.export.is_some() {
            let ended = |event: &StudioEvent| {
                matches!(
                    event,
                    StudioEvent::ExportFinished(_)
                        | StudioEvent::ExportCancelled
                        | StudioEvent::ExportFailed(_)
                )
            };
            let end = events.iter().position(ended);
            let open = events
                .iter()
                .position(|event| matches!(event, StudioEvent::Opened { .. }));
            assert!(
                end.is_some() && end < open,
                "an export did not end before its document was replaced: {events:?}"
            );
        }
        assert!(
            studio.is_open() || !self.exporting,
            "a closed studio still exports: {op:?}"
        );
        assert_eq!(
            jobs.export.is_some(),
            self.exporting,
            "export job against the model: {op:?}"
        );
        self.tally.refused += usize::from(applied.message.is_some());
        let quiet = events.is_empty()
            && matches!(
                op,
                Op::Poll(_) | Op::Device(_) | Op::Peaks | Op::RestartAudio
            );
        self.check_closed_and_clean(op, &before, quiet, exit);
        self.check_queries();
    }

    fn no_panic(&self, text: &str) {
        assert!(
            !panicked(text),
            "a worker panicked: {text}\n{}",
            self.trail()
        );
    }

    fn no_panic_in_state(&self) {
        let studio = &self.session.studio;
        let assets = studio.project().assets().keys();
        let waveforms: Vec<_> = assets
            .filter_map(|asset| studio.waveform_state(*asset))
            .collect();
        self.no_panic_in(&waveforms, studio.audio());
    }

    pub fn no_panic_in(&self, waveforms: &[&PyramidState], audio: Option<&PlaybackStatus>) {
        for state in waveforms {
            if let PyramidState::Failed(reason) = state {
                self.no_panic(reason);
            }
        }
        if let Some(status) = audio {
            assert!(
                status.state != PlaybackState::Faulted,
                "the audio callback panicked: {status:?}\n{}",
                self.trail()
            );
            if let Some(banner) = status.banner.as_deref() {
                self.no_panic(banner);
            }
        }
    }

    fn check_cancel(&self, op: &Op, before: &Seen) {
        if !matches!(op, Op::Answer(Choice::Cancel)) {
            return;
        }
        let studio = &self.session.studio;
        let jobs = studio.jobs();
        assert!(
            studio.is_open() == before.open
                && studio.question().is_none()
                && (jobs.opening, jobs.saving, jobs.importing)
                    == (
                        before.jobs.opening,
                        before.jobs.saving,
                        before.jobs.importing
                    ),
            "a Cancel ran the kept request: {}",
            self.trail()
        );
    }

    fn check_close(&self, op: &Op, before: &Seen) {
        if !before.open || self.session.studio.is_open() {
            return;
        }
        let closed = match op {
            Op::Request(Request::Close) => !before.dirty,
            Op::Answer(Choice::Discard) => before.jobs.asking,
            Op::Poll(_) => before.jobs.saving,
            _ => false,
        };
        assert!(
            closed,
            "a project closed without a reason: {}",
            self.trail()
        );
    }

    fn check_undo_redo(&self, op: &Op, before: &Seen, applied: &Applied) {
        let available = match op {
            Op::Undo | Op::Perform(A::Undo, _) => before.undo_len,
            Op::Redo | Op::Perform(A::Redo, _) => before.redo_len,
            _ => return,
        };
        if applied.message.is_none() {
            assert_eq!(
                applied.changed,
                before.open && available > 0,
                "{op:?} against a history of {available}: {}",
                self.trail()
            );
        }
    }

    fn check_closed_and_clean(&mut self, op: &Op, before: &Seen, quiet: bool, exit: bool) {
        let studio = &self.session.studio;
        if exit {
            self.tally.exits += usize::from(!self.exited);
            self.exited = true;
        }
        if self.exited {
            assert!(
                !studio.is_open() && !studio.is_dirty(),
                "an exited studio is open: {op:?}"
            );
            self.exit_steps += 1;
        }
        if matches!(op, Op::Poll(_)) && self.exited {
            assert!(exit, "the exit flag went away: {op:?}");
        }
        if !studio.is_open() {
            assert!(before.edits <= studio.edits() || before.open, "{op:?}");
        }
        if studio.is_open() && !studio.jobs().saving && !quiet {
            if let Some(folder) = studio.folder() {
                let disk = open_project(&project_file(folder))
                    .unwrap_or_else(|error| {
                        panic!("the file of an open project: {error:?}\n{}", self.trail())
                    })
                    .project;
                let same = same_modulo_ids(&disk, studio.project());
                let (a, b) = (&disk, studio.project());
                let shapes = (
                    a.assets().len(),
                    a.tracks().len(),
                    a.clips().len(),
                    b.assets().len(),
                    b.tracks().len(),
                    b.clips().len(),
                );
                let detail = (
                    shapes,
                    studio.history().undo_len(),
                    studio.edits(),
                    self.trail(),
                );
                assert!(
                    studio.is_dirty() || same,
                    "clean but unlike the file: {detail:#?}"
                );
            }
        }
    }

    pub fn sample(&mut self) {
        let studio = &self.session.studio;
        let snapshot = studio.project().snapshot();
        assert!(&snapshot == studio.project());
        let path = self.pool.temp.join("round-trip.purloom");
        save_atomic(&snapshot, &path).unwrap();
        assert!(
            open_project(&path).unwrap().project == snapshot,
            "save and reopen round trip"
        );
    }

    pub fn uncounted(&mut self, work: impl FnOnce(&mut Self)) {
        let kept = std::mem::take(&mut self.tally);
        work(self);
        self.tally = kept;
    }

    pub fn probe(&mut self) {
        self.quiesce();
        if self.exited {
            return;
        }
        assert!(
            self.session.studio.is_open(),
            "a studio that has not exited is closed: {}",
            self.trail()
        );
        self.uncounted(|run| {
            let applied = run.step(Op::Request(Request::Save));
            assert!(applied.message.is_none(), "{NO_STUCK_GUARD}: {applied:?}");
            run.quiesce();
        });
    }

    pub fn warm_up(&mut self) {
        self.uncounted(|run| {
            let folder = run.pool.folders[0].clone();
            run.step(Op::Request(Request::Open { folder }));
            run.quiesce();
            for cancel in [false, true] {
                let output = run.pool.outputs.join("warm.wav");
                let request = ExportRequest {
                    output,
                    engine_rate: 44_100,
                    rate: ExportRate::Hz(44_100),
                    format: OutputFormat::Pcm16,
                    dither: None,
                    range: ExportRange::Arrangement,
                };
                let applied = run.step(Op::Export(request));
                assert!(
                    applied.message.is_none(),
                    "the warm-up export was refused: {applied:?}"
                );
                if cancel {
                    run.step(Op::CancelExport);
                }
                run.quiesce();
            }
        });
    }

    pub fn close_down(&mut self) {
        self.uncounted(|run| {
            run.step(Op::Request(Request::Close));
            run.step(Op::Answer(Choice::Discard));
            let deadline = Instant::now() + WATCHDOG;
            while !run.exited {
                let now = run.now + 1.0;
                run.step(Op::Poll(now));
                if Instant::now() > deadline {
                    run.stall("the studio closes");
                }
                thread::yield_now();
            }
        });
    }

    pub fn restart(&mut self) {
        self.quiesce();
        drop(std::mem::replace(
            &mut self.session,
            Session::new("fuzz-session", 44_100),
        ));
        let leftovers = self.pool.leftovers();
        assert!(
            leftovers.is_empty(),
            "files left behind by a closed studio: {leftovers:?}"
        );
        self.save_epoch = None;
        self.exporting = false;
        self.exited = false;
        self.exit_steps = 0;
        self.warm_up();
    }

    pub fn finish(mut self) -> Tally {
        self.probe();
        if !self.exited {
            self.close_down();
        }
        let leftovers = {
            let session = std::mem::replace(&mut self.session, Session::new("fuzz-ended", 44_100));
            drop(session);
            self.pool.leftovers()
        };
        assert!(leftovers.is_empty(), "files left behind: {leftovers:?}");
        self.tally
    }
}

pub fn fuzz(seed: u64, operations: usize) -> Tally {
    let mut run = Run::new(seed);
    run.warm_up();
    for number in 1..=operations {
        if run.exited && run.exit_steps > 12 {
            run.restart();
        }
        if run.dice.chance(4) {
            run.burst();
        } else {
            let op = run.choose();
            run.step(op);
        }
        if number % 64 == 0 {
            run.sample();
        }
        if number % 150 == 0 {
            run.probe();
        }
    }
    run.finish()
}
