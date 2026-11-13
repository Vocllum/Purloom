use std::cell::RefCell;

use purloom_engine::{
    negotiate, open_with_default_fallback, BufferCaps, BufferChoice, CapRange, Choice, DeviceCaps,
    DeviceFormat, NegotiateError, Preference, DEFAULT_BUFFER_TARGET,
};

const WIDE: BufferCaps = BufferCaps::Range { min: 64, max: 4096 };

fn range(
    channels: u16,
    rate_min: u32,
    rate_max: u32,
    format: Option<DeviceFormat>,
    buffer: BufferCaps,
) -> CapRange {
    CapRange {
        channels,
        rate_min,
        rate_max,
        format,
        buffer,
    }
}

fn f32_range(channels: u16, rate_min: u32, rate_max: u32) -> CapRange {
    range(channels, rate_min, rate_max, Some(DeviceFormat::F32), WIDE)
}

fn caps(default_rate: Option<u32>, ranges: &[CapRange]) -> DeviceCaps {
    DeviceCaps {
        default_rate,
        ranges: ranges.to_vec(),
    }
}

fn ask(rate: Option<u32>) -> Preference {
    Preference {
        rate,
        buffer_target: 512,
    }
}

fn picked(
    rate: u32,
    channels: u16,
    format: DeviceFormat,
    buffer: BufferChoice,
) -> Result<Choice, NegotiateError> {
    Ok(Choice {
        rate,
        channels,
        format,
        buffer,
    })
}

const FIXED_512: BufferChoice = BufferChoice::Fixed(512);

struct Row {
    name: &'static str,
    caps: DeviceCaps,
    preference: Preference,
    expected: Result<Choice, NegotiateError>,
}

fn row(
    name: &'static str,
    caps: DeviceCaps,
    preference: Preference,
    expected: Result<Choice, NegotiateError>,
) -> Row {
    Row {
        name,
        caps,
        preference,
        expected,
    }
}

fn buffer_row(name: &'static str, buffer: BufferCaps, target: u32, expected: BufferChoice) -> Row {
    row(
        name,
        caps(
            Some(48_000),
            &[range(2, 48_000, 48_000, Some(DeviceFormat::F32), buffer)],
        ),
        Preference {
            rate: None,
            buffer_target: target,
        },
        picked(48_000, 2, DeviceFormat::F32, expected),
    )
}

