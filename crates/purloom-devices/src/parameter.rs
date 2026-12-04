use std::collections::HashSet;
use std::fmt;

use crate::{Curve, Normalized, ParameterError, ParameterSpec};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ParameterId(Box<str>);

impl ParameterId {
    pub fn new(id: &str) -> Result<Self, ParameterError> {
        if id.is_empty()
            || !id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
        {
            return Err(ParameterError::InvalidId);
        }
        Ok(Self(id.into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ParameterId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Unitless,
    Hertz,
    Seconds,
    Decibels,
    Percent,
    Ratio,
    Semitones,
    Bipolar,
    Beats,
    Any,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParameterDefinition {
    id: ParameterId,
    name: Box<str>,
    unit: Unit,
    spec: ParameterSpec,
    live: bool,
}

impl ParameterDefinition {
    pub fn new(
        id: ParameterId,
        name: &str,
        unit: Unit,
        spec: ParameterSpec,
    ) -> Result<Self, ParameterError> {
        if name.trim().is_empty() {
            return Err(ParameterError::EmptyName);
        }
        Ok(Self {
            id,
            name: name.into(),
            unit,
            spec,
            live: true,
        })
    }

    /// Marks the parameter as not live: a change recompiles the bus instead of ramping.
    pub fn rebuilds(mut self) -> Self {
        self.live = false;
        self
    }

    pub fn is_live(&self) -> bool {
        self.live
    }

    pub fn id(&self) -> &ParameterId {
        &self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn unit(&self) -> Unit {
        self.unit
    }

    pub fn spec(&self) -> ParameterSpec {
        self.spec
    }

    pub fn display_unit_symbol(&self) -> &'static str {
        let id = self.id.as_str();
        if matches!(
            id,
            "pre_delay_ms" | "attack_ms" | "release_ms" | "time_ms" | "delay_ms"
        ) {
            return "ms";
        }
        if id == "tempo_bpm" {
            return "BPM";
        }
        if id == "ratio" && self.unit == Unit::Ratio {
            return ":1";
        }
        if matches!(self.spec.curve(), Curve::Stepped { .. })
            && matches!(
                id,
                "wave"
                    | "mode"
                    | "division"
                    | "algorithm"
                    | "bank"
                    | "sync"
                    | "ping_pong"
                    | "keytrack"
                    | "loop"
                    | "op"
                    | "clamp_mode"
            )
        {
            return "";
        }
        match self.unit {
            Unit::Hertz => "Hz",
            Unit::Seconds => "s",
            Unit::Decibels => "dB",
            Unit::Percent | Unit::Ratio => "%",
            Unit::Semitones => "st",
            Unit::Beats => "beats",
            Unit::Bipolar | Unit::Unitless | Unit::Any => "",
        }
    }

    pub fn format_normalized(&self, norm: f32) -> String {
        let clamped = if norm.is_finite() {
            norm.clamp(0.0, 1.0)
        } else {
            self.spec.default_normalized().value()
        };
        let normalized =
            Normalized::new(clamped).unwrap_or_else(|_| self.spec.default_normalized());
        let actual = self.spec.denormalize(normalized);
        let id = self.id.as_str();

        if let Curve::Stepped { levels } = self.spec.curve() {
            let idx = (clamped * f32::from(levels.saturating_sub(1))).round() as usize;
            match id {
                "sync" | "ping_pong" | "keytrack" | "loop" => {
                    return if idx >= 1 { "On" } else { "Off" }.to_owned();
                }
                "mode" if levels == 2 => {
                    return if idx >= 1 { "Flanger" } else { "Chorus" }.to_owned();
                }
                "wave" if levels == 4 => {
                    return match idx {
                        1 => "Saw",
                        2 => "Square",
                        3 => "Triangle",
                        _ => "Sine",
                    }
                    .to_owned();
                }
                "bank" if levels == 4 => {
                    return match idx {
                        1 => "Harmonic",
                        2 => "Formant",
                        3 => "Digital",
                        _ => "Basic",
                    }
                    .to_owned();
                }
                "algorithm" if levels == 6 => {
                    return format!("Alg {}", idx + 1);
                }
                "division" if levels == 15 => {
                    const DIVS: [&str; 15] = [
                        "1/16T", "1/16", "1/8T", "1/16.", "1/8", "1/4T", "1/8.", "1/4", "1/2T",
                        "1/4.", "1/2", "1/1T", "1/2.", "1/1", "1/1.",
                    ];
                    return DIVS[idx.min(DIVS.len() - 1)].to_owned();
                }
                "op" if levels == 6 => {
                    const OPS: [&str; 6] = ["Add", "Sub", "Mul", "Min", "Max", "Mix"];
                    return OPS[idx.min(OPS.len() - 1)].to_owned();
                }
                "clamp_mode" if levels == 3 => {
                    const MODES: [&str; 3] = ["Unclamped", "Bipolar", "Unipolar"];
                    return MODES[idx.min(MODES.len() - 1)].to_owned();
                }
                _ => {
                    if self.unit == Unit::Unitless {
                        return format!("{actual:.0}");
                    }
                }
            }
        }

        if matches!(
            id,
            "pre_delay_ms" | "attack_ms" | "release_ms" | "time_ms" | "delay_ms"
        ) {
            return if actual >= 100.0 {
                format!("{actual:.0} ms")
            } else {
                format!("{actual:.1} ms")
            };
        }
        if id == "tempo_bpm" {
            return format!("{actual:.0} BPM");
        }
        if id == "ratio" && self.unit == Unit::Ratio {
            return format!("{actual:.1}:1");
        }

        match self.unit {
            Unit::Hertz if actual >= 1_000.0 => format!("{:.2} kHz", actual / 1_000.0),
            Unit::Hertz => format!("{actual:.0} Hz"),
            Unit::Seconds if actual < 1.0 => format!("{:.0} ms", actual * 1_000.0),
            Unit::Seconds => format!("{actual:.2} s"),
            Unit::Decibels => format!("{actual:+.1} dB"),
            Unit::Percent if self.spec.max() <= 1.0 => format!("{:.0}%", actual * 100.0),
            Unit::Percent => format!("{actual:.0}%"),
            Unit::Ratio if self.spec.min() >= 0.0 && self.spec.max() <= 1.0 => {
                format!("{:.0}%", actual * 100.0)
            }
            Unit::Ratio if self.spec.min() >= -1.0 && self.spec.max() <= 1.0 => {
                format!("{:+.0}%", actual * 100.0)
            }
            Unit::Ratio => format!("{actual:.2}"),
            Unit::Semitones => format!("{actual:+.1} st"),
            Unit::Bipolar => format!("{actual:+.2}"),
            Unit::Beats => format!("{actual:.2} beats"),
            Unit::Unitless | Unit::Any => format!("{actual:.2}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParameterSet(Box<[ParameterDefinition]>);

impl ParameterSet {
    pub fn new(definitions: Vec<ParameterDefinition>) -> Result<Self, ParameterError> {
        let mut seen = HashSet::with_capacity(definitions.len());
        for definition in &definitions {
            if !seen.insert(definition.id().as_str()) {
                return Err(ParameterError::DuplicateId);
            }
        }
        Ok(Self(definitions.into_boxed_slice()))
    }

    pub fn definitions(&self) -> &[ParameterDefinition] {
        &self.0
    }

    pub fn get(&self, id: &str) -> Option<&ParameterDefinition> {
        self.0
            .iter()
            .find(|definition| definition.id().as_str() == id)
    }
}
