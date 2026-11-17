mod common;

use std::sync::Arc;

use common::*;
use purloom_audio_io::Pcm;
use purloom_engine::{
    ClipMap, PlanBus, PlanClip, PlanError, RenderPlan, MAX_OVERLAP, MAX_PLAN_FRAMES,
};

fn silent_mono(frames: usize) -> Arc<Pcm> {
    mono(&vec![0.0; frames])
}

fn map_of(clips: &[PlanClip]) -> Result<ClipMap, PlanError> {
    ClipMap::build(clips)
}

fn brute_force(clips: &[PlanClip], frame: i64) -> Vec<u32> {
    clips
        .iter()
        .enumerate()
        .filter(|(_, clip)| clip.start <= frame && frame < clip.start + clip.frames as i64)
        .map(|(index, _)| index as u32)
        .collect()
}

#[test]
fn an_empty_bus_has_one_empty_interval() {
    let map = map_of(&[]).unwrap();
    assert_eq!(
        (map.intervals(), map.entries(), map.max_active()),
        (1, 0, 0)
    );
    assert!(map.bounds().is_empty());
    for frame in [i64::MIN, -1, 0, 1, i64::MAX] {
        assert!(map.active_at(frame).is_empty(), "{frame}");
    }
}

#[test]
fn a_clip_covers_its_first_frame_and_not_its_end() {
    let pcm = silent_mono(20);
    let clips = [clip(&pcm, 10, 0, 5)];
    let map = map_of(&clips).unwrap();
    assert_eq!(map.bounds(), &[10, 15]);
    assert!(map.active_at(9).is_empty());
    assert_eq!(map.active_at(10), &[0]);
    assert_eq!(map.active_at(14), &[0]);
    assert!(map.active_at(15).is_empty());
    assert_eq!(
        (map.intervals(), map.entries(), map.max_active()),
        (3, 1, 1)
    );
}

#[test]
fn abutting_clips_hand_over_on_the_same_frame() {
    let pcm = silent_mono(20);
    let clips = [clip(&pcm, 0, 0, 10), clip(&pcm, 10, 10, 10)];
    let map = map_of(&clips).unwrap();
    assert_eq!(map.bounds(), &[0, 10, 20]);
    assert_eq!(map.active_at(9), &[0]);
    assert_eq!(map.active_at(10), &[1]);
    assert_eq!(map.active_at(19), &[1]);
    assert!(map.active_at(20).is_empty());
    assert_eq!(
        (map.intervals(), map.entries(), map.max_active()),
        (4, 2, 1)
    );
}

#[test]
fn active_lists_follow_a_brute_force_scan() {
    let pcm = silent_mono(100);
    for seed in 1..=12 {
        let mut rng = Rng::new(seed);
        let clips: Vec<PlanClip> = (0..60)
            .map(|_| {
                let frames = 1 + rng.below(60) as u64;
                let pcm_start = rng.below(41) as u64;
                clip(&pcm, rng.below(400) as i64, pcm_start, frames)
            })
            .collect();
        let depth = (-5..470)
            .map(|frame| brute_force(&clips, frame).len())
            .max()
            .unwrap();
        assert!(
            (2..=MAX_OVERLAP).contains(&depth),
            "seed {seed}: depth {depth}"
        );
        let map = map_of(&clips).unwrap();
        for frame in -5..470 {
            assert_eq!(
                map.active_at(frame),
                brute_force(&clips, frame),
                "seed {seed}, frame {frame}"
            );
        }
        assert_eq!(map.max_active(), depth, "seed {seed}");
        let mut bounds: Vec<i64> = clips
            .iter()
            .flat_map(|c| [c.start, c.start + c.frames as i64])
            .collect();
        bounds.sort_unstable();
        bounds.dedup();
        assert_eq!(map.bounds(), bounds.as_slice(), "seed {seed}");
        assert_eq!(map.intervals(), bounds.len() + 1);
        let entries: usize = (-5..470)
            .filter(|frame| *frame == -5 || bounds.contains(frame))
            .map(|frame| brute_force(&clips, frame).len())
            .sum();
        assert_eq!(map.entries(), entries, "seed {seed}");
    }
}

#[test]
fn active_lists_are_in_clip_order_not_start_order() {
    let pcm = silent_mono(100);
    let clips = [
        clip(&pcm, 50, 0, 30),
        clip(&pcm, 10, 0, 60),
        clip(&pcm, 55, 0, 5),
    ];
    let map = map_of(&clips).unwrap();
    assert_eq!(map.active_at(20), &[1]);
    assert_eq!(map.active_at(52), &[0, 1]);
    assert_eq!(map.active_at(57), &[0, 1, 2]);
    assert_eq!(map.active_at(65), &[0, 1]);
    assert_eq!(map.active_at(72), &[0]);
}

