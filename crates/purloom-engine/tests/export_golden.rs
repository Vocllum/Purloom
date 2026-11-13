mod compile_common;
mod export_common;

use std::fs;

use compile_common::Studio;
use export_common::{export_faded_ok, export_ok, float_settings, RATE};
use purloom_core::hash_file;

const FRAMES: usize = 2_450;
const FADE: usize = 192;
const PLAIN_BLAKE3: &str = "7fc2732b4ae0f4ddf2837212ef0fde85ee8ea65d1c07968ec5f64889370128ea";
const FADED_BLAKE3: &str = "9c8ee9c80bbfa282a7d9cfd3664bd85d219877892d93a266c5410d71c69c280b";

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
    let mut studio = Studio::new();
    let a = studio.float("a.wav", &a_samples(), 2, RATE);
    let b = studio.float("b.wav", &b_samples(), 1, RATE);
    let t1 = studio.track();
    let t2 = studio.track();
    studio.mix(t1, 0.5, 0.0, false, false);
    studio.mix(t2, 0.25, 1.0, false, false);
    studio.clip(t1, a, 0, 0, 2_400);
    studio.clip(t2, b, 50, 0, 1_200);
    studio
}

fn edge_gain(index: usize, frames: usize, fade: usize) -> f32 {
    let fade = fade.min(frames / 2);
    if index < fade {
        index as f32 / fade as f32
    } else if index + fade >= frames {
        (frames - 1 - index) as f32 / fade as f32
    } else {
        1.0
    }
}

fn expected_file(fade: usize) -> Vec<u8> {
    let (a, b) = (a_samples(), b_samples());
    let mut samples: Vec<f32> = Vec::with_capacity(FRAMES * 2);
    for frame in 0..FRAMES {
        let (mut left, mut right) = (0.0_f32, 0.0_f32);
        if frame < 2_400 {
            let gain = edge_gain(frame, 2_400, fade);
            left += a[2 * frame] * gain * 0.5;
            right += a[2 * frame + 1] * gain * 0.5;
        }
        if frame >= 1_250 {
            let value = b[frame - 1_250] * edge_gain(frame - 1_250, 1_200, fade);
            left += value * 0.0;
            right += value * 0.25;
        }
        samples.push(left + 0.0);
        samples.push(right + 0.0);
    }
    let data = (FRAMES * 8) as u32;
    let mut file = Vec::new();
    file.extend_from_slice(b"RIFF");
    file.extend_from_slice(&(50 + data).to_le_bytes());
    file.extend_from_slice(b"WAVEfmt ");
    file.extend_from_slice(&18_u32.to_le_bytes());
    file.extend_from_slice(&3_u16.to_le_bytes());
    file.extend_from_slice(&2_u16.to_le_bytes());
    file.extend_from_slice(&48_000_u32.to_le_bytes());
    file.extend_from_slice(&384_000_u32.to_le_bytes());
    file.extend_from_slice(&8_u16.to_le_bytes());
    file.extend_from_slice(&32_u16.to_le_bytes());
    file.extend_from_slice(&0_u16.to_le_bytes());
    file.extend_from_slice(b"fact");
    file.extend_from_slice(&4_u32.to_le_bytes());
    file.extend_from_slice(&(FRAMES as u32).to_le_bytes());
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
