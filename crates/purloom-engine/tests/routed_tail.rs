mod compile_common;
mod export_common;

use std::collections::BTreeMap;

use compile_common::{Studio, BUDGET};
use export_common::{bits, decode, export_faded_ok, float_settings, RATE};
use purloom_core::{
    Command, LanePoint, SendSpec, SendTap, Shape, Target, Tick, TrackId, TrackIoRoute, TrackKind,
};
use purloom_devices::ModuleRegistry;
use purloom_engine::{
    compile_sidechain_plan, compile_with_plugin_latencies, prepare_assets, BypassPolicy,
    ExportRange, ExportSettings, Tail,
};

const CONTENT: u64 = 128;

fn track(studio: &mut Studio, kind: TrackKind, parent_group: Option<TrackId>) -> TrackId {
    let id = TrackId(studio.project.next_id());
    studio.run(Command::AddTrackWithKind {
        name: format!("track {}", id.0),
        kind,
        parent_group,
    });
    id
}

fn delay(studio: &mut Studio, track: TrackId, frames: u64) {
    studio.device(
        track,
        "purloom.feedback_delay",
        1,
        true,
        &[("delay", frames as f64 / f64::from(RATE))],
    );
}

fn content(studio: &mut Studio, track: TrackId, tick: i64, filename: &str) {
    let asset = studio.float(filename, &[0.5; CONTENT as usize], 1, RATE);
    studio.clip(track, asset, tick, 0, CONTENT as i64);
}

fn export(studio: &Studio, tail: Tail) -> (u64, Vec<f32>) {
    let settings = ExportSettings {
        tail,
        ..float_settings()
    };
    let (bytes, report) = export_faded_ok(studio, RATE, &settings);
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    assert_eq!(report.sanitized, 0);
    let (spec, samples) = decode(&bytes);
    assert_eq!(report.frames, spec.frames);
    (report.frames, samples)
}

fn assert_path_tail(studio: &Studio, delay: u64) {
    let (frames, auto) = export(studio, Tail::Auto);
    let (_, reference) = export(studio, Tail::Frames(delay + 128));
    let span = 2 * delay as usize..2 * (delay + CONTENT) as usize;
    assert!(reference[span].iter().any(|x| x.abs() > 0.1));
    assert_eq!(
        frames,
        CONTENT + delay,
        "Auto must contain the last delayed stage"
    );
    assert_eq!(bits(&auto), bits(&reference[..auto.len()]));
    assert!(reference[auto.len()..].iter().all(|&x| x == 0.0));
}

#[test]
fn arrangement_auto_tail_can_pass_through_a_group_and_master() {
    let mut studio = Studio::new();
    let master = track(&mut studio, TrackKind::Master, None);
    let group = track(&mut studio, TrackKind::Group, None);
    let child = track(&mut studio, TrackKind::AudioOrInstrument, Some(group));
    content(&mut studio, child, 0, "tick.wav");
    for (bus, frames) in [(child, 4_800), (group, 6_000), (master, 7_200)] {
        delay(&mut studio, bus, frames);
    }
    assert_path_tail(&studio, 18_000);
    let range = ExportSettings {
        range: ExportRange::Ticks(Tick(0)..Tick(40)),
        ..float_settings()
    };
    let (bytes, report) = export_faded_ok(&studio, RATE, &range);
    assert_eq!(report.frames, 1_000);
    assert!(decode(&bytes).1.iter().all(|&x| x == 0.0));
}

#[test]
fn arrangement_auto_tail_uses_the_longer_parallel_send_path_not_both() {
    let mut studio = Studio::new();
    let master = track(&mut studio, TrackKind::Master, None);
    let group = track(&mut studio, TrackKind::Group, None);
    let ret = track(&mut studio, TrackKind::Return, None);
    let child = track(&mut studio, TrackKind::AudioOrInstrument, Some(group));
    content(&mut studio, child, 0, "tick.wav");
    for (bus, frames) in [
        (child, 4_800),
        (group, 3_840),
        (ret, 6_240),
        (master, 2_400),
    ] {
        delay(&mut studio, bus, frames);
    }
    studio.mix(child, 1.0, 0.0, false, true);
    send(&mut studio, child, ret, 1.0, SendTap::PostFader, true);
    assert_path_tail(&studio, 13_440);
}

fn send(
    studio: &mut Studio,
    source: TrackId,
    target: TrackId,
    gain: f32,
    tap: SendTap,
    enabled: bool,
) {
    studio.run(Command::SetTrackSends {
        id: source,
        sends: vec![SendSpec {
            target,
            gain,
            tap,
            enabled,
        }],
    });
}