fn rate_rows() -> Vec<Row> {
    use DeviceFormat::F32;
    vec![
        row(
            "a stereo f32 device with a 48 kHz default",
            caps(Some(48_000), &[f32_range(2, 44_100, 48_000)]),
            ask(None),
            picked(48_000, 2, F32, FIXED_512),
        ),
        row(
            "only 44.1 kHz",
            caps(None, &[f32_range(2, 44_100, 44_100)]),
            ask(None),
            picked(44_100, 2, F32, FIXED_512),
        ),
        row(
            "only 192 kHz",
            caps(None, &[f32_range(2, 192_000, 192_000)]),
            ask(None),
            picked(192_000, 2, F32, FIXED_512),
        ),
        row(
            "the preferred rate is not offered, the device default is",
            caps(Some(48_000), &[f32_range(2, 44_100, 48_000)]),
            ask(Some(96_000)),
            picked(48_000, 2, F32, FIXED_512),
        ),
        row(
            "the preferred rate is not offered and there is no default",
            caps(None, &[f32_range(2, 44_100, 48_000)]),
            ask(Some(96_000)),
            picked(48_000, 2, F32, FIXED_512),
        ),
        row(
            "the preferred rate is offered",
            caps(Some(48_000), &[f32_range(2, 44_100, 96_000)]),
            ask(Some(96_000)),
            picked(96_000, 2, F32, FIXED_512),
        ),
        row(
            "the preferred rate beats the device default",
            caps(Some(44_100), &[f32_range(2, 44_100, 48_000)]),
            ask(Some(48_000)),
            picked(48_000, 2, F32, FIXED_512),
        ),
        row(
            "the device default beats the fallback list",
            caps(Some(44_100), &[f32_range(2, 44_100, 48_000)]),
            ask(None),
            picked(44_100, 2, F32, FIXED_512),
        ),
        row(
            "the device default is not offered",
            caps(Some(96_000), &[f32_range(2, 44_100, 48_000)]),
            ask(None),
            picked(48_000, 2, F32, FIXED_512),
        ),
        row(
            "a preference of 7999 Hz is refused",
            caps(None, &[f32_range(2, 1, 48_000)]),
            ask(Some(7_999)),
            picked(48_000, 2, F32, FIXED_512),
        ),
        row(
            "a preference of 8000 Hz is accepted",
            caps(None, &[f32_range(2, 1, 48_000)]),
            ask(Some(8_000)),
            picked(8_000, 2, F32, FIXED_512),
        ),
        row(
            "a preference of 384000 Hz is accepted",
            caps(None, &[f32_range(2, 8_000, 768_000)]),
            ask(Some(384_000)),
            picked(384_000, 2, F32, FIXED_512),
        ),
        row(
            "a preference of 384001 Hz is refused",
            caps(None, &[f32_range(2, 8_000, 768_000)]),
            ask(Some(384_001)),
            picked(48_000, 2, F32, FIXED_512),
        ),
        row(
            "a device default of 7999 Hz is refused",
            caps(Some(7_999), &[f32_range(2, 1, 48_000)]),
            ask(None),
            picked(48_000, 2, F32, FIXED_512),
        ),
        row(
            "a device default of 384001 Hz is refused",
            caps(Some(384_001), &[f32_range(2, 8_000, 768_000)]),
            ask(None),
            picked(48_000, 2, F32, FIXED_512),
        ),
        row(
            "44.1 kHz comes before 96 kHz",
            caps(
                None,
                &[f32_range(2, 96_000, 96_000), f32_range(2, 44_100, 44_100)],
            ),
            ask(None),
            picked(44_100, 2, F32, FIXED_512),
        ),
        row(
            "96 kHz comes before 88.2 kHz",
            caps(
                None,
                &[f32_range(2, 88_200, 88_200), f32_range(2, 96_000, 96_000)],
            ),
            ask(None),
            picked(96_000, 2, F32, FIXED_512),
        ),
        row(
            "88.2 kHz comes before 192 kHz",
            caps(
                None,
                &[f32_range(2, 192_000, 192_000), f32_range(2, 88_200, 88_200)],
            ),
            ask(None),
            picked(88_200, 2, F32, FIXED_512),
        ),
        row(
            "192 kHz comes before 176.4 kHz",
            caps(
                None,
                &[
                    f32_range(2, 176_400, 176_400),
                    f32_range(2, 192_000, 192_000),
                ],
            ),
            ask(None),
            picked(192_000, 2, F32, FIXED_512),
        ),
        row(
            "176.4 kHz is the last fallback",
            caps(None, &[f32_range(2, 176_400, 176_400)]),
            ask(None),
            picked(176_400, 2, F32, FIXED_512),
        ),
        row(
            "a wide range runs at 48 kHz",
            caps(None, &[f32_range(2, 8_000, 384_000)]),
            ask(None),
            picked(48_000, 2, F32, FIXED_512),
        ),
        row(
            "a range ending at 47999 Hz does not offer 48 kHz",
            caps(None, &[f32_range(2, 40_000, 47_999)]),
            ask(None),
            picked(44_100, 2, F32, FIXED_512),
        ),
        row(
            "a range starting at 48001 Hz does not offer 48 kHz",
            caps(None, &[f32_range(2, 48_001, 96_000)]),
            ask(None),
            picked(96_000, 2, F32, FIXED_512),
        ),
        row(
            "a one-point range offers its rate",
            caps(None, &[f32_range(2, 48_000, 48_000)]),
            ask(None),
            picked(48_000, 2, F32, FIXED_512),
        ),
        row(
            "no rate of the list is offered",
            caps(None, &[f32_range(2, 32_000, 32_000)]),
            ask(None),
            Err(NegotiateError::NoUsableRate),
        ),
        row(
            "a rate outside the list is used when it is the device default",
            caps(Some(32_000), &[f32_range(2, 32_000, 32_000)]),
            ask(None),
            picked(32_000, 2, F32, FIXED_512),
        ),
        row(
            "a rate outside the list is used when it is preferred",
            caps(None, &[f32_range(2, 32_000, 32_000)]),
            ask(Some(32_000)),
            picked(32_000, 2, F32, FIXED_512),
        ),
        row(
            "a range whose minimum is above its maximum offers nothing",
            caps(Some(48_000), &[f32_range(2, 48_000, 44_100)]),
            ask(Some(48_000)),
            Err(NegotiateError::NoUsableRate),
        ),
        row(
            "rates below the engine minimum are not offered",
            caps(Some(4_000), &[f32_range(2, 1, 7_999)]),
            ask(Some(4_000)),
            Err(NegotiateError::NoUsableRate),
        ),
    ]
}

