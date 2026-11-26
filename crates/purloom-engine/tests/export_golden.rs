mod compile_common;
mod export_common;

use std::fs;

use compile_common::Studio;
use export_common::{export_faded_ok, export_ok, float_settings, RATE};
use purloom_core::{
    hash_file, open_project, save_to_string, AssetStatus, Command, EdgeFadeMode, EdgeFades,
};

const FRAMES: usize = 2_450;
const FADE: usize = 192;
const PLAIN_BLAKE3: &str = "7fc2732b4ae0f4ddf2837212ef0fde85ee8ea65d1c07968ec5f64889370128ea";
const FADED_BLAKE3: &str = "9c8ee9c80bbfa282a7d9cfd3664bd85d219877892d93a266c5410d71c69c280b";
const TWO_MS_48K_BLAKE3: &str = "1c1d56bee1e9d8e93da0f37fcf1c93ca063f4eedf32e6358f68f617bad147dbf";
const TWO_MS_44K_BLAKE3: &str = "e4fb0ec2a970de182d882e4898b3ddff6357e1bc2e2ca55390a4928abe526eb2";
const ON_DEMAND_BLAKE3: &str = "d590ac1ade075517d4bd23c1fd11179b7702c34caacc3d7530ea11499eafd05b";

fn a_samples() -> Vec<f32> {
    (0..2_400_u32)
        .flat_map(|index| {
            [
                ((index % 64) as f32 - 32.0) / 256.0,
                (((3 * index) % 64) as f32 - 32.0) / 256.0,
            ]
        })
        .collect()
}

fn b_samples() -> Vec<f32> {
    (0..1_200_u32)
        .map(|index| ((index % 32) as f32 - 16.0) / 128.0)
        .collect()
}

fn fixture() -> Studio {
    fixture_at(RATE, &a_samples(), &b_samples())
}

fn fixture_at(rate: u32, a: &[f32], b: &[f32]) -> Studio {
    let mut studio = Studio::new();
    let a = studio.float("a.wav", a, 2, rate);
    let b = studio.float("b.wav", b, 1, rate);
    let t1 = studio.track();
    let t2 = studio.track();
    studio.mix(t1, 0.5, 0.0, false, false);
    studio.mix(t2, 0.25, 1.0, false, false);
    studio.clip(t1, a, 0, 0, 2_400);
    studio.clip(t2, b, 50, 0, 1_200);
    studio
}

fn edge_gain(index: usize, frames: usize, [fade_in, fade_out]: [usize; 2]) -> f32 {
    if index < fade_in {
        index as f32 / fade_in as f32
    } else if index + fade_out >= frames {
        (frames - 1 - index) as f32 / fade_out as f32
    } else {
        1.0
    }
}

fn expected_file(fade: usize) -> Vec<u8> {
    mixed_file(
        RATE,
        1_250,
        &a_samples(),
        [fade; 2],
        &b_samples(),
        [fade; 2],
    )
}

fn mixed_file(
    rate: u32,
    b_start: usize,
    a: &[f32],
    a_fades: [usize; 2],
    b: &[f32],
    b_fades: [usize; 2],
) -> Vec<u8> {
    let a_frames = a.len() / 2;
    let b_end = b_start + b.len();
    let frames = a_frames.max(b_end);
    let mut samples: Vec<f32> = Vec::with_capacity(frames * 2);
    for frame in 0..frames {
        let (mut left, mut right) = (0.0_f32, 0.0_f32);
        if frame < a_frames {
            let gain = edge_gain(frame, a_frames, a_fades);
            left += a[2 * frame] * gain * 0.5;
            right += a[2 * frame + 1] * gain * 0.5;
        }
        if (b_start..b_end).contains(&frame) {
            let index = frame - b_start;
            let value = b[index] * edge_gain(index, b.len(), b_fades);
            left += value * 0.0;
            right += value * 0.25;
        }
        samples.push(left + 0.0);
        samples.push(right + 0.0);
    }
    let data = (frames * 8) as u32;
    let mut file = Vec::new();
    file.extend_from_slice(b"RIFF");
    file.extend_from_slice(&(50 + data).to_le_bytes());
    file.extend_from_slice(b"WAVEfmt ");
    file.extend_from_slice(&18_u32.to_le_bytes());
    file.extend_from_slice(&3_u16.to_le_bytes());
    file.extend_from_slice(&2_u16.to_le_bytes());
    file.extend_from_slice(&rate.to_le_bytes());
    file.extend_from_slice(&(rate * 8).to_le_bytes());
    file.extend_from_slice(&8_u16.to_le_bytes());
    file.extend_from_slice(&32_u16.to_le_bytes());
    file.extend_from_slice(&0_u16.to_le_bytes());
    file.extend_from_slice(b"fact");
    file.extend_from_slice(&4_u32.to_le_bytes());
    file.extend_from_slice(&(frames as u32).to_le_bytes());
    file.extend_from_slice(b"data");
    file.extend_from_slice(&data.to_le_bytes());
    for sample in samples {
        file.extend_from_slice(&sample.to_le_bytes());
    }
    file
}

