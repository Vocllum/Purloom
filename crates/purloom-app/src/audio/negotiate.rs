use purloom_engine::{
    negotiate, BufferCaps, BufferChoice, CapRange, Choice, DeviceCaps, DeviceFormat,
    NegotiateError, Preference, MAX_ENGINE_RATE, MIN_ENGINE_RATE,
};

const EXTENDED_FALLBACK_RATES: [u32; 14] = [
    48_000, 44_100, 96_000, 88_200, 192_000, 176_400, 32_000, 24_000, 22_050, 16_000, 12_000,
    11_025, 8_000, 384_000,
];

const FALLBACK_BUFFER_SIZES: [u32; 7] = [512, 1024, 256, 2048, 128, 4096, 64];

pub(crate) fn caps_equal(a: &DeviceCaps, b: &DeviceCaps) -> bool {
    a == b
}

/// Negotiates a deterministic output configuration, falling back to non-standard valid engine
/// rates on `NoUsableRate` and stepping through alternative buffers/rates/formats/channels when
/// previous `Choice`s were rejected with `UnsupportedConfig`.
pub(crate) fn negotiate_with_fallback(
    caps: &DeviceCaps,
    preference: &Preference,
    rejected: &[Choice],
) -> Result<Choice, NegotiateError> {
    if caps.ranges.is_empty() {
        return Err(NegotiateError::NoRanges);
    }
    let primary = match negotiate(caps, preference) {
        Ok(choice) => choice,
        Err(NegotiateError::NoUsableRate) => negotiate_nonstandard_rate(caps, preference)?,
        Err(other) => return Err(other),
    };
    if !rejected.contains(&primary) {
        return Ok(primary);
    }

    let usable = usable_ranges(caps);
    let rates = candidate_rates(&usable, caps.default_rate, preference.rate, primary.rate);
    let mut configs = unique_configs(&usable);
    configs.sort_by_key(|&(channels, format)| (channel_rank(channels), format_rank(format)));

    // 1. Same (rate, channels, format) with BufferChoice::Default.
    if primary.buffer != BufferChoice::Default {
        let candidate = Choice {
            buffer: BufferChoice::Default,
            ..primary
        };
        if !rejected.contains(&candidate) {
            return Ok(candidate);
        }
    }

    // 2. Alternate rates on the primary (channels, format) using preferred/clamped buffer.
    for &rate in &rates {
        if rate == primary.rate {
            continue;
        }
        if let Some(candidate) = pick_choice_for(
            &usable,
            rate,
            primary.channels,
            primary.format,
            preference.buffer_target,
        ) {
            if !rejected.contains(&candidate) {
                return Ok(candidate);
            }
        }
    }

    // 3. Alternate (channels, format) pairs across candidate rates using preferred/clamped buffer.
    for &(channels, format) in &configs {
        if (channels, format) == (primary.channels, primary.format) {
            continue;
        }
        for &rate in &rates {
            if let Some(candidate) =
                pick_choice_for(&usable, rate, channels, format, preference.buffer_target)
            {
                if !rejected.contains(&candidate) {
                    return Ok(candidate);
                }
            }
        }
    }

    // 4. Default buffer across alternate (rate, channels, format).
    for &(channels, format) in &configs {
        for &rate in &rates {
            if covers_config(&usable, rate, channels, format) {
                let candidate = Choice {
                    rate,
                    channels,
                    format,
                    buffer: BufferChoice::Default,
                };
                if !rejected.contains(&candidate) {
                    return Ok(candidate);
                }
            }
        }
    }

    // 5. Explicit standard buffer sizes across candidate (channels, format, rate).
    for &(channels, format) in &configs {
        for &rate in &rates {
            for size in buffer_candidates(&usable, rate, channels, format) {
                let candidate = Choice {
                    rate,
                    channels,
                    format,
                    buffer: BufferChoice::Fixed(size),
                };
                if !rejected.contains(&candidate) {
                    return Ok(candidate);
                }
            }
        }
    }

    // All candidates exhausted; return primary so bounded attempt limits terminate cleanly.
    Ok(primary)
}