fn channel_and_format_rows() -> Vec<Row> {
    use DeviceFormat::{F32, I16, I32};
    let fixed = |channels, format| range(channels, 48_000, 48_000, Some(format), WIDE);
    vec![
        row(
            "only mono",
            caps(Some(48_000), &[fixed(1, F32)]),
            ask(None),
            picked(48_000, 1, F32, FIXED_512),
        ),
        row(
            "only eight channels",
            caps(Some(48_000), &[fixed(8, F32)]),
            ask(None),
            picked(48_000, 8, F32, FIXED_512),
        ),
        row(
            "only i16",
            caps(Some(48_000), &[fixed(2, I16)]),
            ask(None),
            picked(48_000, 2, I16, FIXED_512),
        ),
        row(
            "only i32",
            caps(Some(48_000), &[fixed(2, I32)]),
            ask(None),
            picked(48_000, 2, I32, FIXED_512),
        ),
        row(
            "only formats the host cannot produce",
            caps(Some(48_000), &[range(2, 48_000, 48_000, None, WIDE)]),
            ask(None),
            Err(NegotiateError::NoUsableFormat),
        ),
        row(
            "several ranges of formats the host cannot produce",
            caps(
                None,
                &[
                    range(2, 44_100, 48_000, None, WIDE),
                    range(1, 8_000, 192_000, None, BufferCaps::Unknown),
                ],
            ),
            ask(None),
            Err(NegotiateError::NoUsableFormat),
        ),
        row(
            "an empty list with a default rate",
            caps(Some(48_000), &[]),
            ask(None),
            Err(NegotiateError::NoRanges),
        ),
        row(
            "an empty list without a default rate",
            caps(None, &[]),
            ask(Some(44_100)),
            Err(NegotiateError::NoRanges),
        ),
        row(
            "stereo beats mono and surround",
            caps(Some(48_000), &[fixed(1, F32), fixed(6, F32), fixed(2, F32)]),
            ask(None),
            picked(48_000, 2, F32, FIXED_512),
        ),
        row(
            "the smallest count above two beats the larger ones",
            caps(Some(48_000), &[fixed(8, F32), fixed(6, F32), fixed(4, F32)]),
            ask(None),
            picked(48_000, 4, F32, FIXED_512),
        ),
        row(
            "a count above two beats mono",
            caps(Some(48_000), &[fixed(1, F32), fixed(6, F32), fixed(4, F32)]),
            ask(None),
            picked(48_000, 4, F32, FIXED_512),
        ),
        row(
            "three channels beat one",
            caps(Some(48_000), &[fixed(1, F32), fixed(3, F32)]),
            ask(None),
            picked(48_000, 3, F32, FIXED_512),
        ),
        row(
            "channels follow the chosen rate",
            caps(
                Some(48_000),
                &[f32_range(2, 44_100, 44_100), f32_range(6, 48_000, 48_000)],
            ),
            ask(None),
            picked(48_000, 6, F32, FIXED_512),
        ),
        row(
            "f32 beats i32 and i16",
            caps(Some(48_000), &[fixed(2, I16), fixed(2, I32), fixed(2, F32)]),
            ask(None),
            picked(48_000, 2, F32, FIXED_512),
        ),
        row(
            "i32 beats i16",
            caps(Some(48_000), &[fixed(2, I16), fixed(2, I32)]),
            ask(None),
            picked(48_000, 2, I32, FIXED_512),
        ),
        row(
            "channels beat the format",
            caps(Some(48_000), &[fixed(2, I16), fixed(6, F32)]),
            ask(None),
            picked(48_000, 2, I16, FIXED_512),
        ),
        row(
            "a range of an unusable format does not offer its rate",
            caps(
                Some(48_000),
                &[
                    range(2, 48_000, 48_000, None, WIDE),
                    range(2, 44_100, 44_100, Some(I16), WIDE),
                ],
            ),
            ask(None),
            picked(44_100, 2, I16, FIXED_512),
        ),
        row(
            "a range of an unusable format does not offer its channels",
            caps(
                Some(48_000),
                &[range(2, 48_000, 48_000, None, WIDE), fixed(6, F32)],
            ),
            ask(None),
            picked(48_000, 6, F32, FIXED_512),
        ),
        row(
            "a range with no channels is ignored",
            caps(Some(48_000), &[fixed(0, F32), fixed(1, I16)]),
            ask(None),
            picked(48_000, 1, I16, FIXED_512),
        ),
        row(
            "only ranges with no channels",
            caps(Some(48_000), &[fixed(0, F32), fixed(0, I16)]),
            ask(None),
            Err(NegotiateError::NoUsableFormat),
        ),
    ]
}

