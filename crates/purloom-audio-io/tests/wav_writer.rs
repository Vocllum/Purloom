mod common;

use std::cell::RefCell;
use std::cmp::Ordering;
use std::io::{self, Write};
use std::rc::Rc;

use common::{Encoding, WavBuilder};
use purloom_audio_io::{
    encode_wav, Dither, Error, OutputFormat, SampleFormat, WavReader, WavSpec, WavWriter,
    WriteReport, MAX_CHANNELS, MAX_SAMPLE_RATE, MIN_SAMPLE_RATE,
};

const FORMATS: [OutputFormat; 3] = [
    OutputFormat::Pcm16,
    OutputFormat::Pcm24,
    OutputFormat::Float32,
];

fn header_len(format: OutputFormat, channels: u16) -> usize {
    match (format, channels > 2) {
        (OutputFormat::Float32, false) => 58,
        (OutputFormat::Float32, true) => 80,
        (_, false) => 44,
        (_, true) => 68,
    }
}

fn riff_overhead(format: OutputFormat, channels: u16) -> u64 {
    header_len(format, channels) as u64 - 8
}

fn sample_bytes(format: OutputFormat) -> usize {
    match format {
        OutputFormat::Pcm16 => 2,
        OutputFormat::Pcm24 => 3,
        OutputFormat::Float32 => 4,
    }
}

fn le16(value: u16) -> [u8; 2] {
    value.to_le_bytes()
}

fn le32(value: u32) -> [u8; 4] {
    value.to_le_bytes()
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn join(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

fn write_chunked(
    format: OutputFormat,
    dither: Dither,
    rate: u32,
    channels: u16,
    samples: &[f32],
    chunk_frames: usize,
) -> (Vec<u8>, WriteReport) {
    let frames = (samples.len() / usize::from(channels)) as u64;
    let mut out = Vec::new();
    let mut writer = WavWriter::new(&mut out, rate, channels, format, dither, frames).unwrap();
    for chunk in samples.chunks(chunk_frames.max(1) * usize::from(channels)) {
        writer.write_frames(chunk).unwrap();
    }
    let report = writer.finish().unwrap();
    (out, report)
}

fn write_whole(
    format: OutputFormat,
    dither: Dither,
    rate: u32,
    channels: u16,
    samples: &[f32],
) -> (Vec<u8>, WriteReport) {
    write_chunked(format, dither, rate, channels, samples, samples.len())
}

fn decode(bytes: &[u8]) -> (WavSpec, Vec<f32>) {
    let mut reader = WavReader::new(bytes).unwrap();
    let spec = reader.spec();
    let channels = usize::from(spec.channels);
    let mut all = Vec::new();
    let mut buffer = vec![0.0; 1_000 * channels];
    loop {
        let frames = reader.read_frames(&mut buffer).unwrap();
        if frames == 0 {
            break;
        }
        all.extend_from_slice(&buffer[..frames * channels]);
    }
    (spec, all)
}

fn raw_file(channels: u16, rate: u32, encoding: Encoding, data: Vec<u8>) -> Vec<u8> {
    let builder = WavBuilder::new(channels, rate, encoding);
    builder.build_raw(builder.fmt_chunk(), data)
}

fn i16_codes(data: &[u8]) -> Vec<i32> {
    data.chunks_exact(2)
        .map(|pair| i32::from(i16::from_le_bytes([pair[0], pair[1]])))
        .collect()
}

fn i24_codes(data: &[u8]) -> Vec<i32> {
    data.chunks_exact(3)
        .map(|triple| i32::from_le_bytes([0, triple[0], triple[1], triple[2]]) >> 8)
        .collect()
}

fn lcg(state: &mut u64) -> u64 {
    *state = state
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    *state >> 16
}

fn signal(frames: usize, channels: usize, seed: u64) -> Vec<f32> {
    let mut state = seed;
    let mut samples: Vec<f32> = (0..frames * channels)
        .map(|_| (lcg(&mut state) % 2_000_001) as f32 / 1_000_000.0 * 1.2 - 1.2)
        .collect();
    for (slot, value) in [1.0, -1.0, 0.0, 2.0, -2.0, 32_767.0 / 32_768.0]
        .into_iter()
        .enumerate()
    {
        let at = slot * 3 % samples.len().max(1);
        if let Some(sample) = samples.get_mut(at) {
            *sample = value;
        }
    }
    samples
}

fn round_ties_even_ratio(numerator: i64, denominator: i64) -> i64 {
    let floor = numerator.div_euclid(denominator);
    let remainder = numerator.rem_euclid(denominator);
    match (2 * remainder).cmp(&denominator) {
        Ordering::Less => floor,
        Ordering::Greater => floor + 1,
        Ordering::Equal if floor.rem_euclid(2) == 0 => floor,
        Ordering::Equal => floor + 1,
    }
}

#[derive(Clone, Default)]
struct SharedSink(Rc<RefCell<Vec<u8>>>);

impl SharedSink {
    fn written(&self) -> usize {
        self.0.borrow().len()
    }

    fn bytes(&self) -> Vec<u8> {
        self.0.borrow().clone()
    }
}

impl Write for SharedSink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct LimitedSink {
    accept: usize,
    flush_fails: bool,
}

impl Write for LimitedSink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.accept == 0 {
            return Err(io::Error::other("sink full"));
        }
        let taken = buf.len().min(self.accept);
        self.accept -= taken;
        Ok(taken)
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.flush_fails {
            Err(io::Error::other("flush failed"))
        } else {
            Ok(())
        }
    }
}

const EXTENSIBLE_GUID_TAIL: [u8; 14] = [
    0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71,
];

struct HeaderCase {
    format: OutputFormat,
    channels: u16,
    rate: u32,
    frames: u64,
    header: Vec<u8>,
}

