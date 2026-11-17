mod graph_common;
mod graph_voices_common;

use graph_common::{random_sizes, SplitMix64};
use graph_voices_common::{
    all_notes_off, flat, host, instrument, link, node, notes, off, on, out, pedal, poly,
    render_mono, trigger, wire, with, Host,
};
use purloom_devices::{Event, EventKind};
use purloom_engine::FlatGraph;

fn synth(voices: u32) -> FlatGraph {
    let vca = with(with(node(3, "vt.vca"), "rel", 0.998), "tail", 2_000.0 / 1e6);
    let bend = with(node(4, "vt.csrc"), "v", 0.125);
    flat(
        vec![
            poly(1, voices),
            node(2, "vt.sine"),
            vca,
            bend,
            node(5, "vt.sum"),
            with(node(6, "vt.glob"), "g", 0.125),
        ],
        vec![
            notes(1, 1, "ev"),
            link(2, (1, "pitch"), (2, "pitch")),
            link(3, (2, "out"), (3, "in")),
            link(4, (1, "gate"), (3, "gate")),
            wire(5, (Some(4), "out"), (Some(3), "amp"), -0.25),
            link(6, (3, "out"), (5, "in")),
            link(7, (5, "out"), (6, "in")),
            out(8, 6),
        ],
    )
}

fn passage(seed: u64, rate: u32) -> Vec<Event> {
    let mut rng = SplitMix64(seed);
    let second = i64::from(rate);
    let mut events = Vec::new();
    for id in 1..=36u64 {
        let start = rng.below(5 * second as u64 / 2) as i64;
        events.push(on(start, id, 40 + rng.below(40) as u8));
        let length = second / 20 + rng.below(6 * second as u64 / 5) as i64;
        if rng.below(5) != 0 {
            events.push(off(start + length, id));
        }
    }
    for at in [second / 2, second, 2 * second] {
        events.push(pedal(at + rng.below(500) as i64, true));
        events.push(pedal(at + 2_000 + rng.below(9_000) as i64, false));
    }
    events.push(trigger(second));
    events.push(all_notes_off(14 * second / 5));
    events.sort_by_key(|e| e.frame);
    events
}

fn exact(size: usize, frames: usize) -> Vec<usize> {
    let mut sizes = vec![size; frames / size];
    if frames % size > 0 {
        sizes.push(frames % size);
    }
    sizes
}

fn single_frames_near(events: &[Event], frames: usize) -> Vec<usize> {
    const REACH: i64 = 48;
    let near = |at: i64| events.iter().any(|e| (e.frame - at).abs() <= REACH);
    let (mut sizes, mut at) = (Vec::new(), 0i64);
    while at < frames as i64 {
        let next = (events.iter())
            .map(|e| e.frame - REACH)
            .filter(|start| *start > at)
            .min();
        let room = next.map_or(512, |start| (start - at).min(512));
        let size = if near(at) { 1 } else { room };
        let size = size.min(frames as i64 - at);
        sizes.push(size as usize);
        at += size;
    }
    sizes
}

fn render(
    graph: &FlatGraph,
    rate: u32,
    events: &[Event],
    sizes: &[usize],
) -> (Vec<[f32; 2]>, Host) {
    let mut host = host(graph, rate);
    let frames = 3 * rate as usize;
    let out = host.render(&vec![[0.0; 2]; frames], events, sizes);
    (out, host)
}

fn resumed(mut host: Host, old: &Host) -> Host {
    (host.frame, host.timeline, host.restart) = (old.frame, old.timeline, false);
    host
}

fn partitions_agree(rate: u32, seed: u64) {
    let (frames, graph, events) = (3 * rate as usize, synth(6), passage(seed, rate));
    let blocks = vec![512; frames.div_ceil(512)];
    let (reference, host) = render(&graph, rate, &events, &blocks);
    assert!(
        reference == render(&graph, rate, &events, &blocks).0,
        "two plans of one graph differ"
    );
    let stats = host.plan.stats();
    assert!(
        stats.steals > 3 && stats.max_active_voices == 6,
        "{stats:?}"
    );
    assert!(reference.iter().filter(|s| s[0] != 0.0).count() > frames / 2);
    let second = rate as usize;
    let mut partitions: Vec<Vec<usize>> = [7, 32, 64]
        .into_iter()
        .map(|size| exact(size, frames))
        .collect();
    partitions.push(random_sizes(0x5eed_0000 + seed, frames, frames));
    partitions.push(single_frames_near(&events, frames));
    if rate == 44_100 {
        partitions.push(vec![1; second]);
    }
    for sizes in partitions {
        let (heard, _) = render(&graph, rate, &events, &sizes);
        let same = heard
            .iter()
            .zip(&reference)
            .map(|(a, b)| a.map(f32::to_bits) == b.map(f32::to_bits));
        assert!(
            same.clone().all(|same| same),
            "rate {rate}, first size {:?}",
            sizes.first()
        );
        assert_eq!(heard.len(), sizes.iter().sum::<usize>());
    }
}

#[test]
fn output_is_bit_identical_for_every_host_block_partition_at_44100() {
    partitions_agree(44_100, 1);
}

#[test]
fn output_is_bit_identical_for_every_host_block_partition_at_48000() {
    partitions_agree(48_000, 2);
}