#[test]
fn sixteen_overlapping_clips_are_allowed_and_seventeen_are_not() {
    let pcm = silent_mono(40);
    let stack =
        |count: usize| -> Vec<PlanClip> { (0..count).map(|_| clip(&pcm, 5, 0, 30)).collect() };
    let map = map_of(&stack(16)).unwrap();
    assert_eq!(map.max_active(), 16);
    assert_eq!(map.active_at(5), (0..16).collect::<Vec<u32>>().as_slice());
    assert_eq!(map_of(&stack(17)).err(), Some(PlanError::BusOverlap));
    assert_eq!(map_of(&stack(40)).err(), Some(PlanError::BusOverlap));
}

#[test]
fn the_overlap_limit_counts_clips_sounding_on_one_frame() {
    let pcm = silent_mono(40);
    let staggered = |count: usize, length: u64| -> Vec<PlanClip> {
        (0..count)
            .map(|index| clip(&pcm, index as i64, 0, length))
            .collect()
    };
    assert_eq!(map_of(&staggered(17, 16)).unwrap().max_active(), 16);
    assert_eq!(
        map_of(&staggered(17, 17)).err(),
        Some(PlanError::BusOverlap)
    );
    assert_eq!(map_of(&staggered(30, 16)).unwrap().max_active(), 16);
    let mut handover: Vec<PlanClip> = (0..16).map(|_| clip(&pcm, 0, 0, 10)).collect();
    handover.push(clip(&pcm, 10, 0, 10));
    let map = map_of(&handover).unwrap();
    assert_eq!(map.max_active(), 16);
    assert_eq!(map.active_at(10), &[16]);
}

#[test]
fn clip_ranges_are_checked_against_the_audio_and_the_timeline() {
    let pcm = silent_mono(100);
    let ok =
        |start: i64, pcm_start: u64, frames: u64| map_of(&[clip(&pcm, start, pcm_start, frames)]);
    assert!(ok(0, 0, 100).is_ok());
    assert!(ok(0, 90, 10).is_ok());
    assert!(ok(7, 99, 1).is_ok());
    for (start, pcm_start, frames) in [
        (0, 0, 0),
        (0, 91, 10),
        (0, 0, 101),
        (0, 100, 1),
        (0, u64::MAX, 1),
        (0, 1, u64::MAX),
        (-1, 0, 10),
        (i64::MIN, 0, 10),
        (MAX_PLAN_FRAMES, 0, 1),
        (MAX_PLAN_FRAMES - 10, 0, 11),
        (i64::MAX, 0, 1),
    ] {
        assert_eq!(
            ok(start, pcm_start, frames).err(),
            Some(PlanError::ClipRange),
            "start {start}, pcm_start {pcm_start}, frames {frames}"
        );
    }
    assert!(ok(MAX_PLAN_FRAMES - 10, 0, 10).is_ok());
    assert!(ok(MAX_PLAN_FRAMES - 1, 0, 1).is_ok());
}

#[test]
fn stereo_ranges_count_frames_and_not_samples() {
    let pcm = stereo(&[0.0; 10], &[0.0; 10]);
    assert!(map_of(&[clip(&pcm, 0, 4, 6)]).is_ok());
    assert_eq!(
        map_of(&[clip(&pcm, 0, 4, 7)]).err(),
        Some(PlanError::ClipRange)
    );
    assert_eq!(
        map_of(&[clip(&pcm, 0, 10, 1)]).err(),
        Some(PlanError::ClipRange)
    );
}

#[test]
fn audio_that_disagrees_with_its_own_header_is_judged_by_the_smaller_length() {
    let samples = || -> Box<[f32]> { vec![0.0; 10].into() };
    let more_samples_than_frames = Arc::new(Pcm {
        channels: 1,
        frames: 5,
        samples: samples(),
    });
    assert!(map_of(&[clip(&more_samples_than_frames, 0, 0, 5)]).is_ok());
    assert_eq!(
        map_of(&[clip(&more_samples_than_frames, 0, 0, 6)]).err(),
        Some(PlanError::ClipRange)
    );
    let more_frames_than_samples = Arc::new(Pcm {
        channels: 1,
        frames: 1000,
        samples: samples(),
    });
    assert!(map_of(&[clip(&more_frames_than_samples, 0, 0, 10)]).is_ok());
    assert_eq!(
        map_of(&[clip(&more_frames_than_samples, 0, 0, 11)]).err(),
        Some(PlanError::ClipRange)
    );
    let three_channels = Arc::new(Pcm {
        channels: 3,
        frames: 3,
        samples: vec![0.0; 9].into(),
    });
    assert_eq!(
        map_of(&[clip(&three_channels, 0, 0, 1)]).err(),
        Some(PlanError::ClipRange)
    );
    let no_channels = Arc::new(Pcm {
        channels: 0,
        frames: 3,
        samples: vec![0.0; 9].into(),
    });
    assert_eq!(
        map_of(&[clip(&no_channels, 0, 0, 1)]).err(),
        Some(PlanError::ClipRange)
    );
}