fn header_cases() -> Vec<HeaderCase> {
    vec![
        HeaderCase {
            format: OutputFormat::Pcm16,
            channels: 1,
            rate: 44_100,
            frames: 3,
            header: join(&[
                b"RIFF",
                &le32(42),
                b"WAVE",
                b"fmt ",
                &le32(16),
                &le16(1),
                &le16(1),
                &le32(44_100),
                &le32(88_200),
                &le16(2),
                &le16(16),
                b"data",
                &le32(6),
            ]),
        },
        HeaderCase {
            format: OutputFormat::Pcm16,
            channels: 2,
            rate: 48_000,
            frames: 3,
            header: join(&[
                b"RIFF",
                &le32(48),
                b"WAVE",
                b"fmt ",
                &le32(16),
                &le16(1),
                &le16(2),
                &le32(48_000),
                &le32(192_000),
                &le16(4),
                &le16(16),
                b"data",
                &le32(12),
            ]),
        },
        HeaderCase {
            format: OutputFormat::Pcm24,
            channels: 1,
            rate: 96_000,
            frames: 2,
            header: join(&[
                b"RIFF",
                &le32(42),
                b"WAVE",
                b"fmt ",
                &le32(16),
                &le16(1),
                &le16(1),
                &le32(96_000),
                &le32(288_000),
                &le16(3),
                &le16(24),
                b"data",
                &le32(6),
            ]),
        },
        HeaderCase {
            format: OutputFormat::Pcm24,
            channels: 2,
            rate: 44_100,
            frames: 5,
            header: join(&[
                b"RIFF",
                &le32(66),
                b"WAVE",
                b"fmt ",
                &le32(16),
                &le16(1),
                &le16(2),
                &le32(44_100),
                &le32(264_600),
                &le16(6),
                &le16(24),
                b"data",
                &le32(30),
            ]),
        },
        HeaderCase {
            format: OutputFormat::Float32,
            channels: 1,
            rate: 48_000,
            frames: 4,
            header: join(&[
                b"RIFF",
                &le32(66),
                b"WAVE",
                b"fmt ",
                &le32(18),
                &le16(3),
                &le16(1),
                &le32(48_000),
                &le32(192_000),
                &le16(4),
                &le16(32),
                &le16(0),
                b"fact",
                &le32(4),
                &le32(4),
                b"data",
                &le32(16),
            ]),
        },
        HeaderCase {
            format: OutputFormat::Float32,
            channels: 2,
            rate: 192_000,
            frames: 7,
            header: join(&[
                b"RIFF",
                &le32(106),
                b"WAVE",
                b"fmt ",
                &le32(18),
                &le16(3),
                &le16(2),
                &le32(192_000),
                &le32(1_536_000),
                &le16(8),
                &le16(32),
                &le16(0),
                b"fact",
                &le32(4),
                &le32(7),
                b"data",
                &le32(56),
            ]),
        },
        HeaderCase {
            format: OutputFormat::Pcm16,
            channels: 3,
            rate: 44_100,
            frames: 2,
            header: join(&[
                b"RIFF",
                &le32(72),
                b"WAVE",
                b"fmt ",
                &le32(40),
                &le16(0xFFFE),
                &le16(3),
                &le32(44_100),
                &le32(264_600),
                &le16(6),
                &le16(16),
                &le16(22),
                &le16(16),
                &le32(0),
                &le16(1),
                &EXTENSIBLE_GUID_TAIL,
                b"data",
                &le32(12),
            ]),
        },
        HeaderCase {
            format: OutputFormat::Pcm24,
            channels: 6,
            rate: 96_000,
            frames: 3,
            header: join(&[
                b"RIFF",
                &le32(114),
                b"WAVE",
                b"fmt ",
                &le32(40),
                &le16(0xFFFE),
                &le16(6),
                &le32(96_000),
                &le32(1_728_000),
                &le16(18),
                &le16(24),
                &le16(22),
                &le16(24),
                &le32(0),
                &le16(1),
                &EXTENSIBLE_GUID_TAIL,
                b"data",
                &le32(54),
            ]),
        },
        HeaderCase {
            format: OutputFormat::Float32,
            channels: 8,
            rate: 48_000,
            frames: 2,
            header: join(&[
                b"RIFF",
                &le32(136),
                b"WAVE",
                b"fmt ",
                &le32(40),
                &le16(0xFFFE),
                &le16(8),
                &le32(48_000),
                &le32(1_536_000),
                &le16(32),
                &le16(32),
                &le16(22),
                &le16(32),
                &le32(0),
                &le16(3),
                &EXTENSIBLE_GUID_TAIL,
                b"fact",
                &le32(4),
                &le32(2),
                b"data",
                &le32(64),
            ]),
        },
        HeaderCase {
            format: OutputFormat::Pcm16,
            channels: 128,
            rate: 192_000,
            frames: 1,
            header: join(&[
                b"RIFF",
                &le32(316),
                b"WAVE",
                b"fmt ",
                &le32(40),
                &le16(0xFFFE),
                &le16(128),
                &le32(192_000),
                &le32(49_152_000),
                &le16(256),
                &le16(16),
                &le16(22),
                &le16(16),
                &le32(0),
                &le16(1),
                &EXTENSIBLE_GUID_TAIL,
                b"data",
                &le32(256),
            ]),
        },
    ]
}

#[test]
fn headers_match_the_riff_layout_byte_for_byte() {
    for case in header_cases() {
        let HeaderCase {
            format,
            channels,
            rate,
            frames,
            header,
        } = case;
        let samples = vec![0.0; frames as usize * usize::from(channels)];
        let (bytes, report) = write_whole(format, Dither::None, rate, channels, &samples);
        let label = format!("{format:?} x{channels} at {rate} Hz");
        assert_eq!(header.len(), header_len(format, channels), "{label}");
        assert_eq!(
            bytes.len(),
            header.len() + frames as usize * usize::from(channels) * sample_bytes(format),
            "{label}"
        );
        assert_eq!(&bytes[..header.len()], header.as_slice(), "{label}");
        assert!(
            bytes[header.len()..].iter().all(|&byte| byte == 0),
            "{label}"
        );
        assert_eq!(report.frames, frames, "{label}");
    }
}

#[test]
fn the_header_is_written_by_new_before_any_audio() {
    for case in header_cases() {
        let sink = SharedSink::default();
        let writer = WavWriter::new(
            sink.clone(),
            case.rate,
            case.channels,
            case.format,
            Dither::None,
            case.frames,
        )
        .unwrap();
        assert_eq!(sink.bytes(), case.header, "{:?}", case.format);
        drop(writer);
    }
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap())
}

#[test]
fn the_float_header_puts_fact_data_and_payload_at_the_documented_offsets() {
    let samples = [0.5f32, -0.25, 0.125, 1.5, -2.0, 0.0];
    for channels in [1u16, 2] {
        let frames = samples.len() / usize::from(channels);
        let data = samples.len() * 4;
        let (bytes, _) = write_whole(
            OutputFormat::Float32,
            Dither::None,
            48_000,
            channels,
            &samples,
        );
        assert_eq!(bytes.len(), 58 + data, "x{channels}");
        assert_eq!(u32_at(&bytes, 4) as usize, 50 + data, "x{channels}");
        assert_eq!(u32_at(&bytes, 16), 18, "x{channels}");
        assert_eq!(u16_at(&bytes, 20), 3, "x{channels}");
        assert_eq!(u16_at(&bytes, 36), 0, "x{channels}");
        assert_eq!(&bytes[38..42], b"fact", "x{channels}");
        assert_eq!(u32_at(&bytes, 42), 4, "x{channels}");
        assert_eq!(u32_at(&bytes, 46) as usize, frames, "x{channels}");
        assert_eq!(&bytes[50..54], b"data", "x{channels}");
        assert_eq!(u32_at(&bytes, 54) as usize, data, "x{channels}");
        assert_eq!(&bytes[58..62], &0.5f32.to_le_bytes(), "x{channels}");
    }
}

#[test]
fn pcm_headers_stay_at_forty_four_bytes_without_fact_or_extension() {
    for format in [OutputFormat::Pcm16, OutputFormat::Pcm24] {
        for channels in [1u16, 2] {
            let (bytes, _) = write_whole(format, Dither::None, 44_100, channels, &[0.5; 4]);
            assert_eq!(u32_at(&bytes, 16), 16, "{format:?} x{channels}");
            assert_eq!(&bytes[36..40], b"data", "{format:?} x{channels}");
            assert!(!bytes.windows(4).any(|window| window == b"fact"));
        }
    }
}

#[test]
fn more_than_two_channels_use_extensible_with_an_empty_channel_mask() {
    for format in FORMATS {
        let (tag, container_bits) = match format {
            OutputFormat::Pcm16 => (1, 16),
            OutputFormat::Pcm24 => (1, 24),
            OutputFormat::Float32 => (3, 32),
        };
        for channels in [3u16, 4, 6, 8, MAX_CHANNELS] {
            let label = format!("{format:?} x{channels}");
            let samples = vec![0.0; usize::from(channels) * 2];
            let (bytes, _) = write_whole(format, Dither::None, 48_000, channels, &samples);
            assert_eq!(u32_at(&bytes, 16), 40, "{label}");
            assert_eq!(u16_at(&bytes, 20), 0xFFFE, "{label}");
            assert_eq!(u16_at(&bytes, 22), channels, "{label}");
            assert_eq!(u16_at(&bytes, 34), container_bits, "{label}");
            assert_eq!(u16_at(&bytes, 36), 22, "{label}");
            assert_eq!(u16_at(&bytes, 38), container_bits, "{label}");
            assert_eq!(u32_at(&bytes, 40), 0, "{label}");
            assert_eq!(u16_at(&bytes, 44), tag, "{label}");
            assert_eq!(&bytes[46..60], EXTENSIBLE_GUID_TAIL.as_slice(), "{label}");
            let data_tag_at = if format == OutputFormat::Float32 {
                assert_eq!(&bytes[60..64], b"fact", "{label}");
                assert_eq!(u32_at(&bytes, 68), 2, "{label}");
                72
            } else {
                60
            };
            assert_eq!(&bytes[data_tag_at..data_tag_at + 4], b"data", "{label}");
            assert_eq!(header_len(format, channels), data_tag_at + 8, "{label}");
        }
    }
}

#[test]
fn two_channels_and_fewer_never_use_the_extensible_tag() {
    for format in FORMATS {
        for channels in [1u16, 2] {
            let (bytes, _) = write_whole(format, Dither::None, 48_000, channels, &[0.0; 4]);
            let expected = if format == OutputFormat::Float32 {
                3
            } else {
                1
            };
            assert_eq!(u16_at(&bytes, 20), expected, "{format:?} x{channels}");
        }
    }
}