fn buffer_rows() -> Vec<Row> {
    use BufferCaps::{Range, Unknown};
    use BufferChoice::{Default, Fixed};
    use DeviceFormat::{F32, I16};
    let two = |buffer| range(2, 48_000, 48_000, Some(F32), buffer);
    vec![
        buffer_row(
            "a range above the target",
            Range {
                min: 1_024,
                max: 2_048,
            },
            512,
            Fixed(1_024),
        ),
        buffer_row(
            "a range below the target",
            Range { min: 64, max: 256 },
            512,
            Fixed(256),
        ),
        buffer_row(
            "a range holding only the target",
            Range { min: 512, max: 512 },
            512,
            Fixed(512),
        ),
        buffer_row(
            "a range from zero to a hundred",
            Range { min: 0, max: 100 },
            512,
            Fixed(100),
        ),
        buffer_row(
            "a range from zero to zero",
            Range { min: 0, max: 0 },
            512,
            Default,
        ),
        buffer_row(
            "a range holding only one frame",
            Range { min: 1, max: 1 },
            512,
            Fixed(1),
        ),
        buffer_row(
            "a range from zero to one",
            Range { min: 0, max: 1 },
            512,
            Fixed(1),
        ),
        buffer_row(
            "a range whose minimum is above its maximum",
            Range { min: 300, max: 200 },
            512,
            Default,
        ),
        buffer_row(
            "a range from zero to the largest count",
            Range {
                min: 0,
                max: u32::MAX,
            },
            512,
            Fixed(512),
        ),
        buffer_row(
            "a range holding only the largest count",
            Range {
                min: u32::MAX,
                max: u32::MAX,
            },
            512,
            Fixed(u32::MAX),
        ),
        buffer_row(
            "a range from 600 to the largest count",
            Range {
                min: 600,
                max: u32::MAX,
            },
            512,
            Fixed(600),
        ),
        buffer_row("an unknown range", Unknown, 512, Default),
        buffer_row(
            "a range around the target",
            Range { min: 511, max: 513 },
            512,
            Fixed(512),
        ),
        buffer_row(
            "a range just above the target",
            Range {
                min: 513,
                max: 1_000,
            },
            512,
            Fixed(513),
        ),
        buffer_row("a smaller target", WIDE, 256, Fixed(256)),
        buffer_row(
            "a target of zero is lifted to one frame",
            Range { min: 0, max: 4_096 },
            0,
            Fixed(1),
        ),
        buffer_row(
            "a target of zero is lifted to the minimum",
            WIDE,
            0,
            Fixed(64),
        ),
        buffer_row(
            "the largest target is cut to the maximum",
            WIDE,
            u32::MAX,
            Fixed(4_096),
        ),
        buffer_row(
            "a target below the range",
            Range { min: 200, max: 400 },
            100,
            Fixed(200),
        ),
        row(
            "the fixed value nearest the target wins",
            caps(
                Some(48_000),
                &[
                    two(Range {
                        min: 1_024,
                        max: 2_048,
                    }),
                    two(Range { min: 64, max: 128 }),
                ],
            ),
            ask(None),
            picked(48_000, 2, F32, Fixed(128)),
        ),
        row(
            "the nearest fixed value wins even when it is the larger",
            caps(
                Some(48_000),
                &[
                    two(Range { min: 1, max: 1 }),
                    two(Range { min: 513, max: 513 }),
                ],
            ),
            ask(None),
            picked(48_000, 2, F32, Fixed(513)),
        ),
        row(
            "equally near fixed values go to the smaller one",
            caps(
                Some(48_000),
                &[
                    two(Range { min: 768, max: 768 }),
                    two(Range { min: 256, max: 256 }),
                ],
            ),
            ask(None),
            picked(48_000, 2, F32, Fixed(256)),
        ),
        row(
            "a fixed value beats the default",
            caps(Some(48_000), &[two(Unknown), two(WIDE)]),
            ask(None),
            picked(48_000, 2, F32, FIXED_512),
        ),
        row(
            "the buffer of a format that was not chosen is not used",
            caps(
                Some(48_000),
                &[
                    range(
                        2,
                        48_000,
                        48_000,
                        Some(F32),
                        Range {
                            min: 1_024,
                            max: 2_048,
                        },
                    ),
                    range(2, 48_000, 48_000, Some(I16), Range { min: 64, max: 128 }),
                ],
            ),
            ask(None),
            picked(48_000, 2, F32, Fixed(1_024)),
        ),
        row(
            "the buffer of a rate that was not chosen is not used",
            caps(
                Some(48_000),
                &[
                    range(2, 44_100, 44_100, Some(F32), Range { min: 64, max: 128 }),
                    range(
                        2,
                        48_000,
                        48_000,
                        Some(F32),
                        Range {
                            min: 1_024,
                            max: 2_048,
                        },
                    ),
                ],
            ),
            ask(None),
            picked(48_000, 2, F32, Fixed(1_024)),
        ),
        row(
            "the buffer of a channel count that was not chosen is not used",
            caps(
                Some(48_000),
                &[
                    range(
                        2,
                        48_000,
                        48_000,
                        Some(F32),
                        Range {
                            min: 1_024,
                            max: 2_048,
                        },
                    ),
                    range(6, 48_000, 48_000, Some(F32), Range { min: 64, max: 128 }),
                ],
            ),
            ask(None),
            picked(48_000, 2, F32, Fixed(1_024)),
        ),
    ]
}