fn negotiate_nonstandard_rate(
    caps: &DeviceCaps,
    preference: &Preference,
) -> Result<Choice, NegotiateError> {
    let usable = usable_ranges(caps);
    if usable.is_empty() {
        return Err(NegotiateError::NoUsableFormat);
    }
    let rate = pick_fallback_rate(&usable, caps.default_rate, preference.rate)
        .ok_or(NegotiateError::NoUsableRate)?;
    let shifted = Preference {
        rate: Some(rate),
        buffer_target: preference.buffer_target,
    };
    negotiate(caps, &shifted)
}

fn usable_ranges(caps: &DeviceCaps) -> Vec<(&CapRange, DeviceFormat)> {
    caps.ranges
        .iter()
        .filter_map(|range| {
            range
                .format
                .filter(|_| range.channels > 0 && range.rate_min <= range.rate_max)
                .map(|format| (range, format))
        })
        .collect()
}

fn rate_covered(usable: &[(&CapRange, DeviceFormat)], rate: u32) -> bool {
    (MIN_ENGINE_RATE..=MAX_ENGINE_RATE).contains(&rate)
        && usable
            .iter()
            .any(|(range, _)| range.rate_min <= rate && rate <= range.rate_max)
}

fn pick_fallback_rate(
    usable: &[(&CapRange, DeviceFormat)],
    default_rate: Option<u32>,
    preferred: Option<u32>,
) -> Option<u32> {
    if let Some(rate) = preferred
        .into_iter()
        .chain(default_rate)
        .chain(EXTENDED_FALLBACK_RATES)
        .find(|&rate| rate_covered(usable, rate))
    {
        return Some(rate);
    }
    let mut endpoints = Vec::new();
    for &(range, _) in usable {
        let low = range.rate_min.clamp(MIN_ENGINE_RATE, MAX_ENGINE_RATE);
        let high = range.rate_max.clamp(MIN_ENGINE_RATE, MAX_ENGINE_RATE);
        if range.rate_min <= low && low <= range.rate_max {
            endpoints.push(low);
        }
        if range.rate_min <= high && high <= range.rate_max {
            endpoints.push(high);
        }
    }
    endpoints.sort_unstable();
    endpoints.dedup();
    // Prefer higher valid rates deterministically (e.g. 40_000 over 10_000) independent of range order.
    endpoints
        .into_iter()
        .rev()
        .find(|&rate| rate_covered(usable, rate))
}

fn candidate_rates(
    usable: &[(&CapRange, DeviceFormat)],
    default_rate: Option<u32>,
    preferred: Option<u32>,
    primary_rate: u32,
) -> Vec<u32> {
    let mut rates = Vec::new();
    let mut push_if_valid = |rate: u32| {
        if rate_covered(usable, rate) && !rates.contains(&rate) {
            rates.push(rate);
        }
    };
    push_if_valid(primary_rate);
    if let Some(rate) = preferred {
        push_if_valid(rate);
    }
    if let Some(rate) = default_rate {
        push_if_valid(rate);
    }
    for rate in EXTENDED_FALLBACK_RATES {
        push_if_valid(rate);
    }
    let mut endpoints = Vec::new();
    for &(range, _) in usable {
        endpoints.push(range.rate_min.clamp(MIN_ENGINE_RATE, MAX_ENGINE_RATE));
        endpoints.push(range.rate_max.clamp(MIN_ENGINE_RATE, MAX_ENGINE_RATE));
    }
    endpoints.sort_unstable();
    endpoints.dedup();
    for rate in endpoints.into_iter().rev() {
        push_if_valid(rate);
    }
    rates
}

fn unique_configs(usable: &[(&CapRange, DeviceFormat)]) -> Vec<(u16, DeviceFormat)> {
    let mut configs = Vec::new();
    for &(range, format) in usable {
        let pair = (range.channels, format);
        if !configs.contains(&pair) {
            configs.push(pair);
        }
    }
    configs
}