#[test]
fn a_bus_whose_map_belongs_to_other_clips_is_refused() {
    let pcm = silent_mono(40);
    let clips: Box<[PlanClip]> = vec![clip(&pcm, 0, 0, 10), clip(&pcm, 20, 0, 10)].into();
    let other = [clip(&pcm, 0, 0, 10), clip(&pcm, 21, 0, 10)];
    let literal = |clips: Box<[PlanClip]>, map: ClipMap| {
        let mut bus = PlanBus::new(1, Vec::new(), Vec::new(), [1.0, 1.0]).unwrap();
        bus.clips = clips;
        bus.map = map;
        bus
    };
    let good = literal(clips.clone(), map_of(&clips).unwrap());
    assert!(RenderPlan::empty().with_buses(RATE, vec![good]).is_ok());
    let mismatched = literal(clips.clone(), map_of(&other).unwrap());
    assert_eq!(
        RenderPlan::empty().with_buses(RATE, vec![mismatched]).err(),
        Some(PlanError::ClipRange)
    );
    let empty_map = literal(clips, map_of(&[]).unwrap());
    assert_eq!(
        RenderPlan::empty().with_buses(RATE, vec![empty_map]).err(),
        Some(PlanError::ClipRange)
    );
}

#[test]
fn a_literal_bus_cannot_smuggle_in_clips_that_the_map_would_refuse() {
    let pcm = silent_mono(40);
    let literal = |clips: Vec<PlanClip>| {
        let mut bus = PlanBus::new(1, Vec::new(), Vec::new(), [1.0, 1.0]).unwrap();
        bus.clips = clips.into();
        bus
    };
    let too_deep: Vec<PlanClip> = (0..17).map(|_| clip(&pcm, 0, 0, 10)).collect();
    assert_eq!(
        RenderPlan::empty()
            .with_buses(RATE, vec![literal(too_deep)])
            .err(),
        Some(PlanError::BusOverlap)
    );
    let beyond_audio = vec![clip(&pcm, 0, 35, 10)];
    assert_eq!(
        RenderPlan::empty()
            .with_buses(RATE, vec![literal(beyond_audio)])
            .err(),
        Some(PlanError::ClipRange)
    );
}

#[test]
fn disjoint_clips_cost_one_entry_each() {
    let pcm = silent_mono(8);
    let clips: Vec<PlanClip> = (0..1000)
        .map(|index| clip(&pcm, index * 16, 0, 8))
        .collect();
    let map = map_of(&clips).unwrap();
    assert_eq!(map.bounds().len(), 2000);
    assert_eq!(
        (map.intervals(), map.entries(), map.max_active()),
        (2001, 1000, 1)
    );
    assert_eq!(map.active_at(16 * 999 + 7), &[999]);
    assert!(map.active_at(16 * 999 + 8).is_empty());
}

#[test]
fn the_map_never_holds_more_than_the_limit_per_interval() {
    let pcm = silent_mono(100);
    let mut rng = Rng::new(77);
    let mut clips = Vec::new();
    for index in 0..400 {
        clips.push(clip(&pcm, (index / 2) * 5, 0, 1 + rng.below(100) as u64));
        if map_of(&clips).is_err() {
            clips.pop();
        }
    }
    let map = map_of(&clips).unwrap();
    assert!(clips.len() > 100);
    assert!(map.max_active() <= MAX_OVERLAP);
    assert!(map.entries() <= MAX_OVERLAP * map.intervals());
}

#[test]
fn building_the_same_clips_twice_gives_equal_maps() {
    let pcm = silent_mono(100);
    let clips = [
        clip(&pcm, 3, 0, 40),
        clip(&pcm, 10, 5, 20),
        clip(&pcm, 10, 0, 7),
    ];
    assert_eq!(map_of(&clips).unwrap(), map_of(&clips).unwrap());
    let reordered = [clips[1].clone(), clips[0].clone(), clips[2].clone()];
    assert_ne!(map_of(&clips).unwrap(), map_of(&reordered).unwrap());
}
