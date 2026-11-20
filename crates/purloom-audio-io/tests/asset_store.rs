mod common;

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use common::{sine, Encoding, TestDirectory, WavBuilder};
use purloom_audio_io::{
    channels_dropped, encode_wav, needed_bytes, resample_to_rate, resampled_frames, AssetFailure,
    AssetStore, Dither, OutputFormat, Pcm, WavReader, DEFAULT_BUDGET_BYTES,
};
use purloom_core::{hash_file, Asset, AssetId};

const RATE: u32 = 48_000;
const SLOT: u64 = 8_000;

struct Random(u64);

impl Random {
    fn word(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        mixed ^ (mixed >> 31)
    }
}

fn varied_floats(count: usize, seed: u64) -> Vec<f32> {
    let mut random = Random(seed);
    (0..count)
        .map(|_| {
            let value = f32::from_bits(random.word() as u32);
            if value.is_finite() && value != 0.0 {
                value
            } else {
                0.25
            }
        })
        .collect()
}

fn bits(samples: &[f32]) -> Vec<u32> {
    samples.iter().map(|sample| sample.to_bits()).collect()
}

fn float_wav(samples: &[f32], channels: u16, rate: u32) -> Vec<u8> {
    encode_wav(samples, channels, rate, OutputFormat::Float32, Dither::None).unwrap()
}

fn direct_resample(bytes: &[u8], rate: u32) -> Vec<f32> {
    let mut reader = WavReader::new(bytes).unwrap();
    let mut out = Vec::new();
    resample_to_rate(&mut reader, rate, |chunk| {
        out.extend_from_slice(chunk);
        Ok(())
    })
    .unwrap();
    out
}

fn leading_pair(interleaved: &[f32], channels: usize) -> Vec<f32> {
    interleaved
        .chunks_exact(channels)
        .flat_map(|frame| [frame[0], frame[1]])
        .collect()
}

fn record(channels: u16, rate: u32, frames: i64) -> Asset {
    Asset {
        id: AssetId(1),
        rel_path: "x.wav".to_owned(),
        content_hash: "0".repeat(64),
        channels,
        sample_rate: rate,
        frames,
    }
}

struct Media {
    dir: TestDirectory,
}

impl Media {
    fn new() -> Self {
        Self {
            dir: TestDirectory::new(),
        }
    }

    fn store(&self, budget: u64) -> AssetStore {
        AssetStore::new(self.dir.path().to_path_buf(), budget)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn put(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.path(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, bytes).unwrap();
        path
    }

    fn asset(&self, name: &str, bytes: &[u8], channels: u16, rate: u32, frames: i64) -> Asset {
        let path = self.put(name, bytes);
        Asset {
            id: AssetId(1),
            rel_path: name.to_owned(),
            content_hash: hash_file(&path).unwrap(),
            channels,
            sample_rate: rate,
            frames,
        }
    }

    fn float(&self, name: &str, samples: &[f32], channels: u16, rate: u32) -> Asset {
        let frames = (samples.len() / usize::from(channels)) as i64;
        self.asset(
            name,
            &float_wav(samples, channels, rate),
            channels,
            rate,
            frames,
        )
    }

    fn slot(&self, name: &str, seed: u64) -> Asset {
        self.float(name, &varied_floats(2_000, seed), 1, RATE)
    }
}

fn load(store: &mut AssetStore, asset: &Asset) {
    drop(store.ensure(asset, RATE).unwrap());
}

fn assert_unreadable(result: Result<Arc<Pcm>, AssetFailure>, label: &str) {
    match result {
        Err(AssetFailure::Unreadable(message)) => {
            assert!(!message.is_empty(), "{label}: empty message");
        }
        other => panic!("{label}: expected Unreadable, got {other:?}"),
    }
}

#[test]
fn the_default_budget_is_one_gibibyte() {
    assert_eq!(DEFAULT_BUDGET_BYTES, 1_073_741_824);
}

#[test]
fn the_store_and_its_failures_can_cross_threads() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<AssetStore>();
    assert_send_sync::<AssetFailure>();
}

#[test]
fn failures_describe_themselves() {
    assert!(!AssetFailure::Missing.to_string().is_empty());
    assert!(!AssetFailure::Changed.to_string().is_empty());
    assert!(!AssetFailure::NotLoaded.to_string().is_empty());
    assert!(AssetFailure::Unreadable("bad header".to_owned())
        .to_string()
        .contains("bad header"));
    let large = AssetFailure::TooLarge {
        needed: 460_800_000,
        budget: 1_024,
    }
    .to_string();
    assert!(
        large.contains("460800000") && large.contains("1024"),
        "{large}"
    );
}

#[test]
fn needed_bytes_reproduces_the_memory_table_of_the_brief() {
    let stereo = record(2, 96_000, 600 * 96_000);
    assert_eq!(needed_bytes(&stereo, 96_000), 460_800_000);
    assert_eq!(needed_bytes(&stereo, 48_000), 230_400_000);
    assert_eq!(needed_bytes(&stereo, 44_100), 211_680_000);
    assert_eq!(needed_bytes(&stereo, 192_000), 921_600_000);
    let mono = record(1, 96_000, 600 * 96_000);
    assert_eq!(needed_bytes(&mono, 96_000), 230_400_000);
    assert_eq!(needed_bytes(&mono, 48_000), 115_200_000);
    for rate in [44_100, 48_000, 88_200, 96_000, 176_400, 192_000] {
        assert_eq!(needed_bytes(&stereo, rate), 600 * u64::from(rate) * 8);
    }
}

#[test]
fn needed_bytes_counts_at_most_two_channels_and_rounds_the_frame_count_up() {
    assert_eq!(needed_bytes(&record(3, 48_000, 1_000), 48_000), 8_000);
    assert_eq!(needed_bytes(&record(6, 48_000, 1_000), 48_000), 8_000);
    assert_eq!(needed_bytes(&record(128, 48_000, 10), 48_000), 80);
    assert_eq!(needed_bytes(&record(1, 44_100, 1), 48_000), 8);
    assert_eq!(needed_bytes(&record(2, 44_100, 44_101), 48_000), 48_002 * 8);
    assert_eq!(needed_bytes(&record(2, 48_000, 0), 44_100), 0);
    assert_eq!(needed_bytes(&record(1, 48_000, 1), 48_000), 4);
}

#[test]
fn needed_bytes_saturates_and_never_panics_on_nonsense_records() {
    assert_eq!(needed_bytes(&record(2, 8_000, i64::MAX), 192_000), u64::MAX);
    assert_eq!(
        needed_bytes(&record(2, 48_000, (1 << 61) - 1), 48_000),
        u64::MAX - 7
    );
    assert_eq!(needed_bytes(&record(2, 48_000, 1 << 61), 48_000), u64::MAX);
    assert_eq!(needed_bytes(&record(2, 0, 100), 48_000), 0);
    assert_eq!(needed_bytes(&record(2, 48_000, -5), 48_000), 0);
    assert_eq!(needed_bytes(&record(0, 48_000, 100), 48_000), 0);
    assert_eq!(needed_bytes(&record(2, 48_000, 100), 0), 0);
}

#[test]
fn channels_dropped_is_true_exactly_above_two_channels() {
    assert!(!channels_dropped(&record(1, 48_000, 1)));
    assert!(!channels_dropped(&record(2, 48_000, 1)));
    assert!(channels_dropped(&record(3, 48_000, 1)));
    assert!(channels_dropped(&record(128, 48_000, 1)));
}

