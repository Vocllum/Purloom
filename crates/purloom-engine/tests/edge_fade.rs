mod common;
mod compile_common;
mod export_common;

use std::sync::Arc;

use common::{bits, bus, clip, left, mono, noise, plan, render, render_with, right, stereo, Rng};
use compile_common::{channel, constant_stereo, Studio, Synthetic};
use export_common::{decode, export_faded_ok, float_settings, RATE};
use purloom_audio_io::Pcm;
use purloom_devices::ModuleRegistry;
use purloom_engine::{
    compile_with_edge_fade, PlanBus, PlanClip, PlanError, RenderPlan, EDGE_FADE_MS,
};

fn faded(pcm: &Arc<Pcm>, start: i64, frames: u64, fade_in: u32, fade_out: u32) -> PlanClip {
    PlanClip {
        fade_in,
        fade_out,
        ..clip(pcm, start, 0, frames)
    }
}

fn unity(clips: Vec<PlanClip>) -> RenderPlan {
    plan(vec![bus(1, clips, [1.0, 1.0])])
}

fn gain(index: u64, frames: u64, fade_in: u64, fade_out: u64) -> f32 {
    if index < fade_in {
        index as f32 / fade_in as f32
    } else if index + fade_out >= frames {
        (frames - 1 - index) as f32 / fade_out as f32
    } else {
        1.0
    }
}

fn fades_of(world: &mut Synthetic) -> (u32, u32) {
    let compiled = world.compile(true);
    let clip = &compiled.plan.buses()[0].clips[0];
    (clip.fade_in, clip.fade_out)
}

#[test]
fn the_ramp_starts_at_zero_rises_linearly_to_one_and_mirrors_at_the_end() {
    let pcm = stereo(&[1.0; 40], &[0.5; 40]);
    let out = render(unity(vec![faded(&pcm, 4, 40, 8, 8)]), 60, 16);
    let mut expected = vec![0.0_f32; 4];
    expected.extend([0.0, 0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.875]);
    expected.extend([1.0; 24]);
    expected.extend([0.875, 0.75, 0.625, 0.5, 0.375, 0.25, 0.125, 0.0]);
    expected.extend([0.0; 16]);
    let halved: Vec<f32> = expected.iter().map(|g| g * 0.5).collect();
    assert_eq!(bits(&left(&out)), bits(&expected));
    assert_eq!(bits(&right(&out)), bits(&halved));
}

#[test]
fn random_plans_match_a_frame_by_frame_model_at_every_block_size() {
    for seed in 0..150_u64 {
        let mut random = Rng::new(seed + 1);
        let source = noise(2 * 400, seed);
        let is_mono = random.below(2) == 0;
        let pcm = if is_mono {
            mono(&source[..400])
        } else {
            stereo(&source[..400], &source[400..])
        };
        let clips: Vec<PlanClip> = (0..1 + random.below(6))
            .map(|_| {
                let frames = 1 + random.below(120) as u64;
                let fade_in = random.below(frames as usize + 1) as u32;
                let fade_out = random.below((frames - u64::from(fade_in)) as usize + 1) as u32;
                PlanClip {
                    pcm_start: random.below(400 - frames as usize) as u64,
                    fade_in,
                    fade_out,
                    ..clip(&pcm, random.below(200) as i64, 0, frames)
                }
            })
            .collect();
        let mut model = vec![0.0_f32; 800];
        for frame in 0..400_usize {
            let (mut l, mut r) = (0.0_f32, 0.0_f32);
            for c in &clips {
                let index = frame as i64 - c.start;
                if !(0..c.frames as i64).contains(&index) {
                    continue;
                }
                let (fade_in, fade_out) = (u64::from(c.fade_in), u64::from(c.fade_out));
                let g = gain(index as u64, c.frames, fade_in, fade_out);
                let at = c.pcm_start as usize + index as usize;
                l += source[at] * g;
                r += source[if is_mono { at } else { 400 + at }] * g;
            }
            model[2 * frame] = 0.0 + l;
            model[2 * frame + 1] = 0.0 + r;
        }
        for block in [1, 7, 64, 333, 480, 1024] {
            let out = render(unity(clips.clone()), 400, block);
            assert_eq!(bits(&out), bits(&model), "seed {seed} block {block}");
        }
    }
}