#[test]
fn an_odd_extensible_data_length_is_padded_inside_the_riff_length() {
    let (bytes, _) = write_whole(
        OutputFormat::Pcm24,
        Dither::None,
        48_000,
        3,
        &[0.25, -0.5, 0.75],
    );
    assert_eq!(bytes.len(), 68 + 9 + 1);
    assert_eq!(u32_at(&bytes, 4), 60 + 9 + 1);
    assert_eq!(u32_at(&bytes, 64), 9);
    assert_eq!(bytes[77], 0);
    assert_eq!(
        i24_codes(&bytes[68..77]),
        [2_097_152, -4_194_304, 6_291_456]
    );
    assert_eq!(decode(&bytes).1, [0.25, -0.5, 0.75]);
}

fn write_from(
    format: OutputFormat,
    channels: u16,
    samples: &[f32],
    origin: u64,
    chunk_frames: usize,
) -> Vec<u8> {
    let frames = (samples.len() / usize::from(channels)) as u64;
    let mut out = Vec::new();
    let mut writer = WavWriter::new(&mut out, 48_000, channels, format, Dither::Tpdf, frames)
        .unwrap()
        .with_dither_origin(origin);
    for chunk in samples.chunks(chunk_frames.max(1) * usize::from(channels)) {
        writer.write_frames(chunk).unwrap();
    }
    writer.finish().unwrap();
    out
}

#[test]
fn two_partial_files_joined_equal_the_full_dithered_file_sample_for_sample() {
    let frames = 9_001usize;
    let samples = signal(frames, 2, 21);
    for format in [OutputFormat::Pcm16, OutputFormat::Pcm24] {
        let full = write_from(format, 2, &samples, 0, frames);
        let header = header_len(format, 2);
        for split in [1usize, 7, 1_000, 4_095, 4_096, 4_097, 9_000] {
            let first = write_from(format, 2, &samples[..split * 2], 0, 4_096);
            let second = write_from(format, 2, &samples[split * 2..], split as u64, 4_096);
            let joined = [&first[header..], &second[header..]].concat();
            assert!(joined == full[header..], "{format:?} split at {split}");
        }
    }
}

#[test]
fn a_dither_origin_continues_the_pinned_codes_of_the_construction() {
    let n16: [i32; 32] = [
        -2000, -692, 616, 1924, -769, 539, 1847, -846, 462, 1770, -923, 385, 1693, -1000, 308,
        1616, -1077, 231, 1539, -1154, 154, 1462, -1231, 77, 1385, -1308, 0, 1308, -1385, -77,
        1231, -1462,
    ];
    let codes16: [i32; 32] = [
        -1000, -346, 308, 963, -385, 270, 923, -422, 231, 885, -462, 193, 846, -501, 155, 808,
        -539, 116, 769, -577, 77, 730, -615, 38, 693, -654, 0, 654, -692, -39, 616, -731,
    ];
    let samples: Vec<f32> = n16.iter().map(|&n| n as f32 / 65_536.0).collect();
    let header = header_len(OutputFormat::Pcm16, 2);
    let second_half = write_from(OutputFormat::Pcm16, 2, &samples[16..], 8, 1_000);
    assert_eq!(i16_codes(&second_half[header..]), codes16[16..]);
    let from_zero = write_from(OutputFormat::Pcm16, 2, &samples[16..], 0, 1_000);
    assert_ne!(i16_codes(&from_zero[header..]), codes16[16..]);
}

#[test]
fn the_dither_origin_survives_every_chunking_of_the_writes() {
    let samples = signal(10_007, 2, 5);
    let whole = write_from(OutputFormat::Pcm16, 2, &samples, 12_345, 10_007);
    for chunk_frames in [1usize, 2, 7, 480, 4_095, 4_096, 4_097] {
        let chunked = write_from(OutputFormat::Pcm16, 2, &samples, 12_345, chunk_frames);
        assert!(chunked == whole, "chunk {chunk_frames}");
    }
    let unshifted = write_from(OutputFormat::Pcm16, 2, &samples, 0, 10_007);
    assert!(unshifted != whole);
}

#[test]
fn the_dither_counter_wraps_at_the_end_of_the_u64_range_without_panicking() {
    let samples = [0.0f32, 0.0, 0.0, 0.0, 0.0, 0.0];
    let header = header_len(OutputFormat::Pcm16, 2);
    let wrapped = write_from(OutputFormat::Pcm16, 2, &samples, u64::MAX, 3);
    let from_zero = write_from(OutputFormat::Pcm16, 2, &samples[..4], 0, 3);
    assert_eq!(
        i16_codes(&wrapped[header + 4..]),
        i16_codes(&from_zero[header..])
    );
}

#[test]
fn the_dither_origin_changes_nothing_without_dither_and_in_float() {
    let samples = signal(2_000, 2, 8);
    for format in FORMATS {
        let plain = |origin: u64| {
            let mut out = Vec::new();
            let mut writer = WavWriter::new(&mut out, 48_000, 2, format, Dither::None, 2_000)
                .unwrap()
                .with_dither_origin(origin);
            writer.write_frames(&samples).unwrap();
            writer.finish().unwrap();
            out
        };
        assert!(plain(0) == plain(777), "{format:?}");
    }
    let float_dithered = |origin: u64| {
        let mut out = Vec::new();
        let mut writer = WavWriter::new(
            &mut out,
            48_000,
            2,
            OutputFormat::Float32,
            Dither::Tpdf,
            2_000,
        )
        .unwrap()
        .with_dither_origin(origin);
        writer.write_frames(&samples).unwrap();
        writer.finish().unwrap();
        out
    };
    assert!(float_dithered(0) == float_dithered(777));
}

#[test]
fn every_sixteen_bit_code_survives_reader_writer_reader() {
    let codes: Vec<i16> = (i16::MIN..=i16::MAX).collect();
    let mono: Vec<u8> = codes.iter().flat_map(|code| code.to_le_bytes()).collect();
    let stereo: Vec<u8> = codes
        .iter()
        .zip(codes.iter().rev())
        .flat_map(|(left, right)| [left.to_le_bytes(), right.to_le_bytes()].concat())
        .collect();
    for (channels, data) in [(1u16, mono), (2, stereo)] {
        let original = raw_file(channels, 44_100, Encoding::Int16, data);
        let (spec, decoded) = decode(&original);
        assert_eq!(spec.format, SampleFormat::Int16);
        assert_eq!(spec.frames, 65_536);
        for chunk_frames in [65_536, 4_096, 1_000, 1] {
            let (rewritten, report) = write_chunked(
                OutputFormat::Pcm16,
                Dither::None,
                44_100,
                channels,
                &decoded,
                chunk_frames,
            );
            assert!(
                rewritten == original,
                "x{channels} chunk {chunk_frames}: file differs"
            );
            assert_eq!(
                report,
                WriteReport {
                    frames: 65_536,
                    clipped: 0,
                    peak: 1.0,
                    sanitized: 0
                }
            );
        }
        let (_, again) = decode(&original);
        assert_eq!(again, decoded);
    }
}

fn twenty_four_bit_codes() -> Vec<i32> {
    let top = 1 << 23;
    let mut codes: Vec<i32> = Vec::new();
    codes.extend(-top..-top + 4_096);
    codes.extend(top - 4_096..top);
    codes.extend(-2_048..2_048);
    for bit in 0..23 {
        let power = 1 << bit;
        codes.extend([power, -power, power - 1, 1 - power]);
    }
    codes.extend((-top..top).step_by(251));
    codes
}

#[test]
fn first_last_and_strided_twenty_four_bit_codes_survive_reader_writer_reader() {
    let mut codes = twenty_four_bit_codes();
    if codes.len() % 2 == 0 {
        codes.push(12_345);
    }
    assert!(codes.len() > 60_000);
    let pack = |codes: &[i32]| -> Vec<u8> {
        codes
            .iter()
            .flat_map(|code| code.to_le_bytes().into_iter().take(3))
            .collect()
    };
    let mono = pack(&codes);
    assert_eq!(mono.len() % 2, 1);
    let even = &codes[..codes.len() - 1];
    let reversed: Vec<i32> = even.iter().rev().copied().collect();
    let stereo = pack(
        &even
            .iter()
            .zip(&reversed)
            .flat_map(|(left, right)| [*left, *right])
            .collect::<Vec<_>>(),
    );
    for (channels, data) in [(1u16, mono), (2, stereo)] {
        let original = raw_file(channels, 96_000, Encoding::Int24, data);
        let (spec, decoded) = decode(&original);
        assert_eq!(spec.format, SampleFormat::Int24);
        for chunk_frames in [usize::MAX / 8, 4_097, 63] {
            let (rewritten, report) = write_chunked(
                OutputFormat::Pcm24,
                Dither::None,
                96_000,
                channels,
                &decoded,
                chunk_frames,
            );
            assert!(
                rewritten == original,
                "x{channels} chunk {chunk_frames}: file differs"
            );
            assert_eq!(report.clipped, 0);
            assert_eq!(report.frames, spec.frames);
        }
    }
}