#[test]
fn output_is_bit_identical_for_every_host_block_partition_at_96000() {
    partitions_agree(96_000, 3);
}

#[test]
fn seek_and_wrap_release_voices_and_the_restarted_plan_equals_a_fresh_plan_once_tails_end() {
    let graph = instrument(poly(1, 3), 0.9, 2_000.0);
    for target in [0i64, 7_000] {
        let mut kept = host(&graph, 48_000);
        render_mono(
            &mut kept,
            &[pedal(5, true), on(0, 1, 60), on(10, 2, 64)],
            3_000,
            500,
        );
        kept.seek(target);
        let events = [on(target + 400, 9, 70), off(target + 900, 9)];
        let after = render_mono(&mut kept, &events, 1_500, 250);
        let mut fresh = host(&graph, 48_000);
        fresh.seek(target);
        let expected = render_mono(&mut fresh, &events, 1_500, 250);
        assert!(
            after[0] != 0.0 && after[0] != expected[0],
            "tails continue after the seek"
        );
        assert!(after[..300].iter().zip(&expected).any(|(a, b)| a != b));
        assert!(after[300..]
            .iter()
            .zip(&expected[300..])
            .all(|(a, b)| a.to_bits() == b.to_bits()));
    }
}

#[test]
fn release_all_equals_a_note_off_for_every_held_voice_at_the_next_block() {
    let graph = instrument(poly(1, 4), 0.95, 300.0);
    let held = [on(0, 1, 60), on(5, 2, 64), on(9, 3, 67)];
    let mut released = host(&graph, 48_000);
    render_mono(&mut released, &held, 1_000, 250);
    released.plan.release_all();
    let a = render_mono(&mut released, &[], 1_000, 250);
    let mut offs = host(&graph, 48_000);
    let all: Vec<Event> = held
        .iter()
        .copied()
        .chain([off(1_000, 1), off(1_000, 2), off(1_000, 3)])
        .collect();
    let b = render_mono(&mut offs, &all, 2_000, 250);
    assert!(a[0] != 0.0 && a[900] == 0.0);
    assert!(a
        .iter()
        .zip(&b[1_000..])
        .all(|(x, y)| x.to_bits() == y.to_bits()));
}

#[test]
fn adopt_keeps_sounding_notes_bit_equal_to_the_plan_that_kept_running() {
    let rate = 48_000;
    let mut events = passage(5, rate);
    events.retain(|e| e.kind != EventKind::Sustain);
    let held = [
        on(46_000, 900, 61),
        pedal(47_000, true),
        off(50_000, 900),
        pedal(60_000, false),
    ];
    events.extend(held);
    events.sort_by_key(|e| e.frame);
    let sizes = vec![480; 100];
    let mut kept = host(&synth(6), rate);
    let first = kept.render(&vec![[0.0; 2]; 48_000], &events, &sizes);
    assert!(first.iter().any(|s| s[0] != 0.0));
    let mut swapped = host(&synth(6), rate);
    swapped.plan.adopt(&mut kept.plan);
    let (mut swapped, mut cold) = (
        resumed(swapped, &kept),
        resumed(host(&synth(6), rate), &kept),
    );
    let rest = vec![480; 200];
    let input = vec![[0.0; 2]; 96_000];
    let a = kept.render(&input, &events, &rest);
    let b = swapped.render(&input, &events, &rest);
    let c = cold.render(&input, &events, &rest);
    assert!(a
        .iter()
        .zip(&b)
        .all(|(x, y)| x.map(f32::to_bits) == y.map(f32::to_bits)));
    assert!(a.iter().zip(&c).any(|(x, y)| x[0] != y[0]));
}

#[test]
fn adopting_between_different_voice_counts_keeps_the_common_voices_sounding() {
    let events = [on(0, 1, 60), on(0, 2, 64), on(0, 3, 67)];
    for (from, to) in [(6, 3), (3, 12)] {
        let mut old = host(&synth(from), 48_000);
        render_mono(&mut old, &events, 960, 480);
        let mut new = host(&synth(to), 48_000);
        new.plan.adopt(&mut old.plan);
        let mut new = resumed(new, &old);
        let heard = render_mono(&mut new, &[], 480, 480);
        let kept = render_mono(&mut old, &[], 480, 480);
        assert!(kept.iter().any(|x| *x != 0.0));
        assert!(heard
            .iter()
            .zip(&kept)
            .all(|(a, b)| a.to_bits() == b.to_bits()));
    }
}

#[test]
fn a_stolen_or_reused_voice_sounds_exactly_like_a_fresh_one() {
    let graph = synth(1);
    let run = |events: &[Event]| render_mono(&mut host(&graph, 48_000), events, 9_000, 500);
    let stolen = run(&[on(0, 1, 60), on(500, 2, 72)]);
    let reused = run(&[on(0, 1, 60), off(200, 1), on(6_000, 2, 72)]);
    for (heard, start) in [(stolen, 564), (reused, 6_000)] {
        let fresh = run(&[on(start as i64, 2, 72)]);
        assert!(fresh[start + 100] != 0.0);
        let same = heard[start..].iter().zip(&fresh[start..]);
        assert!(
            same.clone().all(|(a, b)| a.to_bits() == b.to_bits()),
            "from {start}"
        );
    }
}