#[test]
fn seeking_into_a_clip_and_wrapping_a_loop_inside_it_add_no_fade() {
    let pcm = mono(&[1.0; 1_000]);
    let clips = || vec![faded(&pcm, 0, 1_000, 8, 8)];
    let sought = render_with(unity(clips()), 20, 20, |engine| engine.seek(300).unwrap());
    assert_eq!(bits(&left(&sought)), bits(&[1.0; 20]));
    let inside = render_with(unity(clips()), 4, 4, |engine| engine.seek(2).unwrap());
    assert_eq!(bits(&left(&inside)), bits(&[0.25, 0.375, 0.5, 0.625]));
    let looped = render_with(unity(clips()), 100, 7, |engine| {
        engine.set_loop(Some(500..520)).unwrap();
        engine.seek(500).unwrap();
    });
    assert_eq!(bits(&left(&looped)), bits(&[1.0; 100]));
}

#[test]
fn a_clip_is_refused_when_its_fades_do_not_fit_inside_it_together() {
    let pcm = mono(&[1.0; 10]);
    let with_fades = |fade_in, fade_out| {
        let clips = vec![faded(&pcm, 0, 10, fade_in, fade_out)];
        PlanBus::new(1, clips, Vec::new(), [1.0; 2]).map(drop)
    };
    assert_eq!(with_fades(5, 5), Ok(()));
    assert_eq!(with_fades(0, 10), Ok(()));
    assert_eq!(with_fades(6, 5), Err(PlanError::ClipFade));
    assert_eq!(with_fades(u32::MAX, u32::MAX), Err(PlanError::ClipFade));
}

#[test]
fn compile_derives_four_milliseconds_from_the_engine_rate_and_never_more_than_half_the_clip() {
    assert_eq!(EDGE_FADE_MS, 4.0);
    for (rate, native, expected) in [
        (8_000, 8_000, 32),
        (22_050, 22_050, 88),
        (44_100, 44_100, 176),
        (48_000, 48_000, 192),
        (88_200, 88_200, 353),
        (96_000, 96_000, 384),
        (176_400, 176_400, 706),
        (192_000, 192_000, 768),
        (384_000, 192_000, 1_536),
    ] {
        let mut world = Synthetic::new(rate);
        let asset = world.constant(1, native, 4_000, 1.0);
        world.clip(asset, 0, 0, 4_000);
        assert_eq!(fades_of(&mut world), (expected, expected), "{rate} Hz");
    }
    for (length, expected) in [
        (1, 0),
        (2, 1),
        (3, 1),
        (10, 5),
        (383, 191),
        (384, 192),
        (1_000, 192),
    ] {
        let mut world = Synthetic::new(48_000);
        let asset = world.constant(1, 48_000, 1_000, 1.0);
        world.clip(asset, 0, 0, length);
        assert_eq!(
            fades_of(&mut world),
            (expected, expected),
            "{length} frames"
        );
    }
    let mut world = Synthetic::new(48_000);
    let asset = world.constant(1, 48_000, 1_000, 1.0);
    world.clip(asset, 0, 0, 1_000);
    let registry = ModuleRegistry::builtin();
    for (milliseconds, expected) in [(0.0, 0), (-1.0, 0), (f64::NAN, 0), (f64::INFINITY, 500)] {
        let (project, store) = (&world.studio.project, &world.store);
        let compiled = compile_with_edge_fade(project, store, &registry, 48_000, milliseconds);
        let fade_in = compiled.unwrap().plan.buses()[0].clips[0].fade_in;
        assert_eq!(fade_in, expected, "{milliseconds} ms");
    }
}

#[test]
fn a_clip_shorter_than_two_fades_gets_a_triangular_gain_and_a_tiny_one_stays_whole() {
    let fifth = |k: f32| k / 5.0;
    let cases: [(i64, Vec<f32>); 5] = [
        (1, vec![1.0]),
        (2, vec![0.0, 0.0]),
        (3, vec![0.0, 1.0, 0.0]),
        (
            10,
            vec![0.0, fifth(1.0), fifth(2.0), fifth(3.0), fifth(4.0)]
                .into_iter()
                .chain([fifth(4.0), fifth(3.0), fifth(2.0), fifth(1.0), 0.0])
                .collect(),
        ),
        (
            11,
            vec![0.0, fifth(1.0), fifth(2.0), fifth(3.0), fifth(4.0), 1.0]
                .into_iter()
                .chain([fifth(4.0), fifth(3.0), fifth(2.0), fifth(1.0), 0.0])
                .collect(),
        ),
    ];
    for (length, expected) in cases {
        let mut world = Synthetic::new(48_000);
        let asset = world.constant(1, 48_000, length, 1.0);
        world.clip(asset, 0, 0, length);
        let heard = world.heard(length as u64 + 1, true);
        assert_eq!(
            bits(&heard[..expected.len()]),
            bits(&expected),
            "{length} frames"
        );
        assert_eq!(heard[expected.len()], 0.0);
    }
}

