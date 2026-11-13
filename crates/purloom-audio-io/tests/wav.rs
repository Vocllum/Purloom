mod common;

use common::{header_only, Encoding, WavBuilder};
use purloom_audio_io::{Error, SampleFormat, WavReader};

fn decode(bytes: &[u8]) -> (purloom_audio_io::WavSpec, Vec<f32>) {
    let mut reader = WavReader::new(bytes).unwrap();
    let spec = reader.spec();
    let mut all = Vec::new();
    let mut buffer = vec![0.0; 7 * usize::from(spec.channels)];
    loop {
        let frames = reader.read_frames(&mut buffer).unwrap();
        if frames == 0 {
            break;
        }
        all.extend_from_slice(&buffer[..frames * usize::from(spec.channels)]);
    }
    (spec, all)
}

#[test]
fn integer_formats_decode_full_scale_exactly() {
    let samples = [-1.0, -0.5, 0.0, 0.5, 1.0, 0.25];
    for (encoding, format, top) in [
        (Encoding::Int16, SampleFormat::Int16, 32_767.0 / 32_768.0),
        (
            Encoding::Int24,
            SampleFormat::Int24,
            8_388_607.0 / 8_388_608.0,
        ),
        (Encoding::Int32, SampleFormat::Int32, 1.0),
    ] {
        let (spec, decoded) = decode(&WavBuilder::new(2, 44_100, encoding).build(&samples));
        assert_eq!(spec.format, format);
        assert_eq!(
            (spec.channels, spec.sample_rate, spec.frames),
            (2, 44_100, 3)
        );
        assert_eq!(decoded, [-1.0, -0.5, 0.0, 0.5, top as f32, 0.25]);
    }
}

#[test]
fn float32_decodes_bit_exact_including_values_beyond_full_scale() {
    let samples = [0.1, -1.5, 1.25, f64::from(f32::MIN_POSITIVE)];
    let (spec, decoded) = decode(&WavBuilder::new(1, 48_000, Encoding::Float32).build(&samples));
    assert_eq!(spec.format, SampleFormat::Float32);
    assert_eq!(spec.frames, 4);
    let expected: Vec<f32> = samples.iter().map(|&value| value as f32).collect();
    assert_eq!(decoded, expected);
}

#[test]
fn extensible_header_resolves_its_subformat() {
    for (encoding, format) in [
        (Encoding::Int24, SampleFormat::Int24),
        (Encoding::Float32, SampleFormat::Float32),
    ] {
        let mut builder = WavBuilder::new(2, 96_000, encoding);
        builder.extensible = true;
        let (spec, decoded) = decode(&builder.build(&[0.5, -0.5]));
        assert_eq!(spec.format, format);
        assert_eq!(decoded, [0.5, -0.5]);
    }
}

#[test]
fn unknown_and_odd_sized_chunks_are_skipped() {
    let mut builder = WavBuilder::new(1, 22_050, Encoding::Int16);
    builder.chunks_before_fmt.push((*b"JUNK", vec![1, 2, 3]));
    builder.chunks_before_data.push((*b"LIST", vec![9; 5]));
    let (spec, decoded) = decode(&builder.build(&[0.5, -0.25]));
    assert_eq!(spec.frames, 2);
    assert_eq!(decoded, [0.5, -0.25]);
}

#[test]
fn unsupported_formats_are_rejected_with_their_tag_and_depth() {
    let pcm8 = {
        let builder = WavBuilder::new(1, 8_000, Encoding::Int16);
        let mut fmt = builder.fmt_chunk();
        fmt[12..14].copy_from_slice(&1u16.to_le_bytes());
        fmt[14..16].copy_from_slice(&8u16.to_le_bytes());
        builder.build_raw(fmt, vec![0x80; 4])
    };
    let adpcm = {
        let builder = WavBuilder::new(1, 8_000, Encoding::Int16);
        let mut fmt = builder.fmt_chunk();
        fmt[0..2].copy_from_slice(&2u16.to_le_bytes());
        fmt[14..16].copy_from_slice(&4u16.to_le_bytes());
        builder.build_raw(fmt, vec![0; 4])
    };
    let float64 = {
        let builder = WavBuilder::new(1, 8_000, Encoding::Float32);
        let mut fmt = builder.fmt_chunk();
        fmt[12..14].copy_from_slice(&8u16.to_le_bytes());
        fmt[14..16].copy_from_slice(&64u16.to_le_bytes());
        builder.build_raw(fmt, vec![0; 16])
    };
    for (bytes, tag, bits) in [(pcm8, 1, 8), (adpcm, 2, 4), (float64, 3, 64)] {
        match WavReader::new(bytes.as_slice()) {
            Err(Error::UnsupportedFormat {
                format_tag,
                bits_per_sample,
            }) => {
                assert_eq!((format_tag, bits_per_sample), (tag, bits));
            }
            other => panic!("expected UnsupportedFormat, got {other:?}"),
        }
    }
}