fn table() -> Vec<Row> {
    let mut rows = rate_rows();
    rows.extend(channel_and_format_rows());
    rows.extend(buffer_rows());
    rows
}

#[test]
fn every_row_of_the_table_negotiates_to_its_hand_written_choice() {
    let failures: Vec<String> = table()
        .iter()
        .filter_map(|row| {
            let actual = negotiate(&row.caps, &row.preference);
            (actual != row.expected)
                .then(|| format!("{}: expected {:?}, got {actual:?}", row.name, row.expected))
        })
        .collect();
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn the_table_has_at_least_thirty_distinct_rows() {
    let rows = table();
    assert!(rows.len() >= 30, "{} rows", rows.len());
    let mut names: Vec<&str> = rows.iter().map(|row| row.name).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), rows.len());
}

#[test]
fn the_table_reaches_every_error_and_every_format_channel_and_buffer_outcome() {
    let rows = table();
    for error in [
        NegotiateError::NoRanges,
        NegotiateError::NoUsableFormat,
        NegotiateError::NoUsableRate,
    ] {
        assert!(
            rows.iter().any(|row| row.expected == Err(error)),
            "{error:?}"
        );
    }
    for format in [DeviceFormat::F32, DeviceFormat::I32, DeviceFormat::I16] {
        assert!(
            rows.iter()
                .any(|row| matches!(row.expected, Ok(choice) if choice.format == format)),
            "{format:?}"
        );
    }
    for channels in [1, 2, 3, 4, 6, 8] {
        assert!(
            rows.iter()
                .any(|row| matches!(row.expected, Ok(choice) if choice.channels == channels)),
            "{channels}"
        );
    }
    assert!(rows
        .iter()
        .any(|row| matches!(row.expected, Ok(choice) if choice.buffer == BufferChoice::Default)));
    assert!(rows
        .iter()
        .any(|row| matches!(row.expected, Ok(choice) if choice.buffer == FIXED_512)));
}

fn permutations(items: usize) -> Vec<Vec<usize>> {
    fn extend(prefix: &mut Vec<usize>, left: &mut Vec<usize>, found: &mut Vec<Vec<usize>>) {
        if left.is_empty() {
            found.push(prefix.clone());
            return;
        }
        for position in 0..left.len() {
            let item = left.remove(position);
            prefix.push(item);
            extend(prefix, left, found);
            prefix.pop();
            left.insert(position, item);
        }
    }
    let mut found = Vec::new();
    extend(&mut Vec::new(), &mut (0..items).collect(), &mut found);
    found
}