#[test]
fn a_merged_run_fades_at_its_outer_edges_and_not_at_its_seams() {
    let mut world = Synthetic::new(48_000);
    let asset = world.constant(1, 48_000, 3_000, 0.5);
    let first = world.clip(asset, 0, 100, 700);
    let second = world.follow(first, 800, 800);
    world.follow(second, 1_600, 500);
    assert_eq!(fades_of(&mut world), (192, 192));
    let heard = world.heard(2_100, true);
    let expected: Vec<f32> = (0..2_100_u64)
        .map(|index| match index < 2_000 {
            true => 0.5 * gain(index, 2_000, 192, 192),
            false => 0.0,
        })
        .collect();
    assert_eq!(bits(&heard), bits(&expected));
    for seam in [700, 1_500] {
        assert_eq!(heard[seam - 1..seam + 2], [0.5; 3]);
    }
}

#[test]
fn an_exported_clip_rises_from_silence_and_falls_back_to_it() {
    let mut studio = Studio::new();
    let source = constant_stereo(0.5, 0.25, 1_000);
    let asset = studio.float("c.wav", &source, 2, RATE);
    let track = studio.track();
    studio.clip(track, asset, 0, 0, 1_000);
    let (bytes, report) = export_faded_ok(&studio, RATE, &float_settings());
    assert_eq!(report.frames, 1_000);
    let (_, decoded) = decode(&bytes);
    let expected = |value: f32| -> Vec<f32> {
        (0..1_000_u64)
            .map(|index| value * gain(index, 1_000, 192, 192))
            .collect()
    };
    let (first, second) = (channel(&decoded, 0), channel(&decoded, 1));
    assert_eq!(bits(&first), bits(&expected(0.5)));
    assert_eq!(bits(&second), bits(&expected(0.25)));
    assert_eq!(
        (first[0], first[96], first[192], first[999]),
        (0.0, 0.25, 0.5, 0.0)
    );
}

#[test]
fn clip_mix_props_applies_gain_fade_curves_reverse_loop_and_pitch() {
    let mut studio = Studio::new();
    let samples_l: Vec<f32> = (0..1_000).map(|i| (i as f32 + 1.0) / 1_000.0).collect();
    let samples_r = samples_l.clone();
    let mut interleaved = Vec::with_capacity(2_000);
    for (&l, &r) in samples_l.iter().zip(&samples_r) {
        interleaved.push(l);
        interleaved.push(r);
    }
    let asset = studio.float("mix.wav", &interleaved, 2, RATE);
    let track = studio.track();
    let clip_id = studio.clip(track, asset, 0, 0, 1_000);
    studio.run(purloom_core::Command::SetClipMixProps {
        clip: clip_id,
        props: Some(purloom_core::ClipMixProps {
            fade_in_ticks: purloom_core::Tick(2),
            fade_out_ticks: purloom_core::Tick(2),
            fade_in_curve: 0.75,
            fade_out_curve: -0.5,
            gain_db: -6.0206,
            muted: false,
            loop_enabled: true,
            loop_length_ticks: Some(purloom_core::Tick(5)),
            reverse: true,
            pitch_semitones: 12.0,
        }),
    });

    let mut store = studio.store(1_000_000);
    let compiled = compile_common::build(&studio.project, &mut store, RATE);
    let plan_clip = &compiled.plan.buses()[0].clips[0];
    assert!(plan_clip.reverse);
    assert!((plan_clip.gain - 0.5).abs() < 1e-3);
    assert_eq!(plan_clip.fade_in_curve, 0.75);
    assert_eq!(plan_clip.fade_out_curve, -0.5);
    assert!(plan_clip.loop_frames.is_some());
    assert_eq!(plan_clip.pitch_semitones, 12.0);

    let out = render(compiled.plan, 1_000, 128);
    let ch = left(&out);
    assert_eq!(ch[0], 0.0);
    assert_eq!(ch[999], 0.0);
    let peak = ch.iter().copied().map(f32::abs).fold(0.0_f32, f32::max);
    assert!(peak > 0.01 && peak <= 0.51, "unexpected peak {peak}");
}