#[test]
fn float_samples_survive_bit_exactly_and_beyond_full_scale() {
    let mut values: Vec<f32> = vec![
        1.0,
        -1.0,
        0.1,
        -0.3,
        1.5,
        -3.25,
        1.0e-38,
        1.0e-40,
        -1.0e-40,
        f32::from_bits(1),
        f32::MIN_POSITIVE,
        f32::MAX,
        f32::MIN,
        123_456.79,
        16_777_216.0,
    ];
    let mut state = 7;
    while values.len() < 5_000 {
        let value =
            f32::from_bits((lcg(&mut state) >> 8) as u32 ^ ((lcg(&mut state) as u32) << 16));
        if value.is_finite() && value != 0.0 {
            values.push(value);
        }
    }
    let (bytes, report) = write_whole(OutputFormat::Float32, Dither::None, 48_000, 1, &values);
    let (spec, decoded) = decode(&bytes);
    assert_eq!(spec.format, SampleFormat::Float32);
    let wrote: Vec<u32> = values.iter().map(|value| value.to_bits()).collect();
    let read: Vec<u32> = decoded.iter().map(|value| value.to_bits()).collect();
    assert!(wrote == read, "float bit patterns changed");
    assert_eq!(report.peak, f32::MAX);
    assert_eq!(
        report.clipped,
        values.iter().filter(|value| value.abs() > 1.0).count() as u64
    );
}

#[test]
fn sixteen_bit_codes_clamp_to_the_two_complement_range_and_count_clipping() {
    let cases: [(f32, i32, bool); 16] = [
        (0.0, 0, false),
        (1.0, 32_767, true),
        (-1.0, -32_768, false),
        (32_767.0 / 32_768.0, 32_767, false),
        (65_535.0 / 65_536.0, 32_767, true),
        (65_533.0 / 65_536.0, 32_766, false),
        (1.5, 32_767, true),
        (-1.5, -32_768, true),
        (-65_537.0 / 65_536.0, -32_768, false),
        (-32_769.0 / 32_768.0, -32_768, true),
        (100.0, 32_767, true),
        (-100.0, -32_768, true),
        (1.0e30, 32_767, true),
        (-1.0e30, -32_768, true),
        (f32::MAX, 32_767, true),
        (f32::MIN, -32_768, true),
    ];
    let samples: Vec<f32> = cases.iter().map(|case| case.0).collect();
    let (bytes, report) = write_whole(OutputFormat::Pcm16, Dither::None, 44_100, 1, &samples);
    let expected: Vec<i32> = cases.iter().map(|case| case.1).collect();
    assert_eq!(i16_codes(&bytes[44..]), expected);
    let flagged = cases.iter().filter(|case| case.2).count() as u64;
    assert_eq!(flagged, 11);
    assert_eq!(report.clipped, flagged);
    assert_eq!(report.peak, f32::MAX);
    for (value, code, clipped) in cases {
        let (single, one) = write_whole(OutputFormat::Pcm16, Dither::None, 44_100, 1, &[value]);
        assert_eq!(i16_codes(&single[44..]), [code], "{value}");
        assert_eq!(one.clipped, u64::from(clipped), "{value}");
    }
}

#[test]
fn twenty_four_bit_codes_clamp_to_the_two_complement_range_and_count_clipping() {
    let quantum = 1.0 / 16_777_216.0;
    let cases: [(f32, i32, bool); 13] = [
        (0.0, 0, false),
        (1.0, 8_388_607, true),
        (-1.0, -8_388_608, false),
        (1.0 - quantum, 8_388_607, true),
        (1.0 - 2.0 * quantum, 8_388_607, false),
        (0.5 + quantum, 4_194_304, false),
        (0.5 + 3.0 * quantum, 4_194_306, false),
        (-(0.5 + quantum), -4_194_304, false),
        (-(0.5 + 3.0 * quantum), -4_194_306, false),
        (2.0, 8_388_607, true),
        (-2.0, -8_388_608, true),
        (-(1.0 + quantum * 2.0), -8_388_608, true),
        (0.5 + 2.0 * quantum, 4_194_305, false),
    ];
    let samples: Vec<f32> = cases.iter().map(|case| case.0).collect();
    let (bytes, report) = write_whole(OutputFormat::Pcm24, Dither::None, 48_000, 1, &samples);
    let expected: Vec<i32> = cases.iter().map(|case| case.1).collect();
    assert_eq!(i24_codes(&bytes[44..44 + 3 * cases.len()]), expected);
    assert_eq!(
        report.clipped,
        cases.iter().filter(|case| case.2).count() as u64
    );
    assert_eq!(report.peak, 2.0);
}

#[test]
fn float_output_keeps_values_beyond_full_scale_and_counts_magnitudes_above_one() {
    let above_one = f32::from_bits(1.0_f32.to_bits() + 1);
    let samples = [0.5, 1.0, -1.0, above_one, -1.5, 2.0, 0.0];
    let (bytes, report) = write_whole(OutputFormat::Float32, Dither::None, 48_000, 1, &samples);
    let (_, decoded) = decode(&bytes);
    assert_eq!(decoded, samples);
    assert_eq!(report.clipped, 3);
    assert_eq!(report.peak, 2.0);
    assert_eq!(report.sanitized, 0);
}

#[test]
fn peak_is_the_largest_magnitude_before_quantisation() {
    for format in FORMATS {
        let (_, quiet) = write_whole(format, Dither::None, 48_000, 1, &[0.3, -0.7, 0.2]);
        assert_eq!(quiet.peak, 0.7, "{format:?}");
        assert_eq!(quiet.clipped, 0, "{format:?}");
        let (_, loud) = write_whole(format, Dither::None, 48_000, 1, &[0.1, -2.5, 2.0]);
        assert_eq!(loud.peak, 2.5, "{format:?}");
        assert_eq!(loud.clipped, 2, "{format:?}");
        let (_, silent) = write_whole(format, Dither::None, 48_000, 1, &[0.0, 0.0]);
        assert_eq!(silent.peak, 0.0, "{format:?}");
    }
}

#[test]
fn exact_ties_round_to_even_for_every_sixteen_bit_half_integer() {
    let samples: Vec<f32> = (-32_768..32_768)
        .map(|k| (2 * k + 1) as f32 / 65_536.0)
        .collect();
    let (bytes, report) = write_whole(OutputFormat::Pcm16, Dither::None, 44_100, 1, &samples);
    let codes = i16_codes(&bytes[44..]);
    let mut clipped = 0;
    for (index, k) in (-32_768i64..32_768).enumerate() {
        let rounded = if k.rem_euclid(2) == 0 { k } else { k + 1 };
        let expected = rounded.clamp(-32_768, 32_767);
        clipped += u64::from(expected != rounded);
        assert_eq!(i64::from(codes[index]), expected, "v = {k}.5");
    }
    assert_eq!(clipped, 1);
    assert_eq!(report.clipped, 1);
}

#[test]
fn eighth_lsb_sweep_matches_exact_integer_rounding_in_sixteen_bits() {
    let range = -262_144i64..=262_144;
    let samples: Vec<f32> = range.clone().map(|m| m as f32 / 262_144.0).collect();
    let (bytes, report) = write_chunked(
        OutputFormat::Pcm16,
        Dither::None,
        44_100,
        1,
        &samples,
        4_096,
    );
    let codes = i16_codes(&bytes[44..]);
    let mut clipped = 0;
    for (index, m) in range.enumerate() {
        let rounded = round_ties_even_ratio(m, 8);
        let expected = rounded.clamp(-32_768, 32_767);
        clipped += u64::from(expected != rounded);
        assert_eq!(i64::from(codes[index]), expected, "m = {m}");
    }
    assert_eq!(report.clipped, clipped);
    assert!(clipped > 0);
}

