#[path = "../tests/support/mod.rs"]
pub(crate) mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command as ProcessCommand;
use std::sync::atomic::AtomicBool;

use purloom_audio_io::{encode_wav, Dither, OutputFormat, SampleFormat, WavReader, WavSpec};
use purloom_core::{
    hash_file, AssetId, ClipId, Command, History, ModuleKind, ParamKey, Project, Tempo, TempoMap,
    Tick, TrackId, TrackMix,
};
use purloom_engine::{ExportRange, ExportSettings, Tail};
use serde_json::{json, Value};

use crate::evidence::{self, Artifact, Error, ASSET_BUDGET, DEFAULT_RATE};
use crate::sha256::digest;
use support::Directory;

const FORMATS: [(&str, OutputFormat); 2] = [
    ("pcm24", OutputFormat::Pcm24),
    ("float32", OutputFormat::Float32),
];
const PCM24_LSB: f64 = 1.0 / 8_388_608.0;
const REFERENCE_PROBE_SHA256: &str =
    "82e7e9b44239a0a86f5adfd9bd5d73032e9e12a40d62a9ee4ac3febd5170c745";

struct Fixture {
    project: Project,
    history: History,
    media: Directory,
}

impl Fixture {
    fn new(label: &str) -> Self {
        Self {
            project: Project::new(),
            history: History::new(),
            media: Directory::new(label),
        }
    }

    fn run(&mut self, command: Command) {
        self.history.do_(&mut self.project, command).unwrap();
    }

    fn track(&mut self) -> TrackId {
        let id = TrackId(self.project.next_id());
        self.run(Command::AddTrack {
            name: format!("track {}", id.0),
        });
        id
    }

    fn asset(
        &mut self,
        name: &str,
        hash: String,
        channels: u16,
        rate: u32,
        frames: i64,
    ) -> AssetId {
        let id = AssetId(self.project.next_id());
        self.run(Command::AddAsset {
            rel_path: name.into(),
            content_hash: hash,
            channels,
            sample_rate: rate,
            frames,
        });
        id
    }

    fn wav(
        &mut self,
        name: &str,
        samples: &[f32],
        channels: u16,
        rate: u32,
        format: OutputFormat,
    ) -> AssetId {
        let bytes = encode_wav(samples, channels, rate, format, Dither::None).unwrap();
        let path = self.media.path().join(name);
        fs::write(&path, &bytes).unwrap();
        let frames = (samples.len() / usize::from(channels)) as i64;
        self.asset(name, hash_file(&path).unwrap(), channels, rate, frames)
    }

    fn clip(&mut self, track: TrackId, asset: AssetId, start: i64, frames: i64) -> ClipId {
        let id = ClipId(self.project.next_id());
        self.run(Command::AddClip {
            track,
            asset,
            start: Tick(start),
            source_offset: 0,
            source_frames: frames,
        });
        id
    }

    fn mix(&mut self, track: TrackId, gain: f32, pan: f32) {
        self.run(Command::SetTrackMix {
            id: track,
            mix: TrackMix {
                gain,
                pan,
                mute: false,
                solo: false,
            },
        });
    }

    fn device(&mut self, track: TrackId, kind: &str, gain: f64) {
        self.run(Command::AddDevice {
            track,
            position: 0,
            kind: ModuleKind::new(kind).unwrap(),
            module_version: 1,
            enabled: true,
            params: [(ParamKey::new("gain_db").unwrap(), gain)].into(),
        });
    }

    fn export(&self, settings: &ExportSettings) -> Result<Artifact, Error> {
        evidence::render(
            &self.project,
            self.media.path().to_owned(),
            settings,
            &AtomicBool::new(false),
        )
    }

    fn record(&self, name: &str, settings: &ExportSettings, artifact: &Artifact) {
        let fields = &artifact.fields;
        let sha = fields["sha256"].as_str().unwrap();
        let assets = self.project.assets().values().map(|asset| json!({
            "id": asset.id.0, "name": asset.rel_path, "frames": asset.frames,
            "channels": asset.channels, "rate": asset.sample_rate,
            "bytes": fs::metadata(self.media.path().join(&asset.rel_path)).ok().map(|meta| meta.len()),
            "blake3": asset.content_hash, "decoded_bytes": purloom_audio_io::needed_bytes(asset, DEFAULT_RATE)
        })).collect::<Vec<_>>();
        let manifest = json!({"report": fields, "fault": artifact.fault.map(|fault| fault.0),
            "fixture_version": "lotus-46-v2", "reference_probe_sha256": REFERENCE_PROBE_SHA256,
            "os": std::env::consts::OS, "arch": std::env::consts::ARCH,
            "asset_budget_bytes": ASSET_BUDGET, "assets": assets, "settings": format!("{settings:?}")});
        verify_sha256(self.media.path(), name, &artifact.bytes, sha);
        fs::write(
            self.media.path().join(format!("{name}.receipt.json")),
            serde_json::to_vec_pretty(&manifest).unwrap(),
        )
        .unwrap();
    }
}

