mod editor_common;
mod studio_port;
mod workbench_common;

use std::time::{Duration, Instant};

use purloom_app::studio::{NoticeKind, Polled, StudioEvent};
use purloom_app::{open_content, parse_window_args, Content, Workbench};
use purloom_app::{pace, poll_instant, AppAction as A, PlaybackState as S};
use purloom_core::{Command, Tick};
use studio_port::{attached, key, Call};

fn table(rows: &[(S, bool, bool)]) -> Vec<(bool, Option<f64>)> {
    let (mut studio, handle) = attached();
    let mut seen = Vec::new();
    for (row, (state, playing, compiling)) in rows.iter().copied().enumerate() {
        handle.edit(|status| {
            (status.state, status.playing, status.compiling) = (state, playing, compiling);
        });
        let polled = studio.poll(row as f64);
        seen.push((polled.wants_frame, polled.wake_at));
    }
    seen
}

#[test]
fn the_port_is_polled_at_most_every_tenth_of_a_second_of_the_callers_clock() {
    let (mut studio, handle) = attached();
    let mut polled = Vec::new();
    for now in [0.0, 0.05, 0.10, 0.19, 0.20, 0.2999, 0.30] {
        studio.poll(now);
        polled.push(handle.polls());
    }
    assert_eq!(polled, [1, 0, 1, 0, 1, 0, 1]);
    studio.poll(0.30);
    assert_eq!(handle.polls(), 0);
    studio.poll(0.05);
    assert_eq!(handle.polls(), 1);
    studio.poll(0.15);
    assert_eq!(handle.polls(), 1);
    studio.poll(0.16);
    assert_eq!(handle.polls(), 0);
}

#[test]
fn a_clock_that_is_not_a_number_neither_polls_nor_stops_the_cadence() {
    let (mut studio, handle) = attached();
    for now in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let polled = studio.poll(now);
        assert_eq!(
            (handle.polls(), polled.wants_frame, polled.wake_at),
            (0, false, None)
        );
    }
    assert!(studio.audio().is_none());
    studio.poll(5.0);
    assert_eq!(handle.polls(), 1);
    studio.poll(f64::NAN);
    studio.poll(5.05);
    assert_eq!(handle.polls(), 0);
    studio.poll(5.1);
    assert_eq!(handle.polls(), 1);
}

#[test]
fn a_frontend_that_never_polls_sees_nothing_and_breaks_nothing() {
    let (mut studio, handle) = attached();
    assert!(studio.audio().is_none() && !studio.wants_frame());
    studio.commit(Command::AddTrack {
        name: "A".to_owned(),
    });
    key(&mut studio, A::ToggleLoop);
    assert!(studio.audio().is_none() && studio.take_events().is_empty());
    key(&mut studio, A::PlayStop);
    assert!(studio.audio().is_some());
    assert_eq!(handle.polls(), 1);
}

#[test]
fn wants_frame_and_wake_at_follow_the_state_the_activity_and_the_clock() {
    let rows = [
        (S::Starting, false, false),
        (S::Rebuilding, false, false),
        (S::Running, false, false),
        (S::Running, true, false),
        (S::Running, false, true),
        (S::Running, true, true),
        (S::Starting, true, false),
        (S::Rebuilding, true, true),
        (S::Silent, false, false),
        (S::Faulted, false, false),
        (S::Unavailable, false, false),
        (S::Failed, false, false),
        (S::Failed, false, true),
    ];
    let wake = |row: f64| Some(row + 0.1);
    let expected = [
        (true, wake(0.0)),
        (true, wake(1.0)),
        (false, None),
        (true, wake(3.0)),
        (true, wake(4.0)),
        (true, wake(5.0)),
        (true, wake(6.0)),
        (true, wake(7.0)),
        (false, None),
        (false, None),
        (false, None),
        (false, None),
        (true, wake(12.0)),
    ];
    assert_eq!(table(&rows), expected);
}

#[test]
fn a_playing_session_in_a_window_that_cannot_draw_is_still_woken_for_its_poll() {
    let (mut studio, handle) = attached();
    handle.edit(|status| status.playing = true);
    let started = Instant::now();
    let polled = studio.poll(0.0);
    let due = poll_instant(started, polled.wake_at);
    let pacing = pace(started, started, polled.wants_frame, false, due);
    assert!(!pacing.redraw);
    assert_eq!(pacing.wake_at, Some(started + Duration::from_millis(100)));
}