#[test]
fn routed_tail_follows_pre_and_post_taps_without_changing_the_old_floor() {
    let mut studio = Studio::new();
    let group = track(&mut studio, TrackKind::Group, None);
    let ret = track(&mut studio, TrackKind::Return, None);
    let child = track(&mut studio, TrackKind::AudioOrInstrument, Some(group));
    content(&mut studio, child, 0, "tick.wav");
    delay(&mut studio, child, 4_800);
    delay(&mut studio, group, 6_000);
    delay(&mut studio, ret, 6_000);
    studio.mix(group, 1.0, 0.0, true, false);
    studio.mix(child, 0.0, 0.0, false, false);

    send(&mut studio, child, ret, 1.0, SendTap::PreFader, true);
    assert_path_tail(&studio, 10_800);
    for (gain, tap, enabled) in [
        (1.0, SendTap::PostFader, true),
        (1.0, SendTap::PreFader, false),
        (0.0, SendTap::PreFader, true),
    ] {
        send(&mut studio, child, ret, gain, tap, enabled);
        let (frames, pcm) = export(&studio, Tail::Auto);
        assert_eq!(frames, CONTENT + 6_000);
        assert!(pcm.iter().all(|&x| x == 0.0));
    }

    studio.mix(child, 1.0, 0.0, true, true);
    send(&mut studio, child, ret, 1.0, SendTap::PostFader, true);
    assert_path_tail(&studio, 10_800);
    send(&mut studio, child, ret, 1.0, SendTap::PreFader, true);
    let (frames, pcm) = export(&studio, Tail::Auto);
    assert_eq!(frames, CONTENT + 4_800);
    assert!(pcm.iter().all(|&x| x == 0.0));

    studio.mix(child, 0.0, 0.0, false, false);
    studio.run(Command::AddLane {
        target: Target::Gain(child),
        points: vec![LanePoint {
            tick: Tick(0),
            value: 1.0,
            shape: Shape::Hold,
        }],
    });
    send(&mut studio, child, ret, 1.0, SendTap::PostFader, true);
    assert_path_tail(&studio, 10_800);
}