#[test]
fn malformed_headers_are_rejected() {
    let good = WavBuilder::new(1, 8_000, Encoding::Int16).build(&[0.0]);
    let mut not_riff = good.clone();
    not_riff[..4].copy_from_slice(b"RIFX");
    let mut not_wave = good.clone();
    not_wave[8..12].copy_from_slice(b"AVI ");
    let zero_channels = {
        let builder = WavBuilder::new(1, 8_000, Encoding::Int16);
        let mut fmt = builder.fmt_chunk();
        fmt[2..4].copy_from_slice(&0u16.to_le_bytes());
        builder.build_raw(fmt, vec![0; 2])
    };
    let bad_block_align = {
        let builder = WavBuilder::new(2, 8_000, Encoding::Int16);
        let mut fmt = builder.fmt_chunk();
        fmt[12..14].copy_from_slice(&3u16.to_le_bytes());
        builder.build_raw(fmt, vec![0; 4])
    };
    let data_before_fmt = {
        let mut bytes = b"RIFF".to_vec();
        bytes.extend_from_slice(&12u32.to_le_bytes());
        bytes.extend_from_slice(b"WAVEdata");
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes
    };
    for bytes in [
        not_riff,
        not_wave,
        zero_channels,
        bad_block_align,
        data_before_fmt,
        good[..20].to_vec(),
    ] {
        assert!(
            matches!(WavReader::new(bytes.as_slice()), Err(Error::Malformed(_))),
            "{:?}",
            WavReader::new(bytes.as_slice()).err()
        );
    }
}

#[test]
fn data_shorter_than_its_declared_size_is_reported_as_truncated() {
    let mut builder = WavBuilder::new(1, 8_000, Encoding::Int16);
    builder.data_size_override = Some(100);
    let bytes = builder.build(&[0.5, 0.5]);
    let mut reader = WavReader::new(bytes.as_slice()).unwrap();
    assert_eq!(reader.spec().frames, 50);
    let mut buffer = vec![0.0; 64];
    assert!(matches!(
        reader.read_frames(&mut buffer),
        Err(Error::Truncated)
    ));
}

#[test]
fn trailing_partial_frame_is_ignored() {
    let builder = WavBuilder::new(2, 8_000, Encoding::Int16);
    let mut data = Vec::new();
    for sample in [0.5, -0.5] {
        Encoding::Int16.encode(sample, &mut data);
    }
    data.push(0x7F);
    let (spec, decoded) = decode(&builder.build_raw(builder.fmt_chunk(), data));
    assert_eq!(spec.frames, 1);
    assert_eq!(decoded, [0.5, -0.5]);
}

#[test]
fn extensible_header_with_a_foreign_subformat_guid_is_rejected() {
    let mut builder = WavBuilder::new(1, 48_000, Encoding::Int16);
    builder.extensible = true;
    let mut fmt = builder.fmt_chunk();
    fmt[39] ^= 0xFF;
    let bytes = builder.build_raw(fmt, vec![0; 2]);
    assert!(matches!(
        WavReader::new(bytes.as_slice()),
        Err(Error::UnsupportedFormat {
            format_tag: 0xFFFE,
            bits_per_sample: 16
        })
    ));
}