#[test]
fn a_float_file_at_the_engine_rate_is_decoded_bit_for_bit() {
    let media = Media::new();
    for rate in [8_000, 44_100, 48_000, 96_000, 192_000] {
        for (channels, frames) in [
            (1u16, 1usize),
            (1, 4_095),
            (1, 4_096),
            (1, 4_097),
            (2, 8_193),
            (2, 2),
        ] {
            let samples = varied_floats(
                frames * usize::from(channels),
                u64::from(rate) + frames as u64,
            );
            let asset = media.float(
                &format!("f-{rate}-{channels}-{frames}.wav"),
                &samples,
                channels,
                rate,
            );
            let mut store = media.store(DEFAULT_BUDGET_BYTES);
            let pcm = store.ensure(&asset, rate).unwrap();
            assert_eq!(u16::from(pcm.channels), channels);
            assert_eq!(pcm.frames, frames as u64);
            assert_eq!(
                bits(&pcm.samples),
                bits(&samples),
                "{rate} Hz, {channels} channels, {frames} frames"
            );
        }
    }
}

#[test]
fn integer_files_decode_to_their_codes_over_the_full_scale() {
    let media = Media::new();
    let mut store = media.store(DEFAULT_BUDGET_BYTES);

    let codes_16 = [-32_768, -32_767, -12_345, -1, 0, 1, 12_345, 32_766, 32_767];
    let expected_16: Vec<f32> = codes_16
        .iter()
        .map(|&code| code as f32 / 32_768.0)
        .collect();
    let bytes = encode_wav(&expected_16, 1, RATE, OutputFormat::Pcm16, Dither::None).unwrap();
    let asset = media.asset("i16.wav", &bytes, 1, RATE, 9);
    assert_eq!(
        bits(&store.ensure(&asset, RATE).unwrap().samples),
        bits(&expected_16)
    );

    let codes_24 = [
        -8_388_608, -8_388_607, -4_194_304, -1, 0, 1, 4_194_303, 8_388_606, 8_388_607,
    ];
    let expected_24: Vec<f32> = codes_24
        .iter()
        .map(|&code| code as f32 / 8_388_608.0)
        .collect();
    let bytes = encode_wav(&expected_24, 1, RATE, OutputFormat::Pcm24, Dither::None).unwrap();
    let asset = media.asset("i24.wav", &bytes, 1, RATE, 9);
    assert_eq!(
        bits(&store.ensure(&asset, RATE).unwrap().samples),
        bits(&expected_24)
    );

    let exact_32 = [-1.0, -0.5, -0.25, 0.0, 0.125, 0.5];
    let bytes = WavBuilder::new(1, RATE, Encoding::Int32).build(&exact_32);
    let asset = media.asset("i32.wav", &bytes, 1, RATE, 6);
    let expected_32: Vec<f32> = exact_32.iter().map(|&value| value as f32).collect();
    assert_eq!(
        bits(&store.ensure(&asset, RATE).unwrap().samples),
        bits(&expected_32)
    );
}

#[test]
fn non_finite_samples_read_as_positive_zero_and_everything_else_survives() {
    let media = Media::new();
    let inputs = [
        0.0,
        -0.0,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::from(f32::MAX),
        -f64::from(f32::MAX),
        1.0e-45,
        -1.0e-40,
        0.5,
    ];
    let bytes = WavBuilder::new(1, RATE, Encoding::Float32).build(&inputs);
    let asset = media.asset("special.wav", &bytes, 1, RATE, inputs.len() as i64);
    let pcm = media
        .store(DEFAULT_BUDGET_BYTES)
        .ensure(&asset, RATE)
        .unwrap();
    let expected: Vec<f32> = inputs
        .iter()
        .map(|&value| {
            let narrowed = value as f32;
            if narrowed.is_finite() {
                narrowed
            } else {
                0.0
            }
        })
        .collect();
    assert_eq!(bits(&pcm.samples), bits(&expected));
    assert_eq!(pcm.samples[1].to_bits(), 0x8000_0000);
    assert_eq!(pcm.samples[2].to_bits(), 0);
    assert_eq!(pcm.samples[3].to_bits(), 0);
    assert_eq!(pcm.samples[4].to_bits(), 0);
}

#[test]
fn a_non_finite_sample_decodes_like_a_zero_sample_also_when_the_file_is_resampled() {
    let media = Media::new();
    let clean = sine(4_000, 2, 44_100, 441.0, 0.5);
    let mut hostile = clean.clone();
    let mut zeroed = clean;
    for (frame, channel, value) in [
        (1_000, 0, f64::NAN),
        (1_500, 1, f64::INFINITY),
        (2_000, 0, f64::NEG_INFINITY),
        (3_999, 1, f64::NAN),
    ] {
        hostile[frame * 2 + channel] = value;
        zeroed[frame * 2 + channel] = 0.0;
    }
    let builder = WavBuilder::new(2, 44_100, Encoding::Float32);
    let hostile = media.asset("hostile.wav", &builder.build(&hostile), 2, 44_100, 4_000);
    let zeroed = media.asset("zeroed.wav", &builder.build(&zeroed), 2, 44_100, 4_000);
    let mut store = media.store(DEFAULT_BUDGET_BYTES);
    let hostile = store.ensure(&hostile, RATE).unwrap();
    let zeroed = store.ensure(&zeroed, RATE).unwrap();
    assert_eq!(bits(&hostile.samples), bits(&zeroed.samples));
}

#[test]
fn enormous_samples_never_panic_the_resampler_and_are_limited_to_a_safe_amplitude() {
    let media = Media::new();
    let mut store = media.store(DEFAULT_BUDGET_BYTES);
    for (rate, target) in [(44_100, 48_000), (22_050, 192_000), (192_000, 8_000)] {
        let loud: Vec<f32> = (0..3_000)
            .map(|frame| if frame % 2 == 0 { 3.0e38 } else { -3.0e38 })
            .collect();
        let limited: Vec<f32> = loud.iter().map(|value| value.signum() * 1.0e30).collect();
        let loud = media.float(&format!("loud-{rate}.wav"), &loud, 1, rate);
        let limited = media.float(&format!("limited-{rate}.wav"), &limited, 1, rate);
        let pcm = store.ensure(&loud, target).unwrap();
        let expected = store.ensure(&limited, target).unwrap();
        assert_eq!(pcm.frames, resampled_frames(3_000, rate, target));
        assert!(
            pcm.samples.iter().all(|sample| sample.is_finite()),
            "{rate} Hz to {target} Hz"
        );
        assert_eq!(
            bits(&pcm.samples),
            bits(&expected.samples),
            "{rate} Hz to {target} Hz"
        );
    }
}