#[test]
fn twenty_four_bit_sweeps_match_exact_integer_rounding() {
    let mut inputs: Vec<(f32, i64, i64)> = Vec::new();
    for m in (-(1i64 << 23)..=(1 << 23)).step_by(997) {
        inputs.push((m as f32 / 67_108_864.0, m, 8));
    }
    for j in 0..=64i64 {
        let numerator = (1 << 24) - j;
        let magnitude = 1.0 - j as f32 / 16_777_216.0;
        inputs.push((magnitude, numerator, 2));
        inputs.push((-magnitude, -numerator, 2));
    }
    let samples: Vec<f32> = inputs.iter().map(|input| input.0).collect();
    let (bytes, report) = write_whole(OutputFormat::Pcm24, Dither::None, 48_000, 1, &samples);
    let codes = i24_codes(&bytes[44..44 + 3 * samples.len()]);
    let mut clipped = 0;
    for (index, (value, numerator, denominator)) in inputs.into_iter().enumerate() {
        let rounded = round_ties_even_ratio(numerator, denominator);
        let expected = rounded.clamp(-8_388_608, 8_388_607);
        clipped += u64::from(expected != rounded);
        assert_eq!(i64::from(codes[index]), expected, "x = {value}");
    }
    assert_eq!(report.clipped, clipped);
    assert!(clipped >= 2);
}

#[test]
fn non_finite_samples_are_written_as_silence_and_counted() {
    let samples = [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        -f32::NAN,
        f32::from_bits(0x7F80_0001),
        -0.0,
        0.0,
        0.5,
    ];
    for format in FORMATS {
        let (bytes, report) = write_whole(format, Dither::None, 48_000, 1, &samples);
        let header = header_len(format, 1);
        let width = sample_bytes(format);
        let silence = vec![0u8; 7 * width];
        assert_eq!(
            &bytes[header..header + 7 * width],
            silence.as_slice(),
            "{format:?}"
        );
        assert_eq!(report.sanitized, 5, "{format:?}");
        assert_eq!(report.clipped, 0, "{format:?}");
        assert_eq!(report.peak, 0.5, "{format:?}");
        let (_, decoded) = decode(&bytes);
        assert_eq!(decoded[..7], [0.0; 7], "{format:?}");
        assert!(decoded[..7].iter().all(|value| value.is_sign_positive()));
        assert_eq!(decoded[7], 0.5, "{format:?}");
    }
}

#[test]
fn negative_zero_is_normalised_without_being_counted() {
    for format in FORMATS {
        let (bytes, report) = write_whole(format, Dither::None, 48_000, 2, &[-0.0, 0.0]);
        let header = header_len(format, 2);
        assert!(
            bytes[header..].iter().all(|&byte| byte == 0),
            "{format:?} {:?}",
            &bytes[header..]
        );
        assert_eq!(report.sanitized, 0, "{format:?}");
        assert_eq!(report.peak, 0.0, "{format:?}");
    }
}

#[test]
fn tpdf_dither_has_zero_mean_and_one_sixth_variance() {
    let frames: u64 = 1 << 19;
    let (mut sum, mut sum_squares, mut inside_half) = (0.0f64, 0.0f64, 0u64);
    for frame in 0..frames {
        for channel in 0..2 {
            let value = Dither::Tpdf.sample(frame, channel, 2);
            assert!(value > -1.0 && value < 1.0, "{value}");
            sum += value;
            sum_squares += value * value;
            inside_half += u64::from(value.abs() < 0.5);
        }
    }
    let count = (2 * frames) as f64;
    let mean = sum / count;
    let variance = sum_squares / count - mean * mean;
    assert!(mean.abs() < 0.01, "mean {mean}");
    assert!(
        (variance - 1.0 / 6.0).abs() < 0.02 / 6.0,
        "variance {variance}"
    );
    let share = inside_half as f64 / count;
    assert!((share - 0.75).abs() < 0.005, "P(|d| < 1/2) = {share}");
}

#[test]
fn no_dither_adds_nothing() {
    for (frame, channel, channels) in [(0, 0, 1), (5, 1, 2), (u64::MAX, 127, 128)] {
        assert_eq!(Dither::None.sample(frame, channel, channels), 0.0);
    }
}

#[test]
fn tpdf_values_match_the_published_splitmix64_construction() {
    let pinned: [(u64, u16, u16, i64); 11] = [
        (0, 0, 1, 2_052_466_308),
        (0, 0, 2, 2_052_466_308),
        (0, 1, 2, -325_129_741),
        (1, 0, 2, -699_115_130),
        (1, 1, 2, 2_814_060_152),
        (2, 0, 2, -1_978_095_092),
        (12_345, 1, 2, -1_565_054_463),
        (4_095, 0, 2, -2_489_060_814),
        (4_096, 1, 2, -171_047_298),
        (1_000_000, 0, 1, 499_728_537),
        (7, 5, 8, -1_025_038_144),
    ];
    for (frame, channel, channels, numerator) in pinned {
        assert_eq!(
            Dither::Tpdf.sample(frame, channel, channels),
            numerator as f64 / 4_294_967_296.0,
            "frame {frame} channel {channel} of {channels}"
        );
    }
}

#[test]
fn dither_of_the_two_channels_is_uncorrelated() {
    let frames = 1usize << 18;
    let left: Vec<f64> = (0..frames as u64)
        .map(|frame| Dither::Tpdf.sample(frame, 0, 2))
        .collect();
    let right: Vec<f64> = (0..frames as u64)
        .map(|frame| Dither::Tpdf.sample(frame, 1, 2))
        .collect();
    let correlation = |a: &[f64], b: &[f64]| -> f64 {
        let count = a.len() as f64;
        let (mean_a, mean_b) = (a.iter().sum::<f64>() / count, b.iter().sum::<f64>() / count);
        let covariance: f64 = a
            .iter()
            .zip(b)
            .map(|(x, y)| (x - mean_a) * (y - mean_b))
            .sum();
        let spread_a: f64 = a.iter().map(|x| (x - mean_a).powi(2)).sum();
        let spread_b: f64 = b.iter().map(|y| (y - mean_b).powi(2)).sum();
        covariance / (spread_a * spread_b).sqrt()
    };
    let pairs = [
        ("left/right", correlation(&left, &right)),
        (
            "left[n+1]/right[n]",
            correlation(&left[1..], &right[..frames - 1]),
        ),
        (
            "right[n+1]/left[n]",
            correlation(&right[1..], &left[..frames - 1]),
        ),
        (
            "left[n+1]/left[n]",
            correlation(&left[1..], &left[..frames - 1]),
        ),
        (
            "right[n+1]/right[n]",
            correlation(&right[1..], &right[..frames - 1]),
        ),
    ];
    for (name, value) in pairs {
        assert!(value.abs() < 0.01, "{name}: {value}");
    }
    assert_eq!(left.iter().zip(&right).filter(|(a, b)| a == b).count(), 0);
}

#[test]
fn dithered_codes_of_silence_differ_between_channels() {
    let frames = 16_384;
    let (bytes, _) = write_whole(
        OutputFormat::Pcm16,
        Dither::Tpdf,
        48_000,
        2,
        &vec![0.0; frames * 2],
    );
    let codes = i16_codes(&bytes[44..]);
    assert!(codes.iter().all(|code| (-1..=1).contains(code)));
    let equal = codes
        .chunks_exact(2)
        .filter(|pair| pair[0] == pair[1])
        .count() as f64
        / frames as f64;
    assert!((0.55..0.64).contains(&equal), "{equal}");
    let nonzero = codes.iter().filter(|&&code| code != 0).count() as f64 / codes.len() as f64;
    assert!((nonzero - 0.25).abs() < 0.02, "{nonzero}");
}

#[test]
fn tpdf_error_has_zero_mean_and_quarter_lsb_variance_at_every_signal_offset() {
    let frames = 1usize << 18;
    for offset in 0..4 {
        let numerator = 4_000 + offset;
        let value = numerator as f32 / 131_072.0;
        let (bytes, report) = write_whole(
            OutputFormat::Pcm16,
            Dither::Tpdf,
            48_000,
            1,
            &vec![value; frames],
        );
        assert_eq!(report.clipped, 0);
        let target = f64::from(numerator) / 4.0;
        let errors: Vec<f64> = i16_codes(&bytes[44..])
            .into_iter()
            .map(|code| f64::from(code) - target)
            .collect();
        let count = errors.len() as f64;
        let mean = errors.iter().sum::<f64>() / count;
        let variance = errors.iter().map(|e| e * e).sum::<f64>() / count - mean * mean;
        assert!(mean.abs() < 0.01, "offset {offset}/4: mean {mean}");
        assert!(
            (variance - 0.25).abs() < 0.0075,
            "offset {offset}/4: variance {variance}"
        );
    }
}