#[test]
fn the_order_of_the_ranges_never_changes_the_choice() {
    use BufferCaps::{Range, Unknown};
    use DeviceFormat::{F32, I16, I32};
    let pool = [
        range(2, 44_100, 48_000, Some(I16), Range { min: 128, max: 256 }),
        range(
            2,
            44_100,
            96_000,
            Some(F32),
            Range {
                min: 1_024,
                max: 2_048,
            },
        ),
        range(2, 44_100, 96_000, Some(F32), Range { min: 64, max: 128 }),
        range(2, 48_000, 48_000, Some(F32), Unknown),
        range(6, 48_000, 48_000, Some(I32), WIDE),
        range(1, 8_000, 384_000, Some(F32), WIDE),
    ];
    let orders = permutations(pool.len());
    assert_eq!(orders.len(), 720);
    for default_rate in [None, Some(44_100), Some(48_000), Some(96_000)] {
        for preferred in [None, Some(96_000), Some(88_200)] {
            let preference = ask(preferred);
            let reference = negotiate(&caps(default_rate, &pool), &preference);
            assert!(reference.is_ok(), "{default_rate:?} {preferred:?}");
            for order in &orders {
                let shuffled: Vec<CapRange> = order.iter().map(|&index| pool[index]).collect();
                assert_eq!(
                    negotiate(&caps(default_rate, &shuffled), &preference),
                    reference,
                    "{order:?} {default_rate:?} {preferred:?}"
                );
            }
        }
    }
}

struct Xorshift(u64);

impl Xorshift {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[(self.next() % items.len() as u64) as usize]
    }
}

const RATES: [u32; 15] = [
    1,
    7_999,
    8_000,
    11_025,
    32_000,
    44_100,
    48_000,
    88_200,
    96_000,
    176_400,
    192_000,
    384_000,
    384_001,
    768_000,
    u32::MAX,
];

const BUFFERS: [BufferCaps; 9] = [
    BufferCaps::Unknown,
    BufferCaps::Range { min: 0, max: 0 },
    BufferCaps::Range { min: 1, max: 1 },
    BufferCaps::Range { min: 5, max: 3 },
    BufferCaps::Range {
        min: 64,
        max: 4_096,
    },
    BufferCaps::Range {
        min: 256,
        max: 1_024,
    },
    BufferCaps::Range {
        min: 1_024,
        max: 2_048,
    },
    BufferCaps::Range {
        min: 0,
        max: u32::MAX,
    },
    BufferCaps::Range { min: 513, max: 513 },
];

fn generated(random: &mut Xorshift) -> (DeviceCaps, Preference) {
    let formats = [
        None,
        Some(DeviceFormat::F32),
        Some(DeviceFormat::I32),
        Some(DeviceFormat::I16),
    ];
    let count = random.next() % 6;
    let ranges = (0..count)
        .map(|_| {
            range(
                random.pick(&[0, 1, 2, 2, 3, 4, 6, 8]),
                random.pick(&RATES),
                random.pick(&RATES),
                random.pick(&formats),
                random.pick(&BUFFERS),
            )
        })
        .collect();
    let default_candidate = random.pick(&RATES);
    let default_rate = random.pick(&[None, Some(default_candidate)]);
    let preferred_candidate = random.pick(&RATES);
    let preference = Preference {
        rate: random.pick(&[None, Some(preferred_candidate)]),
        buffer_target: random.pick(&[0, 1, 512, 1_000, u32::MAX]),
    };
    (
        DeviceCaps {
            default_rate,
            ranges,
        },
        preference,
    )
}

