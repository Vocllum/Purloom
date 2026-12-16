mod compile_common;

use compile_common::{build, Studio, BUDGET};
use purloom_core::{Command, LanePoint, Shape, Target, Tick, TrackId, TrackKind};
use purloom_engine::{audible, BusMix, Engine, EngineConfig, LaneSlot, Processor, RenderPlan};

const RATE: u32 = 48_000;
const SOURCE_FRAMES: usize = 8192;
const SETTLE: usize = 1024;

fn make_group(solo_child: bool) -> (Studio, TrackId) {
    let mut studio = Studio::new();
    let group = TrackId(studio.project.next_id());
    studio.run(Command::AddTrackWithKind {
        name: "Group".into(),
        kind: TrackKind::Group,
        parent_group: None,
    });
    let child = TrackId(studio.project.next_id());
    studio.run(Command::AddTrackWithKind {
        name: "Child".into(),
        kind: TrackKind::AudioOrInstrument,
        parent_group: Some(group),
    });
    let audio = studio.float("constant.wav", &[0.5; SOURCE_FRAMES], 1, RATE);
    studio.clip(child, audio, 0, 0, SOURCE_FRAMES as i64);
    studio.mix(child, 1.0, 0.0, false, solo_child);
    (studio, group)
}

fn add_lane(studio: &mut Studio, target: Target, points: &[(i64, f64, Shape)]) {
    studio.run(Command::AddLane {
        target,
        points: points
            .iter()
            .map(|&(tick, value, shape)| LanePoint {
                tick: Tick(tick),
                value,
                shape,
            })
            .collect(),
    });
}

fn plan(studio: &Studio) -> RenderPlan {
    build(&studio.project, &mut studio.store(BUDGET), RATE).plan
}

fn play(studio: &Studio) -> (Engine, Processor) {
    let (mut engine, processor) = Engine::new(EngineConfig::new(RATE), plan(studio)).unwrap();
    engine.play().unwrap();
    (engine, processor)
}

fn render(processor: &mut Processor, frames: usize) -> Vec<f32> {
    let mut buffer = vec![0.; frames * 2];
    processor.process(&mut buffer);
    buffer
}

fn last(samples: &[f32]) -> [f32; 2] {
    samples[samples.len() - 2..].try_into().unwrap()
}

#[test]
fn live_fader_update_keeps_parent_pan_automation_when_child_is_soloed() {
    let (mut studio, group) = make_group(true);
    add_lane(&mut studio, Target::Pan(group), &[(0, -1.0, Shape::Hold)]);
    let (mut engine, mut processor) = play(&studio);
    let initial = last(&render(&mut processor, SETTLE));

    engine
        .set_bus_mix(
            group.0,
            BusMix {
                gain: 0.5,
                pan: 0.0,
                audible: audible(true, false, false),
            },
        )
        .unwrap();
    let edited = last(&render(&mut processor, SETTLE));
    assert_eq!([initial, edited], [[0.5, 0.0], [0.25, 0.0]]);
}

#[test]
fn deleting_the_final_parent_lane_restores_its_manual_fader() {
    let (mut studio, group) = make_group(false);
    add_lane(&mut studio, Target::Gain(group), &[(0, 0.25, Shape::Hold)]);
    let (mut engine, mut processor) = play(&studio);
    assert_eq!(last(&render(&mut processor, SETTLE)), [0.125; 2]);

    engine.swap_lanes(group.0, LaneSlot::Gain, None).unwrap();
    assert_eq!(last(&render(&mut processor, SETTLE)), [0.5; 2]);
}

#[test]
fn whole_plan_swap_does_not_restart_unchanged_parent_automation() {
    let (mut studio, group) = make_group(false);
    add_lane(
        &mut studio,
        Target::Gain(group),
        &[(0, 0.125, Shape::Linear), (600, 0.75, Shape::Linear)],
    );
    let (_keep, mut reference) = play(&studio);
    let (mut edit, mut observed) = play(&studio);
    assert_eq!(
        render(&mut observed, SETTLE),
        render(&mut reference, SETTLE)
    );

    studio.track();
    edit.swap_plan(plan(&studio)).unwrap();
    let expected = render(&mut reference, SETTLE);
    let output = render(&mut observed, SETTLE);
    assert_ne!(expected[0], expected[SETTLE * 2 - 2]);
    let mismatch = output
        .iter()
        .zip(&expected)
        .enumerate()
        .find(|(_, (a, b))| a.to_bits() != b.to_bits());
    assert_eq!(mismatch, None);
}
