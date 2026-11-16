mod lifecycle_support;
mod studio_exec_support;

use std::fs;
use std::time::{Duration, Instant};

use lifecycle_support::{pcm16, Temp};
use purloom_app::lifecycle::Choice;
use purloom_app::studio::{Request, Services, Studio, StudioEvent};
use purloom_app::{content_of, open_workbench, render_workbench, AppAction, Workbench};
use purloom_core::Command;
use purloom_ui::timeline::fit_scale;
use studio_exec_support::{ctx, notices, project_in};

const MINIMUM_CONTENT: f64 = 15_360.0;

fn land(bench: &mut Workbench, until: impl Fn(&Workbench) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut clock = 0.0;
    while !until(bench) {
        assert!(Instant::now() < deadline, "the studio stalled");
        clock += 1.0;
        bench.poll(clock);
        std::thread::yield_now();
    }
}

fn zoomed_out(bench: &mut Workbench) -> f64 {
    for _ in 0..80 {
        bench.perform(AppAction::ZoomOut, ctx());
    }
    bench.view_state().viewport.scale
}

#[test]
fn an_import_that_lands_in_a_poll_widens_what_the_view_can_zoom_out_to() {
    let temp = Temp::new("widen");
    let source = temp.join("long.wav");
    fs::write(&source, pcm16(12 * 8_000, 8_000, 1)).unwrap();
    let mut bench = Workbench::from_studio(Studio::empty(Services::headless()));
    bench.request(Request::New {
        folder: temp.join("p"),
    });
    bench.request(Request::Import {
        files: vec![source],
    });
    land(&mut bench, |bench| !bench.project().clips().is_empty());
    let content = content_of(bench.project());
    assert!(content > MINIMUM_CONTENT);
    assert_eq!(zoomed_out(&mut bench), fit_scale(content, ctx().width_px));
}

#[test]
fn a_view_zoomed_after_a_replacement_keeps_its_zoom_through_polls_and_frames() {
    let temp = Temp::new("keep");
    let (a, b) = (project_in(&temp, "a"), project_in(&temp, "b"));
    let mut bench = open_workbench(&a).unwrap();
    bench.request(Request::Open { folder: b.clone() });
    land(&mut bench, |bench| bench.folder() == b);
    render_workbench(&mut bench, 800, 400, 1.0);
    let fitted = bench.view_state().viewport;
    bench.perform(AppAction::ZoomIn, ctx());
    let zoomed = bench.view_state().viewport;
    assert!(zoomed != fitted);
    for clock in 1..4 {
        bench.poll(f64::from(clock));
        render_workbench(&mut bench, 800, 400, 1.0);
        assert_eq!(bench.view_state().viewport, zoomed);
    }
}

#[test]
fn answering_a_question_that_replaces_the_document_resets_the_view_at_once() {
    let temp = Temp::new("answer");
    let mut bench = open_workbench(&project_in(&temp, "a")).unwrap();
    render_workbench(&mut bench, 800, 400, 1.0);
    bench.commit(Command::AddTrack {
        name: "x".to_owned(),
    });
    let fresh = temp.join("fresh");
    bench.request(Request::New {
        folder: fresh.clone(),
    });
    assert!(bench.studio().question().is_some() && bench.view_state().fitted);
    bench.answer(Choice::Discard);
    assert_eq!(bench.folder(), fresh);
    assert!(!bench.view_state().fitted);
}

#[test]
fn a_workbench_hands_out_the_events_of_the_lifecycle() {
    let temp = Temp::new("events");
    let mut bench = open_workbench(&project_in(&temp, "a")).unwrap();
    bench.request(Request::Import {
        files: vec![temp.join("absent.wav")],
    });
    land(&mut bench, |bench| bench.studio().jobs().importing == 0);
    let events = bench.take_events();
    let finished = StudioEvent::ImportFinished {
        added: 0,
        skipped: 1,
    };
    assert_eq!(events[0], finished);
    assert!(notices(&events)[0].starts_with("absent.wav: cannot be imported ("));
    assert!(bench.take_events().is_empty());
}