#[test]
fn resampled_assets_equal_the_public_resampler_and_leave_exactly_the_estimate_resident() {
    let media = Media::new();
    for (rate, target, channels) in [
        (44_100, 48_000, 1u16),
        (44_100, 48_000, 2),
        (48_000, 44_100, 2),
        (96_000, 48_000, 2),
        (22_050, 192_000, 1),
        (192_000, 8_000, 2),
        (8_000, 44_100, 1),
        (32_768, 48_000, 2),
    ] {
        let frames = rate as usize / 4;
        let samples: Vec<f32> = sine(frames, channels, rate, 1_000.0, 0.5)
            .iter()
            .map(|&value| value as f32)
            .collect();
        let bytes = float_wav(&samples, channels, rate);
        let asset = media.asset(
            &format!("m-{rate}-{target}-{channels}.wav"),
            &bytes,
            channels,
            rate,
            frames as i64,
        );
        let mut store = media.store(DEFAULT_BUDGET_BYTES);
        let pcm = store.ensure(&asset, target).unwrap();
        let expected = direct_resample(&bytes, target);
        assert_eq!(pcm.frames, resampled_frames(frames as u64, rate, target));
        assert_eq!(
            bits(&pcm.samples),
            bits(&expected),
            "{rate} Hz to {target} Hz, {channels} channels"
        );
        assert_eq!(store.resident_bytes(), needed_bytes(&asset, target));
        assert_eq!(store.resident_bytes(), pcm.samples.len() as u64 * 4);
    }
}

#[test]
fn a_resampled_stereo_asset_tracks_the_analytic_signal_with_the_channels_in_order() {
    let media = Media::new();
    let rate = 44_100u32;
    let frames = rate as usize;
    let mut samples = Vec::with_capacity(frames * 2);
    for n in 0..frames {
        let phase = |hz: f64| 2.0 * std::f64::consts::PI * hz * n as f64 / f64::from(rate);
        samples.push((0.5 * phase(441.0).cos()) as f32);
        samples.push((0.25 * phase(882.0).cos()) as f32);
    }
    let bytes = encode_wav(&samples, 2, rate, OutputFormat::Pcm16, Dither::None).unwrap();
    let asset = media.asset("ab.wav", &bytes, 2, rate, frames as i64);
    let pcm = media
        .store(DEFAULT_BUDGET_BYTES)
        .ensure(&asset, RATE)
        .unwrap();
    assert_eq!(pcm.frames, 48_000);
    let mut worst = 0.0f64;
    for frame in 128..pcm.frames as usize - 128 {
        let seconds = frame as f64 / f64::from(RATE);
        let left = 0.5 * (2.0 * std::f64::consts::PI * 441.0 * seconds).cos();
        let right = 0.25 * (2.0 * std::f64::consts::PI * 882.0 * seconds).cos();
        worst = worst
            .max((f64::from(pcm.samples[2 * frame]) - left).abs())
            .max((f64::from(pcm.samples[2 * frame + 1]) - right).abs());
    }
    assert!(worst <= 2e-3, "worst deviation {worst}");
}

#[test]
fn mono_stays_mono_and_stereo_stays_stereo() {
    let media = Media::new();
    let mut store = media.store(DEFAULT_BUDGET_BYTES);
    let mono = media.float("mono.wav", &varied_floats(30, 1), 1, RATE);
    let stereo = media.float("stereo.wav", &varied_floats(60, 2), 2, RATE);
    assert_eq!(store.ensure(&mono, RATE).unwrap().channels, 1);
    assert_eq!(store.ensure(&stereo, RATE).unwrap().channels, 2);
    assert_eq!(store.ensure(&mono, 44_100).unwrap().channels, 1);
    assert_eq!(store.ensure(&stereo, 44_100).unwrap().channels, 2);
}

#[test]
fn more_than_two_channels_keep_only_the_first_two() {
    let media = Media::new();
    for channels in [3u16, 4, 6, 128] {
        let width = usize::from(channels);
        let frames = 50;
        let samples: Vec<f32> = (0..frames)
            .flat_map(|frame| {
                (0..width).map(move |channel| (frame * 131 + channel * 17) as f32 / 4_096.0)
            })
            .collect();
        let asset = media.float(&format!("wide-{channels}.wav"), &samples, channels, RATE);
        let pcm = media
            .store(DEFAULT_BUDGET_BYTES)
            .ensure(&asset, RATE)
            .unwrap();
        assert_eq!(pcm.channels, 2, "{channels} channels");
        assert_eq!(pcm.frames, frames as u64);
        assert_eq!(
            bits(&pcm.samples),
            bits(&leading_pair(&samples, width)),
            "{channels} channels"
        );
        assert!(channels_dropped(&asset));
        assert_eq!(decoded_bytes(&media, &asset), needed_bytes(&asset, RATE));
    }
}

fn decoded_bytes(media: &Media, asset: &Asset) -> u64 {
    let mut store = media.store(DEFAULT_BUDGET_BYTES);
    drop(store.ensure(asset, RATE).unwrap());
    store.resident_bytes()
}

#[test]
fn resampling_more_than_two_channels_equals_resampling_their_first_two() {
    let media = Media::new();
    let wide: Vec<f32> = sine(3_000, 3, 44_100, 500.0, 0.4)
        .iter()
        .map(|&value| value as f32)
        .collect();
    let asset = media.float("three.wav", &wide, 3, 44_100);
    let pair = leading_pair(&wide, 3);
    let pair_bytes = float_wav(&pair, 2, 44_100);
    let pcm = media
        .store(DEFAULT_BUDGET_BYTES)
        .ensure(&asset, RATE)
        .unwrap();
    assert_eq!(pcm.channels, 2);
    assert_eq!(
        bits(&pcm.samples),
        bits(&direct_resample(&pair_bytes, RATE))
    );
}

#[test]
fn an_empty_file_decodes_to_an_empty_pcm() {
    let media = Media::new();
    let asset = media.float("empty.wav", &[], 2, 44_100);
    let mut store = media.store(0);
    for rate in [44_100, RATE] {
        let pcm = store.ensure(&asset, rate).unwrap();
        assert_eq!((pcm.channels, pcm.frames, pcm.samples.len()), (2, 0, 0));
    }
    assert_eq!(store.resident_bytes(), 0);
}

#[test]
fn hashes_are_compared_and_keyed_in_lowercase() {
    let media = Media::new();
    let asset = media.float("case.wav", &varied_floats(40, 4), 1, RATE);
    let mut upper = asset.clone();
    upper.content_hash = asset.content_hash.to_ascii_uppercase();
    assert_ne!(upper.content_hash, asset.content_hash);

    let mut store = media.store(DEFAULT_BUDGET_BYTES);
    let first = store.ensure(&upper, RATE).unwrap();
    let second = store.ensure(&asset, RATE).unwrap();
    assert!(Arc::ptr_eq(&first, &second));
    assert!(Arc::ptr_eq(&first, &store.get(&upper, RATE).unwrap()));
    assert_eq!(store.resident_bytes(), 160);

    let mut fresh = media.store(DEFAULT_BUDGET_BYTES);
    let from_lower = fresh.ensure(&asset, RATE).unwrap();
    assert!(Arc::ptr_eq(
        &from_lower,
        &fresh.ensure(&upper, RATE).unwrap()
    ));
}

#[test]
fn each_rate_has_its_own_entry() {
    let media = Media::new();
    let asset = media.float("rates.wav", &varied_floats(480, 6), 1, RATE);
    let mut store = media.store(DEFAULT_BUDGET_BYTES);
    let native = store.ensure(&asset, 48_000).unwrap();
    let other = store.ensure(&asset, 44_100).unwrap();
    assert!(!Arc::ptr_eq(&native, &other));
    assert_eq!((native.frames, other.frames), (480, 441));
    assert_eq!(store.resident_bytes(), (480 + 441) * 4);
    assert!(Arc::ptr_eq(&native, &store.get(&asset, 48_000).unwrap()));
    assert!(Arc::ptr_eq(&other, &store.get(&asset, 44_100).unwrap()));
    assert_eq!(
        store.get(&asset, 96_000).unwrap_err(),
        AssetFailure::NotLoaded
    );
}