#[test]
fn without_dither_the_error_does_not_average_out() {
    let frames = 4_096;
    let (bytes, _) = write_whole(
        OutputFormat::Pcm16,
        Dither::None,
        48_000,
        1,
        &vec![4_001.0 / 131_072.0; frames],
    );
    let codes = i16_codes(&bytes[44..]);
    assert!(codes.iter().all(|&code| code == 1_000));
}

#[test]
fn dithered_output_is_reproducible_and_differs_from_plain_rounding() {
    let samples = signal(5_000, 2, 11);
    for format in [OutputFormat::Pcm16, OutputFormat::Pcm24] {
        let (first, first_report) = write_whole(format, Dither::Tpdf, 44_100, 2, &samples);
        let (second, second_report) = write_whole(format, Dither::Tpdf, 44_100, 2, &samples);
        assert!(first == second, "{format:?}");
        assert_eq!(first_report, second_report);
        let (plain, _) = write_whole(format, Dither::None, 44_100, 2, &samples);
        assert!(first != plain, "{format:?}");
    }
}

#[test]
fn dithered_codes_match_an_independent_model_of_the_construction() {
    let n16: [i32; 32] = [
        -2000, -692, 616, 1924, -769, 539, 1847, -846, 462, 1770, -923, 385, 1693, -1000, 308,
        1616, -1077, 231, 1539, -1154, 154, 1462, -1231, 77, 1385, -1308, 0, 1308, -1385, -77,
        1231, -1462,
    ];
    let codes16: [i32; 32] = [
        -1000, -346, 308, 963, -385, 270, 923, -422, 231, 885, -462, 193, 846, -501, 155, 808,
        -539, 116, 769, -577, 77, 730, -615, 38, 693, -654, 0, 654, -692, -39, 616, -731,
    ];
    let samples: Vec<f32> = n16.iter().map(|&n| n as f32 / 65_536.0).collect();
    let (bytes, report) = write_whole(OutputFormat::Pcm16, Dither::Tpdf, 48_000, 2, &samples);
    assert_eq!(i16_codes(&bytes[44..]), codes16);
    assert_eq!(report.clipped, 0);

    let m24: [i32; 32] = [
        -50000, -15469, 19062, -46410, -11879, 22652, -42820, -8289, 26242, -39230, -4699, 29832,
        -35640, -1109, 33422, -32050, 2481, 37012, -28460, 6071, 40602, -24870, 9661, 44192,
        -21280, 13251, 47782, -17690, 16841, -48631, -14100, 20431,
    ];
    let codes24: [i32; 32] = [
        -12500, -3867, 4765, -11602, -2970, 5663, -10706, -2072, 6560, -9808, -1175, 7459, -8910,
        -278, 8356, -8013, 620, 9254, -7115, 1517, 10150, -6218, 2416, 11048, -5320, 3312, 11945,
        -4423, 4210, -12159, -3525, 5108,
    ];
    let samples: Vec<f32> = m24.iter().map(|&m| m as f32 / 33_554_432.0).collect();
    let (bytes, _) = write_whole(OutputFormat::Pcm24, Dither::Tpdf, 48_000, 2, &samples);
    assert_eq!(i24_codes(&bytes[44..]), codes24);
}

#[test]
fn clipping_is_counted_on_the_dithered_code() {
    let frames = 4_096;
    let (bytes, report) = write_whole(
        OutputFormat::Pcm16,
        Dither::Tpdf,
        48_000,
        1,
        &vec![32_767.0 / 32_768.0; frames],
    );
    let codes = i16_codes(&bytes[44..]);
    assert!(codes.iter().all(|&code| code <= 32_767));
    assert_eq!(report.clipped, 545);
    assert!(codes.iter().any(|&code| code == 32_767));
}

#[test]
fn float_output_ignores_the_dither_setting() {
    let samples = signal(2_000, 2, 5);
    let (plain, _) = write_whole(OutputFormat::Float32, Dither::None, 48_000, 2, &samples);
    let (dithered, _) = write_whole(OutputFormat::Float32, Dither::Tpdf, 48_000, 2, &samples);
    assert!(plain == dithered);
}

#[test]
fn the_default_dither_follows_the_output_format() {
    assert_eq!(OutputFormat::Pcm16.default_dither(), Dither::Tpdf);
    assert_eq!(OutputFormat::Pcm24.default_dither(), Dither::None);
    assert_eq!(OutputFormat::Float32.default_dither(), Dither::None);
}

#[test]
fn chunked_writes_equal_one_shot_writes_for_every_format_and_dither() {
    let schedule = [480usize, 481, 479, 1, 2_048];
    for format in FORMATS {
        for dither in [Dither::None, Dither::Tpdf] {
            for (channels, frames) in [(2u16, 10_007usize), (1, 10_007), (1, 10_008), (3, 4_099)] {
                let samples = signal(frames, usize::from(channels), 3 + u64::from(channels));
                let (whole, whole_report) = write_whole(format, dither, 44_100, channels, &samples);
                for chunk_frames in [1usize, 2, 3, 7, 480, 4_095, 4_096, 4_097, 10_007] {
                    let (chunked, report) =
                        write_chunked(format, dither, 44_100, channels, &samples, chunk_frames);
                    assert!(
                        chunked == whole,
                        "{format:?} {dither:?} x{channels} chunk {chunk_frames}"
                    );
                    assert_eq!(report, whole_report);
                }
                let mut out = Vec::new();
                let mut writer =
                    WavWriter::new(&mut out, 44_100, channels, format, dither, frames as u64)
                        .unwrap();
                let mut rest = samples.as_slice();
                let mut turn = 0;
                while !rest.is_empty() {
                    let take =
                        (schedule[turn % schedule.len()] * usize::from(channels)).min(rest.len());
                    writer.write_frames(&rest[..take]).unwrap();
                    rest = &rest[take..];
                    turn += 1;
                }
                let report = writer.finish().unwrap();
                assert!(out == whole, "{format:?} {dither:?} x{channels} irregular");
                assert_eq!(report, whole_report);
            }
        }
    }
}

#[test]
fn zero_length_and_empty_chunks_are_harmless() {
    for format in FORMATS {
        let mut out = Vec::new();
        let mut writer = WavWriter::new(&mut out, 48_000, 2, format, Dither::None, 0).unwrap();
        writer.write_frames(&[]).unwrap();
        let report = writer.finish().unwrap();
        assert_eq!(
            report,
            WriteReport {
                frames: 0,
                clipped: 0,
                peak: 0.0,
                sanitized: 0
            }
        );
        assert_eq!(out.len(), header_len(format, 2));
        let (spec, decoded) = decode(&out);
        assert_eq!((spec.frames, decoded.len()), (0, 0));
    }
    let (bytes, report) = write_chunked(
        OutputFormat::Pcm16,
        Dither::None,
        48_000,
        1,
        &[0.25, 0.5],
        1,
    );
    let mut out = Vec::new();
    let mut writer =
        WavWriter::new(&mut out, 48_000, 1, OutputFormat::Pcm16, Dither::None, 2).unwrap();
    writer.write_frames(&[]).unwrap();
    writer.write_frames(&[0.25]).unwrap();
    writer.write_frames(&[]).unwrap();
    writer.write_frames(&[0.5]).unwrap();
    assert_eq!(writer.finish().unwrap(), report);
    assert_eq!(out, bytes);
}

struct BoundaryCase {
    format: OutputFormat,
    channels: u16,
    largest: u64,
}