pub(crate) fn verify_sha256(directory: &Path, name: &str, bytes: &[u8], expected: &str) {
    fs::write(directory.join(name), bytes).unwrap();
    let result = match ProcessCommand::new("shasum")
        .args(["-a", "256", name])
        .current_dir(directory)
        .output()
    {
        Ok(output) => Ok((output, false)),
        Err(err) if cfg!(windows) && err.kind() == std::io::ErrorKind::NotFound => {
            match ProcessCommand::new("sha256sum")
                .arg(name)
                .current_dir(directory)
                .output()
            {
                Ok(output) => Ok((output, false)),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    ProcessCommand::new("certutil")
                        .args(["-hashfile", name, "SHA256"])
                        .current_dir(directory)
                        .output()
                        .map(|output| (output, true))
                }
                Err(err) => Err(err),
            }
        }
        Err(err) => Err(err),
    };
    let (result, is_certutil) = result.unwrap();
    fs::write(
        directory.join(format!("{name}.shasum.stdout")),
        &result.stdout,
    )
    .unwrap();
    fs::write(
        directory.join(format!("{name}.shasum.stderr")),
        &result.stderr,
    )
    .unwrap();
    fs::write(
        directory.join(format!("{name}.shasum.exit")),
        format!("{:?}\n", result.status.code()),
    )
    .unwrap();
    assert!(result.status.success());
    let stdout = std::str::from_utf8(&result.stdout).unwrap();
    let actual = if is_certutil {
        stdout
            .lines()
            .map(str::trim)
            .find(|line| line.len() == 64 && line.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(str::to_ascii_lowercase)
    } else {
        stdout
            .split_whitespace()
            .next()
            .map(|token| token.trim_start_matches('\\').to_ascii_lowercase())
    };
    assert_eq!(actual.as_deref(), Some(expected));
}

fn settings(format: OutputFormat, range: ExportRange) -> ExportSettings {
    let tail = match &range {
        ExportRange::Arrangement => Tail::Auto,
        ExportRange::Ticks(_) => Tail::Frames(0),
    };
    ExportSettings {
        format,
        range,
        tail,
        ..evidence::default_settings()
    }
}

fn decode(bytes: &[u8]) -> (WavSpec, Vec<f32>) {
    let mut reader = WavReader::new(bytes).unwrap();
    let spec = reader.spec();
    let channels = usize::from(spec.channels);
    let mut samples = Vec::new();
    let mut buffer = vec![0.0; 1000 * channels];
    loop {
        let frames = reader.read_frames(&mut buffer).unwrap();
        if frames == 0 {
            return (spec, samples);
        }
        samples.extend_from_slice(&buffer[..frames * channels]);
    }
}

fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn check_wav(artifact: &Artifact, format: OutputFormat, frames: u64) -> Vec<f32> {
    let (spec, samples) = decode(&artifact.bytes);
    let (sample_format, header, frame_bytes) = match format {
        OutputFormat::Pcm16 => (SampleFormat::Int16, 44, 4),
        OutputFormat::Pcm24 => (SampleFormat::Int24, 44, 6),
        OutputFormat::Float32 => (SampleFormat::Float32, 58, 8),
    };
    assert_eq!(
        spec,
        WavSpec {
            channels: 2,
            sample_rate: DEFAULT_RATE,
            format: sample_format,
            frames
        }
    );
    assert_eq!(artifact.fields["frames"], spec.frames);
    assert_eq!(artifact.fields["channels"], spec.channels);
    assert_eq!(artifact.fields["rate"], spec.sample_rate);
    assert_eq!(artifact.fields["bytes"], artifact.bytes.len());
    assert_eq!(artifact.fields["sha256"], digest(&artifact.bytes));
    assert_eq!(&artifact.bytes[..4], b"RIFF");
    assert_eq!(&artifact.bytes[8..16], b"WAVEfmt ");
    assert_eq!(
        u64::from(u32_at(&artifact.bytes, 4)) + 8,
        header as u64 + frames * frame_bytes
    );
    assert_eq!(&artifact.bytes[header - 8..header - 4], b"data");
    assert_eq!(
        u64::from(u32_at(&artifact.bytes, header - 4)),
        frames * frame_bytes
    );
    if format == OutputFormat::Float32 {
        assert_eq!(&artifact.bytes[38..42], b"fact");
        assert_eq!(u64::from(u32_at(&artifact.bytes, 46)), frames);
    }
    assert_eq!(samples.len() as u64, frames * 2);
    assert!(samples.iter().all(|sample| sample.is_finite()));
    samples
}