#[test]
fn two_paths_with_one_content_share_one_entry() {
    let media = Media::new();
    let bytes = float_wav(&varied_floats(100, 8), 1, RATE);
    let first = media.asset("first.wav", &bytes, 1, RATE, 100);
    let second = media.asset("second.wav", &bytes, 1, RATE, 100);
    assert_eq!(first.content_hash, second.content_hash);
    let mut store = media.store(DEFAULT_BUDGET_BYTES);
    let one = store.ensure(&first, RATE).unwrap();
    let two = store.ensure(&second, RATE).unwrap();
    assert!(Arc::ptr_eq(&one, &two));
    assert_eq!(store.resident_bytes(), 400);
}

#[test]
fn a_cached_entry_is_served_without_touching_the_disk() {
    let media = Media::new();
    let asset = media.float("cached.wav", &varied_floats(64, 9), 2, RATE);
    let mut store = media.store(DEFAULT_BUDGET_BYTES);
    let first = store.ensure(&asset, RATE).unwrap();
    fs::remove_file(media.path("cached.wav")).unwrap();
    let second = store.ensure(&asset, RATE).unwrap();
    assert!(Arc::ptr_eq(&first, &second));
    assert!(Arc::ptr_eq(&first, &store.get(&asset, RATE).unwrap()));
}

#[test]
fn verified_paths_share_valid_pcm_without_masking_a_failed_alias() {
    let media = Media::new();
    let samples = varied_floats(64, 9);
    let first = media.float("first.wav", &samples, 1, RATE);
    let second = media.float("second.wav", &samples, 1, RATE);
    let mut store = media.store(DEFAULT_BUDGET_BYTES);
    let original = store.ensure_verified(&first, RATE).unwrap();
    assert!(Arc::ptr_eq(
        &original,
        &store.ensure_verified(&second, RATE).unwrap()
    ));
    fs::remove_file(media.path("first.wav")).unwrap();
    assert_eq!(
        store.ensure_verified(&first, RATE).unwrap_err(),
        AssetFailure::Missing
    );
    assert_eq!(
        store.get_verified(&first, RATE).unwrap_err(),
        AssetFailure::Missing
    );
    assert!(Arc::ptr_eq(
        &original,
        &store.get_verified(&second, RATE).unwrap()
    ));
    let mut bad_header = second.clone();
    bad_header.frames -= 1;
    assert_eq!(
        store.ensure_verified(&bad_header, RATE).unwrap_err(),
        AssetFailure::Changed
    );
    assert!(Arc::ptr_eq(
        &original,
        &store.get_verified(&second, RATE).unwrap()
    ));
}

#[test]
fn get_reads_nothing_from_the_disk_and_reports_not_loaded() {
    let media = Media::new();
    let asset = media.float("lazy.wav", &varied_floats(64, 10), 1, RATE);
    let mut store = media.store(DEFAULT_BUDGET_BYTES);
    assert_eq!(
        store.get(&asset, RATE).unwrap_err(),
        AssetFailure::NotLoaded
    );
    assert_eq!(store.resident_bytes(), 0);
    let loaded = store.ensure(&asset, RATE).unwrap();
    assert!(Arc::ptr_eq(&loaded, &store.get(&asset, RATE).unwrap()));
}

#[test]
fn handed_out_arcs_are_counted_and_the_store_keeps_one() {
    let media = Media::new();
    let asset = media.slot("count.wav", 11);
    let mut store = media.store(DEFAULT_BUDGET_BYTES);
    let first = store.ensure(&asset, RATE).unwrap();
    assert_eq!(Arc::strong_count(&first), 2);
    let again = store.get(&asset, RATE).unwrap();
    assert_eq!(Arc::strong_count(&first), 3);
    drop(again);
    drop(first);
    assert_eq!(store.evict_unused(), SLOT);
}

#[test]
fn a_missing_file_is_reported_and_remembered_until_failures_are_forgotten() {
    let media = Media::new();
    let samples = varied_floats(100, 12);
    let asset = media.float("gone.wav", &samples, 1, RATE);
    let original = fs::read(media.path("gone.wav")).unwrap();
    fs::remove_file(media.path("gone.wav")).unwrap();
    let mut store = media.store(DEFAULT_BUDGET_BYTES);

    assert_eq!(
        store.ensure(&asset, RATE).unwrap_err(),
        AssetFailure::Missing
    );
    media.put("gone.wav", &original);
    assert_eq!(
        store.ensure(&asset, RATE).unwrap_err(),
        AssetFailure::Missing
    );
    assert_eq!(store.get(&asset, RATE).unwrap_err(), AssetFailure::Missing);

    store.forget_failures();
    assert_eq!(
        store.get(&asset, RATE).unwrap_err(),
        AssetFailure::NotLoaded
    );
    let pcm = store.ensure(&asset, RATE).unwrap();
    assert_eq!(bits(&pcm.samples), bits(&samples));
}

#[test]
fn a_file_in_a_folder_that_does_not_exist_is_missing() {
    let media = Media::new();
    let mut asset = media.float("real.wav", &varied_floats(10, 13), 1, RATE);
    asset.rel_path = "no/such/folder/real.wav".to_owned();
    assert_eq!(
        media
            .store(DEFAULT_BUDGET_BYTES)
            .ensure(&asset, RATE)
            .unwrap_err(),
        AssetFailure::Missing
    );
}

#[test]
fn bytes_that_no_longer_match_the_hash_are_changed_whatever_they_contain() {
    let media = Media::new();
    let samples = varied_floats(100, 14);
    let original = float_wav(&samples, 1, RATE);
    let mut flipped = original.clone();
    flipped[70] ^= 0x01;
    assert_eq!(flipped.len(), original.len());
    for (label, replacement) in [
        ("one flipped sample byte", flipped),
        ("a shorter valid file", float_wav(&samples[..50], 1, RATE)),
        ("garbage", b"garbage".to_vec()),
        ("an empty file", Vec::new()),
    ] {
        let name = format!("{}.wav", label.replace(' ', "-"));
        let asset = media.asset(&name, &original, 1, RATE, 100);
        let mut store = media.store(DEFAULT_BUDGET_BYTES);
        media.put(&name, &replacement);
        assert_eq!(
            store.ensure(&asset, RATE).unwrap_err(),
            AssetFailure::Changed,
            "{label}"
        );
        media.put(&name, &original);
        assert_eq!(
            store.ensure(&asset, RATE).unwrap_err(),
            AssetFailure::Changed,
            "{label}, remembered"
        );
        store.forget_failures();
        assert!(store.ensure(&asset, RATE).is_ok(), "{label}, restored");
    }
}

#[test]
fn a_header_that_disagrees_with_the_record_is_changed_even_when_the_hash_matches() {
    let media = Media::new();
    let good = media.float("pair.wav", &varied_floats(200, 15), 2, 44_100);
    assert!(media
        .store(DEFAULT_BUDGET_BYTES)
        .ensure(&good, RATE)
        .is_ok());
    for (label, record) in [
        (
            "channels",
            Asset {
                channels: 1,
                ..good.clone()
            },
        ),
        (
            "sample rate",
            Asset {
                sample_rate: 48_000,
                ..good.clone()
            },
        ),
        (
            "one frame more",
            Asset {
                frames: good.frames + 1,
                ..good.clone()
            },
        ),
        (
            "one frame fewer",
            Asset {
                frames: good.frames - 1,
                ..good.clone()
            },
        ),
        (
            "no frames",
            Asset {
                frames: 0,
                ..good.clone()
            },
        ),
    ] {
        assert_eq!(
            media
                .store(DEFAULT_BUDGET_BYTES)
                .ensure(&record, RATE)
                .unwrap_err(),
            AssetFailure::Changed,
            "{label}"
        );
    }
}

