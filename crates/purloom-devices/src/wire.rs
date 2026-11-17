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