#[test]
fn sidechain_is_not_a_tail_route_and_earlier_tails_spend_the_elapsed_time() {
    for guide_tick in [0, 400] {
        let mut studio = Studio::new();
        let group = track(&mut studio, TrackKind::Group, None);
        let child = track(&mut studio, TrackKind::AudioOrInstrument, Some(group));
        let guide = track(&mut studio, TrackKind::AudioOrInstrument, None);
        content(&mut studio, child, 0, "tick.wav");
        content(&mut studio, guide, guide_tick, "guide.wav");
        delay(&mut studio, child, 4_800);
        delay(&mut studio, group, 4_800);
        delay(&mut studio, guide, 7_200);
        studio.device(guide, "purloom.compressor", 1, true, &[]);
        studio
            .project
            .set_track_io_route(
                guide,
                Some(TrackIoRoute {
                    sidechain_source: Some(child),
                    ..TrackIoRoute::default()
                }),
            )
            .unwrap();
        let sidechains = compile_sidechain_plan(
            &studio.project,
            &ModuleRegistry::builtin(),
            BypassPolicy::LatencyPreservingBypass,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(sidechains.sidechain_routes.len(), 1);
        assert_eq!(sidechains.sidechain_routes[0].target_track, guide);

        let (frames, pcm) = export(&studio, Tail::Auto);
        let (dry, _) = export(&studio, Tail::Frames(0));
        let (_, reference) = export(&studio, Tail::Frames(14_400));
        assert_eq!(frames, dry + if guide_tick == 0 { 9_600 } else { 7_200 });
        assert!(pcm[2 * (frames - CONTENT) as usize..]
            .iter()
            .any(|x| x.abs() > 0.1));
        assert_eq!(bits(&pcm), bits(&reference[..pcm.len()]));
    }
}

#[test]
fn routed_tail_keeps_the_cap_then_adds_pdc_once() {
    let mut studio = Studio::new();
    let master = track(&mut studio, TrackKind::Master, None);
    let child = track(&mut studio, TrackKind::AudioOrInstrument, None);
    content(&mut studio, child, 0, "tick.wav");
    delay(&mut studio, child, u64::from(RATE));
    delay(&mut studio, master, u64::from(RATE));
    let mut prev = child;
    for _ in 0..10 {
        let ret = track(&mut studio, TrackKind::Return, None);
        delay(&mut studio, ret, u64::from(RATE));
        send(&mut studio, prev, ret, 1.0, SendTap::PostFader, true);
        prev = ret;
    }

    let mut store = studio.store(BUDGET);
    prepare_assets(&studio.project, &mut store, RATE).unwrap();
    let pdc = BTreeMap::from([(child.0, 137), (master.0, 41)]);
    let compiled = compile_with_plugin_latencies(
        &studio.project,
        &store,
        &ModuleRegistry::builtin(),
        RATE,
        BypassPolicy::LatencyPreservingBypass,
        &pdc,
    )
    .unwrap();
    assert_eq!(compiled.content_end as u64, CONTENT);
    assert_eq!(compiled.summary().total_latency_frames, 178);
    assert_eq!(compiled.tail_frames, 10 * u64::from(RATE) + 178);
}

fn hold(studio: &mut Studio, target: Target, value: f64) {
    studio.run(Command::AddLane {
        target,
        points: vec![LanePoint {
            tick: Tick(0),
            value,
            shape: Shape::Hold,
        }],
    });
}

#[test]
fn solo_safe_parent_and_return_lanes_follow_their_actual_post_fader_gate() {
    for kind in [TrackKind::Group, TrackKind::Return, TrackKind::Master] {
        for pan in [true, false] {
            let mut studio = Studio::new();
            let bus = track(&mut studio, kind, None);
            let child = track(
                &mut studio,
                TrackKind::AudioOrInstrument,
                (kind == TrackKind::Group).then_some(bus),
            );
            let via_send = kind == TrackKind::Return;
            if via_send {
                send(&mut studio, child, bus, 1.0, SendTap::PreFader, true);
            }
            let audio = studio.float("child.wav", &[0.5; 512], 1, RATE);
            studio.clip(child, audio, 0, 0, 512);
            studio.mix(child, if via_send { 0.0 } else { 1.0 }, 0.0, false, true);
            let expected = if pan {
                hold(&mut studio, Target::Pan(bus), -1.0);
                [0.5, 0.0]
            } else {
                hold(&mut studio, Target::Gain(bus), 0.5);
                [0.25, 0.25]
            };
            let (frames, pcm) = export(&studio, Tail::Auto);
            assert_eq!(frames, 512);
            assert_eq!(&pcm[512..514], &expected, "{kind:?}, pan {pan}");

            delay(&mut studio, child, 4_800);
            delay(&mut studio, bus, 6_000);
            let (frames, delayed) = export(&studio, Tail::Auto);
            assert_eq!(frames, 10_800 + 512);
            assert!(delayed[..21_600].iter().all(|&x| x == 0.0));
            assert_eq!(bits(&delayed[21_600..]), bits(&pcm));
            studio.mix(bus, 1.0, 0.0, true, true);
            let (_, muted) = export(&studio, Tail::Frames(12_000));
            assert!(muted.iter().all(|&x| x == 0.0), "{kind:?}, pan {pan}");
        }
    }
}

#[test]
fn constant_zero_gain_lane_does_not_extend_auto_tail() {
    for gate_parent in [true, false] {
        let mut studio = Studio::new();
        let group = track(&mut studio, TrackKind::Group, None);
        let child = track(&mut studio, TrackKind::AudioOrInstrument, Some(group));
        content(&mut studio, child, 0, "tick.wav");
        delay(&mut studio, child, 4_800);
        delay(&mut studio, group, 6_000);
        hold(
            &mut studio,
            Target::Gain(if gate_parent { group } else { child }),
            0.0,
        );
        let (frames, pcm) = export(&studio, Tail::Auto);
        assert!(pcm.iter().all(|&x| x == 0.0));
        assert_eq!(frames, CONTENT + 6_000);
    }
}

#[test]
fn solo_safe_bus_clips_are_content_not_effect_tail() {
    for kind in [TrackKind::Group, TrackKind::Return, TrackKind::Master] {
        let mut studio = Studio::new();
        let bus = track(&mut studio, kind, None);
        let solo = track(&mut studio, TrackKind::AudioOrInstrument, None);
        studio.mix(solo, 1.0, 0.0, false, true);
        let late = Tick(24_000);
        let start = studio
            .project
            .tempo_map()
            .at_rate(RATE)
            .unwrap()
            .frame_at(late) as u64;
        assert!(start > u64::from(RATE) * 10 + CONTENT);
        content(&mut studio, bus, late.0, "late.wav");
        content(&mut studio, solo, 0, "early.wav");
        let (frames, full) = export(&studio, Tail::Auto);
        assert_eq!(frames, start + CONTENT, "{kind:?}");
        assert!(full[2 * start as usize..].iter().any(|&x| x > 0.1));

        studio.mix(bus, 1.0, 0.0, true, false);
        let (frames, _) = export(&studio, Tail::Auto);
        assert_eq!(frames, CONTENT);
    }
}

#[test]
fn solo_safe_bus_errors_follow_explicit_mute() {
    use purloom_engine::{audible_errors, Diagnostic, DiagnosticKind, Subject};
    let mut studio = Studio::new();
    let group = track(&mut studio, TrackKind::Group, None);
    let child = track(&mut studio, TrackKind::AudioOrInstrument, Some(group));
    studio.mix(child, 1.0, 0.0, false, true);
    let errors = [Diagnostic::new(
        Subject::Track(group),
        DiagnosticKind::UnknownModule,
    )];
    assert_eq!(audible_errors(&studio.project, &errors).len(), 1);
    studio.mix(group, 1.0, 0.0, true, true);
    assert!(audible_errors(&studio.project, &errors).is_empty());
}