#[test]
fn bytes_that_are_not_audio_are_unreadable_when_their_hash_matches() {
    let media = Media::new();
    let valid = float_wav(&varied_floats(4, 16), 1, RATE);
    let mut adpcm = valid.clone();
    adpcm[20..22].copy_from_slice(&2u16.to_le_bytes());
    for (label, bytes) in [
        ("empty", Vec::new()),
        ("four bytes", b"RIFF".to_vec()),
        ("text", b"definitely not a wav file".to_vec()),
        ("wave without chunks", b"RIFF\x04\0\0\0WAVE".to_vec()),
        ("unsupported encoding", adpcm),
        ("header without data", valid[..56].to_vec()),
        ("cut inside the data", valid[..70].to_vec()),
    ] {
        let asset = media.asset(
            &format!("{}.wav", label.replace(' ', "-")),
            &bytes,
            1,
            RATE,
            4,
        );
        for rate in [RATE, 44_100] {
            assert_unreadable(
                media.store(DEFAULT_BUDGET_BYTES).ensure(&asset, rate),
                label,
            );
        }
    }
}

#[test]
fn a_directory_in_place_of_a_file_is_unreadable() {
    let media = Media::new();
    fs::create_dir(media.path("folder.wav")).unwrap();
    let mut asset = record(1, RATE, 10);
    asset.rel_path = "folder.wav".to_owned();
    assert_unreadable(
        media.store(DEFAULT_BUDGET_BYTES).ensure(&asset, RATE),
        "directory",
    );
}

#[test]
fn a_truncated_data_chunk_is_unreadable_and_leaves_nothing_resident() {
    let media = Media::new();
    let full = float_wav(&varied_floats(1_000, 17), 1, 44_100);
    let truncated = &full[..full.len() - 100];
    let asset = media.asset("short.wav", truncated, 1, 44_100, 1_000);
    for rate in [44_100, RATE] {
        let mut store = media.store(DEFAULT_BUDGET_BYTES);
        match store.ensure(&asset, rate) {
            Err(AssetFailure::Unreadable(message)) => {
                assert!(message.contains("ends before"), "{message}");
            }
            other => panic!("expected Unreadable, got {other:?}"),
        }
        assert_eq!(store.resident_bytes(), 0);
    }
}

#[test]
fn every_prefix_of_a_valid_file_is_either_decoded_or_unreadable() {
    let media = Media::new();
    let valid = float_wav(&varied_floats(6, 18), 1, RATE);
    for cut in 0..=valid.len() {
        let asset = media.asset("prefix.wav", &valid[..cut], 1, RATE, 6);
        for rate in [RATE, 44_100] {
            let result = media.store(DEFAULT_BUDGET_BYTES).ensure(&asset, rate);
            if cut == valid.len() {
                assert!(result.is_ok(), "complete file at {rate} Hz: {result:?}");
            } else {
                assert_unreadable(result, &format!("prefix of {cut} bytes at {rate} Hz"));
            }
        }
    }
}

#[test]
fn flipping_bytes_of_a_valid_file_only_yields_documented_outcomes() {
    let media = Media::new();
    let samples: Vec<f32> = sine(200, 2, 44_100, 440.0, 0.5)
        .iter()
        .map(|&value| value as f32)
        .collect();
    let valid = encode_wav(&samples, 2, 44_100, OutputFormat::Pcm16, Dither::None).unwrap();
    let mut random = Random(0x00C0_FFEE);
    for round in 0..300 {
        let mut bytes = valid.clone();
        for _ in 0..=round % 3 {
            let at = if random.word() % 2 == 0 {
                random.word() as usize % 64
            } else {
                random.word() as usize % bytes.len()
            };
            bytes[at] ^= 1 << (random.word() % 8);
        }
        let asset = media.asset("fuzz.wav", &bytes, 2, 44_100, 200);
        match media.store(DEFAULT_BUDGET_BYTES).ensure(&asset, RATE) {
            Ok(pcm) => assert_eq!(pcm.frames, resampled_frames(200, 44_100, RATE)),
            Err(AssetFailure::Changed | AssetFailure::Unreadable(_)) => {}
            Err(other) => panic!("round {round}: {other:?}"),
        }
    }
}

#[test]
fn records_that_no_file_can_match_are_refused_without_panicking() {
    let media = Media::new();
    let good = media.float("ok.wav", &varied_floats(50, 19), 1, RATE);
    let mut store = media.store(DEFAULT_BUDGET_BYTES);
    for (label, asset, rate) in [
        (
            "zero native rate",
            Asset {
                sample_rate: 0,
                ..good.clone()
            },
            RATE,
        ),
        (
            "negative frames",
            Asset {
                frames: -1,
                ..good.clone()
            },
            RATE,
        ),
        ("zero engine rate", good.clone(), 0),
        (
            "zero engine rate, absent file",
            Asset {
                rel_path: "absent.wav".to_owned(),
                ..good.clone()
            },
            0,
        ),
    ] {
        assert_unreadable(store.ensure(&asset, rate), label);
    }
    for (label, asset) in [
        (
            "zero channels",
            Asset {
                channels: 0,
                ..good.clone()
            },
        ),
        (
            "129 channels",
            Asset {
                channels: 129,
                ..good.clone()
            },
        ),
        (
            "7999 Hz",
            Asset {
                sample_rate: 7_999,
                ..good.clone()
            },
        ),
        (
            "192001 Hz",
            Asset {
                sample_rate: 192_001,
                ..good.clone()
            },
        ),
    ] {
        assert_eq!(
            store.ensure(&asset, RATE).unwrap_err(),
            AssetFailure::Changed,
            "{label}"
        );
    }
    assert!(store.ensure(&good, RATE).is_ok());
}

#[test]
fn paths_that_leave_the_media_root_are_never_opened() {
    let media = Media::new();
    let outside_dir = TestDirectory::new();
    let outside = outside_dir.path().join("secret.wav");
    fs::write(&outside, float_wav(&varied_floats(20, 20), 1, RATE)).unwrap();
    let hash = hash_file(&outside).unwrap();
    let escape = format!(
        "../{}/secret.wav",
        outside_dir.path().file_name().unwrap().to_str().unwrap()
    );
    let mut store = media.store(DEFAULT_BUDGET_BYTES);
    for rel_path in [
        outside.to_str().unwrap().to_owned(),
        escape,
        "./inside.wav".to_owned(),
        "a/../b.wav".to_owned(),
        String::new(),
        "bad\0name.wav".to_owned(),
    ] {
        let asset = Asset {
            id: AssetId(1),
            rel_path: rel_path.clone(),
            content_hash: hash.clone(),
            channels: 1,
            sample_rate: RATE,
            frames: 20,
        };
        let result = store.ensure(&asset, RATE);
        if !rel_path.contains('\0') {
            match &result {
                Err(AssetFailure::Unreadable(message)) => {
                    assert!(
                        message.contains("plain relative path"),
                        "{rel_path:?}: {message}"
                    );
                }
                other => panic!("{rel_path:?}: {other:?}"),
            }
        }
        assert_unreadable(result, &format!("{rel_path:?}"));
    }
    assert_eq!(store.resident_bytes(), 0);
}