fn boundary_cases() -> Vec<BoundaryCase> {
    let table: [(OutputFormat, u16, u64); 12] = [
        (OutputFormat::Pcm16, 1, 2_147_483_629),
        (OutputFormat::Pcm16, 2, 1_073_741_814),
        (OutputFormat::Pcm16, 3, 715_827_872),
        (OutputFormat::Pcm16, 128, 16_777_215),
        (OutputFormat::Pcm24, 1, 1_431_655_752),
        (OutputFormat::Pcm24, 2, 715_827_876),
        (OutputFormat::Pcm24, 3, 477_218_581),
        (OutputFormat::Pcm24, 128, 11_184_810),
        (OutputFormat::Float32, 1, 1_073_741_811),
        (OutputFormat::Float32, 2, 536_870_905),
        (OutputFormat::Float32, 3, 357_913_935),
        (OutputFormat::Float32, 128, 8_388_607),
    ];
    table
        .into_iter()
        .map(|(format, channels, largest)| BoundaryCase {
            format,
            channels,
            largest,
        })
        .collect()
}

#[test]
fn the_riff_size_limit_is_exact_for_every_format_and_channel_count() {
    for case in boundary_cases() {
        let BoundaryCase {
            format,
            channels,
            largest,
        } = case;
        let label = format!("{format:?} x{channels}");
        let accepted = WavWriter::new(io::sink(), 48_000, channels, format, Dither::None, largest);
        assert!(accepted.is_ok(), "{label}: {largest} frames must fit");
        let sink = SharedSink::default();
        let refused = WavWriter::new(
            sink.clone(),
            48_000,
            channels,
            format,
            Dither::None,
            largest + 1,
        );
        assert!(
            matches!(refused, Err(Error::TooLarge)),
            "{label}: {} frames must not fit",
            largest + 1
        );
        drop(refused);
        assert_eq!(sink.written(), 0, "{label}: nothing is written on refusal");
    }
}

#[test]
fn the_largest_declared_length_is_written_without_wrapping() {
    for case in boundary_cases() {
        let sink = SharedSink::default();
        let writer = WavWriter::new(
            sink.clone(),
            48_000,
            case.channels,
            case.format,
            Dither::None,
            case.largest,
        )
        .unwrap();
        let header = sink.bytes();
        let data = case.largest * u64::from(case.channels) * sample_bytes(case.format) as u64;
        let pad = data & 1;
        let overhead = riff_overhead(case.format, case.channels);
        assert_eq!(header.len(), header_len(case.format, case.channels));
        assert_eq!(
            u64::from(u32_at(&header, 4)),
            overhead + data + pad,
            "{:?} x{}",
            case.format,
            case.channels
        );
        assert_eq!(u64::from(u32_at(&header, header.len() - 4)), data);
        assert!(overhead + data + pad <= u64::from(u32::MAX));
        drop(writer);
    }
}

#[test]
fn the_pad_byte_counts_toward_the_riff_limit_for_odd_data_lengths() {
    let sink = SharedSink::default();
    let writer = WavWriter::new(
        sink.clone(),
        48_000,
        1,
        OutputFormat::Pcm24,
        Dither::None,
        1_431_655_751,
    )
    .unwrap();
    let header = sink.bytes();
    assert_eq!(u32_at(&header, 4), 4_294_967_290);
    assert_eq!(u32_at(&header, 40), 4_294_967_253);
    drop(writer);
    assert!(matches!(
        WavWriter::new(
            io::sink(),
            48_000,
            1,
            OutputFormat::Pcm24,
            Dither::None,
            1_431_655_753
        ),
        Err(Error::TooLarge)
    ));
}

#[test]
fn absurd_frame_counts_are_refused_without_overflow() {
    for format in FORMATS {
        for frames in [u64::MAX, u64::MAX / 2, 1 << 62, 1 << 40] {
            for channels in [1u16, 2, 128] {
                assert!(
                    matches!(
                        WavWriter::new(io::sink(), 48_000, channels, format, Dither::None, frames),
                        Err(Error::TooLarge)
                    ),
                    "{format:?} x{channels} {frames}"
                );
            }
        }
    }
}

#[test]
fn odd_data_lengths_are_padded_with_one_zero_byte_outside_the_data_chunk() {
    let samples = [0.25, -0.5, 0.75];
    let sink = SharedSink::default();
    let mut writer = WavWriter::new(
        sink.clone(),
        48_000,
        1,
        OutputFormat::Pcm24,
        Dither::None,
        3,
    )
    .unwrap();
    writer.write_frames(&samples).unwrap();
    assert_eq!(sink.written(), 44 + 9);
    writer.finish().unwrap();
    let bytes = sink.bytes();
    assert_eq!(bytes.len(), 44 + 9 + 1);
    assert_eq!(u32_at(&bytes, 4), 36 + 9 + 1);
    assert_eq!(u32_at(&bytes, 40), 9);
    assert_eq!(bytes[53], 0);
    assert_eq!(
        i24_codes(&bytes[44..53]),
        [2_097_152, -4_194_304, 6_291_456]
    );
    assert_eq!(decode(&bytes).1, samples);

    let (single, _) = write_whole(OutputFormat::Pcm24, Dither::None, 48_000, 1, &[0.5]);
    assert_eq!(single.len(), 44 + 3 + 1);
    assert_eq!(u32_at(&single, 4), 36 + 3 + 1);
    assert_eq!(u32_at(&single, 40), 3);
    assert_eq!(single[47], 0);
}

#[test]
fn even_data_lengths_get_no_pad_byte() {
    let cases = [
        (OutputFormat::Pcm24, 1u16, 2usize),
        (OutputFormat::Pcm24, 2, 3),
        (OutputFormat::Pcm16, 1, 3),
        (OutputFormat::Pcm16, 2, 3),
        (OutputFormat::Float32, 1, 3),
        (OutputFormat::Float32, 2, 3),
    ];
    for (format, channels, frames) in cases {
        let samples = vec![0.5; frames * usize::from(channels)];
        let (bytes, _) = write_whole(format, Dither::None, 48_000, channels, &samples);
        let data = frames * usize::from(channels) * sample_bytes(format);
        assert_eq!(
            bytes.len(),
            header_len(format, channels) + data,
            "{format:?} x{channels}"
        );
        assert_eq!(
            u32_at(&bytes, 4) as usize,
            bytes.len() - 8,
            "{format:?} x{channels}"
        );
    }
}

#[test]
fn more_frames_than_declared_are_rejected_before_anything_is_written() {
    let sink = SharedSink::default();
    let mut writer = WavWriter::new(
        sink.clone(),
        48_000,
        2,
        OutputFormat::Pcm16,
        Dither::None,
        4,
    )
    .unwrap();
    writer.write_frames(&[0.25; 6]).unwrap();
    let before = sink.bytes();
    assert!(matches!(
        writer.write_frames(&[0.5; 4]),
        Err(Error::FrameCount {
            declared: 4,
            actual: 5
        })
    ));
    assert!(matches!(
        writer.write_frames(&[0.5; 100]),
        Err(Error::FrameCount {
            declared: 4,
            actual: 53
        })
    ));
    assert_eq!(sink.bytes(), before);
    writer.write_frames(&[-0.5; 2]).unwrap();
    let report = writer.finish().unwrap();
    assert_eq!(report.frames, 4);
    let bytes = sink.bytes();
    assert_eq!(bytes.len(), 44 + 16);
    assert_eq!(&i16_codes(&bytes[44..])[6..], [-16_384, -16_384]);
}

#[test]
fn a_call_larger_than_the_whole_declaration_writes_nothing() {
    let sink = SharedSink::default();
    let mut writer = WavWriter::new(
        sink.clone(),
        48_000,
        1,
        OutputFormat::Float32,
        Dither::None,
        3,
    )
    .unwrap();
    let before = sink.written();
    assert!(matches!(
        writer.write_frames(&[0.1; 5]),
        Err(Error::FrameCount {
            declared: 3,
            actual: 5
        })
    ));
    assert_eq!(sink.written(), before);
}

#[test]
fn a_partial_frame_is_rejected_before_anything_is_written() {
    let sink = SharedSink::default();
    let mut writer = WavWriter::new(
        sink.clone(),
        48_000,
        2,
        OutputFormat::Pcm24,
        Dither::None,
        4,
    )
    .unwrap();
    let before = sink.written();
    assert!(matches!(
        writer.write_frames(&[0.5; 3]),
        Err(Error::PartialFrame {
            samples: 3,
            channels: 2
        })
    ));
    assert_eq!(sink.written(), before);
    writer.write_frames(&[0.5; 8]).unwrap();
    assert_eq!(writer.finish().unwrap().frames, 4);
}

