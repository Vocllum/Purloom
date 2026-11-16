mod editor_common;
mod studio_stream;
mod workbench_common;

use std::path::PathBuf;

use purloom_app::studio::{EventQueue, NoticeKind, Services, Studio, StudioEvent, EVENT_LIMIT};
use purloom_app::AppAction;
use studio_stream::{arrangement, context, open, random_project, Dice, ACTIONS, SEEDS};

fn notice(n: usize) -> StudioEvent {
    let kind = NoticeKind::Info;
    StudioEvent::Notice {
        kind,
        text: n.to_string(),
    }
}

#[test]
fn events_leave_in_the_order_they_arrived_and_only_once() {
    let mut queue = EventQueue::default();
    let folder = PathBuf::from("a");
    let sent = vec![
        notice(0),
        StudioEvent::Opened { folder },
        StudioEvent::Saved,
        StudioEvent::ImportFinished {
            added: 2,
            skipped: 1,
        },
        StudioEvent::ExportCancelled,
        StudioEvent::ExportFailed(vec!["disk full".into()]),
        notice(1),
    ];
    sent.iter().cloned().for_each(|event| queue.push(event));
    assert_eq!(queue.take(), sent);
    assert!(queue.take().is_empty());
    assert_eq!(queue.dropped(), 0);
}

#[test]
fn a_full_queue_drops_the_oldest_and_counts_every_loss_across_takes() {
    assert_eq!(EVENT_LIMIT, 256);
    let mut queue = EventQueue::default();
    (0..256).for_each(|n| queue.push(notice(n)));
    assert_eq!(queue.dropped(), 0);
    (256..300).for_each(|n| queue.push(notice(n)));
    assert_eq!(queue.dropped(), 44);
    let kept = queue.take();
    assert_eq!(kept.len(), 256);
    assert_eq!(
        (kept.first(), kept.last()),
        (Some(&notice(44)), Some(&notice(299)))
    );
    (0..257).for_each(|n| queue.push(notice(n)));
    assert_eq!((queue.take().len(), queue.dropped()), (256, 45));
}

#[test]
fn a_studio_queues_no_event_until_a_slice_produces_one() {
    let pool: Vec<AppAction> = ACTIONS
        .into_iter()
        .filter(|action| *action != AppAction::SaveProject)
        .collect();
    for seed in SEEDS {
        let mut dice = Dice(seed);
        let mut studio = open(random_project(&mut dice));
        for _ in 0..60 {
            let act = arrangement(&mut dice, studio.project());
            studio.apply(act, context());
            studio.perform(dice.pick(&pool), context());
        }
        let mut empty = Studio::empty(Services::headless());
        empty.commit_rename("x".into());
        for studio in [&mut studio, &mut empty] {
            assert!(studio.take_events().is_empty(), "{seed}");
            assert_eq!(studio.dropped_events(), 0);
        }
    }
}