#[test]
fn nested_relative_paths_resolve_against_the_media_root() {
    let media = Media::new();
    let samples = varied_floats(30, 21);
    let asset = media.asset(
        "media/deep/er/nested.wav",
        &float_wav(&samples, 1, RATE),
        1,
        RATE,
        30,
    );
    let pcm = media
        .store(DEFAULT_BUDGET_BYTES)
        .ensure(&asset, RATE)
        .unwrap();
    assert_eq!(bits(&pcm.samples), bits(&samples));
}

#[test]
fn a_budget_one_byte_short_is_too_large_and_an_exact_budget_fits() {
    let media = Media::new();
    let stereo = media.float("fit.wav", &varied_floats(2_000, 22), 2, RATE);
    assert_eq!(needed_bytes(&stereo, RATE), 8_000);
    assert_eq!(
        media.store(7_999).ensure(&stereo, RATE).unwrap_err(),
        AssetFailure::TooLarge {
            needed: 8_000,
            budget: 7_999
        }
    );
    let mut exact = media.store(8_000);
    assert!(exact.ensure(&stereo, RATE).is_ok());
    assert_eq!(exact.resident_bytes(), 8_000);

    let mono = media.float("fit-mono.wav", &varied_floats(441, 23), 1, 44_100);
    assert_eq!(needed_bytes(&mono, RATE), 1_920);
    assert_eq!(
        media.store(1_919).ensure(&mono, RATE).unwrap_err(),
        AssetFailure::TooLarge {
            needed: 1_920,
            budget: 1_919
        }
    );
    let mut resampled = media.store(1_920);
    assert!(resampled.ensure(&mono, RATE).is_ok());
    assert_eq!(resampled.resident_bytes(), 1_920);
}

#[test]
fn too_large_is_decided_from_the_record_before_the_disk_is_touched() {
    let media = Media::new();
    let ten_minutes = Asset {
        rel_path: "never-written.wav".to_owned(),
        frames: 600 * 96_000,
        channels: 2,
        sample_rate: 96_000,
        ..record(2, 96_000, 0)
    };
    assert_eq!(
        media
            .store(460_799_999)
            .ensure(&ten_minutes, 96_000)
            .unwrap_err(),
        AssetFailure::TooLarge {
            needed: 460_800_000,
            budget: 460_799_999
        }
    );
    let forged = Asset {
        frames: 1 << 50,
        ..media.float("forged.wav", &varied_floats(10, 24), 1, RATE)
    };
    assert!(matches!(
        media.store(DEFAULT_BUDGET_BYTES).ensure(&forged, RATE),
        Err(AssetFailure::TooLarge { .. })
    ));
    let hostile = Asset {
        frames: i64::MAX,
        ..forged
    };
    assert!(matches!(
        media.store(DEFAULT_BUDGET_BYTES).ensure(&hostile, RATE),
        Err(AssetFailure::TooLarge {
            needed: u64::MAX,
            ..
        })
    ));
}

#[test]
fn too_large_is_visible_to_get_but_never_sticks() {
    let media = Media::new();
    let first = media.slot("first.wav", 25);
    let second = media.slot("second.wav", 26);
    let third = media.slot("third.wav", 27);
    let mut store = media.store(SLOT);

    let held = store.ensure(&first, RATE).unwrap();
    let too_large = AssetFailure::TooLarge {
        needed: SLOT,
        budget: SLOT,
    };
    assert_eq!(store.ensure(&second, RATE).unwrap_err(), too_large);
    assert_eq!(store.get(&second, RATE).unwrap_err(), too_large);

    drop(held);
    assert!(store.ensure(&second, RATE).is_ok());
    assert_eq!(
        store.get(&first, RATE).unwrap_err(),
        AssetFailure::NotLoaded
    );
    assert_eq!(store.resident_bytes(), SLOT);

    load(&mut store, &third);
    assert_eq!(
        store.get(&second, RATE).unwrap_err(),
        AssetFailure::NotLoaded,
        "a failure from before the successful load must not resurface"
    );
}

#[test]
fn forgetting_failures_clears_every_kind_and_keeps_the_entries() {
    let media = Media::new();
    let kept = media.slot("kept.wav", 28);
    let big = media.float("big.wav", &varied_floats(4_000, 29), 1, RATE);
    let missing = Asset {
        rel_path: "nowhere.wav".to_owned(),
        ..kept.clone()
    };
    let mut store = media.store(2 * SLOT);
    let held = store.ensure(&kept, RATE).unwrap();
    assert!(matches!(
        store.ensure(&big, RATE),
        Err(AssetFailure::TooLarge { .. })
    ));
    assert_eq!(
        store.ensure(&missing, 44_100).unwrap_err(),
        AssetFailure::Missing
    );

    store.forget_failures();
    assert_eq!(store.get(&big, RATE).unwrap_err(), AssetFailure::NotLoaded);
    assert_eq!(
        store.get(&missing, 44_100).unwrap_err(),
        AssetFailure::NotLoaded
    );
    assert!(Arc::ptr_eq(&held, &store.get(&kept, RATE).unwrap()));
}

#[test]
fn a_failure_of_one_path_does_not_block_another_path_with_the_same_content() {
    let media = Media::new();
    let here = media.float("here.wav", &varied_floats(100, 30), 1, RATE);
    let gone = Asset {
        id: AssetId(2),
        rel_path: "gone.wav".to_owned(),
        ..here.clone()
    };
    let mut store = media.store(DEFAULT_BUDGET_BYTES);
    assert_eq!(
        store.ensure(&gone, RATE).unwrap_err(),
        AssetFailure::Missing
    );
    let loaded = store.ensure(&here, RATE).unwrap();
    let again = store.ensure(&gone, RATE).unwrap();
    assert!(Arc::ptr_eq(&loaded, &again));
}

#[test]
fn a_request_that_can_never_fit_evicts_nothing() {
    let media = Media::new();
    let small = media.slot("small.wav", 31);
    let huge = media.float("huge.wav", &varied_floats(6_000, 32), 1, RATE);
    let mut store = media.store(2 * SLOT);
    load(&mut store, &small);
    assert!(matches!(
        store.ensure(&huge, RATE),
        Err(AssetFailure::TooLarge { .. })
    ));
    assert_eq!(store.resident_bytes(), SLOT);
    assert!(store.get(&small, RATE).is_ok());
}

#[test]
fn a_request_that_cannot_fit_even_after_evicting_the_unused_leaves_them_alone() {
    let media = Media::new();
    let [a, b, c] = [("a", 70), ("b", 71), ("c", 72)]
        .map(|(name, seed)| media.slot(&format!("{name}.wav"), seed));
    let wide = media.float("wide.wav", &varied_floats(4_000, 73), 1, RATE);
    let mut store = media.store(3 * SLOT);
    let held_a = store.ensure(&a, RATE).unwrap();
    let held_b = store.ensure(&b, RATE).unwrap();
    load(&mut store, &c);

    assert!(matches!(
        store.ensure(&wide, RATE),
        Err(AssetFailure::TooLarge { .. })
    ));
    assert_eq!(store.resident_bytes(), 3 * SLOT);
    assert!(store.get(&c, RATE).is_ok());
    drop((held_a, held_b));
}