#[test]
fn the_wake_up_is_a_tenth_after_the_last_poll_whatever_the_time_of_the_call() {
    let (mut studio, handle) = attached();
    handle.state(S::Starting);
    assert_eq!(studio.poll(0.0).wake_at, Some(0.1));
    assert_eq!(studio.poll(0.04).wake_at, Some(0.1));
    assert_eq!(handle.polls(), 1);
    assert_eq!(studio.poll(0.1).wake_at, Some(0.2));
}

#[test]
fn a_restart_keeps_the_wake_up_alive_until_twelve_polls_were_made_while_the_port_is_down() {
    for state in [S::Unavailable, S::Silent, S::Faulted, S::Failed] {
        let (mut studio, handle) = attached();
        handle.state(state);
        assert_eq!(studio.poll(0.0).wake_at, None, "{state:?}");
        studio.restart_audio();
        assert_eq!(handle.take(), [Call::Poll, Call::Restart], "{state:?}");
        let mut polls = 0;
        while polls < 100 {
            polls += 1;
            let now = f64::from(polls) * 0.125;
            if studio.poll(now).wake_at.is_none() {
                break;
            }
        }
        assert_eq!(polls, 12, "{state:?}");
        assert_eq!(handle.polls(), 12, "{state:?}");
    }
}

#[test]
fn a_restart_that_waits_for_its_limit_keeps_its_wake_up_after_the_twelve_polls_are_spent() {
    let (mut studio, handle) = attached();
    studio.poll(0.0);
    handle.pending(true);
    studio.restart_audio();
    for _ in 0..20 {
        key(&mut studio, A::StopOrHome);
    }
    handle.take();
    let polled = studio.poll(1.0);
    assert_eq!(
        (polled.wants_frame, polled.wake_at),
        (false, Some(1.0 + 0.1))
    );
    assert_eq!(studio.poll(1.1).wake_at, Some(1.1 + 0.1));
    assert_eq!(handle.polls(), 2);
    handle.pending(false);
    let polled = studio.poll(1.2);
    assert_eq!((polled.wants_frame, polled.wake_at), (false, None));
    assert!(!studio.wants_frame());
}

#[test]
fn what_the_chip_shows_changing_between_two_polls_owes_one_frame_and_nothing_else_does() {
    let owed = |studio: &mut purloom_app::studio::Studio, now: f64| {
        let polled = studio.poll(now);
        (polled.wants_frame, polled.wake_at)
    };
    let (mut studio, handle) = attached();
    assert_eq!(owed(&mut studio, 0.0), (false, None));
    handle.edit(|status| status.rate = Some(96_000));
    assert_eq!(owed(&mut studio, 1.0), (true, Some(1.0 + 0.1)));
    assert_eq!(owed(&mut studio, 2.0), (false, None));
    handle.edit(|status| status.banner = Some("lost".to_owned()));
    assert_eq!(owed(&mut studio, 3.0), (true, Some(3.0 + 0.1)));
    assert_eq!(owed(&mut studio, 4.0), (false, None));
    handle.state(S::Silent);
    assert_eq!(owed(&mut studio, 5.0), (false, None));
    handle.edit(|status| {
        status.state = S::Starting;
        status.rate = None;
        status.banner = None;
    });
    assert_eq!(owed(&mut studio, 6.0), (true, Some(6.0 + 0.1)));
    handle.edit(|status| {
        status.state = S::Running;
        status.rate = Some(48_000);
    });
    assert_eq!(owed(&mut studio, 7.0), (true, Some(7.0 + 0.1)));
    assert_eq!(owed(&mut studio, 8.0), (false, None));
}

#[test]
fn a_commit_arms_the_restart_wake_up_only_while_the_cached_state_is_failed() {
    let (mut studio, handle) = attached();
    studio.poll(0.0);
    studio.commit(Command::AddTrack {
        name: "A".to_owned(),
    });
    assert_eq!(studio.poll(0.2).wake_at, None);
    handle.state(S::Failed);
    studio.poll(0.4);
    studio.commit(Command::AddTrack {
        name: "B".to_owned(),
    });
    assert_eq!(studio.poll(0.6).wake_at, Some(0.6 + 0.1));
}