fn pinned(studio: &Studio, bytes: &[u8], pin: &str) {
    let path = studio.dir.path().join("golden.wav");
    fs::write(&path, bytes).unwrap();
    let actual = hash_file(&path).unwrap();
    assert_eq!(actual, pin, "actual BLAKE3: {actual}");
}

#[test]
fn the_float_export_without_edge_fades_is_the_file_built_before_fades_existed() {
    let studio = fixture();
    let (bytes, report) = export_ok(&studio, RATE, &float_settings());
    assert_eq!(report.frames, FRAMES as u64);
    assert!(report.diagnostics.is_empty());
    assert!(bytes == expected_file(0));
    pinned(&studio, &bytes, PLAIN_BLAKE3);
}

#[test]
fn the_float_export_with_the_default_edge_fades_is_the_independently_built_file_with_a_pinned_hash()
{
    let studio = fixture();
    let (bytes, report) = export_faded_ok(&studio, RATE, &float_settings());
    assert_eq!(report.frames, FRAMES as u64);
    assert!(report.diagnostics.is_empty());
    assert!(bytes == expected_file(FADE));
    pinned(&studio, &bytes, FADED_BLAKE3);
}

#[test]
fn opening_an_old_project_preserves_its_faded_export_byte_for_byte() {
    let mut studio = fixture();
    let path = studio.dir.path().join("legacy.purloom");
    let source = save_to_string(&studio.project);
    assert!(!source.contains("\"edge_fades\""));
    fs::write(&path, &source).unwrap();
    let opened = open_project(&path).unwrap();
    assert_eq!(opened.asset_statuses.len(), 2);
    assert!(opened
        .asset_statuses
        .values()
        .all(|status| *status == AssetStatus::Ok));
    assert_eq!(save_to_string(&opened.project), source);
    studio.project = opened.project;
    let (bytes, report) = export_faded_ok(&studio, RATE, &float_settings());
    assert!(report.diagnostics.is_empty());
    assert!(bytes == expected_file(FADE));
    pinned(&studio, &bytes, FADED_BLAKE3);
}

#[test]
fn a_zero_project_fade_length_exports_the_pinned_unfaded_file() {
    let mut studio = fixture();
    studio.run(Command::SetEdgeFades(EdgeFades {
        length_us: 0,
        ..EdgeFades::LEGACY
    }));
    let (bytes, report) = export_faded_ok(&studio, RATE, &float_settings());
    assert!(report.diagnostics.is_empty());
    assert!(bytes == expected_file(0));
    pinned(&studio, &bytes, PLAIN_BLAKE3);
}

#[test]
fn two_milliseconds_export_ninety_six_frames_at_48k_and_eighty_eight_at_44k() {
    let (a, b) = (a_samples(), b_samples());
    for (rate, b_start, fade, pin) in [
        (48_000, 1_250, 96, TWO_MS_48K_BLAKE3),
        (44_100, 1_148, 88, TWO_MS_44K_BLAKE3),
    ] {
        let mut studio = fixture_at(rate, &a, &b);
        studio.run(Command::SetEdgeFades(EdgeFades {
            length_us: 2_000,
            mode: EdgeFadeMode::OnDemand,
        }));
        let (bytes, report) = export_faded_ok(&studio, rate, &float_settings());
        assert!(report.diagnostics.is_empty());
        assert!(bytes == mixed_file(rate, b_start, &a, [fade; 2], &b, [fade; 2]));
        pinned(&studio, &bytes, pin);
    }
}

#[test]
fn the_on_demand_export_matches_an_independent_mix_with_asymmetric_fades() {
    let (mut a, mut b) = (a_samples(), b_samples());
    let threshold = 1.0_f32 / 4_096.0;
    let above = f32::from_bits(threshold.to_bits() + 1);
    a[..2].copy_from_slice(&[0.0, threshold]);
    a[4_798..].copy_from_slice(&[0.0, -above]);
    b[0] = above;
    b[1_199] = -threshold;
    let mut studio = fixture_at(RATE, &a, &b);
    studio.run(Command::SetEdgeFades(EdgeFades {
        length_us: 2_000,
        mode: EdgeFadeMode::OnDemand,
    }));
    let (bytes, report) = export_faded_ok(&studio, RATE, &float_settings());
    assert!(report.diagnostics.is_empty());
    assert!(bytes == mixed_file(RATE, 1_250, &a, [0, 96], &b, [96, 0]));
    pinned(&studio, &bytes, ON_DEMAND_BLAKE3);
}