#[test]
fn extensible_header_checks_extension_size_and_valid_bits() {
    let extensible = |encoding| {
        let mut builder = WavBuilder::new(1, 48_000, encoding);
        builder.extensible = true;
        builder
    };
    let with = |encoding, offset: usize, value: u16| {
        let builder = extensible(encoding);
        let mut fmt = builder.fmt_chunk();
        fmt[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
        builder.build_raw(fmt, vec![0; 4])
    };
    for bytes in [
        with(Encoding::Int16, 16, 0),
        with(Encoding::Int16, 16, 21),
        with(Encoding::Int16, 18, 0),
        with(Encoding::Int16, 18, 17),
        with(Encoding::Float32, 18, 24),
        with(Encoding::Int32, 18, 33),
    ] {
        assert!(
            matches!(WavReader::new(bytes.as_slice()), Err(Error::Malformed(_))),
            "{:?}",
            WavReader::new(bytes.as_slice())
        );
    }
    let twenty_in_twenty_four = with(Encoding::Int24, 18, 20);
    assert_eq!(
        WavReader::new(twenty_in_twenty_four.as_slice())
            .unwrap()
            .spec()
            .format,
        SampleFormat::Int24
    );
}

#[test]
fn declared_partial_frame_that_is_missing_is_reported_as_truncated() {
    let mut builder = WavBuilder::new(2, 8_000, Encoding::Int16);
    builder.data_size_override = Some(5);
    let bytes = builder.build(&[0.5, -0.5]);
    let mut reader = WavReader::new(bytes.as_slice()).unwrap();
    let mut buffer = vec![0.0; 8];
    assert_eq!(reader.read_frames(&mut buffer).unwrap(), 1);
    assert!(matches!(
        reader.read_frames(&mut buffer),
        Err(Error::Truncated)
    ));
}

#[test]
fn a_buffer_smaller_than_one_frame_is_an_error_and_changes_nothing() {
    let builder = WavBuilder::new(2, 8_000, Encoding::Int16);
    let mut data = Vec::new();
    for sample in [0.5, -0.5, 0.25, -0.25] {
        Encoding::Int16.encode(sample, &mut data);
    }
    data.push(0x7F);
    let bytes = builder.build_raw(builder.fmt_chunk(), data);
    let mut reader = WavReader::new(bytes.as_slice()).unwrap();

    for samples in [0, 1] {
        assert!(reader.read_frames(&mut vec![0.0; samples]).is_err());
    }

    let mut buffer = [0.0; 8];
    assert_eq!(reader.read_frames(&mut buffer).unwrap(), 2);
    assert_eq!(buffer[..4], [0.5, -0.5, 0.25, -0.25]);
    assert_eq!(reader.read_frames(&mut buffer).unwrap(), 0);
}

#[test]
fn source_rates_from_8_to_192_khz_are_accepted() {
    for rate in [8_000, 44_100, 48_000, 96_000, 192_000] {
        let bytes = header_only(1, rate);
        let reader = WavReader::new(bytes.as_slice())
            .unwrap_or_else(|error| panic!("{rate} Hz was rejected: {error}"));
        assert_eq!(reader.spec().sample_rate, rate);
    }
}

#[test]
fn source_rates_outside_8_to_192_khz_are_unsupported() {
    let mut wrong = Vec::new();
    for rate in [0, 1, 7_999, 192_001, u32::MAX] {
        let bytes = header_only(1, rate);
        match WavReader::new(bytes.as_slice()) {
            Err(error @ Error::UnsupportedSampleRate { sample_rate })
                if sample_rate == rate
                    && error
                        .to_string()
                        .starts_with(&format!("unsupported WAV sample rate: {rate} Hz")) => {}
            other => wrong.push(format!("{rate} Hz: {other:?}")),
        }
    }
    assert!(
        wrong.is_empty(),
        "expected UnsupportedSampleRate for:\n{}",
        wrong.join("\n")
    );
}

#[test]
fn channel_counts_up_to_128_are_accepted() {
    for channels in [1, 2, 127, 128] {
        let bytes = header_only(channels, 48_000);
        let reader = WavReader::new(bytes.as_slice())
            .unwrap_or_else(|error| panic!("{channels} channels were rejected: {error}"));
        assert_eq!(reader.spec().channels, channels);
    }
}

#[test]
fn channel_counts_above_128_are_unsupported() {
    let mut wrong = Vec::new();
    for channels in [129, 32_767, u16::MAX] {
        let bytes = header_only(channels, 48_000);
        match WavReader::new(bytes.as_slice()) {
            Err(error @ Error::UnsupportedChannelCount { channels: reported })
                if reported == channels
                    && error
                        .to_string()
                        .starts_with(&format!("unsupported WAV channel count: {channels}")) => {}
            other => wrong.push(format!("{channels} channels: {other:?}")),
        }
    }
    assert!(
        wrong.is_empty(),
        "expected UnsupportedChannelCount for:\n{}",
        wrong.join("\n")
    );
}