fn stage_by_stage(caps: &DeviceCaps, preference: &Preference) -> Result<Choice, NegotiateError> {
    if caps.ranges.is_empty() {
        return Err(NegotiateError::NoRanges);
    }
    let mut stage: Vec<(CapRange, DeviceFormat)> = Vec::new();
    for range in &caps.ranges {
        if let (true, Some(format)) = (range.channels >= 1, range.format) {
            stage.push((*range, format));
        }
    }
    if stage.is_empty() {
        return Err(NegotiateError::NoUsableFormat);
    }
    let offered = |rate: u32| {
        (8_000..=384_000).contains(&rate)
            && stage
                .iter()
                .any(|(range, _)| range.rate_min <= rate && rate <= range.rate_max)
    };
    let mut order: Vec<u32> = Vec::new();
    order.extend(preference.rate);
    order.extend(caps.default_rate);
    order.extend([48_000, 44_100, 96_000, 88_200, 192_000, 176_400]);
    let Some(rate) = order.into_iter().find(|&rate| offered(rate)) else {
        return Err(NegotiateError::NoUsableRate);
    };
    stage.retain(|(range, _)| range.rate_min <= rate && rate <= range.rate_max);
    let channels = if stage.iter().any(|(range, _)| range.channels == 2) {
        2
    } else {
        stage
            .iter()
            .map(|(range, _)| range.channels)
            .filter(|&channels| channels > 2)
            .min()
            .unwrap_or(1)
    };
    stage.retain(|(range, _)| range.channels == channels);
    let format = [DeviceFormat::F32, DeviceFormat::I32, DeviceFormat::I16]
        .into_iter()
        .find(|wanted| stage.iter().any(|(_, format)| format == wanted))
        .unwrap();
    stage.retain(|(_, found)| *found == format);
    let target = preference.buffer_target;
    let mut best: Option<BufferChoice> = None;
    for (range, _) in &stage {
        let candidate = match range.buffer {
            BufferCaps::Range { min, max } if min.max(1) <= max => {
                let low = min.max(1);
                BufferChoice::Fixed(if target < low {
                    low
                } else if target > max {
                    max
                } else {
                    target
                })
            }
            _ => BufferChoice::Default,
        };
        best = Some(match (best, candidate) {
            (None, candidate) | (Some(BufferChoice::Default), candidate) => candidate,
            (Some(kept), BufferChoice::Default) => kept,
            (Some(BufferChoice::Fixed(kept)), BufferChoice::Fixed(new)) => {
                let (near_kept, near_new) = (kept.abs_diff(target), new.abs_diff(target));
                BufferChoice::Fixed(if (near_new, new) < (near_kept, kept) {
                    new
                } else {
                    kept
                })
            }
        });
    }
    Ok(Choice {
        rate,
        channels,
        format,
        buffer: best.unwrap(),
    })
}

#[test]
fn generated_devices_agree_with_a_stage_by_stage_oracle() {
    let mut random = Xorshift(0x9E37_79B9_7F4A_7C15);
    let mut outcomes = [0_usize; 4];
    for case in 0..6_000 {
        let (device, preference) = generated(&mut random);
        let expected = stage_by_stage(&device, &preference);
        outcomes[match expected {
            Ok(_) => 0,
            Err(NegotiateError::NoRanges) => 1,
            Err(NegotiateError::NoUsableFormat) => 2,
            Err(NegotiateError::NoUsableRate) => 3,
        }] += 1;
        assert_eq!(
            negotiate(&device, &preference),
            expected,
            "case {case}: {device:?} {preference:?}"
        );
    }
    assert!(outcomes.iter().all(|&count| count >= 100), "{outcomes:?}");
}

#[test]
fn a_choice_is_always_one_the_device_offered() {
    let mut random = Xorshift(0xDEAD_BEEF_0BAD_F00D);
    let mut checked = 0;
    for _ in 0..4_000 {
        let (device, preference) = generated(&mut random);
        let Ok(choice) = negotiate(&device, &preference) else {
            continue;
        };
        checked += 1;
        assert!((8_000..=384_000).contains(&choice.rate), "{choice:?}");
        assert!(choice.channels > 0);
        let home = device.ranges.iter().filter(|range| {
            range.channels == choice.channels
                && range.format == Some(choice.format)
                && range.rate_min <= choice.rate
                && choice.rate <= range.rate_max
        });
        let fits = |range: &CapRange| match (choice.buffer, range.buffer) {
            (BufferChoice::Default, _) => true,
            (BufferChoice::Fixed(frames), BufferCaps::Range { min, max }) => {
                frames >= min.max(1) && frames <= max
            }
            (BufferChoice::Fixed(_), BufferCaps::Unknown) => false,
        };
        assert!(home.clone().any(fits), "{device:?} {choice:?}");
    }
    assert!(checked > 500, "{checked}");
}