#[test]
fn the_cached_status_and_the_peaks_are_what_the_port_reported_last() {
    let (mut studio, handle) = attached();
    handle.edit(|status| {
        status.position = Tick(1_234);
        status.banner = Some("hello".to_owned());
    });
    studio.poll(0.0);
    let cached = studio.audio().unwrap();
    assert_eq!(
        (cached.position, cached.banner.as_deref()),
        (Tick(1_234), Some("hello"))
    );
    handle.edit(|status| status.position = Tick(99));
    studio.poll(0.05);
    assert_eq!(studio.audio().unwrap().position, Tick(1_234));
    assert_eq!(studio.take_peaks(), [0.25, 0.5]);
}

#[test]
fn notices_arrive_once_as_warnings_at_most_eight_per_poll_and_the_older_ones_count_as_dropped() {
    let (mut studio, handle) = attached();
    studio.poll(0.0);
    studio.take_events();
    let texts: Vec<String> = (0..12).map(|n| format!("notice {n}")).collect();
    handle.edit(|status| status.notices.clone_from(&texts));
    studio.poll(0.1);
    studio.poll(0.2);
    let kind = NoticeKind::Warning;
    let expected: Vec<StudioEvent> = texts[4..]
        .iter()
        .map(|text| StudioEvent::Notice {
            kind,
            text: text.clone(),
        })
        .collect();
    assert_eq!(studio.take_events(), expected);
    assert_eq!(studio.dropped_events(), 4);
    assert!(studio.audio().unwrap().notices.is_empty());
    handle.edit(|status| status.notices = vec!["one".to_owned()]);
    studio.poll(0.3);
    let one = StudioEvent::Notice {
        kind,
        text: "one".to_owned(),
    };
    assert_eq!(studio.take_events(), [one]);
}

#[test]
fn the_audio_state_is_an_event_only_when_it_changes() {
    let (mut studio, handle) = attached();
    let states = [
        S::Starting,
        S::Starting,
        S::Running,
        S::Running,
        S::Rebuilding,
        S::Running,
    ];
    for (step, state) in states.into_iter().enumerate() {
        handle.state(state);
        studio.poll(step as f64);
    }
    let changes = [S::Starting, S::Running, S::Rebuilding, S::Running];
    let expected: Vec<StudioEvent> = changes.into_iter().map(StudioEvent::AudioState).collect();
    assert_eq!(studio.take_events(), expected);
    handle.edit(|status| status.notices = vec!["x".to_owned()]);
    handle.state(S::Failed);
    studio.poll(10.0);
    let events = studio.take_events();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0], StudioEvent::AudioState(S::Failed));
}

#[test]
fn the_event_queue_keeps_its_bound_under_a_flood_of_notices() {
    let (mut studio, handle) = attached();
    for step in 0..100 {
        handle.edit(|status| status.notices = (0..8).map(|n| format!("{step}-{n}")).collect());
        studio.poll(f64::from(step));
    }
    let events = studio.take_events();
    assert_eq!(events.len(), 256);
    assert_eq!(studio.dropped_events(), 801 - 256);
    let last = StudioEvent::Notice {
        kind: NoticeKind::Warning,
        text: "99-7".to_owned(),
    };
    assert_eq!(events.last(), Some(&last));
}

#[test]
fn the_content_forwards_the_poll_and_is_loading_while_the_studio_wants_frames() {
    let (studio, handle) = attached();
    let mut content = Content::Workbench(Box::new(Workbench::from_studio(studio)));
    assert!(!content.loading());
    handle.edit(|status| status.playing = true);
    assert!(content.poll(0.0).wants_frame && content.loading());
    handle.edit(|status| status.playing = false);
    assert!(!content.poll(0.2).wants_frame && !content.loading());
    let chain = parse_window_args(&["--device-chain"]).unwrap();
    let mut chain = open_content(&chain).unwrap();
    assert_eq!(
        (chain.poll(1.0), chain.loading()),
        (Polled::default(), false)
    );
}