fn check_clean(artifact: &Artifact, clipped: u64) {
    assert_eq!(artifact.fault, None);
    assert_eq!(artifact.fields["clipped"], clipped);
    assert_eq!(artifact.fields["sanitized"], 0);
    assert_eq!(artifact.fields["audible_errors"], 0);
    assert_eq!(artifact.fields["diagnostics"], json!([]));
}

fn repeat(fixture: &Fixture, settings: &ExportSettings, name: &str) -> Artifact {
    let first = fixture.export(settings).unwrap();
    let second = fixture.export(settings).unwrap();
    fixture.record(name, settings, &first);
    assert_eq!(first.bytes, second.bytes);
    assert_eq!(first.fields, second.fields);
    assert_eq!(first.fault, second.fault);
    first
}

fn clipping(label: &str, frames: i64, gain: Option<f32>) -> Fixture {
    let mut fixture = Fixture::new(label);
    let asset = fixture.wav(
        "loud.wav",
        &vec![0.75; 2 * frames as usize],
        2,
        DEFAULT_RATE,
        OutputFormat::Float32,
    );
    let first = fixture.track();
    let second = fixture.track();
    fixture.clip(first, asset, 0, frames);
    fixture.clip(second, asset, 0, frames);
    if let Some(gain) = gain {
        fixture.mix(first, gain, 0.0);
        fixture.mix(second, gain, 0.0);
    }
    fixture
}

#[test]
fn f1_clipping_and_range() {
    let fixture = clipping("f1", 1000, None);
    let middle = clipping("f1-middle", 3000, None);
    for ((tag, format), (clipped, bytes, sha, expected_rms)) in FORMATS.into_iter().zip([
        (
            1488,
            6044,
            "88fcaaae7a5a1900430dcc433364bce8fdd18c0d9ca40ddbcb8c236bf7fff78d",
            0.910_129_529_307_003_5,
        ),
        (
            1484,
            8058,
            "bb90f83eace151e77fb7dd470a1046e61b382baee62677774254dc5141afd59a",
            1.29296322695195,
        ),
    ]) {
        let export = settings(format, ExportRange::Arrangement);
        let artifact = repeat(&fixture, &export, &format!("F1-{tag}.wav"));
        check_clean(&artifact, clipped);
        let samples = check_wav(&artifact, format, 1000);
        assert_eq!(artifact.fields["peak"], 1.5);
        assert_eq!(artifact.bytes.len(), bytes);
        assert_eq!(artifact.fields["sha256"], sha);
        for channel in 0..2 {
            assert!((rms(&samples, channel) - expected_rms).abs() < 1e-12);
        }

        let export = settings(format, ExportRange::Ticks(Tick(40)..Tick(80)));
        let artifact = repeat(&middle, &export, &format!("F1-middle-{tag}.wav"));
        check_clean(&artifact, 2000);
        check_wav(&artifact, format, 1000);
        assert_eq!(artifact.fields["peak"], 1.5);
        assert_eq!(
            artifact.bytes,
            encode_wav(&[1.5; 2000], 2, DEFAULT_RATE, format, Dither::None).unwrap()
        );
    }

    let quiet = clipping("f1-half", 1000, Some(0.5));
    let export = settings(OutputFormat::Float32, ExportRange::Arrangement);
    let artifact = repeat(&quiet, &export, "F1-half-float32.wav");
    check_clean(&artifact, 0);
    check_wav(&artifact, OutputFormat::Float32, 1000);
    assert_eq!(artifact.fields["peak"], 0.75);
}

