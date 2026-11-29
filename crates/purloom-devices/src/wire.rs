use crate::descriptor::{ModuleDescriptor, PortSchema, RateCapability};
use crate::{Dir, Domain, ModuleDescription, PortDesc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Conversion {
    Direct,
    Ramp,
    Sample,
    Duplicate,
    Mean,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WireError {
    Direction,
    Domain,
    Channels,
    UnknownPort,
}

/// Checks Direction first, then Domain, then Channels; Ramp and Sample need a mono Audio side.
pub fn check_wire(from: &PortDesc, to: &PortDesc) -> Result<Conversion, WireError> {
    if from.dir != Dir::Out || to.dir != Dir::In {
        return Err(WireError::Direction);
    }
    if (from.domain == Domain::Event) != (to.domain == Domain::Event) {
        return Err(WireError::Domain);
    }
    if !from.has_valid_channels() || !to.has_valid_channels() {
        return Err(WireError::Channels);
    }
    match (from.domain, to.domain) {
        (Domain::Audio, Domain::Audio) => Ok(match (from.channels, to.channels) {
            (1, 2) => Conversion::Duplicate,
            (2, 1) => Conversion::Mean,
            _ => Conversion::Direct,
        }),
        (Domain::Control, Domain::Audio) if to.channels == 1 => Ok(Conversion::Ramp),
        (Domain::Audio, Domain::Control) if from.channels == 1 => Ok(Conversion::Sample),
        (Domain::Audio, _) | (_, Domain::Audio) => Err(WireError::Channels),
        _ => Ok(Conversion::Direct),
    }
}

/// Resolves both keys with `ModuleDescription::port`, so a parameter key is its implicit Control input.
pub fn check_wire_keys(
    from: &ModuleDescription,
    from_key: &str,
    to: &ModuleDescription,
    to_key: &str,
) -> Result<Conversion, WireError> {
    let from = from.port(from_key).ok_or(WireError::UnknownPort)?;
    let to = to.port(to_key).ok_or(WireError::UnknownPort)?;
    check_wire(&from, &to)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignalConversion {
    Direct,
    Ramp,
    Sample,
    AudioRateMod,
    Duplicate,
    Mean,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WireCompatibility {
    pub conversion: SignalConversion,
    pub unit_mismatch: bool,
    pub requires_boundary_clamp: bool,
}

pub fn check_port_wire(from: &PortSchema, to: &PortSchema) -> Result<WireCompatibility, WireError> {
    if from.desc.dir != Dir::Out || to.desc.dir != Dir::In {
        return Err(WireError::Direction);
    }
    if (from.desc.domain == Domain::Event) != (to.desc.domain == Domain::Event) {
        return Err(WireError::Domain);
    }
    if !from.desc.has_valid_channels() || !to.desc.has_valid_channels() {
        return Err(WireError::Channels);
    }
    let conversion = match (from.desc.domain, to.desc.domain) {
        (Domain::Audio, Domain::Audio) => match (from.desc.channels, to.desc.channels) {
            (1, 2) => SignalConversion::Duplicate,
            (2, 1) => SignalConversion::Mean,
            _ => SignalConversion::Direct,
        },
        (Domain::Control, Domain::Audio) if to.desc.channels == 1 => SignalConversion::Ramp,
        (Domain::Audio, Domain::Control) if from.desc.channels == 1 => {
            if to.audio_rate_modulatable || to.rate == RateCapability::AudioRate {
                SignalConversion::AudioRateMod
            } else {
                SignalConversion::Sample
            }
        }
        (Domain::Audio, _) | (_, Domain::Audio) => return Err(WireError::Channels),
        _ => SignalConversion::Direct,
    };
    Ok(WireCompatibility {
        conversion,
        unit_mismatch: !from.signal_unit.is_compatible_with(to.signal_unit),
        requires_boundary_clamp: !from.signal_domain.is_bounded() && to.signal_domain.is_bounded(),
    })
}

pub fn check_descriptor_wire_keys(
    from: &ModuleDescriptor,
    from_key: &str,
    to: &ModuleDescriptor,
    to_key: &str,
) -> Result<WireCompatibility, WireError> {
    let from = from.port(from_key).ok_or(WireError::UnknownPort)?;
    let to = to.port(to_key).ok_or(WireError::UnknownPort)?;
    check_port_wire(&from, &to)
}