#[test]
fn finishing_short_is_an_error_and_never_pads_silently() {
    for format in FORMATS {
        let sink = SharedSink::default();
        let mut writer = WavWriter::new(sink.clone(), 48_000, 1, format, Dither::None, 4).unwrap();
        writer.write_frames(&[0.5; 3]).unwrap();
        let before = sink.written();
        assert!(
            matches!(
                writer.finish(),
                Err(Error::FrameCount {
                    declared: 4,
                    actual: 3
                })
            ),
            "{format:?}"
        );
        assert_eq!(sink.written(), before, "{format:?}");
    }
    let sink = SharedSink::default();
    let writer = WavWriter::new(sink, 48_000, 2, OutputFormat::Pcm16, Dither::None, 1).unwrap();
    assert!(matches!(
        writer.finish(),
        Err(Error::FrameCount {
            declared: 1,
            actual: 0
        })
    ));
}

#[test]
fn rates_and_channel_counts_outside_the_readers_ranges_are_refused() {
    for rate in [
        0,
        1,
        MIN_SAMPLE_RATE - 1,
        MAX_SAMPLE_RATE + 1,
        384_000,
        u32::MAX,
    ] {
        let sink = SharedSink::default();
        let result = WavWriter::new(sink.clone(), rate, 2, OutputFormat::Pcm16, Dither::None, 0);
        assert!(
            matches!(result, Err(Error::UnsupportedSampleRate { sample_rate }) if sample_rate == rate),
            "{rate} Hz"
        );
        drop(result);
        assert_eq!(sink.written(), 0);
    }
    for channels in [0, MAX_CHANNELS + 1, 255, u16::MAX] {
        let sink = SharedSink::default();
        let result = WavWriter::new(
            sink.clone(),
            48_000,
            channels,
            OutputFormat::Pcm16,
            Dither::None,
            0,
        );
        assert!(
            matches!(result, Err(Error::UnsupportedChannelCount { channels: reported }) if reported == channels),
            "{channels} channels"
        );
        drop(result);
        assert_eq!(sink.written(), 0);
    }
}

#[test]
fn every_file_the_writer_can_make_is_readable_by_the_reader() {
    let rates = [
        MIN_SAMPLE_RATE,
        22_050,
        44_100,
        48_000,
        88_200,
        96_000,
        176_400,
        MAX_SAMPLE_RATE,
    ];
    for rate in rates {
        for channels in [1u16, 2, 3, 8, MAX_CHANNELS] {
            for format in FORMATS {
                let samples: Vec<f32> = (0..3 * usize::from(channels))
                    .map(|index| ((index % 17) as f32 - 8.0) / 16.0)
                    .collect();
                let (bytes, report) = write_whole(format, Dither::None, rate, channels, &samples);
                let label = format!("{format:?} x{channels} at {rate} Hz");
                let (spec, decoded) = decode(&bytes);
                let expected_format = match format {
                    OutputFormat::Pcm16 => SampleFormat::Int16,
                    OutputFormat::Pcm24 => SampleFormat::Int24,
                    OutputFormat::Float32 => SampleFormat::Float32,
                };
                assert_eq!(spec.format, expected_format, "{label}");
                assert_eq!(spec.channels, channels, "{label}");
                assert_eq!(spec.sample_rate, rate, "{label}");
                assert_eq!(spec.frames, 3, "{label}");
                assert_eq!(decoded, samples, "{label}");
                assert_eq!(report.clipped, 0, "{label}");
            }
        }
    }
}

#[test]
fn io_errors_surface_as_errors() {
    let refused = WavWriter::new(
        LimitedSink {
            accept: 10,
            flush_fails: false,
        },
        48_000,
        1,
        OutputFormat::Pcm16,
        Dither::None,
        1,
    );
    assert!(matches!(refused, Err(Error::Io(_))));

    let mut writer = WavWriter::new(
        LimitedSink {
            accept: 44,
            flush_fails: false,
        },
        48_000,
        1,
        OutputFormat::Pcm16,
        Dither::None,
        1,
    )
    .unwrap();
    assert!(matches!(writer.write_frames(&[0.5]), Err(Error::Io(_))));

    let mut writer = WavWriter::new(
        LimitedSink {
            accept: 46,
            flush_fails: true,
        },
        48_000,
        1,
        OutputFormat::Pcm16,
        Dither::None,
        1,
    )
    .unwrap();
    writer.write_frames(&[0.5]).unwrap();
    assert!(matches!(writer.finish(), Err(Error::Io(_))));
}

#[test]
fn encode_wav_writes_the_documented_sixteen_bit_stereo_file() {
    let bytes = encode_wav(
        &[0.0, 0.5, -1.0, 2.0, f32::NAN, -0.25],
        2,
        48_000,
        OutputFormat::Pcm16,
        Dither::None,
    )
    .unwrap();
    let expected_header = join(&[
        b"RIFF",
        &le32(48),
        b"WAVE",
        b"fmt ",
        &le32(16),
        &le16(1),
        &le16(2),
        &le32(48_000),
        &le32(192_000),
        &le16(4),
        &le16(16),
        b"data",
        &le32(12),
    ]);
    assert_eq!(&bytes[..44], expected_header.as_slice());
    assert_eq!(
        i16_codes(&bytes[44..]),
        [0, 16_384, -32_768, 32_767, 0, -8_192]
    );
}

#[test]
fn encode_wav_is_the_identity_on_imported_sixteen_bit_codes() {
    let codes: Vec<i16> = (i16::MIN..=i16::MAX).step_by(3).collect();
    let even = &codes[..codes.len() - codes.len() % 2];
    let data: Vec<u8> = even.iter().flat_map(|code| code.to_le_bytes()).collect();
    let original = raw_file(2, 48_000, Encoding::Int16, data);
    let (_, decoded) = decode(&original);
    let encoded = encode_wav(&decoded, 2, 48_000, OutputFormat::Pcm16, Dither::None).unwrap();
    assert!(encoded == original);
}

#[test]
fn encode_wav_equals_the_streaming_writer_for_every_format() {
    let samples = signal(3_001, 2, 9);
    for format in FORMATS {
        for dither in [Dither::None, Dither::Tpdf] {
            let one_shot = encode_wav(&samples, 2, 96_000, format, dither).unwrap();
            let (streamed, _) = write_chunked(format, dither, 96_000, 2, &samples, 100);
            assert!(one_shot == streamed, "{format:?} {dither:?}");
        }
    }
}

#[test]
fn encode_wav_reports_unusable_input_instead_of_producing_a_corrupt_file() {
    assert!(matches!(
        encode_wav(&[0.0; 3], 2, 48_000, OutputFormat::Pcm16, Dither::None),
        Err(Error::PartialFrame {
            samples: 3,
            channels: 2
        })
    ));
    assert!(matches!(
        encode_wav(&[0.0; 4], 0, 48_000, OutputFormat::Pcm16, Dither::None),
        Err(Error::UnsupportedChannelCount { channels: 0 })
    ));
    assert!(matches!(
        encode_wav(&[0.0; 4], 2, 7_999, OutputFormat::Pcm16, Dither::None),
        Err(Error::UnsupportedSampleRate { sample_rate: 7_999 })
    ));
    let empty = encode_wav(&[], 2, 48_000, OutputFormat::Pcm16, Dither::None).unwrap();
    assert_eq!(empty.len(), 44);
    assert_eq!(u32_at(&empty, 4), 36);
    assert_eq!(u32_at(&empty, 40), 0);
}

#[test]
fn the_new_error_messages_state_the_numbers_involved() {
    let too_large = Error::TooLarge.to_string();
    assert!(too_large.contains("4 GiB"), "{too_large}");
    let count = Error::FrameCount {
        declared: 4,
        actual: 5,
    }
    .to_string();
    assert!(count.contains('4') && count.contains('5'), "{count}");
    let partial = Error::PartialFrame {
        samples: 7,
        channels: 2,
    }
    .to_string();
    assert!(partial.contains('7') && partial.contains('2'), "{partial}");
}

#[test]
fn the_public_types_are_usable_across_threads() {
    fn assert_send<T: Send>() {}
    assert_send::<WavWriter<Vec<u8>>>();
    assert_send::<WriteReport>();
    let format = OutputFormat::Pcm24;
    let copy = format;
    assert_eq!(format, copy);
    assert_ne!(Dither::None, Dither::Tpdf);
}