#[derive(Debug, PartialEq, Eq)]
enum Refused {
    Unsupported,
    Busy,
}

fn choice_with(buffer: BufferChoice) -> Choice {
    Choice {
        rate: 44_100,
        channels: 6,
        format: DeviceFormat::I32,
        buffer,
    }
}

fn is_unsupported(error: &Refused) -> bool {
    *error == Refused::Unsupported
}

#[test]
fn a_refused_fixed_buffer_is_retried_once_with_the_default_buffer() {
    let seen = RefCell::new(Vec::new());
    let outcome = open_with_default_fallback(
        &choice_with(BufferChoice::Fixed(512)),
        |attempt| {
            seen.borrow_mut().push(*attempt);
            if matches!(attempt.buffer, BufferChoice::Fixed(_)) {
                Err(Refused::Unsupported)
            } else {
                Ok("open")
            }
        },
        is_unsupported,
    );
    assert_eq!(outcome, Ok("open"));
    assert_eq!(
        *seen.borrow(),
        vec![
            choice_with(BufferChoice::Fixed(512)),
            choice_with(BufferChoice::Default)
        ]
    );
}

#[test]
fn the_retry_happens_once_and_never_loops() {
    let calls = RefCell::new(0);
    let outcome: Result<(), Refused> = open_with_default_fallback(
        &choice_with(BufferChoice::Fixed(512)),
        |_| {
            *calls.borrow_mut() += 1;
            Err(Refused::Unsupported)
        },
        is_unsupported,
    );
    assert_eq!(outcome, Err(Refused::Unsupported));
    assert_eq!(*calls.borrow(), 2);
}

#[test]
fn the_error_of_the_second_attempt_is_the_one_returned() {
    let calls = RefCell::new(0);
    let outcome: Result<(), Refused> = open_with_default_fallback(
        &choice_with(BufferChoice::Fixed(512)),
        |_| {
            *calls.borrow_mut() += 1;
            Err(if *calls.borrow() == 1 {
                Refused::Unsupported
            } else {
                Refused::Busy
            })
        },
        is_unsupported,
    );
    assert_eq!(outcome, Err(Refused::Busy));
}

#[test]
fn only_a_refused_fixed_buffer_is_retried() {
    for (buffer, error, expected_calls) in [
        (BufferChoice::Fixed(512), Refused::Busy, 1),
        (BufferChoice::Default, Refused::Unsupported, 1),
        (BufferChoice::Default, Refused::Busy, 1),
    ] {
        let calls = RefCell::new(0);
        let outcome: Result<(), Refused> = open_with_default_fallback(
            &choice_with(buffer),
            |_| {
                *calls.borrow_mut() += 1;
                Err(if error == Refused::Busy {
                    Refused::Busy
                } else {
                    Refused::Unsupported
                })
            },
            is_unsupported,
        );
        assert_eq!(outcome, Err(error), "{buffer:?}");
        assert_eq!(*calls.borrow(), expected_calls, "{buffer:?}");
    }
}

#[test]
fn a_first_attempt_that_works_is_the_only_attempt() {
    let calls = RefCell::new(0);
    let outcome: Result<u32, Refused> = open_with_default_fallback(
        &choice_with(BufferChoice::Fixed(512)),
        |_| {
            *calls.borrow_mut() += 1;
            Ok(7)
        },
        is_unsupported,
    );
    assert_eq!(outcome, Ok(7));
    assert_eq!(*calls.borrow(), 1);
}

#[test]
fn the_error_texts_are_distinct_and_the_defaults_are_the_documented_ones() {
    let texts: Vec<String> = [
        NegotiateError::NoRanges,
        NegotiateError::NoUsableFormat,
        NegotiateError::NoUsableRate,
    ]
    .iter()
    .map(ToString::to_string)
    .collect();
    assert!(texts.iter().all(|text| !text.is_empty()));
    assert_ne!(texts[0], texts[1]);
    assert_ne!(texts[1], texts[2]);
    assert_ne!(texts[0], texts[2]);
    assert_eq!(DEFAULT_BUFFER_TARGET, 512);
    assert_eq!(
        Preference::default(),
        Preference {
            rate: None,
            buffer_target: 512
        }
    );
    let boxed: Box<dyn std::error::Error> = Box::new(NegotiateError::NoRanges);
    assert_eq!(boxed.to_string(), texts[0]);
}