fn covers_config(
    usable: &[(&CapRange, DeviceFormat)],
    rate: u32,
    channels: u16,
    format: DeviceFormat,
) -> bool {
    usable.iter().any(|&(range, fmt)| {
        fmt == format
            && range.channels == channels
            && range.rate_min <= rate
            && rate <= range.rate_max
    })
}

fn pick_choice_for(
    usable: &[(&CapRange, DeviceFormat)],
    rate: u32,
    channels: u16,
    format: DeviceFormat,
    target: u32,
) -> Option<Choice> {
    let (range, _) = usable
        .iter()
        .filter(|&&(range, fmt)| {
            fmt == format
                && range.channels == channels
                && range.rate_min <= rate
                && rate <= range.rate_max
        })
        .min_by_key(|&&(range, _)| {
            let buffer = buffer_choice(range.buffer, target);
            buffer_rank(buffer, target)
        })?;
    Some(Choice {
        rate,
        channels,
        format,
        buffer: buffer_choice(range.buffer, target),
    })
}

fn buffer_candidates(
    usable: &[(&CapRange, DeviceFormat)],
    rate: u32,
    channels: u16,
    format: DeviceFormat,
) -> Vec<u32> {
    let mut sizes = Vec::new();
    let matching: Vec<&CapRange> = usable
        .iter()
        .filter(|&&(range, fmt)| {
            fmt == format
                && range.channels == channels
                && range.rate_min <= rate
                && rate <= range.rate_max
        })
        .map(|&(range, _)| range)
        .collect();
    for target in FALLBACK_BUFFER_SIZES {
        for range in &matching {
            if let BufferCaps::Range { min, max } = range.buffer {
                let lo = min.max(1);
                if lo <= max {
                    let clamped = target.clamp(lo, max);
                    if !sizes.contains(&clamped) {
                        sizes.push(clamped);
                    }
                }
            }
        }
    }
    sizes
}

fn channel_rank(channels: u16) -> (u8, u16) {
    match channels {
        2 => (0, 0),
        3.. => (1, channels),
        _ => (2, 0),
    }
}

fn format_rank(format: DeviceFormat) -> u8 {
    match format {
        DeviceFormat::F32 => 0,
        DeviceFormat::I32 => 1,
        DeviceFormat::I16 => 2,
    }
}

fn buffer_choice(caps: BufferCaps, target: u32) -> BufferChoice {
    match caps {
        BufferCaps::Range { min, max } if min.max(1) <= max => {
            BufferChoice::Fixed(target.clamp(min.max(1), max))
        }
        BufferCaps::Range { .. } | BufferCaps::Unknown => BufferChoice::Default,
    }
}