#[test]
fn the_least_recently_loaded_unused_entry_is_evicted_first_and_only_as_many_as_needed() {
    let media = Media::new();
    let [a, b, c, d] = [("a", 40), ("b", 41), ("c", 42), ("d", 43)]
        .map(|(name, seed)| media.slot(&format!("{name}.wav"), seed));
    let mut store = media.store(3 * SLOT);
    for asset in [&a, &b, &c] {
        load(&mut store, asset);
    }
    assert_eq!(store.resident_bytes(), 3 * SLOT);

    load(&mut store, &d);
    assert_eq!(store.resident_bytes(), 3 * SLOT);
    assert_eq!(store.get(&a, RATE).unwrap_err(), AssetFailure::NotLoaded);
    for kept in [&b, &c, &d] {
        assert!(store.get(kept, RATE).is_ok());
    }
}

#[test]
fn a_get_counts_as_a_use_for_the_eviction_order() {
    let media = Media::new();
    let [a, b, c, d] = [("a", 44), ("b", 45), ("c", 46), ("d", 47)]
        .map(|(name, seed)| media.slot(&format!("{name}.wav"), seed));
    let mut store = media.store(3 * SLOT);
    for asset in [&a, &b, &c] {
        load(&mut store, asset);
    }
    drop(store.get(&a, RATE).unwrap());

    load(&mut store, &d);
    assert_eq!(store.get(&b, RATE).unwrap_err(), AssetFailure::NotLoaded);
    for kept in [&a, &c, &d] {
        assert!(store.get(kept, RATE).is_ok());
    }
}

#[test]
fn an_ensure_hit_counts_as_a_use_for_the_eviction_order() {
    let media = Media::new();
    let [a, b, c, d] = [("a", 48), ("b", 49), ("c", 50), ("d", 51)]
        .map(|(name, seed)| media.slot(&format!("{name}.wav"), seed));
    let mut store = media.store(3 * SLOT);
    for asset in [&a, &b, &c] {
        load(&mut store, asset);
    }
    load(&mut store, &a);

    load(&mut store, &d);
    assert_eq!(store.get(&b, RATE).unwrap_err(), AssetFailure::NotLoaded);
    for kept in [&a, &c, &d] {
        assert!(store.get(kept, RATE).is_ok());
    }
}

#[test]
fn a_request_for_two_slots_evicts_the_two_oldest() {
    let media = Media::new();
    let [a, b, c] = [("a", 52), ("b", 53), ("c", 54)]
        .map(|(name, seed)| media.slot(&format!("{name}.wav"), seed));
    let wide = media.float("wide.wav", &varied_floats(4_000, 55), 1, RATE);
    let mut store = media.store(3 * SLOT);
    for asset in [&a, &b, &c] {
        load(&mut store, asset);
    }
    assert!(store.ensure(&wide, RATE).is_ok());
    assert_eq!(store.resident_bytes(), 3 * SLOT);
    assert_eq!(store.get(&a, RATE).unwrap_err(), AssetFailure::NotLoaded);
    assert_eq!(store.get(&b, RATE).unwrap_err(), AssetFailure::NotLoaded);
    assert!(store.get(&c, RATE).is_ok());
}

#[test]
fn entries_in_use_are_never_evicted() {
    let media = Media::new();
    let [a, b, c, d] = [("a", 56), ("b", 57), ("c", 58), ("d", 59)]
        .map(|(name, seed)| media.slot(&format!("{name}.wav"), seed));
    let mut store = media.store(3 * SLOT);
    let held = store.ensure(&a, RATE).unwrap();
    load(&mut store, &b);
    load(&mut store, &c);

    load(&mut store, &d);
    assert!(Arc::ptr_eq(&held, &store.get(&a, RATE).unwrap()));
    assert_eq!(store.get(&b, RATE).unwrap_err(), AssetFailure::NotLoaded);

    let held_c = store.ensure(&c, RATE).unwrap();
    let held_d = store.ensure(&d, RATE).unwrap();
    assert!(matches!(
        store.ensure(&b, RATE),
        Err(AssetFailure::TooLarge { .. })
    ));
    assert_eq!(store.resident_bytes(), 3 * SLOT);
    drop((held, held_c, held_d));
}

#[test]
fn evict_unused_drops_exactly_what_nobody_holds_and_reports_the_bytes() {
    let media = Media::new();
    let [a, b, c] = [("a", 60), ("b", 61), ("c", 62)]
        .map(|(name, seed)| media.slot(&format!("{name}.wav"), seed));
    let mut store = media.store(DEFAULT_BUDGET_BYTES);
    let held = store.ensure(&a, RATE).unwrap();
    load(&mut store, &b);
    load(&mut store, &c);

    assert_eq!(store.evict_unused(), 2 * SLOT);
    assert_eq!(store.resident_bytes(), SLOT);
    assert!(Arc::ptr_eq(&held, &store.get(&a, RATE).unwrap()));
    assert_eq!(store.get(&b, RATE).unwrap_err(), AssetFailure::NotLoaded);
    assert_eq!(store.get(&c, RATE).unwrap_err(), AssetFailure::NotLoaded);
    assert_eq!(store.evict_unused(), 0);

    drop(held);
    assert_eq!(store.evict_unused(), SLOT);
    assert_eq!(store.resident_bytes(), 0);
}

#[test]
fn resident_bytes_counts_four_bytes_per_sample_of_every_entry() {
    let media = Media::new();
    let mono = media.float("mono.wav", &varied_floats(100, 63), 1, RATE);
    let stereo = media.float("stereo.wav", &varied_floats(100, 64), 2, RATE);
    let wide = media.float("wide.wav", &varied_floats(30, 65), 3, RATE);
    let mut store = media.store(DEFAULT_BUDGET_BYTES);
    assert_eq!(store.resident_bytes(), 0);
    load(&mut store, &mono);
    assert_eq!(store.resident_bytes(), 400);
    load(&mut store, &stereo);
    assert_eq!(store.resident_bytes(), 800);
    load(&mut store, &wide);
    assert_eq!(store.resident_bytes(), 880);
}

fn stereo_pcm(frames: usize) -> Pcm {
    Pcm::new(2, vec![0.25; frames * 2].into_boxed_slice()).unwrap()
}

#[test]
fn synthetic_entries_are_found_by_hash_and_rate_and_count_as_resident() {
    let media = Media::new();
    let hash = "ab".repeat(32);
    let mut store = media.store(DEFAULT_BUDGET_BYTES);
    let inserted = store.insert_synthetic(&hash, RATE, stereo_pcm(10));
    assert_eq!(store.resident_bytes(), 80);

    let asset = Asset {
        content_hash: hash.to_ascii_uppercase(),
        ..record(2, RATE, 10)
    };
    assert!(Arc::ptr_eq(&inserted, &store.get(&asset, RATE).unwrap()));
    assert!(Arc::ptr_eq(&inserted, &store.ensure(&asset, RATE).unwrap()));
    assert_eq!(
        store.get(&asset, 44_100).unwrap_err(),
        AssetFailure::NotLoaded
    );
    let other = Asset {
        content_hash: "cd".repeat(32),
        ..asset
    };
    assert_eq!(
        store.get(&other, RATE).unwrap_err(),
        AssetFailure::NotLoaded
    );
}