#[test]
fn f2_silence_full_wav_sha_vectors() {
    let fixture = Fixture::new("f2");
    for ((tag, format), (bytes, sha)) in FORMATS.into_iter().zip([
        (
            576_044,
            "af49089ff49f4ebe4e67e7ab4bfa3461454e312b948a91f153c48b3c5da2f4d8",
        ),
        (
            768_058,
            "c4d2ca210b0a7964039cc9e2c723fdb5c75918eabb8f63ad7ca499988c4a32aa",
        ),
    ]) {
        let export = settings(format, ExportRange::Ticks(Tick(0)..Tick(3840)));
        let artifact = repeat(&fixture, &export, &format!("F2-{tag}.wav"));
        check_clean(&artifact, 0);
        let samples = check_wav(&artifact, format, 96_000);
        assert_eq!(artifact.fields["peak"].as_f64(), Some(0.0));
        assert!(samples.iter().all(|sample| sample.to_bits() == 0));
        assert_eq!(artifact.bytes.len(), bytes);
        assert_eq!(artifact.fields["sha256"], sha);
    }
    let fault = fixture.export(&evidence::default_settings()).err().unwrap();
    assert_eq!(fault.0, "NOTHING_TO_EXPORT");
}

fn noise(samples: usize, seed: u32) -> Vec<f32> {
    (0..samples as u32)
        .map(|index| {
            let mixed = index
                .wrapping_mul(2_654_435_761)
                .wrapping_add(seed.wrapping_mul(40_503));
            (mixed >> 22) as f32 / 1024.0 - 0.5
        })
        .collect()
}

fn effects_fixture() -> Fixture {
    let mut fixture = Fixture::new("f3-700-ticks");
    let stereo = fixture.wav(
        "a.wav",
        &noise(12_000, 21),
        2,
        DEFAULT_RATE,
        OutputFormat::Float32,
    );
    let mono = fixture.wav("b.wav", &noise(5000, 22), 1, 44_100, OutputFormat::Pcm16);
    let stretch = fixture.wav(
        "c.wav",
        &noise(24_000, 23),
        2,
        DEFAULT_RATE,
        OutputFormat::Float32,
    );
    let equalizer_track = fixture.track();
    let resampled_track = fixture.track();
    let stretched_track = fixture.track();
    fixture.mix(equalizer_track, 0.8, -0.3);
    fixture.mix(resampled_track, 0.6, 0.4);
    fixture.mix(stretched_track, 1.0, 0.0);
    fixture.clip(equalizer_track, stereo, 0, 6000);
    fixture.clip(resampled_track, mono, 80, 5000);
    let stretched = fixture.clip(stretched_track, stretch, 0, 12_000);
    fixture.device(equalizer_track, "purloom.peq", 0.75);
    fixture.device(resampled_track, "purloom.gain", 0.45);
    let tempo_map = TempoMap::new(
        Tempo::from_bpm(120).unwrap(),
        &[(Tick(200), Tempo::from_bpm(90).unwrap())],
    )
    .unwrap();
    fixture.run(Command::SetTempoMap { tempo_map });
    fixture.run(Command::SetClipStretch {
        id: stretched,
        length: Some(Tick(700)),
    });
    fixture
}

fn rms(samples: &[f32], channel: usize) -> f64 {
    let (sum, count) = samples
        .iter()
        .skip(channel)
        .step_by(2)
        .fold((0.0, 0), |(sum, count), &sample| {
            (sum + f64::from(sample).powi(2), count + 1)
        });
    (sum / f64::from(count)).sqrt()
}

fn peak(samples: &[f32], channel: usize) -> f64 {
    samples
        .iter()
        .skip(channel)
        .step_by(2)
        .map(|sample| f64::from(sample.abs()))
        .fold(0.0, f64::max)
}

fn assert_rms(actual: f64, expected: f64) {
    if expected == 0.0 {
        assert_eq!(actual, 0.0);
    } else {
        assert!(
            (actual - expected).abs() / expected <= 1e-6,
            "RMS {actual} vs {expected}"
        );
    }
}

fn compare_samples(actual: &[f32], reference: &[f32]) -> Value {
    assert_eq!(actual.len(), reference.len());
    let channels = (0..2).map(|channel| {
        let mut max_delta: f64 = 0.0;
        let mut squared_sum = 0.0;
        let mut count = 0;
        for (&actual, &reference) in actual.iter().zip(reference).skip(channel).step_by(2) {
            let delta = (f64::from(actual) - f64::from(reference)).abs() / PCM24_LSB;
            max_delta = max_delta.max(delta);
            squared_sum += delta * delta;
            count += 1;
        }
        let delta_rms = (squared_sum / f64::from(count)).sqrt();
        let peak_delta = (peak(actual, channel) - peak(reference, channel)).abs() / PCM24_LSB;
        assert!(max_delta <= 8.0 && delta_rms <= 2.0 && peak_delta <= 8.0,
            "channel {channel}: sample delta {max_delta}, RMS delta {delta_rms}, peak delta {peak_delta} LSB");
        assert_rms(rms(actual, channel), rms(reference, channel));
        json!({"channel": channel, "max_delta_lsb": max_delta, "delta_rms_lsb": delta_rms,
            "decoded_peak_delta_lsb": peak_delta, "calibration_suggestion_lsb": (2.0 * max_delta).max(2.0)})
    }).collect::<Vec<_>>();
    json!(channels)
}

