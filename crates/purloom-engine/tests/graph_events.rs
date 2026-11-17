mod graph_common;

use graph_common::{
    bits, build, flat, node, noise, note_on, registry, silence, to_out, wire, Host, ROOT,
};
use purloom_engine::{FlatGraph, ROOT_AUDIO_OUT, ROOT_NOTES};

#[test]
fn an_event_stamped_ahead_cuts_the_segment_of_its_consumer_at_its_frame() {
    let later = bits(0.5);
    let wires = [
        vec![wire(1, (Some(later), "out"), (Some(2), "ev"), 1.0)],
        to_out(2, 2, "out"),
    ];
    let nodes = vec![node(later, "test.later"), node(2, "test.gate")];
    let graph = flat(nodes, wires.concat());
    let out = build(&graph, &registry(), 48_000).render(&silence(96), &[], &[96]);
    assert!(out
        .iter()
        .enumerate()
        .all(|(n, s)| s[0] == if n < 40 { 0.0 } else { 0.5 }));
}

fn gate_graph() -> FlatGraph {
    flat(
        vec![node(1, "test.gate")],
        vec![
            wire(1, (ROOT, ROOT_NOTES), (Some(1), "ev"), 1.0),
            wire(2, (Some(1), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
        ],
    )
}

#[test]
fn an_event_older_than_the_block_is_heard_at_once_and_one_past_its_end_waits() {
    let mut host = build(&gate_graph(), &registry(), 48_000);
    host.seek(100);
    let (mut l, mut r) = (vec![0.0f32; 64], vec![0.0f32; 64]);
    host.block(
        &mut l,
        &mut r,
        &[note_on(-50, 60, 0.5), note_on(164, 60, 0.25)],
    );
    assert!(l.iter().all(|x| *x == 0.5));
    host.block(&mut l, &mut r, &[note_on(164, 60, 0.25)]);
    assert!(l.iter().all(|x| *x == 0.25));
}

#[test]
fn a_restart_and_release_all_drop_the_events_still_waiting_without_counting_them() {
    let emit = bits(0.5);
    let graph = flat(
        vec![
            node(1, "test.evcount"),
            node(2, "test.cprobe"),
            node(emit, "test.emit"),
            node(4, "test.gate"),
        ],
        vec![
            wire(1, (ROOT, ROOT_NOTES), (Some(1), "ev"), 1.0),
            wire(2, (Some(1), "count"), (Some(2), "c"), 1.0),
            wire(3, (Some(2), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
            wire(4, (Some(emit), "out"), (Some(4), "ev"), 1.0),
        ],
    );
    let played = |clear: fn(&mut Host)| {
        let mut host = build(&graph, &registry(), 48_000);
        let (mut l, mut r) = (vec![0.0f32; 10], vec![0.0f32; 10]);
        host.block(&mut l, &mut r, &[note_on(5, 60, 1.0)]);
        clear(&mut host);
        let out = host.render(&noise(1, 100), &[], &[100]);
        (out, host.plan.stats().dropped_events)
    };
    let clears: [fn(&mut Host); 2] = [|host| host.seek(10), |host| host.plan.release_all()];
    for clear in clears {
        let (silent, dropped) = played(clear);
        assert!(silent.iter().all(|s| *s == [0.0; 2]) && dropped == 0);
    }
    assert!(played(|_| {}).0.iter().any(|s| s[0] > 0.5));
}

#[test]
fn events_from_several_wires_meet_in_wire_order_when_their_frames_tie() {
    let (quiet, loud) = (
        graph_common::bits(0.25),
        graph_common::bits(0.75) | (1 << 32),
    );
    let level = |quiet_wire, loud_wire| {
        let graph = flat(
            vec![
                node(quiet, "test.emit"),
                node(loud, "test.emit"),
                node(3, "test.gate"),
            ],
            vec![
                wire(quiet_wire, (Some(quiet), "out"), (Some(3), "ev"), 1.0),
                wire(loud_wire, (Some(loud), "out"), (Some(3), "ev"), 1.0),
                wire(30, (Some(3), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
            ],
        );
        let out = build(&graph, &registry(), 48_000).render(&noise(2, 96), &[], &[96]);
        out[95][0]
    };
    assert_eq!((level(10, 20), level(20, 10)), (0.75, 0.25));
}