#[test]
fn synthetic_entries_keep_their_samples_untouched_even_when_they_are_not_finite() {
    let media = Media::new();
    let hash = "ef".repeat(32);
    let samples = vec![
        f32::NAN,
        f32::INFINITY,
        -0.0,
        f32::NEG_INFINITY,
        1.0,
        f32::MAX,
    ];
    let pcm = Pcm::new(2, samples.clone().into_boxed_slice()).unwrap();
    let mut store = media.store(0);
    let inserted = store.insert_synthetic(&hash, RATE, pcm);
    assert_eq!(bits(&inserted.samples), bits(&samples));
    assert_eq!(store.resident_bytes(), 24);
}

#[test]
fn a_synthetic_entry_stands_in_for_a_file_that_does_not_exist() {
    let media = Media::new();
    let asset = record(2, RATE, 10);
    let mut store = media.store(DEFAULT_BUDGET_BYTES);
    assert_eq!(
        store.ensure(&asset, RATE).unwrap_err(),
        AssetFailure::Missing
    );
    store.forget_failures();
    let inserted = store.insert_synthetic(&asset.content_hash, RATE, stereo_pcm(10));
    assert!(Arc::ptr_eq(&inserted, &store.ensure(&asset, RATE).unwrap()));
}

#[test]
fn inserting_again_replaces_the_entry_and_leaves_old_holders_valid() {
    let media = Media::new();
    let hash = "12".repeat(32);
    let mut store = media.store(DEFAULT_BUDGET_BYTES);
    let first = store.insert_synthetic(&hash, RATE, stereo_pcm(10));
    let second = store.insert_synthetic(&hash, RATE, stereo_pcm(20));
    assert!(!Arc::ptr_eq(&first, &second));
    assert_eq!(first.frames, 10);
    assert_eq!(store.resident_bytes(), 160);
    let asset = Asset {
        content_hash: hash,
        ..record(2, RATE, 20)
    };
    assert!(Arc::ptr_eq(&second, &store.get(&asset, RATE).unwrap()));
}

#[test]
fn synthetic_entries_are_evicted_like_any_other_when_nobody_holds_them() {
    let media = Media::new();
    let mut store = media.store(DEFAULT_BUDGET_BYTES);
    let held = store.insert_synthetic(&"34".repeat(32), RATE, stereo_pcm(10));
    drop(store.insert_synthetic(&"56".repeat(32), RATE, stereo_pcm(10)));
    assert_eq!(store.evict_unused(), 80);
    assert_eq!(store.resident_bytes(), 80);
    drop(held);
    assert_eq!(store.evict_unused(), 80);
}

#[test]
fn non_finite_samples_are_silenced_in_wide_files_that_need_many_reads_per_chunk() {
    let media = Media::new();
    let channels = 16usize;
    let frames = 5_000usize;
    let clean: Vec<f32> = (0..frames * channels)
        .map(|index| ((index % 211) as f32 - 105.0) / 256.0)
        .collect();
    let mut hostile = clean.clone();
    let mut zeroed = clean;
    for (frame, channel, value) in [(3_000, 0, f32::NAN), (4_500, 1, f32::INFINITY)] {
        hostile[frame * channels + channel] = value;
        zeroed[frame * channels + channel] = 0.0;
    }
    let builder = WavBuilder::new(channels as u16, 44_100, Encoding::Float32);
    let raw = |samples: &[f32]| -> Vec<u8> {
        let widened: Vec<f64> = samples.iter().map(|&value| f64::from(value)).collect();
        builder.build(&widened)
    };
    let (channels, frames) = (channels as u16, frames as i64);
    let hostile = media.asset("wide-hostile.wav", &raw(&hostile), channels, 44_100, frames);
    let zeroed = media.asset("wide-zeroed.wav", &raw(&zeroed), channels, 44_100, frames);
    assert_ne!(
        fs::read(media.path("wide-hostile.wav")).unwrap(),
        fs::read(media.path("wide-zeroed.wav")).unwrap()
    );
    let mut store = media.store(DEFAULT_BUDGET_BYTES);
    let hostile = store.ensure(&hostile, RATE).unwrap();
    let zeroed = store.ensure(&zeroed, RATE).unwrap();
    assert_eq!(bits(&hostile.samples), bits(&zeroed.samples));
}

#[test]
fn shared_lookups_from_several_threads_agree() {
    let media = Media::new();
    let asset = media.slot("shared.wav", 80);
    let mut store = media.store(DEFAULT_BUDGET_BYTES);
    let expected = store.ensure(&asset, RATE).unwrap();
    let store = &store;
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                for _ in 0..200 {
                    let found = store.get(&asset, RATE).unwrap();
                    assert!(Arc::ptr_eq(&found, &expected));
                }
            });
        }
    });
    assert_eq!(Arc::strong_count(&expected), 2);
}

#[test]
fn a_successful_load_keeps_the_failures_of_other_assets() {
    let media = Media::new();
    let present = media.slot("present.wav", 90);
    let absent = media.slot("absent.wav", 91);
    fs::remove_file(media.path("absent.wav")).unwrap();
    let mut store = media.store(DEFAULT_BUDGET_BYTES);
    assert_eq!(
        store.ensure(&absent, RATE).unwrap_err(),
        AssetFailure::Missing
    );
    load(&mut store, &present);
    assert_eq!(store.get(&absent, RATE).unwrap_err(), AssetFailure::Missing);
}

#[test]
fn an_insert_removes_the_failure_records_of_its_key() {
    let media = Media::new();
    let samples = varied_floats(100, 31);
    let present = media.float("present.wav", &samples, 1, RATE);
    let absent = Asset {
        id: AssetId(2),
        rel_path: "absent.wav".to_owned(),
        ..present.clone()
    };
    let mut store = media.store(DEFAULT_BUDGET_BYTES);
    assert_eq!(
        store.ensure(&absent, RATE).unwrap_err(),
        AssetFailure::Missing
    );

    let pcm = Pcm::new(1, samples.clone().into()).unwrap();
    drop(store.insert_synthetic(&present.content_hash, RATE, pcm));
    assert!(store.evict_unused() > 0);
    assert_eq!(
        store.get(&absent, RATE).unwrap_err(),
        AssetFailure::NotLoaded
    );
    media.put("absent.wav", &float_wav(&samples, 1, RATE));
    assert!(store.ensure(&absent, RATE).is_ok());
}

#[cfg(unix)]
#[test]
fn special_files_are_unreadable_assets_and_never_hang_the_store() {
    use std::os::unix::fs::symlink;
    let media = Media::new();
    let real = media.float("real.wav", &varied_floats(100, 32), 1, RATE);
    symlink("/dev/zero", media.path("zero.wav")).unwrap();
    let made = std::process::Command::new("mkfifo")
        .arg(media.path("pipe.wav"))
        .status();
    assert!(made.unwrap().success());
    symlink("real.wav", media.path("link.wav")).unwrap();

    for name in ["zero.wav", "pipe.wav"] {
        let asset = Asset {
            rel_path: name.to_owned(),
            ..real.clone()
        };
        let mut store = media.store(DEFAULT_BUDGET_BYTES);
        let result = common::within_ten_seconds(name, move || store.ensure(&asset, RATE));
        assert_unreadable(result, name);
    }
    let linked = Asset {
        rel_path: "link.wav".to_owned(),
        ..real
    };
    assert!(media
        .store(DEFAULT_BUDGET_BYTES)
        .ensure(&linked, RATE)
        .is_ok());
}