#[test]
fn f3_effects_stretch_resampling_and_tempo() {
    let fixture = effects_fixture();
    for ((tag, format), (bytes, reference_sha, reference_rms)) in FORMATS.into_iter().zip([
        (
            131_834,
            "d65abb18b3636de7ed2687da4051f79ee9db8305df6aef9764a70ed3f71d5cd4",
            [0.35058896428541675, 0.328_606_340_806_185_3],
        ),
        (
            175_778,
            "a5290d011fb6fbd2ea458ec6121c8058848269d0aca3d30b309efc862e16a755",
            [0.350_588_964_304_087_5, 0.32860634046641185],
        ),
    ]) {
        let export = settings(format, ExportRange::Arrangement);
        let name = format!("F3-{tag}.wav");
        let artifact = repeat(&fixture, &export, &name);
        check_clean(&artifact, 0);
        let samples = check_wav(&artifact, format, 21_965);
        assert_eq!(artifact.bytes.len(), bytes);
        let pre_clip_peak = artifact.fields["peak"].as_f64().unwrap();
        let expected_peak = f64::from(f32::from_bits(0x3f7b5904));
        assert!((pre_clip_peak - expected_peak).abs() <= 8.0 * PCM24_LSB);
        for (channel, expected) in reference_rms.into_iter().enumerate() {
            assert_rms(rms(&samples, channel), expected);
        }
        let comparison = std::env::var_os("PURLOOM_MCP_F3_REFERENCE_DIR").map(|root| {
            let reference = fs::read(PathBuf::from(root).join(&name)).unwrap();
            assert_eq!(digest(&reference), reference_sha);
            let header = if format == OutputFormat::Pcm24 {
                44
            } else {
                58
            };
            assert_eq!(artifact.bytes[..header], reference[..header]);
            let (_, reference_samples) = decode(&reference);
            compare_samples(&samples, &reference_samples)
        });
        fs::write(
            fixture.media.path().join(format!("{name}.comparison.json")),
            json!({
                "reference_sha256": reference_sha, "decoded_comparison": comparison,
                "pre_clip_peak_delta_lsb": (pre_clip_peak - expected_peak).abs() / PCM24_LSB,
                "decoded_peak": [peak(&samples, 0), peak(&samples, 1)],
                "decoded_rms": [rms(&samples, 0), rms(&samples, 1)]
            })
            .to_string(),
        )
        .unwrap();
    }
}

#[test]
fn audible_missing_asset_keeps_the_completed_wav_evidence() {
    let mut fixture = clipping("audible-missing", 1000, Some(0.5));
    let absent = fixture.asset("absent.wav", "0".repeat(64), 2, DEFAULT_RATE, 1000);
    let track = fixture.track();
    fixture.clip(track, absent, 0, 1000);
    let export = evidence::default_settings();
    let artifact = repeat(&fixture, &export, "audible-missing.wav");
    assert_eq!(artifact.fault.map(|fault| fault.0), Some("AUDIBLE_ERRORS"));
    assert_eq!(artifact.fields["audible_errors"], 1);
    assert_eq!(artifact.fields["sanitized"], 0);
    let diagnostics = artifact.fields["diagnostics"].as_array().unwrap();
    assert!(diagnostics.iter().any(|diagnostic| diagnostic["kind"]
        .as_str()
        .is_some_and(|kind| kind.starts_with("AssetUnavailable("))));
    assert_eq!(artifact.fields["peak"], 0.75);
    check_wav(&artifact, OutputFormat::Pcm24, 1000);
}

#[test]
fn asset_budget_rejects_a_plan_before_decoding() {
    let mut fixture = Fixture::new("asset-budget");
    let frames = (ASSET_BUDGET / 8 + 1) as i64;
    let asset = fixture.asset("over-budget.wav", "0".repeat(64), 2, DEFAULT_RATE, frames);
    let track = fixture.track();
    fixture.clip(track, asset, 0, 1000);
    assert_eq!(
        fixture.export(&evidence::default_settings()).err(),
        Some(evidence::LIMIT)
    );
    assert!(!fixture.media.path().join("over-budget.wav").exists());
}