fn buffer_rank(choice: BufferChoice, target: u32) -> (bool, u32, u32) {
    match choice {
        BufferChoice::Fixed(frames) => (false, frames.abs_diff(target), frames),
        BufferChoice::Default => (true, 0, 0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(
        channels: u16,
        rate_min: u32,
        rate_max: u32,
        format: Option<DeviceFormat>,
    ) -> CapRange {
        CapRange {
            channels,
            rate_min,
            rate_max,
            format,
            buffer: BufferCaps::Range { min: 64, max: 4096 },
        }
    }

    #[test]
    fn nonstandard_rate_device_negotiates_deterministically() {
        let caps = DeviceCaps {
            default_rate: None,
            ranges: vec![range(2, 24_000, 32_000, Some(DeviceFormat::F32))],
        };
        let choice = negotiate_with_fallback(&caps, &Preference::default(), &[]).unwrap();
        assert_eq!(choice.rate, 32_000);
        assert_eq!(choice.channels, 2);
        assert_eq!(choice.format, DeviceFormat::F32);
        assert_eq!(choice.buffer, BufferChoice::Fixed(512));
    }

    #[test]
    fn arbitrary_nonstandard_endpoint_rate_is_chosen_independent_of_range_order() {
        let r1 = range(2, 19_200, 21_000, Some(DeviceFormat::I16));
        let r2 = range(2, 35_000, 36_000, Some(DeviceFormat::F32));
        let a = DeviceCaps {
            default_rate: None,
            ranges: vec![r1, r2],
        };
        let b = DeviceCaps {
            default_rate: None,
            ranges: vec![r2, r1],
        };
        let ca = negotiate_with_fallback(&a, &Preference::default(), &[]).unwrap();
        let cb = negotiate_with_fallback(&b, &Preference::default(), &[]).unwrap();
        assert_eq!(ca, cb);
        assert_eq!(ca.rate, 36_000);
        assert_eq!(ca.format, DeviceFormat::F32);
    }

    #[test]
    fn invalid_and_degenerate_ranges_are_handled_safely() {
        let caps = DeviceCaps {
            default_rate: None,
            ranges: vec![
                CapRange {
                    channels: 2,
                    rate_min: 96_000,
                    rate_max: 44_100,
                    format: Some(DeviceFormat::F32),
                    buffer: BufferCaps::Range { min: 0, max: 0 },
                },
                CapRange {
                    channels: 0,
                    rate_min: 48_000,
                    rate_max: 48_000,
                    format: Some(DeviceFormat::F32),
                    buffer: BufferCaps::Unknown,
                },
            ],
        };
        assert_eq!(
            negotiate_with_fallback(&caps, &Preference::default(), &[]),
            Err(NegotiateError::NoUsableFormat)
        );
    }

    #[test]
    fn extreme_buffer_targets_clamp_within_range() {
        let caps = DeviceCaps {
            default_rate: Some(48_000),
            ranges: vec![CapRange {
                channels: 2,
                rate_min: 48_000,
                rate_max: 48_000,
                format: Some(DeviceFormat::F32),
                buffer: BufferCaps::Range {
                    min: 128,
                    max: 1024,
                },
            }],
        };
        let low = negotiate_with_fallback(
            &caps,
            &Preference {
                rate: Some(48_000),
                buffer_target: 0,
            },
            &[],
        )
        .unwrap();
        let high = negotiate_with_fallback(
            &caps,
            &Preference {
                rate: Some(48_000),
                buffer_target: u32::MAX,
            },
            &[],
        )
        .unwrap();
        assert_eq!(low.buffer, BufferChoice::Fixed(128));
        assert_eq!(high.buffer, BufferChoice::Fixed(1024));
    }

    #[test]
    fn unsupported_config_progresses_through_buffer_rate_format_and_exhausts_cleanly() {
        let caps = DeviceCaps {
            default_rate: Some(48_000),
            ranges: vec![
                range(2, 44_100, 48_000, Some(DeviceFormat::F32)),
                range(2, 48_000, 48_000, Some(DeviceFormat::I16)),
                range(1, 48_000, 48_000, Some(DeviceFormat::F32)),
            ],
        };
        let pref = Preference::default();
        let mut rejected = Vec::new();
        let mut seen = Vec::new();
        for _ in 0..8 {
            let next = negotiate_with_fallback(&caps, &pref, &rejected).unwrap();
            seen.push(next);
            rejected.push(next);
        }
        assert_eq!(
            seen[0],
            Choice {
                rate: 48_000,
                channels: 2,
                format: DeviceFormat::F32,
                buffer: BufferChoice::Fixed(512),
            }
        );
        assert_eq!(
            seen[1],
            Choice {
                rate: 48_000,
                channels: 2,
                format: DeviceFormat::F32,
                buffer: BufferChoice::Default,
            }
        );
        assert_eq!(
            seen[2],
            Choice {
                rate: 44_100,
                channels: 2,
                format: DeviceFormat::F32,
                buffer: BufferChoice::Fixed(512),
            }
        );
        assert!(seen
            .iter()
            .any(|c| c.format == DeviceFormat::I16 && c.channels == 2));
        assert!(seen
            .iter()
            .any(|c| c.channels == 1 && c.format == DeviceFormat::F32));

        // After exhausting all candidates, it returns primary instead of looping/failing.
        for _ in 0..64 {
            let next = negotiate_with_fallback(&caps, &pref, &rejected).unwrap();
            if rejected.contains(&next) {
                assert_eq!(next, seen[0]);
                break;
            }
            rejected.push(next);
        }
    }
}
